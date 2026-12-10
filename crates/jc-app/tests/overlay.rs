//! 모달(새 프로젝트·새 카드·빠른 입력), 명령 팔레트, 토스트.
//!
//! 단축키·메뉴는 `desktop` 몫이라 여기서는 쓰지 않는다. 대신 셸 위에 모달을 여는 시험용 단추를
//! 단 루트(`TestRoot`)로 띄운다.
mod common;
use common::*;
use jc_app::state::{Modal, st};
use jc_client_core::board::{AgentInfo, BoardSnapshot, Project};
use jc_client_core::controller::{Action, Outcome};
use nsh_core::element::desktop::window;
use nsh_core::geometry::{Point, Size, px};
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

static START: Mutex<()> = Mutex::new(());

/// 셸 + 모달을 여는 시험용 단추.
#[component]
fn TestRoot() -> impl IntoElement {
    let _ = jc_app::bridge::mount();
    window()
        .id("main")
        .default_size(size(px(1280.), px(820.)))
        .content(|| {
            let s = st();
            let opener = |label: &'static str, m: Modal| {
                view()
                    .w(px(8.))
                    .h(px(8.))
                    .role(AccessibilityRole::Button)
                    .label(label)
                    .on_press(move || s.open_modal(m))
            };
            view()
                .flex_1()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .child(opener("t:palette", Modal::Palette))
                        .child(opener("t:quick", Modal::QuickAsk))
                        .child(opener("t:card", Modal::NewCard))
                        .child(opener("t:project", Modal::NewProject)),
                )
                .child(view().flex_1().flex_row().child(jc_app::shell::shell()))
        })
}

struct T {
    ui: Headless,
    actions: mpsc::Receiver<Action>,
    outcomes: mpsc::Sender<Outcome>,
    _prefs: tempfile::TempDir,
}

impl T {
    fn sent(&self) -> Vec<Action> {
        std::thread::sleep(Duration::from_millis(50));
        self.actions.try_iter().collect()
    }

    /// 지금까지 쌓인 동작을 버린다(처음 뜰 때 보낸 것 등).
    fn drain(&self) {
        let _ = self.sent();
    }

    fn open(&mut self, opener: &str, first_field: &str) {
        self.ui.press(&format!("label:{opener}")).unwrap();
        self.ui.wait_for(first_field).unwrap();
    }

    fn input(&self, sel: &str) -> String {
        self.ui
            .screen()
            .input_text(sel)
            .unwrap()
            .unwrap_or_default()
            .to_string()
    }

    fn modal_open(&self) -> bool {
        self.ui.screen().count("id:dialog").unwrap() > 0
    }
}

fn boot(snap: BoardSnapshot) -> T {
    let prefs = tempfile::tempdir().unwrap();
    let _g = START.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", prefs.path());
        std::env::set_var("HOME", prefs.path());
    }
    let (boot, actions, outcomes) = jc_app::Boot::offline(snap);
    jc_app::install(boot);
    let mut ui = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<TestRoot>()))
        .expect("헤드리스 엔진");
    ui.set_viewport(Size::new(px(1280.), px(820.))).unwrap();
    ui.wait_for("label:설정").expect("셸이 뜨지 않았다");
    let t = T {
        ui,
        actions,
        outcomes,
        _prefs: prefs,
    };
    t.drain();
    t
}

/// 프로젝트가 둘인 보드(프로젝트 고르기가 보인다).
fn two_projects() -> BoardSnapshot {
    let mut s = fixture();
    s.projects.push(Project {
        slug: "p2".into(),
        name: "환불".into(),
        cards: 0,
    });
    s
}

fn agents() -> Outcome {
    let a = |name: &str, installed: bool| AgentInfo {
        name: name.into(),
        installed,
        version: "1".into(),
        detail: String::new(),
    };
    Outcome::Agents(
        vec![a("claude", true), a("opencode", true), a("codex", false)],
        vec![],
    )
}

// ---------- 명령 팔레트 ----------

#[test]
fn palette_lists_commands_projects_and_filters() {
    let mut t = boot(fixture());
    t.open("t:palette", "id:palette-input");
    for s in [
        "오케스트레이터와 대화",
        "확인 요청",
        "보드",
        "새 카드 직접 만들기",
        "설정 · 에이전트와 봇",
        "프로젝트 결제",
        // 검색어가 없으면 종류별로 묶인다(↑↓·Enter·Esc 안내는 하드웨어 키보드가 있을 때만 보인다).
        "이동",
    ] {
        assert!(t.ui.shows(s), "{s} 없음: {:?}", t.ui.screen().texts());
    }
    // 검색어 없을 때는 카드를 보이지 않는다(10 + 프로젝트).
    // (뒤의 오케스트레이터 대화에는 그 카드가 보일 수 있으므로 팔레트 목록 안만 본다.)
    assert!(
        !t.ui
            .screen()
            .matches("id:palette-list >> text:쿠폰 중복 적용 버그")
            .unwrap()
    );

    t.ui.type_text("id:palette-input", "쿠폰").unwrap();
    t.ui.wait_for("쿠폰 중복 적용 버그").unwrap();
    assert!(t.ui.shows("카드 · 작업 중") || t.ui.shows("카드 · 구현"));
    assert!(!t.ui.shows("오케스트레이터와 대화"));

    t.ui.clear("id:palette-input").unwrap();
    t.ui.type_text("id:palette-input", "없는말").unwrap();
    t.ui.wait_for("맞는 항목이 없습니다").unwrap();
}

#[test]
fn palette_enter_runs_selected_card() {
    let mut t = boot(fixture());
    t.open("t:palette", "id:palette-input");
    t.ui.type_text("id:palette-input", "쿠폰").unwrap();
    t.ui.submit("id:palette-input").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
    let sent = t.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c1")),
        "{sent:?}"
    );
}

#[test]
fn palette_arrows_move_selection_and_wrap() {
    let mut t = boot(fixture());
    t.open("t:palette", "id:palette-input");
    let bg = |t: &T, i: usize| {
        t.ui.screen()
            .view_style(&format!("id:pal:{i}"))
            .unwrap()
            .and_then(|s| s.background_color)
    };
    let on = bg(&t, 0);
    let off = bg(&t, 1);
    assert_ne!(on, off);

    t.ui.press_key("down").unwrap();
    t.ui.press_key("down").unwrap();
    t.ui.settle();
    assert_eq!(bg(&t, 2), on, "두 번 내리면 셋째 줄");
    assert_eq!(bg(&t, 0), off);

    // 위로 셋: 첫 줄을 지나 마지막 줄로 돌아간다.
    t.ui.press_key("up").unwrap();
    t.ui.press_key("up").unwrap();
    t.ui.press_key("up").unwrap();
    t.ui.settle();
    let last = t.ui.screen().count("text:/^(프로젝트 결제)$/").unwrap();
    assert_eq!(last, 1);
    assert_eq!(bg(&t, 10), on, "끝에서 돌아 마지막 줄(프로젝트 결제)");

    // 검색어가 바뀌면 첫 줄로.
    t.ui.type_text("id:palette-input", "설정").unwrap();
    t.ui.settle();
    assert_eq!(bg(&t, 0), on);

    // 아래로 하나 → "설정 · 연결" → Enter: 설정 화면(연결·에이전트를 다시 읽는다).
    t.ui.press_key("down").unwrap();
    t.ui.press_key("enter").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadConnectors)),
        "{sent:?}"
    );
}

#[test]
fn palette_click_runs_and_modal_item_opens_modal() {
    let mut t = boot(fixture());
    t.open("t:palette", "id:palette-input");
    t.ui.press("label:오케스트레이터에게 일 맡기기").unwrap();
    t.ui.wait_for("id:qa-input").unwrap();
    assert!(t.ui.shows("오케스트레이터에게"));
    assert_eq!(t.ui.screen().count("id:palette-input").unwrap(), 0);
}

#[test]
fn palette_reopens_with_empty_query() {
    let mut t = boot(fixture());
    t.open("t:palette", "id:palette-input");
    t.ui.type_text("id:palette-input", "쿠폰").unwrap();
    t.ui.press_key("escape").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
    t.open("t:palette", "id:palette-input");
    assert_eq!(t.input("id:palette-input"), "");
    assert!(t.ui.shows("오케스트레이터와 대화"));
}

// ---------- 닫기·초점 ----------

#[test]
fn escape_closes_modal() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    t.ui.press_key("escape").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
}

#[test]
fn backdrop_closes_but_dialog_does_not() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    // 대화상자 안의 빈 곳.
    t.ui.press_at("id:dialog", Point::new(px(8.), px(8.)))
        .unwrap();
    t.ui.settle();
    assert!(t.modal_open(), "대화상자 안을 눌러도 닫히면 안 된다");
    // 막의 왼쪽 위.
    t.ui.press_at("id:modal-backdrop", Point::new(px(10.), px(10.)))
        .unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
}

#[test]
fn first_field_takes_focus() {
    let mut t = boot(fixture());
    t.open("t:quick", "id:qa-input");
    t.ui.press_key("a").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:qa-input"), "a");
    t.ui.press_key("escape").unwrap();
    t.ui.settle();

    t.open("t:card", "id:nc-title");
    t.ui.press_key("b").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:nc-title"), "b");
}

// ---------- 빠른 입력 ----------

#[test]
fn quick_ask_sends_to_orchestrator_and_closes() {
    let mut t = boot(fixture());
    t.open("t:quick", "id:qa-input");
    assert!(t.ui.shows("카드를 만들고 워커를 붙이는 일까지 맡길 수 있습니다"));
    assert!(t.ui.shows("결제"));
    t.ui.type_text("id:qa-input", "쿠폰 버그 맡아 줘").unwrap();
    t.ui.submit("id:qa-input").unwrap();
    t.ui.wait_for("오케스트레이터에게 맡겼습니다").unwrap();
    assert!(!t.modal_open());
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SendOrchestrator { project, text } if project == "p1" && text == "쿠폰 버그 맡아 줘")),
        "{sent:?}"
    );
    // 다시 열면 빈 칸.
    t.open("t:quick", "id:qa-input");
    assert_eq!(t.input("id:qa-input"), "");
}

#[test]
fn quick_ask_blank_does_nothing() {
    let mut t = boot(fixture());
    t.open("t:quick", "id:qa-input");
    t.ui.type_text("id:qa-input", "   ").unwrap();
    t.ui.submit("id:qa-input").unwrap();
    t.ui.settle();
    assert!(t.modal_open());
    assert!(
        !t.sent()
            .iter()
            .any(|a| matches!(a, Action::SendOrchestrator { .. }))
    );
}

#[test]
fn quick_ask_switches_project() {
    let mut t = boot(two_projects());
    t.open("t:quick", "id:qa-input");
    t.ui.wait_for("id:qa-proj:p2").unwrap();
    t.ui.press("id:qa-proj:p2").unwrap();
    t.ui.type_text("id:qa-input", "환불 정리").unwrap();
    t.ui.submit("id:qa-input").unwrap();
    t.ui.settle();
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SendOrchestrator { project, .. } if project == "p2")),
        "{sent:?}"
    );
}

#[test]
fn quick_ask_shows_busy_orchestrator() {
    let mut snap = fixture();
    snap.instances.push(jc_client_core::board::Instance {
        id: "o-1".into(),
        role: "orchestrator".into(),
        agent: "claude".into(),
        state: "busy".into(),
        bot: "orchestrator".into(),
        card: None,
        project: "p1".into(),
        turns: 1,
    });
    let mut t = boot(snap);
    t.open("t:quick", "id:qa-input");
    assert!(t.ui.shows("오케스트레이터가 일하는 중입니다 · 끝나면 이어서 처리합니다"));
}

// ---------- 새 카드 ----------

#[test]
fn new_card_enter_moves_then_submits() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    assert!(t.ui.shows("바로 워커 붙이기"));
    t.ui.type_text("id:nc-title", "결제 로그 정리").unwrap();
    // 제목에서 Enter: 설명 칸으로.
    t.ui.submit("id:nc-title").unwrap();
    t.ui.press_key("x").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:nc-body"), "x");
    assert!(t.modal_open());
    // 설명 칸에서 Enter: 만든다.
    t.ui.submit("id:nc-body").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddCard { project, title, body, start: true, agent: None }
                if project == "p1" && title == "결제 로그 정리" && body == "x")),
        "{sent:?}"
    );
    // 성공하면 칸을 비운다.
    t.open("t:card", "id:nc-title");
    assert_eq!(t.input("id:nc-title"), "");
}

#[test]
fn new_card_toggle_start_and_button() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    t.ui.type_text("id:nc-title", "문서").unwrap();
    t.ui.press("id:nc-start").unwrap();
    t.ui.press("label:만들기").unwrap();
    t.ui.settle();
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddCard { title, start: false, .. } if title == "문서")),
        "{sent:?}"
    );
}

#[test]
fn new_card_empty_title_keeps_dialog() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    t.ui.press("label:만들기").unwrap();
    t.ui.settle();
    assert!(t.modal_open());
    assert!(!t.sent().iter().any(|a| matches!(a, Action::AddCard { .. })));
    // 취소는 닫는다.
    t.ui.press("label:취소").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
}

#[test]
fn new_card_agent_choice() {
    let mut t = boot(fixture());
    t.outcomes.send(agents()).unwrap();
    t.ui.settle();
    t.open("t:card", "id:nc-title");
    t.ui.wait_for("에이전트").unwrap();
    assert!(t.ui.shows("기본"));
    assert!(t.ui.shows("Claude Code"));
    // 설치되지 않은 에이전트는 없다.
    assert_eq!(t.ui.screen().count("label:Codex").unwrap_or(0), 0);
    t.ui.press("label:OpenCode").unwrap();
    t.ui.type_text("id:nc-title", "에이전트 시험").unwrap();
    t.ui.press("label:만들기").unwrap();
    t.ui.settle();
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddCard { agent: Some(a), .. } if a == "opencode")),
        "{sent:?}"
    );
    // 워커를 바로 붙이지 않으면 에이전트 고르기가 사라진다.
    t.open("t:card", "id:nc-title");
    t.ui.wait_for("에이전트").unwrap();
    t.ui.press("id:nc-start").unwrap();
    t.ui.settle();
    assert!(!t.ui.shows("에이전트"));
}

#[test]
fn new_card_picks_project_when_several() {
    let mut t = boot(two_projects());
    t.open("t:card", "id:nc-title");
    t.ui.press("id:nc-proj:p2").unwrap();
    t.ui.type_text("id:nc-title", "환불 카드").unwrap();
    t.ui.press("label:만들기").unwrap();
    t.ui.settle();
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddCard { project, .. } if project == "p2")),
        "{sent:?}"
    );
}

#[test]
fn no_projects_turns_card_into_project() {
    let mut t = boot(empty());
    t.ui.press("label:t:card").unwrap();
    t.ui.wait_for("id:np-name").unwrap();
    assert!(t.ui.shows("새 프로젝트"));
}

// ---------- 새 프로젝트 ----------

#[test]
fn new_project_from_welcome() {
    let mut t = boot(empty());
    t.ui.press("id:welcome-new-project").unwrap();
    t.ui.wait_for("id:np-name").unwrap();
    assert!(t.ui.shows("Enter 다음 칸 · Esc 닫기"));
    t.ui.type_text("id:np-name", "shop").unwrap();
    // 이름에서 Enter: 레포 칸으로.
    t.ui.submit("id:np-name").unwrap();
    t.ui.press_key("z").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:np-repo"), "z");
    t.ui.clear("id:np-repo").unwrap();
    t.ui.type_text("id:np-repo", "~/code/shop").unwrap();
    t.ui.submit("id:np-repo").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddProject { name, repo } if name == "shop" && repo == "~/code/shop")),
        "{sent:?}"
    );
}

#[test]
fn new_project_rejects_bad_name() {
    let mut t = boot(fixture());
    t.open("t:project", "id:np-name");
    // 빈 이름: 아무것도 보내지 않는다.
    t.ui.press("label:만들기").unwrap();
    t.ui.settle();
    assert!(t.modal_open());
    // 영문·숫자가 없는 이름: 알린다.
    t.ui.type_text("id:np-name", "가나다").unwrap();
    t.ui.press("label:만들기").unwrap();
    t.ui.wait_for("프로젝트 이름에는 영문이나 숫자가 하나 이상 있어야 합니다")
        .unwrap();
    assert!(t.modal_open());
    assert!(
        !t.sent()
            .iter()
            .any(|a| matches!(a, Action::AddProject { .. }))
    );
}

#[test]
fn new_project_picks_folder_and_fills_name() {
    let mut t = boot(fixture());
    t.ui.on_pick_paths(vec!["/srv/code/myrepo".into()]).unwrap();
    t.open("t:project", "id:np-name");
    t.ui.press("label:폴더 고르기…").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:np-repo"), "/srv/code/myrepo");
    assert_eq!(t.input("id:np-name"), "myrepo");
    let reqs = t.ui.screen().file_requests().len();
    assert_eq!(reqs, 1);

    // 이름이 있으면 그대로 둔다.
    t.ui.clear("id:np-name").unwrap();
    t.ui.type_text("id:np-name", "keep").unwrap();
    t.ui.on_pick_paths(vec!["/srv/code/other".into()]).unwrap();
    t.ui.press("label:폴더 고르기…").unwrap();
    t.ui.settle();
    assert_eq!(t.input("id:np-repo"), "/srv/code/other");
    assert_eq!(t.input("id:np-name"), "keep");
}

// ---------- 토스트 ----------

#[test]
fn toast_shows_ok_and_error() {
    let mut t = boot(fixture());
    t.outcomes
        .send(Outcome::Info("저장했습니다".into()))
        .unwrap();
    t.ui.wait_for("저장했습니다").unwrap();
    assert!(t.ui.shows("✓"));
    t.outcomes
        .send(Outcome::Error("실패했습니다".into()))
        .unwrap();
    t.ui.wait_for("실패했습니다").unwrap();
    assert!(t.ui.shows("!"));
    assert!(!t.ui.shows("저장했습니다"));
}

// ---------- 입력기·Esc ----------

#[test]
fn button_mid_composition_keeps_last_syllable() {
    let mut t = boot(fixture());
    t.open("t:project", "id:np-name");
    t.ui.type_text("id:np-name", "shop").unwrap();
    t.ui.compose("id:np-name", "가").unwrap();
    t.ui.press("label:만들기").unwrap();
    t.ui.wait(Duration::from_millis(300)).unwrap();
    t.ui.settle();
    let sent = t.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::AddProject { name, .. } if name == "shop가")),
        "{sent:?}"
    );
    assert!(!t.modal_open());
}

#[test]
fn escape_closes_when_no_field_has_focus() {
    let mut t = boot(fixture());
    t.open("t:card", "id:nc-title");
    t.ui.press("id:nc-start").unwrap();
    t.ui.press_key("escape").unwrap();
    t.ui.settle();
    assert!(!t.modal_open());
}
