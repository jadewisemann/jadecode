//! 설정 · 외형: 레이아웃(데스크톱 배치), 빠른 묶음(기본·Orca 풍·Cursor 풍), 테마 견본, 강조색, 촘촘함,
//! 글자 크기, 모서리.
//!
//! 값은 이 기기의 설정 파일에 둔다(`prefs::save_look`). 고르면 곧장 셸이 새 외형으로 다시 그려지고
//! 이 탭이 그대로 열려 있다([`crate::appearance`]). 견본은 고른 테마와 상관없이 그 테마의 색 그대로
//! 그린다([`rgb_raw`]).

use crate::appearance;
use crate::parts::rgb;
use crate::parts::*;
use jc_client_core::look::{
    Accent, Corners, Density, Layout, Look, PRESETS, Palette, TextSize, Theme,
};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};

/// 구역 사이 간격(설정의 다른 탭과 같다).
const SECTION_GAP: f32 = 32.;

/// 외형 탭 본문.
pub fn content() -> View {
    let narrow = horizontal_size_class() == SizeClass::Compact;
    let presets = PRESETS.iter().fold(
        block(section_head(
            "빠른 묶음",
            Some(
                "테마·촘촘함·모서리를 한 번에 고릅니다. 고른 뒤 아래에서 하나씩 바꿔도 됩니다."
                    .into(),
            ),
        )),
        |b, p| b.child(preset_tile(p.key, p.name, p.desc, p.look)),
    );
    // 데스크톱 배치는 넓은 창에서만 뜻이 있다(휴대폰은 늘 같은 모양).
    let layout = (!narrow).then(|| {
        block(section_head(
            "레이아웃",
            Some("화면을 나누는 모양입니다. 곧장 바뀌고, ⌘K의 \"레이아웃 바꾸기\"로도 차례로 바꿉니다.".into()),
        ))
        .child(grid(
            Layout::ALL.iter().map(|l| layout_tile(*l)).collect(),
            2,
        ))
    });
    let themes = grid(
        Theme::ALL.iter().map(|t| theme_tile(*t)).collect(),
        if narrow { 2 } else { 3 },
    );
    let theme = block(section_head(
        "테마",
        Some("바탕과 글, 상태 색의 묶음입니다. ⌘K의 \"테마 바꾸기\"로도 차례로 바꿉니다.".into()),
    ))
    .child(themes);

    let accents = grid(
        Accent::ALL.iter().map(|a| accent_dot(*a)).collect(),
        if narrow { 3 } else { 4 },
    );
    let accent = block(section_head(
        "강조색",
        Some("단추·고른 줄·링크의 색입니다. 테마 기본을 고르면 테마가 정한 색을 씁니다.".into()),
    ))
    .child(accents);

    let density = choice_block(
        "촘촘함",
        "간격과 단추 높이입니다. 촘촘하게 하면 한 화면에 더 많이 보입니다.",
        "density",
        Density::ALL.iter().map(|d| (d.key(), d.name())).collect(),
        |l| l.density.key(),
        |l, k| l.density = Density::from_key(k).unwrap_or_default(),
    );
    let text = choice_block(
        "글자 크기",
        "화면의 모든 글 크기입니다.",
        "text",
        TextSize::ALL.iter().map(|d| (d.key(), d.name())).collect(),
        |l| l.text.key(),
        |l, k| l.text = TextSize::from_key(k).unwrap_or_default(),
    );
    let corners = choice_block(
        "모서리",
        "카드·단추·입력칸의 모서리 모양입니다.",
        "corners",
        Corners::ALL.iter().map(|d| (d.key(), d.name())).collect(),
        |l| l.corners.key(),
        |l, k| l.corners = Corners::from_key(k).unwrap_or_default(),
    );
    let reset = view().flex_row().child(
        btn_sm("기본으로 되돌리기", Btn::Secondary)
            .test_id("appear-reset")
            .on_press(|| appearance::set(Look::default())),
    );

    let column = || {
        view()
            .flex_1()
            .flex_col()
            .min_w(px(0.))
            .gap(px(SECTION_GAP))
    };
    let cols = if narrow {
        view().flex_col().gap(px(SECTION_GAP))
    } else {
        view().flex_row().items_start().gap(px(28.))
    };
    let left = match layout {
        Some(l) => column().child(l),
        None => column(),
    };
    cols.child(left.child(presets).child(theme)).child(
        column()
            .child(accent)
            .child(density)
            .child(text)
            .child(corners)
            .child(reset),
    )
}

/// `per`개씩 줄지어 놓는다(칸은 폭을 나눠 갖는다). 마지막 줄의 빈자리는 비워 둔다.
fn grid(items: Vec<View>, per: usize) -> View {
    let mut col = view().flex_col().gap(px(10.));
    let mut it = items.into_iter().peekable();
    while it.peek().is_some() {
        let mut row = view().flex_row().gap(px(10.));
        for _ in 0..per {
            row = row.child(match it.next() {
                Some(v) => v.flex_1().min_w(px(0.)),
                None => view().flex_1(),
            });
        }
        col = col.child(row);
    }
    col
}

/// 구역 하나(머리 아래 줄들).
fn block(head: View) -> View {
    view().flex_col().gap(px(10.)).child(head)
}

/// 라디오처럼 하나를 고르는 상태(접근성).
fn radio_state(on: impl Fn() -> bool + 'static) -> impl Fn() -> AccessibilityState + 'static {
    move || AccessibilityState {
        checked: Some(if on() { Checked::True } else { Checked::False }),
        ..Default::default()
    }
}

/// 고른 것을 감싸는 강조색 테두리(고르면 나타난다).
fn chosen_ring(on: impl Fn() -> bool + 'static, radius: f32) -> View {
    view()
        .absolute()
        .inset(px(-1.))
        .rounded(rad(radius))
        .border(px(2.))
        .border_color(rgb(ACCENT))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .opacity(move || if on() { 1f32 } else { 0. })
        .eased_ms(MS_STATE)
}

/// 빠른 묶음 하나: 이름, 설명, 그 묶음 테마의 작은 견본.
fn preset_tile(key: &'static str, name: &'static str, desc: &'static str, look: Look) -> View {
    let on = move || appearance::get() == look;
    pressable(
        view()
            .relative()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .px(sp(SP_3))
            .py(px(10.))
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        RAISED,
        HOVER,
    )
    .test_id(&format!("appear-preset-{key}"))
    .role(AccessibilityRole::Radio)
    .label(format!("묶음 {name}"))
    .accessibility_state(radio_state(on))
    .on_press(move || appearance::set(look))
    .child(chosen_ring(on, R_LG))
    .child(mini_preview(&look.palette(), Some(44.), 30.))
    .child(
        view()
            .flex_col()
            .gap(px(2.))
            .child(txt(FS_UI, TEXT, name).font_weight(W_MEDIUM))
            .child(txt(FS_XS, FAINT, desc)),
    )
}

/// 테마 견본 하나: 그 테마 색으로 그린 작은 창과 이름.
fn theme_tile(t: Theme) -> View {
    let on = move || appearance::get().theme == t;
    // 강조색을 바꿨으면 견본에도 그 강조색을 입힌다(고를 때 결과를 미리 본다).
    let accent = appearance::get_untracked().accent;
    let palette = Look {
        theme: t,
        accent,
        ..Look::default()
    }
    .palette();
    pressable(
        view()
            .relative()
            .flex_col()
            .gap(px(8.))
            .p(px(8.))
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        RAISED,
        HOVER,
    )
    .test_id(&format!("appear-theme-{}", t.key()))
    .role(AccessibilityRole::Radio)
    .label(format!("테마 {}", t.name()))
    .accessibility_state(radio_state(on))
    .on_press(move || appearance::update(|l| l.theme = t))
    .child(chosen_ring(on, R_LG))
    .child(mini_preview(&palette, None, 64.))
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(txt(FS_SM, TEXT, t.name()).font_weight(W_MEDIUM))
            .child(txt(FS_XS, FAINT, t.key())),
    )
}

/// 테마 색으로 그린 작은 창: 사이드바, 제목 줄, 카드 하나(강조 점·상태 점). 폭이 `None`이면 칸을 채운다.
fn mini_preview(p: &Palette, w: Option<f32>, h: f32) -> View {
    let bar = |w: f32, c: u32| view().w(px(w)).h(px(4.)).rounded_full().bg(rgb_raw(c));
    let dot = |c: u32| view().w(px(6.)).h(px(6.)).rounded_full().bg(rgb_raw(c));
    let small = h < 40.;
    let side_w = if small { 10. } else { 24. };
    let frame = match w {
        Some(w) => view().flex_none().w(px(w)),
        None => view().w_full(),
    };
    frame
        .h(px(h))
        .flex_row()
        .overflow_hidden()
        .rounded(px(6.))
        .bg(rgb_raw(p.bg))
        .border_1()
        .border_color(rgb_raw(p.line))
        .accessibility_elements_hidden(true)
        .child(
            view()
                .w(px(side_w))
                .h_full()
                .bg(rgb_raw(p.sidebar))
                .flex_col()
                .gap(px(3.))
                .p(px(3.))
                .child(bar(side_w - 8., p.accent))
                .child(bar(side_w - 10., p.faint)),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.))
                .p(px(if small { 3. } else { 6. }))
                .child(bar(if small { 14. } else { 34. }, p.text))
                .child(
                    view()
                        .flex_col()
                        .gap(px(3.))
                        .p(px(if small { 2. } else { 4. }))
                        .rounded(px(4.))
                        .bg(rgb_raw(p.surf))
                        .border_1()
                        .border_color(rgb_raw(p.line))
                        .child(bar(if small { 10. } else { 30. }, p.muted))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(3.))
                                .child(dot(p.accent))
                                .child(dot(p.green))
                                .child(dot(p.amber)),
                        ),
                ),
        )
}

/// 강조색 하나(둥근 점과 이름). `테마 기본`은 지금 테마가 정한 색을 보인다.
fn accent_dot(a: Accent) -> View {
    let on = move || appearance::get().accent == a;
    let now = appearance::get_untracked();
    let light = now.theme.is_light();
    let color = a.color(light).unwrap_or_else(|| now.theme.palette().accent);
    pressable(
        view()
            .relative()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .pl(px(6.))
            .pr(px(10.))
            .py(px(5.))
            .rounded_full()
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        RAISED,
        HOVER,
    )
    .test_id(&format!("appear-accent-{}", a.key()))
    .role(AccessibilityRole::Radio)
    .label(format!("강조색 {}", a.name()))
    .accessibility_state(radio_state(on))
    .on_press(move || appearance::update(|l| l.accent = a))
    .child(
        view()
            .absolute()
            .inset(px(-1.))
            .rounded_full()
            .border(px(2.))
            .border_color(rgb(ACCENT))
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .opacity(move || if on() { 1f32 } else { 0. })
            .eased_ms(MS_STATE),
    )
    .child(
        view()
            .w(px(16.))
            .h(px(16.))
            .rounded_full()
            .bg(rgb_raw(color)),
    )
    .child(txt(FS_SUB, TEXT, a.name()))
}

/// 묶음 단추로 하나를 고르는 구역(촘촘함·글자 크기·모서리). 단추마다 `appear-<id>-<key>`.
fn choice_block(
    title: &'static str,
    note: &'static str,
    id: &'static str,
    items: Vec<(&'static str, &'static str)>,
    get: fn(&Look) -> &'static str,
    put: fn(&mut Look, &str),
) -> View {
    let seg = items.into_iter().fold(seg(), |row, (key, name)| {
        row.child(
            seg_item(name, move || get(&appearance::get()) == key)
                .test_id(&format!("appear-{id}-{key}"))
                .on_press(move || appearance::update(|l| put(l, key))),
        )
    });
    block(section_head(title, Some(note.into()))).child(view().flex_row().child(seg))
}

/// 레이아웃 하나: 지금 테마 색으로 그린 배치 모형, 이름, 설명. 시험 id `layout-<key>`.
fn layout_tile(l: Layout) -> View {
    let on = move || appearance::layout() == l;
    pressable(
        view()
            .relative()
            .flex_col()
            .gap(px(8.))
            .p(px(8.))
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        RAISED,
        HOVER,
    )
    .test_id(&format!("layout-{}", l.key()))
    .role(AccessibilityRole::Radio)
    .label(format!("레이아웃 {}", l.name()))
    .accessibility_state(radio_state(on))
    .on_press(move || appearance::set_layout(l))
    .child(chosen_ring(on, R_LG))
    .child(layout_preview(l))
    .child(
        view()
            .flex_col()
            .gap(px(2.))
            .child(txt(FS_SM, TEXT, l.name()).font_weight(W_MEDIUM))
            .child(txt(FS_XS, FAINT, l.desc()).truncate()),
    )
}

/// 배치 모형(높이 64): 칸 나눔만 토큰 색으로 그린다.
fn layout_preview(l: Layout) -> View {
    let bar = |w: f32, c: u32| view().w(px(w)).h(px(3.)).rounded_full().bg(rgb(c));
    let side = |w: f32, c: u32| {
        view()
            .flex_none()
            .w(px(w))
            .h_full()
            .bg(rgb(c))
            .border_r_1()
            .border_color(rgb(LINE))
            .flex_col()
            .gap(px(3.))
            .p(px(3.))
    };
    let lines = |v: View, n: usize, c: u32| {
        (0..n).fold(v, |v, i| v.child(bar(if i % 2 == 0 { 12. } else { 9. }, c)))
    };
    let col = || {
        view()
            .flex_1()
            .flex_col()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(2.))
            .bg(rgb(PANEL))
            .child(view().h(px(6.)).rounded(px(2.)).bg(rgb(SURF)))
            .child(view().h(px(6.)).rounded(px(2.)).bg(rgb(SURF)))
    };
    let kanban = |n: usize| {
        (0..n).fold(view().flex_1().flex_row().gap(px(3.)).p(px(4.)), |v, _| {
            v.child(col())
        })
    };
    let chat = || {
        view()
            .flex_1()
            .flex_col()
            .justify_end()
            .gap(px(3.))
            .p(px(5.))
            .child(bar(22., MUTED))
            .child(view().flex_row().justify_end().child(bar(16., ACCENT)))
            .child(bar(26., MUTED))
            .child(
                view()
                    .h(px(6.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(rgb(LINE2)),
            )
    };
    let body = match l {
        Layout::Classic => view()
            .flex_1()
            .flex_row()
            .child(lines(side(20., SIDEBAR).child(bar(12., ACCENT)), 3, FAINT))
            .child(kanban(3)),
        Layout::Worktree => view()
            .flex_1()
            .flex_col()
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .child(side(7., SIDEBAR))
                    .child(lines(side(20., SIDEBAR), 5, FAINT))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .child(
                                view()
                                    .h(px(6.))
                                    .flex_row()
                                    .gap(px(2.))
                                    .px(px(2.))
                                    .bg(rgb(SIDEBAR))
                                    .child(view().w(px(10.)).h_full().bg(rgb(BG)))
                                    .child(view().w(px(10.)).h_full()),
                            )
                            .child(chat()),
                    )
                    .child(
                        view()
                            .flex_none()
                            .w(px(18.))
                            .h_full()
                            .bg(rgb(PANEL))
                            .border_l_1()
                            .border_color(rgb(LINE))
                            .flex_col()
                            .gap(px(2.))
                            .p(px(3.))
                            .child(bar(8., GREEN))
                            .child(bar(10., RED))
                            .child(bar(7., GREEN)),
                    ),
            )
            .child(
                view()
                    .h(px(4.))
                    .bg(rgb(SIDEBAR))
                    .border_t_1()
                    .border_color(rgb(LINE)),
            ),
        Layout::Project => view()
            .flex_1()
            .flex_row()
            .child(lines(side(20., SIDEBAR), 3, FAINT))
            .child(chat())
            .child(
                view()
                    .flex_none()
                    .w(px(24.))
                    .h_full()
                    .bg(rgb(PANEL))
                    .border_l_1()
                    .border_color(rgb(LINE))
                    .flex_col()
                    .gap(px(3.))
                    .p(px(3.))
                    .child(bar(10., FAINT))
                    .child(bar(16., MUTED))
                    .child(bar(14., MUTED))
                    .child(bar(10., FAINT))
                    .child(bar(16., MUTED)),
            ),
        Layout::Focus => view()
            .flex_1()
            .flex_row()
            .child(side(7., SIDEBAR).child(bar(3., ACCENT)))
            .child(kanban(4)),
    };
    view()
        .w_full()
        .h(px(64.))
        .flex_col()
        .overflow_hidden()
        .rounded(px(6.))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(LINE))
        .accessibility_elements_hidden(true)
        .child(body)
}
