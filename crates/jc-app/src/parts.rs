//! 작은 공용 부품(GPUI `ui/parts.rs`를 nsh로 옮긴 것). 색·크기 토큰은 `jc_client_core::theme`.
//!
//! 화면 파일은 `use crate::parts::*;`로 토큰과 부품을 함께 받는다.
//!
//! # 움직임 규칙
//!
//! - 움직임은 상태가 바뀐 것을 알릴 때만 쓴다: 나타남·사라짐, 열고 닫음, 고름, 마우스 올림·누름,
//!   목록에 줄이 들어오고 나감, 탭 바뀜, 켜고 끔. 꾸미려고 움직이지 않는다.
//! - 짧게(120~220ms), 끝에서 느려지게([`EASE_OUT`]), 사라질 때는 더 짧게([`EASE_IN`], `MS_EXIT`).
//!   튀거나(스프링 넘침) 오래 걸리는 움직임은 쓰지 않는다.
//! - 사용자가 움직임 줄이기를 켜면: `Motion::play`·`entering`은 nsh가 곧장 끝 모습에 놓는다.
//!   스타일 전환(`transition*`)은 nsh가 스스로 끄지 않으므로 [`Eased`]의 메서드(시간이
//!   [`motion_ms`])로 단다. `animate_layout`도 마찬가지라 [`animate_list_change`] 같은 이 파일의
//!   함수로만 부른다.
//! - 외형의 "움직임"(시스템 따름 · 줄이기 · 끄기)이 기기 설정보다 앞선다. 그래서 움직임을 줄이는지는
//!   nsh의 `reduce_motion` 대신 이 파일의 [`reduce_motion`]으로 묻는다(화면 파일은
//!   `use crate::parts::reduce_motion;`으로 따로 가져온다). 움직임 모양(`MotionSpec`)은 이 파일의
//!   함수로만 만든다: 줄이기면 밀림·커짐을 빼고 흐려짐만 남기고, 끄기면 시간이 0이다.
//! - 스타일 전환과 한 번만 도는 등장은 **계속 살아 있는 노드**에서만 뜻이 있다. 목록은
//!   `each(items, key, row)`로 그린다(행 함수는 새 키에서만 돌므로 [`rise_in`]이 진짜 새 줄에서만
//!   돈다). `dynamic(..)`은 매번 모든 줄을 새로 만들어 움직임을 다시 돌리거나 끊는다.
//! - **`entering()`을 스냅숏이 바뀔 때마다 다시 도는 `dynamic()` 안에서 부르지 않는다**(배지, 프로젝트
//!   줄 같은 곳). 보드가 갱신될 때마다 다시 떠오른다. 그 자리가 상태 변화 때문에 *새로 생길 때만*
//!   `entering`을 쓰고, 그 밖에는 effect에서 이전 값과 비교해 `play()`한다([`count_badge`]처럼).

use jc_client_core::look::{self, MotionPref};
pub use jc_client_core::theme::*;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;
use nsh_core::prelude::{rgb as raw_rgb, rgba as raw_rgba};
use nsh_core::{Checked, LayoutAnimation, LayoutCurve, LayoutTransition};
use std::cell::Cell;
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

pub const W_MEDIUM: FontWeight = FontWeight(550);
pub const W_SEMI: FontWeight = FontWeight(600);
pub const W_BOLD: FontWeight = FontWeight(650);

// =====================================================================
// 외형: 토큰을 지금 테마·크기로
// =====================================================================
//
// 화면은 `theme`의 색 상수를 토큰으로 쓰고, 여기의 `rgb`·`rgba`가 그릴 때 지금 테마의 색으로
// 바꾼다(`jc_client_core::look`). nsh의 같은 이름 함수 대신 이것을 쓰도록 화면 파일은
// `use crate::parts::{rgb, rgba};`로 따로 가져온다(glob끼리 겹치면 컴파일이 막는다).
// 크기 토큰은 `px(..)` 대신 [`fs`]·[`sp`]·[`ht`]·[`rad`]로 감싼다.

/// 토큰 색 `0xRRGGBB`(지금 테마의 색으로 바꾼 불투명 색).
pub fn rgb(c: u32) -> Rgba {
    raw_rgb(look::map(c))
}

/// 투명도를 붙인 토큰 색 `0xRRGGBBAA`(색 부분만 지금 테마로 바꾼다).
pub fn rgba(c: u32) -> Rgba {
    raw_rgba(look::map_rgba(c))
}

/// 테마로 바꾸지 않은 색 그대로(외형 설정의 테마 견본처럼 다른 테마의 색을 보일 때).
pub fn rgb_raw(c: u32) -> Rgba {
    raw_rgb(c)
}

/// 0xRRGGBB에 불투명도를 더한 색.
pub fn rgba_of(c: u32, a: f32) -> Rgba {
    rgba(alpha(c, a))
}

/// 토큰 색을 `#rrggbb` 글로(SVG·클래스 글에 넣는 색).
pub fn hex(c: u32) -> String {
    format!("#{:06x}", look::map(c))
}

/// 투명도를 붙인 토큰 색 `0xRRGGBBAA`를 `#rrggbbaa` 글로.
pub fn hex8(c: u32) -> String {
    format!("#{:08x}", look::map_rgba(c))
}

/// 글자 크기 토큰(`FS_*`)에 글자 크기 설정을 곱한 길이.
pub fn fs(v: f32) -> Points {
    px(look::text_px(v))
}

/// 간격 토큰(`SP_*`)에 촘촘함 설정을 곱한 길이.
pub fn sp(v: f32) -> Points {
    px(look::space_px(v))
}

/// 높이 토큰(`H_*`)에 촘촘함 설정을 곱한 길이.
pub fn ht(v: f32) -> Points {
    px(look::height_px(v))
}

/// 모서리 토큰(`R_*`)에 모서리 설정을 곱한 길이.
pub fn rad(v: f32) -> Points {
    px(look::radius_px(v))
}

/// 코드 글자 크기(고정폭 글의 글자 크기 토큰이나 px)에 글자 크기·코드 글자 크기 설정을 곱한 길이.
pub fn cfs(v: f32) -> Points {
    px(look::code_px(v))
}

/// 정해 둔 줄 높이(px)에 글자 크기·줄 간격 설정을 곱한 길이. `line_height(px(..))` 대신 쓴다.
pub fn lh(v: f32) -> Points {
    px(look::line_px(v))
}

/// 코드 글의 정해 둔 줄 높이(px)에 코드 글자 크기·줄 간격 설정을 곱한 길이.
pub fn clh(v: f32) -> Points {
    px(look::code_line_px(v))
}

/// 지금 코드 글꼴 목록(기본이면 `MONO_FAMILY` 그대로).
pub fn mono_family() -> SharedString {
    match look::current().mono.family() {
        std::borrow::Cow::Borrowed(s) => SharedString::from(s),
        std::borrow::Cow::Owned(s) => SharedString::from(s),
    }
}

/// 고정폭(코드) 글을 다는 메서드. `.font_family(MONO_FAMILY)` 대신 쓴다: 외형의 코드 글꼴을 따른다.
pub trait Code: Styled + Sized {
    /// 코드 글꼴로(글자 크기는 그대로. 입력칸처럼 크기를 따로 정한 것).
    fn mono(self) -> Self {
        self.font_family(mono_family())
    }

    /// 코드 글꼴과 코드 글자 크기(`size`는 글자 크기 토큰이나 px. `txt`의 크기를 덮는다). 코드 덩어리
    /// (diff 줄, 로그 본문, 도구 출력, 명령)에 쓴다.
    fn code(self, size: f32) -> Self {
        self.font_family(mono_family()).text_size(cfs(size))
    }

    /// 코드 글꼴에 화면 글자 크기(코드 글자 크기는 따르지 않는다). 화면 글 옆에 붙는 짧은 이름표(경로,
    /// 브랜치, 슬러그, `#n`)에 쓴다: 코드 글자 크기를 키워도 옆 제목보다 커지지 않는다.
    fn code_inline(self, size: f32) -> Self {
        self.font_family(mono_family()).text_size(fs(size))
    }
}

impl<T: Styled> Code for T {}

/// 크기·색을 정한 글. 크기는 글자 크기 설정을 따른다.
pub fn txt(size: f32, color: u32, s: impl Into<SharedString>) -> Text {
    text(s.into()).text_size(fs(size)).text_color(rgb(color))
}

/// 반응하는 글(내용이 시그널을 읽는다).
pub fn rtxt(size: f32, color: u32, s: impl Fn() -> String + 'static) -> Text {
    text(s).text_size(fs(size)).text_color(rgb(color))
}

/// 작은 대문자 구역 제목.
pub fn section(t: impl Into<SharedString>) -> Text {
    text(t.into())
        .text_size(fs(FS_XS))
        .font_weight(W_SEMI)
        .text_color(rgb(FAINT))
}

// =====================================================================
// 움직임: 곡선·시간
// =====================================================================

/// 도착하는 움직임의 곡선(ease-out-quint): 빨리 출발해 부드럽게 멈춘다.
pub const EASE_OUT: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);
/// 떠나는 움직임의 곡선: 천천히 출발해 빨리 사라진다.
pub const EASE_IN: Easing = Easing::Bezier(0.4, 0.0, 1.0, 1.0);
/// 반복(숨 쉬기)의 곡선(ease-in-out-sine).
pub const EASE_IN_OUT: Easing = Easing::Bezier(0.37, 0.0, 0.63, 1.0);
/// 옛 이름(`pages/board.rs`의 GPUI `ease_out_quint`). [`EASE_OUT`]과 같다.
pub const EASE_OUT_QUINT: Easing = EASE_OUT;

/// 레이아웃 움직임에 쓰는 [`EASE_OUT`] 곡선.
pub fn layout_ease_out() -> LayoutCurve {
    LayoutCurve::bezier(0.22, 1.0, 0.36, 1.0)
}

/// 움직임을 줄이는가: 외형의 "움직임"이 줄이기·끄기이거나, 시스템 따름이고 기기가 줄이라고 할 때.
/// 이때 돌기·숨 쉬기·레이아웃 미끄러짐·등장 움직임을 쓰지 않는다.
pub fn reduce_motion() -> bool {
    match look::current().motion {
        MotionPref::System => nsh_core::prelude::reduce_motion(),
        MotionPref::Reduce | MotionPref::Off => true,
    }
}

/// 스타일 전환 시간: 끄기면 0(바로 바뀜). 시스템 따름·줄이기는 기기가 움직임 줄이기를 켰으면 0이다.
/// 줄이기는 기기 설정이 꺼져 있으면 색·투명도가 바뀌는 짧은 전환을 남긴다.
pub fn motion_ms(ms: u64) -> f32 {
    match look::current().motion {
        MotionPref::Off => 0.,
        MotionPref::System | MotionPref::Reduce => {
            if nsh_core::prelude::reduce_motion() {
                0.
            } else {
                ms as f32
            }
        }
    }
}

/// 스타일 전환을 다는 메서드(모든 `Styled`에 붙는다). 움직임 줄이기를 따른다.
///
/// 반응하는 `bg`·`border_color`·`opacity`·`translate_x`·`scale`과 `.hover`/`.active`/`.focus*`
/// 상태가 바뀔 때 뚝 끊기지 않고 부드럽게 넘어간다.
pub trait Eased: Styled + Sized {
    /// 색·투명도·그림자·변형이 `MS_FAST`(120ms) 동안 부드럽게 바뀐다(마우스 올림·누름).
    fn eased(self) -> Self {
        self.eased_ms(MS_FAST)
    }

    /// 색·투명도·그림자·변형이 `ms` 동안 부드럽게 바뀐다(켜고 끔·고름은 `MS_STATE`).
    fn eased_ms(self, ms: u64) -> Self {
        self.transition()
            .duration(move || motion_ms(ms))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
    }

    /// 색만 `ms` 동안 부드럽게 바뀐다.
    fn eased_colors(self, ms: u64) -> Self {
        self.transition_colors()
            .duration(move || motion_ms(ms))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
    }
}

impl<T: Styled> Eased for T {}

// =====================================================================
// 움직임: 모양(MotionSpec). `motion().entering(x)`나 `m.play(x)`에 넘긴다.
// =====================================================================

/// `ms` 동안 `easing`으로 도는 한 번.
pub fn timing(ms: u64, easing: Easing) -> KeyframeTiming {
    KeyframeTiming::new(ms as f32).easing(easing)
}

/// 움직임 모양을 만든다. 외형의 "움직임"을 따른다: 줄이기면 투명도 말고는 빼고(밀림·커짐·흔듦 없이
/// 흐려짐만), 끄기면 시간 0으로 곧장 끝 모습이 된다.
pub fn shape(t: KeyframeTiming, tracks: &[(MotionChannel, &[f32])]) -> MotionSpec {
    let pref = look::current().motion;
    let mut m = MotionSpec::new(if pref == MotionPref::Off {
        KeyframeTiming::new(0.)
    } else {
        t
    });
    let mut any = false;
    for &(ch, values) in tracks {
        match pref {
            MotionPref::Off => {
                let end = values.last().copied().unwrap_or(ch.identity());
                m = m.values(ch, [end, end]);
            }
            MotionPref::Reduce if ch != MotionChannel::Opacity => continue,
            _ => m = m.values(ch, values.iter().copied()),
        }
        any = true;
    }
    if !any {
        // 남은 것이 없으면 아무것도 바꾸지 않는 한 줄(투명도 1은 그대로).
        m = m.values(MotionChannel::Opacity, [1., 1.]);
    }
    m
}

/// 새로 나타나는 것: 6px 아래에서 떠오르며 보인다(목록 새 줄, 알림 상자, 오류 상자). 180ms.
pub fn rise_in() -> MotionSpec {
    shape(
        timing(MS_ENTER, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::TranslateY, &[6., 0.]),
        ],
    )
}

/// 틀은 그대로이고 내용만 바뀔 때: 4px 아래에서 살짝 떠오르며 보인다(탭 내용, 화면 전환, 바뀐 알약). 160ms.
pub fn fade_in() -> MotionSpec {
    shape(
        timing(MS_STATE, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::TranslateY, &[4., 0.]),
        ],
    )
}

/// 위에서 4px 내려앉으며 보인다(머리 아래로 펼쳐지는 메뉴·상자). 160ms.
pub fn drop_in() -> MotionSpec {
    shape(
        timing(MS_STATE, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::TranslateY, &[-4., 0.]),
        ],
    )
}

/// 투명도만 `ms` 동안 0→1(모달 뒤 막).
pub fn opacity_in(ms: u64) -> MotionSpec {
    shape(timing(ms, EASE_OUT), &[(MotionChannel::Opacity, &[0., 1.])])
}

/// 투명도만 `ms` 동안 1→0([`presence`]의 사라짐, 막).
pub fn opacity_out(ms: u64) -> MotionSpec {
    shape(timing(ms, EASE_IN), &[(MotionChannel::Opacity, &[1., 0.])])
}

/// 사라짐: 투명도 1→0, `MS_EXIT`(140ms) ease-in.
pub fn fade_out() -> MotionSpec {
    opacity_out(MS_EXIT)
}

/// 줄을 치울 때: 왼쪽으로 8px 밀리며 사라진다. `spawn(async move { m.play(slide_away()).await; act() })`.
pub fn slide_away() -> MotionSpec {
    shape(
        timing(MS_EXIT, EASE_IN),
        &[
            (MotionChannel::Opacity, &[1., 0.]),
            (MotionChannel::TranslateX, &[0., -8.]),
        ],
    )
}

/// 대화상자·알림·메뉴가 뜰 때: 6px 위에서 98% 크기로 내려앉는다. 180ms.
pub fn pop_in() -> MotionSpec {
    shape(
        timing(MS_ENTER, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::Scale, &[0.98, 1.]),
            (MotionChannel::TranslateY, &[-6., 0.]),
        ],
    )
}

/// 대화상자·알림·메뉴가 닫힐 때: 98%로 줄며 사라진다. 120ms.
pub fn pop_out() -> MotionSpec {
    shape(
        timing(MS_FAST, EASE_IN),
        &[
            (MotionChannel::Opacity, &[1., 0.]),
            (MotionChannel::Scale, &[1., 0.98]),
        ],
    )
}

/// 옆에서 밀려 들어오는 패널(`from`px 떨어진 곳에서, 오른쪽 패널은 24, 휴대폰 서랍은 -280). 200ms.
pub fn slide_in_x(from: f32) -> MotionSpec {
    shape(
        timing(MS_PANEL, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::TranslateX, &[from, 0.]),
        ],
    )
}

/// 옆으로 밀려 나가는 패널(`to`px만큼). `MS_EXIT` ease-in.
pub fn slide_out_x(to: f32) -> MotionSpec {
    shape(
        timing(MS_EXIT, EASE_IN),
        &[
            (MotionChannel::Opacity, &[1., 0.]),
            (MotionChannel::TranslateX, &[0., to]),
        ],
    )
}

/// 수가 늘었을 때 배지가 한 번 살짝 커졌다 돌아온다. 180ms.
pub fn bump() -> MotionSpec {
    shape(
        timing(MS_ENTER, Easing::EaseOut),
        &[(MotionChannel::Scale, &[1., 1.12, 1.])],
    )
}

/// 잘못된 입력으로 보내려 할 때 좌우로 짧게 흔든다. 220ms.
pub fn nudge() -> MotionSpec {
    shape(
        KeyframeTiming::new(220.).easing(Easing::EaseOut),
        &[(MotionChannel::TranslateX, &[0., -4., 4., -2., 0.])],
    )
}

/// 같은 자리의 그림이 바뀔 때(아바타 표정, 상태 점): 살짝 작고 흐린 데서 제자리로. 160ms.
pub fn swap_in() -> MotionSpec {
    shape(
        timing(MS_STATE, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0.6, 1.]),
            (MotionChannel::Scale, &[0.94, 1.]),
        ],
    )
}

/// `delay_ms` 기다렸다가 160ms에 걸쳐 보인다(빨리 끝나는 로딩이 번쩍이지 않게).
pub fn delayed_fade(delay_ms: f32) -> MotionSpec {
    shape(
        timing(MS_STATE, EASE_OUT).delay(delay_ms),
        &[(MotionChannel::Opacity, &[0., 1.])],
    )
}

/// 숨 쉬기 한 바퀴(투명도 1→0.4→1, 1600ms, 끝없이). 움직임 줄이기에서는 1에 멈춘다
/// (부르는 쪽이 [`reduce_motion`]이면 틀지 않는다. 끄기면 시간 0의 한 번으로 바뀐다).
pub fn breathe() -> MotionSpec {
    let t = KeyframeTiming::new(MS_BREATHE as f32).easing(EASE_IN_OUT);
    let t = if look::current().motion == MotionPref::Off {
        t
    } else {
        t.infinite()
    };
    shape(t, &[(MotionChannel::Opacity, &[1., 0.4, 1.])])
}

/// [`rise_in`]으로 나타나는 `Motion`(`.bind_motion(&rising())`).
pub fn rising() -> Motion {
    motion().entering(rise_in())
}

/// `animate`일 때만 [`rise_in`]으로 나타나는 `Motion`. 첫 그림·필터 바꿈·다시 쓴 줄은 `false`로 넘긴다.
pub fn appear(animate: bool) -> Motion {
    if animate { rising() } else { motion() }
}

/// 처음 그릴 때 본 마지막 번호 `top`보다 새 것(`seq > top`)일 때만 떠오르는 `Motion`.
pub fn rise_if_new(seq: u64, top: u64) -> Motion {
    appear(seq > top)
}

// =====================================================================
// 움직임: 레이아웃(자리·크기가 바뀌는 다음 그림)
// =====================================================================

fn layout(animation: LayoutAnimation) {
    if !reduce_motion() {
        animate_layout(animation);
    }
}

/// 목록에 줄을 넣거나 빼기 **직전에** 부른다: 새 줄은 스며들고, 남은 줄은 미끄러지고, 빠진 줄은 흐려진다.
pub fn animate_list_change() {
    layout(LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, MS_STATE as f32)),
        update: Some(LayoutTransition::new(layout_ease_out(), MS_ENTER as f32)),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseIn, MS_FAST as f32)),
    });
}

/// 옆 패널·시트·큰 칸을 열고 닫기 **직전에** 부른다: 나머지가 200ms 동안 비켜 서거나 다시 채운다.
pub fn animate_panel_change() {
    layout(LayoutAnimation {
        create: None,
        update: Some(LayoutTransition::new(layout_ease_out(), MS_PANEL as f32)),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseIn, MS_EXIT as f32)),
    });
}

/// 무언가 자라거나 줄어들기 직전에 부른다(도구 줄 펼침, 메뉴, 버튼 줄 바뀜): `ms` 동안 자리를 옮긴다.
pub fn layout_ease(ms: f32) {
    layout(LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, ms)),
        update: Some(LayoutTransition::new(layout_ease_out(), ms)),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseIn, MS_EXIT as f32)),
    });
}

// =====================================================================
// 움직임: 나타나고 사라지는 자리
// =====================================================================

/// `shown()`이 참이면 `make()`를 `enter`로 띄우고, 거짓이 되면 `exit`를 다 돈 **뒤에** 내린다
/// (nsh에는 `.exiting`이 없다). 모달 막·대화상자, 알림, 휴대폰 서랍에 쓴다.
///
/// `make()`가 만든 뿌리에 움직임이 붙는다. 사라지는 중에 다시 참이 되면 그 자리에서 다시 나타난다.
/// 움직임 줄이기에서는 바로 내린다. 시험(nsh-testing)에서 닫힌 것을 확인하려면 `exit` 시간만큼 기다린다.
pub fn presence(
    shown: impl Fn() -> bool + 'static,
    enter: MotionSpec,
    exit: MotionSpec,
    make: impl Fn() -> View + 'static,
) -> AnyElement {
    let mounted = signal(untracked(&shown));
    let epoch = Rc::new(Cell::new(0u64));
    let first = Rc::new(Cell::new(true));
    let m = motion();
    let again = enter.clone();
    effect(move || {
        let on = shown();
        let first_run = first.replace(false);
        let e = epoch.get() + 1;
        epoch.set(e);
        untracked(|| {
            if on {
                if !mounted.get() {
                    mounted.set(true);
                } else if !first_run {
                    // 사라지던 중이었다: 그 자리에서 다시 나타난다.
                    let _ = m.play(again.clone());
                }
            } else if mounted.get() {
                let exit = exit.clone();
                let epoch = epoch.clone();
                spawn(async move {
                    m.play(exit).await;
                    if epoch.get() == e {
                        mounted.set(false);
                    }
                });
            }
        });
    });
    when(mounted, move || {
        make().bind_motion(&m.entering(enter.clone()))
    })
    .into_element()
}

/// `key()`가 바뀔 때만 내용을 새로 만들고 [`fade_in`]으로 갈아 끼운다(맥락 칸, 프로젝트 바꿈, 첫 화면↔대화).
///
/// `f`는 키마다 한 번만 불린다(그 안에서 읽는 시그널은 이 자리를 다시 그리지 않는다). 틀은
/// `flex_1`·`flex_col`인 view다.
pub fn keyed<K: Hash + Eq + Clone + 'static, E: IntoElement>(
    key: impl Fn() -> K + 'static,
    f: impl Fn() -> E + 'static,
) -> AnyElement {
    #[derive(Clone)]
    struct Key<K>(K);
    impl<K: PartialEq> PartialEq for Key<K> {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    let f = Rc::new(f);
    let first = Rc::new(Cell::new(true));
    each(
        move || vec![Key(key())],
        |k: &Key<K>| k.0.clone(),
        move |_, _| {
            let animate = !first.replace(false);
            let f = f.clone();
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .min_h(px(0.))
                .bind_motion(&if animate {
                    motion().entering(fade_in())
                } else {
                    motion()
                })
                .child(untracked(move || f()))
        },
    )
}

// =====================================================================
// 누름·마우스 올림
// =====================================================================

/// 누를 수 있는 줄·타일·칩: 손가락 커서, 올리면 `hover_bg`, 누르면 `press_bg`, 색이 120ms에 넘어간다.
pub fn pressable<E: Interactive>(v: E, hover_bg: u32, press_bg: u32) -> E {
    v.cursor_pointer()
        .hover(move |x| x.bg(rgb(hover_bg)))
        .active(move |x| x.bg(rgb(press_bg)))
        .eased()
}

/// 바탕이 칠해진 단추·타일: 누르는 동안 98%로 살짝 눌린다.
pub fn press_scale<E: Interactive>(v: E) -> E {
    v.cursor_pointer().active(|x| x.scale(0.98)).eased()
}

/// 고른 것과 아닌 것의 바탕(`.bg(selectable_bg(..)).eased()`로 쓰면 고를 때 색이 넘어간다).
pub fn selectable_bg(
    on: impl Fn() -> bool + 'static,
    on_bg: u32,
    off_bg: Rgba,
) -> impl Fn() -> Rgba + 'static {
    move || if on() { rgb(on_bg) } else { off_bg }
}

/// 왼쪽 강조 막대(사이드바 고른 줄). 늘 붙어 있고 켜질 때 세로로 자라며 보인다. 자리는 `.left(..)`로 옮긴다.
pub fn accent_bar(on: impl Fn() -> bool + Clone + 'static) -> View {
    let on2 = on.clone();
    view()
        .absolute()
        .left(px(0.))
        .top(px(8.))
        .bottom(px(8.))
        .w(px(3.))
        .rounded_r(px(3.))
        .bg(rgb(ACCENT))
        .pointer_events(PointerEvents::None)
        .opacity(move || if on() { 1f32 } else { 0. })
        .scale_y(move || if on2() { 1f32 } else { 0.4 })
        .eased_ms(MS_STATE)
}

// =====================================================================
// 단추
// =====================================================================

/// 단추 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    /// 강조색 바탕: 화면에서 가장 중요한 동작 하나.
    Primary,
    /// 테두리만.
    Secondary,
    /// 바탕 없음.
    Ghost,
    /// 승인(초록).
    Ok,
    /// 거절(테두리 빨강).
    No,
    /// 지우기 같은 위험한 동작.
    Danger,
}

/// 단추 색: 바탕, 글, 테두리, 올렸을 때 바탕·테두리·글, 누를 때 바탕.
struct BtnColors {
    bg: Rgba,
    fg: u32,
    line: Rgba,
    hover_bg: Rgba,
    hover_line: Rgba,
    hover_fg: u32,
    press_bg: Rgba,
}

fn btn_colors(kind: Btn) -> BtnColors {
    let clear = rgba_of(BG, 0.);
    match kind {
        Btn::Primary => BtnColors {
            bg: rgb(ACCENT),
            fg: ON_ACCENT,
            line: rgb(ACCENT),
            hover_bg: rgb(ACCENT_HOVER),
            hover_line: rgb(ACCENT_HOVER),
            hover_fg: ON_ACCENT,
            press_bg: rgb(ACCENT_PRESS),
        },
        Btn::Secondary => BtnColors {
            bg: rgb(SURF),
            fg: TEXT,
            line: rgb(LINE2),
            hover_bg: rgb(RAISED),
            hover_line: rgb(LINE_HOVER),
            hover_fg: TEXT,
            press_bg: rgb(HOVER),
        },
        Btn::Ghost => BtnColors {
            bg: clear,
            fg: MUTED,
            line: clear,
            hover_bg: rgb(HOVER),
            hover_line: rgba_of(HOVER, 0.),
            hover_fg: TEXT,
            press_bg: rgb(RAISED),
        },
        Btn::Ok => BtnColors {
            bg: rgb(GREEN),
            fg: ON_ACCENT,
            line: rgb(GREEN),
            hover_bg: rgb(GREEN_HOVER),
            hover_line: rgb(GREEN_HOVER),
            hover_fg: ON_ACCENT,
            press_bg: rgb(GREEN_PRESS),
        },
        Btn::No => BtnColors {
            bg: rgb(SURF),
            fg: RED,
            line: rgb(LINE2),
            hover_bg: rgba_of(RED, 0.10),
            hover_line: rgba_of(RED, 0.45),
            hover_fg: RED_SOFT,
            press_bg: rgba_of(RED, 0.16),
        },
        Btn::Danger => BtnColors {
            bg: rgb(RED),
            fg: WHITE,
            line: rgb(RED),
            hover_bg: rgb(RED_HOVER),
            hover_line: rgb(RED_HOVER),
            hover_fg: WHITE,
            press_bg: rgb(RED_PRESS),
        },
    }
}

fn btn_base(label: SharedString, kind: Btn, small: bool) -> View {
    let c = btn_colors(kind);
    let (h, px_, size) = if small {
        (H_BTN_SM, 10., FS_SUB)
    } else {
        (H_BTN, 14., FS_UI)
    };
    let (hover_bg, hover_line, press_bg, hover_fg) =
        (c.hover_bg, c.hover_line, c.press_bg, c.hover_fg);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(ht(h))
        .px(px(px_))
        .rounded(rad(R_MD))
        .bg(c.bg)
        .border_1()
        .border_color(c.line)
        .group()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_line))
        .active(move |s| s.bg(press_bg).scale(0.98))
        .focus_visible(|s| s.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .child(
            text(label)
                .text_size(fs(size))
                .font_weight(W_MEDIUM)
                .text_color(rgb(c.fg))
                .group_hover(move |s| s.text_color(rgb(hover_fg)))
                .eased_colors(MS_FAST),
        )
}

/// 단추. 누르면 할 일은 `.on_press(..)`로 단다. 시험에서는 `label:<글>`로 찾는다.
pub fn btn(label: impl Into<SharedString>, kind: Btn) -> View {
    btn_base(label.into(), kind, false)
}

/// 작은 단추.
pub fn btn_sm(label: impl Into<SharedString>, kind: Btn) -> View {
    btn_base(label.into(), kind, true)
}

/// 바쁜 단추(`busy()` 동안 글 앞에 도는 고리, 누름 막음). 글은 `label()`이 정한다("동기화하는 중…").
pub fn btn_busy(
    label: impl Fn() -> String + Clone + 'static,
    kind: Btn,
    busy: impl Fn() -> bool + Clone + 'static,
) -> View {
    let c = btn_colors(kind);
    let (hover_bg, hover_line, press_bg) = (c.hover_bg, c.hover_line, c.press_bg);
    let (b1, b2, b3, l1) = (busy.clone(), busy.clone(), busy, label.clone());
    let fg = c.fg;
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(ht(H_BTN_SM))
        .px(px(10.))
        .rounded(rad(R_MD))
        .bg(c.bg)
        .border_1()
        .border_color(c.line)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_line))
        .active(move |s| s.bg(press_bg).scale(0.98))
        .opacity(move || if b1() { 0.8f32 } else { 1. })
        .disabled(b2)
        .eased()
        .role(AccessibilityRole::Button)
        .label(move || SharedString::from(l1()))
        .child(when(b3, move || spinner(12., fg)))
        .child(rtxt(FS_SUB, fg, label).font_weight(W_MEDIUM))
}

/// 두 번 눌러야 하는 위험한 단추: 처음 누르면 3초 동안 빨갛게 채워져 `confirm_label`로 바뀌고, 그때 다시 누르면 `on_confirm`.
pub fn confirm_btn(
    label: impl Into<SharedString>,
    confirm_label: impl Into<SharedString>,
    on_confirm: impl Fn() + 'static,
) -> View {
    let (label, confirm_label): (SharedString, SharedString) = (label.into(), confirm_label.into());
    let armed = signal(false);
    let (l1, c1) = (label.clone(), confirm_label.clone());
    let (l2, c2) = (label, confirm_label);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .h(ht(H_BTN_SM))
        .px(px(10.))
        .rounded(rad(R_MD))
        .border_1()
        .bg(move || if armed.get() { rgb(RED) } else { rgb(SURF) })
        .border_color(move || {
            if armed.get() {
                rgb(RED)
            } else {
                rgba_of(RED, 0.45)
            }
        })
        .cursor_pointer()
        .active(|s| s.scale(0.98))
        .eased_ms(MS_STATE)
        .role(AccessibilityRole::Button)
        .label(move || if armed.get() { c1.clone() } else { l1.clone() })
        .on_press(move || {
            if armed.get_untracked() {
                armed.set(false);
                on_confirm();
            } else {
                armed.set(true);
                set_timeout(Duration::from_secs(3), move || armed.set(false));
            }
        })
        .child(
            text(move || if armed.get() { c2.clone() } else { l2.clone() })
                .text_size(fs(FS_SUB))
                .font_weight(W_MEDIUM)
                .text_color(move || if armed.get() { rgb(WHITE) } else { rgb(RED) })
                .eased_colors(MS_STATE),
        )
}

/// 작은 아이콘 단추(28×28): 닫기 ×, 더보기 같은 것. 아이콘은 흐리다가 올리면 또렷해진다. `label`은 읽어 주는 이름.
pub fn icon_btn(kind: Icon, label: impl Into<SharedString>) -> View {
    view()
        .flex_none()
        .w(px(28.))
        .h(px(28.))
        .items_center()
        .justify_center()
        .rounded(rad(R_MD))
        .group()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .active(|s| s.bg(rgb(RAISED)).scale(0.94))
        .focus_visible(|s| s.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label(label.into())
        .child(
            icon(kind, 16., TEXT)
                .opacity(0.55)
                .group_hover(|s| s.opacity(1.))
                .eased(),
        )
}

/// 펼침 표시 ›: 열리면 90° 돌아 아래를 본다(▸/▾ 글자 바꿈 대신).
pub fn chevron(open: impl Fn() -> bool + 'static) -> View {
    icon(Icon::ChevronRight, 14., MUTED)
        .rotate(move || if open() { deg(90.) } else { deg(0.) })
        .eased_ms(MS_STATE)
}

// =====================================================================
// 단축키·알약·배지
// =====================================================================

/// 하드웨어 키보드를 전제로 한 안내(단축키)를 보일 기기인가. 휴대폰에서는 숨긴다.
pub fn shows_shortcuts() -> bool {
    is_desktop()
}

/// macOS 기호로 적은 단축키(`⌘J`, `⇧⌘N`)를 이 플랫폼의 표기로 바꾼다: macOS는 그대로,
/// 그 밖은 nsh `key_label`처럼 `Ctrl+J`, `Ctrl+Shift+N`. 문장 안의 단축키에도 쓴다.
pub fn keys(s: &str) -> String {
    if !s.contains('⌘') || key_label("mod+a").starts_with('⌘') {
        return s.to_string();
    }
    s.replace("⇧⌘", "Ctrl+Shift+").replace('⌘', "Ctrl+")
}

/// 단축키 표시(⌘K 등, [`keys`]로 이 플랫폼의 표기로 바꾼다). 휴대폰에서는 빈 자리다.
pub fn kbd(label: impl Into<SharedString>) -> View {
    kbd_on(label, MUTED, LINE2).bg(rgba_of(RAISED, 0.7))
}

/// 글자색·테두리색을 고른 [`kbd`](강조색 단추 안의 단축키는 `kbd_on(l, ON_ACCENT, ..)`).
pub fn kbd_on(label: impl Into<SharedString>, fg: u32, border: u32) -> View {
    if !shows_shortcuts() {
        return view().flex_none();
    }
    let label: SharedString = keys(&label.into()).into();
    view()
        .flex_none()
        .h(px(18.))
        .px(px(5.))
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(rgba_of(border, 0.9))
        .child(text(label).text_size(fs(FS_XS)).text_color(rgb(fg)))
}

/// 상태 알약(높이 22, [`pill_live`]와 같은 키).
pub fn pill(label: impl Into<SharedString>, tone: Tone) -> View {
    let (bg, fg, dot) = tone.colors();
    pill_frame(rgba(bg))
        .child(view().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(dot)))
        .child(
            text(label.into())
                .text_size(fs(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(rgb(fg)),
        )
}

fn pill_frame(bg: Rgba) -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(bg)
}

/// 일하는 중을 알리는 알약. 점만 천천히 숨 쉰다(하나뿐인 숨 쉬는 알약).
pub fn pill_live(label: impl Into<SharedString>) -> View {
    let (bg, fg, dot) = Tone::Work.colors();
    pill_frame(rgba(bg)).child(live_dot(dot, 6.)).child(
        text(label.into())
            .text_size(fs(FS_XS))
            .font_weight(W_MEDIUM)
            .text_color(rgb(fg)),
    )
}

/// 글과 색이 바뀌는 알약: 다시 만들지 않고 바탕·점·글 색이 160ms에 넘어간다.
pub fn pill_dyn(
    label: impl Fn() -> String + 'static,
    tone: impl Fn() -> Tone + Clone + 'static,
) -> View {
    let (t1, t2, t3) = (tone.clone(), tone.clone(), tone);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(move || rgba(t1().colors().0))
        .eased_ms(MS_STATE)
        .child(
            view()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(move || rgb(t2().colors().2))
                .eased_ms(MS_STATE),
        )
        .child(
            text(label)
                .text_size(fs(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(move || rgb(t3().colors().1))
                .eased_colors(MS_STATE),
        )
}

/// 카드 상태 → 알약.
pub fn status_pill(status: &str, needs: bool) -> View {
    if needs {
        return pill("확인 필요", Tone::Wait);
    }
    match status {
        "working" => pill_live("일하는 중"),
        "done" => pill("끝남", Tone::Done),
        "blocked" | "failed" => pill(jc_client_core::format::status_label(status), Tone::Err),
        "waiting_human" => pill("확인 필요", Tone::Wait),
        _ => pill("대기", Tone::Idle),
    }
}

/// 수 표시(고정된 수). `loud`면 강조색. 수가 바뀌는 자리는 [`count_badge`].
pub fn count(n: usize, loud: bool) -> View {
    view()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(5.))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(if loud { rgb(ACCENT) } else { rgb(RAISED) })
        .child(
            text(n.to_string())
                .text_size(fs(FS_XS))
                .font_weight(W_SEMI)
                .text_color(if loud { rgb(ON_ACCENT) } else { rgb(MUTED) }),
        )
}

/// 늘 붙어 있는 숫자 배지(사이드바). 0이면 흐려져 사라지고, 수가 **늘 때만** 한 번 톡 커진다.
/// `loud()`면 호박색 바탕(사람을 기다린다), 아니면 흐린 숫자. 0일 때 글은 비어 있다.
pub fn count_badge(
    n: impl Fn() -> usize + Clone + 'static,
    loud: impl Fn() -> bool + Clone + 'static,
) -> View {
    let m = motion();
    let prev: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let watch = n.clone();
    effect(move || {
        let v = watch();
        if let Some(p) = prev.replace(Some(v))
            && v > p
            && p > 0
        {
            let _ = m.play(bump());
        }
    });
    let (n1, n2) = (n.clone(), n);
    let (l1, l2) = (loud.clone(), loud);
    view()
        .flex_none()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || if l1() { rgb(AMBER) } else { rgba_of(AMBER, 0.) })
        .opacity(move || if n1() == 0 { 0f32 } else { 1. })
        .eased_ms(MS_STATE)
        .bind_motion(&m)
        .child(
            text(move || match n2() {
                0 => String::new(),
                v => v.to_string(),
            })
            .text_size(fs(FS_XS))
            .font_weight(W_SEMI)
            .text_color(move || if l2() { rgb(ON_AMBER) } else { rgb(FAINT) })
            .eased_colors(MS_STATE),
        )
}

/// 더한 줄·뺀 줄 수(+12 −3). 0인 쪽은 흐리게.
pub fn diff_counts(add: usize, del: usize, size: f32) -> View {
    let part = |sign: &str, n: usize, color: u32| {
        txt(
            size,
            if n == 0 { FAINT } else { color },
            format!("{sign}{n}"),
        )
        .font_weight(W_MEDIUM)
    };
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(part("+", add, GREEN))
        .child(part("−", del, RED))
}

// =====================================================================
// 상태 표시: 점·고리·점 세 개
// =====================================================================

/// 숨 쉬는 점(일하는 중·확인 중·다시 연결 중). 움직임 줄이기에서는 그냥 켜진 점.
pub fn live_dot(color: u32, size: f32) -> View {
    let m = motion();
    if !reduce_motion() {
        let _ = m.play(breathe());
    }
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(rgb(color))
        .bind_motion(&m)
}

/// 생각하는 중: 차례로 밝아지는 점 세 개.
pub fn typing_dots() -> View {
    let mut row = view().flex_none().flex_row().items_center().gap(px(4.));
    for i in 0..3 {
        let m = motion();
        if !reduce_motion() {
            let _ = m.play(
                MotionSpec::new(
                    KeyframeTiming::new(1200.)
                        .delay(i as f32 * 180.)
                        .easing(EASE_IN_OUT)
                        .infinite(),
                )
                .values(MotionChannel::Opacity, [0.3, 1., 0.3]),
            );
        }
        row = row.child(
            view()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(rgb(MUTED))
                .bind_motion(&m),
        );
    }
    row
}

/// 도는 고리(바쁜 단추·동기화·분류 중). 움직임 줄이기에서는 멈춘 고리.
pub fn spinner(size: f32, color: u32) -> View {
    let markup = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke-width="2.5" stroke-linecap="round"><circle cx="12" cy="12" r="9" stroke="{}" stroke-opacity="0.25"/><path d="M12 3a9 9 0 0 1 9 9" stroke="{}"/></svg>"##,
        hex(color),
        hex(color)
    );
    let s = svg(nsh_core::element::ImageSrc::svg_markup(&markup))
        .w(px(size))
        .h(px(size));
    let s = if reduce_motion() { s } else { s.animate_spin() };
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .role(AccessibilityRole::Progressbar)
        .child(s)
}

/// 늦게 끝나는 로딩: 250ms가 지나도 안 끝났을 때만 숨 쉬는 점과 흐린 글이 보인다.
pub fn loading(label: impl Into<SharedString>) -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .bind_motion(&motion().entering(delayed_fade(250.)))
        .child(live_dot(FAINT, 6.))
        .child(txt(FS_SM, FAINT, label))
}

/// 내용이 오기 전 자리(높이 `h`): 면 색 상자가 천천히 깜박인다.
pub fn skeleton(h: f32) -> View {
    let v = view().flex_none().h(px(h)).rounded(rad(R_LG)).bg(rgb(SURF));
    if reduce_motion() {
        v
    } else {
        v.animate_pulse()
    }
}

// =====================================================================
// 빈 자리
// =====================================================================

/// 빈 화면 안내(떠오르며 보인다). `body`가 비면 그 줄을 그리지 않는다.
pub fn empty(title: impl Into<SharedString>, body: impl Into<SharedString>) -> View {
    let body: SharedString = body.into();
    let mut v = view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p(px(32.))
        .bind_motion(&rising())
        .child(
            text(title.into())
                .text_size(fs(FS_UI))
                .font_weight(W_SEMI)
                .text_color(rgb(TEXT)),
        );
    if !body.is_empty() {
        v = v.child(txt(FS_SM, FAINT, body).text_center().max_w(px(420.)));
    }
    v
}

/// 큰 빈 화면 안내: 색 동그라미 속 아이콘, 제목, 설명, 단추 하나(있으면). 떠오르며 보인다.
pub fn empty_state(
    kind: Icon,
    tint: u32,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<View>,
) -> View {
    let body: SharedString = body.into();
    let mut v = view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(sp(SP_3))
        .p(px(32.))
        .bind_motion(&rising())
        .child(
            view()
                .w(px(44.))
                .h(px(44.))
                .rounded_full()
                .items_center()
                .justify_center()
                .bg(rgba_of(tint, 0.14))
                .child(icon(kind, 20., tint)),
        )
        .child(txt(FS_TITLE, TEXT, title).font_weight(W_SEMI));
    if !body.is_empty() {
        v = v.child(txt(FS_SM, MUTED, body).max_w(px(400.)).text_center());
    }
    if let Some(a) = action {
        v = v.child(view().pt(sp(SP_1)).child(a));
    }
    v
}

/// 빈 칸·빈 목록 자리: 점선 테두리 속 흐린 글.
pub fn col_empty(t: impl Into<SharedString>) -> View {
    view()
        .flex_none()
        .items_center()
        .justify_center()
        .py(px(18.))
        .px(sp(SP_3))
        .rounded(rad(R_LG))
        .border_1()
        .border_dashed()
        .border_color(rgb(LINE2))
        .child(txt(FS_SM, FAINT, t).text_center())
}

/// 타일 모양의 빈 안내(설정 목록이 빌 때).
pub fn empty_tile(t: impl Into<SharedString>) -> View {
    tile().child(txt(FS_SM, FAINT, t))
}

// =====================================================================
// 면: 타일·카드·입력칸
// =====================================================================

/// 바탕이 있는 타일(설정 줄 같은 것). 누를 수 있으면 [`pressable`]이나 `.hover(..)`를 더한다.
pub fn tile() -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(14.))
        .px(sp(SP_4))
        .py(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

/// 제목과 작은 설명(타일 안 왼쪽).
pub fn tile_text(title: impl Into<SharedString>, sub: impl Into<SharedString>) -> View {
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(px(2.))
        .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM))
        .child(txt(FS_SUB, FAINT, sub))
}

/// 구역 머리: 굵은 제목과 흐린 설명 한 줄(없어도 된다).
pub fn section_head(title: impl Into<SharedString>, note: Option<String>) -> View {
    let v = view()
        .flex_col()
        .gap(px(3.))
        .child(txt(FS_BODY, TEXT, title).font_weight(W_SEMI));
    match note {
        Some(n) if !n.is_empty() => v.child(txt(FS_SUB, FAINT, n)),
        _ => v,
    }
}

/// 고를 수 있는 카드 틀(받은 요청 줄, 보드 카드): 올리면 테두리가 밝아지고, 고르면 강조색 테두리·옅은 고리.
pub fn card_frame(selected: impl Fn() -> bool + Clone + 'static) -> View {
    let (s1, s2, s3) = (selected.clone(), selected.clone(), selected);
    view()
        .flex_col()
        .rounded(rad(R_CARD))
        .bg(move || if s1() { rgb(ACCENT_SURF) } else { rgb(SURF) })
        .border_1()
        .border_color(move || {
            if s2() {
                rgba_of(ACCENT, 0.75)
            } else {
                rgb(LINE)
            }
        })
        .cursor_pointer()
        .hover(|x| x.border_color(rgb(LINE_HOVER)))
        .style_when(s3, |x| {
            x.border_color(rgba_of(ACCENT, 0.75))
                .ring(px(3.))
                .ring_color(rgba_of(ACCENT, 0.12))
        })
        .eased()
}

/// 입력칸을 감싸는 틀(답하기 상자, 대화 입력): 안의 입력칸이 잡히면 강조색 테두리와 옅은 고리.
pub fn field_frame() -> View {
    view()
        .rounded(rad(R_INPUT))
        .bg(rgb(INPUT))
        .border_1()
        .border_color(rgb(LINE2))
        .focus_within(|x| {
            x.border_color(rgba_of(ACCENT, 0.6))
                .ring(px(3.))
                .ring_color(rgba_of(ACCENT, 0.12))
        })
        .eased()
}

/// 한 줄 입력칸의 공통 모양(`nsh_base::input()`에 씌운다): 테두리, 잡히면 강조색 테두리와 옅은 고리.
pub fn input_box(i: Input) -> Input {
    i.min_w(px(0.))
        .px(sp(SP_3))
        .py(sp(SP_2))
        .rounded(rad(R_INPUT))
        .bg(rgb(INPUT))
        .border_1()
        .border_color(rgb(LINE2))
        .hover(|x| x.border_color(rgb(LINE_HOVER)))
        .focus(|x| {
            x.border_color(rgba_of(ACCENT, 0.6))
                .ring(px(3.))
                .ring_color(rgba_of(ACCENT, 0.12))
        })
        .eased()
        .text_size(fs(FS_SM))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT))
}

/// 작은 그림자(스위치 손잡이, 떠 있는 작은 것).
pub fn shadow_sm() -> Vec<BoxShadow> {
    vec![BoxShadow {
        offset_x: px(0.),
        offset_y: px(1.),
        blur: px(3.),
        spread: px(0.),
        color: rgba_of(SHADOW, 0.35).into(),
        inset: false,
    }]
}

/// 큰 그림자(대화상자·메뉴·알림).
pub fn shadow_lg() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            offset_x: px(0.),
            offset_y: px(18.),
            blur: px(48.),
            spread: px(0.),
            color: rgba_of(SHADOW, 0.55).into(),
            inset: false,
        },
        BoxShadow {
            offset_x: px(0.),
            offset_y: px(2.),
            blur: px(6.),
            spread: px(0.),
            color: rgba_of(SHADOW, 0.35).into(),
            inset: false,
        },
    ]
}

// =====================================================================
// 겹쳐 뜨는 것: 대화상자·메뉴·풀이
// =====================================================================

/// 모달 뒤를 덮는 막(화면 전체, 60% 어둡게). 누르면 닫는 일은 부르는 쪽이 단다.
pub fn scrim() -> View {
    view().absolute().inset(px(0.)).bg(rgba_of(SCRIM, 0.6))
}

/// 대화상자 틀(폭 `w`, `test_id("dialog")`): 위에서 살짝 내려앉으며 뜬다([`pop_in`]). 안을 눌러도 막까지 가지 않는다.
pub fn dialog_surface(w: f32) -> View {
    view()
        .test_id("dialog")
        .flex_none()
        .flex_col()
        .w(px(w))
        .max_w(relative(0.92))
        .rounded(rad(R_XL))
        .bg(rgb(OVERLAY))
        .border_1()
        .border_color(rgb(LINE2))
        .shadow(shadow_lg())
        .overflow_hidden()
        .bind_motion(&motion().entering(pop_in()))
        // 대화상자 안을 눌러도 막까지 가지 않게 여기서 받는다.
        .on_press(|| {})
}

/// 대화상자 머리: 제목과 흐린 설명(없어도 된다).
pub fn dialog_head(title: impl Into<SharedString>, sub: Option<String>) -> View {
    let v = view()
        .flex_none()
        .flex_col()
        .gap(sp(SP_1))
        .px(sp(SP_5))
        .pt(px(18.))
        .pb(sp(SP_2))
        .child(txt(FS_PANEL_TITLE, TEXT, title).font_weight(W_SEMI));
    match sub {
        Some(s) if !s.is_empty() => v.child(txt(FS_SM, MUTED, s)),
        _ => v,
    }
}

/// 대화상자 아래 줄: 왼쪽에 흐린 안내(Enter·Esc), 오른쪽에 단추들.
pub fn dialog_foot(hint: Option<View>, actions: Vec<View>) -> View {
    let mut v = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_5))
        .py(sp(SP_3))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(match hint {
            Some(h) => view().flex_1().min_w(px(0.)).child(h),
            None => view().flex_1(),
        });
    for a in actions {
        v = v.child(a);
    }
    v
}

/// 작은 메뉴·떠 있는 상자의 면: 살짝 내려앉으며 뜬다.
pub fn popover_surface() -> View {
    view()
        .flex_col()
        .p(sp(SP_1))
        .rounded(rad(R_LG))
        .bg(rgb(POPOVER))
        .border_1()
        .border_color(rgb(LINE2))
        .shadow(shadow_lg())
        .bind_motion(&motion().entering(pop_in()))
}

/// 풀이 말풍선(GPUI `Tip`).
pub fn tip(t: impl Into<SharedString>) -> View {
    view()
        .px(px(10.))
        .py(px(6.))
        .rounded(rad(R_MD))
        .bg(rgb(POPOVER))
        .border_1()
        .border_color(rgb(LINE2))
        .shadow(shadow_sm())
        .child(txt(FS_MICRO, TEXT, t.into()))
}

// =====================================================================
// 고르기: 스위치·라디오·묶음 단추·칩
// =====================================================================

/// 켜고 끄는 스위치(모양만; 누르면 할 일은 `.on_press`). 손잡이가 160ms에 미끄러지고 바탕색이 넘어간다.
pub fn switch(on: impl Fn() -> bool + Clone + 'static) -> View {
    let on2 = on.clone();
    view()
        .flex_none()
        .w(px(34.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .flex_row()
        .justify_start()
        .cursor_pointer()
        .bg(move || if on() { rgb(ACCENT) } else { rgb(LINE2) })
        .eased_ms(MS_STATE)
        .role(AccessibilityRole::Switch)
        .child(
            view()
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(rgb(WHITE))
                .shadow(shadow_sm())
                .translate_x(move || if on2() { px(14.) } else { px(0.) })
                .eased_ms(MS_STATE),
        )
}

/// 라디오 점: 고르면 테두리가 강조색이 되고 가운데 점이 커지며 나타난다.
pub fn radio(on: impl Fn() -> bool + Clone + 'static) -> View {
    let (o1, o2) = (on.clone(), on);
    view()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(16.))
        .h(px(16.))
        .rounded_full()
        .border(px(1.5))
        .border_color(move || if o1() { rgb(ACCENT) } else { rgb(LINE2) })
        .eased_ms(MS_STATE)
        .child(
            view()
                .w(px(8.))
                .h(px(8.))
                .rounded_full()
                .bg(rgb(ACCENT))
                .scale(move || if o2() { 1f32 } else { 0. })
                .eased_ms(MS_STATE),
        )
}

/// 묶음 단추 줄(탭 같은 선택지).
pub fn seg() -> View {
    view()
        .flex_none()
        .flex_row()
        .gap(px(2.))
        .p(px(2.))
        .rounded(rad(R_MD + 1.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

/// 묶음 단추 하나. 고르면 바탕·글 색이 넘어가고, 올리면 글이 밝아진다.
pub fn seg_item(label: impl Into<SharedString>, on: impl Fn() -> bool + Clone + 'static) -> View {
    let label = label.into();
    let (o1, o2, o3) = (on.clone(), on.clone(), on);
    view()
        .px(px(10.))
        .py(px(4.))
        .rounded(rad(R_MD - 1.))
        .bg(move || if o1() { rgb(RAISED) } else { rgba_of(SURF, 0.) })
        .group()
        .cursor_pointer()
        .hover(|x| x.bg(rgb(HOVER)))
        .eased()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .accessibility_state(move || AccessibilityState {
            selected: o3(),
            ..AccessibilityState::default()
        })
        .child(
            text(label)
                .text_size(fs(FS_SUB))
                .font_weight(W_MEDIUM)
                .text_color(move || if o2() { rgb(TEXT) } else { rgb(FAINT) })
                .group_hover(|x| x.text_color(rgb(TEXT)))
                .eased_colors(MS_FAST),
        )
}

/// 미끄러지는 표시가 있는 묶음 단추(설정 탭, 에이전트 고르기, 보드·받은 요청 거르기):
/// 고른 칸 뒤의 바탕이 새 칸으로 180ms에 미끄러진다. 각 칸은 `label:<글>`로 찾는다.
pub fn seg_tabs<T: Clone + PartialEq + 'static>(
    items: Vec<(T, SharedString)>,
    current: impl Fn() -> T + Clone + 'static,
    on_select: impl Fn(T) + Clone + 'static,
) -> View {
    let refs: Rc<Vec<(T, ElementRef)>> = Rc::new(
        items
            .iter()
            .map(|(t, _)| (t.clone(), element_ref()))
            .collect(),
    );
    let (cur, follow_refs) = (current.clone(), refs.clone());
    let indicator = view()
        .absolute()
        .top(px(2.))
        .bottom(px(2.))
        .rounded(rad(R_MD - 1.))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(LINE2))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .follow(move || {
            let c = cur();
            follow_refs.iter().find(|(t, _)| *t == c).map(|(_, r)| *r)
        })
        .follow_transition(move || {
            (!reduce_motion()).then_some(LayoutTransition::new(layout_ease_out(), 180.))
        });
    let mut row = seg().relative().child(indicator);
    for ((t, label), (_, r)) in items.into_iter().zip(refs.iter().cloned()) {
        let (c1, c2) = (current.clone(), current.clone());
        let (t1, t2, t3) = (t.clone(), t.clone(), t);
        let pick = on_select.clone();
        row = row.child(
            view()
                .element_ref(&r)
                .px(px(10.))
                .py(px(4.))
                .rounded(rad(R_MD - 1.))
                .group()
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label(label.clone())
                .accessibility_state(move || AccessibilityState {
                    selected: c1() == t1,
                    ..AccessibilityState::default()
                })
                .on_press(move || pick(t3.clone()))
                .child(
                    text(label)
                        .text_size(fs(FS_SUB))
                        .font_weight(W_MEDIUM)
                        .text_color(move || if c2() == t2 { rgb(TEXT) } else { rgb(FAINT) })
                        .group_hover(|x| x.text_color(rgb(TEXT)))
                        .eased_colors(MS_STATE),
                ),
        );
    }
    row
}

/// 둥근 칩(예시 질문 같은 것): 올리면 면이 밝아진다. 누르면 할 일은 `.on_press`.
pub fn chip(label: impl Into<SharedString>) -> View {
    let label: SharedString = label.into();
    pressable(
        view()
            .flex_none()
            .h(px(30.))
            .px(sp(SP_3))
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE2))
            .role(AccessibilityRole::Button)
            .label(label.clone()),
        RAISED,
        HOVER,
    )
    .child(txt(FS_SM, MUTED, label))
}

/// 켜고 끄는 거름 칩(보드의 "나를 기다리는 일"): 켜면 `color`로 채워진다. 글은 그대로다.
pub fn toggle_chip(
    label: impl Into<SharedString>,
    on: impl Fn() -> bool + Clone + 'static,
    color: u32,
) -> View {
    let label: SharedString = label.into();
    let (o1, o2, o3, o4) = (on.clone(), on.clone(), on.clone(), on);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(ht(H_BTN_SM))
        .px(px(10.))
        .rounded_full()
        .border_1()
        .bg(move || {
            if o1() {
                rgba_of(color, 0.16)
            } else {
                rgba_of(color, 0.)
            }
        })
        .border_color(move || {
            if o2() {
                rgba_of(color, 0.55)
            } else {
                rgb(LINE2)
            }
        })
        .cursor_pointer()
        .hover(|x| x.bg(rgb(RAISED)))
        .active(|x| x.scale(0.98))
        .eased_ms(MS_STATE)
        .role(AccessibilityRole::Switch)
        .label(label.clone())
        .accessibility_state(move || AccessibilityState {
            checked: Some(if o3() { Checked::True } else { Checked::False }),
            ..AccessibilityState::default()
        })
        .child(
            text(label)
                .text_size(fs(FS_SUB))
                .font_weight(W_MEDIUM)
                .text_color(move || if o4() { rgb(TEXT) } else { rgb(MUTED) })
                .eased_colors(MS_STATE),
        )
}

/// 단계 진행선: 지난 단계는 흐린 보라, 지금 단계는 강조색(GPUI `parts::stage_path`). 막대 색이 넘어간다.
pub fn stage_path(stages: &[String], current: &str) -> View {
    let cur = stages.iter().position(|s| s == current);
    let mut row = view().flex_row().gap(px(4.));
    for (i, s) in stages.iter().enumerate() {
        let (bar, fg, w) = match cur {
            Some(c) if i < c => (ACCENT_DIM, MUTED, None),
            Some(c) if i == c => (ACCENT, TEXT, Some(W_SEMI)),
            _ => (LINE2, FAINT, None),
        };
        let mut label = txt(FS_XS, fg, jc_client_core::format::stage_label(s)).truncate();
        if let Some(w) = w {
            label = label.font_weight(w);
        }
        row = row.child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(6.))
                .child(
                    view()
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(rgb(bar))
                        .eased_ms(MS_STATE),
                )
                .child(label),
        );
    }
    row
}

// =====================================================================
// 아이콘·상표·봇 얼굴
// =====================================================================

/// 선 아이콘 종류(24 격자, 1.75 굵기).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Plus,
    Close,
    Check,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    Search,
    ArrowUp,
    ArrowRight,
    Inbox,
    Board,
    Chat,
    Settings,
    Bolt,
    Folder,
    Link,
    Phone,
    Bot,
    Warning,
    Stop,
    Trash,
    External,
    Menu,
    More,
    Pin,
    Clock,
    /// 파일 한 장(파일 보기).
    File,
    /// 클립(파일 첨부).
    Clip,
    /// 바늘 계기(사용량).
    Gauge,
    /// 나란히 놓은 두 칸(나란히 보기).
    Columns,
}

impl Icon {
    fn body(self) -> &'static str {
        match self {
            Icon::Plus => r##"<path d="M12 5v14M5 12h14"/>"##,
            Icon::Close => r##"<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>"##,
            Icon::Check => r##"<path d="M5 12.5l4.5 4.5L19 7.5"/>"##,
            Icon::ChevronRight => r##"<path d="M9.5 6l6 6-6 6"/>"##,
            Icon::ChevronDown => r##"<path d="M6 9.5l6 6 6-6"/>"##,
            Icon::ChevronLeft => r##"<path d="M14.5 6l-6 6 6 6"/>"##,
            Icon::Search => r##"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/>"##,
            Icon::ArrowUp => r##"<path d="M12 19V5M6 11l6-6 6 6"/>"##,
            Icon::ArrowRight => r##"<path d="M5 12h14M13 6l6 6-6 6"/>"##,
            Icon::Inbox => {
                r##"<path d="M4 13.5L6.5 6h11l2.5 7.5V18a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1z"/><path d="M4 13.5h4.5l1 2h5l1-2H20"/>"##
            }
            Icon::Board => {
                r##"<rect x="4" y="5" width="16" height="14" rx="2.5"/><path d="M9.5 5v14M14.5 5v14"/>"##
            }
            Icon::Chat => {
                r##"<path d="M5 6.5A1.5 1.5 0 0 1 6.5 5h11A1.5 1.5 0 0 1 19 6.5v8a1.5 1.5 0 0 1-1.5 1.5H10l-4 3.5V16H6.5A1.5 1.5 0 0 1 5 14.5z"/>"##
            }
            Icon::Settings => {
                r##"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"##
            }
            Icon::Bolt => r##"<path d="M13 3.5L5.5 13.5h6l-1 7 8-10.5h-6z"/>"##,
            Icon::Clock => r##"<circle cx="12" cy="12" r="8"/><path d="M12 8v4.5l3 2"/>"##,
            Icon::Folder => {
                r##"<path d="M4 7.5A1.5 1.5 0 0 1 5.5 6H10l2 2h6.5A1.5 1.5 0 0 1 20 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z"/>"##
            }
            Icon::Link => {
                r##"<path d="M10 14a3.5 3.5 0 0 0 5 0l3-3a3.5 3.5 0 0 0-5-5l-1 1"/><path d="M14 10a3.5 3.5 0 0 0-5 0l-3 3a3.5 3.5 0 0 0 5 5l1-1"/>"##
            }
            Icon::Phone => {
                r##"<rect x="7" y="3.5" width="10" height="17" rx="2.5"/><path d="M11 17.5h2"/>"##
            }
            Icon::Bot => {
                r##"<rect x="5" y="8" width="14" height="11" rx="3.5"/><path d="M12 8V5.5"/><circle cx="12" cy="4.5" r="1"/><path d="M9.5 13v1M14.5 13v1"/>"##
            }
            Icon::Warning => {
                r##"<path d="M12 4.5l8.5 15h-17z"/><path d="M12 10.5v4M12 17.2v.1"/>"##
            }
            Icon::Stop => r##"<rect x="7" y="7" width="10" height="10" rx="2"/>"##,
            Icon::Trash => r##"<path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12"/>"##,
            Icon::External => {
                r##"<path d="M14 5h5v5M19 5l-8 8"/><path d="M18 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h4"/>"##
            }
            Icon::Menu => r##"<path d="M4 7h16M4 12h16M4 17h16"/>"##,
            Icon::More => {
                r##"<circle cx="6" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="18" cy="12" r="1"/>"##
            }
            Icon::Pin => {
                r##"<path d="M9 4.5h6l-.8 5.5 3.3 3.5h-11L9.8 10z"/><path d="M12 13.5V20"/>"##
            }
            Icon::File => {
                r##"<path d="M7 4h7l4 4v11a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1z"/><path d="M14 4v4h4"/>"##
            }
            Icon::Clip => {
                r##"<path d="M15.5 8.5l-6 6a2 2 0 0 0 2.8 2.8l6.2-6.2a3.8 3.8 0 0 0-5.4-5.4L6.9 11.9a5.6 5.6 0 0 0 7.9 7.9l4.7-4.7"/>"##
            }
            Icon::Gauge => {
                r##"<path d="M4.5 16.5a7.5 7.5 0 1 1 15 0"/><path d="M12 16.5l3.5-4.5"/><circle cx="12" cy="16.5" r="1"/>"##
            }
            Icon::Columns => {
                r##"<rect x="4" y="5" width="16" height="14" rx="2"/><path d="M12 5v14"/>"##
            }
        }
    }

    /// 색을 입힌 SVG 문서.
    pub fn svg_markup(self, color: u32) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{}" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
            hex(color),
            self.body()
        )
    }
}

/// 선 아이콘 하나(크기 `size`, 색 `color`).
pub fn icon(kind: Icon, size: f32, color: u32) -> View {
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .accessibility_elements_hidden(true)
        .child(
            svg(nsh_core::element::ImageSrc::svg_markup(
                &kind.svg_markup(color),
            ))
            .w(px(size))
            .h(px(size)),
        )
}

/// 상표 표시: 강조색 네모 속 작은 봇 얼굴(앱의 캐릭터와 같은 모양).
pub fn brand_mark(size: f32) -> View {
    let markup = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><rect x="0" y="0" width="64" height="64" rx="16" fill="{acc}"/><rect x="11" y="20" width="42" height="26" rx="13" fill="{ink}"/><circle cx="24" cy="33" r="4.6" fill="{eye}"/><circle cx="40" cy="33" r="4.6" fill="{eye}"/></svg>"##,
        acc = hex(ACCENT),
        ink = hex(ON_ACCENT),
        eye = hex(ACCENT_SOFT),
    );
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .accessibility_elements_hidden(true)
        .child(
            svg(nsh_core::element::ImageSrc::svg_markup(&markup))
                .w(px(size))
                .h(px(size)),
        )
}

/// 봇 얼굴(표정별 SVG, [`vm::bot_svg`]). 일하는 중이면 둘레의 옅은 테가 천천히 숨 쉰다.
pub fn avatar_mood(look: &vm::BotLook, mood: vm::Mood, size: f32) -> View {
    let markup = vm::bot_svg(&look.key, look.color, mood);
    let mut v = view()
        .flex_none()
        .relative()
        .w(px(size))
        .h(px(size))
        .accessibility_elements_hidden(true);
    if mood == vm::Mood::Work {
        let m = motion();
        if !reduce_motion() {
            let _ = m.play(breathe());
        }
        v = v.child(
            view()
                .absolute()
                .inset(px(-2.))
                .rounded(px(size * 0.3))
                .border(px(1.5))
                .border_color(rgba_of(look.color, 0.45))
                .pointer_events(PointerEvents::None)
                .bind_motion(&m),
        );
    }
    v.child(
        svg(nsh_core::element::ImageSrc::svg_markup(&markup))
            .w(px(size))
            .h(px(size)),
    )
}

/// 대화 속 봇 얼굴.
pub fn avatar(look: &vm::BotLook, size: f32) -> View {
    avatar_mood(look, vm::Mood::Talk, size)
}

// =====================================================================
// 화면 머리
// =====================================================================

/// 화면 머리(높이 60). 제목·단추를 자식으로 단다.
pub fn page_head() -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_3))
        .h(px(60.))
        .px(sp(SP_6))
        .border_b_1()
        .border_color(rgb(LINE))
}

/// 화면 제목과 작은 부제.
pub fn head_title(title: impl Into<SharedString>, sub: Option<String>) -> View {
    let v = view().flex_col().min_w(px(0.)).gap(px(1.)).child(
        text(title.into())
            .text_size(fs(FS_TITLE))
            .font_weight(W_BOLD)
            .text_color(rgb(TEXT))
            .truncate(),
    );
    match sub {
        Some(s) => v.child(txt(FS_SUB, FAINT, s).truncate()),
        None => v,
    }
}

/// 첫 화면의 큰 머리(환영·오케스트레이터 첫 화면): 아바타, 큰 제목, 흐린 설명. 떠오르며 보인다.
pub fn hero_head(
    avatar: View,
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
) -> View {
    view()
        .flex_none()
        .flex_col()
        .items_center()
        .gap(sp(SP_3))
        .bind_motion(&rising())
        .child(avatar)
        .child(txt(20., TEXT, title).font_weight(W_BOLD).text_center())
        .child(txt(FS_BODY, MUTED, sub).max_w(px(480.)).text_center())
}
