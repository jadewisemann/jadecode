//! 셸: 사이드바 + 화면 + 모달·토스트. GPUI `mod.rs` `render`·`sidebar`.
//!
//! 사이드바는 위에서부터 상표 줄, "새 일 맡기기"·찾기 단추, 화면 셋(오케스트레이터·확인 요청·보드),
//! 프로젝트 목록, 새 판 알림, 설정과 연결 상태 순서다.

use crate::parts::*;
use crate::state::{AppState, Modal, Nav, TOAST_MS, st};
use crate::{overlay, pages};
use jc_client_core::controller::Action;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_core::prelude::*;

/// 사이드바 너비.
pub const SIDEBAR_W: f32 = 232.;

pub fn shell() -> impl IntoElement {
    let s = st();
    // 토스트는 TOAST_MS 뒤에 내린다. 새 토스트가 뜨면 앞의 타이머는 효과와 함께 끝난다.
    effect(move || {
        if let Some(t) = s.toast.get() {
            let toast = s.toast;
            set_timeout(std::time::Duration::from_millis(TOAST_MS), move || {
                if toast.with_untracked(|x| x.as_ref().map(|x| x.id)) == Some(t.id) {
                    toast.set(None);
                }
            });
        }
    });
    // 좁은 화면(휴대폰, 600pt 미만)은 사이드바 대신 위 막대·아래 탭·서랍을 쓴다.
    let compact = computed(|| horizontal_size_class() == SizeClass::Compact);
    dynamic(move || {
        if compact.get() {
            phone_shell().into_element()
        } else {
            desk_shell().into_element()
        }
    })
}

/// 넓은 창: 사이드바 + 화면.
fn desk_shell() -> impl IntoElement {
    view()
        .flex_1()
        .flex_row()
        .bg(rgb(BG))
        .child(sidebar())
        .child(page_area())
        .child(overlay::modal_host())
        .child(overlay::toast_host())
}

/// 지금 고른 화면. 보드가 비었는지와 nav만 보고 다시 만든다. 스냅숏을 직접 읽으면 판이 바뀔
/// 때마다 화면이 새로 만들어져 컴포저에 쓰던 글과 포커스가 날아간다.
fn page_area() -> View {
    let s = st();
    let none = computed(move || s.snap.with(|x| x.projects.is_empty() && x.cards.is_empty()));
    // 화면을 만든 횟수. 시험이 `page-<n>`으로 화면이 다시 만들어졌는지 본다.
    let built = std::cell::Cell::new(0u64);
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(dynamic(move || {
            let empty = none.get();
            let nav = s.nav.get();
            let page = if empty && nav != Nav::Settings {
                pages::welcome::page().into_element()
            } else {
                match nav {
                    Nav::Orchestrator => pages::orchestrator::page().into_element(),
                    Nav::Inbox => pages::inbox::page().into_element(),
                    Nav::Board => pages::board::page().into_element(),
                    Nav::Settings => pages::settings::page().into_element(),
                }
            };
            let n = built.get() + 1;
            built.set(n);
            view()
                .test_id(&format!("page-{n}"))
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .min_h(px(0.))
                .child(page)
        }))
}

// ---------- 휴대폰 셸 ----------

/// 위 막대 높이와 아래 탭 높이(안전 영역은 따로 더한다).
pub const TOP_BAR_H: f32 = 48.;
pub const TAB_BAR_H: f32 = 56.;

/// 좁은 화면: 위 막대(메뉴·제목·찾기) + 화면 + 아래 탭 + 서랍(사이드바).
/// 휴대폰 서랍이 열려 있는가(`global::<Drawer>()`). 화면이나 프로젝트를 고르면 닫힌다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Drawer(pub bool);

/// 서랍을 닫는다(`AppState::go`·`pick_project`가 부른다). 엔진 밖이면 아무것도 하지 않는다.
pub fn close_drawer() {
    if let Some(d) = try_global::<Drawer>() {
        d.set(Drawer(false));
    }
}

fn phone_shell() -> impl IntoElement {
    let g = global::<Drawer>();
    g.set(Drawer(false));
    let drawer = computed(move || g.get().0);
    // 화면 키보드: 앱이 직접 비킨다(Android `adjustNothing`). 키보드가 떠 있으면 아래 탭을
    // 숨기고 그 높이만큼 비워 컴포저가 키보드 위에 오게 한다.
    let keyboard = computed(|| keyboard_height().0);
    view()
        .flex_1()
        .flex_col()
        .bg(rgb(BG))
        .pb(move || px(keyboard.get()))
        .child(top_bar(drawer))
        .child(page_area())
        .child(when(move || keyboard.get() <= 0., tab_bar))
        .child(when(move || drawer.get(), drawer_view))
        .child(overlay::modal_host())
        .child(overlay::toast_host())
}

fn nav_title(nav: Nav) -> &'static str {
    match nav {
        Nav::Orchestrator => "오케스트레이터",
        Nav::Inbox => "확인 요청",
        Nav::Board => "보드",
        Nav::Settings => "설정",
    }
}

fn icon_button(label: &'static str, glyph: &'static str) -> View {
    view()
        .flex_none()
        .w(px(40.))
        .h(px(40.))
        .rounded(px(10.))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|x| x.bg(rgb(HOVER)))
        .role(AccessibilityRole::Button)
        .label(label)
        .child(txt(FS_TITLE, MUTED, glyph))
}

fn top_bar(drawer: Memo<bool>) -> View {
    let s = st();
    let inset = safe_area();
    view()
        .test_id("top-bar")
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .h(px(TOP_BAR_H + inset.top.0))
        .pt(px(inset.top.0))
        .px(px(6.))
        .bg(rgb(SIDEBAR))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            icon_button("메뉴", "☰")
                .test_id("menu")
                .accessibility_state(move || AccessibilityState {
                    expanded: Some(drawer.get()),
                    ..AccessibilityState::default()
                })
                .on_press(move || {
                    let g = global::<Drawer>();
                    g.set(Drawer(!g.get_untracked().0));
                }),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .flex_col()
                .child(
                    rtxt(FS_BODY, TEXT, move || nav_title(s.nav.get()).to_string())
                        .font_weight(W_SEMI)
                        .truncate(),
                )
                .child(when(
                    move || s.project.get().is_some(),
                    move || {
                        rtxt(FS_XS, FAINT, move || {
                            let p = s.project.get().unwrap_or_default();
                            s.snap.with(|x| crate::state::project_label(x, &p))
                        })
                        .truncate()
                    },
                )),
        )
        .child(
            icon_button("찾기 또는 명령", "⌕")
                .test_id("search")
                .accessibility_state(opens(s, Modal::Palette))
                .on_press(move || s.open_modal(Modal::Palette)),
        )
        .child(
            icon_button("+ 새 일 맡기기", "+")
                .test_id("new-work")
                .accessibility_state(opens(s, Modal::QuickAsk))
                .on_press(move || s.open_modal(Modal::QuickAsk)),
        )
}

/// 아래 탭 하나: 이름과 (있으면) 수 배지.
fn tab(me: Nav, count: impl Fn() -> (usize, bool) + 'static) -> View {
    let s = st();
    let on = move || s.nav.get() == me;
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .h_full()
        .cursor_pointer()
        .role(AccessibilityRole::Tab)
        .label(nav_title(me))
        .accessibility_state(move || AccessibilityState {
            selected: on(),
            ..AccessibilityState::default()
        })
        .on_press(move || s.go(me))
        .child(view().w(px(24.)).h(px(3.)).rounded_full().bg(move || {
            if on() {
                rgb(ACCENT)
            } else {
                rgba_of(ACCENT, 0.)
            }
        }))
        .child(
            text(nav_title(me))
                .text_size(px(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(move || if on() { rgb(TEXT) } else { rgb(FAINT) }),
        )
        .child(dynamic(move || {
            let (n, loud) = count();
            if n > 0 {
                badge(n, loud).into_element()
            } else {
                view().h(px(16.)).into_element()
            }
        }))
}

fn tab_bar() -> View {
    let s = st();
    let inset = safe_area();
    view()
        .test_id("tabs")
        .role(AccessibilityRole::Tablist)
        .flex_none()
        .flex_row()
        .h(px(TAB_BAR_H + inset.bottom.0))
        .pb(px(inset.bottom.0))
        .bg(rgb(SIDEBAR))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(tab(Nav::Orchestrator, move || {
            (usize::from(s.orchestrator_busy()), false)
        }))
        .child(tab(Nav::Inbox, move || (s.waiting_count(), true)))
        .child(tab(Nav::Board, move || {
            (s.snap.with(|x| x.cards.len()), false)
        }))
        .child(tab(Nav::Settings, || (0, false)))
}

/// 왼쪽에서 나오는 서랍: 데스크톱 사이드바를 그대로 쓴다. 막을 누르면 닫힌다.
fn drawer_view() -> impl IntoElement {
    let inset = safe_area();
    overlay()
        .absolute()
        .inset(px(0.))
        .on_cancel(close_drawer)
        .child(
            view()
                .test_id("drawer")
                .flex_1()
                .flex_row()
                .child(
                    view()
                        .flex_none()
                        .flex_col()
                        .pt(px(inset.top.0))
                        .pb(px(inset.bottom.0))
                        .bg(rgb(SIDEBAR))
                        .child(sidebar()),
                )
                .child(
                    view()
                        .test_id("drawer-scrim")
                        .flex_1()
                        .bg(rgba_of(overlay::SCRIM, 0.6))
                        .on_press(close_drawer),
                ),
        )
}

// ---------- 사이드바가 읽는 값 ----------

/// 사이드바가 스냅숏에서 읽는 수들(구독하며 읽는다).
impl AppState {
    /// 사람을 기다리는 카드 수. `project`가 None이면 모든 프로젝트.
    pub fn needs_count(&self, project: Option<&str>) -> usize {
        let snap = self.snap.get();
        let att = vm::attention_map(&snap);
        snap.cards
            .iter()
            .filter(|c| project.is_none_or(|p| c.project == p))
            .filter(|c| att.get(&c.path) == Some(&Attention::NeedsYou))
            .count()
    }

    /// 확인 요청 수(사이드바 배지·트레이).
    pub fn waiting_count(&self) -> usize {
        vm::inbox(&self.snap.get()).len()
    }

    /// 지금 보는 프로젝트(없으면 모두)의 오케스트레이터가 일하는 중인가.
    pub fn orchestrator_busy(&self) -> bool {
        let project = self.project.get();
        self.snap.with(|snap| {
            snap.instances.iter().any(|i| {
                i.role == "orchestrator"
                    && (i.state == "busy" || i.state == "starting")
                    && project.as_deref().is_none_or(|p| i.project == p)
            })
        })
    }

    /// 사이드바의 프로젝트 줄을 눌렀다: 그 프로젝트를 보고, 오케스트레이터 화면이 아니면 보드로 간다.
    pub fn pick_project(&self, slug: Option<String>) {
        close_drawer();
        let all = slug.is_none();
        self.set_project(slug);
        if all || self.nav.get_untracked() != Nav::Orchestrator {
            self.go(Nav::Board);
        }
    }
}

// ---------- 작은 부품 ----------

/// 숫자 배지(GPUI `parts::count`). `loud`면 호박색 바탕(사람을 기다린다), 아니면 흐린 숫자.
fn badge(n: usize, loud: bool) -> View {
    let v = view()
        .flex_none()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .rounded_full()
        .items_center()
        .justify_center();
    if loud {
        v.bg(rgb(AMBER)).child(
            text(n.to_string())
                .text_size(px(FS_XS))
                .font_weight(W_SEMI)
                .text_color(rgb(0x1a1203)),
        )
    } else {
        v.child(
            text(n.to_string())
                .text_size(px(FS_XS))
                .text_color(rgb(FAINT)),
        )
    }
}

/// 사이드바 한 줄. 켜져 있으면 왼쪽에 강조색 막대를 둔다. 글은 `label`(시험에서 `label:<글>`).
fn nav_item(label: impl Into<SharedString>, on: impl Fn() -> bool + Clone + 'static) -> View {
    nav_item_with(label, on, None)
}

/// 글 앞에 `lead`(프로젝트 색 점)를 둔 사이드바 줄.
fn nav_item_with(
    label: impl Into<SharedString>,
    on: impl Fn() -> bool + Clone + 'static,
    lead: Option<View>,
) -> View {
    let label = label.into();
    let (on_bg, on_bar, on_fg, on_a11y) = (on.clone(), on.clone(), on.clone(), on);
    let row = view()
        .flex_none()
        .relative()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .h(px(34.))
        .px(px(10.))
        .rounded(px(9.))
        .cursor_pointer()
        .bg(move || {
            if on_bg() {
                rgb(RAISED)
            } else {
                rgba_of(SIDEBAR, 0.)
            }
        })
        .hover(|x| x.bg(rgb(HOVER)))
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .accessibility_state(move || AccessibilityState {
            selected: on_a11y(),
            ..AccessibilityState::default()
        })
        .child(when(on_bar, || {
            view()
                .absolute()
                .left(px(-12.))
                .top(px(8.))
                .bottom(px(8.))
                .w(px(3.))
                .rounded_r(px(3.))
                .bg(rgb(ACCENT))
        }));
    let row = match lead {
        Some(lead) => row.child(lead),
        None => row,
    };
    row.child(
        text(label)
            .text_size(px(FS_UI))
            .text_color(move || if on_fg() { rgb(TEXT) } else { rgb(MUTED) })
            .flex_1()
            .truncate(),
    )
}

/// 프로젝트 색 점.
fn color_dot(color: u32) -> View {
    view()
        .flex_none()
        .w(px(8.))
        .h(px(8.))
        .rounded(px(3.))
        .bg(rgb(color))
}

/// 화면 하나로 가는 줄.
fn nav_row(label: &'static str, me: Nav) -> View {
    let s = st();
    nav_item(label, move || s.nav.get() == me).on_press(move || s.go(me))
}

/// 깜박이는 점(일하는 중·다시 연결하는 중).
fn pulse_dot(color: u32, size: f32) -> View {
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(rgb(color))
        .animate_pulse()
}

/// 모달을 여는 단추의 접근성 상태: 그 모달이 열려 있으면 펼쳐짐.
fn opens(s: AppState, m: Modal) -> impl Fn() -> AccessibilityState + 'static {
    move || AccessibilityState {
        has_popup: true,
        expanded: Some(s.modal.get() == Some(m)),
        ..AccessibilityState::default()
    }
}

/// 풀이 말풍선(GPUI `Tip`).
fn tip(t: impl Into<SharedString>) -> View {
    view()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .bg(rgb(0x22252c))
        .border_1()
        .border_color(rgb(LINE2))
        .child(txt(12., TEXT, t.into()))
}

// ---------- 사이드바 ----------

fn sidebar() -> impl IntoElement {
    view()
        .test_id("sidebar")
        .flex_none()
        .flex_col()
        .w(px(SIDEBAR_W))
        .h_full()
        .bg(rgb(SIDEBAR))
        .border_r_1()
        .border_color(rgb(LINE))
        .px(px(12.))
        .pt(px(14.))
        .pb(px(10.))
        .gap(px(3.))
        .child(brand())
        .child(new_work_button())
        .child(search_button())
        .child(pages_rows())
        .child(projects())
        .child(update_box())
        .child(bottom())
}

/// 상표 줄: 강조색 네모 속 "j"와 이름.
fn brand() -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .pt(px(2.))
        .pb(px(12.))
        .child(
            view()
                .flex_none()
                .w(px(24.))
                .h(px(24.))
                .rounded(px(7.))
                .bg(rgb(ACCENT))
                .items_center()
                .justify_center()
                .child(
                    text("j")
                        .text_size(px(13.))
                        .font_weight(W_BOLD)
                        .text_color(rgb(BG)),
                ),
        )
        .child(
            text("jadecode")
                .text_size(px(15.))
                .font_weight(W_BOLD)
                .text_color(rgb(TEXT)),
        )
}

/// "+ 새 일 맡기기": 오케스트레이터에게 한마디(빠른 입력 모달). 단축키 힌트를 붙인다.
fn new_work_button() -> View {
    let s = st();
    let hint = key_label("mod+j");
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(14.))
        .mb(px(8.))
        .rounded(px(10.))
        .bg(rgb(ACCENT))
        .hover(|x| x.bg(rgb(ACCENT_HOVER)))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label("+ 새 일 맡기기")
        .accessibility_state(opens(s, Modal::QuickAsk))
        .on_press(move || s.open_modal(Modal::QuickAsk))
        .child(
            text("+ 새 일 맡기기")
                .text_size(px(FS_UI))
                .font_weight(W_MEDIUM)
                .text_color(rgb(ON_ACCENT)),
        )
        .child(when(shows_shortcuts, move || {
            text(hint.clone())
                .text_size(px(FS_XS))
                .text_color(rgba_of(ON_ACCENT, 0.6))
        }))
}

/// "찾기 또는 명령"(명령 팔레트).
fn search_button() -> View {
    let s = st();
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .h(px(34.))
        .px(px(10.))
        .mb(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(LINE))
        .hover(|x| x.border_color(rgb(LINE2)))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label("찾기 또는 명령")
        .accessibility_state(opens(s, Modal::Palette))
        .on_press(move || s.open_modal(Modal::Palette))
        .child(txt(FS_SM, FAINT, "찾기 또는 명령").flex_1().truncate())
        .child(kbd(key_label("mod+k")))
}

/// 화면 셋: 오케스트레이터(일하는 중 표시), 확인 요청(기다리는 수), 보드(카드 수).
fn pages_rows() -> View {
    let s = st();
    view()
        .flex_none()
        .flex_col()
        .gap(px(3.))
        .child(nav_row("오케스트레이터", Nav::Orchestrator).child(when(
            move || s.orchestrator_busy(),
            || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(pulse_dot(ACCENT, 6.))
                    .child(txt(FS_XS, ACCENT_SOFT, "일하는 중"))
            },
        )))
        .child(nav_row("확인 요청", Nav::Inbox).child(dynamic(move || {
            let n = s.waiting_count();
            if n > 0 {
                badge(n, true).into_element()
            } else {
                view().into_element()
            }
        })))
        .child(nav_row("보드", Nav::Board).child(dynamic(move || {
            badge(s.snap.with(|x| x.cards.len()), false).into_element()
        })))
}

/// 프로젝트 목록: 둘 이상이면 "모든 프로젝트" 줄을 먼저 둔다. 고르면 보드가 그 프로젝트를 본다.
fn projects() -> View {
    let s = st();
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .child(
            view()
                .px(px(10.))
                .pt(px(16.))
                .pb(px(6.))
                .child(section("프로젝트")),
        )
        .child(view().flex_1())
        // 프로젝트 만들기는 관리자 범위다(짝지은 휴대폰에서는 숨긴다).
        .child(dynamic(move || {
            if !s.is_admin() {
                return view().into_element();
            }
            view()
                .mt(px(10.))
                .px(px(8.))
                .rounded(px(6.))
                .hover(|x| x.bg(rgb(HOVER)))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label("새 프로젝트")
                .accessibility_state(opens(s, Modal::NewProject))
                .on_press(move || s.open_modal(Modal::NewProject))
                .child(txt(15., FAINT, "+"))
                .into_element()
        }));
    // 줄은 프로젝트(이름·카드 수)가 바뀔 때만 다시 만든다. 기다리는 수는 줄마다 따로 구독한다.
    let rows = computed(move || {
        s.snap.with(|snap| {
            let rows: Vec<(String, String, usize)> = snap
                .projects
                .iter()
                .map(|p| {
                    let total = snap.cards.iter().filter(|c| c.project == p.slug).count();
                    let name = crate::state::project_label(snap, &p.slug);
                    (p.slug.clone(), name, total)
                })
                .collect();
            (rows, snap.cards.len())
        })
    });
    let list = dynamic(move || {
        let (rows, all) = rows.get();
        let mut col = view().flex_col().gap(px(2.));
        if rows.len() > 1 {
            col = col.child(
                nav_item_with(
                    "모든 프로젝트",
                    move || s.nav.get() == Nav::Board && s.project.get().is_none(),
                    Some(color_dot(FAINT)),
                )
                .child(project_count(s, None, all))
                .on_press(move || s.pick_project(None)),
            );
        }
        for (slug, name, total) in &rows {
            let me = slug.clone();
            let on = move || {
                s.project.with(|x| x.as_deref() == Some(me.as_str()))
                    && matches!(s.nav.get(), Nav::Board | Nav::Orchestrator)
            };
            let pick = slug.clone();
            col = col.child(
                nav_item_with(name.clone(), on, Some(color_dot(project_color(slug))))
                    .child(project_count(s, Some(slug.clone()), *total))
                    .on_press(move || s.pick_project(Some(pick.clone()))),
            );
        }
        if rows.is_empty() {
            col = col.child(view().px(px(10.)).py(px(4.)).child(txt(
                FS_XS,
                FAINT,
                "아직 프로젝트가 없습니다",
            )));
        }
        col.into_element()
    });
    view()
        .flex_1()
        .min_h(px(0.))
        .flex_col()
        .child(head)
        .child(scroll().flex_1().min_h(px(0.)).child(list))
}

/// 프로젝트 줄의 수: 기다리는 카드가 있으면 그 수(호박색), 아니면 전체 카드 수.
fn project_count(s: AppState, project: Option<String>, total: usize) -> impl IntoElement {
    dynamic(move || {
        let n = s.needs_count(project.as_deref());
        if n > 0 {
            badge(n, true).into_element()
        } else {
            badge(total, false).into_element()
        }
    })
}

/// 새 판 알림(있을 때만).
fn update_box() -> impl IntoElement {
    let s = st();
    dynamic(move || {
        let Some(tag) = s.update_available.get() else {
            return view().into_element();
        };
        let label = move || {
            if s.updating.get() {
                "설치하는 중…"
            } else {
                "업데이트 설치"
            }
        };
        view()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .mb(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(rgba_of(ACCENT, 0.1))
            .border_1()
            .border_color(rgba_of(ACCENT, 0.4))
            .child(
                text(format!("새 판 {tag}"))
                    .text_size(px(FS_SM))
                    .font_weight(W_MEDIUM)
                    .text_color(rgb(TEXT)),
            )
            .child(
                view()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(rgb(ACCENT))
                    .hover(|x| x.bg(rgb(ACCENT_HOVER)))
                    .cursor_pointer()
                    .role(AccessibilityRole::Button)
                    .label(move || label().to_string())
                    .on_press(move || s.run_update())
                    .child(
                        text(move || label().to_string())
                            .text_size(px(FS_SUB))
                            .font_weight(W_MEDIUM)
                            .text_color(rgb(ON_ACCENT)),
                    ),
            )
            .into_element()
    })
}

/// 아래: 설정과 연결 상태. 연결 줄을 누르면 작업 폴더를 연다.
fn bottom() -> View {
    let s = st();
    let tooltip = s.backend.with_untracked(|b| b.label.clone());
    view()
        .flex_none()
        .flex_col()
        .gap(px(2.))
        .pt(px(10.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(nav_row("설정", Nav::Settings).child(kbd(key_label("mod+,"))))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(9.))
                .hover(|x| x.bg(rgb(HOVER)))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label("연결 상태")
                .tooltip(tip(tooltip))
                .on_press(move || {
                    s.send(Action::OpenFolder {
                        card: None,
                        terminal: false,
                    })
                })
                .child(dynamic(move || {
                    if s.connected.get() {
                        // 초록 점 둘레에 옅은 고리(GPUI `ring`).
                        view()
                            .flex_none()
                            .w(px(13.))
                            .h(px(13.))
                            .rounded_full()
                            .bg(rgba_of(GREEN, 0.2))
                            .items_center()
                            .justify_center()
                            .child(view().w(px(7.)).h(px(7.)).rounded_full().bg(rgb(GREEN)))
                            .into_element()
                    } else {
                        view()
                            .flex_none()
                            .w(px(13.))
                            .h(px(13.))
                            .items_center()
                            .justify_center()
                            .child(pulse_dot(RED, 7.))
                            .into_element()
                    }
                }))
                .child(rtxt(12., FAINT, move || conn_label(s)).flex_1().truncate()),
        )
        .child(
            view()
                .px(px(10.))
                .pb(px(2.))
                .child(rtxt(FS_XS, FAINT, move || s.backend.with(|b| b.label.clone())).truncate()),
        )
}

/// 연결 줄의 글.
pub fn conn_label(s: AppState) -> String {
    if s.connected.get() {
        if s.backend.with(|b| b.embedded) {
            "연결됨 · 로컬 백엔드".to_string()
        } else {
            "연결됨 · 서버".to_string()
        }
    } else {
        "다시 연결하는 중…".to_string()
    }
}
