//! 설정 · 외형: 미리보기, 프리셋, 테마, 강조색, 글꼴(화면·코드), 크기와 간격(글자 크기·코드 글자 크기·
//! 줄 간격·촘촘함), 모서리, 움직임, 레이아웃(데스크톱 배치).
//!
//! 값은 이 기기의 설정 파일에 둔다(`prefs::save_look`). 고르면 곧장 셸이 새 외형으로 다시 그려지고
//! 이 탭이 그대로 열려 있다([`crate::appearance`]). 맨 위 미리보기도 지금 외형으로 다시 그려진다. 테마 견본은
//! 고른 테마와 상관없이 그 테마의 색 그대로 그린다([`rgb_raw`]). 좁은 화면(휴대폰)에서는 줄마다 이름 아래에
//! 고르는 단추를 둔다.

use crate::appearance;
use crate::overlay::{Ime, field};
use crate::parts::reduce_motion;
use crate::parts::rgb;
use crate::parts::*;
use jc_client_core::look::{
    Accent, Bundled, CODE_MAX, CODE_MIN, Corners, Density, FontName, Layout, Leading, Look,
    MonoFont, MotionPref, PCT_STEP, PRESETS, Palette, TEXT_MAX, TEXT_MIN, TextSize, Theme,
    UI_FALLBACK, UiFont, snap_pct,
};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};

/// 구역 사이 간격(설정의 다른 탭과 같다).
const SECTION_GAP: f32 = 32.;

thread_local! {
    /// 외형 탭을 내린 자리와 그때의 외형·배치. 외형을 바꾸면 셸이 통째로 다시 그려져 스크롤이 새로 생기는데,
    /// 바뀐 외형으로 다시 그려진 것이면 보던 자리에서 시작한다(누를 때마다 맨 위로 튀지 않게).
    static SCROLL: std::cell::Cell<(Option<(Look, Layout)>, f32)> =
        const { std::cell::Cell::new((None, 0.)) };
}

/// 외형 탭의 스크롤에 보던 자리를 잇는다(`settings::scroll_body`). 외형·배치가 그대로인데 다시 만들어지면
/// (탭을 새로 엶) 맨 위에서 시작한다.
pub fn keep_scroll(sc: Scroll) -> Scroll {
    let now = (appearance::get_untracked(), appearance::layout_untracked());
    let (built, y) = SCROLL.get();
    let y = if built.is_some_and(|b| b != now) {
        y
    } else {
        0.
    };
    SCROLL.set((Some(now), y));
    let sc = sc.on_scroll(|e: &ScrollEvent| {
        SCROLL.set((SCROLL.get().0, e.offset.y.0));
    });
    if y > 0. {
        sc.content_offset(point(px(0.), px(y)))
    } else {
        sc
    }
}

/// 다음에 외형이 바뀌어 탭이 다시 만들어질 때 `y`만큼 내려간 자리에서 보이게 한다(스크린샷 순회).
pub fn scroll_on_next_look(y: f32) {
    let now = (appearance::get_untracked(), appearance::layout_untracked());
    SCROLL.set((Some(now), y));
}

/// 보던 자리를 잊는다(설정 탭을 바꿀 때).
pub fn forget_scroll() {
    SCROLL.set((None, 0.));
}

/// 좁은 화면(휴대폰)인가.
fn narrow() -> bool {
    horizontal_size_class() == SizeClass::Compact
}

/// 외형 탭 본문: 위에서부터 미리보기 · 프리셋 · 테마 · 강조색 · 글꼴 · 크기와 간격 · 모서리 · 움직임 · 레이아웃.
pub fn content() -> View {
    let narrow = narrow();
    let presets = grid(
        PRESETS
            .iter()
            .map(|p| preset_tile(p.key, p.name, p.desc, p.look))
            .collect(),
        if narrow { 1 } else { 2 },
    );
    let presets = block(section_head(
        "프리셋",
        Some("테마·글꼴·크기를 한 번에 고릅니다. 고른 뒤 아래에서 하나씩 바꿔도 됩니다.".into()),
    ))
    .test_id("appear-presets")
    .child(presets);

    let theme = block(section_head(
        "테마",
        Some("바탕과 글, 상태 색의 묶음입니다. ⌘K의 \"테마 바꾸기\"로도 차례로 바꿉니다.".into()),
    ))
    .child(grid(
        Theme::ALL.iter().map(|t| theme_tile(*t)).collect(),
        if narrow { 2 } else { 4 },
    ));

    let accent = block(section_head(
        "강조색",
        Some("단추·고른 줄·링크의 색입니다. 테마 기본을 고르면 테마가 정한 색을 씁니다.".into()),
    ))
    .child(grid(
        Accent::ALL.iter().map(|a| accent_dot(*a)).collect(),
        if narrow { 2 } else { 4 },
    ));

    let fonts = block(section_head(
        "글꼴",
        Some(
            "Pretendard와 JetBrains Mono는 앱에 들어 있어 어느 기기에서나 같습니다. 다른 글꼴은 \
             이 기기에 있어야 하고, 없으면 시스템 글꼴로 보입니다."
                .into(),
        ),
    ))
    .test_id("appear-fonts")
    .child(sub_head("화면 글꼴"))
    .child(font_picker(FontKind::Ui, narrow))
    .child(sub_head("코드 글꼴"))
    .child(font_picker(FontKind::Mono, narrow));

    let sizes = block(section_head(
        "크기와 간격",
        Some("글자 크기는 작게·보통·크게 말고도 5%씩 고를 수 있습니다.".into()),
    ))
    .test_id("appear-sizes")
    .child(rows(vec![
        opt_row(
            "글자 크기",
            "화면의 모든 글 크기입니다.",
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(sp(SP_2))
                .child(seg_of(
                    "text",
                    TextSize::ALL.iter().map(|t| (t.key(), t.name())).collect(),
                    |l| l.text_size().map_or("", |t| t.key()),
                    |l, k| {
                        if let Some(t) = TextSize::from_key(k) {
                            l.text_pct = t.pct();
                        }
                    },
                ))
                .child(stepper(
                    "text",
                    "글자 크기",
                    |l| l.text_pct,
                    |l, v| l.text_pct = snap_pct(v, TEXT_MIN, TEXT_MAX),
                    (TEXT_MIN, TEXT_MAX),
                )),
            narrow,
        ),
        opt_row(
            "코드 글자 크기",
            "diff·로그·명령처럼 고정폭으로 쓰는 글입니다. 글자 크기에 한 번 더 곱합니다.",
            stepper(
                "code",
                "코드 글자 크기",
                |l| l.code_pct,
                |l, v| l.code_pct = snap_pct(v, CODE_MIN, CODE_MAX),
                (CODE_MIN, CODE_MAX),
            ),
            narrow,
        ),
        opt_row(
            "줄 간격",
            "글 줄 사이의 높이입니다. 보통은 글꼴이 정한 그대로입니다.",
            seg_of(
                "leading",
                Leading::ALL.iter().map(|d| (d.key(), d.name())).collect(),
                |l| l.leading.key(),
                |l, k| l.leading = Leading::from_key(k).unwrap_or_default(),
            ),
            narrow,
        ),
        opt_row(
            "촘촘함",
            "간격과 단추 높이입니다. 촘촘하면 한 화면에 더 많이, 넉넉하면 누르기 편합니다.",
            seg_of(
                "density",
                Density::ALL.iter().map(|d| (d.key(), d.name())).collect(),
                |l| l.density.key(),
                |l, k| l.density = Density::from_key(k).unwrap_or_default(),
            ),
            narrow,
        ),
    ]));

    let corners = block(section_head("모서리", None)).child(rows(vec![opt_row(
        "모서리 모양",
        "카드·단추·입력칸의 모서리입니다.",
        seg_of(
            "corners",
            Corners::ALL.iter().map(|d| (d.key(), d.name())).collect(),
            |l| l.corners.key(),
            |l, k| l.corners = Corners::from_key(k).unwrap_or_default(),
        ),
        narrow,
    )]));

    let motion = block(section_head("움직임", None)).child(rows(vec![opt_row(
        "화면 움직임",
        "줄이기는 밀리고 커지는 움직임을 빼고 흐려짐만 남깁니다. 끄기는 모든 전환을 끕니다.",
        // 휴대폰은 고르는 단추가 이름 아래 왼쪽에 놓이므로 알림 줄도 왼쪽에 맞춘다.
        {
            let col = view().flex_col().gap(sp(SP_1));
            if narrow {
                col.items_start()
            } else {
                col.items_end()
            }
        }
        .child(seg_of(
            "motion",
            MotionPref::ALL
                .iter()
                .map(|d| (d.key(), d.name()))
                .collect(),
            |l| l.motion.key(),
            |l, k| l.motion = MotionPref::from_key(k).unwrap_or_default(),
        ))
        .child(
            rtxt(FS_XS, FAINT, || {
                let device = if nsh_core::prelude::reduce_motion() {
                    "켜짐"
                } else {
                    "꺼짐"
                };
                format!("기기 설정: 동작 줄이기 {device}")
            })
            .test_id("appear-motion-system-note"),
        )
        .child(rtxt(FS_XS, MUTED, motion_now).test_id("appear-motion-now")),
        narrow,
    )]));

    // 데스크톱 배치는 넓은 창에서만 뜻이 있다(휴대폰은 늘 같은 모양).
    let layout = (!narrow).then(|| {
        block(section_head(
            "레이아웃",
            Some("화면을 나누는 모양입니다. 곧장 바뀌고, ⌘K의 \"레이아웃 바꾸기\"로도 차례로 바꿉니다.".into()),
        ))
        .child(grid(
            Layout::ALL.iter().map(|l| layout_tile(*l)).collect(),
            4,
        ))
    });

    let col = view()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(preview_block(narrow))
        .child(presets)
        .child(theme)
        .child(accent)
        .child(fonts)
        .child(sizes)
        .child(corners)
        .child(motion);
    match layout {
        Some(l) => col.child(l),
        None => col,
    }
}

/// 지금 움직임이 어떤가(외형의 "움직임"과 기기 설정을 함께 본 결과).
fn motion_now() -> String {
    let now = if !reduce_motion() {
        "있음"
    } else if motion_ms(MS_FAST) == 0. {
        "없음"
    } else {
        "줄임"
    };
    format!("지금: 움직임 {now}")
}

// =====================================================================
// 미리보기
// =====================================================================

/// 맨 위 미리보기: 지금 외형(색·글꼴·크기·간격·모서리) 그대로 그린 카드, 말풍선, 코드 한 줄, 단추.
/// 외형을 바꾸면 셸과 함께 다시 그려져 곧장 바뀐다. 오른쪽 위에 "외형 되돌리기".
fn preview_block(narrow: bool) -> View {
    let reset = btn_sm("외형 되돌리기", Btn::Secondary)
        .test_id("appear-reset")
        .label("외형을 모두 기본으로 되돌리기")
        .on_press(appearance::reset);
    let head = view()
        .flex_row()
        .items_start()
        .gap(sp(SP_3))
        .child(
            section_head(
                "미리보기",
                Some("아래에서 고른 것이 곧장 여기와 앱 전체에 보입니다.".into()),
            )
            .flex_1()
            .min_w(px(0.)),
        )
        .child(reset);

    let card = view()
        .flex_col()
        .gap(sp(SP_2))
        .p(sp(SP_3))
        .rounded(rad(R_CARD))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(
                    txt(FS_UI, TEXT, "로그인 단추가 사파리에서 눌리지 않음")
                        .font_weight(W_MEDIUM)
                        .flex_1()
                        .min_w(px(0.))
                        .number_of_lines(2u32),
                )
                .child(pill("확인 필요", Tone::Wait)),
        )
        .child(
            txt(
                FS_SM,
                MUTED,
                "고객 문의 · iOS 17 사파리에서만 생깁니다. 워커가 원인을 찾았습니다.",
            )
            .line_height(lh(19.)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(FS_MICRO, FAINT, "jc/safari-login").code_inline(FS_MICRO))
                .child(view().flex_1())
                .child(diff_counts(12, 3, FS_XS)),
        );

    let chat = view()
        .flex_col()
        .gap(sp(SP_2))
        .child(
            view().flex_row().justify_end().child(
                view()
                    .max_w(px(260.))
                    .px(sp(SP_3))
                    .py(sp(SP_2))
                    .rounded(rad(R_LG))
                    .bg(rgb(HUMAN_BUBBLE))
                    .child(txt(FS_BODY, TEXT, "이 버그 오늘 안에 고쳐 줘")),
            ),
        )
        .child(
            txt(
                FS_BODY,
                BODY,
                "카드를 만들고 워커를 붙였습니다. 사파리의 터치 이벤트 처리에서 원인을 찾았어요.",
            )
            .line_height(lh(23.)),
        );

    let code = view()
        .flex_col()
        .gap(px(2.))
        .px(sp(SP_3))
        .py(sp(SP_2))
        .rounded(rad(R_INPUT))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(LINE))
        .test_id("appear-preview-code")
        // diff 줄은 접지 않는다(진짜 diff 보기처럼). 코드 글자를 키워 넘치면 잘린다.
        .child(
            txt(12., RED_SOFT, "- btn.on(\"click\", login);")
                .code(12.)
                .line_height(clh(18.))
                .number_of_lines(1u32)
                .truncate(),
        )
        .child(
            txt(12., GREEN_SOFT, "+ btn.on(\"pointerup\", login); // 한글")
                .code(12.)
                .line_height(clh(18.))
                .number_of_lines(1u32)
                .truncate(),
        );

    let buttons = view()
        .flex_row()
        .flex_wrap()
        .gap(sp(SP_2))
        .child(btn_sm("승인", Btn::Primary).test_id("appear-preview-primary"))
        .child(btn_sm("나중에", Btn::Secondary));

    let left = view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(sp(SP_3))
        .child(card)
        .child(buttons);
    let right = view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(sp(SP_3))
        .child(chat)
        .child(code);
    let body = if narrow {
        view().flex_col().gap(sp(SP_3)).child(left).child(right)
    } else {
        view()
            .flex_row()
            .items_start()
            .gap(sp(SP_4))
            .child(left)
            .child(right)
    };
    block(head).child(
        view()
            .test_id("appear-preview")
            .accessibility_elements_hidden(true)
            .p(sp(SP_4))
            .rounded(rad(R_XL))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .child(body),
    )
}

// =====================================================================
// 줄·묶음 단추·크기 단추
// =====================================================================

/// 구역 안의 작은 제목(글꼴의 "화면 글꼴"·"코드 글꼴").
fn sub_head(t: &'static str) -> Text {
    txt(FS_SM, MUTED, t).font_weight(W_MEDIUM)
}

/// 설정 줄 묶음: 한 판 안에 줄마다 선으로 가른다.
fn rows(items: Vec<View>) -> View {
    let n = items.len();
    items.into_iter().enumerate().fold(
        view()
            .flex_col()
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        |col, (i, row)| {
            let row = if i + 1 < n {
                row.border_b_1().border_color(rgb(LINE))
            } else {
                row
            };
            col.child(row)
        },
    )
}

/// 설정 한 줄: 왼쪽에 이름과 설명, 오른쪽에 고르는 것. 좁은 화면에서는 고르는 것을 아래에 둔다.
fn opt_row(title: &'static str, note: &'static str, control: View, narrow: bool) -> View {
    let text = view()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM))
        .child(txt(FS_SUB, FAINT, note));
    let row = view().px(sp(SP_4)).py(sp(SP_3)).gap(sp(SP_3));
    if narrow {
        row.flex_col()
            .items_start()
            .child(text)
            .child(view().flex_row().flex_wrap().child(control))
    } else {
        row.flex_row()
            .items_center()
            .child(text.flex_1())
            .child(view().flex_none().flex_row().child(control))
    }
}

/// 묶음 단추로 하나를 고른다. 단추마다 `appear-<id>-<key>`.
fn seg_of(
    id: &'static str,
    items: Vec<(&'static str, &'static str)>,
    get: fn(&Look) -> &'static str,
    put: fn(&mut Look, &str),
) -> View {
    items.into_iter().fold(seg(), |row, (key, name)| {
        row.child(
            seg_item(name, move || get(&appearance::get()) == key)
                .test_id(&format!("appear-{id}-{key}"))
                .on_press(move || appearance::update(|l| put(l, key))),
        )
    })
}

/// 백분율을 5%씩 바꾸는 −/+ 단추와 지금 값. `appear-<id>-dec`·`appear-<id>-value`·`appear-<id>-inc`.
fn stepper(
    id: &'static str,
    what: &'static str,
    get: fn(&Look) -> u8,
    put: fn(&mut Look, i32),
    (min, max): (u8, u8),
) -> View {
    let step = PCT_STEP as i32;
    let button = |sign: i32, glyph: &'static str, suffix: &'static str, label: String| {
        let edge = move || {
            let v = get(&appearance::get());
            if sign < 0 { v <= min } else { v >= max }
        };
        // 묶음 단추(`seg_item`)와 같은 크기: 같은 줄의 묶음과 높이·글 줄이 맞는다.
        view()
            .px(px(10.))
            .py(px(4.))
            .flex_row()
            .items_center()
            .justify_center()
            .rounded(rad(R_MD - 1.))
            .cursor_pointer()
            .hover(|x| x.bg(rgb(HOVER)))
            .eased()
            .opacity(move || if edge() { 0.4f32 } else { 1. })
            .role(AccessibilityRole::Button)
            .label(label)
            .disabled(edge)
            .test_id(&format!("appear-{id}-{suffix}"))
            .on_press(move || {
                let v = get(&appearance::get_untracked()) as i32;
                appearance::update(|l| put(l, v + sign * step));
            })
            .child(txt(FS_SUB, TEXT, glyph).font_weight(W_MEDIUM))
    };
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(rad(R_MD + 1.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(button(-1, "−", "dec", format!("{what} 줄이기")))
        .child(
            rtxt(FS_SUB, TEXT, move || {
                format!("{}%", get(&appearance::get()))
            })
            .font_weight(W_MEDIUM)
            .text_center()
            .min_w(px(52.))
            .test_id(&format!("appear-{id}-value"))
            .role(AccessibilityRole::Text)
            .label(what),
        )
        .child(button(1, "+", "inc", format!("{what} 키우기")))
}

// =====================================================================
// 글꼴
// =====================================================================

/// 화면 글꼴인가 코드 글꼴인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontKind {
    Ui,
    Mono,
}

impl FontKind {
    /// 시험 id 머리(`appear-font-*`·`appear-mono-*`).
    fn id(self) -> &'static str {
        match self {
            FontKind::Ui => "font",
            FontKind::Mono => "mono",
        }
    }

    /// 글꼴 견본에 쓰는 글.
    fn sample(self) -> &'static str {
        match self {
            FontKind::Ui => "가나다 Aa 123",
            FontKind::Mono => "fn 한글() {}",
        }
    }

    /// 지금 고른 글꼴의 시험 키.
    fn current_key(self, l: &Look) -> &'static str {
        match self {
            FontKind::Ui => l.font.key(),
            FontKind::Mono => l.mono.key(),
        }
    }

    /// 지금 직접 적은 이름(직접 입력을 골랐을 때).
    fn custom_name(self, l: &Look) -> Option<&'static str> {
        match (self, l.font, l.mono) {
            (FontKind::Ui, UiFont::Custom(n), _) | (FontKind::Mono, _, MonoFont::Custom(n)) => {
                Some(n.as_str())
            }
            _ => None,
        }
    }

    fn set_custom(self, n: FontName) {
        match self {
            FontKind::Ui => appearance::update(|l| l.font = UiFont::Custom(n)),
            FontKind::Mono => appearance::update(|l| l.mono = MonoFont::Custom(n)),
        }
    }
}

/// 글꼴 하나를 보이는 데 쓰는 값.
struct FontItem {
    key: &'static str,
    name: &'static str,
    note: &'static str,
    /// 견본을 그릴 글꼴 목록(`None`: 시스템 글꼴).
    family: Option<String>,
    /// 이 기기에 없을 수 있다고 알릴 것인가(앱에 든 것·기본값은 묻지 않는다).
    check: bool,
}

/// 글꼴 목록(타일)과 "직접 입력". 고르면 곧장 바뀐다. 직접 입력은 이름을 적고 Enter나 "적용"을 누른다.
fn font_picker(kind: FontKind, narrow: bool) -> View {
    // 앱에 든 글꼴은 고르기 전에도 견본을 그 글꼴로 보인다(엔진마다 한 번 등록한다).
    for b in Bundled::ALL {
        appearance::register(b);
    }
    let items: Vec<FontItem> = match kind {
        FontKind::Ui => UiFont::LIST
            .iter()
            .map(|f| FontItem {
                key: f.key(),
                name: f.name(),
                note: f.note(),
                // 시스템 기본의 견본은 셸에 건 다른 글꼴을 물려받지 않게 시스템 글꼴로 정한다.
                family: f.family().or_else(|| Some(UI_FALLBACK.into())),
                check: *f != UiFont::System && f.bundled().is_none(),
            })
            .collect(),
        FontKind::Mono => MonoFont::LIST
            .iter()
            .map(|f| FontItem {
                key: f.key(),
                name: f.name(),
                note: f.note(),
                family: Some(f.family().into_owned()),
                // macOS·iOS의 SF Mono는 이름으로 잡히지 않아도 `ui-monospace`로 그려진다: 묻지 않는다.
                check: *f != MonoFont::Default
                    && f.bundled().is_none()
                    && !(cfg!(target_vendor = "apple") && *f == MonoFont::SfMono),
            })
            .collect(),
    };
    let now = appearance::get_untracked();
    let custom_now = kind.custom_name(&now);
    // 직접 입력 칸을 펼쳤는가(직접 적은 글꼴을 쓰는 중이면 펼친 채로 연다).
    let editing = signal(custom_now.is_some());
    let mut tiles: Vec<View> = items
        .into_iter()
        .map(|it| {
            let key = it.key;
            let on = move || kind.current_key(&appearance::get()) == key;
            let press = move || {
                editing.set(false);
                match kind {
                    FontKind::Ui => {
                        if let Some(f) = UiFont::LIST.into_iter().find(|f| f.key() == key) {
                            appearance::update(|l| l.font = f);
                        }
                    }
                    FontKind::Mono => {
                        if let Some(f) = MonoFont::LIST.into_iter().find(|f| f.key() == key) {
                            appearance::update(|l| l.mono = f);
                        }
                    }
                }
            };
            font_tile(kind, it, on, press)
        })
        .collect();
    tiles.push(font_tile(
        kind,
        FontItem {
            key: "custom",
            name: custom_now.unwrap_or("직접 입력"),
            note: if custom_now.is_some() {
                "직접 적은 이름"
            } else {
                "설치한 글꼴 이름을 적습니다"
            },
            // 아직 적지 않았으면 화면 글꼴 대신 이 칸의 기본 글꼴로 견본을 그린다.
            family: custom_now.map(|n| n.to_string()).or_else(|| match kind {
                FontKind::Ui => Some(UI_FALLBACK.into()),
                FontKind::Mono => Some(MONO_FAMILY.into()),
            }),
            check: custom_now.is_some(),
        },
        move || kind.current_key(&appearance::get()) == "custom",
        move || editing.set(true),
    ));
    view()
        .flex_col()
        .gap(sp(SP_2))
        .child(grid(tiles, if narrow { 2 } else { 4 }))
        .child(when(move || editing.get(), move || custom_form(kind)))
}

/// 글꼴 타일 하나: 그 글꼴로 쓴 견본, 이름, 한 줄 설명, (없을 수 있으면) 알림.
fn font_tile(
    kind: FontKind,
    it: FontItem,
    on: impl Fn() -> bool + Clone + 'static,
    press: impl Fn() + 'static,
) -> View {
    let id = format!("appear-{}-{}", kind.id(), it.key);
    let missing = it.check && it.family.as_deref().is_some_and(appearance::maybe_missing);
    let sample = txt(FS_BODY, TEXT, kind.sample()).truncate();
    let sample = match &it.family {
        Some(f) => sample.font_family(f.clone()),
        None => sample,
    };
    let mut tile = pressable(
        view()
            .relative()
            .flex_col()
            .gap(px(3.))
            .px(sp(SP_3))
            .py(px(10.))
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE)),
        RAISED,
        HOVER,
    )
    .test_id(&id)
    .role(AccessibilityRole::Radio)
    .label(format!(
        "{} {}",
        match kind {
            FontKind::Ui => "화면 글꼴",
            FontKind::Mono => "코드 글꼴",
        },
        it.name
    ))
    .accessibility_state(radio_state(on.clone()))
    .on_press(press)
    .child(chosen_ring(on, R_LG))
    .child(sample)
    .child(txt(FS_SM, TEXT, it.name).font_weight(W_MEDIUM).truncate())
    .child(txt(FS_XS, FAINT, it.note).number_of_lines(2u32));
    if missing {
        tile = tile.child(
            txt(FS_XS, AMBER_SOFT, "설치되지 않았을 수 있음").test_id(&format!("{id}-missing")),
        );
    }
    tile
}

/// 직접 입력: 글꼴 이름 칸과 "적용". CSS처럼 쉼표로 여럿을 적으면 앞에서부터 찾는다.
fn custom_form(kind: FontKind) -> View {
    let now = appearance::get_untracked();
    let value = signal(kind.custom_name(&now).unwrap_or("").to_string());
    let error = signal(false);
    let el = element_ref();
    let ime = Ime::new();
    let id = kind.id();
    let apply = move || match FontName::new(&value.get_untracked()) {
        Some(n) => {
            error.set(false);
            kind.set_custom(n);
        }
        None => error.set(true),
    };
    let placeholder = match kind {
        FontKind::Ui => "예: Inter, \"Noto Sans KR\"",
        FontKind::Mono => "예: Iosevka, \"Cascadia Code\"",
    };
    view()
        .flex_col()
        .gap(sp(SP_2))
        .p(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .test_id(&format!("appear-{id}-custom-form"))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(
                    field(
                        if kind == FontKind::Ui {
                            "appear-font-input"
                        } else {
                            "appear-mono-input"
                        },
                        value,
                        el,
                        ime,
                    )
                    .flex_1()
                    .placeholder(placeholder)
                    .on_submit(move |_: &str| ime.then(apply)),
                )
                .child(
                    btn_sm("적용", Btn::Primary)
                        .test_id(&format!("appear-{id}-apply"))
                        .on_press(move || ime.then(apply)),
                ),
        )
        .child(rtxt(FS_XS, FAINT, move || {
            if error.get() {
                "글꼴 이름을 적어 주세요.".into()
            } else {
                "쉼표로 여러 이름을 적으면 앞에서부터 찾습니다. 없으면 시스템 글꼴로 보입니다."
                    .into()
            }
        }))
}

/// `per`개씩 줄지어 놓는다(칸은 폭을 나눠 갖는다). 마지막 줄의 빈자리는 비워 둔다.
///
/// 칸마다 안쪽 여백 없는 틀에 담는다: 타일의 여백·테두리가 칸의 최소 폭이 되어 빈자리가 있는 줄의 타일이
/// 윗줄보다 넓어지지 않게(모든 칸이 같은 폭이 되게).
fn grid(items: Vec<View>, per: usize) -> View {
    let cell = || view().flex_1().min_w(px(0.));
    let mut col = view().flex_col().gap(px(10.));
    let mut it = items.into_iter().peekable();
    while it.peek().is_some() {
        let mut row = view().flex_row().gap(px(10.));
        for _ in 0..per {
            row = row.child(match it.next() {
                Some(v) => cell().flex_col().child(v.flex_1()),
                None => cell(),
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

/// 프리셋 하나: 이름, 설명, 그 프리셋 테마의 작은 견본.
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
    .label(format!("프리셋 {name}"))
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
