//! 다른 ADE에서 온 기능(ade.rs): 변경 줄 메모, 커밋·푸시·PR, CI 되먹임, 체크포인트, 여러 에이전트 비교.
//! 깃발이 모두 꺼져 있으면 카드 패널에 새 것이 보이지 않고 새 동작도 보내지 않는다.
mod common;
use common::*;
use jc_client_core::ade::{
    BestOfAttempt, BestOfRun, CheckpointInfo, CiCheck, CiReport, GitRepo, GitStatus,
};
use jc_client_core::controller::{Action, Outcome};
use jc_proto::features::{FeatureSet, ids};
use std::time::Duration;

const C1: &str = "work/p1/c1";
const DIFF: &str = "## repo\ndiff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn keep() {}\n-fn apply_once() {}\n+fn apply_coupon_once() {}\n fn tail() {}\n";

fn feed(app: &mut App, o: Outcome) {
    app.outcomes.send(o).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
}

fn flags(on: &[&str]) -> Outcome {
    let mut f = FeatureSet::new();
    for id in on {
        f.set(id, true);
    }
    Outcome::Features(f)
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn shows_id(app: &App, id: &str) -> bool {
    app.ui.screen().matches(&format!("id:{id}")).unwrap()
}

/// 보드에서 c1을 연다.
fn open_c1(app: &mut App) {
    press(app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
    press(app, &format!("id:tile:{C1}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
}

/// c1을 열고 변경사항 탭에 diff를 넣는다.
fn changes(app: &mut App) {
    open_c1(app);
    press(app, "label:변경사항");
    feed(
        app,
        Outcome::Diff {
            card: C1.into(),
            text: DIFF.into(),
        },
    );
    app.ui.wait_for("text:fn apply_coupon_once() {}").unwrap();
}

/// 이 기능들의 동작만 보인다.
fn ade_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter(|a| {
            matches!(
                a,
                Action::SendDiffNotes { .. }
                    | Action::LoadGit(_)
                    | Action::DraftCommit { .. }
                    | Action::Commit { .. }
                    | Action::Push(_)
                    | Action::OpenPr(_)
                    | Action::CheckCi { .. }
                    | Action::LoadCi(_)
                    | Action::LoadCheckpoints(_)
                    | Action::SaveCheckpoint(_)
                    | Action::RestoreCheckpoint { .. }
                    | Action::LoadBestOf(_)
                    | Action::StartBestOf { .. }
                    | Action::PickBestOf { .. }
                    | Action::CancelBestOf(_)
            )
        })
        .map(|a| format!("{a:?}"))
        .collect()
}

#[test]
fn flags_off_nothing_changes() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[]));
    changes(&mut app);
    for id in [
        "card-bestof",
        "git-bar",
        "ckpt-bar",
        "ci-bar",
        "notes-tray",
        "bestof-compare",
    ] {
        assert!(!shows_id(&app, id), "{id}");
    }
    // 줄 번호를 눌러도 메모 칸이 열리지 않는다.
    press(&mut app, "id:diff-line:new:2");
    app.ui.settle();
    assert!(!shows_id(&app, "note-editor"));
    // 서버가 잘못 보내 와도 비교 자리로 바뀌지 않는다.
    feed(
        &mut app,
        Outcome::BestOf {
            card: C1.into(),
            run: Some(run("running")),
            note: None,
        },
    );
    assert!(!shows_id(&app, "bestof-compare"));
    assert!(ade_kinds(&app.sent()).is_empty());
}

#[test]
fn diff_notes_collect_and_go_to_the_agent() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::DIFF_NOTES]));
    changes(&mut app);
    // 다른 깃발의 것은 읽지 않는다.
    assert!(ade_kinds(&app.sent()).is_empty());
    app.ui.wait_for("id:notes-tray").unwrap();
    assert!(!shows_id(&app, "git-bar"));
    press(&mut app, "id:diff-line:new:2");
    app.ui.wait_for("id:note-editor").unwrap();
    app.ui
        .type_text("id:note-input", "한 번만 적용되는지 시험을 더해 주세요")
        .unwrap();
    press(&mut app, "id:note-save");
    app.ui.wait_for("1개 모음").unwrap();
    assert!(app.ui.screen().shows("src/lib.rs:2"));
    assert!(!shows_id(&app, "note-editor"));
    // 남긴 메모는 그 줄 밑의 풍선으로도 보인다.
    assert!(shows_id(&app, "note-1"));
    press(&mut app, "id:notes-send");
    let sent = app.sent();
    let notes = sent
        .iter()
        .find_map(|a| match a {
            Action::SendDiffNotes { card, notes } if card == C1 => Some(notes.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].file, "src/lib.rs");
    assert_eq!(notes[0].line, 2);
    assert_eq!(notes[0].side, "new");
    assert_eq!(notes[0].code, "fn apply_coupon_once() {}");
    assert_eq!(notes[0].text, "한 번만 적용되는지 시험을 더해 주세요");
    feed(
        &mut app,
        Outcome::NotesSent {
            card: C1.into(),
            note: "메모 1개를 봇에게 보냈습니다".into(),
        },
    );
    app.ui.wait_for("메모 1개를 봇에게 보냈습니다").unwrap();
    app.ui
        .wait_for("줄을 누르면 그 줄에 메모를 남깁니다")
        .unwrap();
}

#[test]
fn diff_notes_can_be_removed() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::DIFF_NOTES]));
    changes(&mut app);
    press(&mut app, "id:diff-line:old:2");
    app.ui.type_text("id:note-input", "지운 이유").unwrap();
    press(&mut app, "id:note-save");
    app.ui.wait_for("1개 모음").unwrap();
    press(&mut app, "id:note-del-1");
    app.ui
        .wait_for("줄을 누르면 그 줄에 메모를 남깁니다")
        .unwrap();
    // 빈 메모는 남기지 않는다.
    press(&mut app, "id:diff-line:new:1");
    press(&mut app, "id:note-save");
    assert!(shows_id(&app, "note-editor"));
    assert!(ade_kinds(&app.sent()).is_empty());
}

fn git_status(changes: u64, ahead: u64) -> GitStatus {
    GitStatus {
        repos: vec![GitRepo {
            repo: "repo".into(),
            branch: "jc/c1".into(),
            upstream: None,
            ahead,
            behind: 0,
            changes,
            remote: true,
            compare_url: Some("https://github.com/acme/shop/compare/jc/c1?expand=1".into()),
        }],
        gh: true,
    }
}

#[test]
fn git_actions_commit_push_and_pr() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::GIT_ACTIONS]));
    changes(&mut app);
    let sent = ade_kinds(&app.sent());
    assert_eq!(sent, vec![format!("{:?}", Action::LoadGit(C1.into()))]);
    feed(
        &mut app,
        Outcome::Git {
            card: C1.into(),
            status: git_status(1, 0),
            note: None,
            open: None,
        },
    );
    app.ui.wait_for("jc/c1 · 바뀐 파일 1").unwrap();
    press(&mut app, "id:git-commit-open");
    app.ui.wait_for("id:git-message").unwrap();
    // 빈 메시지로는 커밋하지 않는다.
    press(&mut app, "id:git-commit");
    assert!(ade_kinds(&app.sent()).is_empty());
    press(&mut app, "id:git-draft");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::DraftCommit { card, ask_agent: false } if card == C1)),
        "{sent:?}"
    );
    press(&mut app, "id:git-draft-agent");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::DraftCommit { card, ask_agent: true } if card == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::CommitDraft {
            card: C1.into(),
            message: "쿠폰 중복 적용 막기".into(),
            note: None,
        },
    );
    assert_eq!(
        app.ui.screen().input_text("id:git-message").unwrap(),
        Some("쿠폰 중복 적용 막기")
    );
    press(&mut app, "id:git-commit");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::Commit { card, message } if card == C1 && message == "쿠폰 중복 적용 막기")),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Git {
            card: C1.into(),
            status: git_status(0, 1),
            note: Some("커밋했습니다".into()),
            open: None,
        },
    );
    app.ui
        .wait_for("jc/c1 · 바뀐 파일 0 · 올릴 커밋 1")
        .unwrap();
    // 커밋하면 diff를 다시 읽는다.
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadDiff(c) if c == C1)),
        "{sent:?}"
    );
    press(&mut app, "id:git-push");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::Push(c) if c == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Git {
            card: C1.into(),
            status: git_status(0, 0),
            note: Some("푸시했습니다 · jc/c1".into()),
            open: None,
        },
    );
    press(&mut app, "id:git-pr");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::OpenPr(c) if c == C1)),
        "{sent:?}"
    );
}

#[test]
fn checkpoints_list_save_and_restore() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::CHECKPOINTS]));
    changes(&mut app);
    assert_eq!(
        ade_kinds(&app.sent()),
        vec![format!("{:?}", Action::LoadCheckpoints(C1.into()))]
    );
    let ck = |n: u64, label: &str| CheckpointInfo {
        n,
        ms: 1_700_000_000_000 + n,
        label: label.into(),
        repos: vec!["repo".into()],
    };
    feed(
        &mut app,
        Outcome::Checkpoints {
            card: C1.into(),
            list: vec![ck(2, "턴 2"), ck(1, "턴 1")],
            note: None,
        },
    );
    app.ui.wait_for("id:ckpt-bar").unwrap();
    assert!(
        app.ui
            .screen()
            .texts()
            .iter()
            .any(|t| t.starts_with("2개 · 마지막 턴 2")),
        "{:?}",
        app.ui.screen().texts()
    );
    press(&mut app, "id:ckpt-save");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::SaveCheckpoint(c) if c == C1)),
        "{sent:?}"
    );
    press(&mut app, "id:ckpt-open");
    app.ui.wait_for("id:ckpt-restore-1").unwrap();
    // 되돌리기는 두 번 눌러야 한다.
    press(&mut app, "id:ckpt-restore-1");
    assert!(ade_kinds(&app.sent()).is_empty());
    press(&mut app, "id:ckpt-restore-1");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::RestoreCheckpoint { card, n: 1 } if card == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Checkpoints {
            card: C1.into(),
            list: vec![ck(3, "1로 되돌리기 전"), ck(2, "턴 2"), ck(1, "턴 1")],
            note: Some("체크포인트 1로 되돌렸습니다".into()),
        },
    );
    app.ui.wait_for("체크포인트 1로 되돌렸습니다").unwrap();
    app.ui.wait_for("id:ckpt-restore-3").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadDiff(c) if c == C1)),
        "{sent:?}"
    );
}

#[test]
fn ci_feedback_shows_failures_and_sends() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::CI_FEEDBACK]));
    changes(&mut app);
    assert_eq!(
        ade_kinds(&app.sent()),
        vec![format!("{:?}", Action::LoadCi(C1.into()))]
    );
    app.ui.wait_for("id:ci-bar").unwrap();
    feed(
        &mut app,
        Outcome::Ci {
            card: C1.into(),
            report: Some(CiReport {
                checks: vec![
                    CiCheck {
                        name: "test".into(),
                        state: "FAILURE".into(),
                        bucket: "fail".into(),
                        link: String::new(),
                    },
                    CiCheck {
                        name: "lint".into(),
                        state: "SUCCESS".into(),
                        bucket: "pass".into(),
                        link: String::new(),
                    },
                ],
                comments: vec![],
                checked_ms: 0,
                fresh: 1,
            }),
            note: None,
        },
    );
    app.ui.wait_for("실패 1").unwrap();
    assert!(shows_id(&app, "ci-fail:test"));
    assert!(!shows_id(&app, "ci-fail:lint"));
    press(&mut app, "id:ci-check");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::CheckCi { card, send: false } if card == C1)),
        "{sent:?}"
    );
    press(&mut app, "id:ci-send");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::CheckCi { card, send: true } if card == C1)),
        "{sent:?}"
    );
}

fn run(status: &str) -> BestOfRun {
    let attempt = |k: u32, line: &str| BestOfAttempt {
        k,
        agent: String::new(),
        branch: format!("jc/c1-try{k}"),
        diff: format!(
            "## repo\ndiff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+{line}\n"
        ),
        add: 1,
        del: 1,
        files: 1,
        state: "idle".into(),
        turns: 1,
        ..Default::default()
    };
    BestOfRun {
        status: status.into(),
        created_ms: 1,
        winner: (status == "picked").then_some(2),
        prompt: String::new(),
        attempts: vec![attempt(1, "first try"), attempt(2, "second try")],
    }
}

#[test]
fn best_of_n_start_compare_and_pick() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::BEST_OF_N]));
    open_c1(&mut app);
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadBestOf(c) if c == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::BestOf {
            card: C1.into(),
            run: None,
            note: None,
        },
    );
    app.ui.wait_for("id:card-bestof").unwrap();
    press(&mut app, "id:bestof-new");
    app.ui.wait_for("id:bestof-box").unwrap();
    press(&mut app, "id:bestof-n:3");
    app.ui
        .type_text("id:bestof-prompt", "쿠폰 버그 고치기")
        .unwrap();
    press(&mut app, "id:bestof-start");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::StartBestOf { card, agents, prompt }
            if card == C1 && agents.len() == 3 && agents.iter().all(String::is_empty) && prompt == "쿠폰 버그 고치기")),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::BestOf {
            card: C1.into(),
            run: Some(run("running")),
            note: Some("에이전트 3개가 따로 시작했습니다".into()),
        },
    );
    app.ui.wait_for("id:bestof-open").unwrap();
    press(&mut app, "id:bestof-open");
    app.ui.wait_for("id:bestof-compare").unwrap();
    app.ui.wait_for("text:first try").unwrap();
    app.ui.wait_for("text:second try").unwrap();
    press(&mut app, "id:bestof-pick-2");
    assert!(
        ade_kinds(&app.sent())
            .iter()
            .all(|a| !a.starts_with("PickBestOf"))
    );
    press(&mut app, "id:bestof-pick-2");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::PickBestOf { card, k: 2 } if card == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::BestOf {
            card: C1.into(),
            run: Some(run("picked")),
            note: Some("시도 2를 남겼습니다".into()),
        },
    );
    app.ui
        .wait_for_gone("id:bestof-compare", Duration::from_secs(5))
        .unwrap();
    app.ui
        .wait_for("지난 비교에서 시도 2를 남겼습니다")
        .unwrap();
}

#[test]
fn turning_a_flag_off_clears_its_rows() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::GIT_ACTIONS, ids::CHECKPOINTS]));
    changes(&mut app);
    app.ui.wait_for("id:git-bar").unwrap();
    app.ui.wait_for("id:ckpt-bar").unwrap();
    app.sent();
    feed(&mut app, flags(&[ids::CHECKPOINTS]));
    app.ui
        .wait_for_gone("id:git-bar", Duration::from_secs(5))
        .unwrap();
    assert!(shows_id(&app, "ckpt-bar"));
    // 다시 켜면 열린 카드의 것을 읽는다.
    feed(&mut app, flags(&[ids::CHECKPOINTS, ids::GIT_ACTIONS]));
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadGit(c) if c == C1)),
        "{sent:?}"
    );
}

#[test]
fn best_of_n_on_a_phone_shows_one_attempt_at_a_time() {
    let mut app = start(fixture());
    app.ui
        .set_viewport(nsh_core::geometry::Size::new(
            nsh_core::geometry::px(390.),
            nsh_core::geometry::px(844.),
        ))
        .unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    feed(&mut app, flags(&[ids::BEST_OF_N]));
    press(&mut app, "id:tabs >> label:보드");
    press(&mut app, &format!("id:tile:{C1}"));
    feed(
        &mut app,
        Outcome::BestOf {
            card: C1.into(),
            run: Some(run("running")),
            note: None,
        },
    );
    press(&mut app, "id:bestof-open");
    app.ui.wait_for("id:bestof-compare").unwrap();
    app.ui.wait_for("text:first try").unwrap();
    assert!(!shows_id(&app, "bestof-col-2"));
    press(&mut app, "id:bestof-tab-2");
    app.ui.wait_for("text:second try").unwrap();
    assert!(!shows_id(&app, "bestof-col-1"));
}
