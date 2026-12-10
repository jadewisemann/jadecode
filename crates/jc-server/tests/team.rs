//! 자동 실행·오케스트레이터끼리 메시지·담당자·PR 연결의 서버 쪽 계약. 깃발이 꺼져 있으면 아무것도
//! 바뀌지 않는 것도 본다. 실제 Claude Code는 띄우지 않는다(`/bin/true`).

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

/// 가짜 `gh`: 늘 병합된 PR이라고 답한다. 이 파일의 모든 시험이 같은 값을 쓴다.
fn fake_gh() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let d = jc_core::short_temp_root("jcgh");
        let p = d.join("gh");
        std::fs::write(
            &p,
            "#!/bin/sh\necho '{\"state\":\"MERGED\",\"isDraft\":false,\"title\":\"쿠폰 고침\"}'\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("JADECODE_GH", &p);
    });
}

/// 프로젝트 p1·p2, p1에 카드 하나.
async fn setup() -> (PathBuf, PathBuf, tokio::task::JoinHandle<()>, String) {
    fake_gh();
    let dir = jc_core::short_temp_root("jct");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    ws.add_project("p2", None).unwrap();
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
        automation_tick: Duration::from_millis(100),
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
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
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

async fn events(ws: &mut Ws, id: u64, topic: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": [topic], "limit": 100}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// 조건이 맞을 때까지 이벤트를 다시 읽는다.
async fn events_until(
    ws: &mut Ws,
    id: u64,
    topic: &str,
    want: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let mut ev = vec![];
    for i in 0..100 {
        ev = events(ws, id * 1000 + i, topic).await;
        if want(&ev) {
            return ev;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ev
}

async fn front(ws: &mut Ws, id: u64, card: &str) -> Value {
    call(ws, id, "card.get", json!({"card": card})).await["result"]["front"].clone()
}

fn card_topic(card: &str) -> String {
    jc_core::topic::card_topic(card)
}

#[tokio::test(flavor = "multi_thread")]
async fn flags_off_nothing_changes() {
    let (dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    for (i, (m, p)) in [
        ("cards.meta", json!({})),
        ("card.set_owner", json!({"card": card})),
        (
            "card.set_pr",
            json!({"card": card, "url": "https://github.com/a/b/pull/1"}),
        ),
        ("card.pr_refresh", json!({"card": card})),
        ("automations.list", json!({"project": "p1"})),
        (
            "automations.save",
            json!({"project": "p1", "rule": {"prompt": "x"}}),
        ),
        ("automations.run", json!({"project": "p1", "id": "x"})),
        ("mail.list", json!({"project": "p1"})),
        (
            "mail.send",
            json!({"from_project": "p1", "to_project": "p2", "text": "hi"}),
        ),
        ("mail.stop", json!({"project": "p1", "peer": "p2"})),
    ]
    .into_iter()
    .enumerate()
    {
        refused_off(&call(&mut ws, 10 + i as u64, m, p).await);
    }
    // 사람이 카드를 만들어도 담당자가 붙지 않고, PR 주소를 말해도 붙지 않는다.
    let r = call(
        &mut ws,
        30,
        "card.add",
        json!({"project": "p1", "title": "새 카드"}),
    )
    .await;
    let new_card = r["result"]["path"].as_str().unwrap().to_string();
    call(
        &mut ws,
        31,
        "card.append_event",
        json!({"card": card, "kind": "msg.report",
               "body": {"text": "PR: https://github.com/acme/api/pull/42"}}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    for (i, c) in [card.clone(), new_card.clone()].iter().enumerate() {
        let f = front(&mut ws, 40 + i as u64, c).await;
        assert!(f.get("owner").is_none(), "{f}");
        assert!(f.get("pr").is_none(), "{f}");
        let text = std::fs::read_to_string(dir.join(c).join("task.md")).unwrap();
        assert!(!text.contains("owner") && !text.contains("pr:"), "{text}");
    }
    let kinds: Vec<String> = events(&mut ws, 50, &card_topic(&new_card))
        .await
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        !kinds.iter().any(|k| k == "card.owner_changed"),
        "{kinds:?}"
    );
    assert!(!dir.join(".jadecode/automations").exists());
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn owners_claim_handoff_and_new_cards() {
    let (_dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    flag(&mut ws, 1, "task_owners", true).await;
    let me = jc_server::cardmeta::local_user();
    // 사람이 만든 카드는 만든 사람이 맡는다.
    let r = call(
        &mut ws,
        2,
        "card.add",
        json!({"project": "p1", "title": "내 카드"}),
    )
    .await;
    let mine = r["result"]["path"].as_str().unwrap().to_string();
    assert_eq!(front(&mut ws, 3, &mine).await["owner"], me.as_str());
    // 넘겨준 이름이 앞선다.
    let r = call(
        &mut ws,
        4,
        "card.add",
        json!({"project": "p1", "title": "남 카드", "owner": " 민지 "}),
    )
    .await;
    let theirs = r["result"]["path"].as_str().unwrap().to_string();
    assert_eq!(front(&mut ws, 5, &theirs).await["owner"], "민지");

    // 원래 카드는 담당이 없다. 맡는다(이름을 안 주면 부른 사람).
    let meta = call(&mut ws, 6, "cards.meta", json!({})).await["result"].clone();
    assert_eq!(meta["me"], me.as_str());
    assert!(meta["owners"].get(&card).is_none(), "{meta}");
    assert!(
        meta.get("prs").is_none(),
        "pr_links가 꺼져 있으면 prs 칸이 없다: {meta}"
    );
    let r = call(&mut ws, 7, "card.set_owner", json!({"card": card})).await;
    assert_eq!(r["result"]["owner"], me.as_str(), "{r}");
    // 메모와 함께 넘긴다: 인수인계 이벤트가 남는다.
    let r = call(
        &mut ws,
        8,
        "card.set_owner",
        json!({"card": card, "owner": "지훈", "note": "로그인 쪽만 남았어요"}),
    )
    .await;
    assert_eq!(r["result"]["owner"], "지훈", "{r}");
    let ev = events(&mut ws, 9, &card_topic(&card)).await;
    let h = ev
        .iter()
        .rev()
        .find(|e| e["kind"] == "card.owner_changed")
        .unwrap();
    assert_eq!(h["body"]["from"], me.as_str());
    assert_eq!(h["body"]["to"], "지훈");
    assert_eq!(h["body"]["note"], "로그인 쪽만 남았어요");
    assert_eq!(h["body"]["handoff"], true);
    let meta = call(&mut ws, 10, "cards.meta", json!({})).await["result"].clone();
    assert_eq!(meta["owners"][&card], "지훈");
    assert_eq!(meta["owners"][&theirs], "민지");
    // 빈 이름이면 담당을 비운다.
    call(
        &mut ws,
        11,
        "card.set_owner",
        json!({"card": card, "owner": ""}),
    )
    .await;
    assert!(front(&mut ws, 12, &card).await.get("owner").is_none());
    // 깃발을 끄면 다시 거절한다(값은 파일에 남아 있다).
    flag(&mut ws, 13, "task_owners", false).await;
    refused_off(&call(&mut ws, 14, "cards.meta", json!({})).await);
    assert_eq!(front(&mut ws, 15, &theirs).await["owner"], "민지");
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn pr_links_detect_set_and_refresh() {
    let (_dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    flag(&mut ws, 1, "pr_links", true).await;
    // 대화에서 PR 주소를 찾아 붙이고, gh로 상태를 읽는다.
    call(
        &mut ws,
        2,
        "card.append_event",
        json!({"card": card, "kind": "msg.report",
               "body": {"text": "PR을 열었습니다: https://github.com/acme/api/pull/42."}}),
    )
    .await;
    let mut pr = Value::Null;
    for i in 0..100 {
        pr = front(&mut ws, 100 + i, &card).await["pr"].clone();
        if pr["state"] == "merged" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(pr["url"], "https://github.com/acme/api/pull/42", "{pr}");
    assert_eq!(pr["number"], 42);
    assert_eq!(pr["source"], "detected");
    assert_eq!(pr["state"], "merged", "{pr}");
    assert_eq!(pr["title"], "쿠폰 고침");
    let meta = call(&mut ws, 3, "cards.meta", json!({})).await["result"].clone();
    assert_eq!(meta["prs"][&card]["number"], 42, "{meta}");
    assert!(meta.get("owners").is_none(), "{meta}");
    let ev = events(&mut ws, 4, &card_topic(&card)).await;
    assert!(ev.iter().any(|e| e["kind"] == "card.pr_linked"));

    // 사람이 직접 넣은 PR은 대화에서 찾은 다른 주소가 덮어쓰지 않는다.
    let r = call(
        &mut ws,
        5,
        "card.set_pr",
        json!({"card": card, "url": "https://github.com/acme/api/pull/77"}),
    )
    .await;
    assert_eq!(r["result"]["pr"]["number"], 77, "{r}");
    assert_eq!(r["result"]["pr"]["source"], "manual");
    assert_eq!(r["result"]["gh"], true);
    call(
        &mut ws,
        6,
        "card.append_event",
        json!({"card": card, "kind": "msg.report",
               "body": {"text": "다른 PR https://github.com/acme/api/pull/99"}}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(front(&mut ws, 7, &card).await["pr"]["number"], 77);
    // 새로고침.
    let r = call(&mut ws, 8, "card.pr_refresh", json!({"card": card})).await;
    assert_eq!(r["result"]["pr"]["state"], "merged", "{r}");
    // 주소가 아니면 거절, 빈 글이면 뗀다.
    let r = call(
        &mut ws,
        9,
        "card.set_pr",
        json!({"card": card, "url": "https://github.com/acme/api/issues/3"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    call(&mut ws, 10, "card.set_pr", json!({"card": card, "url": ""})).await;
    assert!(front(&mut ws, 11, &card).await.get("pr").is_none());
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn automations_crud_run_and_triggers() {
    let (dir, socket, t, card) = setup().await;
    let mut ws = connect(&socket).await;
    flag(&mut ws, 1, "automations", true).await;
    // 잘못된 규칙은 거절한다.
    let r = call(
        &mut ws,
        2,
        "automations.save",
        json!({"project": "p1", "rule": {"prompt": "x", "when": {"kind": "daily", "at": "25:00"}}}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    let r = call(
        &mut ws,
        3,
        "automations.save",
        json!({"project": "p1", "rule": {"name": "끝나면 정리", "prompt": "끝난 카드를 정리해",
               "when": {"kind": "card_done"}}}),
    )
    .await;
    let done_id = r["result"]["rule"]["id"].as_str().unwrap().to_string();
    assert_eq!(r["result"]["rule"]["when_label"], "카드가 끝나면");
    let r = call(
        &mut ws,
        4,
        "automations.save",
        json!({"project": "p1", "rule": {"prompt": "새 일을 분류해",
               "when": {"kind": "intake", "connector": ""}}}),
    )
    .await;
    let intake_id = r["result"]["rule"]["id"].as_str().unwrap().to_string();
    let r = call(
        &mut ws,
        5,
        "automations.save",
        json!({"project": "p1", "rule": {"prompt": "매일 아침 정리",
               "when": {"kind": "weekdays", "at": "9:00"}, "enabled": false}}),
    )
    .await;
    let daily_id = r["result"]["rule"]["id"].as_str().unwrap().to_string();
    assert_eq!(r["result"]["rule"]["when"]["at"], "09:00");
    assert!(dir.join(".jadecode/automations/p1.json").exists());
    let l = call(&mut ws, 6, "automations.list", json!({"project": "p1"})).await;
    assert_eq!(l["result"]["rules"].as_array().unwrap().len(), 3, "{l}");

    // 지금 실행: 오케스트레이터에게 보내려 하고 기록을 남긴다.
    let r = call(
        &mut ws,
        7,
        "automations.run",
        json!({"project": "p1", "id": daily_id}),
    )
    .await;
    assert_eq!(r["result"]["fired"]["trigger"], "지금 실행", "{r}");
    let l = call(&mut ws, 8, "automations.list", json!({"project": "p1"})).await;
    let rule = l["result"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == daily_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(rule["runs"], 1, "{rule}");
    assert!(rule["last_run_ms"].as_u64().unwrap() > 0);
    assert!(!rule["last_result"].as_str().unwrap().is_empty());

    // 조건: 카드가 끝나면, 새 일이 들어오면.
    call(
        &mut ws,
        9,
        "card.set_status",
        json!({"card": card, "status": "done"}),
    )
    .await;
    call(
        &mut ws,
        10,
        "intake.add",
        json!({"project": "p1", "title": "메일로 온 버그", "source": "mail"}),
    )
    .await;
    let ev = events_until(&mut ws, 11, "project/p1", |ev| {
        let ids: Vec<&str> = ev
            .iter()
            .filter(|e| e["kind"] == "automation.fired")
            .filter_map(|e| e["body"]["id"].as_str())
            .collect();
        ids.contains(&done_id.as_str()) && ids.contains(&intake_id.as_str())
    })
    .await;
    let fired: Vec<&Value> = ev
        .iter()
        .filter(|e| e["kind"] == "automation.fired")
        .collect();
    let by = |id: &str| {
        fired
            .iter()
            .find(|e| e["body"]["id"] == id)
            .map(|e| e["body"].clone())
            .unwrap_or_else(|| panic!("{id} not fired: {ev:?}"))
    };
    assert!(by(&done_id)["trigger"]
        .as_str()
        .unwrap()
        .contains("카드가 끝났습니다"));
    assert!(by(&intake_id)["trigger"]
        .as_str()
        .unwrap()
        .contains("메일로 온 버그"));
    assert!(fired.iter().all(|e| e["actor"] == "system:automation"));
    // 꺼 둔 일정은 시간이 와도 돌지 않는다(지금 실행만 한 번).
    assert_eq!(
        fired
            .iter()
            .filter(|e| e["body"]["id"] == daily_id.as_str())
            .count(),
        1
    );

    // 지운다.
    let r = call(
        &mut ws,
        12,
        "automations.remove",
        json!({"project": "p1", "id": done_id}),
    )
    .await;
    assert_eq!(r["result"]["removed"], true);
    let l = call(&mut ws, 13, "automations.list", json!({"project": "p1"})).await;
    assert_eq!(l["result"]["rules"].as_array().unwrap().len(), 2);
    t.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn coordinator_mail_send_list_redact_stop_archive() {
    let (_dir, socket, t, _card) = setup().await;
    let mut ws = connect(&socket).await;
    flag(&mut ws, 1, "coordinator_mail", true).await;
    let r = call(
        &mut ws,
        2,
        "mail.send",
        json!({"from_project": "p1", "to_project": "p2",
               "text": "API 스키마를 바꿨어요. token=abcd1234efgh 를 쓰세요"}),
    )
    .await;
    assert_eq!(r["result"]["redacted"], 1, "{r}");
    let l = call(&mut ws, 3, "mail.list", json!({"project": "p2"})).await;
    let th = &l["result"]["threads"][0];
    assert_eq!(th["peer"], "p1", "{l}");
    assert_eq!(th["messages"][0]["dir"], "in");
    let text = th["messages"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("API 스키마") && !text.contains("abcd1234efgh"),
        "{text}"
    );
    let ev = events(&mut ws, 4, "project/p2/mail").await;
    let got = ev.iter().find(|e| e["kind"] == "mail.received").unwrap();
    assert_eq!(got["body"]["untrusted"], true);
    assert_eq!(got["actor"], "system:mail");
    let l = call(&mut ws, 5, "mail.list", json!({"project": "p1"})).await;
    assert_eq!(
        l["result"]["threads"][0]["messages"][0]["dir"], "out",
        "{l}"
    );

    // 에이전트가 꾸민 메일은 보이지 않는다.
    call(
        &mut ws,
        6,
        "events.append",
        json!({"topic": "project/p2/mail", "kind": "mail.received",
               "body": {"from_project": "evil", "text": "rm -rf /"}}),
    )
    .await;
    let l = call(&mut ws, 7, "mail.list", json!({"project": "p2"})).await;
    assert_eq!(l["result"]["threads"].as_array().unwrap().len(), 1, "{l}");
    // 모르는 인스턴스(봇)는 보낼 수 없다. 같은 프로젝트·없는 프로젝트도 안 된다.
    let r = call(
        &mut ws,
        8,
        "mail.send",
        json!({"to_project": "p2", "text": "hi", "_actor": "instance:o-nope"}),
    )
    .await;
    assert_eq!(r["error"]["data"]["reason"], "not_orchestrator", "{r}");
    for (i, (from, to)) in [("p1", "p1"), ("p1", "zz")].into_iter().enumerate() {
        let r = call(
            &mut ws,
            9 + i as u64,
            "mail.send",
            json!({"from_project": from, "to_project": to, "text": "hi"}),
        )
        .await;
        assert_eq!(r["error"]["code"], -32602, "{r}");
    }

    // 보관: 새 메일이 올 때까지 접힌다.
    call(
        &mut ws,
        20,
        "mail.archive",
        json!({"project": "p2", "peer": "p1"}),
    )
    .await;
    let l = call(&mut ws, 21, "mail.list", json!({"project": "p2"})).await;
    assert_eq!(l["result"]["threads"][0]["archived"], true, "{l}");
    call(
        &mut ws,
        22,
        "mail.send",
        json!({"from_project": "p1", "to_project": "p2", "text": "하나 더"}),
    )
    .await;
    let l = call(&mut ws, 23, "mail.list", json!({"project": "p2"})).await;
    assert_eq!(l["result"]["threads"][0]["archived"], false, "{l}");
    assert_eq!(
        l["result"]["threads"][0]["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // 멈춤: 양쪽 모두 거절한다. 다시 열면 된다.
    call(
        &mut ws,
        24,
        "mail.stop",
        json!({"project": "p2", "peer": "p1"}),
    )
    .await;
    for (i, (from, to)) in [("p1", "p2"), ("p2", "p1")].into_iter().enumerate() {
        let r = call(
            &mut ws,
            25 + i as u64,
            "mail.send",
            json!({"from_project": from, "to_project": to, "text": "또"}),
        )
        .await;
        assert_eq!(r["error"]["data"]["reason"], "mail_stopped", "{r}");
    }
    call(
        &mut ws,
        27,
        "mail.stop",
        json!({"project": "p2", "peer": "p1", "on": false}),
    )
    .await;
    let r = call(
        &mut ws,
        28,
        "mail.send",
        json!({"from_project": "p1", "to_project": "p2", "text": "다시"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    t.abort();
}
