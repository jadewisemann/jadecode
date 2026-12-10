//! 작은 공용 부품(GPUI `ui/parts.rs`를 nsh로 옮긴 것). 색·크기 토큰은 `jc_client_core::theme`.
//!
//! 화면 파일은 `use crate::parts::*;`로 토큰과 부품을 함께 받는다.

pub use jc_client_core::theme::*;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;

pub const W_MEDIUM: FontWeight = FontWeight(550);
pub const W_SEMI: FontWeight = FontWeight(600);
pub const W_BOLD: FontWeight = FontWeight(650);

/// 0xRRGGBB에 불투명도를 더한 색.
pub fn rgba_of(c: u32, a: f32) -> Rgba {
    rgba(alpha(c, a))
}

/// 크기·색을 정한 글.
pub fn txt(size: f32, color: u32, s: impl Into<SharedString>) -> Text {
    text(s.into()).text_size(px(size)).text_color(rgb(color))
}

/// 반응하는 글(내용이 시그널을 읽는다).
pub fn rtxt(size: f32, color: u32, s: impl Fn() -> String + 'static) -> Text {
    text(s).text_size(px(size)).text_color(rgb(color))
}

/// 작은 대문자 구역 제목.
pub fn section(t: impl Into<SharedString>) -> Text {
    text(t.into())
        .text_size(px(FS_XS))
        .font_weight(W_SEMI)
        .text_color(rgb(FAINT))
}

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

fn btn_colors(kind: Btn) -> (u32, u32, u32, u32) {
    // (바탕, 글, 테두리, hover 바탕)
    match kind {
        Btn::Primary => (ACCENT, ON_ACCENT, ACCENT, ACCENT_HOVER),
        Btn::Secondary => (SURF, TEXT, LINE2, HOVER),
        Btn::Ghost => (BG, MUTED, BG, HOVER),
        Btn::Ok => (GREEN, ON_ACCENT, GREEN, GREEN),
        Btn::No => (SURF, RED, LINE2, HOVER),
        Btn::Danger => (RED, WHITE, RED, RED),
    }
}

fn btn_base(label: SharedString, kind: Btn, small: bool) -> View {
    let (bg, fg, line, hover) = btn_colors(kind);
    let (h, px_, fs) = if small {
        (26., 10., FS_SUB)
    } else {
        (32., 14., FS_UI)
    };
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(h))
        .px(px(px_))
        .rounded(px(8.))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(line))
        .hover(move |s| s.bg(rgb(hover)))
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .child(
            text(label)
                .text_size(px(fs))
                .font_weight(W_MEDIUM)
                .text_color(rgb(fg)),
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
    if !shows_shortcuts() {
        return view().flex_none();
    }
    let label: SharedString = keys(&label.into()).into();
    view()
        .flex_none()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(LINE2))
        .bg(rgb(RAISED))
        .child(text(label).text_size(px(FS_XS)).text_color(rgb(MUTED)))
}

/// 상태 알약.
pub fn pill(label: impl Into<SharedString>, tone: Tone) -> View {
    let (bg, fg, dot) = tone.colors();
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(rgba(bg))
        .child(view().w(px(6.)).h(px(6.)).rounded_full().bg(rgb(dot)))
        .child(
            text(label.into())
                .text_size(px(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(rgb(fg)),
        )
}

/// 카드 상태 → 알약.
pub fn status_pill(status: &str, needs: bool) -> View {
    if needs {
        return pill("확인 필요", Tone::Wait);
    }
    match status {
        "working" => pill("일하는 중", Tone::Work),
        "done" => pill("끝남", Tone::Done),
        "blocked" | "failed" => pill(jc_client_core::format::status_label(status), Tone::Err),
        "waiting_human" => pill("확인 필요", Tone::Wait),
        _ => pill("대기", Tone::Idle),
    }
}

/// 수 표시(사이드바 배지). `loud`면 강조색.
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
                .text_size(px(FS_XS))
                .font_weight(W_SEMI)
                .text_color(if loud { rgb(ON_ACCENT) } else { rgb(MUTED) }),
        )
}

/// 빈 화면 안내.
pub fn empty(title: impl Into<SharedString>, body: impl Into<SharedString>) -> View {
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p(px(32.))
        .child(
            text(title.into())
                .text_size(px(FS_UI))
                .font_weight(W_SEMI)
                .text_color(rgb(TEXT)),
        )
        .child(txt(FS_SM, FAINT, body.into()))
}

/// 켜고 끄는 스위치(모양만; 누르면 할 일은 `.on_press`).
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
        .bg(move || if on() { rgb(ACCENT) } else { rgb(LINE2) })
        .role(AccessibilityRole::Switch)
        .child(
            view()
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(rgb(WHITE))
                .ml(move || if on2() { px(14.) } else { px(0.) }),
        )
}

/// 묶음 단추 줄(탭 같은 선택지).
pub fn seg() -> View {
    view()
        .flex_none()
        .flex_row()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(9.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

/// 묶음 단추 하나.
pub fn seg_item(label: impl Into<SharedString>, on: impl Fn() -> bool + Clone + 'static) -> View {
    let label = label.into();
    let on2 = on.clone();
    view()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(7.))
        .bg(move || if on() { rgb(RAISED) } else { rgb(SURF) })
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .child(
            text(label)
                .text_size(px(FS_SUB))
                .font_weight(W_MEDIUM)
                .text_color(move || if on2() { rgb(TEXT) } else { rgb(FAINT) }),
        )
}

/// 봇 얼굴(표정별 SVG). `vm::bot_svg`가 그린다.
pub fn avatar_mood(look: &vm::BotLook, mood: vm::Mood, size: f32) -> View {
    let markup = vm::bot_svg(&look.key, look.color, mood);
    let ring = if mood == vm::Mood::Work {
        rgba_of(look.color, 0.32)
    } else {
        rgba_of(look.color, 0.)
    };
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .border_2()
        .border_color(ring)
        .child(
            svg(nsh_core::element::ImageSrc::svg_markup(&markup))
                .w(px(size))
                .h(px(size)),
        )
}

/// 대화 속 봇 얼굴.
pub fn avatar(look: &vm::BotLook, size: f32) -> View {
    avatar_mood(look, vm::Mood::Talk, size)
}

/// 화면 머리(높이 60). 제목·단추를 자식으로 단다.
pub fn page_head() -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .h(px(60.))
        .px(px(24.))
        .border_b_1()
        .border_color(rgb(LINE))
}

/// 화면 제목과 작은 부제.
pub fn head_title(title: impl Into<SharedString>, sub: Option<String>) -> View {
    let v = view().flex_col().min_w(px(0.)).child(
        text(title.into())
            .text_size(px(FS_TITLE))
            .font_weight(W_BOLD)
            .text_color(rgb(TEXT))
            .truncate(),
    );
    match sub {
        Some(s) => v.child(txt(FS_SUB, FAINT, s).truncate()),
        None => v,
    }
}
