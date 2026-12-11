//! 외형 설정을 화면에 붙인다(`jc_client_core::look`).
//!
//! - 앱이 뜰 때 [`init`]이 설정 파일에서 읽어 엔진 스레드에 적용한다.
//! - [`set`]으로 바꾸면 곧장 적용하고 저장한 뒤 [`get`]을 구독하는 셸이 통째로 다시 그려진다.
//!   색·크기는 그릴 때 정해지므로(`parts::rgb`·`fs`…) 다시 그려야 고정된 색까지 바뀐다.
//!   화면 상태(보던 화면, 쓰던 글, 고른 카드)는 시그널에 있어 그대로 남는다.
//! - 글꼴: 화면 글꼴과 줄 간격은 [`dress`]가 셸 바깥 틀에 걸어 안의 모든 글이 물려받는다(시스템 기본·보통이면
//!   아무것도 걸지 않아 예전 그대로다). 앱에 든 글꼴(Pretendard, JetBrains Mono)은 고를 때나 외형 탭을 열 때
//!   엔진마다 한 번만 등록한다([`register_bundled`], [`register`]). 설치되지 않은 글꼴 이름은 목록의 다음 글꼴(끝은 시스템 글꼴)로 그려진다.
//! - 데스크톱 배치([`Layout`])는 따로 둔다. [`set_layout`]으로 바꾸면 셸 전체가 아니라 데스크톱 몸통만
//!   새 배치로 다시 그려지고 스며들며 나타난다(모달·토스트 자리는 그대로).

use jc_client_core::look::{self, Bundled, Layout, Look, Theme};
use jc_client_core::prefs;
use nsh_core::platform::Appearance;
use nsh_core::prelude::*;

/// 지금 외형(전역 시그널 하나).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Current(Look);

/// 지금 데스크톱 배치(전역 시그널 하나).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct CurrentLayout(Layout);

/// 앱에 들어 있는 글꼴 파일(SIL OFL 1.1, `crates/jc-app/assets/fonts`). 고를 때나 외형 탭을 열 때만 등록한다.
const PRETENDARD: &[u8] = include_bytes!("../assets/fonts/PretendardVariable.woff2");
const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Variable.woff2");

thread_local! {
    /// 이 엔진에 등록한(또는 등록 중인) 앱 글꼴.
    static REGISTERED: std::cell::RefCell<Vec<Bundled>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// 외형이 쓰는 앱 글꼴을 등록한다(엔진마다 한 번). 등록이 끝나면 그 이름을 쓰는 글이 새 글꼴로 다시
/// 놓인다. 실패하면 기록만 남기고 목록의 다음 글꼴로 그린다.
pub fn register_bundled(l: &Look) {
    for b in [l.font.bundled(), l.mono.bundled()].into_iter().flatten() {
        register(b);
    }
}

/// 앱 글꼴 하나를 등록한다(엔진마다 한 번). 외형 탭은 고르기 전에도 견본을 그 글꼴로 보이려고 부른다.
pub fn register(b: Bundled) {
    let fresh = REGISTERED.with(|r| {
        let mut r = r.borrow_mut();
        let fresh = !r.contains(&b);
        if fresh {
            r.push(b);
        }
        fresh
    });
    if !fresh {
        return;
    }
    let data = match b {
        Bundled::Pretendard => PRETENDARD,
        Bundled::JetBrainsMono => JETBRAINS_MONO,
    };
    let answer = register_font(data);
    spawn(async move {
        match answer.await {
            Ok(family) => log::info!("글꼴 등록: {family}"),
            Err(e) => log::warn!("글꼴 등록 실패({b:?}): {e}"),
        }
    });
}

/// 앱 글꼴을 등록했는가(시험용).
pub fn is_registered(b: Bundled) -> bool {
    REGISTERED.with(|r| r.borrow().contains(&b))
}

/// 셸 바깥 틀에 외형의 화면 글꼴과 줄 간격을 건다(안의 글이 물려받는다). 기본이면 아무것도 걸지 않는다.
pub fn dress(v: View) -> View {
    let l = get_untracked();
    let v = match l.font.family() {
        Some(f) => v.font_family(f),
        None => v,
    };
    match l.leading.multiple() {
        Some(m) => v.line_height(nsh_core::LineHeight::Multiple(m)),
        None => v,
    }
}

/// 글꼴 목록의 첫 글꼴이 이 기기에 없을 수 있는가. nsh는 설치된 글꼴 목록을 주지 않으므로, 그 이름으로
/// 잰 글 폭이 없는 이름으로 잰 폭과 같으면(같은 대신 글꼴로 그려지면) 없을 수 있다고 본다. 앱에 든 글꼴과
/// 기본값은 묻지 않는다. 첫 이름이 `monospace`·`system-ui` 같은 일반 이름이거나 따옴표가 섞여 잴 수 없으면
/// 알리지 않는다(잘못 알리지 않게).
pub fn maybe_missing(list: &str) -> bool {
    let name = look::first_family(list);
    if name.is_empty() || name.contains(['"', '\\']) || look::is_generic_family(name) {
        return false;
    }
    const PROBE: &str = "Hamburgefonstiv 0123 가나다라 한글 iiWW{}";
    let width = |family: &str| measure_text(&format!("16px \"{family}\""), PROBE).0;
    (width(name) - width("jadecode-no-such-font")).abs() < 0.01
}

/// 설정 파일의 외형을 적용한다. 루트 컴포넌트가 화면을 만들기 전에 부른다.
pub fn init() {
    let l = prefs::load_look();
    look::apply(l);
    register_bundled(&l);
    if l.theme.is_light() {
        set_color_scheme(Appearance::Light);
    }
    if l != Look::default() {
        global::<Current>().set(Current(l));
    }
    let layout = prefs::load_layout();
    if layout != Layout::default() {
        global::<CurrentLayout>().set(CurrentLayout(layout));
    }
}

/// 지금 외형(구독한다).
pub fn get() -> Look {
    global::<Current>().get().0
}

/// 지금 외형(구독하지 않는다).
pub fn get_untracked() -> Look {
    global::<Current>().get_untracked().0
}

/// 외형을 바꾼다: 적용하고, 저장하고, 셸을 다시 그린다. 같으면 아무것도 하지 않는다.
pub fn set(l: Look) {
    let old = get_untracked();
    if old == l {
        return;
    }
    look::apply(l);
    register_bundled(&l);
    prefs::save_look(&l);
    if old.theme.is_light() != l.theme.is_light() {
        set_color_scheme(if l.theme.is_light() {
            Appearance::Light
        } else {
            Appearance::Dark
        });
    }
    global::<Current>().set(Current(l));
}

/// 외형을 모두 기본으로 되돌린다(배치는 그대로).
pub fn reset() {
    set(Look::default());
}

/// 한 칸만 고친다.
pub fn update(f: impl FnOnce(&mut Look)) {
    let mut l = get_untracked();
    f(&mut l);
    set(l);
}

/// 다음 테마로 바꾸고 그 테마를 돌려준다(명령 팔레트 "테마 바꾸기").
pub fn cycle_theme() -> Theme {
    let t = get_untracked().theme.next();
    update(|l| l.theme = t);
    t
}

/// 지금 데스크톱 배치(구독한다).
pub fn layout() -> Layout {
    global::<CurrentLayout>().get().0
}

/// 지금 데스크톱 배치(구독하지 않는다).
pub fn layout_untracked() -> Layout {
    global::<CurrentLayout>().get_untracked().0
}

/// 배치를 바꾸고 저장한다. 같으면 아무것도 하지 않는다.
pub fn set_layout(l: Layout) {
    if layout_untracked() == l {
        return;
    }
    prefs::save_layout(l);
    global::<CurrentLayout>().set(CurrentLayout(l));
}

/// 다음 배치로 바꾸고 그 배치를 돌려준다(명령 팔레트 "레이아웃 바꾸기").
pub fn cycle_layout() -> Layout {
    let l = layout_untracked().next();
    set_layout(l);
    l
}
