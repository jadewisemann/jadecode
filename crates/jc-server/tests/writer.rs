//! 쓰기 스레드 회귀 테스트: 동시 요청이 서로를 덮거나 남의 seq를 받지 않는다.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Conn = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

struct Harness {
    dir: PathBuf,
    socket: PathBuf,
    rel: String,
    client: tokio::task::JoinHandle<()>,
}

async fn setup(path: &[String]) -> Harness {
    let dir = jc_core::short_temp_root("jcw");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    ws.add_card(NewCard {
        project: "p1".into(),
        title: "card".into(),
        path: path.to_vec(),
        ..Default::default()
    })
    .unwrap();
    let rel = ws.cards().unwrap()[0].rel.clone();
    drop(ws);
    let socket = dir.join(".jadecode/s.sock");
    let cfg = ServerConfig {
        fsync: jc_core::store::Fsync::Batch,
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        ..Default::default()
    };
    let (root, sock) = (dir.clone(), socket.clone());
    let client = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_b| {}).await;
    });
    Harness {
        dir,
        socket,
        rel,
        client,
    }
}

async fn connect(socket: &std::path::Path) -> Conn {
    for _ in 0..300 {
        if let Ok(s) = tokio::net::UnixStream::connect(socket).await {
            if let Ok((ws, _)) = tokio_tungstenite::client_async("ws://localhost/", s).await {
                return ws;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("cannot connect to {}", socket.display());
}

/// 요청을 한꺼번에 보내고(서버에서 동시에 돈다) id별 응답을 모은다.
async fn call_many(ws: &mut Conn, reqs: Vec<(u64, &str, Value)>) -> HashMap<u64, Value> {
    let n = reqs.len();
    for (id, method, params) in reqs {
        ws.send(Message::text(
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
        ))
        .await
        .unwrap();
    }
    let mut out = HashMap::new();
    while out.len() < n {
        let msg = tokio::time::timeout(Duration::from_secs(20), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                out.insert(id, v);
            }
        }
    }
    out
}

async fn card_events(ws: &mut Conn, rel: &str, kind: &str) -> Vec<Value> {
    let topic = jc_core::topic::card_topic(rel);
    let r = call_many(
        ws,
        vec![(
            9_999,
            "events.tail",
            json!({"topics":[topic], "limit": 10_000}),
        )],
    )
    .await;
    r[&9_999]["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .cloned()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_advances_do_not_lose_updates() {
    // 단계 N+1개 경로에서 advance N번을 동시에 → 끝 단계, stage_changed는 이어진 사슬.
    let n = 12usize;
    let path: Vec<String> = (0..=n).map(|i| format!("s{i}")).collect();
    let h = setup(&path).await;
    let mut ws = connect(&h.socket).await;
    let reqs = (0..n as u64)
        .map(|i| (i + 1, "card.advance", json!({"card": h.rel})))
        .collect();
    let rs = call_many(&mut ws, reqs).await;
    for (id, r) in &rs {
        assert!(r.get("result").is_some(), "{id}: {r}");
    }
    let md = std::fs::read_to_string(h.dir.join(&h.rel).join("task.md")).unwrap();
    assert!(md.contains(&format!("stage: s{n}")), "{md}");
    let evs = card_events(&mut ws, &h.rel, "card.stage_changed").await;
    assert_eq!(evs.len(), n, "{evs:?}");
    for (i, e) in evs.iter().enumerate() {
        assert_eq!(e["body"]["from"], format!("s{i}"), "{e}");
        assert_eq!(e["body"]["to"], format!("s{}", i + 1), "{e}");
    }
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn set_status_does_not_revert_concurrent_advance() {
    let path: Vec<String> = (0..4).map(|i| format!("s{i}")).collect();
    let h = setup(&path).await;
    let mut ws = connect(&h.socket).await;
    let mut reqs = vec![];
    for i in 0..20u64 {
        reqs.push((
            i + 1,
            "card.set_status",
            json!({"card": h.rel, "status": "working"}),
        ));
        if i == 10 {
            reqs.push((100, "card.advance", json!({"card": h.rel})));
        }
    }
    let rs = call_many(&mut ws, reqs).await;
    assert_eq!(rs[&100]["result"]["stage"], "s1", "{}", rs[&100]);
    let md = std::fs::read_to_string(h.dir.join(&h.rel).join("task.md")).unwrap();
    assert!(md.contains("stage: s1"), "{md}");
    // expect_stage가 틀리면 옮기지 않는다.
    let r = call_many(
        &mut ws,
        vec![(
            200,
            "card.advance",
            json!({"card": h.rel, "expect_stage": "s0"}),
        )],
    )
    .await;
    assert_eq!(r[&200]["error"]["data"]["reason"], "stale", "{}", r[&200]);
    h.client.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn append_replies_carry_only_own_seq_and_bad_request_fails_alone() {
    let h = setup(&["s0".to_string()]).await;
    let mut ws = connect(&h.socket).await;
    let mut reqs = vec![];
    for i in 0..60u64 {
        // 다섯 번째마다 주제가 비었다(나쁜 요청).
        let topic = if i % 5 == 4 { "" } else { "global" };
        reqs.push((
            i + 1,
            "events.append",
            json!({"topic": topic, "kind": "msg.t", "body": {"i": i}}),
        ));
    }
    let rs = call_many(&mut ws, reqs).await;
    let mut seen = std::collections::HashSet::new();
    let mut ok = 0;
    for i in 0..60u64 {
        let r = &rs[&(i + 1)];
        if i % 5 == 4 {
            assert!(r.get("error").is_some(), "{r}");
            continue;
        }
        let seqs = r["result"]["seqs"].as_array().unwrap();
        assert_eq!(seqs.len(), 1, "요청 하나 = 자기 seq 하나: {r}");
        assert_eq!(r["result"]["seq"], seqs[0]);
        assert!(seen.insert(seqs[0].as_u64().unwrap()), "중복 seq {r}");
        ok += 1;
    }
    assert_eq!(ok, 48);
    // 받은 seq는 head 안에 있다.
    let head = call_many(&mut ws, vec![(500, "events.head", json!({}))]).await;
    let head = head[&500]["result"]["seq"].as_u64().unwrap();
    assert!(seen.iter().all(|s| *s <= head));
    // 일지에는 성공한 것만 있다(나쁜 요청이 남긴 유령 줄 없음).
    let text = std::fs::read_to_string(h.dir.join("events/global.jsonl")).unwrap();
    let lines = text.lines().filter(|l| l.contains("\"msg.t\"")).count();
    assert_eq!(lines, 48, "{text}");
    h.client.abort();
}

/// 정상 종료: `serve_until`의 종료 신호 → 남은 줄 확정 → clean=1. 다시 열면 기록이 그대로다.
#[tokio::test(flavor = "multi_thread")]
async fn graceful_shutdown_marks_index_clean() {
    let dir = jc_core::short_temp_root("jcq");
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
    let socket = dir.join(".jadecode/s.sock");
    let cfg = ServerConfig {
        fsync: jc_core::store::Fsync::BatchGroup,
        watch: false,
        mcp_socket: socket.clone(),
        ..Default::default()
    };
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (root, sock) = (dir.clone(), socket.clone());
    let server = tokio::spawn(async move {
        jc_server::serve_until(root, Bind::Unix(sock), cfg, |_| {}, async {
            let _ = stop_rx.await;
        })
        .await
    });
    let mut c = connect(&socket).await;
    let r = call_many(
        &mut c,
        vec![(
            1,
            "card.append_event",
            json!({"card": rel, "kind":"msg.note","body":{"x":1}}),
        )],
    )
    .await;
    let seq = r[&1]["result"]["seqs"][0].as_u64().expect("seq");
    stop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("serve_until did not return")
        .unwrap()
        .unwrap();
    assert!(!socket.exists(), "소켓 파일을 지운다");
    let conn = rusqlite::Connection::open(jc_core::index::index_path(&dir)).unwrap();
    let clean: i64 = conn
        .query_row("SELECT v FROM meta WHERE k='clean'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(clean, 1);
    drop(conn);
    // 쓰기 잠금도 풀렸다: 바로 다시 열 수 있고, 승인한 seq가 남아 있다.
    let (st, _, _) = jc_core::store::Store::open(&dir, jc_core::store::Fsync::Batch).unwrap();
    assert!(st.last_seq() >= seq);
}
