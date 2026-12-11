//! 외형 설정: 테마를 바꾸면 셸이 새 색으로 다시 그려지고 보던 화면·쓰던 글이 남는다.
//! 글자 크기·촘촘함·모서리·강조색·글꼴·줄 간격·움직임도 곧장 적용되고 설정 파일에 남는다.
//! 명령 팔레트로 테마를 돌린다. 휴대폰 폭에서도 외형 탭이 세로로 쌓여 쓸 수 있다.
mod common;
use common::*;
use jc_client_core::look::{
    Accent, Corners, Density, FontName, Leading, Look, MonoFont, MotionPref, PRESETS, TEXT_MIN,
    TextSize, Theme, UiFont,
};
use jc_client_core::prefs;
use jc_client_core::theme::MONO_FAMILY;
use nsh_core::Checked;
use nsh_core::geometry::px;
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
            .span_style("text:프리셋")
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
    app.ui.wait_for("text:프리셋").unwrap();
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
            text_pct: TextSize::Large.pct(),
            corners: Corners::Square,
            ..Look::default()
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

/// 미리보기의 코드 줄(코드 글꼴·코드 글자 크기를 본다).
const CODE_LINE: &str = "+ btn.on(\"pointerup\", login); // 한글";

/// 글의 글꼴 목록(`None`: 시스템 글꼴).
fn family(app: &App, sel: &str) -> Option<String> {
    app.ui
        .screen()
        .span_style(sel)
        .unwrap()
        .font_family
        .map(|f| f.name().to_string())
}

fn font_size(app: &App, sel: &str) -> f32 {
    app.ui.screen().span_style(sel).unwrap().font_size.0
}

/// 기본 외형의 외형 탭: 미리보기가 맨 위에 있고, 시스템 글꼴·기본 코드 글꼴로 그려진다.
#[test]
fn preview_shows_default_look() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    for id in [
        "appear-preview",
        "appear-presets",
        "appear-fonts",
        "appear-sizes",
        "appear-font-system",
        "appear-mono-default",
        "appear-text-value",
        "appear-code-value",
        "appear-leading-normal",
        "appear-motion-system",
        "layout-classic",
    ] {
        assert!(
            app.ui.screen().matches(&format!("id:{id}")).unwrap(),
            "{id}"
        );
    }
    // 미리보기가 구역들보다 위에 있다.
    let top = |app: &App, sel: &str| {
        app.ui
            .screen()
            .layout(sel)
            .unwrap()
            .unwrap()
            .bounds
            .origin
            .y
            .0
    };
    assert!(top(&app, "id:appear-preview") < top(&app, "id:appear-presets"));
    assert!(top(&app, "id:appear-presets") < top(&app, "id:appear-fonts"));
    assert!(top(&app, "id:appear-fonts") < top(&app, "id:appear-sizes"));
    // 기본은 글꼴을 정하지 않고(시스템 글꼴), 코드 줄은 예전 고정폭 목록 그대로다.
    assert_eq!(family(&app, "text:프리셋"), None);
    assert_eq!(
        family(&app, &format!("text:{CODE_LINE}")).as_deref(),
        Some(MONO_FAMILY)
    );
    assert_eq!(font_size(&app, &format!("text:{CODE_LINE}")), 12.);
    assert_eq!(
        app.ui
            .screen()
            .span_style("text:프리셋")
            .unwrap()
            .line_height_multiple,
        0.
    );
    assert!(checked(&app, "id:appear-font-system"));
    assert!(checked(&app, "id:appear-mono-default"));
    assert!(app.ui.screen().shows("100%"));
    // 앱에 든 글꼴과 기본값에는 "설치되지 않았을 수 있음"을 달지 않는다.
    for id in [
        "font-system",
        "font-pretendard",
        "mono-default",
        "mono-jetbrains-mono",
    ] {
        assert!(
            !app.ui
                .screen()
                .matches(&format!("id:appear-{id}-missing"))
                .unwrap(),
            "{id}"
        );
    }
}

#[test]
fn fine_text_and_code_sizes_step_and_persist() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    let size0 = font_size(&app, "text:프리셋");
    let code0 = font_size(&app, &format!("text:{CODE_LINE}"));
    let branch0 = font_size(&app, "text:jc/safari-login");

    press(&mut app, "id:appear-text-inc");
    app.ui.wait_for("text:105%").unwrap();
    assert_eq!(prefs::load_look().text_pct, 105);
    assert!(font_size(&app, "text:프리셋") > size0);
    // 이름 붙은 단계 사이 값이면 묶음 단추는 아무것도 고르지 않는다.
    for t in ["small", "normal", "large"] {
        assert!(
            !app.ui
                .screen()
                .selected(&format!("id:appear-text-{t}"))
                .unwrap(),
            "{t}"
        );
    }
    // 작게는 90%. 줄이기를 여러 번 눌러도 85%에서 멈춘다.
    press(&mut app, "id:appear-text-small");
    app.ui.wait_for("text:90%").unwrap();
    assert!(app.ui.screen().selected("id:appear-text-small").unwrap());
    press(&mut app, "id:appear-text-dec");
    assert_eq!(prefs::load_look().text_pct, TEXT_MIN);
    assert!(!app.ui.screen().enabled("id:appear-text-dec").unwrap());
    assert!(app.ui.screen().enabled("id:appear-text-inc").unwrap());
    press(&mut app, "id:appear-text-normal");
    assert_eq!(prefs::load_look().text_pct, 100);
    assert_eq!(font_size(&app, "text:프리셋"), size0);

    // 코드 글자 크기는 고정폭 글만 바꾼다.
    press(&mut app, "id:appear-code-inc");
    press(&mut app, "id:appear-code-inc");
    app.ui.wait_for("text:110%").unwrap();
    assert_eq!(prefs::load_look().code_pct, 110);
    assert!(font_size(&app, &format!("text:{CODE_LINE}")) > code0);
    assert_eq!(font_size(&app, "text:프리셋"), size0);
    // 화면 글 옆의 짧은 이름표(브랜치)는 고정폭이어도 코드 글자 크기를 따르지 않는다.
    assert_eq!(font_size(&app, "text:jc/safari-login"), branch0);
}

#[test]
fn fonts_apply_to_the_shell_and_persist() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);

    press(&mut app, "id:appear-font-noto-sans-kr");
    app.ui.wait_for("id:appear-font-noto-sans-kr").unwrap();
    assert!(checked(&app, "id:appear-font-noto-sans-kr"));
    let want = UiFont::NotoSansKr.family();
    // 셸 바깥 틀에 건 글꼴을 모든 글이 물려받는다(구역 제목, 사이드바).
    assert_eq!(family(&app, "text:프리셋"), want);
    assert_eq!(family(&app, "id:sidebar >> text:설정"), want);
    assert_eq!(prefs::load_look().font, UiFont::NotoSansKr);
    // 앱에 없는 글꼴은 설치되지 않았을 수 있다고 알린다(시험 엔진은 글꼴마다 폭이 같다).
    assert!(
        app.ui
            .screen()
            .matches("id:appear-font-nanum-gothic-missing")
            .unwrap()
    );

    // 앱에 든 Pretendard.
    press(&mut app, "id:appear-font-pretendard");
    assert_eq!(family(&app, "text:프리셋"), UiFont::Pretendard.family());
    // 시스템 기본 타일의 견본은 셸에 건 Pretendard를 물려받지 않는다.
    assert_eq!(
        family(&app, "id:appear-font-system >> text:가나다 Aa 123").as_deref(),
        Some("system-ui")
    );
    assert!(
        !app.ui
            .screen()
            .matches("id:appear-font-pretendard-missing")
            .unwrap()
    );

    // 코드 글꼴은 고정폭 글에만 걸린다.
    press(&mut app, "id:appear-mono-d2coding");
    assert!(checked(&app, "id:appear-mono-d2coding"));
    assert_eq!(
        family(&app, &format!("text:{CODE_LINE}")),
        Some(MonoFont::D2Coding.family().into_owned())
    );
    assert_eq!(family(&app, "text:프리셋"), UiFont::Pretendard.family());
    let l = prefs::load_look();
    assert_eq!((l.font, l.mono), (UiFont::Pretendard, MonoFont::D2Coding));

    // 시스템 기본으로 돌리면 글꼴을 정하지 않는다.
    press(&mut app, "id:appear-font-system");
    assert_eq!(family(&app, "text:프리셋"), None);
}

#[test]
fn custom_font_names_are_entered_and_kept() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    press(&mut app, "id:appear-font-custom");
    app.ui.wait_for("id:appear-font-input").unwrap();
    // 비어 있으면 적용하지 않고 알린다.
    press(&mut app, "id:appear-font-apply");
    app.ui.wait_for("text:글꼴 이름을 적어 주세요.").unwrap();
    assert_eq!(prefs::load_look().font, UiFont::System);
    // 아직 적지 않은 직접 입력 타일의 견본은 그 칸의 기본 글꼴로 그린다(코드 칸은 고정폭).
    assert_eq!(
        family(&app, "id:appear-mono-custom >> text:fn 한글() {}").as_deref(),
        Some(MONO_FAMILY)
    );

    app.ui
        .type_text("id:appear-font-input", "Inter, Noto Sans KR")
        .unwrap();
    app.ui.settle();
    press(&mut app, "id:appear-font-apply");
    let name = FontName::new("Inter, Noto Sans KR").unwrap();
    assert_eq!(prefs::load_look().font, UiFont::Custom(name));
    assert_eq!(
        family(&app, "text:프리셋").as_deref(),
        Some("Inter, Noto Sans KR, system-ui")
    );
    // 다시 그려진 탭에서도 직접 입력이 골라져 있고 칸에 그 이름이 남아 있다.
    assert!(checked(&app, "id:appear-font-custom"));
    assert_eq!(
        app.ui.screen().input_text("id:appear-font-input").unwrap(),
        Some("Inter, Noto Sans KR")
    );

    // 코드 글꼴도 직접 적는다(Enter로).
    press(&mut app, "id:appear-mono-custom");
    app.ui.wait_for("id:appear-mono-input").unwrap();
    app.ui.type_text("id:appear-mono-input", "Iosevka").unwrap();
    app.ui.submit("id:appear-mono-input").unwrap();
    app.ui.settle();
    assert_eq!(
        prefs::load_look().mono,
        MonoFont::Custom(FontName::new("Iosevka").unwrap())
    );
    assert_eq!(
        family(&app, &format!("text:{CODE_LINE}")),
        Some(format!("Iosevka, {MONO_FAMILY}"))
    );
    // 시험 엔진은 글꼴마다 폭이 같으므로 적은 이름은 없을 수 있다고 알린다.
    assert!(
        app.ui
            .screen()
            .matches("id:appear-mono-custom-missing")
            .unwrap()
    );

    // 첫 이름이 일반 이름(monospace)이면 물을 수 없으므로 알리지 않는다.
    app.ui.clear("id:appear-mono-input").unwrap();
    app.ui
        .type_text("id:appear-mono-input", "monospace, Iosevka")
        .unwrap();
    app.ui.submit("id:appear-mono-input").unwrap();
    app.ui.settle();
    assert_eq!(
        prefs::load_look().mono,
        MonoFont::Custom(FontName::new("monospace, Iosevka").unwrap())
    );
    assert!(
        !app.ui
            .screen()
            .matches("id:appear-mono-custom-missing")
            .unwrap()
    );
}

#[test]
fn line_height_and_spacious_density() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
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
    let h0 = reset_h(&app);
    press(&mut app, "id:appear-leading-relaxed");
    assert!(
        app.ui
            .screen()
            .selected("id:appear-leading-relaxed")
            .unwrap()
    );
    assert_eq!(
        app.ui
            .screen()
            .span_style("text:프리셋")
            .unwrap()
            .line_height_multiple,
        Leading::Relaxed.multiple().unwrap()
    );
    press(&mut app, "id:appear-leading-tight");
    assert_eq!(
        app.ui
            .screen()
            .span_style("text:프리셋")
            .unwrap()
            .line_height_multiple,
        Leading::Tight.multiple().unwrap()
    );
    press(&mut app, "id:appear-density-spacious");
    assert!(
        app.ui
            .screen()
            .selected("id:appear-density-spacious")
            .unwrap()
    );
    assert!(reset_h(&app) > h0, "단추가 높아지지 않았다");
    let l = prefs::load_look();
    assert_eq!((l.leading, l.density), (Leading::Tight, Density::Spacious));
}

/// 앱의 "움직임"이 기기 설정보다 앞선다: 끄기면 움직임이 없고, 줄이기는 짧은 흐려짐만 남기고,
/// 시스템 따름이면 기기 설정을 따른다.
#[test]
fn motion_setting_overrides_the_system() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    app.ui.wait_for("text:지금: 움직임 있음").unwrap();
    assert!(app.ui.screen().shows("기기 설정: 동작 줄이기 꺼짐"));

    press(&mut app, "id:appear-motion-off");
    assert!(app.ui.screen().selected("id:appear-motion-off").unwrap());
    assert_eq!(prefs::load_look().motion, MotionPref::Off);
    app.ui.wait_for("text:지금: 움직임 없음").unwrap();

    press(&mut app, "id:appear-motion-reduce");
    assert_eq!(prefs::load_look().motion, MotionPref::Reduce);
    app.ui.wait_for("text:지금: 움직임 줄임").unwrap();

    // 시스템 따름: 기기가 동작 줄이기를 켜면 움직임이 없다.
    press(&mut app, "id:appear-motion-system");
    app.ui.wait_for("text:지금: 움직임 있음").unwrap();
    app.ui
        .set_environment("reduce motion", |e| e.reduce_motion = true)
        .unwrap();
    app.ui.settle();
    app.ui.wait_for("text:기기 설정: 동작 줄이기 켜짐").unwrap();
    app.ui.wait_for("text:지금: 움직임 없음").unwrap();
    assert_eq!(prefs::load_look().motion, MotionPref::System);
}

#[test]
fn reset_restores_every_setting() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    press(&mut app, "id:appear-font-noto-sans-kr");
    press(&mut app, "id:appear-mono-d2coding");
    press(&mut app, "id:appear-text-inc");
    press(&mut app, "id:appear-code-dec");
    press(&mut app, "id:appear-leading-relaxed");
    press(&mut app, "id:appear-motion-off");
    press(&mut app, "id:appear-theme-paper");
    app.ui.wait_for("id:shell-paper").unwrap();
    assert_ne!(prefs::load_look(), Look::default());

    press(&mut app, "id:appear-reset");
    app.ui.wait_for("id:shell-jade").unwrap();
    assert_eq!(prefs::load_look(), Look::default());
    assert_eq!(family(&app, "text:프리셋"), None);
    assert_eq!(
        family(&app, &format!("text:{CODE_LINE}")).as_deref(),
        Some(MONO_FAMILY)
    );
    assert!(checked(&app, "id:appear-font-system"));
    assert!(app.ui.screen().selected("id:appear-motion-system").unwrap());
}

#[test]
fn presets_set_fonts_and_sizes() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    let reading = PRESETS.iter().find(|p| p.key == "reading").unwrap().look;
    press(&mut app, "id:appear-preset-reading");
    assert!(checked(&app, "id:appear-preset-reading"));
    assert_eq!(prefs::load_look(), reading);
    assert_eq!(family(&app, "text:프리셋"), reading.font.family());
    app.ui.wait_for("text:115%").unwrap();

    press(&mut app, "id:appear-preset-calm");
    app.ui.wait_for("id:shell-contrast").unwrap();
    let l = prefs::load_look();
    assert_eq!((l.motion, l.text_pct), (MotionPref::Reduce, 110));
    assert!(!checked(&app, "id:appear-preset-reading"));

    press(&mut app, "id:appear-preset-orca");
    app.ui.wait_for("id:shell-midnight").unwrap();
    assert_eq!(prefs::load_look().mono, MonoFont::JetBrainsMono);
}

/// 휴대폰 폭: 외형 탭이 세로로 쌓이고(레이아웃 구역 없음), 모든 고르는 것이 화면 폭 안에 있다.
#[test]
fn phone_appearance_tab_stacks() {
    use nsh_core::geometry::{Size, px};
    let _g = lock();
    let mut app = start(fixture());
    app.ui.set_viewport(Size::new(px(390.), px(844.))).unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    press(&mut app, "id:tabs >> label:설정");
    app.ui.wait_for("id:settings-tab-appearance").unwrap();
    press(&mut app, "id:settings-tab-appearance");
    app.ui.wait_for("id:appear-preview").unwrap();
    assert!(!app.ui.screen().matches("id:layout-classic").unwrap());
    let right = |app: &App, sel: &str| {
        let b = app.ui.screen().layout(sel).unwrap().unwrap().bounds;
        b.origin.x.0 + b.size.width.0
    };
    for id in [
        "appear-preview",
        "appear-font-custom",
        "appear-mono-custom",
        "appear-text-inc",
        "appear-code-inc",
        "appear-density-spacious",
        "appear-leading-relaxed",
        "appear-motion-off",
        "appear-preset-calm",
    ] {
        assert!(
            right(&app, &format!("id:{id}")) <= 390.5,
            "{id}가 화면 밖으로 나간다"
        );
    }
    // 글자 크기 줄: 이름이 위, 단추가 아래.
    let y = |app: &App, sel: &str| {
        app.ui
            .screen()
            .layout(sel)
            .unwrap()
            .unwrap()
            .bounds
            .origin
            .y
            .0
    };
    assert!(y(&app, "text:글자 크기") < y(&app, "id:appear-text-inc"));
    press(&mut app, "id:appear-text-inc");
    assert_eq!(prefs::load_look().text_pct, 105);
    app.ui.wait_for("id:tabs").unwrap();
}

/// 외형 탭을 내려 둔 채 고르면(셸이 다시 그려져도) 보던 자리에 남는다. 다른 설정 탭을 다녀오면 맨 위다.
#[test]
fn choosing_keeps_the_scroll_position() {
    let _g = lock();
    let mut app = start(fixture());
    open_appearance(&mut app);
    let top = |app: &App, sel: &str| {
        app.ui
            .screen()
            .layout(sel)
            .unwrap()
            .unwrap_or_else(|| panic!("{sel}"))
            .bounds
            .origin
            .y
            .0
    };
    let in_view = |app: &App, sel: &str| {
        let l = app.ui.screen().layout(sel).unwrap().unwrap();
        !l.clipped && l.bounds.origin.y.0 >= 0. && l.bounds.origin.y.0 < 820.
    };
    let start_y = top(&app, "id:appear-text-inc");
    assert!(
        !in_view(&app, "id:appear-text-inc"),
        "처음부터 보인다: {start_y}"
    );
    app.ui.scroll("id:appearance", px(start_y - 300.)).unwrap();
    app.ui.settle();
    assert!(in_view(&app, "id:appear-text-inc"));
    let before = top(&app, "id:appear-text-inc");

    for want in ["105%", "110%", "115%"] {
        press(&mut app, "id:appear-text-inc");
        app.ui.wait_for(&format!("text:{want}")).unwrap();
        assert!(
            in_view(&app, "id:appear-text-inc"),
            "{want}에서 맨 위로 갔다"
        );
        assert!(in_view(&app, "id:appear-sizes"));
    }
    assert_eq!(prefs::load_look().text_pct, 115);
    // 글자가 커져 위치가 조금 밀릴 수는 있어도 맨 위로 튀지 않는다.
    assert!(top(&app, "id:appear-text-inc") < before + 200.);

    // 다른 탭을 다녀오면 맨 위에서 시작한다.
    press(&mut app, "id:settings-tab-general");
    press(&mut app, "id:settings-tab-appearance");
    app.ui.wait_for("id:appear-theme-light").unwrap();
    assert!(!in_view(&app, "id:appear-text-inc"));
    assert!(in_view(&app, "id:appear-preview"));
}
