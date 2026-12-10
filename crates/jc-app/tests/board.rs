//! 보드: 칸반, 끌어 놓기, 들어온 일, 오른쪽 칸.
mod common;
use common::*;
use jc_client_core::board::{BoardSnapshot, ConnectorInfo, IntakeItem, Project};
use jc_client_core::controller::{Action, Outcome};
use nsh_core::geometry::{Point, px};
use nsh_testing::DragOptions;

/// 기본 단계(구체화·구현)에 카드를 둔 보드.
fn board() -> BoardSnapshot {
    let mut s = fixture();
    for c in &mut s.cards {
        c.stage = match c.id.as_str() {
            "c3" => "refine".into(),
            _ => "implement".into(),
        };
    }
    s
}

fn intake(id: &str, title: &str, state: &str) -> IntakeItem {
    IntakeItem {
        id: id.into(),
        project: "p1".into(),
        source: "memo".into(),
        title: title.into(),
        body: format!("{title} 본문"),
        connector: if state == "reply_pending" {
            "slack-c1".into()
        } else {
            String::new()
        },
        state: state.into(),
        card: (state == "reply_pending").then(|| "work/p1/c1".to_string()),
        ts: 1_700_000_000_000,
        ..Default::default()
    }
}

/// 보드 화면으로 옮기고 보낸 동작을 비운다.
fn open_board(snap: BoardSnapshot) -> App {
    let mut app = start(snap);
    app.ui.press("label:보드").unwrap();
    app.ui.wait_for("id:kanban").unwrap();
    app.sent();
    app
}

fn with_intake(app: &mut App, items: Vec<IntakeItem>) {
    let ids: Vec<String> = items
        .iter()
        .map(|i| format!("id:intake:{}", i.id))
        .collect();
    app.outcomes.send(Outcome::Intake(items)).unwrap();
    for id in ids {
        app.ui.wait_for(&id).unwrap();
    }
    app.ui.settle();
}

#[test]
fn shows_columns_and_tiles() {
    let mut app = open_board(board());
    app.ui.wait_for("쿠폰 중복 적용 버그").unwrap();
    let screen = app.ui.screen();
    for t in [
        "결제",
        "들어온 일",
        "회신 대기",
        "구체화",
        "구현",
        "검증",
        "브라우저 지원 범위",
        "환불 API 정리",
        "+ 카드",
        "카드가 끝나 출처로 회신할 일이 생기면 여기에 옵니다.",
    ] {
        assert!(screen.shows(t), "{t}: {:?}", screen.texts());
    }
    // 동기화는 들어온 일 열 머리의 아이콘 단추다.
    assert!(screen.matches("label:지금 동기화").unwrap());
    assert!(
        screen
            .matches("text:/^카드 3장 · 진행 중 [0-9]+$/")
            .unwrap(),
        "{:?}",
        screen.texts()
    );
    // 빈 단계 열은 안내를 보인다.
    assert!(screen.shows("비어 있습니다"));
    // 카드 대화의 마지막 말이 미리보기로 보이지 않는 카드(last 없음)도 상태 알약은 있다.
    assert!(screen.shows("대기"));
}

#[test]
fn pressing_tile_opens_card_panel() {
    let mut app = open_board(board());
    app.ui.press("id:tile:work/p1/c3").unwrap();
    app.ui.wait_for("id:side").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c3")),
        "{sent:?}"
    );
    // 카드 패널(pages::card)이 오른쪽 칸에 열린다.
    assert!(
        app.ui
            .screen()
            .matches("id:side >> label:카드 닫기")
            .unwrap()
    );
}

#[test]
fn only_waiting_filters_cards() {
    let mut app = open_board(board());
    app.ui.wait_for("환불 API 정리").unwrap();
    assert!(app.ui.screen().shows("나를 기다리는 일 2"));
    app.ui.press("id:only-waiting").unwrap();
    // 글은 그대로이고, 켜면 기다리지 않는 카드가 빠진다.
    app.ui
        .wait_for_gone("환불 API 정리", std::time::Duration::from_secs(2))
        .unwrap();
    app.ui.settle();
    assert!(!app.ui.screen().shows("환불 API 정리"));
    assert!(app.ui.screen().shows("쿠폰 중복 적용 버그"));
    app.ui.press("id:only-waiting").unwrap();
    app.ui.wait_for("환불 API 정리").unwrap();
}

#[test]
fn new_card_button_opens_modal() {
    let mut app = open_board(board());
    app.ui.press("label:+ 카드").unwrap();
    app.ui.wait_for("바로 워커 붙이기").unwrap();
}

#[test]
fn drag_card_to_next_stage_moves_it() {
    let mut app = open_board(board());
    app.ui.wait_for("id:tile:work/p1/c3").unwrap();
    app.ui
        .drag(
            "id:tile:work/p1/c3",
            Point::new(px(248.), px(0.)),
            DragOptions::default(),
        )
        .unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::MoveStage { card, stage } if card == "work/p1/c3" && stage == "implement")),
        "{sent:?}"
    );
    // 끌기는 누름이 아니다: 카드 패널이 열리지 않는다.
    assert!(
        !sent.iter().any(|a| matches!(a, Action::LoadCard(_))),
        "{sent:?}"
    );
}

#[test]
fn phone_width_scrolls_instead_of_dragging() {
    let mut app = open_board(board());
    app.ui
        .set_viewport(nsh_core::geometry::Size::new(px(390.), px(844.)))
        .unwrap();
    app.ui.wait_for("id:tile:work/p1/c3").unwrap();
    app.sent();
    app.ui
        .drag(
            "id:tile:work/p1/c3",
            Point::new(px(248.), px(0.)),
            DragOptions::default(),
        )
        .unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        !sent.iter().any(|a| matches!(a, Action::MoveStage { .. })),
        "{sent:?}"
    );
}

#[test]
fn drag_within_column_sends_nothing() {
    let mut app = open_board(board());
    app.ui.wait_for("id:tile:work/p1/c3").unwrap();
    app.ui
        .drag(
            "id:tile:work/p1/c3",
            Point::new(px(30.), px(40.)),
            DragOptions::default(),
        )
        .unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        !sent.iter().any(|a| matches!(a, Action::MoveStage { .. })),
        "{sent:?}"
    );
}

#[test]
fn column_under_drag_lights_up() {
    let mut app = open_board(board());
    app.ui.wait_for("id:tile:work/p1/c3").unwrap();
    let before = app
        .ui
        .screen()
        .view_style("id:col:implement")
        .unwrap()
        .and_then(|s| s.background_color);
    assert!(before.is_none_or(|c| c & 0xff == 0), "{before:?}");
    app.ui
        .drag_and_hold(
            "id:tile:work/p1/c3",
            Point::new(px(248.), px(0.)),
            DragOptions::default(),
        )
        .unwrap();
    app.ui.settle();
    let during = app
        .ui
        .screen()
        .view_style("id:col:implement")
        .unwrap()
        .and_then(|s| s.background_color);
    assert!(during.is_some_and(|c| c & 0xff > 0), "{during:?}");
    app.ui.drop_held().unwrap();
    app.ui.settle();
    let after = app
        .ui
        .screen()
        .view_style("id:col:implement")
        .unwrap()
        .and_then(|s| s.background_color);
    assert!(after.is_none_or(|c| c & 0xff == 0), "{after:?}");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::MoveStage { stage, .. } if stage == "implement")),
        "{sent:?}"
    );
}

#[test]
fn memo_enter_adds_and_clears() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![]);
    app.ui.type_text("id:memo", "결제 로그 확인").unwrap();
    app.ui.submit("id:memo").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddMemo { project, text } if project == "p1" && text == "결제 로그 확인")),
        "{sent:?}"
    );
    assert_eq!(app.ui.screen().input_text("id:memo").unwrap(), Some(""));
    // 빈 메모는 보내지 않는다.
    app.ui.submit("id:memo").unwrap();
    app.ui.settle();
    assert!(
        !app.sent()
            .iter()
            .any(|a| matches!(a, Action::AddMemo { .. }))
    );
}

#[test]
fn intake_tile_buttons_send_without_opening() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![intake("i1", "로그인 오류 제보", "new")]);
    app.ui.wait_for("로그인 오류 제보").unwrap();
    assert!(
        !app.ui
            .screen()
            .shows("메모를 적거나 설정에서 Slack을 연결하면 새 일이 여기에 쌓입니다.")
    );

    app.ui.press("label:맡기기").unwrap();
    app.ui.press("label:카드로").unwrap();
    app.ui.press("label:보관").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AskOrchestratorTriage { project, id } if project == "p1" && id == "i1")),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::TriageToCard { id, title, brief, start: true, .. }
                if id == "i1" && title == "로그인 오류 제보" && brief == "로그인 오류 제보 본문")),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::Archive(id) if id == "i1")),
        "{sent:?}"
    );
    // 타일 안의 단추는 타일을 열지 않는다.
    assert!(!app.ui.screen().matches("id:side").unwrap());
}

#[test]
fn sync_link_syncs_connectors() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![]);
    app.ui.press("label:지금 동기화").unwrap();
    app.ui
        .wait_for("연결된 출처를 동기화하는 중입니다")
        .unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::SyncConnectors(None))),
        "{sent:?}"
    );
    assert!(sent.iter().any(|a| matches!(a, Action::LoadIntake)));
}

#[test]
fn intake_pane_triages() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![intake("i1", "로그인 오류 제보", "new")]);
    app.ui.press("id:intake:i1").unwrap();
    app.ui.wait_for("오케스트레이터에게 맡기기").unwrap();
    let screen = app.ui.screen();
    assert!(
        screen.matches("text:/^들어온 일 · memo · /").unwrap(),
        "{:?}",
        screen.texts()
    );
    assert!(screen.shows("로그인 오류 제보 본문"));
    app.ui.press("label:오케스트레이터에게 맡기기").unwrap();
    app.ui.press("label:바로 카드로").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::AskOrchestratorTriage { id, .. } if id == "i1")),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::TriageToCard { id, .. } if id == "i1")),
        "{sent:?}"
    );
    // 닫기
    app.ui.press("label:닫기").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
}

#[test]
fn intake_pane_archive_closes() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![intake("i1", "로그인 오류 제보", "new")]);
    app.ui.press("id:intake:i1").unwrap();
    app.ui.wait_for("바로 카드로").unwrap();
    // 패널의 보관(타일의 보관과 같은 이름이라 패널 안에서 찾는다)
    app.ui.press("id:side >> label:보관").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::Archive(id) if id == "i1")),
        "{sent:?}"
    );
}

#[test]
fn missing_intake_item_says_so() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![intake("i1", "로그인 오류 제보", "new")]);
    app.ui.press("id:intake:i1").unwrap();
    app.ui.wait_for("바로 카드로").unwrap();
    app.outcomes.send(Outcome::Intake(vec![])).unwrap();
    // 열어 둔 항목이 사라지면 알리고 칸을 닫는다.
    app.ui.wait_for("처리되었습니다").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
}

#[test]
fn drag_intake_to_stage_makes_card() {
    let mut app = open_board(board());
    with_intake(&mut app, vec![intake("i1", "로그인 오류 제보", "new")]);
    app.ui.wait_for("id:intake:i1").unwrap();
    app.ui
        .drag(
            "id:intake:i1",
            Point::new(px(260.), px(0.)),
            DragOptions::default(),
        )
        .unwrap();
    app.ui.wait_for("카드로 만들고 워커를 붙였습니다").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::TriageToCard { id, project, start: true, .. } if id == "i1" && project == "p1")),
        "{sent:?}"
    );
    assert!(!app.ui.screen().matches("id:side").unwrap());
}

fn reply_app() -> App {
    let mut app = open_board(board());
    app.outcomes
        .send(Outcome::Connectors(vec![ConnectorInfo {
            name: "slack-c1".into(),
            project: "p1".into(),
            preset: "slack".into(),
            enabled: true,
            can_reply: true,
            status: None,
        }]))
        .unwrap();
    with_intake(
        &mut app,
        vec![intake("r1", "배포 일정 문의", "reply_pending")],
    );
    app.ui.wait_for("slack-c1 · 회신 대기").unwrap();
    assert!(app.ui.screen().shows("회신 대기"));
    app.ui.press("id:intake:r1").unwrap();
    app.ui.wait_for("slack-c1에 보내기").unwrap();
    app
}

#[test]
fn reply_pane_sends_with_enter() {
    let mut app = reply_app();
    let screen = app.ui.screen();
    assert!(screen.shows("회신 · slack-c1 · 원래 스레드에 답합니다"));
    assert!(screen.shows("카드 근거: 쿠폰 중복 적용 버그"));
    app.ui
        .type_text("id:reply", "다음 주 화요일입니다")
        .unwrap();
    app.ui.submit("id:reply").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::Reply { id, text } if id == "r1" && text == "다음 주 화요일입니다")),
        "{sent:?}"
    );
}

#[test]
fn reply_button_keeps_composing_syllable() {
    let mut app = reply_app();
    app.ui.type_text("id:reply", "알겠습니").unwrap();
    app.ui.compose("id:reply", "다").unwrap();
    app.ui.press("label:slack-c1에 보내기").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::Reply { id, text } if id == "r1" && text == "알겠습니다")),
        "{sent:?}"
    );
}

#[test]
fn reply_pane_close_and_open_card() {
    let mut app = reply_app();
    app.ui.press("label:회신 없이 닫기").unwrap();
    app.ui
        .wait_for_gone("id:side", std::time::Duration::from_secs(2))
        .unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::CloseIntake(id) if id == "r1")),
        "{sent:?}"
    );
    app.ui.press("id:intake:r1").unwrap();
    app.ui.wait_for("카드 보기").unwrap();
    app.ui.press("label:카드 보기").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c1")),
        "{sent:?}"
    );
}

#[test]
fn project_filter_switches_board() {
    let mut snap = board();
    snap.projects.push(Project {
        slug: "p2".into(),
        name: "배송".into(),
        cards: 0,
    });
    let mut app = open_board(snap);
    app.ui.wait_for("모든 프로젝트").unwrap();
    app.ui.press("label:모든 프로젝트").unwrap();
    app.ui.settle();
    // 제목이 바뀐다.
    assert!(
        app.ui.screen().count("text:모든 프로젝트").unwrap() >= 2,
        "{:?}",
        app.ui.screen().texts()
    );
    app.ui.press("label:배송").unwrap();
    app.ui.wait_for("카드 0장 · 진행 중 0").unwrap();
    app.ui.settle();
    assert!(!app.ui.screen().shows("쿠폰 중복 적용 버그"));
    app.ui.press("label:결제").unwrap();
    app.ui.wait_for("쿠폰 중복 적용 버그").unwrap();
}
