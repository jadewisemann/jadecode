//! Cursor Projects 풍 기능(projects.rs): 맥락 파일, 조정만 하는 오케스트레이터, 하위 카드, 완료 후 검토.
//! 깃발이 모두 꺼져 있으면 어느 화면에도 새 것이 보이지 않고 새 동작도 보내지 않는다.
mod common;
use common::*;
use jc_client_core::board::{BoardSnapshot, ContextFile};
use jc_client_core::controller::{Action, Outcome};
use jc_proto::features::{FeatureSet, ids};
use serde_json::json;
use std::time::Duration;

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

/// c3에 열린 검토 질문(워커가 끝냈다고 보고했다).
fn with_review() -> BoardSnapshot {
    let mut s = fixture();
    s.recent.push(ev(
        6,
        "project/p1/card/c3",
        "msg.ask",
        json!({
            "question": "검토해 주세요: 환불 API를 정리했습니다",
            "options": ["받기", "돌려보내기"],
            "review": true,
            "summary": "환불 API를 정리했습니다",
            "actor": {"role": "system", "instance": "w-3", "card": "work/p1/c3"}
        }),
    ));
    s.head_seq = 6;
    s
}

fn board(app: &mut App) {
    app.ui.press("label:보드").unwrap();
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
}

fn orch(app: &mut App) {
    app.ui.press("label:오케스트레이터").unwrap();
    app.ui.settle();
}

fn shows_id(app: &App, id: &str) -> bool {
    app.ui.screen().matches(&format!("id:{id}")).unwrap()
}

fn new_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter(|a| {
            matches!(
                a,
                Action::LoadContext(_)
                    | Action::OpenContext { .. }
                    | Action::SaveContext { .. }
                    | Action::LoadLinks
                    | Action::SplitCard { .. }
            )
        })
        .map(|a| format!("{a:?}"))
        .collect()
}

#[test]
fn flags_off_nothing_changes() {
    let mut app = start(with_review());
    feed(&mut app, flags(&[]));
    orch(&mut app);
    assert!(!shows_id(&app, "orch-context"));
    assert!(!shows_id(&app, "orch-strict"));
    board(&mut app);
    app.ui.wait_for("환불 API 정리").unwrap();
    assert!(!shows_id(&app, "review-chip:work/p1/c3"));
    assert!(!shows_id(&app, "sub-chip:work/p1/c1"));
    app.ui.press("id:tile:work/p1/c3").unwrap();
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
    assert!(!shows_id(&app, "review-bar"));
    assert!(!shows_id(&app, "subcards"));
    // 검토 질문은 깃발이 꺼져 있으면 보통 질문처럼만 보인다(확인 요청 화면의 일).
    assert!(new_kinds(&app.sent()).is_empty());
}

#[test]
fn strict_coordinator_pill() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::STRICT_COORDINATOR]));
    orch(&mut app);
    app.ui.wait_for("id:orch-strict").unwrap();
    assert!(app.ui.screen().shows("조정만"));
    feed(&mut app, flags(&[]));
    app.ui
        .wait_for_gone("id:orch-strict", Duration::from_secs(3))
        .unwrap();
}

#[test]
fn context_dialog_lists_opens_and_saves() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::PROJECT_CONTEXT]));
    orch(&mut app);
    let _ = app.sent();
    app.ui.press("id:orch-context").unwrap();
    app.ui.wait_for("id:context-dialog").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadContext(p) if p == "p1")),
        "{sent:?}"
    );
    let file = |name: &str, title: &str| ContextFile {
        name: name.into(),
        title: title.into(),
        bytes: 10,
        modified_ms: 0,
    };
    feed(
        &mut app,
        Outcome::Context {
            project: "p1".into(),
            files: vec![file("spec.md", "명세"), file("rules.md", "규칙")],
        },
    );
    app.ui.wait_for("id:ctx-file:spec.md").unwrap();
    // 첫 파일을 연다.
    let sent = app.sent();
    assert!(
        sent.iter().any(
            |a| matches!(a, Action::OpenContext { project, name } if project == "p1" && name == "spec.md")
        ),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::ContextDoc {
            project: "p1".into(),
            name: "spec.md".into(),
            text: "# 명세\n\n쿠폰은 한 번만".into(),
        },
    );
    app.ui.type_text("id:ctx-text", "\n- 환불은 7일").unwrap();
    app.ui.settle();
    app.ui.press("id:ctx-save").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SaveContext { project, name, text }
                if project == "p1" && name == "spec.md" && text.contains("쿠폰은 한 번만") && text.contains("환불은 7일")
        )),
        "{sent:?}"
    );

    // 새 파일: 이름을 비우고 저장하면 보내지 않는다. 이름을 쓰면 보낸다.
    app.ui.press("id:ctx-new").unwrap();
    app.ui.wait_for("id:ctx-name").unwrap();
    app.ui.type_text("id:ctx-name", "conventions").unwrap();
    app.ui.type_text("id:ctx-text", "탭 대신 공백").unwrap();
    app.ui.settle();
    app.ui.press("id:ctx-save").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SaveContext { name, text, .. } if name == "conventions" && text == "탭 대신 공백"
        )),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::ContextSaved {
            project: "p1".into(),
            name: "conventions.md".into(),
            text: "탭 대신 공백".into(),
            files: vec![
                file("conventions.md", "conventions"),
                file("spec.md", "명세"),
                file("rules.md", "규칙"),
            ],
        },
    );
    app.ui.wait_for("id:ctx-file:conventions.md").unwrap();
    app.ui.wait_for("conventions.md를 저장했습니다").unwrap();
}

#[test]
fn review_bar_accepts_and_returns() {
    let mut app = start(with_review());
    feed(&mut app, flags(&[ids::REVIEW_RETURN]));
    board(&mut app);
    app.ui.wait_for("id:review-chip:work/p1/c3").unwrap();
    app.ui.press("id:tile:work/p1/c3").unwrap();
    app.ui.wait_for("id:review-bar").unwrap();
    assert!(app.ui.screen().shows("환불 API를 정리했습니다"));
    let _ = app.sent();
    app.ui.press("id:review-accept").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::AnswerInbox { reply_to: 6, text } if text == "받기")),
        "{sent:?}"
    );

    // 돌려보내기는 메모 칸을 열고, 보내면 메모를 붙여 답한다.
    let mut app = start(with_review());
    feed(&mut app, flags(&[ids::REVIEW_RETURN]));
    board(&mut app);
    app.ui.press("id:tile:work/p1/c3").unwrap();
    app.ui.wait_for("id:review-bar").unwrap();
    app.ui.press("id:review-return").unwrap();
    app.ui.wait_for("id:review-note").unwrap();
    app.ui
        .type_text("id:review-note", "시험을 더해 주세요")
        .unwrap();
    app.ui.settle();
    let _ = app.sent();
    app.ui.press("id:review-send").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::AnswerInbox { reply_to: 6, text } if text == "돌려보내기: 시험을 더해 주세요"
        )),
        "{sent:?}"
    );

    // 질문이 닫히면(사람의 답) 막대와 칩이 사라진다.
    let mut snap = with_review();
    snap.recent.push(ev(
        7,
        "project/p1/card/c3",
        "msg.human",
        json!({"text": "받기", "reply_to": 6, "review": "accepted"}),
    ));
    snap.head_seq = 7;
    app.live.replace(snap);
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
    app.ui
        .wait_for_gone("id:review-bar", Duration::from_secs(3))
        .unwrap();
}

#[test]
fn subcards_show_progress_open_and_split() {
    let mut app = start(fixture());
    let _ = app.sent();
    feed(&mut app, flags(&[ids::FAN_OUT]));
    // 깃발이 켜지면 부모 관계를 읽는다.
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadLinks)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Links(vec![
            ("work/p1/c2".into(), "work/p1/c1".into()),
            ("work/p1/c3".into(), "work/p1/c1".into()),
        ]),
    );
    board(&mut app);
    app.ui.wait_for("id:sub-chip:work/p1/c1").unwrap();
    assert!(app.ui.screen().shows("하위 0/2"));

    app.ui.press("id:tile:work/p1/c1").unwrap();
    app.ui.wait_for("id:subcards").unwrap();
    assert!(app.ui.screen().matches("label:하위 카드 0/2").unwrap());
    app.ui.press("id:subcards-toggle").unwrap();
    app.ui.wait_for("id:sub:work/p1/c3").unwrap();
    app.ui
        .type_text("id:split-input", "결제 시험\n문서 고치기")
        .unwrap();
    app.ui.settle();
    let _ = app.sent();
    app.ui.press("id:split-go").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SplitCard { card, titles }
                if card == "work/p1/c1" && titles == &vec!["결제 시험".to_string(), "문서 고치기".to_string()]
        )),
        "{sent:?}"
    );

    // 하위 카드를 열면 상위 카드 줄이 보이고, 누르면 상위 카드로 간다.
    app.ui.press("id:sub:work/p1/c3").unwrap();
    app.ui.wait_for("id:parent-link").unwrap();
    let _ = app.sent();
    app.ui.press("id:parent-link").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c1")),
        "{sent:?}"
    );

    // 깃발을 끄면 칩이 사라진다.
    feed(&mut app, flags(&[]));
    app.ui
        .wait_for_gone("id:sub-chip:work/p1/c1", Duration::from_secs(3))
        .unwrap();
}
