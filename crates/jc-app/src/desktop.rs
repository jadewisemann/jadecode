//! 데스크톱 접착: 메뉴, 단축키, 트레이 상주, 알림. 휴대폰에서는 알림만 쓴다. GPUI `mod.rs` `run`.
//!
//! - 메뉴: jadecode/파일/편집/보기/도움말(GPUI와 같은 항목). 편집의 잘라내기·복사·붙여넣기·모두 선택과
//!   종료는 OS 역할이라 플랫폼이 한다. macOS에서는 메뉴 막대, Linux는 아직 메뉴 막대를 보이지 않는다.
//! - 단축키: 앱 전체(`KeyScope::App`)에 건다. `mod`는 macOS에서 ⌘, Linux에서 Ctrl이다.
//!   메뉴 항목에도 같은 단축키를 적지만(메뉴에 보인다) 앱 단축키가 먼저 받으므로 두 번 돌지 않는다.
//! - 트레이: 창을 닫아도 앱(과 앱 안의 로컬 백엔드)은 돈다. 트레이 메뉴(열기, 확인 요청 N건, 종료)로
//!   창을 다시 열거나 끝낸다. 다시 실행(Dock 누름, 두 번째 실행)도 창을 다시 연다.

use crate::state::{AppState, Modal, Nav};
use nsh_core::desktop::{MenuRole, QuitMode, WindowAttributes};
use nsh_core::element::desktop::{
    MenuItem, WindowRef, current_window, on_reopen, quit, set_application_menu, set_quit_mode,
    set_tray, tray,
};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use std::cell::{Cell, RefCell};

/// 창 최소 크기(GPUI `window_min_size`).
pub const MIN_W: f32 = 960.;
pub const MIN_H: f32 = 600.;

/// 주 창이 열려 있는가(루트가 내려 준다). 닫으면 false, 트레이·다시 실행이 true로 되돌린다.
#[derive(Clone, Copy)]
struct Shown(Signal<bool>);

thread_local! {
    /// 열린 주 창(이미 열려 있을 때 앞으로 가져오는 데 쓴다).
    static WINDOW: RefCell<Option<WindowRef>> = const { RefCell::new(None) };
    /// 창을 닫아도 돈다는 알림을 이번 실행에서 이미 보였는가.
    static TOLD_TRAY: Cell<bool> = const { Cell::new(false) };
}

/// 루트에서 한 번 부른다: 메뉴·단축키·트레이를 건다.
pub fn install(s: AppState) {
    let shown = signal(true);
    provide_context(Shown(shown));
    if !is_desktop() {
        return;
    }
    // 마지막 창이 닫혀도 끝내지 않는다(트레이에 남는다). 끝내기는 메뉴·트레이·Ctrl+Q.
    set_quit_mode(QuitMode::Explicit);
    on_reopen(move || show_window(shown));
    global_keys(s);
    inbox_keys(s);
    escape_key(s);
    crate::insight::nav_keys(s);
    effect(move || set_application_menu(app_menu(s)));
    install_tray(s, shown);
    ask_notifications(s);
}

/// 알림을 켜 둔 사용자에게 한 번 묻는다. macOS는 허락 없이는 알림을 보이지 않는다
/// (Linux는 처음부터 허락된 것으로 답한다). 거절했으면 다시 묻지 않는다(시스템 설정에서만 바뀐다).
fn ask_notifications(s: AppState) {
    if !(s.notify_inbox.get_untracked() || s.notify_done.get_untracked()) {
        return;
    }
    spawn(async move {
        use nsh_core::notifications::NotificationPermission as P;
        if notification_permission().await == P::Default {
            let _ = request_notification_permission().await;
        }
    });
}

/// 주 창이 열려 있는가(lib.rs의 `window().open(..)`에 쓴다).
pub fn shown() -> Signal<bool> {
    use_context::<Shown>()
        .map(|x| x.0)
        .expect("desktop::install이 먼저 불려야 한다")
}

/// 주 창의 내용 안에서 부른다: 창 핸들을 기억해 두었다가 트레이 "열기"가 앞으로 가져온다.
pub fn bind_window() {
    let w = current_window();
    WINDOW.with(|x| *x.borrow_mut() = Some(w));
    cleanup(|| WINDOW.with(|x| *x.borrow_mut() = None));
}

/// 바라는 첫 창 크기(GPUI와 같다).
pub const DEFAULT_W: f32 = 1280.;
pub const DEFAULT_H: f32 = 820.;

/// 첫 창 크기: 기본 크기를 주 화면의 쓸 수 있는 영역(메뉴 막대·Dock·작업 표시줄 뺀 곳)의
/// 90% 안으로 줄이되 최소 크기보다 작게는 하지 않는다. 화면을 모르면 기본 크기.
pub fn initial_size() -> Size<Points> {
    let area = untracked(nsh_core::element::desktop::displays)
        .into_iter()
        .find(|d| d.primary)
        .map(|d| {
            (
                d.visible_bounds.size.width.0,
                d.visible_bounds.size.height.0,
            )
        });
    let (w, h) = fit(area);
    size(px(w), px(h))
}

fn fit(area: Option<(f32, f32)>) -> (f32, f32) {
    let Some((aw, ah)) = area.filter(|(w, h)| *w > 0. && *h > 0.) else {
        return (DEFAULT_W, DEFAULT_H);
    };
    (
        DEFAULT_W.min(aw * 0.9).max(MIN_W),
        DEFAULT_H.min(ah * 0.9).max(MIN_H),
    )
}

/// 주 창의 속성: 최소 크기.
pub fn window_attributes() -> WindowAttributes {
    let mut a = WindowAttributes::default();
    a.min_size = Some(Some(size(px(MIN_W), px(MIN_H))));
    a
}

/// 사용자가 창을 닫았다: 앱은 트레이에 남는다. 처음 한 번은 알려 준다.
pub fn on_window_closed(shown: Signal<bool>) {
    shown.set(false);
    if !TOLD_TRAY.with(|t| t.replace(true)) {
        notify(
            "jadecode는 계속 돕니다",
            "창을 닫아도 확인 요청을 알려 드립니다. 트레이에서 다시 열거나 끝낼 수 있습니다.",
        );
    }
}

/// 주 창을 연다(열려 있으면 앞으로 가져온다).
fn show_window(shown: Signal<bool>) {
    if shown.get_untracked() {
        WINDOW.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                w.show();
                w.focus();
            }
        });
    } else {
        shown.set(true);
    }
}

// ---------- 단축키 ----------

fn app_key(keystroke: &str, f: impl Fn() + 'static) {
    on_key_with(
        keystroke,
        KeyOptions {
            scope: KeyScope::App,
            ..KeyOptions::default()
        },
        move |_| f(),
    );
}

/// 입력칸에 포커스가 없을 때만 받는 키(확인 요청의 J/K/A/D).
fn browse_key(keystroke: &str, f: impl Fn() + 'static) {
    on_key_with(
        keystroke,
        KeyOptions {
            scope: KeyScope::App,
            when: When::NotEditing,
            ..KeyOptions::default()
        },
        move |_| f(),
    );
}

/// 어디서나 받는 단축키(GPUI `bind_keys`의 secondary-*).
fn global_keys(s: AppState) {
    app_key("mod+n", move || s.open_modal(Modal::NewCard));
    app_key("mod+shift+n", move || s.open_modal(Modal::NewProject));
    app_key("mod+1", move || s.go(Nav::Orchestrator));
    app_key("mod+2", move || s.go(Nav::Inbox));
    app_key("mod+3", move || s.go(Nav::Board));
    app_key("mod+,", move || s.go(Nav::Settings));
    // 워크트리형 배치에서는 Orca처럼 카드로 건너뛴다(사이드바 거르기 칸). 빠른 입력은 + 단추로 연다.
    app_key("mod+j", move || {
        if crate::appearance::layout_untracked() == jc_client_core::look::Layout::Worktree
            && s.modal.get_untracked().is_none()
        {
            s.request_jump();
        } else {
            s.toggle_modal(Modal::QuickAsk);
        }
    });
    app_key("mod+k", move || s.toggle_modal(Modal::Palette));
    app_key("mod+shift+w", move || s.toggle_waiting());
    app_key("mod+r", move || s.refresh());
    app_key("mod+l", move || s.focus_composer_here());
    // mod+q(종료)는 nsh가 모든 플랫폼에서 직접 받는다(묶으려 하면 패닉한다).
}

/// 확인 요청 화면에서만: J/↓ 다음, K/↑ 앞, A 승인, D 거절. 입력칸에 쓰는 중이면 받지 않는다.
fn inbox_keys(s: AppState) {
    effect(move || {
        if s.nav.get() != Nav::Inbox {
            return;
        }
        browse_key("j", move || s.inbox_move(1));
        browse_key("down", move || s.inbox_move(1));
        browse_key("k", move || s.inbox_move(-1));
        browse_key("up", move || s.inbox_move(-1));
        browse_key("a", move || s.resolve_selected(true));
        browse_key("d", move || s.resolve_selected(false));
    });
}

/// Esc: 모달 → 오른쪽 칸 순서로 닫는다. 닫을 것이 있을 때만 키를 잡는다(아니면 입력칸 등이 받는다).
/// 모달은 입력칸에 쓰는 중에도 닫지만, 오른쪽 칸은 입력칸 밖에서만 닫는다(카드에 쓰던 답이
/// Esc 한 번에 칸째 사라지지 않게. GPUI에서도 Esc는 먼저 입력칸을 벗어났다).
fn escape_key(s: AppState) {
    let open = computed(move || {
        if s.modal.get().is_some() {
            Some(When::Always)
        } else if s.side.with(|x| *x != crate::state::Side::None) {
            Some(When::NotEditing)
        } else {
            None
        }
    });
    effect(move || {
        let Some(when) = open.get() else {
            return;
        };
        on_key_with(
            "escape",
            KeyOptions {
                scope: KeyScope::App,
                when,
                ..KeyOptions::default()
            },
            move |_| s.escape(),
        );
    });
}

// ---------- 메뉴 ----------

/// 응용 프로그램 메뉴(GPUI `set_menus`와 같은 항목).
fn app_menu(s: AppState) -> Vec<MenuItem> {
    let mac = os() == nsh_core::platform::Os::MacOs;
    let mut app = vec![
        MenuItem::new("jadecode 정보").on_select(move || s.about()),
        MenuItem::new("업데이트 확인…").on_select(move || s.check_update()),
        MenuItem::separator(),
    ];
    if mac {
        // macOS 앱 메뉴의 표준 항목(이것이 있어야 첫 메뉴가 앱 메뉴가 된다).
        app.extend([
            MenuItem::role(MenuRole::Hide),
            MenuItem::role(MenuRole::HideOthers),
            MenuItem::role(MenuRole::ShowAll),
            MenuItem::separator(),
        ]);
    }
    app.push(MenuItem::role(MenuRole::Quit).label("jadecode 종료"));
    let waiting = s.only_waiting.get();
    vec![
        MenuItem::submenu("jadecode", app),
        MenuItem::submenu(
            "파일",
            [
                MenuItem::new("새 일 맡기기")
                    .shortcut("mod+n")
                    .on_select(move || s.open_modal(Modal::NewCard)),
                MenuItem::new("오케스트레이터에게 말하기")
                    .shortcut("mod+j")
                    .on_select(move || s.open_modal(Modal::QuickAsk)),
                MenuItem::new("새 프로젝트")
                    .shortcut("mod+shift+n")
                    .on_select(move || s.open_modal(Modal::NewProject)),
            ],
        ),
        MenuItem::submenu(
            "편집",
            [
                MenuItem::role(MenuRole::Cut).label("잘라내기"),
                MenuItem::role(MenuRole::Copy).label("복사"),
                MenuItem::role(MenuRole::Paste).label("붙여넣기"),
                MenuItem::role(MenuRole::SelectAll).label("모두 선택"),
            ],
        ),
        MenuItem::submenu(
            "보기",
            [
                MenuItem::new("오케스트레이터")
                    .shortcut("mod+1")
                    .on_select(move || s.go(Nav::Orchestrator)),
                MenuItem::new("확인 요청")
                    .shortcut("mod+2")
                    .on_select(move || s.go(Nav::Inbox)),
                MenuItem::new("보드")
                    .shortcut("mod+3")
                    .on_select(move || s.go(Nav::Board)),
                MenuItem::new("찾기와 명령")
                    .shortcut("mod+k")
                    .on_select(move || s.toggle_modal(Modal::Palette)),
                MenuItem::new("나를 기다리는 일만 보기")
                    .shortcut("mod+shift+w")
                    .checked(waiting)
                    .on_select(move || s.toggle_waiting()),
                MenuItem::separator(),
                MenuItem::new("설정")
                    .shortcut("mod+,")
                    .on_select(move || s.go(Nav::Settings)),
                MenuItem::new("새로고침")
                    .shortcut("mod+r")
                    .on_select(move || s.refresh()),
            ],
        ),
        MenuItem::submenu(
            "도움말",
            [
                MenuItem::new("문제 보고하기…").on_select(report_issue),
                MenuItem::new("로그 폴더 열기").on_select(open_logs),
            ],
        ),
    ]
}

/// 문제 보고 주소를 브라우저로 연다.
pub fn report_issue() {
    drop(open_url(issue_url()));
}

/// 로그 폴더를 파일 관리자로 연다.
pub fn open_logs() {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        let dir = jc_client::logging::log_dir();
        let _ = std::fs::create_dir_all(&dir);
        drop(open_path(dir));
    }
}

/// 문제 보고 주소. 판·운영체제를 미리 채운다(개인 정보는 넣지 않는다).
pub fn issue_url() -> String {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    let log = jc_client::logging::log_path().display().to_string();
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let log = String::from("(없음)");
    let body = format!(
        "**무엇을 하다가**\n\n**무슨 일이 있었나**\n\n**기대한 것**\n\n---\n판: {}\n운영체제: {} {}\n로그: {}",
        jc_proto::version::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        log
    );
    let enc: String = body
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://github.com/jadewisemann/jadecode/issues/new?labels=alpha&body={enc}")
}

// ---------- 트레이 ----------

/// 트레이 아이콘(단색 틀: macOS는 메뉴 막대 글자색, Linux는 밝기에 맞춰 칠한다).
const TRAY_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="1.3" y="1.3" width="13.4" height="13.4" rx="3.6" fill="none" stroke="#000" stroke-width="1.6"/><circle cx="9.6" cy="4.7" r="1.1" fill="#000"/><path d="M9.6 7.2v3.9c0 1.3-.7 2-1.9 2-.6 0-1.1-.1-1.5-.4" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round"/></svg>"##;

/// 트레이 메뉴: 열기, 확인 요청 N건(창을 열고 확인 요청으로), 종료. 수가 바뀔 때만 다시 건다.
fn install_tray(s: AppState, shown: Signal<bool>) {
    let waiting = computed(move || s.waiting_count());
    effect(move || {
        let n = waiting.get();
        set_tray(
            tray()
                .icon(nsh_core::element::ImageSrc::svg_markup(TRAY_SVG))
                .tooltip(if n > 0 {
                    format!("jadecode · 확인 요청 {n}건")
                } else {
                    "jadecode".to_string()
                })
                .menu([
                    MenuItem::new("열기").on_select(move || show_window(shown)),
                    MenuItem::new(format!("확인 요청 {n}건")).on_select(move || {
                        show_window(shown);
                        s.go(Nav::Inbox);
                    }),
                    MenuItem::separator(),
                    MenuItem::new("종료").on_select(quit),
                ]),
        );
    });
}

// ---------- 알림 ----------

/// 시스템 알림. 실패해도 조용히 넘어간다.
/// macOS에서 시스템이 알림을 받지 않으면(허락하지 않음, `.app` 밖에서 돌아 번들 id가 없음)
/// `osascript`의 `display notification`으로 보인다(GPUI 클라이언트가 쓰던 길: 허락이 필요 없다).
pub fn notify(title: &str, body: &str) {
    let id = format!("jc-{}", crate::state::now_ms());
    let shown = show_notification(nsh_core::notifications::Notification::new(id, title, body));
    #[cfg(target_os = "macos")]
    {
        let (title, body) = (title.to_string(), body.to_string());
        spawn(async move {
            if !shown.await {
                osascript_notify(title, body);
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    drop(shown);
}

#[cfg(target_os = "macos")]
fn osascript_notify(title: String, body: String) {
    std::thread::spawn(move || {
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            applescript_escape(&body),
            applescript_escape(&title)
        );
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output();
    });
}

/// AppleScript 문자열 안에 넣을 수 있게 `\`와 `"`를 막는다.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

// ---------- 실행 ----------

/// 데스크톱 창을 띄우고 끝날 때까지 돈다(`install` 뒤에 부른다).
/// 같은 앱을 다시 실행하면 새 창 대신 떠 있는 앱의 창을 연다(`single_instance`).
#[cfg(target_os = "linux")]
pub fn run() -> anyhow::Result<()> {
    use nsh_platform_linux::{AppOptions, AppSource, Appearance, Root, run_app};
    let options = AppOptions {
        app_id: "dev.jadewisemann.jadecode".into(),
        title: "jadecode".into(),
        size: (1280, 820),
        appearance: Appearance::Dark,
        single_instance: true,
        ..AppOptions::default()
    };
    let _ = run_app(AppSource::Rust(Root::of::<crate::App>()), options);
    Ok(())
}

/// 휴대폰 루트(`mobile::root`)를 휴대폰 크기 창(390x844)에 띄운다(`jadecode-app --phone`).
/// 짝짓기·좁은 화면 셸을 데스크톱에서 그대로 확인하는 개발용이다. 짝 정보는 앱 데이터 폴더에 둔다.
#[cfg(target_os = "linux")]
pub fn run_phone() -> anyhow::Result<()> {
    use nsh_platform_linux::{AppOptions, AppSource, Appearance, run_app};
    let options = AppOptions {
        app_id: "dev.jadewisemann.jadecode.phone".into(),
        title: "jadecode (휴대폰)".into(),
        size: (390, 844),
        appearance: Appearance::Dark,
        ..AppOptions::default()
    };
    let _ = run_app(AppSource::Rust(crate::mobile::root()), options);
    Ok(())
}

/// 데스크톱 창을 띄우고 끝날 때까지 돈다(`install` 뒤에 부른다).
/// 창을 닫아도 엔진을 남긴다(`keep_alive_on_close`): Dock·메뉴 막대 아이콘으로 다시 연다.
/// (이 환경에서 macOS는 빌드해 보지 못했다: nsh-platform-macos 0.9.0 소스에 맞춰 썼다.)
#[cfg(target_os = "macos")]
pub fn run() -> anyhow::Result<()> {
    use nsh_platform_macos::{AppOptions, AppSource, Appearance, Root, run_app};
    let options = AppOptions {
        app_id: "dev.jadewisemann.jadecode".into(),
        title: "jadecode".into(),
        size: (1280, 820),
        appearance: Appearance::Dark,
        keep_alive_on_close: true,
        ..AppOptions::default()
    };
    let _ = run_app(AppSource::Rust(Root::of::<crate::App>()), options);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_applescript_strings() {
        assert_eq!(applescript_escape(r#"a "b" \c"#), r#"a \"b\" \\c"#);
    }

    #[test]
    fn first_window_fits_small_screens() {
        assert_eq!(fit(None), (DEFAULT_W, DEFAULT_H));
        assert_eq!(fit(Some((2560., 1415.))), (DEFAULT_W, DEFAULT_H));
        // 13인치 노트북(1280x800, 메뉴 막대·Dock 뺀 영역).
        assert_eq!(fit(Some((1280., 775.))), (1152., 697.5));
        // 아주 작은 화면이라도 최소 크기는 지킨다.
        assert_eq!(fit(Some((800., 500.))), (MIN_W, MIN_H));
    }
}
