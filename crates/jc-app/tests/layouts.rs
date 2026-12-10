//! 데스크톱 배치(설정 › 외형 › 레이아웃): 네 배치가 모두 뜨고, 바꾸면 곧장 바뀌고 설정 파일에 남는다.
//! 배치마다 카드 열기, 오케스트레이터에게 보내기 같은 주된 일이 그대로 된다.
mod common;
use common::*;
use jc_client_core::controller::Action;
use jc_client_core::look::Layout;
use jc_client_core::prefs;
use nsh_core::{Checked, Command};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// 설정 파일 위치를 환경 변수로 정하므로, 이 파일의 시험은 하나씩 돈다.
static ONE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn key(app: &mut App, k: &str) {
    app.ui.press_key(k).unwrap();
    app.ui.settle();
}

fn shows(app: &App, sel: &str) -> bool {
    app.ui.screen().matches(sel).unwrap()
}

fn checked(app: &App, sel: &str) -> bool {
    app.ui.screen().accessibility_state(sel).unwrap().checked == Some(Checked::True)
}

fn y(app: &App, sel: &str) -> f32 {
    app.ui
        .screen()
        .layout(sel)
        .unwrap()
        .unwrap_or_else(|| panic!("{sel} 자리 없음"))
        .bounds
        .origin
        .y
        .0
}

/// 배치를 정해 두고 앱을 띄운다.
fn start_in(layout: Layout) -> App {
    let app = start_with(fixture(), move |_| prefs::save_layout(layout));
    let mut app = app;
    app.ui
        .wait_for(&format!("id:desk-{}", layout.key()))
        .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
    app.ui.settle();
    app
}

const C1: &str = "work/p1/c1";
const C2: &str = "work/p1/c2";
const C3: &str = "work/p1/c3";

#[test]
fn default_is_classic_and_every_layout_builds_and_switches() {
    let _g = lock();
    let mut app = start(fixture());
    assert!(shows(&app, "id:desk-classic"));
    assert!(shows(&app, "id:sidebar"));
    assert_eq!(prefs::load_layout(), Layout::Classic);

    press(&mut app, "label:설정");
    press(&mut app, "id:settings-tab-appearance");
    app.ui.wait_for("id:layout-classic").unwrap();
    assert!(checked(&app, "id:layout-classic"));

    // 워크트리형: 아이콘 줄, 카드 나무, 상태 줄. 설정 탭은 그대로 열려 있다.
    press(&mut app, "id:layout-worktree");
    app.ui.wait_for("id:desk-worktree").unwrap();
    assert!(!shows(&app, "id:desk-classic"));
    for id in ["rail", "tree", "status-bar", "tree-card:work/p1/c1"] {
        assert!(shows(&app, &format!("id:{id}")), "{id}");
    }
    assert!(!shows(&app, "id:sidebar"));
    assert!(
        app.ui
            .screen()
            .selected("id:settings-tab-appearance")
            .unwrap()
    );
    assert!(checked(&app, "id:layout-worktree"));
    assert_eq!(prefs::load_layout(), Layout::Worktree);

    // 프로젝트형: 프로젝트 목록. 설정 화면에서는 작업 칸이 없다.
    press(&mut app, "id:layout-project");
    app.ui.wait_for("id:desk-project").unwrap();
    assert!(shows(&app, "id:projects-column"));
    assert!(shows(&app, "id:proj-row:p1"));
    assert!(!shows(&app, "id:tasks-column"));
    assert_eq!(prefs::load_layout(), Layout::Project);

    // 집중형: 아이콘 줄만.
    press(&mut app, "id:layout-focus");
    app.ui.wait_for("id:desk-focus").unwrap();
    assert!(shows(&app, "id:rail"));
    assert!(shows(&app, "id:rail-project:p1"));
    assert!(!shows(&app, "id:tree"));
    assert_eq!(prefs::load_layout(), Layout::Focus);

    // 기본으로 돌아온다.
    press(&mut app, "id:layout-classic");
    app.ui.wait_for("id:desk-classic").unwrap();
    assert!(shows(&app, "id:sidebar"));
    assert!(!shows(&app, "id:rail"));
    assert_eq!(prefs::load_layout(), Layout::Classic);
}

#[test]
fn palette_cycles_layout() {
    let _g = lock();
    let mut app = start(fixture());
    key(&mut app, "mod+k");
    app.ui.wait_for("id:palette-input").unwrap();
    app.ui.type_text("id:palette-input", "레이아웃").unwrap();
    app.ui.wait_for("기본 → 워크트리형").unwrap();
    app.ui.submit("id:palette-input").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:desk-worktree").unwrap();
    app.ui.wait_for("레이아웃: 워크트리형").unwrap();
    assert_eq!(prefs::load_layout(), Layout::Worktree);
}

#[test]
fn worktree_opens_cards_in_tabs_with_review() {
    let _g = lock();
    let mut app = start_in(Layout::Worktree);
    // 상태 줄: 일하는 워커 하나, 기다리는 일 둘(권한·질문), 지금 프로젝트.
    app.ui.wait_for("에이전트 1 일하는 중").unwrap();
    app.ui.wait_for("기다림 2").unwrap();
    // 줄 이름에 상태가 붙는다(호박·회색 점). 쿠폰 카드는 권한 요청이 있어 기다림이다.
    assert!(shows(&app, "label:쿠폰 중복 적용 버그 · 나를 기다림"));
    assert!(shows(&app, "label:브라우저 지원 범위 · 나를 기다림"));
    assert!(shows(&app, "label:환불 API 정리 · 쉬는 중"));

    // 카드를 열면 가운데에 대화, 오른쪽에 변경사항, 위에 탭.
    app.sent();
    press(&mut app, &format!("id:tree-card:{C1}"));
    app.ui.wait_for("id:session").unwrap();
    app.ui.wait_for("id:review-column").unwrap();
    assert!(shows(&app, &format!("id:tab:{C1}")));
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadDiff(p) if p == C1)),
        "{sent:?}"
    );
    assert!(app.ui.screen().selected(&format!("id:tab:{C1}")).unwrap());

    // 목표 탭으로 바꾸면 목표를 읽는다.
    press(&mut app, "id:review-goal");
    assert!(app.ui.screen().selected("id:review-goal").unwrap());
    assert!(
        app.sent()
            .iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == C1))
    );

    // 다른 카드를 열면 탭이 둘이 되고, 말을 보내면 그 카드의 워커에게 간다.
    press(&mut app, &format!("id:tree-card:{C2}"));
    app.ui.wait_for(&format!("id:tab:{C2}")).unwrap();
    assert!(shows(&app, &format!("id:tab:{C1}")));
    app.ui
        .type_text("id:composer", "Safari 15는 빼 주세요")
        .unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::StartWorker { card, then_send: Some(t), .. } if card == C2 && t == "Safari 15는 빼 주세요"
        )),
        "{sent:?}"
    );

    // 앞 탭을 누르면 그 카드로 돌아간다.
    press(&mut app, &format!("id:tab:{C1}"));
    assert!(app.ui.screen().selected(&format!("id:tab:{C1}")).unwrap());
    assert!(!app.ui.screen().selected(&format!("id:tab:{C2}")).unwrap());

    // 보던 탭을 닫으면 옆 탭으로, 마지막 탭을 닫으면 보드로.
    press(&mut app, &format!("id:tab-close:{C1}"));
    app.ui
        .wait_for_gone(&format!("id:tab:{C1}"), Duration::from_secs(2))
        .unwrap();
    assert!(app.ui.screen().selected(&format!("id:tab:{C2}")).unwrap());
    press(&mut app, &format!("id:tab-close:{C2}"));
    app.ui.wait_for("id:kanban").unwrap();
    app.ui
        .wait_for_gone("id:review-column", Duration::from_secs(2))
        .unwrap();
    assert!(!shows(&app, "id:tabs-strip"));
}

#[test]
fn worktree_pins_filters_and_jumps() {
    let _g = lock();
    let mut app = start_in(Layout::Worktree);
    let (c1, c3) = (format!("id:tree-card:{C1}"), format!("id:tree-card:{C3}"));
    assert!(y(&app, &c1) < y(&app, &c3));

    // 고정하면 프로젝트 안에서 맨 위로 오르고 설정 파일에 남는다.
    press(&mut app, &format!("id:tree-pin:{C3}"));
    app.ui.wait(Duration::from_millis(400)).unwrap();
    assert!(y(&app, &c3) < y(&app, &c1));
    assert_eq!(prefs::load_pins(), vec![C3.to_string()]);
    press(&mut app, &format!("id:tree-pin:{C3}"));
    assert!(prefs::load_pins().is_empty());

    // ⌘J: 빠른 입력 대신 거르기 칸에 포커스.
    app.ui.clear_commands();
    key(&mut app, "mod+j");
    let filter = app.ui.screen().id("id:tree-filter").unwrap();
    assert!(
        app.ui
            .screen()
            .commands()
            .iter()
            .any(|(id, c)| *id == filter && *c == Command::Focus)
    );
    assert!(!shows(&app, "id:quick-input"));

    // 거르면 맞는 카드만 남고, Enter로 첫 카드를 연다.
    app.ui.type_text("id:tree-filter", "환불").unwrap();
    app.ui.settle();
    app.ui.wait_for_gone(&c1, Duration::from_secs(2)).unwrap();
    assert!(shows(&app, &c3));
    app.ui.submit("id:tree-filter").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:session").unwrap();
    assert!(shows(&app, &format!("id:tab:{C3}")));
}

#[test]
fn project_layout_chats_with_coordinator_and_opens_tasks() {
    let _g = lock();
    let mut app = start_in(Layout::Project);
    key(&mut app, "mod+1");
    // 프로젝트 줄의 진행 요약과 단계별 작업.
    app.ui.wait_for("끝남 0/3 · 진행 0").unwrap();
    app.ui.wait_for("id:tasks-column").unwrap();
    for p in [C1, C2, C3] {
        assert!(shows(&app, &format!("id:task:{p}")), "{p}");
    }

    // 가운데는 오케스트레이터 대화: 보내면 그 프로젝트의 오케스트레이터에게 간다.
    app.sent();
    app.ui
        .type_text("id:composer", "결제 테스트 돌려 줘")
        .unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SendOrchestrator { project, text } if project == "p1" && text == "결제 테스트 돌려 줘"
        )),
        "{sent:?}"
    );

    // 작업을 누르면 카드 패널이 오른쪽 칸 위에 열리고, 가운데 대화는 그대로다.
    let page = (1..50)
        .map(|n| format!("id:page-{n}"))
        .find(|id| shows(&app, id))
        .unwrap();
    press(&mut app, &format!("id:task:{C1}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.wait_for("label:카드 닫기").unwrap();
    assert!(shows(&app, &page), "가운데 화면이 다시 만들어졌다");
    press(&mut app, "label:카드 닫기");
    app.ui
        .wait_for_gone("id:side", Duration::from_secs(2))
        .unwrap();
    assert!(shows(&app, &format!("id:task:{C1}")));

    // 확인 요청 화면에서는 작업 칸이 비켜 선다.
    key(&mut app, "mod+2");
    app.ui
        .wait_for_gone("id:tasks-column", Duration::from_secs(2))
        .unwrap();
    press(&mut app, "id:proj-row:p1");
    app.ui.wait_for("id:tasks-column").unwrap();
}

#[test]
fn focus_layout_opens_card_as_sheet() {
    let _g = lock();
    let mut app = start_in(Layout::Focus);
    assert!(!shows(&app, "id:sidebar"));
    press(&mut app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    let kanban_w = |app: &App| {
        app.ui
            .screen()
            .layout("id:kanban")
            .unwrap()
            .unwrap()
            .bounds
            .size
            .width
            .0
    };
    let w0 = kanban_w(&app);
    press(&mut app, &format!("id:tile:{C1}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.wait_for("id:sheet-scrim").unwrap();
    // 시트는 겹쳐 열리므로 칸반 폭이 그대로다.
    assert_eq!(kanban_w(&app), w0);
    // 막을 누르면 닫힌다.
    press(&mut app, "id:sheet-scrim");
    app.ui
        .wait_for_gone("id:side", Duration::from_secs(2))
        .unwrap();

    // 아이콘 줄의 프로젝트 네모로 그 프로젝트의 보드를 본다.
    press(&mut app, "label:설정");
    press(&mut app, "id:rail-project:p1");
    app.ui.wait_for("id:kanban").unwrap();
}
