//! 보고 고르는 기능(원본 출력 보기·사용량·이슈에서 시작)의 서버 쪽 계약.
//! 깃발이 꺼져 있으면 RPC가 거절하고, 원본 파일을 남기지 않으며 턴 끝 이벤트도 예전 그대로인 것을 본다.
//!
//! 실제 Claude Code 대신 작은 셸 스크립트를 띄운다: 첫 줄로 init을, 받은 줄마다 사용량이 든 결과를 낸다.
//! `gh`도 가짜(`JADECODE_GH`)다: `issue list`에 이슈 둘을 준다.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

struct Fakes {
    claude: String,
    gh_log: PathBuf,
}

fn fakes() -> &'static Fakes {
    static F: std::sync::OnceLock<Fakes> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        let d = jc_core::short_temp_root("jcis");
        let claude = d.join("claude");
        std::fs::write(
            &claude,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"model\":\"m\",\"mcp_servers\":[{\"name\":\"jadecode\",\"status\":\"connected\"}],\"tools\":[]}'\n\
             while IFS= read -r line; do\n\
               echo 'not json: tool chatter'\n\
               echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"num_turns\":1,\"session_id\":\"s\",\"total_cost_usd\":0.25,\"usage\":{\"input_tokens\":100,\"output_tokens\":20}}'\n\
             done\n",
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let gh = d.join("gh");
        let gh_log = d.join("gh.log");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> {log}\n\
                 case \"$1 $2\" in\n\
                   'issue list') echo '[{{\"number\":7,\"title\":\"결제 버튼이 두 번 눌린다\",\"body\":\"재현: 빠르게 두 번\",\"url\":\"https://github.com/acme/api/issues/7\",\"author\":{{\"login\":\"kim\"}},\"labels\":[{{\"name\":\"bug\"}}],\"updatedAt\":\"2026-12-01T00:00:00Z\"}},{{\"number\":9,\"title\":\"문서 오타\",\"body\":\"\",\"url\":\"https://github.com/acme/api/issues/9\",\"author\":{{\"login\":\"lee\"}},\"labels\":[],\"updatedAt\":\"\"}}]'; exit 0;;\n\
                 esac\n\
                 exit 1\n",
                log = gh_log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("JADECODE_GH", &gh);
        Fakes {
            claude: claude.display().to_string(),
            gh_log,
        }
    })
}

struct Setup {
    dir: PathBuf,
    socket: PathBuf,
    card: String,
    _t: tokio::task::JoinHandle<()>,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs([
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@example.com"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@example.com"),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

/// 프로젝트 p1(레포 api, 원격은 GitHub 주소), 카드 하나(레포 없음: 카드 폴더에서 돈다).
async fn setup() -> Setup {
    let f = fakes();
    let dir = jc_core::short_temp_root("jci");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", Some("api")).unwrap();
    let src = dir.join("repository/api");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    git(
        &src,
        &["remote", "add", "origin", "git@github.com:acme/api.git"],
    );
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: "probe".into(),
            path: vec!["implement".into()],
            ..Default::default()
        })
        .unwrap();
    let card = format!("work/p1/{}", card.file_name().unwrap().to_string_lossy());
    let socket = dir.join(".jadecode/s.sock");
    let (root, sock) = (dir.clone(), socket.clone());
    let cfg = ServerConfig {
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        claude_bin: Some(f.claude.clone()),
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
    Setup {
        dir,
        socket,
        card,
        _t: t,
    }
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

fn card_topic(card: &str) -> String {
    jc_core::topic::card_topic(card)
}

/// 카드 주제의 이벤트(오래된 것부터).
async fn card_events(ws: &mut Ws, id: u64, card: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": [card_topic(card)], "limit": 300}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// `kind` 이벤트가 `n`개 생길 때까지 기다린다.
async fn wait_kind(ws: &mut Ws, id: u64, card: &str, kind: &str, n: usize) -> Vec<Value> {
    for i in 0..200 {
        let ev: Vec<Value> = card_events(ws, id * 1000 + i, card)
            .await
            .into_iter()
            .filter(|e| e["kind"] == kind)
            .collect();
        if ev.len() >= n {
            return ev;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{kind} x{n} 이벤트가 오지 않았다");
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

#[tokio::test(flavor = "multi_thread")]
async fn insight_flags_off_nothing_changes() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    let calls: Vec<(&str, Value)> = vec![
        ("card.raw", json!({"card": c})),
        ("usage.get", json!({})),
        ("issues.list", json!({"project": "p1"})),
        (
            "issues.start",
            json!({"project": "p1", "key": "github:acme/api#7", "title": "x"}),
        ),
    ];
    for (i, (m, p)) in calls.into_iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, m, p).await;
        refused(&r, "feature_off");
    }
    // 카드를 만들지 않았다.
    let r = call(&mut ws, 20, "cards.list", json!({})).await;
    assert_eq!(
        r["result"]["cards"].as_array().map(Vec::len),
        Some(1),
        "{r}"
    );
    // 봇이 돌아도 원본 파일을 남기지 않고, 턴 끝 몸통에 시간이 붙지 않는다.
    let id = start_worker(&mut ws, 30, c).await;
    let ends = wait_kind(&mut ws, 31, c, "instance.turn_end", 1).await;
    assert!(ends[0]["body"].get("duration_ms").is_none(), "{}", ends[0]);
    assert_eq!(ends[0]["body"]["usage"]["input"], 100);
    let inst_dir = s.dir.join(".jadecode/instances").join(&id);
    assert!(inst_dir.is_dir());
    assert!(!inst_dir.join("stdout.log").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_output_records_stdout_and_serves_card_log() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "raw_output", true).await;
    let id = start_worker(&mut ws, 2, c).await;
    wait_kind(&mut ws, 3, c, "instance.turn_end", 1).await;
    let r = call(&mut ws, 4, "card.raw", json!({"card": c})).await;
    let res = &r["result"];
    assert_eq!(res["card"], c, "{r}");
    let kinds: Vec<&str> = res["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"instance.started"), "{kinds:?}");
    assert!(kinds.contains(&"instance.turn_end"), "{kinds:?}");
    let inst = &res["instances"][0];
    assert_eq!(inst["instance"], id.as_str(), "{r}");
    assert_eq!(inst["recorded"], true, "{r}");
    let lines: Vec<&str> = inst["stdout"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l[1].as_str().unwrap())
        .collect();
    // 해석하지 못한 줄도 그대로 남는다.
    assert!(
        lines.iter().any(|l| l.contains("\"subtype\":\"init\"")),
        "{lines:?}"
    );
    assert!(lines.contains(&"not json: tool chatter"), "{lines:?}");
    assert!(inst["stdout"][0][0].as_u64().unwrap() > 0);
    // 없는 카드는 거절한다.
    let r = call(&mut ws, 5, "card.raw", json!({"card": "work/p1/none"})).await;
    assert!(r.get("error").is_some(), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_meter_totals_turns_and_time() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "usage_meter", true).await;
    let id = start_worker(&mut ws, 2, c).await;
    wait_kind(&mut ws, 3, c, "instance.turn_end", 1).await;
    let r = call(
        &mut ws,
        4,
        "instance.send",
        json!({"instance": id, "text": "한 번 더"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let ends = wait_kind(&mut ws, 5, c, "instance.turn_end", 2).await;
    assert!(
        ends[0]["body"]["duration_ms"].as_u64().is_some(),
        "{}",
        ends[0]
    );
    let r = call(&mut ws, 6, "usage.get", json!({})).await;
    let u = &r["result"];
    assert_eq!(u["total"]["turns"], 2, "{r}");
    assert_eq!(u["total"]["tokens"], 240, "{r}");
    assert!((u["total"]["cost_usd"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    assert_eq!(u["cards"][c]["turns"], 2, "{r}");
    assert_eq!(u["projects"]["p1"]["instances"], 1, "{r}");
    let inst = &u["instances"][0];
    assert_eq!(inst["instance"], id.as_str());
    assert_eq!(inst["live"], true);
    assert_eq!(inst["bot"], "worker");
    // 다른 프로젝트로 거르면 비어 있다.
    let r = call(&mut ws, 7, "usage.get", json!({"project": "nope"})).await;
    assert_eq!(r["result"]["total"]["turns"], 0, "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn issue_import_lists_github_and_starts_a_card() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    flag(&mut ws, 1, "issue_import", true).await;
    let r = call(&mut ws, 2, "issues.list", json!({"project": "p1"})).await;
    let res = &r["result"];
    assert_eq!(res["sources"][0]["where"], "acme/api", "{r}");
    assert_eq!(res["sources"][0]["ok"], true, "{r}");
    let issues = res["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2, "{r}");
    assert_eq!(issues[0]["key"], "github:acme/api#7");
    assert_eq!(issues[0]["labels"][0], "bug");
    assert!(issues[0].get("card").is_none());
    let log = std::fs::read_to_string(&fakes().gh_log).unwrap();
    assert!(
        log.contains("issue list --repo acme/api --state open"),
        "{log}"
    );

    // 고친 제목·본문으로 카드를 만든다. 출처 링크가 붙는다.
    let r = call(
        &mut ws,
        3,
        "issues.start",
        json!({"project": "p1", "key": "github:acme/api#7", "title": "결제 버튼 두 번 눌림 막기",
               "body": "재현: 빠르게 두 번", "url": "https://github.com/acme/api/issues/7",
               "source": "github", "number": 7}),
    )
    .await;
    let card = r["result"]["card"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    assert_eq!(r["result"]["duplicate"], false);
    let task = std::fs::read_to_string(s.dir.join(&card).join("task.md")).unwrap();
    assert!(task.contains("결제 버튼 두 번 눌림 막기"), "{task}");
    assert!(task.contains("재현: 빠르게 두 번"), "{task}");
    assert!(
        task.contains("https://github.com/acme/api/issues/7"),
        "{task}"
    );
    let ev = wait_kind(&mut ws, 4, &card, "card.from_issue", 1).await;
    assert_eq!(ev[0]["body"]["key"], "github:acme/api#7");

    // 같은 이슈는 다시 만들지 않고, 목록에 카드가 붙는다.
    let r = call(
        &mut ws,
        5,
        "issues.start",
        json!({"project": "p1", "key": "github:acme/api#7", "title": "또"}),
    )
    .await;
    assert_eq!(r["result"]["duplicate"], true, "{r}");
    assert_eq!(r["result"]["card"], card.as_str());
    let r = call(&mut ws, 6, "issues.list", json!({"project": "p1"})).await;
    assert_eq!(r["result"]["issues"][0]["card"], card.as_str(), "{r}");
    assert!(r["result"]["issues"][1].get("card").is_none());
    // 빈 제목·없는 프로젝트는 거절한다.
    let r = call(
        &mut ws,
        7,
        "issues.start",
        json!({"project": "p1", "key": "k", "title": "  "}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    let r = call(&mut ws, 8, "issues.list", json!({"project": "nope"})).await;
    assert!(r.get("error").is_some(), "{r}");
}
