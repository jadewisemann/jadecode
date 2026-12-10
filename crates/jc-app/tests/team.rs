//! 사람 사이·프로젝트 사이의 일(team.rs): 담당자·인수인계, PR 연결, 자동 실행, 다른 프로젝트 메시지.
//! 깃발이 모두 꺼져 있으면 어느 화면에도 새 것이 보이지 않고 새 동작도 보내지 않는다.
mod common;
use common::*;
use jc_client_core::board::{AutoWhen, Automation, CardMeta, MailMsg, MailThread, PrInfo};
use jc_client_core::controller::{Action, MailMark, Outcome};
use jc_client_core::look::Layout;
use jc_client_core::prefs;
use jc_proto::features::{FeatureSet, ids};
use std::time::Duration;

const C1: &str = "work/p1/c1";
const C2: &str = "work/p1/c2";
const C3: &str = "work/p1/c3";
const PR: &str = "https://github.com/acme/shop/pull/42";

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

/// 나는 민수. c1은 내가, c3는 지영이 맡았고 c1에는 PR이 붙어 있다.
fn meta() -> Outcome {
    let mut m = CardMeta {
        me: "민수".into(),
        ..Default::default()
    };
    m.owners.insert(C1.into(), "민수".into());
    m.owners.insert(C3.into(), "지영".into());
    m.prs.insert(
        C1.into(),
        PrInfo {
            url: PR.into(),
            number: 42,
            state: "open".into(),
            title: "쿠폰 중복 막기".into(),
            checked_ms: 1,
            source: "detected".into(),
        },
    );
    Outcome::CardMeta {
        meta: m,
        note: None,
    }
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn shows_id(app: &App, id: &str) -> bool {
    app.ui.screen().matches(&format!("id:{id}")).unwrap()
}

fn board(app: &mut App) {
    press(app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
}

fn orch(app: &mut App) {
    press(app, "label:오케스트레이터");
}

fn open_card(app: &mut App, path: &str) {
    press(app, &format!("id:tile:{path}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
}

fn new_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter(|a| {
            matches!(
                a,
                Action::LoadCardMeta
                    | Action::SetOwner { .. }
                    | Action::SetPr { .. }
                    | Action::RefreshPr(_)
                    | Action::LoadAutomations(_)
                    | Action::SaveAutomation { .. }
                    | Action::RemoveAutomation { .. }
                    | Action::RunAutomation { .. }
                    | Action::LoadMail(_)
                    | Action::MarkMail { .. }
            )
        })
        .map(|a| format!("{a:?}"))
        .collect()
}

#[test]
fn flags_off_nothing_changes() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[]));
    // 서버가 잘못 보내 와도 깃발이 꺼져 있으면 그리지 않는다.
    feed(&mut app, meta());
    orch(&mut app);
    assert!(!shows_id(&app, "orch-automations"));
    assert!(!shows_id(&app, "orch-mail"));
    board(&mut app);
    app.ui.wait_for("쿠폰 중복 적용 버그").unwrap();
    assert!(!shows_id(&app, "mine-toggle"));
    assert!(!shows_id(&app, &format!("owner-chip:{C1}")));
    assert!(!shows_id(&app, &format!("pr-chip:{C1}")));
    open_card(&mut app, C1);
    assert!(!shows_id(&app, "card-owner"));
    assert!(!shows_id(&app, "card-pr"));
    assert!(new_kinds(&app.sent()).is_empty());
}

#[test]
fn owners_claim_handoff_and_mine_filter() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::TASK_OWNERS]));
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadCardMeta)),
        "{sent:?}"
    );
    feed(&mut app, meta());
    board(&mut app);
    app.ui.wait_for(&format!("id:owner-chip:{C1}")).unwrap();
    assert!(shows_id(&app, &format!("owner-chip:{C3}")));
    assert!(!shows_id(&app, &format!("owner-chip:{C2}")));
    // PR 깃발은 꺼져 있다.
    assert!(!shows_id(&app, &format!("pr-chip:{C1}")));

    // "내 일": 내가 맡은 c1만 남는다.
    press(&mut app, "id:mine-toggle");
    app.ui
        .wait_for_gone(&format!("id:tile:{C3}"), Duration::from_secs(3))
        .unwrap();
    assert!(shows_id(&app, &format!("tile:{C1}")));
    assert!(!shows_id(&app, &format!("tile:{C2}")));
    press(&mut app, "id:mine-toggle");
    app.ui.wait_for(&format!("id:tile:{C3}")).unwrap();

    // 지영의 카드를 내가 맡는다.
    open_card(&mut app, C3);
    app.ui.wait_for("id:card-owner").unwrap();
    assert!(app.ui.screen().shows("지영"));
    app.sent();
    press(&mut app, "id:owner-claim");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SetOwner { card, owner: None, .. } if card == C3
        )),
        "{sent:?}"
    );

    // 메모와 함께 넘긴다.
    press(&mut app, "id:owner-handoff");
    app.ui.wait_for("id:handoff-box").unwrap();
    app.ui.type_text("id:handoff-name", "하늘").unwrap();
    app.ui
        .type_text("id:handoff-note", "테스트만 남음")
        .unwrap();
    app.ui.settle();
    press(&mut app, "id:handoff-send");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SetOwner { card, owner: Some(o), note }
                if card == C3 && o == "하늘" && note == "테스트만 남음"
        )),
        "{sent:?}"
    );
    app.ui
        .wait_for_gone("id:handoff-box", Duration::from_secs(3))
        .unwrap();

    // 깃발을 끄면 담당 줄과 칩이 사라진다.
    feed(&mut app, flags(&[]));
    app.ui
        .wait_for_gone("id:card-owner", Duration::from_secs(3))
        .unwrap();
    assert!(!shows_id(&app, &format!("owner-chip:{C1}")));
}

#[test]
fn pr_chip_opens_refreshes_and_sets() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::PR_LINKS]));
    feed(&mut app, meta());
    board(&mut app);
    app.ui.wait_for(&format!("id:pr-chip:{C1}")).unwrap();
    assert!(!shows_id(&app, &format!("pr-chip:{C2}")));
    // 담당자 깃발은 꺼져 있다.
    assert!(!shows_id(&app, &format!("owner-chip:{C1}")));
    assert!(!shows_id(&app, "mine-toggle"));

    open_card(&mut app, C1);
    app.ui.wait_for("id:card-pr").unwrap();
    assert!(app.ui.screen().shows("#42"));
    assert!(app.ui.screen().shows("열림"));
    press(&mut app, "id:pr-open");
    let urls = app.ui.screen().opened_urls().to_vec();
    assert!(urls.iter().any(|u| u == PR), "{urls:?}");
    app.sent();
    press(&mut app, "id:pr-refresh");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::RefreshPr(c) if c == C1)),
        "{sent:?}"
    );

    // 손으로 주소를 넣는다.
    press(&mut app, "id:pr-edit");
    app.ui.wait_for("id:pr-url").unwrap();
    app.ui
        .type_text("id:pr-url", "https://github.com/acme/shop/pull/43")
        .unwrap();
    app.ui.settle();
    press(&mut app, "id:pr-set");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SetPr { card, url } if card == C1 && url.ends_with("/pull/43")
        )),
        "{sent:?}"
    );
}

fn rule() -> Automation {
    Automation {
        id: "a1".into(),
        name: "아침 정리".into(),
        enabled: true,
        prompt: "막힌 카드를 정리해 줘".into(),
        when: AutoWhen::Weekdays { at: "09:00".into() },
        when_label: "평일 09:00".into(),
        last_run_ms: 0,
        last_result: String::new(),
        runs: 0,
    }
}

#[test]
fn automations_dialog_lists_toggles_runs_and_saves() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::AUTOMATIONS]));
    orch(&mut app);
    app.ui.wait_for("id:orch-automations").unwrap();
    app.sent();
    press(&mut app, "id:orch-automations");
    app.ui.wait_for("id:automations-dialog").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadAutomations(p) if p == "p1")),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Automations {
            project: "p1".into(),
            rules: vec![rule()],
            note: None,
        },
    );
    app.ui.wait_for("id:auto-row:a1").unwrap();
    assert!(app.ui.screen().shows("아침 정리"));
    assert!(app.ui.screen().shows("평일 09:00 · 아직 돌지 않음"));

    press(&mut app, "id:auto-run:a1");
    press(&mut app, "id:auto-toggle:a1");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::RunAutomation { project, id } if project == "p1" && id == "a1"
        )),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SaveAutomation { project, rule } if project == "p1" && rule.id == "a1" && !rule.enabled
        )),
        "{sent:?}"
    );

    // 새 규칙: 매일 08:30.
    press(&mut app, "label:매일");
    app.ui.wait_for("id:auto-at").unwrap();
    app.ui.clear("id:auto-at").unwrap();
    app.ui.type_text("id:auto-at", "08:30").unwrap();
    app.ui
        .type_text("id:auto-prompt", "어제 끝난 일을 요약해 줘")
        .unwrap();
    app.ui.settle();
    press(&mut app, "id:auto-save");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SaveAutomation { project, rule }
                if project == "p1"
                    && rule.id.is_empty()
                    && rule.prompt == "어제 끝난 일을 요약해 줘"
                    && rule.when == AutoWhen::Daily { at: "08:30".into() }
        )),
        "{sent:?}"
    );

    // 줄을 누르면 아래 칸에서 고친다.
    press(&mut app, "id:auto-row:a1");
    app.ui.wait_for("규칙 고치기").unwrap();
    assert!(shows_id(&app, "auto-new"));
}

#[test]
fn mail_dialog_is_read_only_with_stop_and_archive() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::COORDINATOR_MAIL]));
    orch(&mut app);
    app.ui.wait_for("id:orch-mail").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadMail(p) if p == "p1")),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Mail {
            project: "p1".into(),
            threads: vec![MailThread {
                peer: "p2".into(),
                messages: vec![MailMsg {
                    seq: 9,
                    ts: 1,
                    dir: "in".into(),
                    text: "결제 API 바뀌었어요. token=[가림]".into(),
                    redacted: 1,
                }],
                stopped: false,
                archived: false,
                last_seq: 9,
            }],
            note: None,
        },
    );
    press(&mut app, "id:orch-mail");
    app.ui.wait_for("id:mail-dialog").unwrap();
    app.ui.wait_for("id:mail-thread:p2").unwrap();
    let screen = app.ui.screen();
    assert!(screen.shows("에이전트 입력(신뢰하지 않음)"));
    assert!(screen.shows("결제 API 바뀌었어요. token=[가림]"));
    assert!(screen.shows("비밀처럼 보이는 글 1개를 가렸습니다"));
    assert!(screen.matches("id:mail-msg:9").unwrap());
    // 답장 칸은 없다.
    assert!(!screen.matches("id:mail-reply").unwrap());

    app.sent();
    press(&mut app, "id:mail-stop");
    press(&mut app, "id:mail-archive");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::MarkMail { project, peer, mark: MailMark::Stop } if project == "p1" && peer == "p2"
        )),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::MarkMail {
                mark: MailMark::Archive,
                ..
            }
        )),
        "{sent:?}"
    );

    // 깃발을 끄면 단추가 사라진다.
    press(&mut app, "label:닫기");
    feed(&mut app, flags(&[]));
    app.ui
        .wait_for_gone("id:orch-mail", Duration::from_secs(3))
        .unwrap();
}

#[test]
fn project_layout_task_rows_show_chips_and_mine_filter() {
    let app = start_with(fixture(), |_| prefs::save_layout(Layout::Project));
    let mut app = app;
    app.ui.wait_for("id:desk-project").unwrap();
    app.ui.press_key("mod+1").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:tasks-column").unwrap();
    assert!(!shows_id(&app, &format!("task-chips:{C1}")));
    feed(&mut app, flags(&[ids::TASK_OWNERS, ids::PR_LINKS]));
    feed(&mut app, meta());
    app.ui.wait_for(&format!("id:task-chips:{C1}")).unwrap();
    assert!(shows_id(&app, &format!("owner-chip:{C1}")));
    assert!(shows_id(&app, &format!("pr-chip:{C1}")));
    press(&mut app, "id:mine-toggle");
    app.ui
        .wait_for_gone(&format!("id:task:{C3}"), Duration::from_secs(3))
        .unwrap();
    assert!(shows_id(&app, &format!("task:{C1}")));
}
