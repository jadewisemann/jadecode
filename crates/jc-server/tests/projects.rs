//! Cursor Projects 풍 기능(맥락 파일·조정만 하는 오케스트레이터·하위 카드·완료 후 검토)의 서버 쪽
//! 계약. 깃발이 꺼져 있으면 아무것도 바뀌지 않는 것도 본다. 실제 Claude Code는 띄우지 않는다.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

fn dud_bin() -> String {
    if cfg!(target_os = "macos") {
        "/usr/bin/true".to_string()
    } else {
        "/bin/true".to_string()
    }
}

/// 프로젝트 p1, 카드 하나(implement → verify).
async fn setup() -> (PathBuf, PathBuf, tokio::task::JoinHandle<()>, String) {
    let dir = jc_core::short_temp_root("jcj");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: "probe".into(),
            path: vec!["implement".into(), "verify".into()],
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
        claude_bin: Some(dud_bin()),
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
    (dir, socket, t, card)
}

async fn connect(socket: &std::path::Path) -> Ws {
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

async fn flag(ws: &mut Ws, id: u64, name: &str, on: bool) {
    let r = call(ws, id, "features.set", json!({"id": name, "on": on})).await;
    assert_eq!(r["result"]["features"][name], on, "{r}");
}

fn refused_off(r: &Value) {
    assert_eq!(r["error"]["data"]["reason"], "feature_off", "{r}");
}

/// 카드 주제의 최근 이벤트 종류들.
async fn kinds(ws: &mut Ws, id: u64, topic: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": [topic], "limit": 50}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// 열린 받은 편지함 항목(조건이 맞을 때까지 잠깐 기다린다).
async fn inbox_until(ws: &mut Ws, id: u64, want: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut items = vec![];
    for i in 0..50 {
        let r = call(ws, id * 100 + i, "inbox.list", json!({})).await;
        items = r["result"]["items"].as_array().cloned().unwrap_or_default();
        if want(&items) {
            return items;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    items
}

async fn card_front(ws: &mut Ws, id: u64, card: &str) -> Value {
    call(ws, id, "card.get", json!({"card": card})).await["result"]["front"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn context_files_need_the_flag_and_round_trip() {
    let (dir, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    // 꺼져 있으면 거절하고 파일도 만들지 않는다.
    refused_off(&call(&mut ws, 1, "context.list", json!({"project": "p1"})).await);
    refused_off(
        &call(
            &mut ws,
            2,
            "context.put",
            json!({"project": "p1", "name": "a", "text": "x"}),
        )
        .await,
    );
    assert!(!dir.join("work/p1/context").exists());

    flag(&mut ws, 3, "project_context", true).await;
    let l = call(&mut ws, 4, "context.list", json!({"project": "p1"})).await;
    assert_eq!(l["result"]["files"], json!([]), "{l}");
    assert_eq!(l["result"]["dir"], "work/p1/context");

    let p = call(
        &mut ws,
        5,
        "context.put",
        json!({"project": "p1", "name": "conventions", "text": "# 규칙\n- 커밋은 작게"}),
    )
    .await;
    assert_eq!(p["result"]["name"], "conventions.md", "{p}");
    // 봇은 덧붙인다.
    call(
        &mut ws,
        6,
        "context.put",
        json!({"project": "p1", "name": "conventions.md", "text": "- 테스트 먼저", "append": true,
               "_actor": "instance:w-test"}),
    )
    .await;
    let g = call(
        &mut ws,
        7,
        "context.get",
        json!({"project": "p1", "name": "conventions.md"}),
    )
    .await;
    assert_eq!(g["result"]["title"], "규칙");
    assert_eq!(
        g["result"]["text"],
        "# 규칙\n- 커밋은 작게\n\n- 테스트 먼저"
    );
    let l = call(&mut ws, 8, "context.list", json!({"project": "p1"})).await;
    assert_eq!(l["result"]["files"][0]["name"], "conventions.md");
    assert_eq!(l["result"]["files"][0]["title"], "규칙");
    assert!(dir.join("work/p1/context/conventions.md").is_file());

    // 나쁜 이름·없는 프로젝트·없는 파일.
    let bad = call(
        &mut ws,
        9,
        "context.put",
        json!({"project": "p1", "name": "../x", "text": "x"}),
    )
    .await;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    let bad = call(&mut ws, 10, "context.list", json!({"project": "nope"})).await;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    let bad = call(
        &mut ws,
        11,
        "context.get",
        json!({"project": "p1", "name": "missing"}),
    )
    .await;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");

    // 바뀔 때마다 프로젝트 주제에 남는다(봇이 쓴 것은 봇이 주체).
    let evs = kinds(&mut ws, 12, "project/p1").await;
    let changed: Vec<&Value> = evs
        .iter()
        .filter(|e| e["kind"] == "context.changed")
        .collect();
    assert_eq!(changed.len(), 2, "{evs:?}");
    assert_eq!(changed[1]["actor"], "instance:w-test");

    // 카드 폴더로 오해하지 않는다(카드 목록은 그대로).
    let c = call(&mut ws, 13, "cards.list", json!({})).await;
    assert_eq!(c["result"]["cards"].as_array().unwrap().len(), 1, "{c}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn split_card_into_children_with_progress() {
    let (_dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    refused_off(
        &call(
            &mut ws,
            1,
            "card.split",
            json!({"card": card, "children": ["a"]}),
        )
        .await,
    );
    refused_off(&call(&mut ws, 2, "cards.links", json!({})).await);

    flag(&mut ws, 3, "fan_out", true).await;
    let r = call(
        &mut ws,
        4,
        "card.split",
        json!({"card": card, "children": ["login api", {"title": "login ui", "body": "## 목표\n화면"}]}),
    )
    .await;
    let kids: Vec<String> = r["result"]["cards"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(kids.len(), 2);
    assert_eq!(r["result"]["parent"], card.as_str());
    // 하위 카드는 부모의 단계 경로로 시작한다.
    let f = card_front(&mut ws, 5, &kids[0]).await;
    assert_eq!(f["parent"], card.as_str());
    assert_eq!(f["path"], json!(["implement", "verify"]));

    // 부모를 id로 줘도 경로로 맞춘다.
    let pid = card_front(&mut ws, 6, &card).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = call(
        &mut ws,
        7,
        "card.add",
        json!({"project": "p1", "title": "login docs", "parent": pid}),
    )
    .await;
    let third = r["result"]["path"].as_str().unwrap().to_string();
    assert_eq!(
        card_front(&mut ws, 8, &third).await["parent"],
        card.as_str()
    );
    // 없는 부모는 거절한다.
    let bad = call(
        &mut ws,
        9,
        "card.add",
        json!({"project": "p1", "title": "x", "parent": "no-such-card"}),
    )
    .await;
    assert_eq!(bad["error"]["code"], -32602, "{bad}");

    let l = call(&mut ws, 10, "cards.links", json!({"project": "p1"})).await;
    let links = l["result"]["links"].as_array().unwrap();
    assert_eq!(links.len(), 3, "{l}");
    assert!(links.iter().all(|x| x["parent"] == card.as_str()));
    assert!(kinds(&mut ws, 11, &jc_core::topic::card_topic(&card))
        .await
        .iter()
        .any(|e| e["kind"] == "card.split"));

    // 하위 카드가 모두 끝나면 부모에 알린다(마지막 하나 전에는 없다).
    let mut id = 20;
    for (i, k) in kids.iter().chain([&third]).enumerate() {
        call(
            &mut ws,
            id,
            "card.set_status",
            json!({"card": k, "status": "done"}),
        )
        .await;
        id += 1;
        let done = kinds(&mut ws, id, &jc_core::topic::card_topic(&card))
            .await
            .iter()
            .any(|e| e["kind"] == "card.children_done");
        id += 1;
        assert_eq!(done, i == 2, "after {i}");
    }
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn card_add_with_parent_is_unchanged_when_off() {
    let (_dir, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    // 깃발이 꺼져 있으면 parent를 그대로 적는다(예전 동작).
    let r = call(
        &mut ws,
        1,
        "card.add",
        json!({"project": "p1", "title": "x", "parent": "whatever"}),
    )
    .await;
    let p = r["result"]["path"].as_str().unwrap().to_string();
    assert_eq!(card_front(&mut ws, 2, &p).await["parent"], "whatever");
    t.abort();
}

/// 워커가 끝났다고 보고한다(MCP `report(status=done)`이 하는 것과 같게).
async fn report_done(ws: &mut Ws, id: u64, card: &str, summary: &str) {
    call(
        ws,
        id,
        "card.set_status",
        json!({"card": card, "status": "waiting_human", "_actor": "instance:w-1"}),
    )
    .await;
    let r = call(
        ws,
        id + 1,
        "events.append",
        json!({"topic": jc_core::topic::card_topic(card), "kind": "msg.report_done",
               "body": {"status": "done", "summary": summary,
                        "actor": {"role": "worker", "instance": "w-1", "card": card}},
               "_actor": "instance:w-1"}),
    )
    .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn report_done_without_review_flag_opens_nothing() {
    let (_dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    report_done(&mut ws, 1, &card, "끝").await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let r = call(&mut ws, 3, "inbox.list", json!({})).await;
    assert_eq!(r["result"]["items"], json!([]), "{r}");
    // 봇도 예전처럼 카드를 옮길 수 있다.
    let a = call(
        &mut ws,
        4,
        "card.advance",
        json!({"card": card, "_actor": "instance:w-1"}),
    )
    .await;
    assert_eq!(a["result"]["stage"], "verify", "{a}");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn review_return_accept_and_return() {
    let (_dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    flag(&mut ws, 1, "review_return", true).await;
    report_done(&mut ws, 2, &card, "로그인 막기 끝").await;

    let items = inbox_until(&mut ws, 4, |i| i.iter().any(|x| x["review"] == true)).await;
    let q = items
        .iter()
        .find(|x| x["review"] == true)
        .unwrap_or_else(|| panic!("{items:?}"))
        .clone();
    assert_eq!(q["card"], card.as_str());
    assert_eq!(q["options"], json!(["받기", "돌려보내기"]));
    assert!(q["summary"].as_str().unwrap().contains("로그인 막기 끝"));

    // 사람이 받기 전에는 봇이 옮기지 못한다.
    let a = call(
        &mut ws,
        5,
        "card.advance",
        json!({"card": card, "_actor": "instance:o-1"}),
    )
    .await;
    assert_eq!(a["error"]["data"]["reason"], "review_pending", "{a}");

    // 받기 → 다음 단계로, 질문이 닫힌다.
    let r = call(
        &mut ws,
        6,
        "inbox.answer",
        json!({"reply_to": q["seq"], "text": "받기"}),
    )
    .await;
    assert_eq!(r["result"]["review"], "accepted", "{r}");
    assert_eq!(r["result"]["stage"], "verify");
    let f = card_front(&mut ws, 7, &card).await;
    assert_eq!(f["stage"], "verify");
    assert_eq!(f["status"], "idle");
    let items = inbox_until(&mut ws, 8, |i| i.is_empty()).await;
    assert!(items.is_empty(), "{items:?}");

    // 다음 단계도 끝났다고 보고 → 돌려보내기(메모). 봇이 떠 있지 않아도 돌려보낸 것은 남는다.
    report_done(&mut ws, 9, &card, "검증 끝").await;
    let items = inbox_until(&mut ws, 11, |i| i.iter().any(|x| x["review"] == true)).await;
    let q = items.iter().find(|x| x["review"] == true).unwrap().clone();
    let r = call(
        &mut ws,
        12,
        "inbox.answer",
        json!({"reply_to": q["seq"], "text": "돌려보내기: 실패 경로 테스트가 없다"}),
    )
    .await;
    assert_eq!(r["result"]["review"], "returned", "{r}");
    let f = card_front(&mut ws, 13, &card).await;
    assert_eq!(f["stage"], "verify", "돌려보내면 단계는 그대로");
    let evs = kinds(&mut ws, 14, &jc_core::topic::card_topic(&card)).await;
    let ret = evs
        .iter()
        .find(|e| e["kind"] == "card.review_returned")
        .unwrap_or_else(|| panic!("{evs:?}"));
    assert_eq!(ret["body"]["note"], "실패 경로 테스트가 없다");
    assert!(evs
        .iter()
        .any(|e| e["kind"] == "msg.human" && e["body"]["review"] == "returned"));
    let items = inbox_until(&mut ws, 15, |i| i.is_empty()).await;
    assert!(items.is_empty(), "{items:?}");

    // 경로 끝에서 받으면 카드가 끝난다.
    report_done(&mut ws, 16, &card, "다시 끝").await;
    let items = inbox_until(&mut ws, 18, |i| i.iter().any(|x| x["review"] == true)).await;
    let q = items.iter().find(|x| x["review"] == true).unwrap().clone();
    let r = call(
        &mut ws,
        19,
        "inbox.answer",
        json!({"reply_to": q["seq"], "option": "받기"}),
    )
    .await;
    assert_eq!(r["result"]["done"], true, "{r}");
    assert_eq!(card_front(&mut ws, 20, &card).await["status"], "done");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn strict_coordinator_policy_and_briefs() {
    let (dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    let p = call(&mut ws, 1, "policy.get", json!({})).await;
    assert!(p["result"].get("coordinator").is_none(), "{p}");

    use jc_server::instances::{build_brief, build_spec, Role};
    let orch = || {
        build_spec(
            &dir,
            "o-1".into(),
            Role::Orchestrator,
            "p1".into(),
            None,
            "orchestrator",
            None,
        )
        .unwrap()
    };
    let worker = || {
        build_spec(
            &dir,
            "w-1".into(),
            Role::Worker,
            "p1".into(),
            Some(card.clone()),
            "worker",
            None,
        )
        .unwrap()
    };
    // 모두 꺼져 있으면 브리프에 덧말이 없다.
    let off = build_brief(&orch());
    for s in ["조정만 한다", "프로젝트 맥락", "하위 카드", "완료 후 검토"] {
        assert!(!off.contains(s), "{s} in {off}");
    }
    assert!(!build_brief(&worker()).contains("프로젝트 맥락"));
    assert!(!worker()
        .add_dirs
        .iter()
        .any(|d| d.ends_with("work/p1/context")));

    for (i, f) in [
        "strict_coordinator",
        "project_context",
        "fan_out",
        "review_return",
    ]
    .iter()
    .enumerate()
    {
        flag(&mut ws, 10 + i as u64, f, true).await;
    }
    let p = call(&mut ws, 20, "policy.get", json!({})).await;
    assert_eq!(p["result"]["coordinator"]["strict"], true, "{p}");
    assert!(p["result"]["coordinator"]["denied"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "Edit"));
    let on = build_brief(&orch());
    for s in ["조정만 한다", "프로젝트 맥락", "card_split", "완료 후 검토"] {
        assert!(on.contains(s), "{s} not in {on}");
    }
    let w = worker();
    assert!(w.add_dirs.iter().any(|d| d.ends_with("work/p1/context")));
    let wb = build_brief(&w);
    assert!(
        wb.contains("context_write") && wb.contains("돌려보내면"),
        "{wb}"
    );
    assert!(!wb.contains("조정만 한다"));
    t.abort();
}
