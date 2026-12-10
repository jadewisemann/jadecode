//! 외형 설정: 테마를 바꾸면 셸이 새 색으로 다시 그려지고 보던 화면·쓰던 글이 남는다.
//! 글자 크기·촘촘함·모서리·강조색도 곧장 적용되고 설정 파일에 남는다. 명령 팔레트로 테마를 돌린다.
mod common;
use common::*;
use jc_client_core::look::{Accent, Corners, Density, Look, TextSize, Theme};
use jc_client_core::prefs;
use nsh_core::Checked;
use std::sync::{Mutex, MutexGuard};

/// 설정 파일 위치를 환경 변수로 정하므로, 이 파일의 시험은 하나씩 돈다.
static ONE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn checked(app: &App, sel: &str) -> bool {
    app.ui.screen().accessibility_state(sel).unwrap().checked == Some(Checked::True)
}

fn bg(app: &App, sel: &str) -> Option<u32> {
    app.ui
        .screen()
        .view_style(sel)
        .unwrap()
        .and_then(|s| s.background_color)
}

/// 설정 · 외형 탭을 연다.
fn open_appearance(app: &mut App) {
    press(app, "label:설정");
    app.ui.wait_for("id:settings-tab-appearance").unwrap();
    press(app, "id:settings-tab-appearance");
    app.ui.wait_for("id:appear-theme-light").unwrap();
}

#[test]
fn theme_switch_rebuilds_shell_and_keeps_state() {
    let _g = lock();
    let mut app = start(fixture());
    // 오케스트레이터 화면에 글을 써 둔다.
    app.ui.press_key("mod+1").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:composer").unwrap();
    app.ui.type_text("id:composer", "쓰다 만 글").unwrap();
    app.ui.settle();

    open_appearance(&mut app);
    assert!(app.ui.screen().matches("id:shell-jade").unwrap());
    assert!(checked(&app, "id:appear-theme-jade"));
    assert!(!checked(&app, "id:appear-theme-light"));
    let dark_sidebar = bg(&app, "id:sidebar");

    press(&mut app, "id:appear-theme-light");
    // 셸이 새 테마로 다시 그려졌다.
    app.ui.wait_for("id:shell-light").unwrap();
    assert!(!app.ui.screen().matches("id:shell-jade").unwrap());
    assert_ne!(
        bg(&app, "id:sidebar"),
        dark_sidebar,
        "사이드바 색이 그대로다"
    );
    // 외형 탭이 그대로 열려 있고 고른 테마가 표시된다.
    assert!(
        app.ui
            .screen()
            .selected("id:settings-tab-appearance")
            .unwrap()
    );
    assert!(checked(&app, "id:appear-theme-light"));
    assert!(!checked(&app, "id:appear-theme-jade"));
    assert_eq!(prefs::load_look().theme, Theme::Light);

    // 오케스트레이터로 돌아가면 쓰던 글이 남아 있다.
    app.ui.press_key("mod+1").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:composer").unwrap();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("쓰다 만 글")
    );

    // 기본으로 되돌리면 처음 색으로 돌아온다.
    open_appearance(&mut app);
    press(&mut app, "id:appear-reset");
    app.ui.wait_for("id:shell-jade").unwrap();
    assert_eq!(bg(&app, "id:sidebar"), dark_sidebar);
    assert_eq!(prefs::load_look(), Look::default());
}

#[test]
fn sizes_and_accent_apply_and_persist() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    let head = |app: &App| {
        app.ui
            .screen()
            .span_style("text:빠른 묶음")
            .unwrap()
            .font_size
            .0
    };
    let reset_h = |app: &App| {
        app.ui
            .screen()
            .layout("id:appear-reset")
            .unwrap()
            .unwrap()
            .bounds
            .size
            .height
            .0
    };
    let (size0, h0) = (head(&app), reset_h(&app));
    assert!(app.ui.screen().selected("id:appear-text-normal").unwrap());

    press(&mut app, "id:appear-text-large");
    app.ui.wait_for("text:빠른 묶음").unwrap();
    assert!(head(&app) > size0, "글이 커지지 않았다");
    assert!(app.ui.screen().selected("id:appear-text-large").unwrap());

    press(&mut app, "id:appear-density-compact");
    assert!(reset_h(&app) < h0, "단추가 낮아지지 않았다");

    press(&mut app, "id:appear-corners-square");
    let accent_before = bg(&app, "id:appear-preset-default");
    press(&mut app, "id:appear-accent-blue");
    assert!(checked(&app, "id:appear-accent-blue"));
    // 면 색은 강조색과 상관없다.
    assert_eq!(bg(&app, "id:appear-preset-default"), accent_before);

    assert_eq!(
        prefs::load_look(),
        Look {
            theme: Theme::Jade,
            accent: Accent::Blue,
            density: Density::Compact,
            text: TextSize::Large,
            corners: Corners::Square,
        }
    );

    // 빠른 묶음 "Orca 풍"은 여러 값을 한 번에 바꾼다.
    press(&mut app, "id:appear-preset-orca");
    app.ui.wait_for("id:shell-midnight").unwrap();
    assert!(checked(&app, "id:appear-preset-orca"));
    let l = prefs::load_look();
    assert_eq!(
        (l.theme, l.density, l.corners),
        (Theme::Midnight, Density::Compact, Corners::Square)
    );
}

#[test]
fn palette_command_cycles_theme() {
    let _g = lock();
    let mut app = start(fixture());
    app.ui.press_key("mod+k").unwrap();
    app.ui.wait_for("id:palette-input").unwrap();
    app.ui.type_text("id:palette-input", "테마 바꾸기").unwrap();
    app.ui.wait_for("제이드 → 미드나이트").unwrap();
    app.ui.submit("id:palette-input").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:shell-midnight").unwrap();
    app.ui.wait_for("테마: 미드나이트").unwrap();
    assert_eq!(prefs::load_look().theme, Theme::Midnight);

    // "설정 · 외형"으로 외형 탭을 바로 연다.
    app.ui.press_key("mod+k").unwrap();
    app.ui.wait_for("id:palette-input").unwrap();
    app.ui.type_text("id:palette-input", "외형").unwrap();
    app.ui.wait_for("설정 · 외형").unwrap();
    app.ui.submit("id:palette-input").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:appear-theme-midnight").unwrap();
    assert!(checked(&app, "id:appear-theme-midnight"));
}

/// 휴대폰 폭에서도 같은 외형 탭이 있고, 바꾸면 휴대폰 셸(위 막대·아래 탭)이 새 테마로 다시 그려진다.
#[test]
fn phone_shell_follows_theme() {
    use nsh_core::geometry::{Size, px};
    let _g = lock();
    let mut app = start(fixture());
    app.ui.set_viewport(Size::new(px(390.), px(844.))).unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    let top = bg(&app, "id:top-bar");
    press(&mut app, "id:tabs >> label:설정");
    app.ui.wait_for("id:settings-tab-appearance").unwrap();
    press(&mut app, "id:settings-tab-appearance");
    app.ui.wait_for("id:appear-theme-paper").unwrap();
    press(&mut app, "id:appear-theme-paper");
    app.ui.wait_for("id:shell-paper").unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    assert_ne!(bg(&app, "id:top-bar"), top, "위 막대 색이 그대로다");
    assert!(checked(&app, "id:appear-theme-paper"));
}
