//! 실패한 쓰기 되돌리기, 깨진 줄·지워진 일지 복구, 묶음 fsync 승인 순서.

use jc_core::index::{open_index_ro, remove_index};
use jc_core::store::{full_check, Fsync, Store};
use jc_core::{NewCard, NewEvent, Workspace};
use std::io::Write;

fn workspace() -> (Workspace, std::path::PathBuf) {
    let d = jc_core::short_temp_root("jcv");
    let (ws, _) = Workspace::init(&d, "test").unwrap();
    (ws, d)
}

fn add_cards(ws: &mut Workspace, n: usize) -> Vec<jc_core::workspace::CardEntry> {
    ws.add_project("p1", None).unwrap();
    for i in 0..n {
        ws.add_card(NewCard {
            project: "p1".into(),
            title: format!("card {i}"),
            path: vec!["refine".into(), "implement".into()],
            ..Default::default()
        })
        .unwrap();
    }
    ws.cards().unwrap()
}

fn global(kind: &str) -> NewEvent {
    NewEvent::new("global", kind, serde_json::json!({}))
}

fn append_raw(p: &std::path::Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
    f.write_all(bytes).unwrap();
    f.sync_all().unwrap();
}

#[test]
fn bad_topic_fails_whole_batch_without_touching_journal() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let jp = d.join("events/global.jsonl");
    let mut s = ws.store().unwrap();
    let before = std::fs::read(&jp).unwrap();
    let last = s.last_seq();
    // 앞 이벤트는 멀쩡하고 뒤 이벤트의 주제가 나쁘다.
    let r = s.append(vec![
        global("ok1"),
        NewEvent::new("", "bad", serde_json::json!({})),
    ]);
    assert!(r.is_err());
    assert_eq!(
        std::fs::read(&jp).unwrap(),
        before,
        "일지에 아무것도 남지 않는다"
    );
    assert_eq!(s.last_seq(), last, "seq를 먹지 않는다");
    let seqs = s.append(vec![global("ok2")]).unwrap();
    assert_eq!(seqs, vec![last + 1]);
    drop(s);
    let (_s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert_eq!(stats.tail_lines, 0, "{stats:?}");
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
}

#[test]
fn failed_index_commit_rolls_back_journal_lines() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let jp = d.join("events/global.jsonl");
    let mut s = ws.store().unwrap();
    let before = std::fs::read(&jp).unwrap();
    let last = s.last_seq();
    // 다음 묶음의 두 번째 seq를 미리 색인에 넣어 커밋이 UNIQUE 위반으로 실패하게 한다.
    s.conn
        .execute(
            "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'x','x','x','x')",
            [(last + 2) as i64],
        )
        .unwrap();
    assert!(s.append(vec![global("a"), global("b")]).is_err());
    assert_eq!(
        std::fs::read(&jp).unwrap(),
        before,
        "fsync까지 한 줄도 되돌린다"
    );
    assert_eq!(s.last_seq(), last);
    s.conn
        .execute("DELETE FROM events WHERE seq=?1", [(last + 2) as i64])
        .unwrap();
    assert_eq!(
        s.append(vec![global("a"), global("b")]).unwrap(),
        vec![last + 1, last + 2]
    );
    drop(s);
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
}

#[test]
fn rebuild_after_deleting_a_card_folder_keeps_later_history() {
    let (mut ws, d) = workspace();
    let cards = add_cards(&mut ws, 2);
    {
        let mut s = ws.store().unwrap();
        for i in 0..5 {
            s.append(vec![global(&format!("g{i}"))]).unwrap();
        }
    }
    let gp = d.join("events/global.jsonl");
    let lines_before = std::fs::read_to_string(&gp).unwrap().lines().count();
    let last_before = full_check(&d).unwrap().last_seq;
    // 사람이 카드 폴더를 지우고, 색인도 지운다.
    std::fs::remove_dir_all(d.join(&cards[0].rel)).unwrap();
    remove_index(&d);
    let (s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert_eq!(stats.gap_discarded, 0, "{stats:?}");
    assert!(stats.seq_holes > 0, "{stats:?}");
    assert_eq!(s.last_seq(), last_before, "다음 seq는 최댓값 뒤");
    assert_eq!(
        std::fs::read_to_string(&gp).unwrap().lines().count(),
        lines_before,
        "다른 일지를 자르지 않는다"
    );
    drop(s);
    let r = full_check(&d).unwrap();
    assert_eq!(r.missing_in_index, 0, "{r:?}");
    assert_eq!(r.extra_in_index, 0, "{r:?}");
}

#[test]
fn corrupt_line_in_unacked_tail_is_moved_to_recovery() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    {
        let mut s = ws.store().unwrap();
        s.append(vec![global("a")]).unwrap();
    }
    let gp = d.join("events/global.jsonl");
    let before = std::fs::read(&gp).unwrap();
    append_raw(&gp, b"\0\0\0\0\0\n");
    let (s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert_eq!(stats.corrupt_lines, 1, "{stats:?}");
    assert_eq!(
        std::fs::read(&gp).unwrap(),
        before,
        "미승인 꼬리는 잘라낸다"
    );
    assert!(d.join(".jadecode/recovery/corrupt.log").exists());
    drop(s);
    assert!(full_check(&d).unwrap().ok);
}

#[test]
fn non_ascii_corrupt_line_does_not_panic_open_or_check() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let gp = d.join("events/global.jsonl");
    // 120바이트째가 글자 가운데에 걸린 깨진 줄(예전에는 패닉).
    append_raw(&gp, format!("{{{}\n", "가".repeat(50)).as_bytes());
    let r = full_check(&d).unwrap();
    assert!(!r.ok);
    remove_index(&d);
    let (s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert_eq!(stats.corrupt_lines, 1, "{stats:?}");
    // 새 색인에서는 자르지 않는다(승인된 기록 가운데일 수 있다).
    assert!(std::fs::read(&gp).unwrap().ends_with("가\n".as_bytes()));
    assert!(s.last_seq() > 0);
}

#[test]
fn corrupt_line_in_middle_on_fresh_rebuild_keeps_lines_after_it() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let gp = d.join("events/global.jsonl");
    {
        let mut s = ws.store().unwrap();
        s.append(vec![global("a")]).unwrap();
    }
    append_raw(&gp, b"\xff\xfe not utf8\n");
    {
        // 깨진 줄 다음에 정상 줄이 이어진다(색인이 꼬리를 미승인으로 자르지 않도록 다시 만든다).
        remove_index(&d);
        let (mut s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
        assert_eq!(stats.corrupt_lines, 1, "{stats:?}");
        s.append(vec![global("after")]).unwrap();
    }
    remove_index(&d);
    let (s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert_eq!(stats.corrupt_lines, 1, "{stats:?}");
    let text = String::from_utf8_lossy(&std::fs::read(&gp).unwrap()).to_string();
    assert!(text.contains("\"after\""), "{text}");
    let after_seq = s.last_seq();
    let conn = open_index_ro(&d).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE kind='after' AND seq=?1",
            [after_seq as i64],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn batch_group_commits_index_only_after_flush() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let mut s = ws.store_with(Fsync::BatchGroup).unwrap();
    let seqs = s.append(vec![global("pending")]).unwrap();
    assert!(s.has_pending());
    let count = |d: &std::path::Path| -> i64 {
        open_index_ro(d)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind='pending'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    // fsync 전에는 색인(구독자가 읽는 곳)에 없다: 쓰기 순서 일지 → fsync → 색인.
    assert_eq!(count(&d), 0);
    s.flush_sync().unwrap();
    assert!(!s.has_pending());
    assert_eq!(count(&d), 1);
    // 닫을 때도 확정한다.
    s.append(vec![global("pending")]).unwrap();
    drop(s);
    assert_eq!(count(&d), 2);
    let r = full_check(&d).unwrap();
    assert!(r.ok, "{r:?}");
    assert!(seqs[0] > 0);
}

#[test]
fn clean_close_skips_quick_check_flag() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let clean = |d: &std::path::Path| -> i64 {
        open_index_ro(d)
            .unwrap()
            .query_row(
                "SELECT COALESCE((SELECT v FROM meta WHERE k='clean'),0)",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let s = ws.store().unwrap();
    assert_eq!(clean(&d), 0, "열려 있는 동안은 깨끗하지 않다");
    drop(s);
    assert_eq!(clean(&d), 1, "정상 종료");
    let (_s, stats, _) = Store::open(&d, Fsync::Batch).unwrap();
    assert!(!stats.index_discarded);
}

#[test]
fn edit_front_sees_current_file() {
    let (mut ws, d) = workspace();
    let cards = add_cards(&mut ws, 1);
    let rel = cards[0].rel.clone();
    let mut s = ws.store().unwrap();
    // 두 번 연속 '다음 단계로'를 읽기-고치기-쓰기로 하면 두 번째는 첫 번째 결과를 본다.
    let mut seen = vec![];
    for _ in 0..2 {
        s.edit_front(&rel, |cur| {
            let mut f = cur.unwrap().clone();
            seen.push(f.stage.clone());
            if f.path_index + 1 >= f.path.len() {
                return Ok(None);
            }
            f.path_index += 1;
            f.stage = f.path[f.path_index].clone();
            Ok(Some((
                f,
                "card.stage_changed".into(),
                serde_json::json!({}),
            )))
        })
        .unwrap();
    }
    assert_eq!(seen, vec!["refine", "implement"]);
    let cs = jc_core::taskmd::card_state(
        &std::fs::read_to_string(d.join(&rel).join("task.md")).unwrap(),
    )
    .unwrap();
    assert_eq!(cs.front.stage, "implement");
}

#[test]
fn batch_group_failed_flush_keeps_rows_pending_and_stops() {
    let (mut ws, d) = workspace();
    add_cards(&mut ws, 1);
    let mut s = ws.store_with(Fsync::BatchGroup).unwrap();
    let last = s.last_seq();
    // 색인 커밋이 UNIQUE 위반으로 실패하게 한다.
    s.conn
        .execute(
            "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'x','x','x','x')",
            [(last + 1) as i64],
        )
        .unwrap();
    s.append(vec![global("a")]).unwrap();
    assert!(s.flush_sync().is_err());
    // 확정 못 한 줄은 남아 있어 쓰기 스레드가 승인하지 않는다. 이후 쓰기도 멈춘다.
    assert!(s.has_pending());
    assert!(s.flush_sync().is_err());
    assert!(s.append(vec![global("b")]).is_err());
    drop(s);
    let _ = d;
}
