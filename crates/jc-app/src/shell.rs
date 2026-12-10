//! 셸: 사이드바 + 화면 + 모달·토스트. GPUI `mod.rs` `render`·`sidebar`.
//!
//! 사이드바는 위에서부터 상표 줄, "새 일 맡기기"·찾기 단추, 화면 셋(오케스트레이터·확인 요청·보드),
//! 프로젝트 목록, 새 판 알림, 설정과 연결 상태 순서다.
//!
//! 넓은 창은 외형 › 레이아웃에서 고른 배치로 그린다. 기본 배치는 여기의 사이드바 + 화면이고, 나머지
//! 배치의 몸통은 `layouts`에 있다(화면 자리는 [`page_area_in`]을 함께 쓴다).

use crate::parts::reduce_motion;
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, Modal, Nav, TOAST_MS, st};
use crate::{overlay, pages};
use jc_client_core::controller::Action;
use jc_client_core::look::Layout;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_core::prelude::*;
use nsh_core::{Haptic, LayoutAnimation, LayoutCurve, LayoutTransition};

/// 사이드바 너비.
pub const SIDEBAR_W: f32 = 232.;

pub fn shell() -> impl IntoElement {
    let s = st();
    // 토스트는 TOAST_MS 뒤에(오류는 두 배) 내린다. 새 토스트가 뜨면 앞의 타이머는 효과와 함께 끝난다.
    // 내리면 토스트가 흐려지며 올라간 뒤에 사라진다(`overlay::toast_host`).
    effect(move || {
        if let Some(t) = s.toast.get() {
            let toast = s.toast;
            let ms = if t.error { TOAST_MS * 2 } else { TOAST_MS };
            set_timeout(std::time::Duration::from_millis(ms), move || {
                if toast.with_untracked(|x| x.as_ref().map(|x| x.id)) == Some(t.id) {
                    toast.set(None);
                }
            });
        }
    });
    // 좁은 화면(휴대폰, 600pt 미만)은 사이드바 대신 위 막대·아래 탭·서랍을 쓴다.
    let compact = computed(|| horizontal_size_class() == SizeClass::Compact);
    // 외형(테마·크기)이 바뀌어도 통째로 다시 그린다: 색·크기는 그릴 때 정해진다.
    // 보던 화면·쓰던 글은 앱 상태의 시그널에 있어 남는다.
    dynamic(move || {
        let theme = crate::appearance::get().theme;
        let root = if compact.get() {
            phone_shell()
        } else {
            desk_shell()
        };
        // 화면 글꼴·줄 간격은 바깥 틀에 걸어 안의 글(모달·토스트까지)이 물려받는다.
        crate::appearance::dress(root)
            .test_id(&format!("shell-{}", theme.key()))
            .into_element()
    })
}

/// 넓은 창: 고른 배치의 몸통 + 모달·토스트 자리.
///
/// 배치([`Layout`])를 바꾸면 몸통만 새로 만들어 스며들며 나타난다(첫 그림은 그대로). 모달·토스트는
/// 그대로 남는다. 기본 배치의 몸통은 예전과 같은 사이드바 + 화면이다.
fn desk_shell() -> View {
    let first = std::cell::Cell::new(true);
    view()
        .flex_1()
        .flex_row()
        .bg(rgb(BG))
        .child(dynamic(move || {
            let layout = crate::appearance::layout();
            let animate = !first.replace(false);
            let body = match layout {
                Layout::Classic => classic_body(),
                Layout::Worktree => crate::layouts::worktree(),
                Layout::Project => crate::layouts::project(),
                Layout::Focus => crate::layouts::focus(),
            };
            body.test_id(&format!("desk-{}", layout.key()))
                .bind_motion(&if animate {
                    motion().entering(fade_in())
                } else {
                    motion()
                })
                .into_element()
        }))
        .child(overlay::modal_host())
        .child(overlay::toast_host())
}

/// 기본 배치: 사이드바 + 화면.
fn classic_body() -> View {
    view()
        .flex_1()
        .flex_row()
        .min_w(px(0.))
        .child(sidebar())
        .child(page_area())
}

/// 화면 자리가 어느 배치를 위한 것인가. 배치마다 같은 nav라도 보이는 화면이 조금 다르다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    /// 기본 배치(휴대폰도): nav마다 그 화면.
    Classic,
    /// 집중형: 보드의 카드 패널이 칸반 위에 겹쳐 열린다.
    Sheet,
    /// 워크트리형: 카드를 열면 보드 대신 그 카드의 대화(세션)가 가운데에 온다.
    Worktree,
    /// 프로젝트형: 보드 자리에도 오케스트레이터 대화가 온다(작업 목록은 오른쪽 칸).
    Project,
}

/// 화면 자리에 무엇을 그리는가([`Route`]와 nav·고른 카드로 정한다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageKind {
    Welcome,
    Nav(Nav),
    /// 워크트리형에서 연 카드의 대화.
    Session,
}

fn page_area() -> View {
    page_area_in(Route::Classic)
}

/// 지금 고른 화면. 보드가 비었는지와 nav만 보고 다시 만든다. 스냅숏을 직접 읽으면 판이 바뀔
/// 때마다 화면이 새로 만들어져 컴포저에 쓰던 글과 포커스가 날아간다.
///
/// 화면을 옮기면 새 화면이 4px 아래에서 스며든다([`fade_in`]). 옛 화면은 바로 내려 바뀜이 짧다.
/// 첫 그림과 첫 화면(빈 보드)만 바뀐 때는 움직이지 않는다.
pub(crate) fn page_area_in(route: Route) -> View {
    let s = st();
    let none = computed(move || s.snap.with(|x| x.projects.is_empty() && x.cards.is_empty()));
    // 워크트리형: 보드에서 카드를 열었는가(그 카드가 스냅숏에 있을 때만).
    let session = computed(move || {
        route == Route::Worktree
            && s.nav.get() == Nav::Board
            && s.side.with(|x| *x == crate::state::Side::Card)
            && s.selected_card.with(|c| {
                c.as_ref()
                    .is_some_and(|p| s.snap.with(|x| x.card_by_path(p).is_some()))
            })
    });
    let kind = computed(move || {
        let nav = s.nav.get();
        if none.get() && nav != Nav::Settings {
            PageKind::Welcome
        } else if session.get() {
            PageKind::Session
        } else if route == Route::Project && nav == Nav::Board {
            PageKind::Nav(Nav::Orchestrator)
        } else {
            PageKind::Nav(nav)
        }
    });
    // 화면을 만든 횟수. 시험이 `page-<n>`으로 화면이 다시 만들어졌는지 본다.
    let built = std::cell::Cell::new(0u64);
    let shown = std::cell::Cell::new(None::<(Nav, PageKind)>);
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(dynamic(move || {
            // 기본 배치(와 집중형)는 빈 보드 여부와 nav도 직접 읽는다: 예전처럼 둘 중 하나만 바뀌어도
            // 새로 만든다. 다른 배치는 보이는 것(`kind`)이 바뀔 때만 새로 만든다(프로젝트형에서 작업을
            // 열어도 가운데 대화가 그대로 남는다).
            let by_nav = matches!(route, Route::Classic | Route::Sheet);
            let nav = if by_nav {
                none.get();
                s.nav.get()
            } else {
                s.nav.get_untracked()
            };
            let k = kind.get();
            let page = match k {
                PageKind::Welcome => pages::welcome::page().into_element(),
                PageKind::Session => pages::card::session().into_element(),
                PageKind::Nav(n) => match n {
                    Nav::Orchestrator => pages::orchestrator::page().into_element(),
                    Nav::Inbox => pages::inbox::page().into_element(),
                    Nav::Board if route == Route::Sheet => {
                        pages::board::page_sheet().into_element()
                    }
                    Nav::Board => pages::board::page().into_element(),
                    Nav::Settings => pages::settings::page().into_element(),
                },
            };
            let n = built.get() + 1;
            built.set(n);
            let moved = shown
                .replace(Some((nav, k)))
                .is_some_and(|(n0, k0)| if by_nav { n0 != nav } else { k0 != k });
            view()
                .test_id(&format!("page-{n}"))
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .min_h(px(0.))
                .bind_motion(&if moved {
                    motion().entering(fade_in())
                } else {
                    motion()
                })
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

fn phone_shell() -> View {
    let g = global::<Drawer>();
    g.set(Drawer(false));
    let drawer = computed(move || g.get().0);
    // 화면 키보드: 앱이 직접 비킨다(Android `adjustNothing`). 키보드가 떠 있으면 아래 탭을
    // 숨기고 그 높이만큼 비워 컴포저가 키보드 위에 오게 한다.
    let keyboard = computed(|| keyboard_height().0);
    // 비키는 것(아래 여백, 탭 막대)이 키보드와 같은 곡선으로 함께 움직인다.
    let first = std::cell::Cell::new(true);
    effect(move || {
        keyboard.get();
        if first.replace(false) || reduce_motion() {
            return;
        }
        animate_layout(LayoutAnimation {
            create: Some(LayoutTransition::new(LayoutCurve::EaseOut, MS_STATE as f32)),
            update: Some(LayoutTransition::new(LayoutCurve::Keyboard, 250.)),
            delete: Some(LayoutTransition::new(LayoutCurve::EaseIn, MS_FAST as f32)),
        });
    });
    view()
        .flex_1()
        .flex_col()
        .bg(rgb(BG))
        .pb(move || px(keyboard.get()))
        .child(top_bar(drawer))
        .child(page_area())
        .child(when(move || keyboard.get() <= 0., tab_bar))
        .child(drawer_host(drawer))
        .child(overlay::modal_host())
        .child(overlay::toast_host())
}

pub(crate) fn nav_title(nav: Nav) -> &'static str {
    match nav {
        Nav::Orchestrator => "오케스트레이터",
        Nav::Inbox => "확인 요청",
        Nav::Board => "보드",
        Nav::Settings => "설정",
    }
}

pub(crate) fn nav_icon(nav: Nav) -> Icon {
    match nav {
        Nav::Orchestrator => Icon::Chat,
        Nav::Inbox => Icon::Inbox,
        Nav::Board => Icon::Board,
        Nav::Settings => Icon::Settings,
    }
}

/// 위 막대의 40×40 아이콘 단추(누르면 바탕이 짙어진다).
fn icon_button(label: &'static str, kind: Icon) -> View {
    pressable(
        view()
            .flex_none()
            .w(px(40.))
            .h(px(40.))
            .rounded(rad(R_INPUT))
            .items_center()
            .justify_center()
            .role(AccessibilityRole::Button)
            .label(label)
            .child(icon(kind, 20., MUTED)),
        HOVER,
        RAISED,
    )
}

fn top_bar(drawer: Memo<bool>) -> View {
    let s = st();
    let inset = safe_area();
    // 제목은 화면이 바뀔 때만 다시 만들고 스며들게 한다(첫 그림은 그대로).
    let first = std::rc::Rc::new(std::cell::Cell::new(true));
    let title = each(
        move || vec![nav_title(s.nav.get())],
        |t: &&'static str| *t,
        move |t, _| {
            let animate = !first.replace(false);
            view()
                .flex_row()
                .min_w(px(0.))
                .bind_motion(&if animate {
                    motion().entering(opacity_in(MS_FAST))
                } else {
                    motion()
                })
                .child(
                    txt(FS_BODY, TEXT, t.get_untracked())
                        .font_weight(W_SEMI)
                        .truncate(),
                )
        },
    );
    // 프로젝트 이름 자리는 늘 두어(높이 고정) 고르고 풀 때 제목이 위아래로 뛰지 않는다.
    let has_project = move || s.project.get().is_some();
    view()
        .test_id("top-bar")
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_1))
        .h(px(TOP_BAR_H + inset.top.0))
        .pt(px(inset.top.0))
        .px(px(6.))
        .bg(rgb(SIDEBAR))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            icon_button("메뉴", Icon::Menu)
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
            view().flex_1().min_w(px(0.)).flex_col().child(title).child(
                view()
                    .h(px(15.))
                    .opacity(move || if has_project() { 1f32 } else { 0. })
                    .eased_ms(MS_STATE)
                    .child(
                        rtxt(FS_XS, FAINT, move || match s.project.get() {
                            Some(p) => s.snap.with(|x| crate::state::project_label(x, &p)),
                            None => String::new(),
                        })
                        .truncate(),
                    ),
            ),
        )
        .child(
            icon_button("찾기 또는 명령", Icon::Search)
                .test_id("search")
                .accessibility_state(opens(s, Modal::Palette))
                .on_press(move || s.open_modal(Modal::Palette)),
        )
        .child(
            icon_button("+ 새 일 맡기기", Icon::Plus)
                .test_id("new-work")
                .accessibility_state(opens(s, Modal::QuickAsk))
                .on_press(move || s.open_modal(Modal::QuickAsk)),
        )
}

/// 아래 탭이 다는 표시: 수 배지, 또는 일하는 중이면 숨 쉬는 점.
enum TabMark {
    None,
    Count(Box<dyn Fn() -> usize>, bool),
    Busy(Box<dyn Fn() -> bool>),
}

/// 아래 탭 하나: 위 강조 막대, 아이콘, 이름, 오른쪽 위 표시. 표시는 겹쳐 두어 이름이 움직이지 않는다.
fn tab(me: Nav, mark: TabMark) -> View {
    let s = st();
    let on = move || s.nav.get() == me;
    let mark = match mark {
        TabMark::None => view(),
        TabMark::Count(n, loud) => {
            let n: std::rc::Rc<dyn Fn() -> usize> = n.into();
            badge(move || n(), move || loud)
        }
        // "1" 같은 수는 읽지 않은 수로 읽힌다: 일하는 중은 숨 쉬는 점으로 보인다.
        TabMark::Busy(busy) => view().w(px(8.)).h(px(8.)).child(when(busy, || {
            live_dot(ACCENT, 8.).bind_motion(&motion().entering(opacity_in(MS_STATE)))
        })),
    };
    let glyph = |color: u32, show: bool| {
        icon(nav_icon(me), 20., color)
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .opacity(move || if on() == show { 1f32 } else { 0. })
            .eased_ms(MS_STATE)
    };
    view()
        .flex_1()
        .relative()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .h_full()
        .cursor_pointer()
        .active(|x| x.opacity(0.7))
        .eased()
        .role(AccessibilityRole::Tab)
        .label(nav_title(me))
        .accessibility_state(move || AccessibilityState {
            selected: on(),
            ..AccessibilityState::default()
        })
        .on_press(move || {
            if s.nav.get_untracked() != me {
                haptic(Haptic::Selection);
            }
            s.go(me)
        })
        .child(
            view()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .right(px(0.))
                .flex_row()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .w(px(24.))
                        .h(px(3.))
                        .rounded_b(px(3.))
                        .bg(rgb(ACCENT))
                        .opacity(move || if on() { 1f32 } else { 0. })
                        .scale_x(move || if on() { 1f32 } else { 0.5 })
                        .eased_ms(MS_ENTER),
                ),
        )
        .child(
            view()
                .relative()
                .w(px(20.))
                .h(px(20.))
                .child(glyph(FAINT, false))
                .child(glyph(TEXT, true)),
        )
        .child(
            text(nav_title(me))
                .text_size(fs(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(move || if on() { rgb(TEXT) } else { rgb(FAINT) })
                .eased_colors(MS_STATE),
        )
        .child(
            view()
                .absolute()
                .top(px(5.))
                .left(px(0.))
                .right(px(0.))
                .flex_row()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(view().ml(px(28.)).child(mark)),
        )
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
        .child(tab(
            Nav::Orchestrator,
            TabMark::Busy(Box::new(move || s.orchestrator_busy())),
        ))
        .child(tab(
            Nav::Inbox,
            TabMark::Count(Box::new(move || s.waiting_count()), true),
        ))
        .child(tab(
            Nav::Board,
            TabMark::Count(Box::new(move || s.snap.with(|x| x.cards.len())), false),
        ))
        .child(tab(Nav::Settings, TabMark::None))
}

/// 왼쪽에서 나오는 서랍: 데스크톱 사이드바를 그대로 쓴다. 막을 누르면 닫힌다.
/// 판은 왼쪽에서 밀려 들어오고 막은 스며들며, 닫을 때는 둘 다 다 사라진 뒤에 내린다.
fn drawer_host(open: Memo<bool>) -> impl IntoElement {
    let (scrim_m, panel_m) = (motion(), motion());
    let panel_in = shape(
        timing(MS_PANEL, EASE_OUT),
        &[(MotionChannel::TranslateX, &[-SIDEBAR_W, 0.])],
    );
    let panel_out = shape(
        timing(MS_EXIT, EASE_IN),
        &[(MotionChannel::TranslateX, &[0., -SIDEBAR_W])],
    );
    overlay::linger(
        move || open.get(),
        vec![
            (scrim_m, opacity_in(MS_OVERLAY), opacity_out(MS_EXIT)),
            (panel_m, panel_in, panel_out),
        ],
        move || drawer_view(scrim_m, panel_m).into_element(),
    )
}

fn drawer_view(scrim_m: Motion, panel_m: Motion) -> impl IntoElement {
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
                // 화면 전체를 어둡게 하는 막(판이 미끄러지는 동안에도 뒤가 어둡다).
                .child(
                    view()
                        .absolute()
                        .inset(px(0.))
                        .bg(rgba_of(SCRIM, 0.6))
                        .bind_motion(&scrim_m)
                        .on_press(close_drawer),
                )
                .child(
                    view()
                        .flex_none()
                        .flex_col()
                        .pt(px(inset.top.0))
                        .pb(px(inset.bottom.0))
                        .bg(rgb(SIDEBAR))
                        .shadow([BoxShadow {
                            offset_x: px(8.),
                            offset_y: px(0.),
                            blur: px(24.),
                            spread: px(0.),
                            color: rgba_of(SHADOW, 0.4).into(),
                            inset: false,
                        }])
                        .bind_motion(&panel_m)
                        .child(sidebar()),
                )
                .child(
                    view()
                        .test_id("drawer-scrim")
                        .flex_1()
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

/// 사이드바·탭의 수 배지([`count_badge`]): 늘 붙어 있고 0이면 흐려진다. 수가 늘면 한 번 톡 커진다.
/// `loud`면 호박색 바탕(사람을 기다린다), 아니면 조용한 수도 같은 알약 모양(옅은 바탕)이다.
pub(crate) fn badge(
    n: impl Fn() -> usize + Clone + 'static,
    loud: impl Fn() -> bool + Clone + 'static,
) -> View {
    let l = loud.clone();
    count_badge(n, loud).bg(move || if l() { rgb(AMBER) } else { rgba_of(TEXT, 0.06) })
}

/// 사이드바 한 줄. 켜져 있으면 왼쪽에 강조색 막대를 둔다. 글은 `label`(시험에서 `label:<글>`).
fn nav_item(label: impl Into<SharedString>, on: impl Fn() -> bool + Clone + 'static) -> View {
    nav_item_with(label, on, None)
}

/// 글 앞에 `lead`(프로젝트 색 점)를 둔 사이드바 줄. 고른 줄이 바뀌면 바탕·글 색이 넘어가고
/// 강조 막대가 제자리에서 자라며 보인다(늘 붙어 있다).
pub(crate) fn nav_item_with(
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
        .rounded(rad(R_MD))
        .bg(selectable_bg(on_bg, RAISED, rgba_of(SIDEBAR, 0.)))
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .accessibility_state(move || AccessibilityState {
            selected: on_a11y(),
            ..AccessibilityState::default()
        })
        // 사이드바 안쪽 여백(12)만큼 왼쪽, 사이드바 가장자리에 붙는다.
        .child(accent_bar(on_bar).left(px(-12.)));
    let row = pressable(row, HOVER, RAISED);
    let row = match lead {
        Some(lead) => row.child(lead),
        None => row,
    };
    row.child(
        text(label)
            .text_size(fs(FS_UI))
            .text_color(move || if on_fg() { rgb(TEXT) } else { rgb(MUTED) })
            .eased_colors(MS_STATE)
            .flex_1()
            .truncate(),
    )
}

/// 프로젝트 색 점.
pub(crate) fn color_dot(color: u32) -> View {
    view()
        .flex_none()
        .w(px(8.))
        .h(px(8.))
        .rounded(px(3.))
        .bg(rgb(color))
}

/// 화면 하나로 가는 줄.
pub(crate) fn nav_row(label: &'static str, me: Nav) -> View {
    let s = st();
    nav_item(label, move || s.nav.get() == me).on_press(move || s.go(me))
}

/// 모달을 여는 단추의 접근성 상태: 그 모달이 열려 있으면 펼쳐짐.
pub(crate) fn opens(s: AppState, m: Modal) -> impl Fn() -> AccessibilityState + 'static {
    move || AccessibilityState {
        has_popup: true,
        expanded: Some(s.modal.get() == Some(m)),
        ..AccessibilityState::default()
    }
}

// ---------- 사이드바 ----------

/// 사이드바: 위(상표·단추·화면 셋), 프로젝트 목록(남는 높이를 다 쓰고 굴린다), 아래(새 판·설정·연결).
/// 프로젝트 목록은 사이드바 폭 전체를 굴려, 고른 줄의 강조 막대가 잘리지 않는다.
pub(crate) fn sidebar() -> impl IntoElement {
    view()
        .test_id("sidebar")
        .flex_none()
        .flex_col()
        .w(px(SIDEBAR_W))
        .h_full()
        .bg(rgb(SIDEBAR))
        .border_r_1()
        .border_color(rgb(LINE))
        .pt(px(14.))
        .pb(sp(SP_3))
        .child(
            view()
                .flex_none()
                .flex_col()
                .px(sp(SP_3))
                .child(brand())
                .child(new_work_button())
                .child(search_button())
                .child(pages_rows()),
        )
        .child(projects())
        .child(
            view()
                .flex_none()
                .flex_col()
                .px(sp(SP_3))
                .child(update_box())
                .child(bottom()),
        )
}

/// 상표 줄: 강조색 네모 속 작은 봇 얼굴과 이름.
pub(crate) fn brand() -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(sp(SP_2))
        .pt(px(2.))
        .pb(px(14.))
        .child(brand_mark(24.))
        .child(
            text("jadecode")
                .text_size(fs(15.))
                .font_weight(W_BOLD)
                .text_color(rgb(TEXT)),
        )
}

/// "+ 새 일 맡기기": 오케스트레이터에게 한마디(빠른 입력 모달). 단축키 힌트를 붙인다.
pub(crate) fn new_work_button() -> View {
    let s = st();
    let hint = key_label("mod+j");
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(sp(SP_2))
        .h(ht(H_BTN))
        .px(px(14.))
        .mb(sp(SP_2))
        .rounded(rad(R_MD))
        .bg(rgb(ACCENT))
        .cursor_pointer()
        .hover(|x| x.bg(rgb(ACCENT_HOVER)))
        .active(|x| x.bg(rgb(ACCENT_PRESS)).scale(0.98))
        .focus_visible(|x| x.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label("+ 새 일 맡기기")
        .accessibility_state(opens(s, Modal::QuickAsk))
        .on_press(move || s.open_modal(Modal::QuickAsk))
        .child(
            text("+ 새 일 맡기기")
                .text_size(fs(FS_UI))
                .font_weight(W_MEDIUM)
                .text_color(rgb(ON_ACCENT)),
        )
        .child(when(shows_shortcuts, move || {
            text(hint.clone())
                .text_size(fs(FS_XS))
                .text_color(rgba_of(ON_ACCENT, 0.6))
        }))
}

/// "찾기 또는 명령"(명령 팔레트).
pub(crate) fn search_button() -> View {
    let s = st();
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .h(ht(H_BTN))
        .px(px(10.))
        .mb(sp(SP_4))
        .rounded(rad(R_MD))
        .bg(rgba_of(SURF, 0.))
        .border_1()
        .border_color(rgb(LINE))
        .cursor_pointer()
        .hover(|x| x.border_color(rgb(LINE2)).bg(rgb(SURF)))
        .active(|x| x.bg(rgb(RAISED)))
        .focus_visible(|x| x.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label("찾기 또는 명령")
        .accessibility_state(opens(s, Modal::Palette))
        .on_press(move || s.open_modal(Modal::Palette))
        .child(icon(Icon::Search, 14., FAINT))
        .child(txt(FS_SM, FAINT, "찾기 또는 명령").flex_1().truncate())
        .child(kbd(key_label("mod+k")))
}

/// 화면 셋: 오케스트레이터(일하는 중 표시), 확인 요청(기다리는 수), 보드(카드 수).
fn pages_rows() -> View {
    let s = st();
    view()
        .flex_none()
        .flex_col()
        .gap(px(2.))
        .child(nav_row("오케스트레이터", Nav::Orchestrator).child(when(
            move || s.orchestrator_busy(),
            || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .bind_motion(&motion().entering(opacity_in(MS_STATE)))
                    .child(live_dot(ACCENT, 6.))
                    .child(txt(FS_XS, ACCENT_SOFT, "일하는 중"))
            },
        )))
        .child(nav_row("확인 요청", Nav::Inbox).child(badge(move || s.waiting_count(), || true)))
        .child(
            nav_row("보드", Nav::Board)
                .child(badge(move || s.snap.with(|x| x.cards.len()), || false)),
        )
}

/// 프로젝트 목록: 둘 이상이면 "모든 프로젝트" 줄을 먼저 둔다. 고르면 보드가 그 프로젝트를 본다.
fn projects() -> View {
    let s = st();
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(26.))
        .mt(sp(SP_4))
        .mb(sp(SP_1))
        .pl(px(22.))
        .pr(sp(SP_4))
        .child(section("프로젝트"))
        .child(view().flex_1())
        // 프로젝트 만들기는 관리자 범위다(짝지은 휴대폰에서는 숨긴다).
        .child(when(
            move || s.is_admin(),
            move || {
                pressable(
                    view()
                        .flex_none()
                        .w(px(22.))
                        .h(px(22.))
                        .items_center()
                        .justify_center()
                        .rounded(rad(R_SM))
                        .group()
                        .role(AccessibilityRole::Button)
                        .label("새 프로젝트")
                        .tooltip(tip("새 프로젝트"))
                        .accessibility_state(opens(s, Modal::NewProject))
                        .on_press(move || s.open_modal(Modal::NewProject)),
                    HOVER,
                    RAISED,
                )
                .child(
                    icon(Icon::Plus, 14., TEXT)
                        .opacity(0.55)
                        .group_hover(|x| x.opacity(1.))
                        .eased(),
                )
            },
        ));
    // 줄은 프로젝트(이름)가 바뀔 때만 다시 만든다. 수는 줄마다 따로 구독한다.
    let rows = computed(move || {
        s.snap.with(|snap| {
            snap.projects
                .iter()
                .map(|p| (p.slug.clone(), crate::state::project_label(snap, &p.slug)))
                .collect::<Vec<(String, String)>>()
        })
    });
    // 처음 그릴 때 있던 프로젝트. 그 뒤에 생긴 줄만 떠오르며 들어온다.
    let initial: std::collections::HashSet<String> =
        rows.get_untracked().into_iter().map(|r| r.0).collect();
    let list = view()
        .flex_col()
        .gap(px(2.))
        .px(sp(SP_3))
        .pb(sp(SP_2))
        .child(when(
            move || rows.with(|r| r.len() > 1),
            move || {
                nav_item_with(
                    "모든 프로젝트",
                    move || s.nav.get() == Nav::Board && s.project.get().is_none(),
                    Some(color_dot(FAINT)),
                )
                .child(project_count(s, None))
                .on_press(move || s.pick_project(None))
            },
        ))
        .child(each(
            move || rows.get(),
            |r: &(String, String)| r.clone(),
            move |r, _| {
                let (slug, name) = r.get_untracked();
                let me = slug.clone();
                let on = move || {
                    s.project.with(|x| x.as_deref() == Some(me.as_str()))
                        && matches!(s.nav.get(), Nav::Board | Nav::Orchestrator)
                };
                let pick = slug.clone();
                nav_item_with(name, on, Some(color_dot(project_color(&slug))))
                    .child(project_count(s, Some(slug.clone())))
                    .bind_motion(&appear(!initial.contains(&slug)))
                    .on_press(move || s.pick_project(Some(pick.clone())))
            },
        ))
        .child(when(
            move || rows.with(|r| r.is_empty()),
            || {
                view()
                    .px(px(10.))
                    .py(sp(SP_1))
                    .child(txt(FS_XS, FAINT, "아직 프로젝트가 없습니다"))
            },
        ));
    view()
        .flex_1()
        .min_h(px(0.))
        .flex_col()
        .child(head)
        .child(scroll().flex_1().min_h(px(0.)).child(list))
}

/// 프로젝트 줄의 수: 기다리는 카드가 있으면 그 수(호박색), 아니면 전체 카드 수.
fn project_count(s: AppState, project: Option<String>) -> View {
    let p = project.clone();
    let needs = computed(move || s.needs_count(p.as_deref()));
    let total = computed(move || {
        s.snap.with(|x| {
            x.cards
                .iter()
                .filter(|c| project.as_deref().is_none_or(|p| c.project == p))
                .count()
        })
    });
    badge(
        move || match needs.get() {
            0 => total.get(),
            n => n,
        },
        move || needs.get() > 0,
    )
}

/// 새 판 알림(있을 때만). 새 판이 오면 떠오르며 나타나고, 설치하는 동안 단추에 도는 고리가 붙는다.
pub(crate) fn update_box() -> impl IntoElement {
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
            .gap(sp(SP_2))
            .mt(sp(SP_2))
            .mb(sp(SP_2))
            .p(sp(SP_3))
            .rounded(rad(R_LG))
            .bg(rgba_of(ACCENT, 0.1))
            .border_1()
            .border_color(rgba_of(ACCENT, 0.4))
            .bind_motion(&rising())
            .child(
                text(format!("새 판 {tag}"))
                    .text_size(fs(FS_SM))
                    .font_weight(W_MEDIUM)
                    .text_color(rgb(TEXT)),
            )
            .child(
                // 작은 주 단추 모양. 설치하는 동안에도 누를 수는 있다(`run_update`가 한 번만 돈다).
                view()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .h(ht(H_BTN_SM))
                    .px(px(10.))
                    .rounded(rad(R_MD))
                    .bg(rgb(ACCENT))
                    .cursor_pointer()
                    .hover(|x| x.bg(rgb(ACCENT_HOVER)))
                    .active(|x| x.bg(rgb(ACCENT_PRESS)).scale(0.98))
                    .opacity(move || if s.updating.get() { 0.7f32 } else { 1. })
                    .eased()
                    .role(AccessibilityRole::Button)
                    .label(move || label().to_string())
                    .on_press(move || s.run_update())
                    .child(when(move || s.updating.get(), || spinner(12., ON_ACCENT)))
                    .child(
                        text(move || label().to_string())
                            .text_size(fs(FS_SUB))
                            .font_weight(W_MEDIUM)
                            .text_color(rgb(ON_ACCENT)),
                    ),
            )
            .into_element()
    })
}

/// 아래: 설정과 연결 상태. 연결 줄을 누르면 작업 폴더를 연다.
/// 연결 점은 늘 붙어 있다: 연결되면 초록 점과 옅은 고리, 끊기면 호박색으로 넘어가며 숨 쉰다.
/// 백엔드 설명(경로)은 데스크톱에서는 풀이 말풍선에만, 휴대폰 서랍에서는 아래 줄에 보인다.
pub(crate) fn bottom() -> View {
    let s = st();
    let tooltip = s.backend.with_untracked(|b| b.label.clone());
    let compact = horizontal_size_class() == SizeClass::Compact;
    let tone = move || if s.connected.get() { GREEN } else { AMBER };
    let breath = motion();
    effect(move || {
        if !s.connected.get() && !reduce_motion() {
            let _ = breath.play(breathe());
        } else {
            breath.reset();
        }
    });
    let v = view()
        .flex_none()
        .flex_col()
        .gap(px(2.))
        .pt(sp(SP_2))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(crate::insight::usage_chip(s))
        .child(nav_row("설정", Nav::Settings).child(kbd(key_label("mod+,"))))
        .child(pressable(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .h(px(34.))
                .px(px(10.))
                .rounded(rad(R_MD))
                .role(AccessibilityRole::Button)
                .label("연결 상태")
                .tooltip(tip(tooltip))
                .on_press(move || {
                    s.send(Action::OpenFolder {
                        card: None,
                        terminal: false,
                    })
                })
                .child(
                    // 초록 점 둘레에 옅은 고리(GPUI `ring`).
                    view()
                        .flex_none()
                        .w(px(13.))
                        .h(px(13.))
                        .rounded_full()
                        .bg(move || rgba_of(tone(), 0.2))
                        .items_center()
                        .justify_center()
                        .eased_ms(200)
                        .child(
                            view()
                                .w(px(7.))
                                .h(px(7.))
                                .rounded_full()
                                .bg(move || rgb(tone()))
                                .eased_ms(200)
                                .bind_motion(&breath),
                        ),
                )
                .child(
                    rtxt(FS_MICRO, FAINT, move || conn_label(s))
                        .flex_1()
                        .truncate(),
                ),
            HOVER,
            RAISED,
        ));
    if compact {
        v.child(
            view()
                .px(px(10.))
                .pb(px(2.))
                .child(rtxt(FS_XS, FAINT, move || s.backend.with(|b| b.label.clone())).truncate()),
        )
    } else {
        v
    }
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
