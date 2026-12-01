//! 화면 어디서나 쓰는 작은 부품: 버튼, 알약, 키 표시, 분할 버튼, 스위치, 단계 진행선, 움직임.
//!
//! 크기와 색은 `theme`의 토큰만 쓴다. 부품은 상태를 갖지 않는다(눌렀을 때 할 일은 부르는 쪽이 붙인다).

use super::theme::*;
use gpui::prelude::*;
use gpui::{
    div, ease_out_quint, point, px, rgb, rgba, Animation, AnimationElement, AnimationExt,
    BoxShadow, Div, ElementId, FontWeight, Hsla, SharedString, Stateful,
};
use std::time::Duration;

pub const W_MEDIUM: FontWeight = FontWeight(550.);
pub const W_SEMI: FontWeight = FontWeight(600.);
pub const W_BOLD: FontWeight = FontWeight(650.);

pub fn hsla(c: u32, a: f32) -> Hsla {
    Hsla::from(rgba(alpha(c, a)))
}

/// 강조색 초점 고리(입력칸·선택된 타일).
pub fn ring(c: u32, a: f32, spread: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(c, a),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
    }]
}

/// 떠 있는 창(팔레트·토스트)의 그림자.
pub fn float_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0x000000, 0.55),
            offset: point(px(0.), px(18.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: hsla(0x000000, 0.35),
            offset: point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
        },
    ]
}

/// 글자 크기만 정한 상자.
pub fn txt(size: f32, color: u32) -> Div {
    div().text_size(px(size)).text_color(rgb(color))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    /// 강조색 바탕. 화면마다 하나.
    Primary,
    /// 올린 면 + 테두리.
    Secondary,
    /// 글자만.
    Ghost,
    /// 승인.
    Ok,
    /// 거절.
    No,
    /// 지우기·멈추기.
    Danger,
}

fn btn_base(id: ElementId, label: SharedString, kind: Btn, small: bool) -> Stateful<Div> {
    let d = div()
        .id(id)
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(if small { 30. } else { 34. }))
        .px(px(if small { 11. } else { 14. }))
        .rounded(px(9.))
        .text_size(px(if small { FS_SUB } else { FS_UI }))
        .font_weight(W_MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label);
    match kind {
        Btn::Primary => d
            .bg(rgb(ACCENT))
            .text_color(rgb(ON_ACCENT))
            .hover(|s| s.bg(rgb(ACCENT_HOVER))),
        Btn::Secondary => d
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(LINE2))
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(HOVER))),
        Btn::Ghost => d
            .text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT))),
        Btn::Ok => d
            .bg(rgba(alpha(GREEN, 0.16)))
            .border_1()
            .border_color(rgba(alpha(GREEN, 0.35)))
            .text_color(rgb(0x7fe0b2))
            .hover(|s| s.bg(rgba(alpha(GREEN, 0.26)))),
        Btn::No => d
            .border_1()
            .border_color(rgba(alpha(RED, 0.3)))
            .text_color(rgb(0xff9a9b))
            .hover(|s| s.bg(rgba(alpha(RED, 0.12)))),
        Btn::Danger => d
            .text_color(rgb(0xff9a9b))
            .hover(|s| s.bg(rgba(alpha(RED, 0.12)))),
    }
}

pub fn btn(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Btn) -> Stateful<Div> {
    btn_base(id.into(), label.into(), kind, false)
}

pub fn btn_sm(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Btn,
) -> Stateful<Div> {
    btn_base(id.into(), label.into(), kind, true)
}

/// 키 표시(⌘K 같은).
pub fn kbd(label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(LINE2))
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .child(label.into())
}

/// 상태 알약: 점 + 글.
pub fn pill(label: impl Into<SharedString>, tone: Tone) -> Div {
    let (bg, fg, dot) = tone.colors();
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(rgba(bg))
        .text_size(px(FS_XS))
        .font_weight(W_MEDIUM)
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .child(div().size(px(6.)).rounded_full().bg(rgb(dot)))
        .child(label.into())
}

/// 일하는 중을 알리는 알약. 점이 천천히 숨 쉰다.
pub fn pill_live(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Div {
    let (bg, fg, dot) = Tone::Work.colors();
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(rgba(bg))
        .text_size(px(FS_XS))
        .font_weight(W_MEDIUM)
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .child(breathing_dot(id, dot, 6.))
        .child(label.into())
}

/// 숨 쉬는 점(연결됨·일하는 중).
pub fn breathing_dot(id: impl Into<ElementId>, color: u32, size: f32) -> AnimationElement<Div> {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(rgb(color))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1800))
                .repeat()
                .with_easing(gpui::pulsating_between(0.35, 1.0)),
            |d, t| d.opacity(t),
        )
}

/// 숫자 배지. `loud`면 호박색 바탕(사람을 기다린다), 아니면 흐린 숫자.
pub fn count(n: usize, loud: bool) -> Div {
    let d = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .rounded_full()
        .text_size(px(FS_XS));
    if loud {
        d.bg(rgb(AMBER))
            .text_color(rgb(0x1a1203))
            .font_weight(W_SEMI)
            .child(n.to_string())
    } else {
        d.text_color(rgb(FAINT)).child(n.to_string())
    }
}

/// 분할 버튼 묶음 바탕.
pub fn seg() -> Div {
    div()
        .flex()
        .flex_none()
        .flex_row()
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(10.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

pub fn seg_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .h(px(26.))
        .px(px(12.))
        .rounded(px(7.))
        .text_size(px(FS_SM))
        .whitespace_nowrap()
        .cursor_pointer()
        .when(on, |d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        .when(!on, |d| {
            d.text_color(rgb(MUTED)).hover(|s| s.text_color(rgb(TEXT)))
        })
        .child(label.into())
}

/// 켜고 끄는 스위치. 손잡이가 미끄러진다(상태가 바뀔 때마다 새 움직임).
pub fn switch(id: impl Into<SharedString>, on: bool) -> Div {
    let id: SharedString = id.into();
    let knob = div()
        .absolute()
        .top(px(2.))
        .size(px(16.))
        .rounded_full()
        .bg(rgb(WHITE))
        .with_animation(
            ElementId::Name(format!("{id}-{on}").into()),
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
            move |d, t| {
                let (from, to) = if on { (2., 18.) } else { (18., 2.) };
                d.left(px(from + (to - from) * t))
            },
        );
    div()
        .relative()
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .bg(rgb(if on { ACCENT } else { LINE2 }))
        .child(knob)
}

/// 라디오 점.
pub fn radio_dot(on: bool) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded_full()
        .border(px(1.5))
        .border_color(rgb(if on { ACCENT } else { LINE2 }))
        .children(on.then(|| div().size(px(8.)).rounded_full().bg(rgb(ACCENT))))
}

/// 작은 머리글(목록 구역 이름).
pub fn section(t: impl Into<SharedString>) -> Div {
    div()
        .px(px(10.))
        .pt(px(16.))
        .pb(px(6.))
        .text_size(px(FS_XS))
        .text_color(rgb(FAINT))
        .child(t.into())
}

/// 빈 화면 안내.
pub fn empty(title: impl Into<SharedString>, body: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(32.))
        .size_full()
        .child(
            txt(FS_BODY + 1., TEXT)
                .font_weight(W_SEMI)
                .child(title.into()),
        )
        .child(
            txt(FS_SM, MUTED)
                .max_w(px(420.))
                .text_center()
                .child(body.into()),
        )
}

/// 행동 아이콘 칸(30px 둥근 사각형 + 글자).
pub fn icon_box(glyph: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(30.))
        .rounded(px(8.))
        .bg(rgba(alpha(color, 0.16)))
        .text_color(rgb(color))
        .text_size(px(FS_SM))
        .font_weight(W_SEMI)
        .child(glyph.into())
}

/// 단계 진행선: 지난 단계는 흐린 보라, 지금 단계는 강조색.
pub fn stage_path(stages: &[String], current: &str, label: impl Fn(&str) -> String) -> Div {
    let cur = stages.iter().position(|s| s == current);
    let mut row = div().flex().flex_row().gap(px(4.)).w_full();
    for (i, s) in stages.iter().enumerate() {
        let (bar, fg, w) = match cur {
            Some(c) if i < c => (ACCENT_DIM, FAINT, None),
            Some(c) if i == c => (ACCENT, TEXT, Some(W_SEMI)),
            _ => (LINE2, FAINT, None),
        };
        row = row.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(6.))
                .child(div().h(px(4.)).rounded(px(2.)).bg(rgb(bar)))
                .child(
                    txt(FS_XS, fg)
                        .when_some(w, |d, w| d.font_weight(w))
                        .truncate()
                        .child(label(s)),
                ),
        );
    }
    row
}

/// 새로 나타나는 것: 살짝 아래에서 떠오르며 보인다. id가 같으면 한 번만 움직인다.
pub fn rise_in<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(MS_ENTER)).with_easing(ease_out_quint()),
        |d, t| d.opacity(t).relative().top(px((1. - t) * 6.)),
    )
}

/// 옆에서 밀려 들어오는 패널.
pub fn slide_in<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(MS_PANEL)).with_easing(ease_out_quint()),
        |d, t| d.opacity(0.4 + 0.6 * t).relative().left(px((1. - t) * 24.)),
    )
}

/// 겹쳐 뜨는 창: 살짝 커지며 나타난다.
pub fn pop_in<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(MS_OVERLAY)).with_easing(ease_out_quint()),
        |d, t| d.opacity(t).relative().top(px((1. - t) * -8.)),
    )
}

/// 그냥 나타나기(배경 막).
pub fn fade_in<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(MS_OVERLAY)),
        |d, t| d.opacity(t),
    )
}

/// 입력 중 점 세 개. 차례로 밝아진다.
pub fn typing_dots(id: &str) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE));
    for i in 0..3 {
        let phase = i as f32 / 3.;
        row = row.child(
            div()
                .size(px(6.))
                .rounded_full()
                .bg(rgb(MUTED))
                .with_animation(
                    ElementId::Name(format!("{id}-dot{i}").into()),
                    Animation::new(Duration::from_millis(1100)).repeat(),
                    move |d, t| {
                        let x = (t + 1. - phase) % 1.;
                        let a = if x < 0.5 { x * 2. } else { (1. - x) * 2. };
                        d.opacity(0.25 + 0.75 * a)
                    },
                ),
        );
    }
    row
}
