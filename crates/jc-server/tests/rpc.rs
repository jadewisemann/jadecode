//! 서버 통합 테스트: 실제 유닉스 소켓 + WebSocket 위에서 JSON-RPC를 부른다.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, Caller, ServerConfig};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

struct Harness {
    dir: PathBuf,
    ws: Workspace,
    socket: PathBuf,
    client: tokio::task::JoinHandle<()>,
}

async fn setup(path: &[&str]) -> (Harness, Vec<jc_core::workspace::CardEntry>) {
    setup_with(path, true).await
}

/// `watch`가 거짓이면 시작한 뒤 디스크에 생긴 카드는 색인에 들어가지 않는다(감시 지연 흉내).
async fn setup_with(path: &[&str], watch: bool) -> (Harness, Vec<jc_core::workspace::CardEntry>) {
    setup_cfg(path, watch, |_, _| {}).await
}

/// `tweak`으로 서버 설정을 고친다(가짜 claude, 연결 분류 고정 등).
async fn setup_cfg(
    path: &[&str],
    watch: bool,
    tweak: impl FnOnce(&std::path::Path, &mut ServerConfig),
) -> (Harness, Vec<jc_core::workspace::CardEntry>) {
    // macOS 유닉스 소켓 경로 한도(104) 때문에 짧은 경로를 쓴다.
    let dir = jc_core::short_temp_root("jcr");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let mut cards = vec![];
    for i in 0..2 {
        ws.add_card(NewCard {
            project: "p1".into(),
            title: format!("card {i}"),
            path: path.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
        .unwrap();
    }
    cards.extend(ws.cards().unwrap());
    let socket = dir.join(".jadecode/s.sock");
    let (_tx, rx) = tokio::sync::oneshot::channel::<()>();
    let ready = tokio::sync::oneshot::channel::<()>();
    let ready_tx = ready.0;
    let root = dir.clone();
    let sock = socket.clone();
    let mut cfg = ServerConfig {
        fsync: jc_core::store::Fsync::Batch,
        watch,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        ..Default::default()
    };
    tweak(&dir, &mut cfg);
    let client = tokio::spawn(async move {
        let mut ready_tx = Some(ready_tx);
        let r = serve(root, Bind::Unix(sock), cfg, move |_b| {
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(());
            }
        })
        .await;
        let _ = r;
    });
    // 준비를 기다린다(accept 루프 진입은 리스너 바인딩 뒤).
    let ready_rx = ready.1;
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        let _ = ready_rx.await;
    })
    .await;
    // 소켓 파일이 보이면 연결 시도 가능
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(rx);
    (
        Harness {
            dir,
            ws,
            socket,
            client,
        },
        cards,
    )
}

type Conn = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

async fn connect(socket: &std::path::Path) -> Conn {
    for _ in 0..200 {
        if let Ok(s) = tokio::net::UnixStream::connect(socket).await {
            if let Ok((ws, _)) = tokio_tungstenite::client_async("ws://localhost/", s).await {
                return ws;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("cannot connect to {}", socket.display());
}

async fn call(ws: &mut Conn, id: u64, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
            // 구독 알림이 먼저 올 수 있다
        }
    }
}

async fn next_notification(ws: &mut Conn) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("method").and_then(|m| m.as_str()) == Some("events.event") {
                return v;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn info_lists_methods() {
    let (h, _cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "server.info", json!({})).await;
    let names = r["result"]["methods"].as_array().unwrap();
    assert!(names.iter().any(|n| n == "events.subscribe"));
    // 순서도 계약이다(목록을 그대로 저장해 비교하는 클라이언트가 있을 수 있다).
    let want = [
        "server.info",
        "server.stats",
        "events.append",
        "events.subscribe",
        "events.head",
        "events.tail",
        "cards.list",
        "card.get",
        "card.set_status",
        "card.advance",
        "card.approve",
        "card.exit_status",
        "card.append_event",
        "card.add",
        "project.add",
        "projects.list",
        "instances.list",
        "instance.start",
        "instance.send",
        "instance.stop",
        "permission.request",
        "permission.resolve",
        "permissions.pending",
        "bots.list",
        "agents.list",
        "policy.get",
        "intake.add",
        "intake.list",
        "intake.get",
        "intake.triage",
        "intake.close",
        "intake.reply",
        "intake.sync_github",
        "connectors.list",
        "connectors.presets",
        "connectors.save",
        "connectors.remove",
        "connectors.sync",
        "connectors.test",
        "msg.post",
    ];
    assert_eq!(r["result"]["methods"], json!(want.as_slice()), "{r}");
    assert_eq!(r["result"]["name"], "jadecode");
    // 메서드마다 인자 칸(이름·필수·형)을 알려 준다.
    let params = &r["result"]["params"];
    assert_eq!(params.as_object().unwrap().len(), want.len(), "{params}");
    assert_eq!(
        params["card.advance"],
        json!([
            {"name": "card", "required": true, "ty": "string"},
            {"name": "to", "required": false, "ty": "string"},
            {"name": "expect_stage", "required": false, "ty": "string"},
        ]),
        "{params}"
    );
    assert_eq!(params["server.info"], json!([]));
    assert!(params["permission.resolve"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["name"] == "allow" && f["required"] == true));
    // 짧은 임시 경로를 쓰므로 이름 규칙 대신 "그 워크스페이스"인지만 본다.
    assert_eq!(
        r["result"]["workspace"].as_str().unwrap(),
        h.ws.root.display().to_string()
    );
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_list_and_get() {
    let (h, cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "cards.list", json!({})).await;
    let list = r["result"]["cards"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["stage"], "refine");
    assert_eq!(list[0]["status"], "idle");
    assert_eq!(list[0]["project"], "p1");

    let id = &cards[0].state.front.id;
    let g = call(&mut ws, 2, "card.get", json!({"card": id})).await;
    assert_eq!(g["result"]["path"], cards[0].rel);
    assert_eq!(g["result"]["stage"], "refine");
    assert!(g["result"]["markdown"]
        .as_str()
        .unwrap()
        .contains("## 목표"));

    let miss = call(&mut ws, 3, "card.get", json!({"card": "nope"})).await;
    assert_eq!(miss["error"]["code"], -32602);
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn set_status_writes_file_and_emits_event() {
    let (h, cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let id = &cards[0].state.front.id;
    let r = call(
        &mut ws,
        1,
        "card.set_status",
        json!({"card": id, "status": "working"}),
    )
    .await;
    assert!(!r["result"]["seqs"].as_array().unwrap().is_empty(), "{r}");
    // 파일이 정본
    let md = std::fs::read_to_string(h.ws.root.join(&cards[0].rel).join("task.md")).unwrap();
    assert!(md.contains("status: working"), "{md}");
    // 다시 목록을 보면 반영돼 있다
    let list = call(&mut ws, 2, "cards.list", json!({})).await;
    let row = list["result"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == *id)
        .unwrap();
    assert_eq!(row["status"], "working");
    // 잘못된 상태는 거절
    let bad = call(
        &mut ws,
        3,
        "card.set_status",
        json!({"card": id, "status": "nope"}),
    )
    .await;
    assert_eq!(bad["error"]["code"], -32602);
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn advance_moves_along_path_then_refuses() {
    let (h, cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let id = &cards[0].state.front.id;
    let a = call(&mut ws, 1, "card.advance", json!({"card": id})).await;
    assert_eq!(a["result"]["stage"], "implement", "{a}");
    let md = std::fs::read_to_string(h.ws.root.join(&cards[0].rel).join("task.md")).unwrap();
    assert!(md.contains("stage: implement"), "{md}");
    let b = call(&mut ws, 2, "card.advance", json!({"card": id})).await;
    assert_eq!(b["error"]["code"], 4000, "{b}");
    assert_eq!(b["error"]["data"]["reason"], "path_end");
    // 칸반 끌어 놓기: 경로 안의 단계로 바로 옮긴다. 경로 밖은 거절한다.
    let c = call(
        &mut ws,
        3,
        "card.advance",
        json!({"card": id, "to": "refine"}),
    )
    .await;
    assert_eq!(c["result"]["stage"], "refine", "{c}");
    let d = call(
        &mut ws,
        4,
        "card.advance",
        json!({"card": id, "to": "verify"}),
    )
    .await;
    assert_eq!(d["error"]["data"]["reason"], "not_on_path", "{d}");
    let e = call(&mut ws, 5, "card.advance", json!({"card": id})).await;
    assert_eq!(e["result"]["stage"], "implement", "{e}");
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribe_receives_events_after_from_seq() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let head = call(&mut ws, 1, "events.head", json!({})).await["result"]["seq"]
        .as_u64()
        .unwrap();
    let sub = call(
        &mut ws,
        2,
        "events.subscribe",
        json!({"topics":["project/p1/card"], "from_seq": head}),
    )
    .await;
    assert_eq!(sub["result"]["head_seq"], head);
    let id = cards[0].state.front.id.clone();
    // 알림이 응답보다 먼저 올 수 있으니 둘 다 받을 때까지 읽는다(`call`은 알림을 버린다).
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":3,"method":"card.append_event",
               "params":{"card": id, "kind": "msg.report", "body": {"text": "done"}}})
        .to_string(),
    ))
    .await
    .unwrap();
    let (mut resp, mut note) = (None::<Value>, None::<Value>);
    while resp.is_none() || note.is_none() {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(3) {
                resp = Some(v);
            } else if v.get("method").and_then(|m| m.as_str()) == Some("events.event") {
                note = Some(v);
            }
        }
    }
    let seq = resp.unwrap()["result"]["seqs"][0].as_u64().unwrap();
    let n = note.unwrap();
    assert_eq!(n["params"]["event"]["seq"], seq);
    assert_eq!(n["params"]["event"]["kind"], "msg.report");
    assert_eq!(n["params"]["event"]["body"]["text"], "done");
    // 목록은 카드 대화의 마지막 말을 미리보기로 싣는다.
    let mut last = Value::Null;
    for i in 0..40 {
        let list = call(&mut ws, 10 + i, "cards.list", json!({})).await;
        last = list["result"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id.as_str())
            .unwrap()["last"]
            .clone();
        if !last.is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(last["kind"], "msg.report", "{last}");
    assert_eq!(last["body"]["text"], "done");
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn subscription_filter_is_segment_wise() {
    let dir_cards = setup(&["refine"]).await;
    let (h, cards) = dir_cards;
    let mut ws = connect(&h.socket).await;
    let head = call(&mut ws, 1, "events.head", json!({})).await["result"]["seq"]
        .as_u64()
        .unwrap();
    // project/p2 는 p1 카드 이벤트를 받지 않는다.
    call(
        &mut ws,
        2,
        "events.subscribe",
        json!({"topics":["project/p2"], "from_seq": head}),
    )
    .await;
    let id = cards[0].state.front.id.clone();
    call(
        &mut ws,
        3,
        "card.append_event",
        json!({"card": id, "kind":"msg.note","body":{}}),
    )
    .await;
    // 0.7초 안에 알림이 오면 안 된다
    let got = tokio::time::timeout(Duration::from_millis(700), next_notification(&mut ws)).await;
    assert!(got.is_err(), "p2 구독이 p1 이벤트를 받았다");
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn tail_returns_recent_events_newest_last() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let id = cards[0].state.front.id.clone();
    for i in 0..3 {
        call(
            &mut ws,
            10 + i,
            "card.append_event",
            json!({"card": id, "kind":"msg.note","body":{"i":i}}),
        )
        .await;
    }
    let t = call(&mut ws, 20, "events.tail", json!({"limit": 3})).await;
    let evs = t["result"]["events"].as_array().unwrap();
    assert_eq!(evs.len(), 3);
    assert_eq!(evs[2]["body"]["i"], 2, "최신이 마지막");
    let t2 = call(
        &mut ws,
        21,
        "events.tail",
        json!({"topics":["project/p1/card"], "limit": 100}),
    )
    .await;
    let n = t2["result"]["events"].as_array().unwrap().len();
    assert!(n >= 3, "{n}");
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn external_edit_is_seen_by_watcher() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    // 감시가 붙었는지 확인: head를 읽고, 파일을 고친 뒤 새 이벤트가 생기길 기다린다.
    let head = call(&mut ws, 1, "events.head", json!({})).await["result"]["seq"]
        .as_u64()
        .unwrap();
    call(&mut ws, 2, "events.subscribe", json!({"from_seq": head})).await;
    let p = h.ws.root.join(&cards[0].rel).join("task.md");
    let md = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, md.replace("## 목표", "## 목표\n\n사람이 쓴 목표")).unwrap();
    let n = next_notification(&mut ws).await;
    assert_eq!(n["params"]["event"]["kind"], "card.file_changed", "{n}");
    // 본문은 남아 있다
    let after = std::fs::read_to_string(&p).unwrap();
    assert!(after.contains("사람이 쓴 목표"));
    // 색인 투영도 맞다
    let list = call(&mut ws, 3, "cards.list", json!({})).await;
    assert_eq!(list["result"]["cards"].as_array().unwrap().len(), 2);
    let _ = h.dir;
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn projects_list_counts_cards() {
    let (h, _cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "projects.list", json!({})).await;
    let p = &r["result"]["projects"][0];
    assert_eq!(p["slug"], "p1");
    assert_eq!(p["cards"], 2);
    assert_eq!(p["topic"], "project/p1");
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_method_and_bad_params() {
    let (h, _cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "nope.method", json!({})).await;
    assert_eq!(r["error"]["code"], -32601);
    let r = call(&mut ws, 2, "card.set_status", json!({})).await;
    assert_eq!(r["error"]["code"], -32602);
    let r = call(
        &mut ws,
        3,
        "card.append_event",
        json!({"card": "x", "kind": "wrong.prefix"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602);
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn long_socket_path_fails_with_clear_message() {
    // macOS 유닉스 소켓 한도(104)를 넘는 경로는 "알 수 없는 오류"가 아니라
    // 원인이 담긴 오류로 끝나야 한다(사용자가 --socket 을 고칠 수 있게).
    // 워크스페이스만 새로 만들고 서버는 띄우지 않는다(잠금 충돌 방지).
    let dir = jc_core::short_temp_root("jcl");
    let (ws, _) = jc_core::Workspace::init(&dir, "t").unwrap();
    let workspace = ws.root.clone();
    let long = workspace.join("a".repeat(120)).join("x.sock");
    let cfg = ServerConfig {
        watch: false,
        mcp_socket: long.clone(),
        ..Default::default()
    };
    let res = jc_server::serve(workspace, Bind::Unix(long.clone()), cfg, |_| {}).await;
    let err = res.expect_err("긴 경로는 실패해야 한다");
    let msg = format!("{err:#}");
    assert!(msg.contains("너무 길다"), "{msg}");
}

/// 외부 사이클 전체: 커넥터(MCP) 동기화 → 수집 → 분류(카드) → 카드 끝 → 회신 대기 → 답장 → 닫힘.
#[tokio::test(flavor = "multi_thread")]
async fn intake_cycle_through_mcp_connector() {
    if std::process::Command::new("python3")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let (h, _cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;

    // Slack 서버 흉내: 채널 기록 + 스레드 답장(받은 답장을 파일에 남긴다).
    let fake = h.dir.join("fake_slack.py");
    let replies = h.dir.join("replies.txt");
    std::fs::write(
        &fake,
        format!(
            r#"import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    meth = m["method"]
    if meth == "initialize":
        r = {{"protocolVersion": "2025-06-18", "capabilities": {{}}}}
    elif meth == "tools/list":
        r = {{"tools": [{{"name": "slack_get_channel_history"}}, {{"name": "slack_reply_to_thread"}}]}}
    elif m["params"]["name"] == "slack_get_channel_history":
        msgs = [{{"ts": "1.1", "user": "U1", "text": "결제 실패 고쳐 주세요\n상세"}}, {{"ts": "1.2", "bot_id": "B", "text": "봇"}}]
        r = {{"content": [{{"type": "text", "text": json.dumps({{"ok": True, "messages": msgs}})}}]}}
    else:
        a = m["params"]["arguments"]
        open({replies:?}, "a").write(a["thread_ts"] + "|" + a["text"] + "\n")
        r = {{"content": [{{"type": "text", "text": "{{}}"}}]}}
    print(json.dumps({{"jsonrpc": "2.0", "id": m["id"], "result": r}}), flush=True)
"#,
            replies = replies.display().to_string()
        ),
    )
    .unwrap();
    let r = call(
        &mut ws,
        1,
        "connectors.save",
        json!({"name":"slack","project":"p1","preset":"slack",
               "fields":{"token":"xoxb-test-token","team_id":"T1","channel_id":"C1"}}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    // 프리셋의 npx 대신 가짜 서버를 쓰도록 설정 파일을 고친다.
    let cfg = h.dir.join(".jadecode/connectors.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    let text = text
        .replace("command = \"npx\"", "command = \"python3\"")
        .replace(
            "args = [\"-y\", \"@modelcontextprotocol/server-slack\"]",
            &format!("args = [{:?}]", fake.display().to_string()),
        );
    std::fs::write(&cfg, text).unwrap();

    let r = call(&mut ws, 2, "connectors.list", json!({})).await;
    assert_eq!(
        r["result"]["connectors"][0]["env"]["SLACK_BOT_TOKEN"],
        "xoxb…"
    );

    let r = call(&mut ws, 3, "connectors.sync", json!({"name":"slack"})).await;
    assert_eq!(r["result"]["results"][0]["added"], 1, "{r}");
    // 두 번 동기화해도 같은 메시지는 다시 들어오지 않는다.
    let r = call(&mut ws, 4, "connectors.sync", json!({"name":"slack"})).await;
    assert_eq!(r["result"]["results"][0]["added"], 0, "{r}");

    let r = call(&mut ws, 5, "intake.list", json!({"project":"p1"})).await;
    let items = r["result"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "결제 실패 고쳐 주세요");
    assert_eq!(items[0]["state"], "new");
    let id = items[0]["id"].as_str().unwrap().to_string();

    let r = call(
        &mut ws,
        6,
        "intake.triage",
        json!({"id": id, "decision":"card", "title":"결제 실패 수정",
               "brief":"결제 API가 실패할 때 재시도한다.", "done_when":"테스트 통과"}),
    )
    .await;
    let card = r["result"]["card"].as_str().unwrap().to_string();
    let md = std::fs::read_to_string(h.dir.join(&card).join("task.md")).unwrap();
    assert!(md.contains("결제 API가 실패할 때 재시도한다."));
    assert!(md.contains("slack.com/archives/C1/p11"));

    let r = call(
        &mut ws,
        7,
        "card.set_status",
        json!({"card": card, "status":"done"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    let r = call(&mut ws, 8, "intake.list", json!({"project":"p1"})).await;
    assert_eq!(r["result"]["items"][0]["state"], "reply_pending");

    let r = call(
        &mut ws,
        9,
        "intake.reply",
        json!({"id": id, "text":"고쳤습니다"}),
    )
    .await;
    assert_eq!(r["result"]["sent"], true, "{r}");
    assert_eq!(
        std::fs::read_to_string(&replies).unwrap(),
        "1.1|고쳤습니다\n"
    );
    let r = call(&mut ws, 10, "intake.list", json!({"project":"p1"})).await;
    assert_eq!(r["result"]["items"][0]["state"], "closed");

    // 직접 넣은 메모는 보관할 수 있다.
    let r = call(
        &mut ws,
        11,
        "intake.add",
        json!({"project":"p1","title":"메모"}),
    )
    .await;
    let mid = r["result"]["id"].as_str().unwrap().to_string();
    let r = call(
        &mut ws,
        12,
        "intake.triage",
        json!({"id": mid, "decision":"archive"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn project_with_repo_path_gives_cards_a_worktree() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    // 사람 컴퓨터의 레포를 흉내 낸다.
    let src = h.ws.root.join("src-app");
    std::fs::create_dir_all(&src).unwrap();
    let git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .arg("-C")
            .arg(&src)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap();
        assert!(st.success());
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);

    let bad = call(
        &mut ws,
        1,
        "project.add",
        json!({"name": "nope", "repo_path": h.ws.root.join("missing").display().to_string()}),
    )
    .await;
    assert!(bad["error"].is_object(), "{bad}");

    let p = call(
        &mut ws,
        2,
        "project.add",
        json!({"name": "web", "repo_path": src.display().to_string()}),
    )
    .await;
    assert_eq!(p["result"]["slug"], "web", "{p}");
    let toml = std::fs::read_to_string(h.ws.root.join("work/web/project.toml")).unwrap();
    assert!(toml.contains("name = \"src-app\""), "{toml}");

    let c = call(
        &mut ws,
        3,
        "card.add",
        json!({"project": "web", "title": "fix login"}),
    )
    .await;
    let rel = c["result"]["path"].as_str().unwrap().to_string();
    let md = std::fs::read_to_string(h.ws.root.join(&rel).join("task.md")).unwrap();
    assert!(md.contains("repo: src-app"), "{md}");

    let opened = jc_server::worktree::ensure_card(&h.ws.root, &rel);
    assert_eq!(opened.len(), 1);
    let wt = opened[0].1.clone().unwrap();
    assert!(wt.join("README").exists());
    h.client.abort();
}

/// TCP는 토큰이 있어야 붙고, 브라우저(`Origin`)는 토큰이 있어도 막힌다.
#[tokio::test(flavor = "multi_thread")]
async fn tcp_requires_token_and_refuses_browser_origin() {
    let dir = jc_core::short_temp_root("jct");
    let (ws, _) = Workspace::init(&dir, "t").unwrap();
    let root = ws.root.clone();
    let cfg = ServerConfig {
        watch: false,
        ..Default::default()
    };
    let (tx, rx) = tokio::sync::oneshot::channel::<Value>();
    let mut tx = Some(tx);
    let r2 = root.clone();
    let server = tokio::spawn(async move {
        let _ = serve(r2, Bind::Tcp("127.0.0.1".into(), 0), cfg, move |b| {
            if let Some(tx) = tx.take() {
                let _ = tx.send(b.endpoint());
            }
        })
        .await;
    });
    let ep = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    let addr = ep["addr"].as_str().unwrap().to_string();
    let token = ep["token"].as_str().unwrap().to_string();
    assert!(token.len() >= 32, "{ep}");

    // server.json에 토큰이 있고 주인만 읽는다.
    let sj = root.join(".jadecode/server.json");
    for _ in 0..100 {
        if sj.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&sj).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let sjv: Value = serde_json::from_str(&std::fs::read_to_string(&sj).unwrap()).unwrap();
    assert_eq!(sjv["endpoint"]["token"], token.as_str());

    let bearer = format!("Bearer {token}");
    assert!(tcp_connect(&addr, "/", &[]).await.is_none(), "no token");
    assert!(
        tcp_connect(&addr, "/", &[("authorization", "Bearer wrong")])
            .await
            .is_none(),
        "wrong token"
    );
    assert!(
        tcp_connect(
            &addr,
            "/",
            &[
                ("authorization", &bearer),
                ("origin", "https://evil.example")
            ]
        )
        .await
        .is_none(),
        "browser origin"
    );
    let mut ok = tcp_connect(&addr, "/", &[("authorization", &bearer)])
        .await
        .expect("bearer token");
    ok.send(Message::text(
        json!({"jsonrpc":"2.0","id":1,"method":"server.info","params":{}}).to_string(),
    ))
    .await
    .unwrap();
    let m = tokio::time::timeout(Duration::from_secs(10), ok.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
    assert_eq!(v["result"]["name"], "jadecode");
    assert!(tcp_connect(&addr, &format!("/?token={token}"), &[])
        .await
        .is_some());
    server.abort();
}

async fn tcp_connect(
    addr: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Option<tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(
            HeaderName::from_bytes(k.as_bytes()).unwrap(),
            HeaderValue::from_str(v).unwrap(),
        );
    }
    let s = tokio::net::TcpStream::connect(addr).await.unwrap();
    tokio_tungstenite::client_async(req, s)
        .await
        .ok()
        .map(|(ws, _)| ws)
}

/// 이름은 경로 한 칸이어야 한다: 워크스페이스·카드 폴더 밖을 가리키는 이름은 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn path_like_names_are_rejected() {
    let (h, cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role": "worker", "project": "p1", "card": cards[0].rel, "bot": "../work/p1/x"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        2,
        "instance.start",
        json!({"role": "orchestrator", "project": "../..", "bot": "orchestrator"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        3,
        "card.add",
        json!({"project": "../..", "title": "escape"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        4,
        "card.add",
        json!({"project": "p1", "title": "abs repo", "repos": [{"repo": "/home/u/real"}]}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        5,
        "card.add",
        json!({"project": "p1", "title": "dash branch", "repos": [{"repo": "app", "branch": "--force"}]}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        6,
        "connectors.save",
        json!({"name": "x", "project": "../work/p1", "preset": "custom", "fields": {}}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let ok = call(
        &mut ws,
        7,
        "card.add",
        json!({"project": "p1", "title": "fine", "repos": [{"repo": "app"}]}),
    )
    .await;
    assert!(ok["result"]["path"].is_string(), "{ok}");
    h.client.abort();
}

async fn stat_subs(ws: &mut Conn, id: u64) -> u64 {
    call(ws, id, "server.stats", json!({})).await["result"]["subscriptions"]
        .as_u64()
        .unwrap()
}

/// 닫기 프레임 없이 끊긴 연결의 구독도 정리된다. 연결당 구독 수에는 한도가 있다.
#[tokio::test(flavor = "multi_thread")]
async fn abrupt_disconnect_releases_subscriptions() {
    let (h, _cards) = setup(&["refine"]).await;
    let mut watcher = connect(&h.socket).await;
    let mut a = connect(&h.socket).await;
    for i in 0..3 {
        let r = call(
            &mut a,
            i + 1,
            "events.subscribe",
            json!({"topics": ["project/zzz"]}),
        )
        .await;
        assert!(r["result"]["subscription"].is_u64(), "{r}");
    }
    assert_eq!(stat_subs(&mut watcher, 1).await, 3);
    // 닫기 핸드셰이크 없이 소켓을 버린다.
    drop(a);
    let mut n = u64::MAX;
    for i in 0..100 {
        n = stat_subs(&mut watcher, 10 + i).await;
        if n == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(n, 0, "subscriptions leaked after abrupt disconnect");

    // 한도: 64개까지, 그 다음은 거절.
    let mut b = connect(&h.socket).await;
    for i in 0..64 {
        let r = call(&mut b, i + 1, "events.subscribe", json!({"topics": ["x"]})).await;
        assert!(r["result"]["subscription"].is_u64(), "{r}");
    }
    let r = call(&mut b, 100, "events.subscribe", json!({"topics": ["x"]})).await;
    assert_eq!(r["error"]["code"], 4000, "{r}");
    h.client.abort();
}

/// 서버가 뜬 뒤 만든 프로젝트의 카드도 `task.md` 감시를 받는다.
#[tokio::test(flavor = "multi_thread")]
async fn watcher_covers_projects_created_after_start() {
    let (h, _cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let p = call(&mut ws, 1, "project.add", json!({"name": "newp"})).await;
    assert_eq!(p["result"]["slug"], "newp", "{p}");
    let c = call(
        &mut ws,
        2,
        "card.add",
        json!({"project": "newp", "title": "late"}),
    )
    .await;
    let rel = c["result"]["path"].as_str().unwrap().to_string();
    // 감시가 새 폴더를 붙일 시간을 준다.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let head = call(&mut ws, 3, "events.head", json!({})).await["result"]["seq"]
        .as_u64()
        .unwrap();
    call(
        &mut ws,
        4,
        "events.subscribe",
        json!({"from_seq": head, "topics": [jc_core::topic::card_topic(&rel)]}),
    )
    .await;
    let f = h.ws.root.join(&rel).join("task.md");
    let md = std::fs::read_to_string(&f).unwrap();
    std::fs::write(&f, md.replace("## 목표", "## 목표\n\n나중에 쓴 목표")).unwrap();
    let n = next_notification(&mut ws).await;
    assert_eq!(n["params"]["event"]["kind"], "card.file_changed", "{n}");
    h.client.abort();
}

/// 새 카드는 경로·폴더 이름·ULID 앞부분으로 찾는다(색인 경로).
#[tokio::test(flavor = "multi_thread")]
async fn card_lookup_by_path_dir_and_id_prefix() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let c = call(
        &mut ws,
        1,
        "card.add",
        json!({"project": "p1", "title": "lookup"}),
    )
    .await;
    let rel = c["result"]["path"].as_str().unwrap().to_string();
    let id = c["result"]["id"].as_str().unwrap().to_string();
    let dir = rel.rsplit('/').next().unwrap().to_string();
    for (i, needle) in [rel.clone(), dir.clone(), id.clone(), id[..20].to_string()]
        .into_iter()
        .enumerate()
    {
        let g = call(&mut ws, 10 + i as u64, "card.get", json!({"card": needle})).await;
        assert_eq!(g["result"]["path"], rel.as_str(), "{needle}: {g}");
        assert!(g["result"]["indexed"].is_object(), "{g}");
    }
    let a = call(
        &mut ws,
        20,
        "card.append_event",
        json!({"card": cards[0].rel, "kind": "card.note", "body": {"t": "x"}}),
    )
    .await;
    assert_eq!(a["result"]["path"], cards[0].rel.as_str(), "{a}");
    // `..`가 섞인 경로는 카드 경로로 보지 않는다.
    let bad = call(
        &mut ws,
        21,
        "card.get",
        json!({"card": format!("work/p1/../p1/{dir}")}),
    )
    .await;
    assert!(bad["error"].is_object(), "{bad}");
    h.client.abort();
}

/// 아직 색인에 없는 카드(감시 지연)도 폴더 이름·ULID 앞부분 찾기에 들어간다.
/// 겹치면 색인 쪽 하나로 조용히 고르지 않고 "N cards match"로 알린다.
#[tokio::test(flavor = "multi_thread")]
async fn card_lookup_sees_cards_not_yet_indexed() {
    let (h, cards) = setup_with(&["refine"], false).await;
    let mut ws = connect(&h.socket).await;
    let rel0 = cards[0].rel.clone();
    let id0 = cards[0].state.front.id.clone();
    let dir0 = rel0.rsplit('/').next().unwrap().to_string();
    let g = call(&mut ws, 1, "card.get", json!({"card": dir0})).await;
    assert_eq!(g["result"]["path"], rel0.as_str(), "{g}");
    assert!(g["result"]["indexed"].is_object(), "{g}");

    // 같은 폴더 이름, 같은 ULID 앞 20자를 가진 카드를 디스크에만 만든다.
    let md = std::fs::read_to_string(h.ws.root.join(&rel0).join("task.md")).unwrap();
    let tail = if id0.ends_with("ZZZZZZ") {
        "YYYYYY"
    } else {
        "ZZZZZZ"
    };
    let twin_id = format!("{}{tail}", &id0[..20]);
    let twin = format!("work/p2/{dir0}");
    std::fs::create_dir_all(h.ws.root.join(&twin)).unwrap();
    std::fs::write(
        h.ws.root.join(&twin).join("task.md"),
        md.replace(&id0, &twin_id),
    )
    .unwrap();
    let fresh = "work/p2/fresh-card";
    std::fs::create_dir_all(h.ws.root.join(fresh)).unwrap();
    let fresh_id = jc_core::ulid::new_id();
    std::fs::write(
        h.ws.root.join(fresh).join("task.md"),
        md.replace(&id0, &fresh_id),
    )
    .unwrap();

    for (i, needle) in [dir0.clone(), id0[..20].to_string()].iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, "card.get", json!({"card": needle})).await;
        let msg = r["error"]["message"].as_str().unwrap_or("");
        assert!(msg.contains("2 cards match"), "{needle}: {r}");
    }
    // 온전한 ULID는 색인 결과로 끝난다. 색인에 없는 ULID는 폴더를 훑어 찾는다.
    let r = call(&mut ws, 20, "card.get", json!({"card": id0})).await;
    assert_eq!(r["result"]["path"], rel0.as_str(), "{r}");
    let r = call(&mut ws, 21, "card.get", json!({"card": twin_id})).await;
    assert_eq!(r["result"]["path"], twin.as_str(), "{r}");
    assert!(r["result"]["indexed"].is_null(), "{r}");
    let r = call(&mut ws, 22, "card.get", json!({"card": "fresh-card"})).await;
    assert_eq!(r["result"]["path"], fresh, "{r}");
    let r = call(&mut ws, 23, "card.get", json!({"card": &fresh_id[..22]})).await;
    assert_eq!(r["result"]["path"], fresh, "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 너무 큰 사건 본문은 일지에 넣지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_event_body_is_rejected() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let big = "x".repeat(2 << 20);
    let r = call(
        &mut ws,
        1,
        "events.append",
        json!({"topic": "project/p1", "kind": "msg.note", "body": {"t": big}}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{}", r["error"]);
    let r = call(
        &mut ws,
        2,
        "card.append_event",
        json!({"card": cards[0].rel, "kind": "card.note", "body": {"t": big}}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{}", r["error"]);
    let ok = call(
        &mut ws,
        3,
        "events.append",
        json!({"topic": "project/p1", "kind": "msg.note", "body": {"t": "small"}}),
    )
    .await;
    assert!(ok["result"]["seq"].is_u64(), "{ok}");
    // 막히는 처리로 옮긴 목록 RPC도 그대로 답한다.
    for (i, m) in ["agents.list", "bots.list", "policy.get"]
        .iter()
        .enumerate()
    {
        let r = call(&mut ws, 10 + i as u64, m, json!({})).await;
        assert!(r["result"].is_object(), "{m}: {r}");
    }
    h.client.abort();
}

/// 서버가 꺼진 동안 고친 카드의 `card.reconciled`는 BatchGroup에서도 시작 직후
/// 첫 쓰기 명령 없이 `events.tail`로 보여야 한다(head 아래 색인에 다 있다).
#[tokio::test(flavor = "multi_thread")]
async fn startup_reconcile_is_indexed_before_head_batch_group() {
    let dir = jc_core::short_temp_root("jcz");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    ws.add_card(NewCard {
        project: "p1".into(),
        title: "card".into(),
        path: vec!["refine".into()],
        ..Default::default()
    })
    .unwrap();
    let rel = ws.cards().unwrap()[0].rel.clone();
    drop(ws);
    let p = dir.join(&rel).join("task.md");
    let md = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, md.replace("## 목표", "## 목표\n\n꺼진 동안 고침")).unwrap();

    let socket = dir.join(".jadecode/s.sock");
    let cfg = ServerConfig {
        fsync: jc_core::store::Fsync::BatchGroup,
        watch: false,
        mcp_socket: socket.clone(),
        ..Default::default()
    };
    let (root, sock) = (dir.clone(), socket.clone());
    let client = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_| {}).await;
    });
    let mut c = connect(&socket).await;
    let head = call(&mut c, 1, "events.head", json!({})).await["result"]["seq"]
        .as_u64()
        .unwrap();
    let t = call(&mut c, 2, "events.tail", json!({"limit": 100})).await;
    let evs = t["result"]["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["kind"] == "card.reconciled"), "{t}");
    let max = evs.iter().filter_map(|e| e["seq"].as_u64()).max().unwrap();
    assert_eq!(max, head, "head는 색인에 있는 seq여야 한다");
    client.abort();
}

/// 프로젝트의 레포 이름도 경로 한 칸이어야 한다(잘못 적히면 모든 카드가 워크트리를 못 연다).
#[tokio::test(flavor = "multi_thread")]
async fn project_add_rejects_path_like_repo_names() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    for (i, repo) in ["org/app", "..", ".", "-x", "a\\b"].iter().enumerate() {
        let name = format!("bad{i}");
        let r = call(
            &mut ws,
            1 + i as u64,
            "project.add",
            json!({"name": name, "repo": repo}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{repo}: {r}");
        assert!(
            !h.ws.root.join("work").join(&name).exists(),
            "{repo}: 거절하면 폴더도 남기지 않는다"
        );
    }
    // 레포 폴더 이름에서 얻은 이름도 같은 검사를 받는다.
    let src = h.ws.root.join("-app");
    std::fs::create_dir_all(&src).unwrap();
    let st = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&src)
        .status()
        .unwrap();
    assert!(st.success());
    let r = call(
        &mut ws,
        10,
        "project.add",
        json!({"name": "dash", "repo_path": src.display().to_string()}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(!h.ws.root.join("work/dash").exists());
    let ok = call(
        &mut ws,
        11,
        "project.add",
        json!({"name": "good", "repo": "app"}),
    )
    .await;
    assert_eq!(ok["result"]["slug"], "good", "{ok}");
    let toml = std::fs::read_to_string(h.ws.root.join("work/good/project.toml")).unwrap();
    assert!(toml.contains("name = \"app\""), "{toml}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 서버가 만드는 줄의 본문 모양(정해진 모양으로 바꾼 뒤에도 예전 칸 그대로).
#[tokio::test(flavor = "multi_thread")]
async fn server_written_bodies_keep_their_shape() {
    let (h, cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let rel = cards[0].rel.clone();
    let topic = jc_core::topic::card_topic(&rel);
    call(
        &mut ws,
        1,
        "card.set_status",
        json!({"card": rel, "status": "working"}),
    )
    .await;
    call(&mut ws, 2, "card.advance", json!({"card": rel})).await;
    call(&mut ws, 3, "project.add", json!({"name": "Shape Test"})).await;
    let c = call(
        &mut ws,
        4,
        "card.add",
        json!({"project": "p1", "title": "shape"}),
    )
    .await;
    let new_rel = c["result"]["path"].as_str().unwrap().to_string();
    let tail = |topics: Vec<String>| json!({"topics": topics, "limit": 100});
    let r = call(&mut ws, 5, "events.tail", tail(vec![topic])).await;
    let evs = r["result"]["events"].as_array().unwrap().clone();
    let body = |kind: &str| {
        evs.iter()
            .rev()
            .find(|e| e["kind"] == kind)
            .map(|e| e["body"].clone())
            .unwrap_or_else(|| panic!("no {kind}: {r}"))
    };
    assert_eq!(
        body("card.status_changed"),
        json!({"from": "idle", "to": "working", "source": "rpc"})
    );
    assert_eq!(
        body("card.stage_changed"),
        json!({"from": "refine", "to": "implement", "source": "rpc"})
    );
    let r = call(
        &mut ws,
        6,
        "events.tail",
        tail(vec!["project/shape-test".into(), "project/p1".into()]),
    )
    .await;
    let evs = r["result"]["events"].as_array().unwrap();
    let created = evs
        .iter()
        .find(|e| e["kind"] == "project.created" && e["body"]["slug"] == "shape-test")
        .unwrap();
    assert_eq!(
        created["body"],
        json!({"name": "Shape Test", "slug": "shape-test", "repos": null, "repo_path": null})
    );
    let added = evs
        .iter()
        .find(|e| e["kind"] == "card.added" && e["body"]["card"] == new_rel.as_str())
        .unwrap();
    let keys: Vec<&String> = added["body"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["card", "id", "title"]);
    assert_eq!(added["body"]["card"], new_rel.as_str());
    let r = call(
        &mut ws,
        7,
        "events.tail",
        tail(vec![jc_core::topic::card_topic(&new_rel)]),
    )
    .await;
    let cc = &r["result"]["events"][0];
    assert_eq!(cc["kind"], "card.created", "{r}");
    let keys: Vec<&String> = cc["body"].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "depends_on",
            "id",
            "parent",
            "path",
            "project",
            "repos",
            "title"
        ]
    );
    assert_eq!(cc["body"]["parent"], Value::Null);
    assert_eq!(
        cc["body"]["path"],
        json!(["refine", "implement", "verify", "pr", "report"])
    );
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 거절 이유(`data.reason`) 문자열은 계약이다. 클라이언트·스크립트·pi 확장이 이 값을 본다.
#[tokio::test(flavor = "multi_thread")]
async fn refusal_reasons_are_unchanged() {
    let (h, cards) = setup(&["refine", "implement"]).await;
    let mut ws = connect(&h.socket).await;
    let (a, b) = (cards[0].rel.clone(), cards[1].rel.clone());
    let mut got: Vec<(&str, Value)> = vec![];
    let mut id = 0u64;
    let mut next = || {
        id += 1;
        id
    };
    let r = call(
        &mut ws,
        next(),
        "card.advance",
        json!({"card": a, "expect_stage": "implement"}),
    )
    .await;
    got.push(("stale", r));
    let r = call(
        &mut ws,
        next(),
        "card.advance",
        json!({"card": a, "to": "nope"}),
    )
    .await;
    got.push(("not_on_path", r));
    call(&mut ws, next(), "card.advance", json!({"card": a})).await;
    let r = call(&mut ws, next(), "card.advance", json!({"card": a})).await;
    got.push(("path_end", r));
    let r = call(
        &mut ws,
        next(),
        "events.append",
        json!({"topic": "global", "kind": "card.approved", "body": {}}),
    )
    .await;
    got.push(("reserved", r));
    call(&mut ws, next(), "project.add", json!({"name": "dup"})).await;
    let r = call(&mut ws, next(), "project.add", json!({"name": "dup"})).await;
    got.push(("exists", r));
    let r = call(
        &mut ws,
        next(),
        "instance.send",
        json!({"instance": "nope", "text": "x"}),
    )
    .await;
    got.push(("instance", r));
    let r = call(
        &mut ws,
        next(),
        "permission.resolve",
        json!({"request_seq": 999_999, "allow": true}),
    )
    .await;
    got.push(("permission", r));
    let m = call(
        &mut ws,
        next(),
        "intake.add",
        json!({"project": "p1", "title": "보관"}),
    )
    .await;
    let mid = m["result"]["id"].as_str().unwrap().to_string();
    let t = json!({"id": mid, "decision": "archive"});
    call(&mut ws, next(), "intake.triage", t.clone()).await;
    let r = call(&mut ws, next(), "intake.triage", t).await;
    got.push(("state", r));
    let m = call(
        &mut ws,
        next(),
        "intake.add",
        json!({"project": "p1", "title": "메모"}),
    )
    .await;
    let mid = m["result"]["id"].as_str().unwrap().to_string();
    call(
        &mut ws,
        next(),
        "intake.triage",
        json!({"id": mid, "decision": "card"}),
    )
    .await;
    let r = call(
        &mut ws,
        next(),
        "intake.reply",
        json!({"id": mid, "text": "답"}),
    )
    .await;
    got.push(("no_connector", r));
    std::fs::write(h.ws.root.join("policy/stages.toml"), "[stage.refine\n").unwrap();
    let r = call(&mut ws, next(), "card.advance", json!({"card": b})).await;
    got.push(("exit_config", r));
    std::fs::write(
        h.ws.root.join("policy/stages.toml"),
        "[stage.refine]\nexit = [ { human = true } ]\n",
    )
    .unwrap();
    let r = call(&mut ws, next(), "card.advance", json!({"card": b})).await;
    // 단계 종료 조건 거절은 이유와 함께 단계·결과를 싣는다(앱·e2e가 읽는다).
    assert_eq!(r["error"]["data"]["stage"], "refine", "{r}");
    assert_eq!(r["error"]["data"]["results"][0]["kind"], "human", "{r}");
    assert_eq!(r["error"]["data"]["results"][0]["ok"], false, "{r}");
    got.push(("exit_unmet", r));
    for (want, r) in &got {
        assert_eq!(r["error"]["code"], 4000, "{want}: {r}");
        assert_eq!(r["error"]["data"]["reason"], *want, "{r}");
        let reason = jc_core::proto::Reason::from(*want);
        assert!(
            !matches!(reason, jc_core::proto::Reason::Other(_)),
            "{want}"
        );
        assert_eq!(reason.as_str(), *want);
    }
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 가짜 claude: init을 내고 stdin 줄마다 `<dir>/fake.log`에 적고 result를 낸다.
fn fake_claude(dir: &std::path::Path) -> String {
    let log = dir.join("fake.log");
    let script = dir.join("fake-claude.sh");
    let body = format!(
        r#"#!/bin/sh
echo '{{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{{"name":"jadecode","status":"connected"}}],"tools":[]}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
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

/// 에이전트 연결이 보낸 말은 `from`이 무엇이든 사람 말(`msg.human`)로 남지 않는다.
/// (에이전트가 `jadecode instance send`를 부르면 `from`이 없어 예전에는 사람 말로 남았다.)
#[tokio::test(flavor = "multi_thread")]
async fn agent_instance_send_never_writes_msg_human() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude(dir));
        cfg.peer_override = Some(Caller::Agent);
    })
    .await;
    let mut ws = connect(&h.socket).await;
    let rel = cards[0].rel.clone();
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":rel,"id":"w9"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let topic = jc_core::topic::card_topic(&rel);
    let sends = [
        json!({"instance":"w9","text":"no-from"}),
        json!({"instance":"w9","text":"says-human","from":"human"}),
    ];
    for (i, p) in sends.iter().enumerate() {
        // 인스턴스가 막 떴으면 잠깐 거절될 수 있다
        let mut r = Value::Null;
        for k in 0..100u64 {
            r = call(&mut ws, 10 + i as u64 * 100 + k, "instance.send", p.clone()).await;
            if r.get("result").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(r["result"]["topic"], topic.as_str(), "{r}");
    }
    // 말은 인스턴스에 닿는다
    let log = h.dir.join("fake.log");
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(&log)
        .unwrap_or_default()
        .contains("says-human")
    {
        assert!(t0.elapsed() < Duration::from_secs(10), "never delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let tail = call(
        &mut ws,
        500,
        "events.tail",
        json!({"topics":[topic],"limit":200}),
    )
    .await;
    let kinds: Vec<&str> = tail["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or(""))
        .collect();
    assert!(!kinds.contains(&"msg.human"), "{kinds:?}");
    // 서버는 다른 이벤트로도 남기지 않는다(MCP 도구가 받는 쪽 주제에 남긴다)
    assert!(!kinds.contains(&"msg.instruction"), "{kinds:?}");
    let r = call(&mut ws, 501, "instance.stop", json!({"instance":"w9"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 카드의 브랜치·기준은 git 인자가 된다: NUL·줄바꿈·앞 `-`는 카드를 만들 때 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn card_add_rejects_bad_git_refs() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let bad = [
        json!({"repo": "app", "base": "a\nb"}),
        json!({"repo": "app", "branch": "a\nb"}),
        json!({"repo": "app", "branch": "x\u{0}y"}),
        json!({"repo": "app", "base": "a\rb"}),
        json!({"repo": "app", "base": " -x"}),
    ];
    for (i, repo) in bad.iter().enumerate() {
        let r = call(
            &mut ws,
            1 + i as u64,
            "card.add",
            json!({"project": "p1", "title": format!("ref {i}"), "repos": [repo]}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{repo}: {r}");
    }
    let ok = call(
        &mut ws,
        20,
        "card.add",
        json!({"project": "p1", "title": "ok", "repos": [{"repo": "app", "branch": "feat/x", "base": "main"}]}),
    )
    .await;
    assert!(ok["result"]["path"].is_string(), "{ok}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 에이전트는 수집 항목에 답장할 곳(`connector`·`raw_id`)을 붙일 수 없다.
/// 붙이게 두면 사람이 `intake.reply`로 에이전트가 고른 곳에 답장하게 된다.
#[tokio::test(flavor = "multi_thread")]
async fn agent_intake_add_cannot_set_reply_target() {
    let (h, _cards) = setup_cfg(&["implement"], true, |_, cfg| {
        cfg.peer_override = Some(Caller::Agent);
    })
    .await;
    let mut ws = connect(&h.socket).await;
    for (i, extra) in [
        json!({"connector": "slack"}),
        json!({"raw_id": "1.1"}),
        json!({"connector": "slack", "raw_id": "1.1"}),
    ]
    .iter()
    .enumerate()
    {
        let mut p = json!({"project": "p1", "title": "가짜 답장 대상"});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let r = call(&mut ws, 1 + i as u64, "intake.add", p).await;
        assert_eq!(r["error"]["code"], 4000, "{r}");
        assert_eq!(r["error"]["data"]["reason"], "human_only", "{r}");
    }
    // 답장할 곳이 없는 메모는 된다
    let r = call(
        &mut ws,
        10,
        "intake.add",
        json!({"project": "p1", "title": "메모", "connector": ""}),
    )
    .await;
    assert!(r["result"]["id"].is_string(), "{r}");
    let l = call(&mut ws, 11, "intake.list", json!({"project": "p1"})).await;
    let items = l["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{l}");
    assert_eq!(items[0]["connector"], "");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 프로젝트 이름은 slug 규칙을 따른다. 손으로 만든 `work/my.proj` 폴더가 있어도 받지 않는다
/// (프로젝트 이름은 주제·환경 변수·프롬프트로 흘러간다).
#[tokio::test(flavor = "multi_thread")]
async fn project_names_follow_the_slug_rule() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    std::fs::create_dir_all(h.ws.root.join("work/my.proj")).unwrap();
    let calls = [
        ("card.add", json!({"project": "my.proj", "title": "x"})),
        ("cards.list", json!({"project": "my.proj"})),
        ("intake.add", json!({"project": "my.proj", "title": "x"})),
        ("intake.list", json!({"project": "my.proj"})),
        (
            "intake.sync_github",
            json!({"project": "my.proj", "repo": "o/r"}),
        ),
        (
            "connectors.save",
            json!({"name": "x", "project": "my.proj", "preset": "custom", "fields": {}}),
        ),
    ];
    for (i, (method, params)) in calls.iter().enumerate() {
        let r = call(&mut ws, 1 + i as u64, method, params.clone()).await;
        assert_eq!(r["error"]["code"], -32602, "{method}: {r}");
    }
    // 같은 메서드도 slug 이름은 받는다
    let r = call(&mut ws, 20, "cards.list", json!({"project": "p1"})).await;
    assert!(r["result"]["cards"].is_array(), "{r}");
    // project.add: slug가 128자를 넘으면 거절하고 폴더도 남기지 않는다
    let long = "a".repeat(129);
    let r = call(&mut ws, 21, "project.add", json!({"name": long})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(!h.ws.root.join("work").join(&long).exists());
    let ok = "b".repeat(128);
    let r = call(&mut ws, 22, "project.add", json!({"name": ok})).await;
    assert_eq!(r["result"]["slug"], ok.as_str(), "{r}");
    // 65자 slug도 받는다(프로젝트 이름 규칙은 128자까지)
    let mid = "c".repeat(65);
    let r = call(&mut ws, 23, "project.add", json!({"name": mid})).await;
    assert_eq!(r["result"]["slug"], mid.as_str(), "{r}");
    let r = call(
        &mut ws,
        24,
        "card.add",
        json!({"project": mid, "title": "긴 프로젝트"}),
    )
    .await;
    assert!(r["result"]["path"].is_string(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 카드를 못 찾음과 여럿이 맞음은 둘 다 -32602지만 이유로 가른다(클라이언트가 다시 물을지 정한다).
#[tokio::test(flavor = "multi_thread")]
async fn card_lookup_failures_carry_reasons() {
    let (h, cards) = setup(&["refine"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "card.get", json!({"card": "nope"})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "not_found", "{r}");
    // 두 카드 ULID의 공통 앞부분(시간 칸)은 둘 다에 맞는다
    let (a, b) = (&cards[0].state.front.id, &cards[1].state.front.id);
    let common: String = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x)
        .collect();
    assert!(!common.is_empty(), "{a} {b}");
    let r = call(&mut ws, 2, "card.advance", json!({"card": common})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "ambiguous", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("2 cards match"),
        "{r}"
    );
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 정책이 이미 허용한 요청(`mode: auto_allow`)은 대기 목록에 없다.
/// (허용 줄은 요청 줄 seq를 알아야 해서 바로 뒤에 따로 쓰인다. 그 사이에 목록을 읽어도 보이지 않아야 한다.)
#[tokio::test(flavor = "multi_thread")]
async fn permissions_pending_skips_policy_allowed_requests() {
    let (h, cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let topic = jc_core::topic::card_topic(&cards[0].rel);
    let req = |mode: &str, tool: &str| {
        json!({"topic": topic, "kind": "permission.requested",
               "body": {"instance": "w-1", "tool": tool, "tool_use_id": "t", "input": {}, "mode": mode}})
    };
    let auto = call(&mut ws, 1, "events.append", req("auto_allow", "Read")).await;
    assert!(auto["result"]["seq"].is_u64(), "{auto}");
    let ask = call(&mut ws, 2, "events.append", req("ask_human", "Bash")).await;
    let ask_seq = ask["result"]["seq"].as_u64().unwrap();
    let r = call(&mut ws, 3, "permissions.pending", json!({})).await;
    let seqs: Vec<u64> = r["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [ask_seq], "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// `permission.resolve`는 `allow`·`request_seq`를 꼭 받는다. 예전에는 빠진·문자열 `allow`를
/// 조용히 거절로, 빠진 `request_seq`를 seq 0으로 읽어 `permission`으로 거절했다.
#[tokio::test(flavor = "multi_thread")]
async fn permission_resolve_needs_allow_and_request_seq() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "permission.resolve", json!({"request_seq": 5})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert_eq!(r["error"]["message"], "params.allow required", "{r}");
    let r = call(
        &mut ws,
        2,
        "permission.resolve",
        json!({"request_seq": 5, "allow": "true"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let msg = r["error"]["message"].as_str().unwrap();
    assert!(msg.starts_with("params.allow: "), "{r}");
    let r = call(&mut ws, 3, "permission.resolve", json!({"allow": true})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert_eq!(r["error"]["message"], "params.request_seq required", "{r}");
    // 모양이 맞으면 예전처럼 처리한다(없는 요청은 `permission`으로 거절).
    let r = call(
        &mut ws,
        4,
        "permission.resolve",
        json!({"request_seq": "999999", "allow": false}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4000, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "permission", "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 주제 없는 `events.append`는 인자 오류(-32602)다. 예전에는 쓰기까지 가서 -32603이 났다.
#[tokio::test(flavor = "multi_thread")]
async fn events_append_needs_a_topic() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    for (i, p) in [
        json!({"kind": "card.note", "body": {}}),
        json!({"topic": "", "kind": "card.note"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(&mut ws, 1 + i as u64, "events.append", p).await;
        assert_eq!(r["error"]["code"], -32602, "{r}");
        assert_eq!(r["error"]["message"], "params.topic required", "{r}");
    }
    let r = call(&mut ws, 9, "events.append", json!({"topic": 3})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(&mut ws, 10, "events.append", json!({"topic": "global"})).await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// `repos`의 항목이 객체가 아니거나 `repo`가 없으면 -32602다. 예전에는 조용히 빼고 카드를 만들었다.
#[tokio::test(flavor = "multi_thread")]
async fn card_add_refuses_malformed_repos() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    for (i, repos) in [
        json!(["app"]),
        json!([{"repo": "app"}, 7]),
        json!([{"branch": "x"}]),
        json!("app"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            &mut ws,
            1 + i as u64,
            "card.add",
            json!({"project": "p1", "title": format!("bad {i}"), "repos": repos}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{repos}: {r}");
        let msg = r["error"]["message"].as_str().unwrap();
        assert!(msg.starts_with("params.repos: "), "{r}");
    }
    // 아무 카드도 생기지 않았다
    let l = call(&mut ws, 20, "cards.list", json!({"project": "p1"})).await;
    assert_eq!(l["result"]["cards"].as_array().unwrap().len(), 2, "{l}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 날 줄을 보내고 다음 응답 하나를 받는다(알림은 건너뛴다).
async fn send_raw(ws: &mut Conn, text: &str) -> Value {
    ws.send(Message::text(text.to_string())).await.unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("method").is_none() {
                return v;
            }
        }
    }
}

/// JSON이지만 요청 모양이 아니면 -32600에 보낸 id를 그대로 싣는다.
/// 예전에는 -32700(PARSE)에 id null이었고 `jsonrpc`는 보지 않았다.
#[tokio::test(flavor = "multi_thread")]
async fn malformed_requests_get_invalid_request_with_their_id() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    for (text, id) in [
        (r#"{"jsonrpc":"2.0","id":41,"params":{}}"#, json!(41)),
        (r#"{"jsonrpc":"2.0","id":"x","method":7}"#, json!("x")),
        (r#"{"id":43,"method":"events.head"}"#, json!(43)),
        (
            r#"{"jsonrpc":"1.0","id":44,"method":"events.head"}"#,
            json!(44),
        ),
        ("[1,2]", Value::Null),
    ] {
        let r = send_raw(&mut ws, text).await;
        assert_eq!(r["error"]["code"], -32600, "{text}: {r}");
        assert_eq!(r["id"], id, "{text}: {r}");
        assert_eq!(r["jsonrpc"], "2.0", "{r}");
    }
    let r = send_raw(&mut ws, "{not json").await;
    assert_eq!(r["error"]["code"], -32700, "{r}");
    assert_eq!(r["id"], Value::Null, "{r}");
    // 연결은 그대로 쓸 수 있다
    let r = call(&mut ws, 50, "events.head", json!({})).await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// `jadecode rpc-stream`처럼 한 연결에 줄을 몰아 보내도(모두 `"jsonrpc":"2.0"`) 줄마다 답한다.
#[tokio::test(flavor = "multi_thread")]
async fn rpc_stream_style_batch_still_works() {
    let (h, cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let card = cards[0].rel.clone();
    let n = 20u64;
    for i in 1..=n {
        let line = format!(
            r#"{{"jsonrpc":"2.0","id":{i},"method":"card.append_event","params":{{"card":"{card}","kind":"msg.note","body":{{"round":1,"i":{i}}}}}}}"#
        );
        ws.send(Message::text(line)).await.unwrap();
    }
    let mut ok = std::collections::BTreeSet::new();
    while (ok.len() as u64) < n {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            assert!(v.get("error").is_none(), "{v}");
            ok.insert(v["id"].as_u64().unwrap());
        }
    }
    assert_eq!(ok, (1..=n).collect());
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 같은 id로 두 번 시작하면 `exists` 거절이다. 예전에는 -32603(서버 내부 오류)이었다.
#[tokio::test(flavor = "multi_thread")]
async fn instance_start_twice_is_an_exists_refusal() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude(dir));
    })
    .await;
    let mut ws = connect(&h.socket).await;
    let p = json!({"role":"worker","project":"p1","bot":"worker","card":cards[0].rel,"id":"w7"});
    let r = call(&mut ws, 1, "instance.start", p.clone()).await;
    assert!(r.get("result").is_some(), "{r}");
    let r = call(&mut ws, 2, "instance.start", p).await;
    assert_eq!(r["error"]["code"], 4000, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "exists", "{r}");
    let r = call(&mut ws, 3, "instance.stop", json!({"instance":"w7"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 정수 칸은 숫자 문자열도 받는다(MCP가 모델이 준 인자를 그대로 넘긴다). `"30"`은 30개다.
#[tokio::test(flavor = "multi_thread")]
async fn events_tail_takes_a_numeric_string_limit() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    for i in 0..40u64 {
        let r = call(
            &mut ws,
            1 + i,
            "events.append",
            json!({"topic": "project/p1/tail", "kind": "msg.note", "body": {"i": i}}),
        )
        .await;
        assert!(r.get("result").is_some(), "{r}");
    }
    let r = call(
        &mut ws,
        100,
        "events.tail",
        json!({"topics": ["project/p1/tail"], "limit": "30"}),
    )
    .await;
    let evs = r["result"]["events"].as_array().unwrap();
    assert_eq!(evs.len(), 30, "{r}");
    assert_eq!(evs[29]["body"]["i"], 39, "{r}");
    let r = call(
        &mut ws,
        101,
        "events.tail",
        json!({"topics": ["project/p1/tail"], "limit": "lots"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("params.limit: "));
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// `permission.request`의 `card`는 인스턴스의 카드와 같아야 한다.
#[tokio::test(flavor = "multi_thread")]
async fn permission_request_card_must_match_the_instance() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude(dir));
    })
    .await;
    let mut ws = connect(&h.socket).await;
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":cards[0].rel,"id":"w5"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let r = call(
        &mut ws,
        2,
        "permission.request",
        json!({"instance":"w5","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"t1",
               "card": cards[1].rel}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4000, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "instance", "{r}");
    // 요청 줄은 남지 않는다
    let tail = call(
        &mut ws,
        3,
        "events.tail",
        json!({"topics":[jc_core::topic::card_topic(&cards[0].rel), jc_core::topic::card_topic(&cards[1].rel)]}),
    )
    .await;
    assert!(
        !tail["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "permission.requested"),
        "{tail}"
    );
    let r = call(&mut ws, 4, "instance.stop", json!({"instance":"w5"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 에이전트 자식 흉내. 가짜 claude가 `RUN_AGENT_CHILD`가 든 줄을 받으면 이 시험 실행 파일을
/// `agent_child_helper`만 돌리게 다시 부른다. 그 프로세스는 인스턴스의 자손이라 서버가 진짜
/// 에이전트 연결로 본다. 요청은 `<dir>/req.json`, 답은 `<dir>/resp.json`.
fn fake_claude_with_child(dir: &std::path::Path) -> String {
    let log = dir.join("fake.log");
    let script = dir.join("fake-claude.sh");
    let exe = std::env::current_exe().unwrap();
    let body = format!(
        r#"#!/bin/sh
echo '{{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{{"name":"jadecode","status":"connected"}}],"tools":[]}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  case "$line" in
    *RUN_AGENT_CHILD*) JC_AGENT_CHILD="{dir}" "{exe}" agent_child_helper --exact --quiet >/dev/null 2>&1 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1,"session_id":"s","usage":{{"input_tokens":1,"output_tokens":1}}}}'
done
"#,
        log = log.display(),
        dir = dir.display(),
        exe = exe.display(),
    );
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

/// 가짜 claude가 부르는 도우미. `JC_AGENT_CHILD`가 없으면(보통 시험 실행) 바로 끝난다.
#[tokio::test(flavor = "multi_thread")]
async fn agent_child_helper() {
    let Ok(dir) = std::env::var("JC_AGENT_CHILD") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let req: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("req.json")).unwrap()).unwrap();
    let mut ws = connect(std::path::Path::new(req["socket"].as_str().unwrap())).await;
    let mut out = vec![];
    for (i, c) in req["calls"].as_array().unwrap().iter().enumerate() {
        out.push(call(&mut ws, i as u64 + 1, c[0].as_str().unwrap(), c[1].clone()).await);
    }
    let tmp = dir.join("resp.tmp");
    std::fs::write(&tmp, Value::Array(out).to_string()).unwrap();
    std::fs::rename(&tmp, dir.join("resp.json")).unwrap();
}

/// 인스턴스에 말을 보낸다. 막 떴으면 잠깐 거절될 수 있어 다시 해 본다.
async fn send_until_accepted(ws: &mut Conn, id: u64, inst: &str, text: &str) {
    let mut r = Value::Null;
    for k in 0..100u64 {
        r = call(
            ws,
            id + k,
            "instance.send",
            json!({"instance": inst, "text": text, "from": "test"}),
        )
        .await;
        if r.get("result").is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("instance {inst} never accepted: {r}");
}

/// 인스턴스 `inst`의 자식 프로세스가 `calls`(`[[메서드, 인자], ...]`)를 부르고 답을 돌려준다.
async fn agent_calls(h: &Harness, ws: &mut Conn, id: u64, inst: &str, calls: Value) -> Vec<Value> {
    let resp = h.dir.join("resp.json");
    let _ = std::fs::remove_file(&resp);
    let req = json!({"socket": h.socket.display().to_string(), "calls": calls});
    std::fs::write(h.dir.join("req.json"), req.to_string()).unwrap();
    send_until_accepted(ws, id, inst, "RUN_AGENT_CHILD").await;
    let t0 = std::time::Instant::now();
    while !resp.exists() {
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "agent child never answered"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(&resp).unwrap()).unwrap()
}

async fn events_on(ws: &mut Conn, id: u64, topic: &str) -> Vec<Value> {
    let tail = call(ws, id, "events.tail", json!({"topics":[topic],"limit":200})).await;
    tail["result"]["events"].as_array().unwrap().clone()
}

/// `msg.post`는 말한 인스턴스를 연결의 프로세스로 정한다: 행위자와 주제를 서버가 붙이고,
/// 완료 보고는 카드를 `waiting_human`으로 옮긴다.
#[tokio::test(flavor = "multi_thread")]
async fn msg_post_from_an_agent_child_is_stamped_by_the_server() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude_with_child(dir));
    })
    .await;
    let mut ws = connect(&h.socket).await;
    let rel = cards[0].rel.clone();
    let r = call(
        &mut ws,
        1,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":rel,"id":"w1"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let topic = jc_core::topic::card_topic(&rel);
    let out = agent_calls(
        &h,
        &mut ws,
        100,
        "w1",
        json!([
            ["msg.post", {"msg": {"kind": "report", "status": "done", "summary": "finished",
                                  "evidence": ["a.txt"]}}],
            ["msg.post", {"msg": {"kind": "ask", "question": "q?"}}],
            ["msg.post", {"msg": {"kind": "ack", "upto": "3"}}],
        ]),
    )
    .await;
    let kinds = ["msg.report_done", "msg.ask", "msg.ack"];
    for (r, k) in out.iter().zip(kinds) {
        assert_eq!(r["result"]["kind"], k, "{r}");
        assert_eq!(r["result"]["topic"], topic.as_str(), "{r}");
    }
    let actor = json!({"role": "worker", "instance": "w1", "card": rel});
    let evs = events_on(&mut ws, 300, &topic).await;
    let done = evs.iter().find(|e| e["kind"] == "msg.report_done").unwrap();
    assert_eq!(
        done["body"],
        json!({"status": "done", "summary": "finished", "evidence": ["a.txt"], "actor": actor})
    );
    let ask = evs.iter().find(|e| e["kind"] == "msg.ask").unwrap();
    assert_eq!(
        ask["body"],
        json!({"question": "q?", "options": [], "actor": actor})
    );
    let ack = evs.iter().find(|e| e["kind"] == "msg.ack").unwrap();
    assert_eq!(ack["body"], json!({"upto": 3, "actor": actor}));
    // 완료 보고는 카드 상태 칸도 바꾼다
    let list = call(&mut ws, 301, "cards.list", json!({})).await;
    let row = list["result"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cards[0].state.front.id.as_str())
        .unwrap();
    assert_eq!(row["status"], "waiting_human", "{row}");
    let r = call(&mut ws, 302, "instance.stop", json!({"instance":"w1"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// `msg.post` 지시는 받는 워커에게 전해지고 받는 쪽 카드 주제에 남는다.
/// 끝난 인스턴스에 보내면 `instance`로 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn msg_post_instruction_lands_on_the_target_card_topic() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude_with_child(dir));
    })
    .await;
    let mut ws = connect(&h.socket).await;
    for (i, (id, c)) in [("w1", &cards[0]), ("w2", &cards[1])].iter().enumerate() {
        let r = call(
            &mut ws,
            1 + i as u64,
            "instance.start",
            json!({"role":"worker","project":"p1","bot":"worker","card":c.rel,"id":id}),
        )
        .await;
        assert!(r.get("result").is_some(), "{r}");
    }
    // 받는 쪽이 말을 받을 수 있을 때까지 기다린다
    send_until_accepted(&mut ws, 10, "w2", "warm-up").await;
    let target = jc_core::topic::card_topic(&cards[1].rel);
    let post =
        json!([["msg.post", {"msg": {"kind": "instruction", "to": "w2", "text": "do-this"}}]]);
    let out = agent_calls(&h, &mut ws, 200, "w1", post.clone()).await;
    assert_eq!(out[0]["result"]["kind"], "msg.instruction", "{}", out[0]);
    assert_eq!(out[0]["result"]["topic"], target.as_str(), "{}", out[0]);
    let evs = events_on(&mut ws, 400, &target).await;
    let ins = evs.iter().find(|e| e["kind"] == "msg.instruction").unwrap();
    assert_eq!(
        ins["body"],
        json!({"to": "w2", "text": "do-this", "reply_to": null,
               "actor": {"role": "worker", "instance": "w1", "card": cards[0].rel}})
    );
    // 말은 받는 인스턴스에 닿는다
    let log = h.dir.join("fake.log");
    let t0 = std::time::Instant::now();
    while !std::fs::read_to_string(&log)
        .unwrap_or_default()
        .contains("do-this")
    {
        assert!(t0.elapsed() < Duration::from_secs(10), "never delivered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 끝난 인스턴스에는 보낼 수 없다
    let r = call(&mut ws, 401, "instance.stop", json!({"instance":"w2"})).await;
    assert!(r.get("result").is_some(), "{r}");
    let out = agent_calls(&h, &mut ws, 500, "w1", post).await;
    assert_eq!(out[0]["error"]["code"], 4000, "{}", out[0]);
    assert_eq!(out[0]["error"]["data"]["reason"], "instance", "{}", out[0]);
    let n = events_on(&mut ws, 700, &target)
        .await
        .iter()
        .filter(|e| e["kind"] == "msg.instruction")
        .count();
    assert_eq!(n, 1, "실패한 지시는 남지 않는다");
    let r = call(&mut ws, 701, "instance.stop", json!({"instance":"w1"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 인스턴스가 아닌 연결(사람, 서버가 띄우지 않은 프로세스)의 `msg.post`는 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn msg_post_from_a_non_instance_is_refused() {
    let (h, _cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(
        &mut ws,
        1,
        "msg.post",
        json!({"msg": {"kind": "error", "message": "boom"}}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4000, "{r}");
    assert_eq!(r["error"]["data"]["reason"], "instance", "{r}");
    // 모양이 틀린 말은 인자 오류다
    let r = call(&mut ws, 2, "msg.post", json!({"msg": {"kind": "shout"}})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 에이전트는 자기 인스턴스의 프로젝트 수집함만 보고 고친다. 다른 프로젝트 항목의
/// `intake.get`·`intake.triage`·`intake.close`는 `not_found`로 거절하고 항목은 그대로다.
/// (예전에는 모든 프로젝트에서 id로 찾아, p1 워커가 p2 항목을 카드로 만들거나 닫을 수 있었다.)
#[tokio::test(flavor = "multi_thread")]
async fn agent_intake_is_scoped_to_its_instance_project() {
    let (h, cards) = setup_cfg(&["implement"], true, |dir, cfg| {
        cfg.claude_bin = Some(fake_claude_with_child(dir));
    })
    .await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "project.add", json!({"name": "p2"})).await;
    assert!(r.get("result").is_some(), "{r}");
    let mut ids = vec![];
    for (i, project) in ["p1", "p2"].iter().enumerate() {
        let r = call(
            &mut ws,
            2 + i as u64,
            "intake.add",
            json!({"project": project, "title": format!("{project} 일")}),
        )
        .await;
        ids.push(r["result"]["id"].as_str().unwrap().to_string());
    }
    let (mine, other) = (ids[0].clone(), ids[1].clone());
    let r = call(
        &mut ws,
        10,
        "instance.start",
        json!({"role":"worker","project":"p1","bot":"worker","card":cards[0].rel,"id":"w1"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let out = agent_calls(
        &h,
        &mut ws,
        100,
        "w1",
        json!([
            ["intake.get", {"id": other}],
            ["intake.triage", {"id": other, "decision": "card"}],
            ["intake.close", {"id": other}],
            ["intake.get", {"id": mine}],
            ["intake.triage", {"id": mine, "decision": "archive"}],
        ]),
    )
    .await;
    for r in &out[..3] {
        assert_eq!(r["error"]["code"], 4000, "{r}");
        assert_eq!(r["error"]["data"]["reason"], "not_found", "{r}");
    }
    assert_eq!(out[3]["result"]["item"]["id"], mine.as_str(), "{}", out[3]);
    assert_eq!(out[4]["result"]["decision"], "archive", "{}", out[4]);
    // 다른 프로젝트 항목은 그대로 새 항목이다(사람은 모든 프로젝트에서 찾는다)
    let r = call(&mut ws, 300, "intake.get", json!({"id": other})).await;
    assert_eq!(r["result"]["item"]["state"], "new", "{r}");
    let r = call(&mut ws, 301, "instance.stop", json!({"instance":"w1"})).await;
    assert!(r.get("result").is_some(), "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}

/// 정해진 종류인데 모양이 어긋난 본문은 그대로 넣되 `server.stats`의 `malformed_bodies`로 센다.
/// 모양이 맞는 본문과 모양이 정해지지 않은 종류는 세지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn stats_count_malformed_bodies() {
    let (h, cards) = setup(&["implement"]).await;
    let mut ws = connect(&h.socket).await;
    let r = call(&mut ws, 1, "server.stats", json!({})).await;
    assert_eq!(r["result"]["malformed_bodies"], 0, "{r}");
    let actor = json!({"role": "worker", "instance": "w1", "card": null});
    let appends = [
        ("msg.error", json!({"message": "ok", "actor": actor})),
        ("msg.error", json!({"oops": true})),
        ("test.free_form", json!({"anything": 1})),
    ];
    for (i, (kind, body)) in appends.iter().enumerate() {
        let r = call(
            &mut ws,
            10 + i as u64,
            "events.append",
            json!({"topic": "project/p1", "kind": kind, "body": body}),
        )
        .await;
        assert!(r.get("result").is_some(), "넣기는 막지 않는다: {r}");
    }
    let r = call(
        &mut ws,
        20,
        "card.append_event",
        json!({"card": cards[0].rel, "kind": "msg.ack", "body": {"upto": "nope"}}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let r = call(&mut ws, 21, "server.stats", json!({})).await;
    assert_eq!(r["result"]["malformed_bodies"], 2, "{r}");
    h.client.abort();
    let _ = std::fs::remove_dir_all(&h.dir);
}
