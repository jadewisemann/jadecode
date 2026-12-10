//! 셸: 사이드바(화면 줄·수·프로젝트·새 판·연결), 단축키, 메뉴, 트레이, 창 닫기.
mod common;
use common::*;
use jc_client_core::board::{BoardSnapshot, Card, Instance, Project};
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::view_model as vm;
use nsh_core::desktop::{DesktopCommand, MenuItem};
use nsh_core::geometry::{Size, px};
use nsh_core::platform::{Idiom, Os};
use nsh_core::{Command, EventKind, EventPayload, PayloadValue, ROOT_ID};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

// ---------- Linux 데스크톱으로 띄우기 ----------
//
// 공용 `start`는 헤드리스 기본(iOS)으로 띄워 메뉴·단축키·트레이가 걸리지 않는다.
// 셸 시험은 Linux 데스크톱(mod = Ctrl)으로 띄운다.

static START: Mutex<()> = Mutex::new(());

struct App {
    ui: Headless,
    actions: mpsc::Receiver<Action>,
    outcomes: mpsc::Sender<Outcome>,
    live: std::sync::Arc<jc_client_core::controller::Live>,
    _prefs: tempfile::TempDir,
}

impl App {
    /// 지금까지 보낸 동작을 모두 꺼낸다.
    fn sent(&self) -> Vec<Action> {
        std::thread::sleep(Duration::from_millis(50));
        self.actions.try_iter().collect()
    }
}

fn start(snap: BoardSnapshot) -> App {
    let prefs = tempfile::tempdir().unwrap();
    let _g = START.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", prefs.path());
        std::env::set_var("HOME", prefs.path());
    }
    let (boot, actions, outcomes) = jc_app::Boot::offline(snap);
    let live = boot.live.clone();
    jc_app::install(boot);
    let mut config = EngineConfig::new(nsh_core::element::Root::of::<jc_app::App>());
    config.viewport = Size::new(px(1280.), px(820.));
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    let mut ui = Headless::start(config).expect("헤드리스 엔진");
    ui.wait_for("label:설정").expect("셸이 뜨지 않았다");
    App {
        ui,
        actions,
        outcomes,
        live,
        _prefs: prefs,
    }
}

/// 프로젝트 둘(p1 결제, p2 배포), p1 오케스트레이터가 일하는 중.
fn two_projects() -> BoardSnapshot {
    let mut s = fixture();
    s.projects.push(Project {
        slug: "p2".into(),
        name: "배포".into(),
        cards: 1,
    });
    s.cards.push(Card {
        path: "work/p2/c4".into(),
        id: "c4".into(),
        title: "배포 스크립트 정리".into(),
        project: "p2".into(),
        stage: "대기".into(),
        status: "idle".into(),
        last: None,
    });
    s.instances.push(Instance {
        id: "o-1".into(),
        role: "orchestrator".into(),
        agent: "claude".into(),
        state: "busy".into(),
        bot: "orchestrator".into(),
        card: None,
        project: "p1".into(),
        turns: 1,
    });
    s
}

fn selected(app: &App, label: &str) -> bool {
    app.ui
        .screen()
        .selected(&format!("id:sidebar >> label:{label}"))
        .unwrap_or_else(|e| panic!("{label}: {e}"))
}

fn expanded(app: &App, label: &str) -> bool {
    app.ui
        .screen()
        .accessibility_state(&format!("label:{label}"))
        .unwrap_or_else(|e| panic!("{label}: {e}"))
        .expanded
        == Some(true)
}

fn key(app: &mut App, k: &str) {
    app.ui.press_key(k).unwrap_or_else(|e| panic!("{k}: {e}"));
    app.ui.settle();
}

fn press(app: &mut App, label: &str) {
    app.ui
        .press(&format!("label:{label}"))
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    app.ui.settle();
}

fn loads(sent: &[Action], key: &str) -> bool {
    sent.iter()
        .any(|a| matches!(a, Action::LoadHistory { key: k, .. } if k == key))
}

/// 마지막으로 건 응용 프로그램 메뉴와 트레이 메뉴.
fn last_menus(app: &App) -> (Vec<MenuItem>, Vec<MenuItem>) {
    let mut menu = vec![];
    let mut tray = vec![];
    for (_, c) in app.ui.screen().commands() {
        if let Command::Desktop(d) = c {
            match &**d {
                DesktopCommand::SetMenu(Some(items)) => menu = items.to_vec(),
                DesktopCommand::SetTray(Some(t)) => tray = t.menu.to_vec(),
                _ => {}
            }
        }
    }
    (menu, tray)
}

/// 메뉴에서 글이 `label`인 항목(하위 메뉴까지 찾는다): (id, 체크 여부).
fn find(items: &[MenuItem], label: &str) -> Option<(u32, Option<bool>)> {
    items.iter().find_map(|it| match it {
        MenuItem::Action(a) if a.label == label => Some((a.id, a.checked)),
        MenuItem::Submenu { items, .. } => find(items, label),
        _ => None,
    })
}

fn labels(items: &[MenuItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|it| match it {
            MenuItem::Action(a) => Some(a.label.clone()),
            MenuItem::Submenu { label, .. } => Some(label.clone()),
            MenuItem::Separator => None,
        })
        .collect()
}

/// 플랫폼이 메뉴(응용 프로그램 메뉴·트레이) 항목이 골라졌다고 알린다.
fn choose(app: &mut App, id: u32) {
    app.ui.engine().control().dispatch_event(
        ROOT_ID,
        EventKind::Menu,
        EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(id)))]),
    );
    app.ui.settle();
}

#[test]
fn sidebar_shows_brand_pages_projects_and_status() {
    let mut app = start(two_projects());
    app.ui.settle();
    let scr = app.ui.screen();
    for t in [
        "jadecode",
        "+ 새 일 맡기기",
        "찾기 또는 명령",
        "오케스트레이터",
        "확인 요청",
        "보드",
        "프로젝트",
        "모든 프로젝트",
        "결제",
        "배포",
        "설정",
        // p1 오케스트레이터가 일하는 중.
        "일하는 중",
        // 오프라인 시험 백엔드는 앱 밖의 서버로 친다.
        "연결됨 · 서버",
        // 백엔드 설명("오프라인")은 데스크톱에서는 연결 줄의 풀이 말풍선에만 있다.
    ] {
        assert!(scr.shows(t), "{t} 없음: {:?}", scr.texts());
    }
    // 확인 요청 수(권한 요청 하나 + 질문 하나)와 카드 수.
    let waiting = vm::inbox(&two_projects()).len();
    assert_eq!(waiting, 2);
    assert!(scr.shows(&waiting.to_string()));
    assert!(scr.shows("4"), "카드 수: {:?}", scr.texts());
    // 단축키 힌트(Linux: Ctrl).
    assert!(scr.shows("Ctrl+K"), "{:?}", scr.texts());
    assert!(scr.shows("Ctrl+J"), "{:?}", scr.texts());
    // 기다리는 일이 있으면 확인 요청으로 시작한다.
    assert!(selected(&app, "확인 요청"));
    assert!(!selected(&app, "보드"));
}

#[test]
fn no_projects_hint_and_no_orchestrator_badge() {
    let mut snap = fixture();
    snap.instances.clear();
    let mut app = start(snap);
    app.ui.settle();
    // 프로젝트가 하나면 "모든 프로젝트" 줄이 없다.
    assert!(!app.ui.screen().shows("모든 프로젝트"));
    assert!(!app.ui.screen().shows("일하는 중"));
    let mut app = start(BoardSnapshot::default());
    app.ui.wait_for("아직 프로젝트가 없습니다").unwrap();
}

#[test]
fn nav_rows_move_between_pages() {
    let mut app = start(two_projects());
    app.sent();
    press(&mut app, "보드");
    assert!(selected(&app, "보드"));
    assert!(!selected(&app, "확인 요청"));
    press(&mut app, "설정");
    assert!(selected(&app, "설정"));
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadConnectors)),
        "{sent:?}"
    );
    press(&mut app, "오케스트레이터");
    assert!(selected(&app, "오케스트레이터"));
    assert!(loads(&app.sent(), "orch/p1"));
}

#[test]
fn picking_a_project_shows_its_board() {
    let mut app = start(two_projects());
    app.sent();
    // 확인 요청 화면에서 프로젝트를 고르면 보드로 간다.
    press(&mut app, "배포");
    assert!(selected(&app, "보드"));
    assert!(selected(&app, "배포"));
    assert!(!selected(&app, "결제"));
    assert!(loads(&app.sent(), "orch/p2"));
    // 모든 프로젝트.
    press(&mut app, "모든 프로젝트");
    assert!(selected(&app, "모든 프로젝트"));
    assert!(!selected(&app, "배포"));
    // 오케스트레이터 화면에서는 화면을 옮기지 않고 그 프로젝트와 이야기한다.
    press(&mut app, "오케스트레이터");
    // 오케스트레이터 화면에도 프로젝트 전환 단추가 있으므로 사이드바 것을 누른다.
    app.ui.press("id:sidebar >> label:결제").unwrap();
    app.ui.settle();
    assert!(selected(&app, "오케스트레이터"));
    assert!(selected(&app, "결제"));
    assert!(loads(&app.sent(), "orch/p1"));
}

#[test]
fn sidebar_buttons_open_modals() {
    let mut app = start(two_projects());
    assert!(!expanded(&app, "+ 새 일 맡기기"));
    press(&mut app, "+ 새 일 맡기기");
    assert!(expanded(&app, "+ 새 일 맡기기"));
    key(&mut app, "escape");
    assert!(!expanded(&app, "+ 새 일 맡기기"));
    press(&mut app, "찾기 또는 명령");
    assert!(expanded(&app, "찾기 또는 명령"));
    key(&mut app, "escape");
    press(&mut app, "새 프로젝트");
    assert!(expanded(&app, "새 프로젝트"));
    assert!(!expanded(&app, "찾기 또는 명령"));
}

#[test]
fn global_shortcuts() {
    let mut app = start(two_projects());
    app.sent();
    key(&mut app, "mod+3");
    assert!(selected(&app, "보드"));
    key(&mut app, "mod+2");
    assert!(selected(&app, "확인 요청"));
    key(&mut app, "mod+1");
    assert!(selected(&app, "오케스트레이터"));
    assert!(loads(&app.sent(), "orch/p1"));
    key(&mut app, "mod+,");
    assert!(selected(&app, "설정"));

    // ⌘K·⌘J는 열고 닫는다.
    key(&mut app, "mod+k");
    assert!(expanded(&app, "찾기 또는 명령"));
    key(&mut app, "mod+k");
    assert!(!expanded(&app, "찾기 또는 명령"));
    key(&mut app, "mod+j");
    assert!(expanded(&app, "+ 새 일 맡기기"));
    // 다른 모달로 바꾼다.
    key(&mut app, "mod+k");
    assert!(expanded(&app, "찾기 또는 명령"));
    assert!(!expanded(&app, "+ 새 일 맡기기"));
    key(&mut app, "mod+j");
    key(&mut app, "mod+j");
    assert!(!expanded(&app, "+ 새 일 맡기기"));
    key(&mut app, "mod+shift+n");
    assert!(expanded(&app, "새 프로젝트"));
    key(&mut app, "escape");
    assert!(!expanded(&app, "새 프로젝트"));

    // ⇧⌘W: 기다리는 일만 보기 → 보드.
    key(&mut app, "mod+2");
    key(&mut app, "mod+shift+w");
    assert!(selected(&app, "보드"));

    // ⌘R: 다시 읽고 알린다.
    app.sent();
    key(&mut app, "mod+r");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadAgents)),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadIntake)),
        "{sent:?}"
    );
    app.ui.wait_for("새로 고쳤습니다").unwrap();
}

#[test]
fn inbox_keys_only_on_inbox() {
    let mut app = start(two_projects());
    assert!(selected(&app, "확인 요청"));
    app.sent();
    // 오래 기다린 순: 질문(seq 4), 권한 요청(seq 5). 첫 줄은 질문이라 A는 아무것도 보내지 않고
    // (GPUI처럼) 답 칸에 초점을 준다. Esc로 목록에 돌아온다.
    key(&mut app, "a");
    assert!(
        !app.sent()
            .iter()
            .any(|a| matches!(a, Action::ResolvePermission { .. }))
    );
    key(&mut app, "escape");
    key(&mut app, "j");
    key(&mut app, "a");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 5,
                allow: true
            }
        )),
        "{sent:?}"
    );
    app.ui.wait_for("승인했습니다").unwrap();
    key(&mut app, "down");
    key(&mut app, "d");
    assert!(app.sent().iter().any(|a| matches!(
        a,
        Action::ResolvePermission {
            seq: 5,
            allow: false
        }
    )));
    // K·↑로 첫 줄(질문)에 돌아가면 D는 보내지 않는다.
    key(&mut app, "k");
    key(&mut app, "d");
    assert!(app.sent().is_empty());
    key(&mut app, "j");
    key(&mut app, "up");
    key(&mut app, "a");
    assert!(app.sent().is_empty());

    // 다른 화면에서는 J·A가 확인 요청을 건드리지 않는다.
    key(&mut app, "mod+3");
    key(&mut app, "j");
    key(&mut app, "a");
    assert!(
        !app.sent()
            .iter()
            .any(|a| matches!(a, Action::ResolvePermission { .. }))
    );
}

#[test]
fn update_badge_installs_once() {
    let mut app = start(two_projects());
    assert!(!app.ui.screen().shows("업데이트 설치"));
    app.outcomes
        .send(Outcome::Update {
            latest: Some("v9.9.9".into()),
            manual: false,
        })
        .unwrap();
    app.ui.wait_for("새 판 v9.9.9").unwrap();
    app.sent();
    press(&mut app, "업데이트 설치");
    app.ui.wait_for("설치하는 중…").unwrap();
    press(&mut app, "설치하는 중…");
    let runs = app
        .sent()
        .iter()
        .filter(|a| matches!(a, Action::RunUpdate))
        .count();
    assert_eq!(runs, 1);
}

#[test]
fn connection_row_reconnects_and_opens_folder() {
    let mut app = start(two_projects());
    app.sent();
    press(&mut app, "연결 상태");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::OpenFolder {
                card: None,
                terminal: false
            }
        )),
        "{sent:?}"
    );
    app.live.connected.store(false, Ordering::Relaxed);
    app.live.replace(two_projects());
    app.ui.wait_for("다시 연결하는 중…").unwrap();
    app.live.connected.store(true, Ordering::Relaxed);
    app.live.replace(two_projects());
    app.ui.wait_for("연결됨 · 서버").unwrap();
}

#[test]
fn snapshot_updates_counts() {
    let mut app = start(fixture());
    app.ui.settle();
    assert!(!app.ui.screen().shows("배포"));
    app.live.replace(two_projects());
    app.ui.wait_for("배포").unwrap();
    app.ui.wait_for("모든 프로젝트").unwrap();
}

#[test]
fn application_menu_mirrors_gpui() {
    let mut app = start(two_projects());
    app.ui.settle();
    let (menu, _) = last_menus(&app);
    let top = labels(&menu);
    for t in ["jadecode", "파일", "편집", "보기", "도움말"] {
        assert!(top.iter().any(|x| x == t), "{t}: {top:?}");
    }
    for t in [
        "jadecode 정보",
        "업데이트 확인…",
        "jadecode 종료",
        "새 일 맡기기",
        "오케스트레이터에게 말하기",
        "새 프로젝트",
        "잘라내기",
        "복사",
        "붙여넣기",
        "모두 선택",
        "찾기와 명령",
        "나를 기다리는 일만 보기",
        "새로고침",
        "문제 보고하기…",
        "로그 폴더 열기",
    ] {
        assert!(find(&menu, t).is_some(), "{t} 없음");
    }
    // 메뉴로 고르기.
    let (id, _) = find(&menu, "보드").unwrap();
    choose(&mut app, id);
    assert!(selected(&app, "보드"));
    let (id, _) = find(&menu, "찾기와 명령").unwrap();
    choose(&mut app, id);
    assert!(expanded(&app, "찾기 또는 명령"));
    let (id, checked) = find(&menu, "나를 기다리는 일만 보기").unwrap();
    assert_eq!(checked, Some(false));
    choose(&mut app, id);
    let (menu, _) = last_menus(&app);
    assert_eq!(
        find(&menu, "나를 기다리는 일만 보기").unwrap().1,
        Some(true)
    );
    let (id, _) = find(&menu, "jadecode 정보").unwrap();
    choose(&mut app, id);
    app.ui.wait_for("jadecode").unwrap();
    assert!(
        app.ui
            .screen()
            .texts()
            .iter()
            .any(|t| t.starts_with("jadecode ") && t.contains("오프라인")),
        "{:?}",
        app.ui.screen().texts()
    );
    // 문제 보고는 판과 운영체제를 채운 이슈 주소를 연다.
    let (id, _) = find(&menu, "문제 보고하기…").unwrap();
    choose(&mut app, id);
    let urls = app.ui.screen().opened_urls().to_vec();
    assert!(
        urls.iter().any(|u| u
            .starts_with("https://github.com/jadewisemann/jadecode/issues/new?labels=alpha&body=")),
        "{urls:?}"
    );
}

#[test]
fn tray_counts_waiting_and_reopens_window() {
    let mut app = start(two_projects());
    app.ui.settle();
    let (_, tray) = last_menus(&app);
    assert_eq!(labels(&tray), ["열기", "확인 요청 2건", "종료"]);

    // 창을 닫아도 앱은 끝나지 않는다(트레이에 남는다).
    app.ui.press_window_close("main").unwrap();
    app.ui.settle();
    assert!(!app.ui.quit());
    assert!(app.ui.window_ids().unwrap().is_empty());

    // 트레이 "확인 요청 N건": 창을 다시 열고 확인 요청으로 간다.
    let (_, tray) = last_menus(&app);
    let (id, _) = find(&tray, "확인 요청 2건").unwrap();
    choose(&mut app, id);
    app.ui.wait_for("label:설정").unwrap();
    assert_eq!(app.ui.window_ids().unwrap(), ["main"]);
    assert!(selected(&app, "확인 요청"));

    // 다시 닫고, 다시 실행(Dock·두 번째 실행)으로 연다.
    app.ui.press_window_close("main").unwrap();
    app.ui.settle();
    assert!(app.ui.window_ids().unwrap().is_empty());
    app.ui.reopen().unwrap();
    app.ui.wait_for("label:설정").unwrap();

    // 수가 바뀌면 트레이도 바뀐다.
    let mut snap = two_projects();
    snap.pending_permissions.clear();
    app.live.replace(snap);
    app.ui.settle();
    std::thread::sleep(std::time::Duration::from_millis(50));
    app.ui.settle();
    let (_, tray) = last_menus(&app);
    assert_eq!(labels(&tray), ["열기", "확인 요청 1건", "종료"]);

    // 트레이 "종료"는 앱을 끝낸다.
    let (id, _) = find(&tray, "종료").unwrap();
    choose(&mut app, id);
    assert!(app.ui.quit());
}

/// 지금 화면을 몇 번째로 만들었나(셸이 화면 틀에 `page-<n>`을 붙인다).
fn page_build(app: &App) -> u64 {
    let ids: Vec<u64> = app
        .ui
        .screen()
        .layout_nodes()
        .iter()
        .filter_map(|n| n.test_id.as_deref()?.strip_prefix("page-")?.parse().ok())
        .collect();
    assert_eq!(ids.len(), 1, "화면 틀: {ids:?}");
    ids[0]
}

/// 판이 바뀌어도 화면을 다시 만들지 않는다: 오케스트레이터 화면에 쓰던 글이 남는다.
#[test]
fn snapshot_change_keeps_page_and_draft() {
    let mut app = start(two_projects());
    key(&mut app, "mod+1");
    assert!(selected(&app, "오케스트레이터"));
    let page = page_build(&app);
    // 컴포저가 있으면(채팅 화면이 들어온 뒤) 글을 써 둔다.
    let composer = app.ui.screen().id("id:composer").is_ok();
    if composer {
        app.ui
            .type_text("id:composer", "아직 보내지 않은 글")
            .unwrap();
        app.ui.settle();
    }

    // 새 메시지·카드가 든 판이 온다.
    let mut snap = two_projects();
    snap.head_seq = 9;
    snap.recent.push(ev(
        9,
        "project/p1",
        "msg.reply",
        serde_json::json!({"text": "새 소식입니다.", "actor": {"bot": "orchestrator"}}),
    ));
    snap.cards.push(Card {
        path: "work/p1/c5".into(),
        id: "c5".into(),
        title: "새 카드".into(),
        project: "p1".into(),
        stage: "대기".into(),
        status: "idle".into(),
        last: None,
    });
    app.live.replace(snap);
    // 사이드바의 카드 수가 바뀌었다(판을 받았다).
    app.ui.wait_for("5").unwrap();
    app.ui.settle();
    assert_eq!(
        page_build(&app),
        page,
        "판이 바뀌었다고 화면을 다시 만들었다"
    );
    if composer {
        assert!(app.ui.screen().id("text:아직 보내지 않은 글").is_ok());
    }

    // 화면을 옮기면 새로 만든다.
    key(&mut app, "mod+3");
    assert!(page_build(&app) > page);
    // 판이 비면 첫 화면이 된다.
    app.live.replace(BoardSnapshot::default());
    app.ui.wait_for("아직 프로젝트가 없습니다").unwrap();
}
