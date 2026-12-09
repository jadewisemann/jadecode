//! 쓰기 스레드 회귀 테스트: 동시 요청이 서로를 덮거나 남의 seq를 받지 않는다.

mod common;

use common::{Opts, TestServer};
use jc_core::topic::card_topic;
use serde_json::json;

/// 프로젝트 p1, 카드 하나(`path`).
async fn setup(path: &[String]) -> TestServer {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    TestServer::start(Opts::new(&path)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_advances_do_not_lose_updates() {
    // 단계 N+1개 경로에서 advance N번을 동시에 → 끝 단계, stage_changed는 이어진 사슬.
    let n = 12usize;
    let path: Vec<String> = (0..=n).map(|i| format!("s{i}")).collect();
    let h = setup(&path).await;
    let mut ws = h.client().await;
    let rel = h.cards[0].rel.clone();
    let rs = ws
        .call_many((0..n).map(|_| ("card.advance", json!({"card": rel}))))
        .await;
    for (i, r) in rs.iter().enumerate() {
        assert!(r.get("result").is_some(), "{i}: {r}");
    }
    let md = std::fs::read_to_string(h.dir.join(&rel).join("task.md")).unwrap();
    assert!(md.contains(&format!("stage: s{n}")), "{md}");
    let evs = ws.tail(&card_topic(&rel), "card.stage_changed").await;
    assert_eq!(evs.len(), n, "{evs:?}");
    for (i, e) in evs.iter().enumerate() {
        assert_eq!(e["body"]["from"], format!("s{i}"), "{e}");
        assert_eq!(e["body"]["to"], format!("s{}", i + 1), "{e}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn set_status_does_not_revert_concurrent_advance() {
    let path: Vec<String> = (0..4).map(|i| format!("s{i}")).collect();
    let h = setup(&path).await;
    let mut ws = h.client().await;
    let rel = h.cards[0].rel.clone();
    let mut reqs = vec![];
    for i in 0..20u64 {
        reqs.push(("card.set_status", json!({"card": rel, "status": "working"})));
        if i == 10 {
            reqs.push(("card.advance", json!({"card": rel})));
        }
    }
    let rs = ws.call_many(reqs).await;
    // 열한 번째 set_status 바로 뒤에 보낸 advance.
    let adv = &rs[11];
    assert_eq!(adv["result"]["stage"], "s1", "{adv}");
    let md = std::fs::read_to_string(h.dir.join(&rel).join("task.md")).unwrap();
    assert!(md.contains("stage: s1"), "{md}");
    // expect_stage가 틀리면 옮기지 않는다.
    let r = ws
        .call("card.advance", json!({"card": rel, "expect_stage": "s0"}))
        .await;
    assert_eq!(r["error"]["data"]["reason"], "stale", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn append_replies_carry_only_own_seq_and_bad_request_fails_alone() {
    let h = setup(&["s0".to_string()]).await;
    let mut ws = h.client().await;
    let mut reqs = vec![];
    for i in 0..60u64 {
        // 다섯 번째마다 주제가 비었다(나쁜 요청).
        let topic = if i % 5 == 4 { "" } else { "global" };
        reqs.push((
            "events.append",
            json!({"topic": topic, "kind": "msg.t", "body": {"i": i}}),
        ));
    }
    let rs = ws.call_many(reqs).await;
    let mut seen = std::collections::HashSet::new();
    let mut ok = 0;
    for i in 0..60u64 {
        let r = &rs[i as usize];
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
    let head = ws.call("events.head", json!({})).await;
    let head = head["result"]["seq"].as_u64().unwrap();
    assert!(seen.iter().all(|s| *s <= head));
    // 일지에는 성공한 것만 있다(나쁜 요청이 남긴 유령 줄 없음).
    let text = std::fs::read_to_string(h.dir.join("events/global.jsonl")).unwrap();
    let lines = text.lines().filter(|l| l.contains("\"msg.t\"")).count();
    assert_eq!(lines, 48, "{text}");
}

/// 정상 종료: `serve_until`의 종료 신호 → 남은 줄 확정 → clean=1. 다시 열면 기록이 그대로다.
#[tokio::test(flavor = "multi_thread")]
async fn graceful_shutdown_marks_index_clean() {
    let mut h = TestServer::start(
        Opts::new(&["refine"])
            .fsync(jc_core::store::Fsync::BatchGroup)
            .watch(false),
    )
    .await;
    let (dir, socket) = (h.dir.clone(), h.socket.clone());
    let rel = h.cards[0].rel.clone();
    let mut c = h.client().await;
    let r = c
        .call(
            "card.append_event",
            json!({"card": rel, "kind":"msg.note","body":{"x":1}}),
        )
        .await;
    let seq = r["result"]["seqs"][0].as_u64().expect("seq");
    h.stop().await;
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
