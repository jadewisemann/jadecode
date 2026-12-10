//! 변경 줄 메모·커밋/푸시/PR·CI 되먹임·체크포인트·여러 에이전트 비교의 서버 쪽 계약. 깃발이 꺼져
//! 있으면 아무것도 바뀌지 않는 것도 본다.
//!
//! 실제 Claude Code 대신 작은 셸 스크립트를 띄운다: 턴마다 작업 폴더에 `agent-<n>.txt`를 쓰고
//! 결과 줄을 낸다. `gh`도 가짜다(PR 번호마다 `checks-<n>.json`·`view-<n>.json`·`comments-<n>.json`을 읽는다).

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

fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// 가짜 에이전트와 가짜 `gh`. `gh`의 답은 이 폴더의 파일에서 읽는다.
struct Fakes {
    claude: String,
    gh_dir: PathBuf,
}

fn fakes() -> &'static Fakes {
    static F: std::sync::OnceLock<Fakes> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let d = jc_core::short_temp_root("jcade");
        let claude = d.join("claude");
        write_exec(
            &claude,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"model\":\"m\",\"mcp_servers\":[{\"name\":\"jadecode\",\"status\":\"connected\"}],\"tools\":[]}'\n\
             n=0\n\
             while IFS= read -r line; do\n\
               n=$((n+1))\n\
               echo \"turn $n\" > \"agent-$n.txt\"\n\
               echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"num_turns\":1,\"session_id\":\"s\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}'\n\
             done\n",
        );
        let gh_dir = d.join("gh-data");
        std::fs::create_dir_all(&gh_dir).unwrap();
        let gh = d.join("gh");
        let data = gh_dir.display();
        write_exec(
            &gh,
            &format!(
                "#!/bin/sh\n\
                 D={data}\n\
                 echo \"$*\" >> $D/calls.log\n\
                 n=$(echo \"$*\" | sed -n 's#.*pulls*/\\([0-9]*\\).*#\\1#p')\n\
                 case \"$1 $2\" in\n\
                   '--version ') echo 'gh version 2.99.0'; exit 0;;\n\
                   'pr create') echo 'https://github.com/acme/api/pull/77'; exit 0;;\n\
                   'pr checks') cat $D/checks-$n.json 2>/dev/null || echo '[]'; exit 1;;\n\
                   'pr view') case \"$*\" in *reviews*) cat $D/view-$n.json 2>/dev/null || echo '{{\"reviews\":[]}}';; *) echo '{{\"state\":\"OPEN\",\"isDraft\":false,\"title\":\"PR\"}}';; esac; exit 0;;\n\
                   api*) cat $D/comments-$n.json 2>/dev/null || echo '[]'; exit 0;;\n\
                 esac\n\
                 exit 1\n"
            ),
        );
        std::env::set_var("JADECODE_GH", &gh);
        Fakes {
            claude: claude.display().to_string(),
            gh_dir,
        }
    })
}

struct Setup {
    dir: PathBuf,
    socket: PathBuf,
    card: String,
    remote: PathBuf,
    _t: tokio::task::JoinHandle<()>,
}

/// 프로젝트 p1(레포 api, 원격은 맨 저장소), 카드 하나(레포 api).
async fn setup_with(cfg_more: impl FnOnce(&mut ServerConfig)) -> Setup {
    let f = fakes();
    let dir = jc_core::short_temp_root("jca");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", Some("api")).unwrap();
    // 원본 레포와 원격.
    let src = dir.join("repository/api");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README.md"), "api\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "init"]);
    let remote = dir.join("remote.git");
    git(&dir, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&src, &["remote", "add", "origin", remote.to_str().unwrap()]);
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: "probe".into(),
            path: vec!["implement".into(), "verify".into()],
            repos: vec![RepoRef {
                repo: "api".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let card = format!("work/p1/{}", card.file_name().unwrap().to_string_lossy());
    let socket = dir.join(".jadecode/s.sock");
    let (root, sock) = (dir.clone(), socket.clone());
    let mut cfg = ServerConfig {
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        claude_bin: Some(f.claude.clone()),
        automation_tick: Duration::from_millis(100),
        ..Default::default()
    };
    cfg_more(&mut cfg);
    let t = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_| {}).await;
    });
    for _ in 0..300 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Setup {
        dir,
        socket,
        card,
        remote,
        _t: t,
    }
}

async fn setup() -> Setup {
    setup_with(|_| {}).await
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

async fn events(ws: &mut Ws, id: u64, topic: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": [topic], "limit": 200}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn events_until(
    ws: &mut Ws,
    id: u64,
    topic: &str,
    want: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let mut ev = vec![];
    for i in 0..200 {
        ev = events(ws, id * 1000 + i, topic).await;
        if want(&ev) {
            return ev;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ev
}

fn kinds<'a>(ev: &'a [Value], kind: &str) -> Vec<&'a Value> {
    ev.iter().filter(|e| e["kind"] == kind).collect()
}

fn topic(card: &str) -> String {
    jc_core::topic::card_topic(card)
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

fn refs(dir: &Path) -> String {
    git(dir, &["for-each-ref", "refs/jadecode"])
}

#[tokio::test(flavor = "multi_thread")]
async fn ade_flags_off_nothing_changes() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    let calls: Vec<(&str, Value)> = vec![
        (
            "card.notes_send",
            json!({"card": c, "notes": [{"file": "a", "line": 1, "text": "x"}]}),
        ),
        ("git.status", json!({"card": c})),
        ("git.draft", json!({"card": c})),
        ("git.commit", json!({"card": c, "message": "m"})),
        ("git.push", json!({"card": c})),
        ("git.pr", json!({"card": c})),
        ("ci.check", json!({"card": c})),
        ("ci.status", json!({"card": c})),
        ("checkpoints.list", json!({"card": c})),
        ("checkpoints.create", json!({"card": c})),
        ("checkpoints.restore", json!({"card": c, "n": 1})),
        ("bestof.start", json!({"card": c, "n": 2})),
        ("bestof.get", json!({"card": c})),
        ("bestof.pick", json!({"card": c, "k": 1})),
        ("bestof.cancel", json!({"card": c})),
    ];
    for (i, (m, p)) in calls.into_iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, m, p).await;
        refused(&r, "feature_off");
    }
    // 봇이 턴을 끝내도 체크포인트를 찍지 않는다.
    start_worker(&mut ws, 40, c).await;
    let ev = events_until(&mut ws, 41, &topic(c), |e| {
        !kinds(e, "instance.turn_end").is_empty()
    })
    .await;
    assert!(!kinds(&ev, "instance.turn_end").is_empty(), "{ev:?}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    let ev = events(&mut ws, 42, &topic(c)).await;
    for k in [
        "card.checkpoint",
        "card.diff_notes",
        "card.ci_feedback",
        "card.bestof_started",
    ] {
        assert!(kinds(&ev, k).is_empty(), "{k}: {ev:?}");
    }
    let wt = s.dir.join(c).join("api");
    assert!(wt.join("agent-1.txt").exists());
    assert_eq!(refs(&wt), "");
    assert!(!s.dir.join(".jadecode/ci_feedback.json").exists());
    assert!(!s.dir.join(".jadecode/bestof").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn checkpoints_follow_turns_and_restore() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "checkpoints", true).await;
    let inst = start_worker(&mut ws, 2, c).await;
    let ev = events_until(&mut ws, 3, &topic(c), |e| {
        !kinds(e, "card.checkpoint").is_empty()
    })
    .await;
    let cp = kinds(&ev, "card.checkpoint");
    assert_eq!(cp.len(), 1, "{ev:?}");
    assert_eq!(cp[0]["body"]["n"], 1);
    assert_eq!(cp[0]["body"]["turn"], 1);
    assert_eq!(cp[0]["body"]["instance"], inst.as_str());
    assert_eq!(cp[0]["body"]["repos"][0]["repo"], "api");
    // 다음 턴.
    let r = call(
        &mut ws,
        4,
        "instance.send",
        json!({"instance": inst, "text": "계속"}),
    )
    .await;
    assert_eq!(r["result"]["sent"], true, "{r}");
    let ev = events_until(&mut ws, 5, &topic(c), |e| {
        kinds(e, "card.checkpoint").len() >= 2
    })
    .await;
    assert_eq!(kinds(&ev, "card.checkpoint")[1]["body"]["n"], 2);
    let wt = s.dir.join(c).join("api");
    assert!(wt.join("agent-2.txt").exists());
    let r = call(&mut ws, 6, "checkpoints.list", json!({"card": c})).await;
    let list = r["result"]["checkpoints"].as_array().unwrap().clone();
    assert_eq!(list.len(), 2, "{r}");
    assert_eq!(list[0]["n"], 2);
    assert_eq!(list[1]["label"], "턴 1");
    // 바뀐 것이 없으면 찍지 않는다.
    let r = call(&mut ws, 7, "checkpoints.create", json!({"card": c})).await;
    assert_eq!(r["result"]["made"], false, "{r}");
    // 1로 되돌린다.
    let r = call(
        &mut ws,
        8,
        "checkpoints.restore",
        json!({"card": c, "n": 1}),
    )
    .await;
    assert_eq!(r["result"]["restored"]["n"], 1, "{r}");
    assert!(wt.join("agent-1.txt").exists());
    assert!(!wt.join("agent-2.txt").exists());
    let ev = events(&mut ws, 9, &topic(c)).await;
    assert_eq!(kinds(&ev, "card.checkpoint_restored").len(), 1);
    // 손으로 찍기: 바꾼 뒤에는 찍힌다.
    std::fs::write(wt.join("hand.txt"), "x").unwrap();
    let r = call(
        &mut ws,
        10,
        "checkpoints.create",
        json!({"card": c, "label": "손으로"}),
    )
    .await;
    assert_eq!(r["result"]["made"], true, "{r}");
    assert_eq!(r["result"]["checkpoint"]["n"], 3);
    let r = call(
        &mut ws,
        11,
        "checkpoints.restore",
        json!({"card": c, "n": 9}),
    )
    .await;
    refused(&r, "checkpoint");
}

#[tokio::test(flavor = "multi_thread")]
async fn diff_notes_go_to_the_worker() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "diff_notes", true).await;
    let r = call(
        &mut ws,
        2,
        "card.notes_send",
        json!({"card": c, "notes": []}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    // 떠 있는 봇이 없으면 워커를 띄워 보낸다.
    let r = call(
        &mut ws,
        3,
        "card.notes_send",
        json!({"card": c, "notes": [
            {"file": "src/a.rs", "line": 12, "side": "new", "code": "let x = 1;", "text": "이름을 바꿔 주세요"},
            {"file": "b.rs", "line": 3, "side": "old", "text": "  "},
        ]}),
    )
    .await;
    assert_eq!(r["result"]["count"], 1, "{r}");
    assert_eq!(r["result"]["delivered"], true, "{r}");
    let inst = r["result"]["instance"].as_str().unwrap().to_string();
    // 두 번째는 떠 있는 그 봇에게.
    let r = call(
        &mut ws,
        4,
        "card.notes_send",
        json!({"card": c, "notes": [{"file": "c.rs", "line": 1, "text": "또"}]}),
    )
    .await;
    assert_eq!(r["result"]["instance"], inst.as_str(), "{r}");
    let ev = events(&mut ws, 5, &topic(c)).await;
    let n = kinds(&ev, "card.diff_notes");
    assert_eq!(n.len(), 2, "{ev:?}");
    assert_eq!(n[0]["body"]["notes"][0]["file"], "src/a.rs");
    assert_eq!(n[0]["body"]["notes"][0]["text"], "이름을 바꿔 주세요");
}

#[tokio::test(flavor = "multi_thread")]
async fn git_actions_draft_commit_push_and_pr() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "git_actions", true).await;
    flag(&mut ws, 2, "pr_links", true).await;
    // 워크트리가 아직 없다.
    let r = call(&mut ws, 3, "git.status", json!({"card": c})).await;
    assert_eq!(r["result"]["repos"], json!([]), "{r}");
    let r = call(&mut ws, 4, "git.commit", json!({"card": c, "message": "m"})).await;
    refused(&r, "no_repo");
    // 워커가 워크트리를 열고 파일을 쓴다.
    start_worker(&mut ws, 5, c).await;
    let wt = s.dir.join(c).join("api");
    for _ in 0..200 {
        if wt.join("agent-1.txt").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let r = call(&mut ws, 6, "git.status", json!({"card": c})).await;
    let repo = &r["result"]["repos"][0];
    assert_eq!(repo["repo"], "api", "{r}");
    assert!(repo["branch"].as_str().unwrap().starts_with("jc/"), "{r}");
    assert_eq!(repo["upstream"], json!(null));
    assert!(repo["changes"].as_u64().unwrap() >= 1, "{r}");
    assert_eq!(repo["remote"], true);
    assert_eq!(r["result"]["gh"], true);
    let r = call(&mut ws, 7, "git.draft", json!({"card": c})).await;
    let msg = r["result"]["message"].as_str().unwrap().to_string();
    assert!(msg.starts_with("probe\n\n- agent-1.txt"), "{msg}");
    let r = call(&mut ws, 8, "git.commit", json!({"card": c, "message": " "})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(&mut ws, 9, "git.commit", json!({"card": c, "message": msg})).await;
    let sha = r["result"]["commits"][0]["sha"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), sha);
    assert_eq!(git(&wt, &["log", "-1", "--format=%s"]), "probe");
    let r = call(
        &mut ws,
        10,
        "git.commit",
        json!({"card": c, "message": "again"}),
    )
    .await;
    refused(&r, "nothing");
    let r = call(&mut ws, 11, "git.push", json!({"card": c})).await;
    assert_eq!(r["result"]["pushed"][0]["ok"], true, "{r}");
    let branch = r["result"]["pushed"][0]["branch"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        git(&s.remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        sha
    );
    let r = call(&mut ws, 12, "git.pr", json!({"card": c})).await;
    assert_eq!(r["result"]["created"], true, "{r}");
    assert_eq!(r["result"]["url"], "https://github.com/acme/api/pull/77");
    assert_eq!(r["result"]["pushed"], false, "이미 푸시했다: {r}");
    let log = std::fs::read_to_string(fakes().gh_dir.join("calls.log")).unwrap();
    assert!(
        log.lines()
            .any(|l| l.starts_with("pr create --title probe") && l.contains(&branch)),
        "{log}"
    );
    // PR 연결이 켜져 있으면 카드에 붙는다.
    let r = call(&mut ws, 13, "cards.meta", json!({})).await;
    assert_eq!(r["result"]["prs"][c]["number"], 77, "{r}");
    let ev = events(&mut ws, 14, &topic(c)).await;
    for k in ["card.git_committed", "card.git_pushed", "card.git_pr"] {
        assert_eq!(kinds(&ev, k).len(), 1, "{k}: {ev:?}");
    }
}

fn gh_data(n: u64, name: &str, v: Value) {
    std::fs::write(
        fakes().gh_dir.join(format!("{name}-{n}.json")),
        v.to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn ci_feedback_reads_checks_and_reviews_and_sends_once() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "ci_feedback", true).await;
    let r = call(&mut ws, 2, "ci.check", json!({"card": c})).await;
    refused(&r, "no_pr");
    flag(&mut ws, 3, "pr_links", true).await;
    let r = call(
        &mut ws,
        4,
        "card.set_pr",
        json!({"card": c, "url": "https://github.com/acme/api/pull/501"}),
    )
    .await;
    assert!(r["result"].is_object(), "{r}");
    gh_data(
        501,
        "checks",
        json!([
            {"name": "test", "state": "FAILURE", "bucket": "fail", "link": "https://ci/1"},
            {"name": "lint", "state": "SUCCESS", "bucket": "pass", "link": "https://ci/2"},
        ]),
    );
    gh_data(
        501,
        "view",
        json!({"reviews": [
            {"id": "R1", "author": {"login": "kim"}, "state": "CHANGES_REQUESTED", "body": "테스트를 더해 주세요"},
            {"id": "R2", "author": {"login": "lee"}, "state": "APPROVED", "body": "좋아요"},
        ]}),
    );
    gh_data(
        501,
        "comments",
        json!([{"id": 9, "user": {"login": "kim"}, "path": "src/a.rs", "line": 3, "body": "이름"}]),
    );
    let r = call(&mut ws, 5, "ci.status", json!({"card": c})).await;
    assert_eq!(r["result"]["last"], json!(null), "{r}");
    // 보기만.
    let r = call(&mut ws, 6, "ci.check", json!({"card": c})).await;
    assert_eq!(r["result"]["failed"], 1, "{r}");
    assert_eq!(r["result"]["new"], 3, "{r}");
    assert_eq!(r["result"]["sent"], false);
    assert_eq!(r["result"]["comments"].as_array().unwrap().len(), 2);
    // 보낸다.
    let r = call(&mut ws, 7, "ci.check", json!({"card": c, "send": true})).await;
    assert_eq!(r["result"]["delivered"], true, "{r}");
    // 같은 것은 다시 보내지 않는다.
    let r = call(&mut ws, 8, "ci.check", json!({"card": c, "send": true})).await;
    assert_eq!(r["result"]["new"], 0, "{r}");
    assert_eq!(r["result"]["sent"], false);
    let ev = events(&mut ws, 9, &topic(c)).await;
    let fb = kinds(&ev, "card.ci_feedback");
    assert_eq!(fb.len(), 1, "{ev:?}");
    assert_eq!(fb[0]["body"]["failed"], json!(["test"]));
    let items = fb[0]["body"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(
        items[2].as_str().unwrap().contains("`src/a.rs:3`"),
        "{items:?}"
    );
    let r = call(&mut ws, 10, "ci.status", json!({"card": c})).await;
    assert_eq!(r["result"]["last"]["failed"], 1, "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ci_feedback_polls_with_a_rate_limit() {
    let s = setup_with(|cfg| {
        cfg.ci_tick = Duration::from_millis(200);
        cfg.ci_min_gap = Duration::from_secs(3600);
    })
    .await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    gh_data(
        502,
        "checks",
        json!([{"name": "build", "bucket": "fail", "link": "https://ci/b1"}]),
    );
    flag(&mut ws, 1, "pr_links", true).await;
    call(
        &mut ws,
        2,
        "card.set_pr",
        json!({"card": c, "url": "https://github.com/acme/api/pull/502"}),
    )
    .await;
    // 깃발이 꺼져 있으면 돌지 않는다.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(kinds(&events(&mut ws, 3, &topic(c)).await, "card.ci_feedback").is_empty());
    flag(&mut ws, 4, "ci_feedback", true).await;
    let ev = events_until(&mut ws, 5, &topic(c), |e| {
        !kinds(e, "card.ci_feedback").is_empty()
    })
    .await;
    assert_eq!(kinds(&ev, "card.ci_feedback").len(), 1, "{ev:?}");
    // 새 실패가 와도 간격 안에서는 저절로 보내지 않는다.
    gh_data(
        502,
        "checks",
        json!([{"name": "build", "bucket": "fail", "link": "https://ci/b2"}]),
    );
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(
        kinds(&events(&mut ws, 6, &topic(c)).await, "card.ci_feedback").len(),
        1
    );
    // 사람이 누르면 바로 보낸다.
    let r = call(&mut ws, 7, "ci.check", json!({"card": c, "send": true})).await;
    assert_eq!(r["result"]["new"], 1, "{r}");
    assert_eq!(
        kinds(&events(&mut ws, 8, &topic(c)).await, "card.ci_feedback").len(),
        2
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn best_of_n_start_compare_pick_and_cancel() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "best_of_n", true).await;
    let r = call(&mut ws, 2, "bestof.start", json!({"card": c, "n": 1})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        3,
        "bestof.start",
        json!({"card": c, "attempts": [{"agent": "claude"}, {}], "prompt": "테스트도"}),
    )
    .await;
    let run = &r["result"]["run"];
    assert_eq!(run["status"], "running", "{r}");
    assert_eq!(run["attempts"].as_array().unwrap().len(), 2);
    let a1 = run["attempts"][0].clone();
    let a2 = run["attempts"][1].clone();
    assert!(a1["instance"].as_str().unwrap().starts_with("bo-1-"), "{r}");
    assert!(a2["branch"].as_str().unwrap().ends_with("-try2"), "{r}");
    let r = call(&mut ws, 4, "bestof.start", json!({"card": c, "n": 2})).await;
    refused(&r, "running");
    // 시도마다 따로 일한다.
    let d1 = s.dir.join(a1["dir"].as_str().unwrap()).join("api");
    let d2 = s.dir.join(a2["dir"].as_str().unwrap()).join("api");
    for _ in 0..200 {
        if d1.join("agent-1.txt").exists() && d2.join("agent-1.txt").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(d1.join("agent-1.txt").exists() && d2.join("agent-1.txt").exists());
    let card_wt = s.dir.join(c).join("api");
    assert!(card_wt.join("README.md").exists());
    assert!(!card_wt.join("agent-1.txt").exists());
    std::fs::write(d2.join("winner.txt"), "pick me\n").unwrap();
    let r = call(&mut ws, 5, "bestof.get", json!({"card": c})).await;
    let at = r["result"]["run"]["attempts"].as_array().unwrap().clone();
    assert_eq!(at.len(), 2, "{r}");
    assert!(
        at[0]["diff"].as_str().unwrap().contains("agent-1.txt"),
        "{r}"
    );
    assert!(!at[0]["diff"].as_str().unwrap().contains("winner.txt"));
    assert!(
        at[1]["diff"].as_str().unwrap().contains("winner.txt"),
        "{r}"
    );
    assert_eq!(at[1]["files"], 2);
    // 2를 고른다.
    let r = call(&mut ws, 6, "bestof.pick", json!({"card": c, "k": 2})).await;
    assert_eq!(r["result"]["k"], 2, "{r}");
    assert!(card_wt.join("winner.txt").exists());
    assert!(card_wt.join("agent-1.txt").exists());
    assert!(!d1.exists() && !d2.exists());
    let src = s.dir.join("repository/api");
    let branches = git(&src, &["branch", "--list"]);
    assert!(!branches.contains("-try"), "{branches}");
    let r = call(&mut ws, 7, "bestof.get", json!({"card": c})).await;
    assert_eq!(r["result"]["run"]["status"], "picked", "{r}");
    assert_eq!(r["result"]["run"]["winner"], 2);
    let ev = events(&mut ws, 8, &topic(c)).await;
    assert_eq!(kinds(&ev, "card.bestof_started").len(), 1);
    assert_eq!(kinds(&ev, "card.bestof_picked").len(), 1);
    // 다시 시작해 그만둔다. 카드 워크트리에 있던 것은 그대로다.
    let r = call(&mut ws, 9, "bestof.start", json!({"card": c, "n": 3})).await;
    assert_eq!(
        r["result"]["run"]["attempts"].as_array().unwrap().len(),
        3,
        "{r}"
    );
    let r = call(&mut ws, 10, "bestof.cancel", json!({"card": c})).await;
    assert_eq!(r["result"]["cancelled"], true, "{r}");
    assert!(card_wt.join("winner.txt").exists());
    assert!(!s
        .dir
        .join(".jadecode/attempts/p1")
        .read_dir()
        .map(|mut d| d.next().is_some())
        .unwrap_or(false));
    let r = call(&mut ws, 11, "bestof.pick", json!({"card": c, "k": 1})).await;
    refused(&r, "no_run");
    let branches = git(&src, &["branch", "--list"]);
    assert!(!branches.contains("-try"), "{branches}");
}
