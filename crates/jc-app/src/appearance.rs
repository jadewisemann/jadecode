//! 외형 설정을 화면에 붙인다(`jc_client_core::look`).
//!
//! - 앱이 뜰 때 [`init`]이 설정 파일에서 읽어 엔진 스레드에 적용한다.
//! - [`set`]으로 바꾸면 곧장 적용하고 저장한 뒤 [`get`]을 구독하는 셸이 통째로 다시 그려진다.
//!   색·크기는 그릴 때 정해지므로(`parts::rgb`·`fs`…) 다시 그려야 고정된 색까지 바뀐다.
//!   화면 상태(보던 화면, 쓰던 글, 고른 카드)는 시그널에 있어 그대로 남는다.
//! - 데스크톱 배치([`Layout`])는 따로 둔다. [`set_layout`]으로 바꾸면 셸 전체가 아니라 데스크톱 몸통만
//!   새 배치로 다시 그려지고 스며들며 나타난다(모달·토스트 자리는 그대로).

use jc_client_core::look::{self, Layout, Look, Theme};
use jc_client_core::prefs;
use nsh_core::platform::Appearance;
use nsh_core::prelude::*;

/// 지금 외형(전역 시그널 하나).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Current(Look);

/// 지금 데스크톱 배치(전역 시그널 하나).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct CurrentLayout(Layout);

/// 설정 파일의 외형을 적용한다. 루트 컴포넌트가 화면을 만들기 전에 부른다.
pub fn init() {
    let l = prefs::load_look();
    look::apply(l);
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
