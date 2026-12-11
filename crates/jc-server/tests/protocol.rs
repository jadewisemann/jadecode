//! 프로토콜 정비: server.hello, op 멱등성, 비교 후 바꾸기, 구독 해제, 재시작 때 권한 닫기.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

fn workspace(tag: &str) -> PathBuf {
    let dir = jc_core::short_temp_root(tag);
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    ws.add_card(jc_core::NewCard {
        project: "p1".into(),
        title: "c".into(),
        ..Default::default()
    })
    .unwrap();
    dir
}

async fn start(dir: &Path) -> Ws {
    let sock = dir.join(".jadecode/s.sock");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let root = dir.to_path_buf();
    let s2 = sock.clone();
    tokio::spawn(async move {
        let mut tx = Some(tx);
        let _ = serve(root, Bind::Unix(s2), ServerConfig::default(), move |_| {
            if let Some(tx) = tx.take() {
                let _ = tx.send(());
            }
        })
        .await;
    });
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    let stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    tokio_tungstenite::client_async("ws://localhost/jadecode", stream)
        .await
        .unwrap()
        .0
}

async fn call(ws: &mut Ws, id: u64, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }
}

async fn card_path(ws: &mut Ws) -> String {
    let r = call(ws, 90, "cards.list", json!({})).await;
    r["result"]["cards"][0]["path"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn hello_and_resume() {
    let dir = workspace("jph");
    let mut ws = start(&dir).await;
    let h = call(&mut ws, 1, "server.hello", json!({"protocol": 2})).await;
    let r = &h["result"];
    assert_eq!(r["protocol"], 2);
    assert_eq!(r["scope"], "admin");
    assert_eq!(r["resume_ok"], false);
    let id = r["workspace_id"].as_str().unwrap().to_string();
    assert!(r["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "op"));
    let h2 = call(
        &mut ws,
        2,
        "server.hello",
        json!({"protocol": 2, "resume": {"workspace_id": id, "epoch": 1, "last_seq": 0}}),
    )
    .await;
    assert_eq!(h2["result"]["resume_ok"], true);
    assert_eq!(h2["result"]["workspace_id"], json!(id));
}

#[tokio::test]
async fn op_replays_without_second_event() {
    let dir = workspace("jpo");
    let mut ws = start(&dir).await;
    let card = card_path(&mut ws).await;
    let p = json!({"card": card, "status": "blocked", "op": "op-1"});
    let a = call(&mut ws, 1, "card.set_status", p.clone()).await;
    let seqs_a = a["result"]["seqs"].clone();
    assert!(!seqs_a.as_array().unwrap().is_empty(), "{a}");
    let b = call(&mut ws, 2, "card.set_status", p).await;
    assert_eq!(b["result"]["replayed"], true, "{b}");
    assert_eq!(b["result"]["seqs"], seqs_a);
    // 다시 보낸 요청은 사건을 새로 남기지 않는다(파일 감시기가 남기는 다른 사건은 셈에서 뺀다).
    let t = call(
        &mut ws,
        3,
        "events.tail",
        json!({"topics": [jc_core::topic::card_topic(&card)], "limit": 50}),
    )
    .await;
    let n = t["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "card.status_changed")
        .count();
    assert_eq!(n, 1, "{t}");
}

#[tokio::test]
async fn cas_refuses_stale() {
    let dir = workspace("jpc");
    let mut ws = start(&dir).await;
    let card = card_path(&mut ws).await;
    let r = call(
        &mut ws,
        1,
        "card.set_status",
        json!({"card": card, "status": "done", "expect_status": "working"}),
    )
    .await;
    assert_eq!(r["error"]["data"]["reason"], "stale", "{r}");
    assert_eq!(r["error"]["data"]["now"]["status"], "idle");
    let r = call(
        &mut ws,
        2,
        "card.advance",
        json!({"card": card, "expect_stage": "nope"}),
    )
    .await;
    assert_eq!(r["error"]["data"]["reason"], "stale", "{r}");
}

#[tokio::test]
async fn unsubscribe_stops_events() {
    let dir = workspace("jpu");
    let mut ws = start(&dir).await;
    let s = call(
        &mut ws,
        1,
        "events.subscribe",
        json!({"topics": [], "from_seq": 0}),
    )
    .await;
    let sid = s["result"]["subscription"].as_u64().unwrap();
    let u = call(
        &mut ws,
        2,
        "events.unsubscribe",
        json!({"subscription": sid}),
    )
    .await;
    assert_eq!(u["result"]["found"], true);
    let u = call(
        &mut ws,
        3,
        "events.unsubscribe",
        json!({"subscription": sid}),
    )
    .await;
    assert_eq!(u["result"]["found"], false);
}

#[tokio::test]
async fn restart_closes_open_permission_requests() {
    let dir = workspace("jpr");
    {
        let (mut st, _, _) =
            jc_core::store::Store::open(&dir, jc_core::store::Fsync::Batch).unwrap();
        st.append(vec![jc_core::NewEvent::new(
            "project/p1",
            "permission.requested",
            json!({"instance": "w-1", "tool": "Bash", "mode": "ask_human"}),
        )])
        .unwrap();
    }
    let mut ws = start(&dir).await;
    let t = call(
        &mut ws,
        1,
        "events.tail",
        json!({"topics": ["project/p1"], "limit": 10}),
    )
    .await;
    let evs = t["result"]["events"].as_array().unwrap().clone();
    let closed = evs
        .iter()
        .find(|e| e["kind"] == "permission.resolved")
        .unwrap_or_else(|| panic!("{evs:?}"));
    assert_eq!(closed["body"]["source"], "server_restart");
    assert_eq!(closed["body"]["decision"], "deny");
}

#[tokio::test]
async fn actor_is_stamped_by_server() {
    let dir = workspace("jpa");
    let mut ws = start(&dir).await;
    let card = card_path(&mut ws).await;
    let topic = jc_core::topic::card_topic(&card);
    call(
        &mut ws,
        1,
        "card.set_status",
        json!({"card": card, "status": "blocked"}),
    )
    .await;
    // 유닉스 소켓 연결은 MCP 다리처럼 인스턴스를 대신할 수 있다.
    call(
        &mut ws,
        2,
        "card.append_event",
        json!({"card": card, "kind": "msg.note", "body": {"text": "x"}, "_actor": "instance:w-9"}),
    )
    .await;
    let t = call(
        &mut ws,
        3,
        "events.tail",
        json!({"topics": [topic], "limit": 10}),
    )
    .await;
    let evs = t["result"]["events"].as_array().unwrap().clone();
    let by_kind = |k: &str| {
        evs.iter()
            .find(|e| e["kind"] == k)
            .unwrap_or_else(|| panic!("{k} missing in {evs:?}"))
            .clone()
    };
    assert_eq!(by_kind("card.status_changed")["actor"], "human:local");
    assert_eq!(by_kind("msg.note")["actor"], "instance:w-9");
}

#[tokio::test]
async fn tail_filters_by_kind_profile_and_exact_topic() {
    let dir = workspace("jpk");
    let mut ws = start(&dir).await;
    let card = card_path(&mut ws).await;
    let ct = jc_core::topic::card_topic(&card);
    let pt = "project/p1".to_string();
    for (i, (topic, kind)) in [
        (&pt, "msg.ask"),
        (&pt, "msg.note"),
        (&ct, "msg.ask"),
        (&ct, "msg.note"),
    ]
    .into_iter()
    .enumerate()
    {
        call(
            &mut ws,
            10 + i as u64,
            "events.append",
            json!({"topic": topic, "kind": kind, "body": {}}),
        )
        .await;
    }
    let kinds_of = |v: &Value| -> Vec<(String, String)> {
        v["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"].as_str().unwrap().starts_with("msg."))
            .map(|e| {
                (
                    e["topic"].as_str().unwrap().to_string(),
                    e["kind"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    // 앞부분 일치 + 종류: 프로젝트와 카드의 질문 둘 다.
    let r = call(
        &mut ws,
        1,
        "events.tail",
        json!({"topics": [pt], "kinds": ["msg.ask"]}),
    )
    .await;
    assert_eq!(kinds_of(&r).len(), 2, "{r}");
    // 정확한 주제: 프로젝트 자신의 것만.
    let r = call(
        &mut ws,
        2,
        "events.tail",
        json!({"topics": [{"t": pt, "mode": "exact"}]}),
    )
    .await;
    let got = kinds_of(&r);
    assert_eq!(got.len(), 2, "{r}");
    assert!(got.iter().all(|(t, _)| t == "project/p1"));
    // 프로필: 받은 편지함 종류만(msg.note 빠짐).
    let r = call(&mut ws, 3, "events.tail", json!({"profile": "attention"})).await;
    assert!(kinds_of(&r).iter().all(|(_, k)| k == "msg.ask"), "{r}");
    let r = call(&mut ws, 4, "events.tail", json!({"profile": "nope"})).await;
    assert!(r["error"].is_object());
    // 구독도 같은 거르개를 쓴다.
    let r = call(
        &mut ws,
        5,
        "events.subscribe",
        json!({"topics": [ct], "kinds": ["msg.note"], "from_seq": 0}),
    )
    .await;
    assert!(r["result"]["subscription"].is_u64(), "{r}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let m = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("event")
            .unwrap()
            .unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["method"] == "events.event" {
                assert_eq!(v["params"]["event"]["kind"], "msg.note");
                assert_eq!(v["params"]["event"]["topic"], json!(ct));
                break;
            }
        }
    }
}

#[tokio::test]
async fn inbox_and_sync() {
    let dir = workspace("jpi");
    let mut ws = start(&dir).await;
    let card = card_path(&mut ws).await;
    let ct = jc_core::topic::card_topic(&card);
    let a = call(
        &mut ws,
        1,
        "events.append",
        json!({"topic": "project/p1", "kind": "msg.ask",
               "body": {"question": "배포할까요?", "options": ["예", "아니오"]}}),
    )
    .await;
    let ask_seq = a["result"]["seq"].as_u64().unwrap();
    let b = call(
        &mut ws,
        2,
        "events.append",
        json!({"topic": ct, "kind": "msg.error", "body": {"message": "빌드 실패"}}),
    )
    .await;
    let err_seq = b["result"]["seq"].as_u64().unwrap();

    let l = call(&mut ws, 3, "inbox.list", json!({})).await;
    let items = l["result"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{l}");
    assert_eq!(items[0]["summary"], "배포할까요?");
    assert_eq!(items[0]["options"], json!(["예", "아니오"]));
    assert_eq!(items[1]["card"], json!(card));

    // 받은 편지함을 닫는 것은 질문만 된다.
    let note = call(
        &mut ws,
        40,
        "events.append",
        json!({"topic": "project/p1", "kind": "msg.note", "body": {}}),
    )
    .await;
    let bad = call(
        &mut ws,
        4,
        "inbox.dismiss",
        json!({"seq": note["result"]["seq"]}),
    )
    .await;
    assert!(bad["error"].is_object(), "{bad}");
    let d = call(&mut ws, 5, "inbox.dismiss", json!({"seq": err_seq})).await;
    assert_eq!(d["result"]["reply_to"], err_seq, "{d}");
    let l = call(&mut ws, 6, "inbox.list", json!({"project": "p1"})).await;
    let left: Vec<u64> = l["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(left, vec![ask_seq]);

    let g = call(&mut ws, 7, "events.get", json!({"seq": ask_seq})).await;
    assert_eq!(g["result"]["event"]["kind"], "msg.ask");

    let s = call(&mut ws, 8, "sync.state", json!({})).await;
    let r = &s["result"];
    assert_eq!(r["attention_count"], 1, "{s}");
    assert_eq!(r["cards"][0]["path"], json!(card));
    assert!(r["cards"][0].get("last").is_none());
    assert!(r["workspace_id"].is_string());
    assert!(r["head_seq"].as_u64().unwrap() >= d["result"]["seq"].as_u64().unwrap());

    // 당겨 받기: 한 개씩 페이지를 넘긴다.
    let mut since = 0;
    let mut seen = vec![];
    for i in 0..50 {
        let c = call(
            &mut ws,
            100 + i,
            "sync.changes",
            json!({"since_seq": since, "limit": 1, "kinds": ["msg.*"]}),
        )
        .await;
        let r = &c["result"];
        for e in r["events"].as_array().unwrap() {
            seen.push(e["kind"].as_str().unwrap().to_string());
        }
        since = r["next_seq"].as_u64().unwrap();
        if r["more"] == false {
            break;
        }
    }
    assert_eq!(
        seen,
        vec!["msg.ask", "msg.error", "msg.note", "msg.dismissed"]
    );
}

#[tokio::test]
async fn slim_tail_shrinks_big_tool_use() {
    let dir = workspace("jps");
    // 서버 소유 종류라 RPC로는 못 쓴다: 서버를 띄우기 전에 일지에 직접 넣는다.
    {
        let (mut st, _, _) = jc_core::Store::open(&dir, jc_core::Fsync::Batch).unwrap();
        st.append(vec![jc_core::NewEvent::new(
            "instance/w-1",
            "instance.tool_use",
            json!({"instance": "w-1", "tool": "Write",
                   "input": {"file_path": "a.rs", "content": "y".repeat(200_000)}}),
        )])
        .unwrap();
    }
    let mut ws = start(&dir).await;
    let q = json!({"topics": ["instance/w-1"], "kinds": ["instance.tool_use"]});
    let full = call(&mut ws, 2, "events.tail", q.clone()).await;
    let mut qs = q.clone();
    qs["slim"] = json!(true);
    let slim = call(&mut ws, 3, "events.tail", qs).await;
    let f = &full["result"]["events"][0]["body"];
    let s = &slim["result"]["events"][0]["body"];
    assert_eq!(f["input"]["content"].as_str().unwrap().len(), 200_000);
    assert!(s.get("input").is_none(), "{s}");
    assert_eq!(s["path"], "a.rs");
    assert_eq!(s["_slim"], true);
    // 원본은 events.get으로.
    let seq = slim["result"]["events"][0]["seq"].clone();
    let g = call(&mut ws, 4, "events.get", json!({"seq": seq})).await;
    assert_eq!(
        g["result"]["event"]["body"]["input"]["content"]
            .as_str()
            .unwrap()
            .len(),
        200_000
    );
}

#[tokio::test]
async fn deltas_since_seq_if_hash_and_resync() {
    let dir = workspace("jcdl");
    let mut ws = start(&dir).await;
    let c1 = card_path(&mut ws).await;
    let r = call(
        &mut ws,
        1,
        "card.add",
        json!({"project": "p1", "title": "c2"}),
    )
    .await;
    assert!(r["result"].is_object(), "{r}");
    let mut head0 = call(&mut ws, 2, "cards.list", json!({})).await["result"]["head_seq"]
        .as_u64()
        .unwrap();
    // 파일 감시가 방금 만든 카드를 늦게 알려 올 수 있으므로(부하가 클 때) 조용해진 뒤의 head를 쓴다.
    for _ in 0..30 {
        let q = call(&mut ws, 2, "cards.list", json!({"since_seq": head0})).await;
        if q["result"]["cards"] == json!([]) {
            break;
        }
        head0 = q["result"]["head_seq"].as_u64().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    // c1에만 이벤트가 생겼다: since_seq로 물으면 c1만 오고, `paths`에는 둘 다 있다.
    let a = call(
        &mut ws,
        3,
        "card.append_event",
        json!({"card": c1, "kind": "card.note", "body": {"text": "메모"}}),
    )
    .await;
    assert!(a["result"].is_object(), "{a}");
    let d = call(&mut ws, 4, "cards.list", json!({"since_seq": head0})).await;
    let r = &d["result"];
    assert_eq!(r["partial"], true, "{d}");
    assert_eq!(r["cards"].as_array().unwrap().len(), 1, "{d}");
    assert_eq!(r["cards"][0]["path"], json!(c1));
    assert_eq!(r["paths"].as_array().unwrap().len(), 2, "{d}");
    // 그 뒤로 아무 일도 없으면 빈 목록. 파일 감시가 방금 쓴 카드를 늦게 알려 올 수 있어
    // (부하가 클 때) 조용해질 때까지 기다린다.
    let mut head1 = r["head_seq"].as_u64().unwrap();
    let mut e = json!(null);
    for _ in 0..30 {
        e = call(&mut ws, 5, "cards.list", json!({"since_seq": head1})).await;
        if e["result"]["cards"] == json!([]) {
            break;
        }
        head1 = e["result"]["head_seq"].as_u64().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(e["result"]["cards"], json!([]), "{e}");

    // if_hash가 같으면 본문을 다시 보내지 않는다.
    let g = call(&mut ws, 6, "card.get", json!({"card": c1})).await;
    let hash = g["result"]["file_hash"].as_str().unwrap().to_string();
    assert!(g["result"]["markdown"].is_string());
    let same = call(&mut ws, 7, "card.get", json!({"card": c1, "if_hash": hash})).await;
    assert_eq!(same["result"]["unchanged"], true, "{same}");
    assert!(same["result"].get("markdown").is_none());
    let other = call(&mut ws, 8, "card.get", json!({"card": c1, "if_hash": "x"})).await;
    assert!(other["result"]["markdown"].is_string());

    // 구독: 다시 보낼 것이 max_replay보다 많으면 재생하지 않고 head부터 잇는다.
    let s = call(
        &mut ws,
        9,
        "events.subscribe",
        json!({"from_seq": 0, "max_replay": 1}),
    )
    .await;
    assert_eq!(s["result"]["resync_required"], true, "{s}");
    assert_eq!(s["result"]["from_seq"], s["result"]["head_seq"]);
    let s2 = call(
        &mut ws,
        10,
        "events.subscribe",
        json!({"from_seq": head1, "max_replay": 100}),
    )
    .await;
    assert!(s2["result"].get("resync_required").is_none(), "{s2}");
    let _ = std::fs::remove_dir_all(&dir);
}
