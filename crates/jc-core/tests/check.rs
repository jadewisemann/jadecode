//! 전수 검사(`full_check`): 쓰는 중인 서버 옆에서도 거짓 경보가 없고, 색인 최고 seq 이하의 진짜 어긋남은 잡는다.

use jc_core::store::{acquire_writer_lock, full_check, Fsync};
use jc_core::testkit::workspace_with_cards;
use jc_core::NewEvent;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn global(kind: &str) -> NewEvent {
    NewEvent::new("global", kind, serde_json::json!({}))
}

fn append_raw(p: &Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
    f.write_all(bytes).unwrap();
    f.sync_all().unwrap();
}

/// 색인이 끝난 워크스페이스(전역 일지에 줄 몇 개).
fn indexed(n: usize) -> (jc_core::testkit::TempRoot, u64) {
    let (ws, tmp, _) = workspace_with_cards(1);
    let mut s = ws.store().unwrap();
    for i in 0..n {
        s.append(vec![global(&format!("test.g{i}"))]).unwrap();
    }
    let last = s.last_seq();
    drop(s);
    assert!(full_check(tmp.path()).unwrap().ok);
    (tmp, last)
}

#[test]
fn journal_ahead_of_index_is_in_flight_not_an_error() {
    // BatchGroup은 일지에 먼저 쓰고 색인은 flush_sync에서 커밋한다 = 쓰기 단계 사이에 멈춘 서버.
    let (ws, tmp, _) = workspace_with_cards(1);
    let d = tmp.to_path_buf();
    let mut s = ws.store_with(Fsync::BatchGroup).unwrap();
    let last = s.last_seq();
    s.append(vec![global("test.a"), global("test.b")]).unwrap();
    assert!(s.has_pending());
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(r.unindexed_tail, 2, "{r:?}");
    assert_eq!(r.index_last_seq, last, "색인 최고 seq까지만 대조한다");
    assert_eq!(r.last_seq, last + 2, "일지 최고 seq는 꼬리까지 센다");
    s.flush_sync().unwrap();
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(r.unindexed_tail, 0, "{r:?}");
    assert_eq!(r.last_seq, last + 2);
    assert_eq!(r.index_last_seq, last + 2);
}

/// 색인 끝 뒤에 fsync 뒤 색인 커밋 전에 멈춘 줄 하나와, 쓰는 중인 반쪽 줄을 붙인다.
fn append_tail(root: &Path, last: u64) {
    let gp = root.join("events/global.jsonl");
    let next = last + 1;
    append_raw(
        &gp,
        format!(
            "{{\"seq\":{next},\"ts\":1,\"topic\":\"global\",\"kind\":\"test.x\",\"body\":{{}}}}\n"
        )
        .as_bytes(),
    );
    append_raw(&gp, br#"{"seq":999,"ts":1,"topic":"global","ki"#);
}

#[test]
fn unindexed_tail_line_and_partial_write_are_in_flight() {
    let (tmp, last) = indexed(2);
    // 서버가 쓰기 잠금을 쥐고 있다.
    let _lock = acquire_writer_lock(tmp.path()).unwrap();
    append_tail(tmp.path(), last);
    let r = full_check(tmp.path()).unwrap();
    assert!(r.ok, "{r:?}");
    assert!(r.writer_live, "{r:?}");
    assert_eq!(r.unindexed_tail, 2, "{r:?}");
    assert_eq!(r.index_last_seq, last);
    assert_eq!(r.last_seq, last + 1, "반쪽 줄은 seq를 읽지 못한다");
}

#[test]
fn unindexed_tail_without_a_writer_is_an_error() {
    // 쓰는 쪽이 없는데 색인 끝 뒤에 줄이 있으면 색인이 커밋을 잃었거나 복구 전이다.
    let (tmp, last) = indexed(2);
    append_tail(tmp.path(), last);
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert!(!r.writer_live, "{r:?}");
    assert_eq!(r.unindexed_tail, 2, "{r:?}");
}

#[test]
fn check_stays_clean_while_a_writer_appends() {
    let (ws, tmp, cards) = workspace_with_cards(2);
    let d = tmp.to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let topics: Vec<String> = cards
        .iter()
        .map(|c| jc_core::topic::card_topic(&c.rel))
        .chain(["global".to_string()])
        .collect();
    let writer = std::thread::spawn(move || {
        let mut s = ws.store_with(Fsync::Off).unwrap();
        let mut i = 0usize;
        while !st.load(Ordering::Relaxed) {
            // 여러 일지에 걸친 묶음도 섞는다.
            let a = &topics[i % topics.len()];
            let b = &topics[(i + 1) % topics.len()];
            s.append(vec![
                NewEvent::new(a.clone(), "test.w", serde_json::json!({"i": i})),
                NewEvent::new(b.clone(), "test.w", serde_json::json!({"i": i})),
            ])
            .unwrap();
            i += 1;
            // 검사가 따라 읽을 수 있을 만큼만 쓴다.
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        i
    });
    let mut checks = 0;
    let t0 = std::time::Instant::now();
    while t0.elapsed() < std::time::Duration::from_millis(1500) {
        let r = full_check(&d).unwrap();
        assert!(r.ok, "검사 {checks}번째: {r:?}");
        checks += 1;
    }
    stop.store(true, Ordering::Relaxed);
    let wrote = writer.join().unwrap();
    assert!(wrote > 0);
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(r.unindexed_tail, 0, "멈춘 뒤에는 꼬리가 없다: {r:?}");
    assert!(checks > 0);
}

#[test]
fn hole_below_high_water_is_still_detected() {
    let (tmp, last) = indexed(4);
    let gp = tmp.path().join("events/global.jsonl");
    // 색인에 있는 가운데 줄 하나를 일지에서 지운다.
    let text = std::fs::read_to_string(&gp).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    let gone = lines.remove(lines.len() - 2);
    assert!(gone.contains(&format!("\"seq\":{}", last - 1)), "{gone}");
    std::fs::write(&gp, lines.join("\n") + "\n").unwrap();
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.seq_gaps, 1, "{r:?}");
    assert_eq!(r.extra_in_index, 1, "{r:?}");
    assert_eq!(r.journal_offset_mismatch, 1, "{r:?}");
    assert_eq!(r.unindexed_tail, 0, "{r:?}");
}

#[test]
fn changed_line_below_high_water_is_still_detected() {
    let (tmp, _) = indexed(3);
    let gp = tmp.path().join("events/global.jsonl");
    // 길이는 같고 내용만 다른 줄(색인 끝은 그대로 맞는다).
    let text = std::fs::read_to_string(&gp).unwrap();
    let changed = text.replacen("test.g1", "test.h1", 1);
    assert_ne!(changed, text);
    std::fs::write(&gp, changed).unwrap();
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.line_mismatch, 1, "{r:?}");
}

#[test]
fn truncated_journal_below_high_water_is_still_detected() {
    let (tmp, last) = indexed(3);
    let gp = tmp.path().join("events/global.jsonl");
    // 색인된 마지막 줄을 잘라낸다(승인된 줄 유실).
    let text = std::fs::read_to_string(&gp).unwrap();
    let keep = text.trim_end_matches('\n').rfind('\n').unwrap() + 1;
    std::fs::write(&gp, &text[..keep]).unwrap();
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.index_last_seq, last);
    assert_eq!(r.last_seq, last - 1, "일지에는 잘린 줄이 없다");
    assert_eq!(r.seq_gaps, 1, "{r:?}");
    assert_eq!(r.journal_offset_mismatch, 1, "{r:?}");
}

#[test]
fn old_seq_after_index_end_is_not_in_flight() {
    // 색인 끝 뒤에 색인 최고 seq 이하 줄이 있으면 쓰는 중일 수 없다(seq는 늘어나기만 한다).
    let (tmp, _) = indexed(2);
    let gp = tmp.path().join("events/global.jsonl");
    append_raw(
        &gp,
        b"{\"seq\":1,\"ts\":1,\"topic\":\"global\",\"kind\":\"test.old\",\"body\":{}}\n",
    );
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.journal_offset_mismatch, 1, "{r:?}");
    assert_eq!(r.unindexed_tail, 0, "{r:?}");
}

#[test]
fn torn_line_inside_indexed_region_is_detected() {
    let (tmp, _) = indexed(2);
    let gp = tmp.path().join("events/global.jsonl");
    // 색인된 마지막 줄의 줄바꿈만 잃은 일지.
    let text = std::fs::read(&gp).unwrap();
    std::fs::write(&gp, &text[..text.len() - 1]).unwrap();
    let r = full_check(tmp.path()).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.journal_offset_mismatch, 1, "{r:?}");
}

#[test]
fn check_stays_clean_while_card_fronts_change() {
    // 카드 파일을 먼저 바꾸고 색인의 카드 줄은 사건 커밋 뒤에 고친다. 그 사이에 검사가 끼어도 통과해야 한다.
    let (ws, tmp, cards) = workspace_with_cards(1);
    let d = tmp.to_path_buf();
    let rel = cards[0].rel.clone();
    let front = cards[0].state.front.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let writer = std::thread::spawn(move || {
        let mut s = ws.store_with(Fsync::Off).unwrap();
        let mut i = 0usize;
        while !st.load(Ordering::Relaxed) {
            let mut f = front.clone();
            f.status = if i.is_multiple_of(2) {
                "working"
            } else {
                "idle"
            }
            .into();
            s.set_front(&rel, &f, "test.front", serde_json::json!({"i": i}))
                .unwrap();
            i += 1;
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        i
    });
    let mut checks = 0;
    let t0 = std::time::Instant::now();
    while t0.elapsed() < std::time::Duration::from_millis(1500) {
        let r = full_check(&d).unwrap();
        assert!(r.ok, "검사 {checks}번째: {r:?}");
        checks += 1;
    }
    stop.store(true, Ordering::Relaxed);
    assert!(writer.join().unwrap() > 0);
    assert!(checks > 0);
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(
        r.cards_in_flight, 0,
        "멈춘 뒤에는 쓰는 중인 카드가 없다: {r:?}"
    );
}

#[test]
fn stale_card_row_is_still_detected() {
    // 아무도 쓰지 않는데 색인의 카드 줄이 파일과 다르면 어긋남이다(다시 봐도 그대로).
    let (ws, tmp, cards) = workspace_with_cards(2);
    let d = tmp.to_path_buf();
    drop(ws);
    let conn = jc_core::index::open_index(&d).unwrap();
    conn.execute(
        "UPDATE cards SET status='done' WHERE path=?1",
        [&cards[0].rel],
    )
    .unwrap();
    drop(conn);
    let r = full_check(&d).unwrap();
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.card_projection_mismatch, 1, "{r:?}");
    assert_eq!(r.cards_in_flight, 0, "{r:?}");
}

#[test]
fn stale_card_row_is_detected_while_its_topic_gets_events() {
    // 서버가 카드 주제에 msg 사건을 계속 남겨도, 파일·카드 줄이 그대로 어긋나 있으면 어긋남이다.
    let (ws, tmp, cards) = workspace_with_cards(1);
    let d = tmp.to_path_buf();
    let topic = jc_core::topic::card_topic(&cards[0].rel);
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let (opened_tx, opened) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut s = ws.store_with(Fsync::Off).unwrap();
        opened_tx.send(()).unwrap();
        let mut i = 0usize;
        while !st.load(Ordering::Relaxed) {
            s.append(vec![NewEvent::new(
                topic.clone(),
                "msg.note",
                serde_json::json!({"i": i}),
            )])
            .unwrap();
            i += 1;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        i
    });
    // 서버가 연 뒤(시작 복구가 카드 줄을 고친 뒤)에 카드 줄을 낡게 만든다.
    opened.recv().unwrap();
    let conn = jc_core::index::open_index(&d).unwrap();
    conn.execute(
        "UPDATE cards SET status='done' WHERE path=?1",
        [&cards[0].rel],
    )
    .unwrap();
    drop(conn);
    let r = full_check(&d).unwrap();
    stop.store(true, Ordering::Relaxed);
    assert!(writer.join().unwrap() > 0);
    assert!(r.writer_live, "{r:?}");
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.card_projection_mismatch, 1, "{r:?}");
    assert_eq!(r.cards_in_flight, 0, "{r:?}");
}

#[test]
fn unreadable_card_while_a_writer_runs_is_a_mismatch_not_an_error() {
    // 다시 보는 동안 끝내 못 읽는 카드 하나 때문에 검사 전체가 실패하지 않는다.
    let (_ws, tmp, cards) = workspace_with_cards(2);
    let d = tmp.to_path_buf();
    let _lock = acquire_writer_lock(&d).unwrap();
    std::fs::write(d.join(&cards[0].rel).join("task.md"), [0xff, 0xfe, 0xfd]).unwrap();
    let r = full_check(&d).unwrap();
    assert!(r.writer_live, "{r:?}");
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.card_projection_mismatch, 1, "{r:?}");
    assert_eq!(r.cards_in_flight, 0, "{r:?}");
}
