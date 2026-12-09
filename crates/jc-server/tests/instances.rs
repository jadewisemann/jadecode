//! 인스턴스·권한·봇 RPC의 서버 쪽 계약(실제 Claude Code는 안 띄운다).

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

/// 즉시 종료하는 더미 실행 파일(리눅스·macOS 공통). `/bin/false`는 macOS에 없다.
fn dud_bin() -> String {
    if cfg!(target_os = "macos") {
        "/usr/bin/true".to_string()
    } else {
        "/bin/true".to_string()
    }
}

async fn setup() -> (PathBuf, PathBuf, tokio::task::JoinHandle<()>, String) {
    setup_with(|_| dud_bin()).await
}

/// 가짜 claude: init(MCP 상태는 `mcp_status`)을 내고, 받은 stdin 줄을 `<name>.log`에 적고
/// 턴마다 result를 낸다. `--resume`으로 뜨면 `<name>.log.resume`에 적고 MCP는 연결됨이다.
/// 자기 pid는 `<log>.pids`에 남긴다. `__die__` 줄을 받으면 바로 끝난다(죽는 프로세스 흉내).
/// 실제 에이전트 없이 관리자 계약을 본다.
fn fake_claude(dir: &std::path::Path, name: &str, mcp_status: &str) -> String {
    let log = dir.join(format!("{name}.log"));
    let script = dir.join(format!("{name}.sh"));
    let body = format!(
        r#"#!/bin/sh
LOG="{log}"
STATUS="{mcp_status}"
case " $* " in *" --resume "*) LOG="$LOG.resume"; STATUS=connected;; esac
echo $$ >> "$LOG.pids"
echo '{{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{{"name":"jadecode","status":"'$STATUS'"}}],"tools":[]}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  case "$line" in *__die__*) exit 0;; esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1,"session_id":"s","usage":{{"input_tokens":1,"output_tokens":1}}}}'
done
"#,
        log = log.display()
    );
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

/// 워크스페이스(프로젝트 p1, 카드 하나)를 만든다. 카드 폴더 이름을 돌려준다.
fn init_workspace() -> (PathBuf, String) {
    // macOS 유닉스 소켓 경로 한도(104) 때문에 짧은 경로를 쓴다.
    let dir = jc_core::short_temp_root("jci");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", Some("api")).unwrap();
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: "probe".into(),
            path: vec!["implement".into(), "verify".into()],
            ..Default::default()
        })
        .unwrap();
    let card_dir = card.file_name().unwrap().to_string_lossy().to_string();
    (dir, card_dir)
}

fn server_config(socket: &std::path::Path, claude: String) -> ServerConfig {
    ServerConfig {
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.to_path_buf(),
        // 실제 claude를 띄우지 않도록 "아무것도 안 하는" 바이너리를 준다.
        // `/bin/false`는 macOS에 없으므로 이식 가능한 쪽을 쓴다.
        claude_bin: Some(claude),
        ..Default::default()
    }
}

async fn wait_socket(socket: &std::path::Path) {
    for _ in 0..300 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn setup_with(
    bin: impl FnOnce(&std::path::Path) -> String,
) -> (PathBuf, PathBuf, tokio::task::JoinHandle<()>, String) {
    let (dir, card_dir) = init_workspace();
    let socket = dir.join(".jadecode/s.sock");
    let root = dir.clone();
    let cfg = server_config(&socket, bin(&dir));
    let sock = socket.clone();
    let t = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_| {}).await;
    });
    wait_socket(&socket).await;
    (dir, socket, t, card_dir)
}

/// 정상 종료할 수 있는 서버(재시작 시험용).
struct Stoppable {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Stoppable {
    async fn start(dir: &std::path::Path) -> Self {
        let socket = dir.join(".jadecode/s.sock");
        let cfg = server_config(&socket, dud_bin());
        let (stop, rx) = tokio::sync::oneshot::channel::<()>();
        let (root, sock) = (dir.to_path_buf(), socket.clone());
        let task = tokio::spawn(async move {
            jc_server::serve_until(root, Bind::Unix(sock), cfg, |_| {}, async {
                let _ = rx.await;
            })
            .await
        });
        wait_socket(&socket).await;
        Self { stop, task }
    }

    /// 남은 줄을 확정하고 저장소를 닫을 때까지 기다린다.
    async fn stop(self) {
        let _ = self.stop.send(());
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .expect("server did not stop")
            .unwrap()
            .unwrap();
    }
}

async fn connect(
    socket: &std::path::Path,
) -> tokio_tungstenite::WebSocketStream<tokio::net::UnixStream> {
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

async fn call(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(20), ws.next())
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

#[tokio::test(flavor = "multi_thread")]
async fn bots_list_shows_four_default_bots() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(&mut ws, 1, "bots.list", json!({})).await;
    let names: Vec<String> = r["result"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["name"].as_str().unwrap().to_string())
        .collect();
    for n in ["orchestrator", "worker", "reviewer", "researcher"] {
        assert!(names.contains(&n.to_string()), "{names:?}");
    }
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_get_exposes_human_values() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(&mut ws, 1, "policy.get", json!({})).await;
    assert_eq!(r["result"]["policy"]["permission_timeout_min"], 25);
    assert_eq!(r["result"]["defaults"]["permission_timeout_min"], 25);
    let procs = r["result"]["defaults"]["human_procedures"]
        .as_array()
        .unwrap();
    assert!(procs.iter().any(|p| p == "merge_protected_branch"));
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn card_add_through_rpc_is_indexed() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "card.add",
        json!({"project":"p1","title":"via rpc","path":["implement","verify"]}),
    )
    .await;
    let path = r["result"]["path"].as_str().unwrap().to_string();
    assert!(path.starts_with("work/p1/via-rpc-"), "{path}");
    // 색인에 바로 보여야 한다(감시를 기다리지 않는다).
    let l = call(&mut ws, 2, "cards.list", json!({"project":"p1"})).await;
    let titles: Vec<String> = l["result"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["title"].as_str().unwrap().to_string())
        .collect();
    assert!(titles.contains(&"via rpc".to_string()), "{titles:?}");
    // 일지에도 사건이 남는다
    let tail = call(
        &mut ws,
        3,
        "events.tail",
        json!({"topics":["project/p1/card"],"limit":20}),
    )
    .await;
    let kinds: Vec<String> = tail["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"card.created".to_string()), "{kinds:?}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn project_add_is_idempotent_guard() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(&mut ws, 1, "project.add", json!({"name":"New Proj"})).await;
    assert_eq!(r["result"]["slug"], "new-proj");
    let again = call(&mut ws, 2, "project.add", json!({"name":"New Proj"})).await;
    assert_eq!(again["error"]["code"], 4000);
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn instances_list_empty_and_start_reports_error() {
    let (_d, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    let l = call(&mut ws, 1, "instances.list", json!({})).await;
    assert_eq!(l["result"]["instances"].as_array().unwrap().len(), 0);
    // 없는 봇 → 오류
    let bad = call(
        &mut ws,
        2,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"nope","card":card}),
    )
    .await;
    assert!(bad.get("error").is_some(), "{bad}");
    // 없는 카드 → 오류
    let bad2 = call(
        &mut ws,
        3,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":"zzz"}),
    )
    .await;
    assert_eq!(bad2["error"]["code"], -32602);
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_request_denies_when_no_instance() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "permission.request",
        json!({"instance":"nope","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t"}),
    )
    .await;
    // 인스턴스를 모르면 deny 계약으로 답한다(도구 오류가 아니라 거부).
    assert_eq!(r["result"]["behavior"], "deny", "{r}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_resolve_unknown_seq_is_refused() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "permission.resolve",
        json!({"request_seq":9999,"allow":true,"message":"x"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4000);
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn instance_start_with_dead_claude_fails_cleanly() {
    // claude 바이너리가 더미면 spawn은 되지만 init이 오지 않는다(정상: 이벤트로 남는다).
    let (_d, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card}),
    )
    .await;
    // 시작 자체는 받아들인다(프로세스는 떴다). 실패는 이벤트로 드러난다.
    assert!(r.get("result").is_some(), "{r}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let tail = call(
        &mut ws,
        2,
        "events.tail",
        json!({"topics":["project/p1/card"],"limit":30}),
    )
    .await;
    let kinds: Vec<String> = tail["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.iter().any(|k| k == "instance.started"), "{kinds:?}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn many_workspaces_do_not_collide() {
    // 병렬 테스트가 서로 다른 워크스페이스를 써야 한다(잠금 충돌 방지).
    let a = jc_core::short_temp_root("jcq");
    let b = jc_core::short_temp_root("jcq");
    assert_ne!(a, b);
    let (wa, _) = Workspace::init(&a, "a").unwrap();
    let (wb, _) = Workspace::init(&b, "b").unwrap();
    // 둘 다 동시에 쓸 수 있어야 한다.
    let mut sa = wa.store().unwrap();
    let mut sb = wb.store().unwrap();
    sa.append(vec![jc_core::NewEvent::new(
        "global",
        "x",
        serde_json::json!({}),
    )])
    .unwrap();
    sb.append(vec![jc_core::NewEvent::new(
        "global",
        "y",
        serde_json::json!({}),
    )])
    .unwrap();
}

/// 파일에 `needle`이 나타날 때까지 기다린다.
async fn wait_for_file(p: &std::path::Path, needle: &str, secs: u64) -> String {
    let t0 = std::time::Instant::now();
    loop {
        let s = std::fs::read_to_string(p).unwrap_or_default();
        if s.contains(needle) {
            return s;
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            panic!("{} has no {needle:?}: {s}", p.display());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn orchestrator_is_woken_after_journal_passes_500_events() {
    let (dir, socket, t, _card) = setup_with(|d| fake_claude(d, "orch", "connected")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"orchestrator","project":"p1","bot":"orchestrator","id":"o1"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let log = dir.join("orch.log");
    // 브리프가 들어갔고 깨우기 커서가 잡힐 때까지 기다린다.
    wait_for_file(&log, "[jadecode]", 10).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    // 깨우지 않는 이벤트로 일지를 500건 넘게 채운다.
    let n = 620u64;
    for i in 0..n {
        ws.send(Message::text(
            json!({"jsonrpc":"2.0","id":1000+i,"method":"events.append",
                   "params":{"topic":"project/p1/noise","kind":"instance.output","body":{"i":i}}})
            .to_string(),
        ))
        .await
        .unwrap();
    }
    let mut got = 0;
    while got < n {
        let msg = tokio::time::timeout(Duration::from_secs(20), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id")
                .and_then(|x| x.as_u64())
                .is_some_and(|x| x >= 1000)
            {
                got += 1;
            }
        }
    }
    let r = call(
        &mut ws,
        2,
        "events.append",
        json!({"topic":"project/p1/work/x","kind":"msg.ask",
               "body":{"question":"wake-me-please","actor":{"role":"worker","instance":"w9"}}}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    wait_for_file(&log, "wake-me-please", 10).await;
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn instance_start_rejects_path_traversal_names() {
    let (dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    // 봇 폴더 밖(작업 폴더에 심은 bot.toml)을 가리키는 봇 이름
    let evil = dir.join("work/p1/evil");
    std::fs::create_dir_all(&evil).unwrap();
    std::fs::write(
        evil.join("bot.toml"),
        "name = \"evil\"\nagent = \"claude\"\ninstructions = \"i.md\"\npolicy = \"default\"\nbin = \"/bin/true\"\n",
    )
    .unwrap();
    std::fs::write(evil.join("i.md"), "x").unwrap();
    for (i, bot) in ["../work/p1/evil", "/etc", "a/b", ".."].iter().enumerate() {
        let r = call(
            &mut ws,
            10 + i as u64,
            "instance.start",
            json!({"role":"worker","project":"p1","bot":bot,"card":card}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{bot}: {r}");
    }
    // 인스턴스 id로 워크스페이스 밖에 쓰지 못한다
    let r = call(
        &mut ws,
        20,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"../../outside"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(!dir.join("outside").exists());
    let l = call(&mut ws, 21, "instances.list", json!({})).await;
    assert_eq!(l["result"]["instances"].as_array().unwrap().len(), 0, "{l}");
    t.abort();
}

/// 요청을 한꺼번에 보내고(서버에서 동시에 돈다) 응답을 id 순으로 모은다.
async fn call_many(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    base: u64,
    method: &str,
    params: Vec<Value>,
) -> Vec<Value> {
    let n = params.len();
    for (i, p) in params.into_iter().enumerate() {
        ws.send(Message::text(
            json!({"jsonrpc":"2.0","id":base + i as u64,"method":method,"params":p}).to_string(),
        ))
        .await
        .unwrap();
    }
    let mut out = vec![Value::Null; n];
    let mut got = 0;
    while got < n {
        let msg = tokio::time::timeout(Duration::from_secs(20), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                if id >= base && id < base + n as u64 {
                    out[(id - base) as usize] = v;
                    got += 1;
                }
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_intake_add_and_triage_do_not_duplicate() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    // 같은 external_id를 동시에 넣어도 항목은 하나다
    let adds = call_many(
        &mut ws,
        100,
        "intake.add",
        (0..8)
            .map(|_| json!({"project":"p1","title":"같은 메시지","external_id":"slack:1.1"}))
            .collect(),
    )
    .await;
    let fresh = adds
        .iter()
        .filter(|r| r["result"]["duplicate"].as_bool() != Some(true))
        .count();
    assert_eq!(fresh, 1, "{adds:?}");
    let l = call(&mut ws, 1, "intake.list", json!({"project":"p1"})).await;
    let items = l["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{l}");
    let id = items[0]["id"].as_str().unwrap().to_string();

    // 동시에 분류해도 카드는 하나만 생긴다
    let before = call(&mut ws, 2, "cards.list", json!({"project":"p1"})).await["result"]["cards"]
        .as_array()
        .unwrap()
        .len();
    let tri = call_many(
        &mut ws,
        200,
        "intake.triage",
        (0..4)
            .map(|_| json!({"id": id, "decision":"card","brief":"고친다"}))
            .collect(),
    )
    .await;
    let ok = tri.iter().filter(|r| r.get("result").is_some()).count();
    assert_eq!(ok, 1, "{tri:?}");
    let after = call(&mut ws, 3, "cards.list", json!({"project":"p1"})).await["result"]["cards"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(after, before + 1);

    // 보관한 항목에는 회신하지 못한다
    let r = call(
        &mut ws,
        4,
        "intake.add",
        json!({"project":"p1","title":"메모"}),
    )
    .await;
    let mid = r["result"]["id"].as_str().unwrap().to_string();
    let r = call(
        &mut ws,
        5,
        "intake.triage",
        json!({"id": mid, "decision":"archive"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let r = call(&mut ws, 6, "intake.reply", json!({"id": mid, "text":"x"})).await;
    assert_eq!(r["error"]["data"]["reason"], "state", "{r}");
    t.abort();
}

/// 이벤트 꼬리에서 `kind`인 마지막 이벤트를 기다린다.
async fn wait_event(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    topic: &str,
    kind: &str,
    secs: u64,
) -> Value {
    let t0 = std::time::Instant::now();
    let mut id = 5000;
    loop {
        id += 1;
        let tail = call(ws, id, "events.tail", json!({"topics":[topic],"limit":200})).await;
        if let Some(e) = tail["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|e| e["kind"] == kind)
        {
            return e.clone();
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            panic!("no {kind} on {topic}: {tail}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn card_status(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    card: &str,
) -> String {
    let r = call(ws, 7000, "card.get", json!({"card": card})).await;
    r["result"]["status"].as_str().unwrap_or("").to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_is_resolved_and_stop_cancels_pending() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "wk", "connected")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w1"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let path = r["result"]["instance"]["card"]
        .as_str()
        .unwrap()
        .to_string();
    let topic = format!("project/p1/card/{}", path.trim_start_matches("work/p1/"));
    wait_for_file(&dir.join("wk.log"), "[jadecode]", 10).await;

    // 사람이 답하면 그 답이 돌아간다.
    let s2 = socket.clone();
    let asker = tokio::spawn(async move {
        let mut ws2 = connect(&s2).await;
        call(
            &mut ws2,
            1,
            "permission.request",
            json!({"instance":"w1","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t1"}),
        )
        .await
    });
    let ev = wait_event(&mut ws, &topic, "permission.requested", 10).await;
    let seq = ev["seq"].as_u64().unwrap();
    let r = call(
        &mut ws,
        2,
        "permission.resolve",
        json!({"request_seq": seq, "allow": true, "message": "ok"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "allow", "{d}");
    // 요청 seq가 없으면 인자 오류다(seq 0으로 찾지 않는다).
    let r = call(&mut ws, 3, "permission.resolve", json!({"allow": true})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");

    // 답을 기다리는 중에 인스턴스를 멈추면 대기는 거절로 끝나고 카드는 건드리지 않는다.
    let s3 = socket.clone();
    let asker = tokio::spawn(async move {
        let mut ws3 = connect(&s3).await;
        call(
            &mut ws3,
            1,
            "permission.request",
            json!({"instance":"w1","tool_name":"Bash","input":{"command":"rm -rf x"},"tool_use_id":"t2"}),
        )
        .await
    });
    // 두 번째 요청이 일지에 남은 뒤(첫 답의 "working"은 그보다 먼저 쓰였다) 카드가 사람 대기가 된다.
    let t0 = std::time::Instant::now();
    loop {
        let ev = wait_event(&mut ws, &topic, "permission.requested", 10).await;
        if ev["body"]["tool_use_id"] == "t2" {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "no second request");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    loop {
        if card_status(&mut ws, &path).await == "waiting_human" {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "card never waited");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let r = call(&mut ws, 4, "instance.stop", json!({"instance":"w1"})).await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "deny", "{d}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(card_status(&mut ws, &path).await, "waiting_human");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_cancels_pending_permission_and_resumes_work() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "dk", "connected")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w6"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let path = r["result"]["instance"]["card"]
        .as_str()
        .unwrap()
        .to_string();
    let topic = format!("project/p1/card/{}", path.trim_start_matches("work/p1/"));
    wait_for_file(&dir.join("dk.log"), "[jadecode]", 10).await;

    let s2 = socket.clone();
    let asker = tokio::spawn(async move {
        let mut ws2 = connect(&s2).await;
        call(
            &mut ws2,
            1,
            "permission.request",
            json!({"instance":"w6","tool_name":"Bash","input":{"command":"rm -rf x"},"tool_use_id":"t1"}),
        )
        .await
    });
    let t0 = std::time::Instant::now();
    while card_status(&mut ws, &path).await != "waiting_human" {
        assert!(t0.elapsed() < Duration::from_secs(10), "card never waited");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 프로세스가 죽고 같은 id로 다시 뜬다: 옛 대기는 시간 초과를 기다리지 않고 바로 끝난다.
    let r = call(
        &mut ws,
        2,
        "instance.send",
        json!({"instance":"w6","text":"__die__"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asker)
        .await
        .expect("waiter not cancelled on restart")
        .unwrap();
    assert_eq!(d["result"]["behavior"], "deny", "{d}");
    assert_eq!(d["result"]["message"], "instance restarted", "{d}");
    let ev = wait_event(&mut ws, &topic, "permission.resolved", 10).await;
    assert_eq!(ev["body"]["source"], "instance", "{ev}");
    // 거절이어도 다시 띄웠으면 작업 중이다. 카드 이벤트가 바뀐 상태를 그대로 적는다.
    let ev = wait_event(&mut ws, &topic, "card.permission_resolved", 10).await;
    assert_eq!(ev["body"]["allow"], false, "{ev}");
    assert_eq!(ev["body"]["to"], "working", "{ev}");
    // 카드는 막힘이 아니라 다시 작업 중이다.
    let t0 = std::time::Instant::now();
    loop {
        let st = card_status(&mut ws, &path).await;
        assert_ne!(st, "blocked");
        if st == "working" {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "card stuck: {st}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    wait_for_file(&dir.join("dk.log.resume"), "[jadecode]", 10).await;

    // 인스턴스는 살아 있고 새 프로세스의 권한 요청은 그대로 받는다.
    let s3 = socket.clone();
    let asker = tokio::spawn(async move {
        let mut ws3 = connect(&s3).await;
        call(
            &mut ws3,
            1,
            "permission.request",
            json!({"instance":"w6","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t2"}),
        )
        .await
    });
    let t0 = std::time::Instant::now();
    let seq = loop {
        let ev = wait_event(&mut ws, &topic, "permission.requested", 10).await;
        if ev["body"]["tool_use_id"] == "t2" {
            break ev["seq"].as_u64().unwrap();
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "no second request");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let r = call(
        &mut ws,
        3,
        "permission.resolve",
        json!({"request_seq": seq, "allow": true, "message": "ok"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "allow", "{d}");
    let r = call(&mut ws, 4, "instance.stop", json!({"instance":"w6"})).await;
    assert!(r.get("result").is_some(), "{r}");
    t.abort();
}

fn pid_alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_missing_restart_kills_old_process_and_rebriefs() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "mm", "failed")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w2"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    // 이어 붙인 프로세스가 지시(브리프)를 받는다.
    wait_for_file(&dir.join("mm.log.resume"), "[jadecode]", 15).await;
    let first = std::fs::read_to_string(dir.join("mm.log.pids")).unwrap();
    let first = first.lines().next().unwrap().trim().to_string();
    let second = std::fs::read_to_string(dir.join("mm.log.resume.pids")).unwrap();
    let second = second.lines().next().unwrap().trim().to_string();
    // 옛 프로세스는 끝났고 새 프로세스만 산다(한 폴더에 둘이 일하지 않는다).
    assert!(!pid_alive(&first), "old pid {first} still alive");
    assert!(pid_alive(&second), "new pid {second} not alive");
    let l = call(&mut ws, 2, "instances.list", json!({})).await;
    assert_eq!(
        l["result"]["instances"][0]["pid"].to_string(),
        second,
        "{l}"
    );
    let r = call(&mut ws, 3, "instance.stop", json!({"instance":"w2"})).await;
    assert!(r.get("result").is_some(), "{r}");
    assert!(!pid_alive(&second));
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn instance_that_gives_up_is_removed_and_id_reusable() {
    // 한 번 뜨면 스스로를 지우고 끝나는 실행 파일: 재시작이 실패해 인스턴스 루프가 끝난다.
    let (dir, socket, t, card) = setup_with(|d| {
        let p = d.join("gone.sh");
        std::fs::write(&p, "#!/bin/sh\nrm -f \"$0\"\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    })
    .await;
    let mut ws = connect(&socket).await;
    let start = json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w3"});
    let r = call(&mut ws, 1, "instance.start", start.clone()).await;
    assert!(r.get("result").is_some(), "{r}");
    let t0 = std::time::Instant::now();
    loop {
        let l = call(&mut ws, 2, "instances.list", json!({})).await;
        if l["result"]["instances"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(15), "never removed: {l}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // 같은 id로 다시 띄울 수 있다.
    std::fs::write(dir.join("gone.sh"), "#!/bin/sh\nexec cat >/dev/null\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.join("gone.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = call(&mut ws, 3, "instance.start", start).await;
    assert!(r.get("result").is_some(), "{r}");
    let r = call(&mut ws, 4, "instance.stop", json!({"instance":"w3"})).await;
    assert!(r.get("result").is_some(), "{r}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_instance_does_not_freeze_the_manager() {
    // 잠깐 살다 죽기를 되풀이하는 실행 파일: 인스턴스 태스크가 재시작 대기에 머문다.
    let (_dir, socket, t, card) = setup_with(|d| {
        let p = d.join("flaky.sh");
        std::fs::write(&p, "#!/bin/sh\nsleep 0.2\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    })
    .await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w4"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    tokio::time::sleep(Duration::from_millis(2400)).await;
    // 재시작을 기다리는 인스턴스에 턴을 보낸다(답은 늦게 온다).
    let s2 = socket.clone();
    let sender = tokio::spawn(async move {
        let mut ws2 = connect(&s2).await;
        call(
            &mut ws2,
            1,
            "instance.send",
            json!({"instance":"w4","text":"hello"}),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    // 그동안에도 목록·권한 요청은 바로 답한다.
    for i in 0..3 {
        let t0 = std::time::Instant::now();
        let l = call(&mut ws, 10 + i, "instances.list", json!({})).await;
        assert!(l.get("result").is_some(), "{l}");
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "instances.list took {:?}",
            t0.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let r = call(&mut ws, 20, "instance.stop", json!({"instance":"w4"})).await;
    assert!(r.get("result").is_some(), "{r}");
    sender.abort();
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_spawn_frees_the_id_before_replying() {
    let (_dir, socket, t, card) = setup_with(|d| d.join("missing-bin").display().to_string()).await;
    let mut ws = connect(&socket).await;
    let start = json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w5"});
    for i in 0..2 {
        let r = call(&mut ws, 1 + i, "instance.start", start.clone()).await;
        let msg = r["error"]["message"].as_str().unwrap_or("").to_string();
        assert!(!msg.contains("instance exists"), "{r}");
        assert!(r.get("error").is_some(), "{r}");
        let l = call(&mut ws, 10 + i, "instances.list", json!({})).await;
        assert_eq!(l["result"]["instances"].as_array().unwrap().len(), 0, "{l}");
    }
    t.abort();
}

/// 봇이 `from`을 밝혀 보낸 말은 사람 말(`msg.human`)로 남기지 않는다.
/// 대신 받는 쪽 주제를 돌려줘 MCP 도구가 그 주제(카드 대화)에 한 번 남기게 한다.
#[tokio::test(flavor = "multi_thread")]
async fn bot_sends_are_not_journaled_as_human() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "hm", "connected")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w7"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let path = r["result"]["instance"]["card"]
        .as_str()
        .unwrap()
        .to_string();
    let topic = format!("project/p1/card/{}", path.trim_start_matches("work/p1/"));
    wait_for_file(&dir.join("hm.log"), "[jadecode]", 10).await;
    let sends = [
        json!({"instance":"w7","text":"from-orch","from":"orchestrator"}),
        json!({"instance":"w7","text":"from-human"}),
        json!({"instance":"w7","text":"from-human-2","from":"human"}),
    ];
    for (i, p) in sends.iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, "instance.send", p.clone()).await;
        assert!(r.get("result").is_some(), "{r}");
        // 받는 워커의 카드 주제를 알려 준다.
        assert_eq!(r["result"]["topic"], topic.as_str(), "{r}");
    }
    // 세 말 모두 인스턴스에는 닿는다.
    wait_for_file(&dir.join("hm.log"), "from-human-2", 10).await;
    let log = std::fs::read_to_string(dir.join("hm.log")).unwrap();
    assert!(log.contains("from-orch"), "{log}");
    let tail = call(
        &mut ws,
        20,
        "events.tail",
        json!({"topics":[topic],"limit":200}),
    )
    .await;
    let human: Vec<&str> = tail["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "msg.human")
        .map(|e| e["body"]["text"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(human, ["from-human", "from-human-2"], "{tail}");
    // 카드 없는 오케스트레이터에게 보내면 프로젝트 주제를 알려 준다.
    let r = call(
        &mut ws,
        25,
        "instance.start",
        json!({"role":"orchestrator","project":"p1","bot":"orchestrator","id":"o7"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let r = call(
        &mut ws,
        26,
        "instance.send",
        json!({"instance":"o7","text":"done","from":"worker"}),
    )
    .await;
    assert_eq!(r["result"]["topic"], "project/p1", "{r}");
    for (i, inst) in ["w7", "o7"].iter().enumerate() {
        let r = call(
            &mut ws,
            30 + i as u64,
            "instance.stop",
            json!({"instance":inst}),
        )
        .await;
        assert!(r.get("result").is_some(), "{r}");
    }
    t.abort();
}

async fn pending_seqs(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    id: u64,
) -> Vec<(u64, String)> {
    let r = call(ws, id, "permissions.pending", json!({})).await;
    let evs = r["result"]["events"].as_array().expect("events");
    assert!(
        evs.iter().all(|e| e["kind"] == "permission.requested"),
        "{r}"
    );
    evs.iter()
        .map(|e| {
            (
                e["seq"].as_u64().unwrap(),
                e["body"]["tool_use_id"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// `permissions.pending`은 답이 없는 요청만 돌려준다(답한 것·멈춘 인스턴스의 것은 빠진다).
#[tokio::test(flavor = "multi_thread")]
async fn permissions_pending_lists_only_unresolved_requests() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "pp", "connected")).await;
    let mut ws = connect(&socket).await;
    assert!(pending_seqs(&mut ws, 1).await.is_empty());
    let r = call(
        &mut ws,
        2,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w8"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    wait_for_file(&dir.join("pp.log"), "[jadecode]", 10).await;
    let ask = |tuid: &'static str| {
        let s = socket.clone();
        tokio::spawn(async move {
            let mut c = connect(&s).await;
            call(
                &mut c,
                1,
                "permission.request",
                json!({"instance":"w8","tool_name":"Bash","input":{"command":tuid},"tool_use_id":tuid}),
            )
            .await
        })
    };
    let a1 = ask("t1");
    let a2 = ask("t2");
    let t0 = std::time::Instant::now();
    let seqs = loop {
        let s = pending_seqs(&mut ws, 3).await;
        if s.len() == 2 {
            break s;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "requests not pending: {s:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let t1 = seqs.iter().find(|(_, u)| u == "t1").unwrap().0;
    let t2 = seqs.iter().find(|(_, u)| u == "t2").unwrap().clone();
    let r = call(
        &mut ws,
        4,
        "permission.resolve",
        json!({"request_seq": t1, "allow": true, "message": "ok"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), a1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "allow", "{d}");
    // 답한 요청은 `permission.resolved`가 일지에 들어간 뒤로 목록에서 빠진다.
    let t0 = std::time::Instant::now();
    while pending_seqs(&mut ws, 5).await != [t2.clone()] {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "resolved request still pending"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 인스턴스를 멈추면 남은 요청도 빠진다.
    let r = call(&mut ws, 6, "instance.stop", json!({"instance":"w8"})).await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), a2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "deny", "{d}");
    assert!(pending_seqs(&mut ws, 7).await.is_empty());
    t.abort();
}

/// `topic` 아래에서 `kind`이고 `pick`이 맞는 첫 이벤트를 기다린다.
async fn wait_event_where(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    topic: &str,
    kind: &str,
    pick: impl Fn(&Value) -> bool,
    secs: u64,
) -> Value {
    let t0 = std::time::Instant::now();
    loop {
        let tail = call(
            ws,
            8000,
            "events.tail",
            json!({"topics":[topic],"limit":200}),
        )
        .await;
        if let Some(e) = tail["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == kind && pick(e))
        {
            return e.clone();
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            panic!("no {kind} on {topic}: {tail}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `instance.started`는 프로젝트를 적는다. 화면은 이 줄만 보고 살아 있는 인스턴스의 프로젝트를 안다.
#[tokio::test(flavor = "multi_thread")]
async fn instance_started_records_project() {
    let (_d, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    let starts = [
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w10"}),
        json!({"role":"orchestrator","project":"p1","bot":"orchestrator","id":"o10"}),
    ];
    for (i, p) in starts.iter().enumerate() {
        let r = call(&mut ws, 1 + i as u64, "instance.start", p.clone()).await;
        assert!(r.get("result").is_some(), "{r}");
    }
    for inst in ["w10", "o10"] {
        let ev = wait_event_where(
            &mut ws,
            "project/p1",
            "instance.started",
            |e| e["body"]["instance"] == inst,
            10,
        )
        .await;
        assert_eq!(ev["body"]["project"], "p1", "{ev}");
    }
    t.abort();
}

/// 사람이 답하면 `card.permission_resolved`가 바뀐 카드 상태(`to`)를 적는다.
#[tokio::test(flavor = "multi_thread")]
async fn permission_resolved_card_event_records_new_status() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "pr", "connected")).await;
    let mut ws = connect(&socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":card,"id":"w11"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let path = format!("work/p1/{card}");
    let topic = format!("project/p1/card/{card}");
    wait_for_file(&dir.join("pr.log"), "[jadecode]", 10).await;
    let s2 = socket.clone();
    let asker = tokio::spawn(async move {
        let mut c = connect(&s2).await;
        call(
            &mut c,
            1,
            "permission.request",
            json!({"instance":"w11","tool_name":"Bash","input":{"command":"rm -rf x"},"tool_use_id":"t1"}),
        )
        .await
    });
    let t0 = std::time::Instant::now();
    while card_status(&mut ws, &path).await != "waiting_human" {
        assert!(t0.elapsed() < Duration::from_secs(10), "card never waited");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ev = wait_event(&mut ws, &topic, "permission.requested", 10).await;
    let seq = ev["seq"].as_u64().unwrap();
    let r = call(
        &mut ws,
        2,
        "permission.resolve",
        json!({"request_seq": seq, "allow": false, "message": "no"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "deny", "{d}");
    let ev = wait_event(&mut ws, &topic, "card.permission_resolved", 10).await;
    assert_eq!(ev["body"]["request_seq"], seq, "{ev}");
    assert_eq!(ev["body"]["to"], "blocked", "{ev}");
    assert_eq!(card_status(&mut ws, &path).await, "blocked");
    let r = call(&mut ws, 3, "instance.stop", json!({"instance":"w11"})).await;
    assert!(r.get("result").is_some(), "{r}");
    t.abort();
}

/// 재시작 정리가 사람 대기 카드를 막힘으로 돌릴 때도 `to`를 적는다.
#[tokio::test(flavor = "multi_thread")]
async fn restart_sweep_card_event_records_new_status() {
    let (dir, card) = init_workspace();
    let path = format!("work/p1/{card}");
    let topic = format!("project/p1/card/{card}");
    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    // 지난 실행이 남긴 모양: 카드에서 일하던 인스턴스와 답이 없는 요청, 사람 대기 카드.
    let appends = [
        json!({"topic": topic, "kind":"instance.started",
               "body":{"instance":"wz","role":"worker","card":path}}),
        json!({"topic": topic, "kind":"permission.requested",
               "body":{"instance":"wz","tool":"Bash","tool_use_id":"t","input":{},"mode":"ask_human"}}),
    ];
    for (i, p) in appends.iter().enumerate() {
        let r = call(&mut ws, 1 + i as u64, "events.append", p.clone()).await;
        assert!(r.get("result").is_some(), "{r}");
    }
    let r = call(
        &mut ws,
        5,
        "card.set_status",
        json!({"card": path, "status": "waiting_human"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    drop(ws);
    server.stop().await;

    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let ev = wait_event(&mut ws, &topic, "card.permission_resolved", 10).await;
    assert_eq!(ev["body"]["source"], "restart", "{ev}");
    assert_eq!(ev["body"]["to"], "blocked", "{ev}");
    assert_eq!(card_status(&mut ws, &path).await, "blocked");
    drop(ws);
    server.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 가짜 claude로 오케스트레이터 `id`를 띄우고 브리프를 받아 깨우기 커서가 잡힐 때까지 기다린다.
async fn start_orchestrator(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    log: &std::path::Path,
    id: &str,
) {
    let r = call(
        ws,
        1,
        "instance.start",
        json!({"role":"orchestrator","project":"p1","bot":"orchestrator","id":id}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    wait_for_file(log, "[jadecode]", 10).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
}

/// 오케스트레이터에게 넣은 깨우기 다이제스트들.
async fn wake_digests(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    instance: &str,
) -> Vec<Value> {
    let topic = format!("instance/{instance}");
    let tail = call(
        ws,
        8100,
        "events.tail",
        json!({"topics":[topic],"limit":200}),
    )
    .await;
    tail["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "instance.wake_digest")
        .cloned()
        .collect()
}

/// 다이제스트가 `n`개가 될 때까지 기다리고, 조금 더 기다려도 늘지 않는지 본다.
async fn exactly_digests(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    instance: &str,
    n: usize,
) -> Vec<Value> {
    let t0 = std::time::Instant::now();
    while wake_digests(ws, instance).await.len() < n {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "digest never written"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let d = wake_digests(ws, instance).await;
    assert_eq!(d.len(), n, "{d:?}");
    d
}

/// 막힌 보고(`msg.report{status:blocked}`)는 오케스트레이터를 한 번 깨운다.
/// 자동 보고와 진행 보고는 깨우지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn blocked_report_wakes_orchestrator_once() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "ob", "connected")).await;
    let mut ws = connect(&socket).await;
    let log = dir.join("ob.log");
    start_orchestrator(&mut ws, &log, "o1").await;
    let topic = format!("project/p1/card/{card}");
    let actor = json!({"role":"worker","instance":"w9","card":format!("work/p1/{card}")});
    let reports = [
        json!({"status":"blocked","summary":"auto-blocked","auto":true,"actor":actor}),
        json!({"status":"progress","summary":"just-progress","actor":actor}),
        json!({"status":"blocked","summary":"really-blocked","actor":actor}),
    ];
    for (i, b) in reports.iter().enumerate() {
        let r = call(
            &mut ws,
            10 + i as u64,
            "events.append",
            json!({"topic": topic, "kind":"msg.report", "body": b}),
        )
        .await;
        assert!(r.get("result").is_some(), "{r}");
    }
    let text = wait_for_file(&log, "really-blocked", 10).await;
    let d = exactly_digests(&mut ws, "o1", 1).await;
    assert_eq!(d[0]["body"]["events"], 1, "{d:?}");
    let text = std::fs::read_to_string(&log).unwrap_or(text);
    assert!(!text.contains("auto-blocked"), "{text}");
    assert!(!text.contains("just-progress"), "{text}");
    t.abort();
}

/// 자동 보고가 쪽(500)보다 많이 쌓여도 그 뒤 질문 하나로 정확히 한 번 깨운다(다이제스트 이벤트 1건).
#[tokio::test(flavor = "multi_thread")]
async fn auto_reports_do_not_crowd_out_a_wake() {
    let (dir, socket, t, card) = setup_with(|d| fake_claude(d, "oa", "connected")).await;
    let mut ws = connect(&socket).await;
    let log = dir.join("oa.log");
    start_orchestrator(&mut ws, &log, "o1").await;
    let topic = format!("project/p1/card/{card}");
    let actor = json!({"role":"worker","instance":"w9","card":format!("work/p1/{card}")});
    // 600건(쪽 500보다 많이)을 50건씩 보낸다. 답을 읽지 않고 다 보내면 소켓 버퍼가 차 멈춘다.
    for chunk in 0..12u64 {
        let params = (0..50)
            .map(|i| {
                json!({"topic":topic,"kind":"msg.report",
                       "body":{"status":"progress","summary":format!("auto-{chunk}-{i}"),
                               "auto":true,"actor":actor}})
            })
            .collect();
        let rs = call_many(&mut ws, 1000 + chunk * 50, "events.append", params).await;
        assert!(rs.iter().all(|r| r.get("result").is_some()), "{rs:?}");
    }
    let r = call(
        &mut ws,
        2,
        "events.append",
        json!({"topic":topic,"kind":"msg.ask",
               "body":{"question":"after-the-flood","actor":actor}}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    wait_for_file(&log, "after-the-flood", 10).await;
    let d = exactly_digests(&mut ws, "o1", 1).await;
    assert_eq!(d[0]["body"]["events"], 1, "{d:?}");
    assert_eq!(d[0]["body"]["upto"], r["result"]["seqs"][0], "{d:?}");
    t.abort();
}

/// 도구 없이 끝난 턴의 자동 보고는 보낸 인스턴스의 역할을 적는다(오케스트레이터를 워커로 적지 않는다).
#[tokio::test(flavor = "multi_thread")]
async fn auto_report_actor_uses_instance_role() {
    let (dir, socket, t, _card) = setup_with(|d| fake_claude(d, "or", "connected")).await;
    let mut ws = connect(&socket).await;
    start_orchestrator(&mut ws, &dir.join("or.log"), "o1").await;
    let ev = wait_event_where(
        &mut ws,
        "project/p1",
        "msg.report",
        |e| e["body"]["actor"]["instance"] == "o1",
        10,
    )
    .await;
    assert_eq!(ev["body"]["auto"], true, "{ev}");
    assert_eq!(ev["body"]["actor"]["role"], "orchestrator", "{ev}");
    t.abort();
}

/// `project.add`가 만든 프로젝트면 이름이 64자를 넘어도 `instance.start`가 받는다(slug 규칙 하나).
#[tokio::test(flavor = "multi_thread")]
async fn instance_start_accepts_long_project_slug() {
    let (_d, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    let name = "p".repeat(65);
    let r = call(&mut ws, 1, "project.add", json!({"name": name})).await;
    let slug = r["result"]["slug"].as_str().expect("slug").to_string();
    assert_eq!(slug.len(), 65, "{r}");
    let r = call(
        &mut ws,
        2,
        "instance.start",
        json!({"role":"orchestrator","project":slug,"bot":"orchestrator","id":"o12"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    assert_eq!(r["result"]["instance"]["project"], slug.as_str(), "{r}");
    // slug 규칙 밖의 이름은 여전히 거절한다.
    let r = call(
        &mut ws,
        3,
        "instance.start",
        json!({"role":"orchestrator","project":"my.proj","bot":"orchestrator","id":"o13"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    t.abort();
}

/// 재시작 정리가 남긴 `permission.resolved` 중 이 요청에 대한 것.
async fn restart_answer(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>,
    topic: &str,
    seq: u64,
) -> Value {
    wait_event_where(
        ws,
        topic,
        "permission.resolved",
        |e| e["body"]["request_seq"] == seq && e["body"]["source"] == "restart",
        10,
    )
    .await
}

/// `request_seq` 없는 `permission.resolved` 한 줄이 있어도 재시작 정리는 답 없는 요청을 닫는다
/// (NOT IN 안의 NULL 하나가 정리 전체를 막았다).
#[tokio::test(flavor = "multi_thread")]
async fn restart_sweep_ignores_resolved_without_request_seq() {
    let (dir, card) = init_workspace();
    let topic = format!("project/p1/card/{card}");
    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let r = call(
        &mut ws,
        1,
        "events.append",
        json!({"topic": topic, "kind":"permission.requested",
               "body":{"instance":"gone","tool":"Bash","tool_use_id":"t","input":{},"mode":"ask_human"}}),
    )
    .await;
    let seq = r["result"]["seqs"][0].as_u64().expect("seq");
    let r = call(
        &mut ws,
        2,
        "events.append",
        json!({"topic": topic, "kind":"permission.resolved",
               "body":{"instance":"x","tool":"Bash","decision":"deny","source":"human"}}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    drop(ws);
    server.stop().await;

    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let ev = restart_answer(&mut ws, &topic, seq).await;
    assert_eq!(ev["body"]["decision"], "deny", "{ev}");
    assert!(pending_seqs(&mut ws, 9).await.is_empty());
    drop(ws);
    server.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 문자열로 적힌 `request_seq` 답도 요청을 닫은 것으로 본다. 재시작 정리가 같은 요청에
/// 답을 한 번 더 쓰면 안 된다(옛 정리 질의의 CAST와 같게).
/// "N"은 친화성만으로도 닫히지만 "Nx"는 CAST가 있어야 닫힌다.
#[tokio::test(flavor = "multi_thread")]
async fn restart_sweep_treats_string_request_seq_as_resolved() {
    let (dir, card) = init_workspace();
    let topic = format!("project/p1/card/{card}");
    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let mut id = 0;
    for tail in ["", "x"] {
        id += 1;
        let r = call(
            &mut ws,
            id,
            "events.append",
            json!({"topic": topic, "kind":"permission.requested",
                   "body":{"instance":"gone","tool":"Bash","tool_use_id":"t","input":{},"mode":"ask_human"}}),
        )
        .await;
        let seq = r["result"]["seqs"][0].as_u64().expect("seq");
        id += 1;
        let r = call(
            &mut ws,
            id,
            "events.append",
            json!({"topic": topic, "kind":"permission.resolved",
                   "body":{"instance":"gone","tool":"Bash","decision":"allow","source":"human",
                           "request_seq": format!("{seq}{tail}")}}),
        )
        .await;
        assert!(r.get("result").is_some(), "{r}");
    }
    assert!(pending_seqs(&mut ws, 10).await.is_empty());
    drop(ws);
    server.stop().await;

    // 정리는 소켓을 열기 전에 끝나므로 연결된 뒤 꼬리에 없으면 쓰지 않은 것이다.
    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let tail = call(
        &mut ws,
        11,
        "events.tail",
        json!({"topics":[topic],"limit":200}),
    )
    .await;
    let answers: Vec<&Value> = tail["result"]["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|e| e["kind"] == "permission.resolved")
        .collect();
    assert_eq!(answers.len(), 2, "{tail}");
    assert!(
        answers.iter().all(|e| e["body"]["source"] == "human"),
        "{tail}"
    );
    assert!(pending_seqs(&mut ws, 12).await.is_empty());
    drop(ws);
    server.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 죽기 직전 일지에만 들어가고 색인에는 아직 없던 요청도 재시작 정리가 닫는다
/// (복구가 색인을 채운 뒤에 정리한다).
#[tokio::test(flavor = "multi_thread")]
async fn restart_sweep_closes_request_written_just_before_a_crash() {
    let (dir, card) = init_workspace();
    let topic = format!("project/p1/card/{card}");
    let (seq, index_seq) = {
        let (st, _, _) = jc_core::store::Store::open(&dir, jc_core::store::Fsync::Always).unwrap();
        (st.last_seq() + 1, st.last_seq())
    };
    // 일지 쓰기·fsync는 끝났고 색인 커밋 전에 죽은 모양: 일지가 색인 last_seq보다 앞선다.
    let line = json!({"seq": seq, "ts": 1, "topic": topic, "kind": "permission.requested",
        "body": {"instance":"gone","tool":"Bash","tool_use_id":"t","input":{},"mode":"ask_human"}});
    let journal = dir.join(jc_core::topic::journal_for_topic(&topic).unwrap());
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal)
        .unwrap();
    use std::io::Write;
    writeln!(f, "{line}").unwrap();
    drop(f);
    let conn = rusqlite::Connection::open(jc_core::index::index_path(&dir)).unwrap();
    let meta: i64 = conn
        .query_row("SELECT v FROM meta WHERE k='last_seq'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(meta as u64, index_seq);
    drop(conn);

    let server = Stoppable::start(&dir).await;
    let mut ws = connect(&dir.join(".jadecode/s.sock")).await;
    let ev = restart_answer(&mut ws, &topic, seq).await;
    assert_eq!(ev["body"]["instance"], "gone", "{ev}");
    assert!(pending_seqs(&mut ws, 9).await.is_empty());
    drop(ws);
    server.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}
