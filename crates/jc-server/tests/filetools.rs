//! 파일을 다루는 기능 넷(파일 보기·파일 첨부·봇 기억 파일·워크트리 정리)의 서버 쪽 계약.
//! 깃발이 꺼져 있으면 RPC가 거절하고 브리프·폴더도 예전 그대로인 것을 본다.
//!
//! 실제 Claude Code 대신 작은 셸 스크립트를 띄운다: 받은 인자를 `args.log`에, 받은 줄(브리프)을
//! `prompts.log`에 쓰고 턴마다 결과 줄을 낸다.

use futures_util::{SinkExt, StreamExt};
use jc_core::taskmd::RepoRef;
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

const IDS: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@example.com"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@example.com"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(IDS)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn fake_claude() -> &'static str {
    static F: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let d = jc_core::short_temp_root("jcft");
        let claude = d.join("claude");
        std::fs::write(
            &claude,
            "#!/bin/sh\n\
             echo \"$@\" >> args.log\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"model\":\"m\",\"mcp_servers\":[{\"name\":\"jadecode\",\"status\":\"connected\"}],\"tools\":[]}'\n\
             while IFS= read -r line; do\n\
               printf '%s\\n' \"$line\" >> prompts.log\n\
               echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"num_turns\":1,\"session_id\":\"s\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}'\n\
             done\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        claude.display().to_string()
    })
}

struct Setup {
    dir: PathBuf,
    socket: PathBuf,
    card: String,
    _t: tokio::task::JoinHandle<()>,
}

impl Setup {
    fn wt(&self) -> PathBuf {
        self.dir.join(&self.card).join("api")
    }
    fn src(&self) -> PathBuf {
        self.dir.join("repository/api")
    }
}

fn add_card(ws: &mut Workspace, title: &str) -> String {
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: title.into(),
            path: vec!["implement".into()],
            repos: vec![RepoRef {
                repo: "api".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    format!("work/p1/{}", card.file_name().unwrap().to_string_lossy())
}

/// 프로젝트 p1(레포 api), 카드 둘(레포 api). 첫 카드를 돌려준다.
async fn setup() -> (Setup, String) {
    let claude = fake_claude();
    let dir = jc_core::short_temp_root("jcf");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", Some("api")).unwrap();
    let src = dir.join("repository/api");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README.md"), "# api\n\n본문\n").unwrap();
    std::fs::write(src.join(".gitignore"), "args.log\nprompts.log\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "init"]);
    let card = add_card(&mut ws, "probe");
    let other = add_card(&mut ws, "other");
    let socket = dir.join(".jadecode/s.sock");
    let (root, sock) = (dir.clone(), socket.clone());
    let cfg = ServerConfig {
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        claude_bin: Some(claude.to_string()),
        ..Default::default()
    };
    let t = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_| {}).await;
    });
    for _ in 0..300 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (
        Setup {
            dir,
            socket,
            card,
            _t: t,
        },
        other,
    )
}

async fn connect(socket: &Path) -> Ws {
    for _ in 0..300 {
        if let Ok(s) = tokio::net::UnixStream::connect(socket).await {
            if let Ok((ws, _)) = tokio_tungstenite::client_async("ws://localhost/", s).await {
                return ws;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("connect");
}

async fn call(ws: &mut Ws, id: u64, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(60), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
        }
    }
}

async fn flag(ws: &mut Ws, id: u64, name: &str, on: bool) {
    let r = call(ws, id, "features.set", json!({"id": name, "on": on})).await;
    assert_eq!(r["result"]["features"][name], on, "{r}");
}

fn refused(r: &Value, reason: &str) {
    assert_eq!(r["error"]["data"]["reason"], reason, "{r}");
}

async fn global_kinds(ws: &mut Ws, id: u64, kind: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": ["global"], "limit": 300}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

async fn start_worker(ws: &mut Ws, id: u64, card: &str) -> String {
    let r = call(
        ws,
        id,
        "instance.start",
        json!({"role": "worker", "project": "p1", "card": card, "bot": "worker"}),
    )
    .await;
    r["result"]["instance"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string()
}

/// 파일에 글이 생길 때까지 기다린다.
async fn file_until(p: &Path, want: impl Fn(&str) -> bool) -> String {
    let mut s = String::new();
    for _ in 0..200 {
        s = std::fs::read_to_string(p).unwrap_or_default();
        if want(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s
}

fn names(v: &Value) -> Vec<String> {
    v["result"]["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn filetools_flags_off_nothing_changes() {
    let (s, _) = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    // 설정 파일이 있어도 깃발이 꺼져 있으면 쓰지 않는다.
    std::fs::write(
        s.dir.join(".jadecode/worktree_cleanup.json"),
        r#"{"auto_days": 1}"#,
    )
    .unwrap();
    std::fs::create_dir_all(s.dir.join("bots/worker/memory")).unwrap();
    std::fs::write(
        s.dir.join("bots/worker/memory/MEMORY.md"),
        "기억해 둔 규칙\n",
    )
    .unwrap();
    let calls: Vec<(&str, Value)> = vec![
        ("files.list", json!({"card": c})),
        ("files.read", json!({"card": c, "path": "task.md"})),
        (
            "attach.put",
            json!({"card": c, "name": "a.txt", "data": "aGk="}),
        ),
        ("memory.list", json!({})),
        ("memory.get", json!({"bot": "worker", "file": "MEMORY.md"})),
        (
            "memory.put",
            json!({"bot": "worker", "file": "MEMORY.md", "text": "x"}),
        ),
        ("worktrees.list", json!({})),
        ("worktrees.clean", json!({"paths": []})),
        ("worktrees.auto", json!({"days": 3})),
    ];
    for (i, (m, p)) in calls.into_iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, m, p).await;
        refused(&r, "feature_off");
    }
    assert!(!s.dir.join(c).join("attachments").exists());
    assert_eq!(
        std::fs::read_to_string(s.dir.join("bots/worker/memory/MEMORY.md")).unwrap(),
        "기억해 둔 규칙\n"
    );
    // 워커 브리프에 기억·첨부 덧말이 없고 기억 폴더도 열지 않는다.
    start_worker(&mut ws, 30, c).await;
    let prompts = file_until(&s.wt().join("prompts.log"), |x| !x.is_empty()).await;
    assert!(prompts.contains("카드"), "{prompts}");
    assert!(!prompts.contains("## 기억 파일"), "{prompts}");
    assert!(!prompts.contains("## 첨부 파일"), "{prompts}");
    let args = file_until(&s.wt().join("args.log"), |x| !x.is_empty()).await;
    assert!(!args.contains("bots/worker/memory"), "{args}");
    // 끝난 카드의 워크트리라도 자동으로 지우지 않는다.
    assert!(s.wt().exists());
    assert!(global_kinds(&mut ws, 32, "worktrees.cleaned")
        .await
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn file_browser_lists_lazily_and_previews() {
    let (s, _) = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "file_browser", true).await;
    for (repo, r) in jc_server::worktree::ensure_card(&s.dir, c) {
        r.unwrap_or_else(|e| panic!("{repo}: {e}"));
    }
    std::fs::create_dir_all(s.wt().join("src")).unwrap();
    std::fs::write(s.wt().join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(s.wt().join("blob.bin"), [0u8, 1, 2, 3, 0, 9]).unwrap();
    let png: Vec<u8> = b"\x89PNG\r\n\x1a\nfake-image-bytes".to_vec();
    std::fs::write(s.wt().join("shot.png"), &png).unwrap();

    // 카드 폴더: 레포 폴더(폴더 먼저)와 task.md.
    let r = call(&mut ws, 2, "files.list", json!({"card": c})).await;
    let n = names(&r);
    assert_eq!(n[0], "api", "{r}");
    assert!(n.contains(&"task.md".to_string()), "{r}");
    assert_eq!(r["result"]["entries"][0]["dir"], true);
    // 펼치면 그 폴더만 읽는다. `.git`은 보이지 않는다.
    let r = call(&mut ws, 3, "files.list", json!({"card": c, "dir": "api"})).await;
    let n = names(&r);
    assert_eq!(n[0], "src", "{n:?}");
    assert!(n.contains(&"README.md".to_string()), "{n:?}");
    assert!(!n.iter().any(|x| x == ".git"), "{n:?}");
    assert_eq!(r["result"]["entries"][0]["path"], "api/src");
    // 마크다운·글·그림·이진.
    let r = call(
        &mut ws,
        4,
        "files.read",
        json!({"card": c, "path": "api/README.md"}),
    )
    .await;
    assert_eq!(r["result"]["kind"], "markdown", "{r}");
    assert_eq!(r["result"]["text"], "# api\n\n본문\n");
    let r = call(
        &mut ws,
        5,
        "files.read",
        json!({"card": c, "path": "api/src/main.rs"}),
    )
    .await;
    assert_eq!(r["result"]["kind"], "text", "{r}");
    assert_eq!(r["result"]["text"], "fn main() {}\n");
    let r = call(
        &mut ws,
        6,
        "files.read",
        json!({"card": c, "path": "api/shot.png"}),
    )
    .await;
    assert_eq!(r["result"]["kind"], "image", "{r}");
    assert_eq!(r["result"]["mime"], "image/png");
    let data = jc_proto::b64::decode(r["result"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(data, png);
    let r = call(
        &mut ws,
        7,
        "files.read",
        json!({"card": c, "path": "api/blob.bin"}),
    )
    .await;
    assert_eq!(r["result"]["kind"], "binary", "{r}");
    assert!(r["result"].get("text").is_none());
    // 카드 폴더 밖과 `.git`은 거절한다.
    for (i, p) in [
        "../../../.jadecode/features.json",
        "api/.git",
        "/etc/passwd",
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            &mut ws,
            20 + i as u64,
            "files.read",
            json!({"card": c, "path": p}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{p}: {r}");
    }
    let r = call(&mut ws, 30, "files.list", json!({"card": c, "dir": ".."})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn attachments_store_files_for_the_agent() {
    let (s, _) = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "attachments", true).await;
    let png: Vec<u8> = b"\x89PNG\r\n\x1a\nxyz".to_vec();
    let r = call(
        &mut ws,
        2,
        "attach.put",
        json!({"card": c, "name": "../화면 1.png", "data": jc_proto::b64::encode(&png)}),
    )
    .await;
    let f = &r["result"]["file"];
    assert_eq!(f["name"], "화면 1.png", "{r}");
    assert_eq!(f["mime"], "image/png");
    assert_eq!(f["size"], png.len());
    let path = PathBuf::from(f["path"].as_str().unwrap());
    assert!(path.is_absolute());
    assert!(
        path.starts_with(s.dir.canonicalize().unwrap().join(c).join("attachments")),
        "{}",
        path.display()
    );
    assert_eq!(std::fs::read(&path).unwrap(), png);
    // 카드 없이 프로젝트로(오케스트레이터에게 보낼 때).
    let r = call(
        &mut ws,
        3,
        "attach.put",
        json!({"project": "p1", "name": "notes.txt", "data": jc_proto::b64::encode(b"hello")}),
    )
    .await;
    let path = PathBuf::from(r["result"]["file"]["path"].as_str().unwrap());
    assert!(
        path.starts_with(s.dir.canonicalize().unwrap().join("work/p1/attachments")),
        "{r}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
    // 틀린 base64, 너무 큰 파일.
    let r = call(
        &mut ws,
        4,
        "attach.put",
        json!({"card": c, "name": "a", "data": "@@@"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let big = "A".repeat(jc_server::files::ATTACH_MAX / 3 * 4 + 100);
    let r = call(
        &mut ws,
        5,
        "attach.put",
        json!({"card": c, "name": "a", "data": big}),
    )
    .await;
    refused(&r, "too_large");
    // 워커 브리프가 첨부를 읽으라고 알린다.
    start_worker(&mut ws, 6, c).await;
    let prompts = file_until(&s.wt().join("prompts.log"), |x| !x.is_empty()).await;
    assert!(prompts.contains("## 첨부 파일"), "{prompts}");
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_memory_view_edit_and_brief() {
    let (s, _) = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "bot_memory", true).await;
    let r = call(&mut ws, 2, "memory.list", json!({})).await;
    let bots: Vec<&str> = r["result"]["bots"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .map(|b| b["bot"].as_str().unwrap())
        .collect();
    assert!(
        bots.contains(&"worker") && bots.contains(&"orchestrator"),
        "{r}"
    );
    // 아직 없는 파일은 빈 글.
    let r = call(
        &mut ws,
        3,
        "memory.get",
        json!({"bot": "worker", "file": "MEMORY.md"}),
    )
    .await;
    assert_eq!(r["result"]["exists"], false, "{r}");
    let r = call(
        &mut ws,
        4,
        "memory.put",
        json!({"bot": "worker", "file": "MEMORY.md", "text": "- 테스트는 cargo nextest로 돈다\n"}),
    )
    .await;
    assert_eq!(r["result"]["file"], "MEMORY.md", "{r}");
    assert_eq!(
        std::fs::read_to_string(s.dir.join("bots/worker/memory/MEMORY.md")).unwrap(),
        "- 테스트는 cargo nextest로 돈다\n"
    );
    let saved = global_kinds(&mut ws, 5, "memory.saved").await;
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["body"]["bot"], "worker");
    let r = call(&mut ws, 6, "memory.list", json!({})).await;
    let worker = r["result"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bot"] == "worker")
        .cloned()
        .unwrap();
    assert_eq!(worker["files"][0]["name"], "MEMORY.md", "{worker}");
    let r = call(
        &mut ws,
        7,
        "memory.get",
        json!({"bot": "worker", "file": "MEMORY.md"}),
    )
    .await;
    assert_eq!(r["result"]["text"], "- 테스트는 cargo nextest로 돈다\n");
    // 이름·봇 검사.
    for (i, p) in [
        json!({"bot": "worker", "file": "../x.md", "text": "x"}),
        json!({"bot": "worker", "file": "a.txt", "text": "x"}),
        json!({"bot": "nobody", "file": "MEMORY.md", "text": "x"}),
        json!({"bot": "../bots", "file": "MEMORY.md", "text": "x"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(&mut ws, 10 + i as u64, "memory.put", p).await;
        assert_eq!(r["error"]["code"], -32602, "{r}");
    }
    // 봇을 띄우면 기억 폴더를 열고 브리프에 MEMORY.md를 붙인다.
    start_worker(&mut ws, 20, c).await;
    let prompts = file_until(&s.wt().join("prompts.log"), |x| !x.is_empty()).await;
    assert!(prompts.contains("## 기억 파일"), "{prompts}");
    assert!(prompts.contains("cargo nextest"), "{prompts}");
    let args = file_until(&s.wt().join("args.log"), |x| !x.is_empty()).await;
    assert!(args.contains("bots/worker/memory"), "{args}");
}

fn entry<'a>(r: &'a Value, rel: &str) -> Option<&'a Value> {
    r["result"]["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .find(|e| e["rel"] == rel)
}

#[tokio::test(flavor = "multi_thread")]
async fn worktree_cleanup_lists_cleans_and_auto_cleans() {
    let (s, other) = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "worktree_cleanup", true).await;
    for card in [c, other.as_str()] {
        for (repo, r) in jc_server::worktree::ensure_card(&s.dir, card) {
            r.unwrap_or_else(|e| panic!("{repo}: {e}"));
        }
    }
    let rel = format!("{c}/api");
    let other_rel = format!("{other}/api");
    // 진행 중인 카드의 워크트리는 보이지 않는다.
    let r = call(&mut ws, 2, "worktrees.list", json!({})).await;
    assert!(r["result"]["entries"].as_array().unwrap().is_empty(), "{r}");
    // 지우려 해도 목록에 없으면 건너뛴다.
    let r = call(&mut ws, 3, "worktrees.clean", json!({"paths": [rel]})).await;
    assert_eq!(r["result"]["skipped"][0]["reason"], "not_listed", "{r}");
    assert!(s.wt().exists());

    // 카드를 끝내면 보인다. 다른 카드는 카드 문서를 지워 주인 없는 워크트리로 만든다.
    let r = call(
        &mut ws,
        4,
        "card.set_status",
        json!({"card": c, "status": "done"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    std::fs::remove_file(s.dir.join(&other).join("task.md")).unwrap();
    std::fs::write(s.wt().join("wip.txt"), "아직 커밋 안 함").unwrap();
    let r = call(&mut ws, 5, "worktrees.list", json!({})).await;
    let e = entry(&r, &rel).unwrap_or_else(|| panic!("{r}"));
    assert_eq!(e["reason"], "done");
    assert_eq!(e["card"], c);
    assert_eq!(e["repo"], "api");
    assert_eq!(e["dirty"], true);
    assert!(e["bytes"].as_u64().unwrap() > 0);
    assert!(e["branch"].as_str().unwrap().starts_with("jc/"), "{e}");
    let o = entry(&r, &other_rel).unwrap_or_else(|| panic!("{r}"));
    assert_eq!(o["reason"], "missing");
    assert_eq!(o["dirty"], false);
    assert!(r["result"]["total_bytes"].as_u64().unwrap() > 0);

    // 커밋하지 않은 변경이 있으면 force 없이는 지우지 않는다.
    let r = call(&mut ws, 6, "worktrees.clean", json!({"paths": [rel]})).await;
    assert_eq!(r["result"]["skipped"][0]["reason"], "dirty", "{r}");
    assert!(s.wt().exists());
    let branch = git(&s.wt(), &["rev-parse", "--abbrev-ref", "HEAD"]);
    let r = call(
        &mut ws,
        7,
        "worktrees.clean",
        json!({"paths": [rel], "force": true}),
    )
    .await;
    assert_eq!(r["result"]["removed"], json!([rel]), "{r}");
    assert!(!s.wt().exists());
    assert!(entry(&r, &rel).is_none(), "{r}");
    // 브랜치는 남는다(커밋한 일은 잃지 않는다). git 목록에서도 빠졌다.
    git(
        &s.src(),
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    );
    let listed = git(&s.src(), &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(&rel), "{listed}");
    let cleaned = global_kinds(&mut ws, 8, "worktrees.cleaned").await;
    assert_eq!(cleaned.len(), 1, "{cleaned:?}");
    assert_eq!(cleaned[0]["body"]["auto"], false);

    // 자동 정리: 날수가 지나지 않았으면 남기고, 지났으면 지운다.
    let r = call(&mut ws, 9, "worktrees.auto", json!({"days": 0})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(&mut ws, 10, "worktrees.auto", json!({"days": 7})).await;
    assert_eq!(r["result"]["auto_days"], 7, "{r}");
    assert!(r["result"]["removed"].as_array().unwrap().is_empty(), "{r}");
    assert!(s.dir.join(&other_rel).exists());
    // `touch -d`는 GNU에만 있으므로 수정 시각을 직접 열흘 전으로 돌린다(macOS도 같다).
    let ten_days_ago = std::time::SystemTime::now() - Duration::from_secs(10 * 24 * 3600);
    std::fs::File::open(s.dir.join(&other_rel))
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let r = call(&mut ws, 11, "worktrees.auto", json!({"days": 7})).await;
    assert_eq!(r["result"]["removed"], json!([other_rel]), "{r}");
    assert!(!s.dir.join(&other_rel).exists());
    let cleaned = global_kinds(&mut ws, 12, "worktrees.cleaned").await;
    assert_eq!(cleaned.last().unwrap()["body"]["auto"], true, "{cleaned:?}");
    // 끄면 설정에서 빠진다.
    let r = call(&mut ws, 13, "worktrees.auto", json!({"days": null})).await;
    assert!(r["result"]["auto_days"].is_null(), "{r}");
}
