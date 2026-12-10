//! 데스크톱 배치(설정 › 외형 › 레이아웃). 기본 배치는 `shell::desk_shell`이 그대로 그리고, 여기는
//! 나머지 셋의 몸통이다. 화면 본문(오케스트레이터·보드·카드 패널·설정)은 `pages`의 것을 그대로 쓰고
//! 둘레(사이드바·탭·오른쪽 칸·상태 줄)만 다르게 둔다.
//!
//! - 워크트리형(Orca 풍): 아이콘 줄 · 프로젝트→카드 나무(고정한 카드가 위, 거르기 칸, ⌘J) · 가운데 연 카드의
//!   대화와 최근 카드 탭 · 오른쪽 변경사항/목표 · 아래 상태 줄. 촘촘하다.
//! - 프로젝트형(Cursor Projects 풍): 프로젝트 목록(진행 요약) · 가운데 그 프로젝트의 오케스트레이터 대화 ·
//!   오른쪽 단계별 작업 목록. 작업을 누르면 카드 패널이 오른쪽 칸 위에 열린다.
//! - 집중형: 아이콘 줄(풀이 말풍선)만 두고 보드가 폭을 다 쓴다. 카드 패널은 위에 겹쳐 연다.
//!
//! 색은 토큰만 쓴다(`parts::rgb`). 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 칸을 열고 닫을 때는
//! `animate_panel_change`·`presence`, 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::parts::rgb;
use crate::parts::*;
use crate::shell::{
    Route, badge, bottom, brand, color_dot, conn_label, nav_item_with, nav_row, new_work_button,
    opens, page_area_in, search_button, update_box,
};
use crate::state::{AppState, Modal, Nav, Side, st};
use jc_client_core::board::{BoardSnapshot, Card};
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, Attention};
use jc_proto::features::ids;
use nsh_core::prelude::*;
use std::cell::Cell;
use std::collections::HashMap;

/// 아이콘 줄 폭.
pub const RAIL_W: f32 = 52.;
/// 워크트리형 나무 폭.
pub const TREE_W: f32 = 248.;
/// 워크트리형 오른쪽(변경사항) 칸 폭.
pub const REVIEW_W: f32 = 360.;
/// 프로젝트형 왼쪽(프로젝트) 칸 폭.
pub const PROJECTS_W: f32 = 248.;
/// 프로젝트형 오른쪽(작업) 칸 폭.
pub const TASKS_W: f32 = 400.;
/// 아래 상태 줄 높이.
pub const STATUS_H: f32 = 26.;

// =====================================================================
// 배치
// =====================================================================

/// 워크트리형 몸통.
pub fn worktree() -> View {
    let s = st();
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .child(
            view()
                .flex_1()
                .flex_row()
                .min_h(px(0.))
                .child(rail(false))
                .child(tree())
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .min_w(px(0.))
                        .child(tab_strip(s))
                        .child(page_area_in(Route::Worktree)),
                )
                .child(crate::insight::split_slot(s, false))
                .child(review_column(s)),
        )
        .child(status_bar(s))
}

/// 프로젝트형 몸통.
pub fn project() -> View {
    let s = st();
    view()
        .flex_1()
        .flex_row()
        .min_w(px(0.))
        .child(projects_column(s))
        .child(page_area_in(Route::Project))
        .child(crate::insight::split_slot(s, false))
        .child(tasks_column(s))
}

/// 집중형 몸통.
pub fn focus() -> View {
    view()
        .flex_1()
        .flex_row()
        .min_w(px(0.))
        .child(rail(true))
        .child(page_area_in(Route::Sheet))
}

// =====================================================================
// 공용: 아이콘 줄, 상태 줄, 상태 점
// =====================================================================

/// 아이콘 단추 하나(풀이 말풍선, 고르면 바탕·강조 막대). 아이콘은 고른 것과 아닌 것을 겹쳐 두어 색이 넘어간다.
fn rail_btn(label: &'static str, kind: Icon, on: impl Fn() -> bool + Clone + 'static) -> View {
    let (o1, o2, o3, o4) = (on.clone(), on.clone(), on.clone(), on);
    let glyph = move |color: u32, show: bool, on: Box<dyn Fn() -> bool>| {
        icon(kind, 18., color)
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .opacity(move || if on() == show { 1f32 } else { 0. })
            .eased_ms(MS_STATE)
    };
    pressable(
        view()
            .flex_none()
            .relative()
            .w(px(36.))
            .h(px(36.))
            .rounded(rad(R_MD))
            .items_center()
            .justify_center()
            .bg(selectable_bg(o1, RAISED, rgba_of(SIDEBAR, 0.)))
            .role(AccessibilityRole::Button)
            .label(label)
            .tooltip(tip(label))
            .accessibility_state(move || AccessibilityState {
                selected: o2(),
                ..AccessibilityState::default()
            }),
        HOVER,
        RAISED,
    )
    .child(accent_bar(o3).left(px(-8.)))
    .child(
        view()
            .relative()
            .w(px(18.))
            .h(px(18.))
            .pointer_events(PointerEvents::None)
            .child(glyph(FAINT, false, Box::new(o4.clone())))
            .child(glyph(TEXT, true, Box::new(o4))),
    )
}

/// 아이콘 단추 오른쪽 위에 수 배지를 겹친다.
fn with_badge(b: View, n: impl Fn() -> usize + Clone + 'static, loud: bool) -> View {
    b.child(
        view()
            .absolute()
            .top(px(-4.))
            .right(px(-6.))
            .pointer_events(PointerEvents::None)
            .child(badge(n, move || loud).h(px(16.)).min_w(px(16.)).px(px(4.))),
    )
}

/// 왼쪽 아이콘 줄: 상표, 화면 셋(오케스트레이터·확인 요청·보드), `projects`면 프로젝트 네모들,
/// 아래에 새 일·찾기·설정과 연결 점. 화면 이름은 풀이 말풍선으로 보인다.
fn rail(projects: bool) -> View {
    let s = st();
    let in_session = move || s.side.with(|x| *x == Side::Card);
    let board_on = move || s.nav.get() == Nav::Board;
    let mut col = view()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(view().pb(px(10.)).child(brand_mark(24.)))
        .child(
            rail_btn("오케스트레이터", Icon::Chat, move || {
                s.nav.get() == Nav::Orchestrator
            })
            .on_press(move || s.go(Nav::Orchestrator)),
        )
        .child(with_badge(
            rail_btn("확인 요청", Icon::Inbox, move || {
                s.nav.get() == Nav::Inbox
            })
            .on_press(move || s.go(Nav::Inbox)),
            move || s.waiting_count(),
            true,
        ))
        .child(with_badge(
            rail_btn("보드", Icon::Board, board_on).on_press(move || {
                // 워크트리형에서 카드를 보던 중이면 보드 전체로 돌아간다.
                if in_session() {
                    s.close_side();
                }
                s.go(Nav::Board)
            }),
            move || s.snap.with(|x| x.cards.len()),
            false,
        ));
    if projects {
        col = col.child(rail_projects(s));
    }
    let tone = move || if s.connected.get() { GREEN } else { AMBER };
    let foot = view()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(
            rail_btn("+ 새 일 맡기기", Icon::Plus, move || {
                s.modal.get() == Some(Modal::QuickAsk)
            })
            .accessibility_state(opens(s, Modal::QuickAsk))
            .on_press(move || s.open_modal(Modal::QuickAsk)),
        )
        .child(
            rail_btn("찾기 또는 명령", Icon::Search, move || {
                s.modal.get() == Some(Modal::Palette)
            })
            .accessibility_state(opens(s, Modal::Palette))
            .on_press(move || s.open_modal(Modal::Palette)),
        )
        .child(when(
            move || s.feature(jc_proto::features::ids::USAGE_METER),
            move || {
                rail_btn("사용량", Icon::Gauge, move || {
                    s.modal.get() == Some(Modal::Usage)
                })
                .test_id("rail-usage")
                .accessibility_state(opens(s, Modal::Usage))
                .on_press(move || s.open_modal(Modal::Usage))
            },
        ))
        .child(
            rail_btn("설정", Icon::Settings, move || {
                s.nav.get() == Nav::Settings
            })
            .on_press(move || s.go(Nav::Settings)),
        )
        .child(
            view()
                .w(px(36.))
                .h(px(20.))
                .items_center()
                .justify_center()
                .role(AccessibilityRole::Image)
                .label(move || conn_label(s))
                .tooltip(tip(s.backend.with_untracked(|b| b.label.clone())))
                .child(
                    view()
                        .w(px(7.))
                        .h(px(7.))
                        .rounded_full()
                        .bg(move || rgb(tone()))
                        .eased_ms(200),
                ),
        );
    view()
        .test_id("rail")
        .flex_none()
        .flex_col()
        .items_center()
        .justify_between()
        .w(px(RAIL_W))
        .h_full()
        .pt(px(14.))
        .pb(sp(SP_3))
        .bg(rgb(SIDEBAR))
        .border_r_1()
        .border_color(rgb(LINE))
        .child(col)
        .child(foot)
}

/// 아이콘 줄의 프로젝트 네모(첫 글자, 프로젝트 색). 누르면 그 프로젝트의 보드.
fn rail_projects(s: AppState) -> View {
    let rows = computed(move || {
        s.snap.with(|snap| {
            snap.projects
                .iter()
                .map(|p| (p.slug.clone(), crate::state::project_label(snap, &p.slug)))
                .collect::<Vec<(String, String)>>()
        })
    });
    view()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .mt(sp(SP_3))
        .pt(sp(SP_3))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(each(
            move || rows.get(),
            |r: &(String, String)| r.clone(),
            move |r, _| {
                let (slug, name) = r.get_untracked();
                let color = project_color(&slug);
                let me = slug.clone();
                let on = move || {
                    s.project.with(|x| x.as_deref() == Some(me.as_str()))
                        && s.nav.get() == Nav::Board
                };
                let on2 = on.clone();
                let letter: String = name.chars().next().map(String::from).unwrap_or_default();
                let pick = slug.clone();
                view()
                    .test_id(&format!("rail-project:{slug}"))
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(rad(R_MD))
                    .items_center()
                    .justify_center()
                    .bg(rgba_of(color, 0.18))
                    .border_1()
                    .border_color(move || if on() { rgb(color) } else { rgba_of(color, 0.) })
                    .cursor_pointer()
                    .hover(move |x| x.bg(rgba_of(color, 0.28)))
                    .active(|x| x.scale(0.94))
                    .eased_ms(MS_STATE)
                    .role(AccessibilityRole::Button)
                    .label(format!("프로젝트 {name}"))
                    .tooltip(tip(name.clone()))
                    .accessibility_state(move || AccessibilityState {
                        selected: on2(),
                        ..AccessibilityState::default()
                    })
                    .on_press(move || s.pick_project(Some(pick.clone())))
                    .child(txt(FS_SM, TEXT, letter).font_weight(W_BOLD))
            },
        ))
}

/// 일하는 중인 에이전트 수(오케스트레이터 포함).
fn running_agents(snap: &BoardSnapshot) -> usize {
    snap.instances
        .iter()
        .filter(|i| matches!(i.state.as_str(), "busy" | "working" | "starting"))
        .count()
}

/// 아래 상태 줄: 연결, 일하는 에이전트, 기다리는 일, 지금 프로젝트.
fn status_bar(s: AppState) -> View {
    let running = computed(move || s.snap.with(|x| running_agents(x)));
    let waiting = computed(move || s.waiting_count());
    let tone = move || if s.connected.get() { GREEN } else { AMBER };
    let item = || view().flex_row().items_center().gap(px(6.));
    view()
        .test_id("status-bar")
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_4))
        .h(px(STATUS_H))
        .px(sp(SP_3))
        .bg(rgb(SIDEBAR))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            pressable(
                item()
                    .h_full()
                    .px(px(6.))
                    .role(AccessibilityRole::Button)
                    .label("연결 상태")
                    .on_press(move || s.go(Nav::Settings)),
                HOVER,
                RAISED,
            )
            .child(
                view()
                    .w(px(7.))
                    .h(px(7.))
                    .rounded_full()
                    .bg(move || rgb(tone()))
                    .eased_ms(200),
            )
            .child(rtxt(FS_MICRO, MUTED, move || conn_label(s))),
        )
        .child(
            item()
                .test_id("status-running")
                .child(
                    view()
                        .w(px(7.))
                        .h(px(7.))
                        .items_center()
                        .justify_center()
                        .child(when(move || running.get() > 0, || live_dot(GREEN, 7.)))
                        .child(when(
                            move || running.get() == 0,
                            || view().w(px(7.)).h(px(7.)).rounded_full().bg(rgb(FAINT)),
                        )),
                )
                .child(rtxt(FS_MICRO, MUTED, move || {
                    format!("에이전트 {} 일하는 중", running.get())
                })),
        )
        .child(
            pressable(
                item()
                    .test_id("status-waiting")
                    .h_full()
                    .px(px(6.))
                    .role(AccessibilityRole::Button)
                    .label("확인 요청")
                    .on_press(move || s.go(Nav::Inbox)),
                HOVER,
                RAISED,
            )
            .child(
                text(move || format!("기다림 {}", waiting.get()))
                    .text_size(fs(FS_MICRO))
                    .font_weight(W_MEDIUM)
                    .text_color(move || {
                        if waiting.get() > 0 {
                            rgb(AMBER)
                        } else {
                            rgb(MUTED)
                        }
                    })
                    .eased_colors(MS_STATE),
            ),
        )
        .child(crate::insight::status_usage(s))
        .child(view().flex_1())
        .child(
            item()
                .test_id("status-project")
                .child(dynamic(move || match s.project.get() {
                    Some(p) => color_dot(project_color(&p)).into_element(),
                    None => color_dot(FAINT).into_element(),
                }))
                .child(rtxt(FS_MICRO, MUTED, move || match s.project.get() {
                    Some(p) => s.project_label(&p),
                    None => "모든 프로젝트".to_string(),
                })),
        )
}

/// 카드 상태를 짧게(줄의 접근성 이름에 붙인다).
fn att_name(a: Option<Attention>) -> &'static str {
    match a {
        Some(Attention::Running) => "일하는 중",
        Some(Attention::NeedsYou) => "나를 기다림",
        Some(Attention::Done) => "끝남",
        _ => "쉬는 중",
    }
}

/// 카드 상태 점: 초록 숨 쉬는 점(일하는 중), 호박색(나를 기다림), 회색(쉬는 중), 체크(끝남).
/// 넷을 겹쳐 두고 투명도로 넘어간다(다시 만들지 않는다).
fn state_dot(att: Memo<Option<Attention>>) -> View {
    let layer = move |show: fn(Option<Attention>) -> bool, child: View| {
        view()
            .absolute()
            .inset(px(0.))
            .items_center()
            .justify_center()
            .opacity(move || if show(att.get()) { 1f32 } else { 0. })
            .eased_ms(MS_STATE)
            .child(child)
    };
    let dot = |c: u32| view().w(px(7.)).h(px(7.)).rounded_full().bg(rgb(c));
    view()
        .flex_none()
        .relative()
        .w(px(12.))
        .h(px(12.))
        .accessibility_elements_hidden(true)
        .child(layer(
            |a| matches!(a, Some(Attention::Idle) | None),
            dot(FAINT),
        ))
        .child(layer(|a| a == Some(Attention::NeedsYou), dot(AMBER)))
        .child(layer(
            |a| a == Some(Attention::Done),
            icon(Icon::Check, 12., GREEN),
        ))
        .child(layer(
            |a| a == Some(Attention::Running),
            view().child(when(
                move || att.get() == Some(Attention::Running),
                || live_dot(GREEN, 7.),
            )),
        ))
}

/// 카드 경로 → 사람이 볼 일인지(모든 줄이 함께 본다).
fn attention(s: AppState) -> Memo<HashMap<String, Attention>> {
    computed(move || s.snap.with(|x| vm::attention_map(x)))
}

/// 첫 그림 뒤에 `rows`가 바뀌면(거르기, 고정, 새 카드) 줄들이 미끄러져 자리를 옮긴다.
fn animate_rows<T: PartialEq + Clone + 'static>(rows: Memo<T>) {
    let first = Cell::new(true);
    effect(move || {
        rows.with(|_| ());
        if !first.replace(false) {
            animate_list_change();
        }
    });
}

// =====================================================================
// 워크트리형
// =====================================================================

/// 나무의 줄: 프로젝트 머리 또는 카드.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum TreeRow {
    Project(String),
    Card(String),
}

/// 거르기 글에 맞는 카드인가(낱말이 모두 제목이나 경로에 있다).
fn card_matches(q: &str, c: &Card) -> bool {
    let hay = format!("{} {}", c.title, c.id).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

/// 나무의 줄 목록: 프로젝트마다 머리, 그 아래 카드(고정한 카드가 위). 거르는 중이면 맞는 카드가 없는
/// 프로젝트는 뺀다.
pub(crate) fn tree_rows(snap: &BoardSnapshot, q: &str, pins: &[String]) -> Vec<TreeRow> {
    let q = q.trim().to_lowercase();
    let mut out = vec![];
    for p in &snap.projects {
        let mut cards: Vec<&Card> = snap
            .cards
            .iter()
            .filter(|c| c.project == p.slug && card_matches(&q, c))
            .collect();
        if !q.is_empty() && cards.is_empty() {
            continue;
        }
        cards.sort_by_key(|c| !pins.contains(&c.path));
        out.push(TreeRow::Project(p.slug.clone()));
        out.extend(cards.into_iter().map(|c| TreeRow::Card(c.path.clone())));
    }
    out
}

/// 거르기 글에 맞는 첫 카드(⌘J 뒤 Enter).
fn first_match(s: AppState) -> Option<String> {
    let q = s.card_filter.get_untracked();
    let pins = s.pinned.get_untracked();
    s.snap.with_untracked(|snap| {
        tree_rows(snap, &q, &pins)
            .into_iter()
            .find_map(|r| match r {
                TreeRow::Card(p) => Some(p),
                TreeRow::Project(_) => None,
            })
    })
}

/// 워크트리형 나무: 거르기 칸과 프로젝트→카드 줄.
fn tree() -> View {
    let s = st();
    let att = attention(s);
    let rows = computed(move || {
        let q = s.card_filter.get();
        let pins = s.pinned.get();
        let rows = s.snap.with(|snap| tree_rows(snap, &q, &pins));
        // "내 일"이 켜져 있으면 남이 맡은 카드는 뺀다(`task_owners`가 꺼져 있으면 그대로).
        rows.into_iter()
            .filter(|r| match r {
                TreeRow::Card(p) => s.card_visible(p),
                TreeRow::Project(_) => true,
            })
            .collect::<Vec<_>>()
    });
    animate_rows(rows);
    let list = view()
        .flex_col()
        .gap(px(1.))
        .px(sp(SP_2))
        .pb(sp(SP_2))
        .child(each(
            move || rows.get(),
            |r: &TreeRow| r.clone(),
            move |r, _| match r.get_untracked() {
                TreeRow::Project(slug) => tree_project(s, slug).into_element(),
                TreeRow::Card(path) => tree_card(s, att, path).into_element(),
            },
        ))
        .child(when(
            move || rows.with(|r| r.is_empty()),
            move || {
                view().px(px(10.)).py(sp(SP_2)).child(txt(
                    FS_XS,
                    FAINT,
                    if s.card_filter.get_untracked().trim().is_empty() {
                        "아직 프로젝트가 없습니다"
                    } else {
                        "맞는 카드가 없습니다"
                    },
                ))
            },
        ));
    view()
        .test_id("tree")
        .flex_none()
        .flex_col()
        .w(px(TREE_W))
        .h_full()
        .bg(rgb(SIDEBAR))
        .border_r_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .h(px(36.))
                .px(sp(SP_4))
                .child(section("작업 트리"))
                .child(view().flex_1())
                .child(when(
                    move || s.is_admin(),
                    move || {
                        icon_btn(Icon::Plus, "새 카드")
                            .test_id("tree-new-card")
                            .on_press(move || s.open_modal(Modal::NewCard))
                    },
                )),
        )
        .child(
            view()
                .flex_none()
                .px(sp(SP_3))
                .pb(sp(SP_2))
                .child(filter_box(s)),
        )
        .child(scroll().flex_1().min_h(px(0.)).child(list))
}

/// 카드 거르기 칸. ⌘J(워크트리형)로 포커스를 잡고, Enter로 첫 카드를 열고, Esc로 비운다.
fn filter_box(s: AppState) -> Input {
    let field = element_ref();
    let seen = Cell::new(s.jump.get_untracked());
    effect(move || {
        let n = s.jump.get();
        if n > seen.replace(n) {
            field.focus();
        }
    });
    input_box(
        nsh_base::input()
            .element_ref(&field)
            .test_id("tree-filter")
            .placeholder(keys(&format!("카드 찾기 · {}", key_label("mod+j"))))
            .value(s.card_filter)
            .on_change(move |t: &str| s.card_filter.set(t.to_string()))
            .on_submit(move |_: &str| {
                if let Some(p) = first_match(s) {
                    s.card_tab.set(crate::state::CardTab::Thread);
                    s.open_card(p);
                }
            })
            .on_key_press(move |k: &str| {
                if k == "Escape" {
                    s.card_filter.set(String::new());
                    field.blur();
                }
            }),
    )
    .py(px(5.))
    .text_size(fs(FS_SUB))
}

/// 나무의 프로젝트 머리: 색 점, 이름, 수. 누르면 그 프로젝트의 보드(카드는 닫는다).
fn tree_project(s: AppState, slug: String) -> View {
    let name = s
        .snap
        .with_untracked(|x| crate::state::project_label(x, &slug));
    let me = slug.clone();
    let on = move || {
        s.project.with(|x| x.as_deref() == Some(me.as_str()))
            && s.nav.get() == Nav::Board
            && s.side.with(|x| *x != Side::Card)
    };
    let p = slug.clone();
    let total = computed(move || {
        s.snap
            .with(|x| x.cards.iter().filter(|c| c.project == p).count())
    });
    let pick = slug.clone();
    nav_item_with(name, on, Some(color_dot(project_color(&slug))))
        .test_id(&format!("tree-project:{slug}"))
        .h(px(28.))
        .mt(px(6.))
        .child(badge(move || total.get(), || false))
        .on_press(move || {
            s.close_side();
            s.pick_project(Some(pick.clone()));
        })
}

/// 나무의 카드 줄: 상태 점, 제목, 고정 핀. 누르면 그 카드의 대화를 가운데에 연다.
fn tree_card(s: AppState, att: Memo<HashMap<String, Attention>>, path: String) -> View {
    let p = path.clone();
    let title = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).map(|c| c.title.clone()))
            .unwrap_or_default()
    });
    let p = path.clone();
    let a = computed(move || att.with(|m| m.get(&p).copied()));
    let p = path.clone();
    let on = move || {
        s.selected_card.with(|c| c.as_deref() == Some(p.as_str()))
            && s.side.with(|x| *x == Side::Card)
            && s.nav.get() == Nav::Board
    };
    let p = path.clone();
    let pinned = computed(move || s.pinned.with(|x| x.contains(&p)));
    let (on1, on2, on3) = (on.clone(), on.clone(), on);
    let open = path.clone();
    let pin_path = path.clone();
    let row = pressable(
        view()
            .flex_none()
            .relative()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .pl(px(22.))
            .pr(px(4.))
            .rounded(rad(R_SM))
            .group()
            .bg(selectable_bg(on1, RAISED, rgba_of(SIDEBAR, 0.)))
            .role(AccessibilityRole::Button)
            .label(move || format!("{} · {}", title.get(), att_name(a.get())))
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            })
            .on_press(move || {
                s.card_tab.set(crate::state::CardTab::Thread);
                s.open_card(open.clone())
            }),
        HOVER,
        RAISED,
    );
    row.test_id(&format!("tree-card:{path}"))
        .child(crate::insight::kb_ring(s, path.clone(), R_SM + 1.))
        .child(accent_bar(on3).left(px(-8.)).top(px(6.)).bottom(px(6.)))
        .child(state_dot(a))
        .child(
            text(move || title.get())
                .text_size(fs(FS_SM))
                .text_color(rgb(BODY))
                .flex_1()
                .truncate(),
        )
        .child(
            view()
                .flex_none()
                .w(px(22.))
                .h(px(22.))
                .rounded(rad(R_SM))
                .items_center()
                .justify_center()
                .opacity(move || if pinned.get() { 1f32 } else { 0. })
                .group_hover(|x| x.opacity(1.))
                .hover(|x| x.bg(rgb(HOVER)))
                .cursor_pointer()
                .eased()
                .role(AccessibilityRole::Button)
                .label(move || {
                    if pinned.get() {
                        "고정 풀기"
                    } else {
                        "고정"
                    }
                    .to_string()
                })
                .test_id(&format!("tree-pin:{path}"))
                .on_press(move || s.toggle_pin(&pin_path))
                .child(
                    view()
                        .relative()
                        .w(px(13.))
                        .h(px(13.))
                        .child(
                            icon(Icon::Pin, 13., FAINT)
                                .absolute()
                                .opacity(move || if pinned.get() { 0f32 } else { 1. })
                                .eased_ms(MS_STATE),
                        )
                        .child(
                            icon(Icon::Pin, 13., ACCENT)
                                .absolute()
                                .opacity(move || if pinned.get() { 1f32 } else { 0. })
                                .eased_ms(MS_STATE),
                        ),
                ),
        )
}

/// 워크트리형 가운데 위의 탭 줄(최근에 연 카드). 탭은 누르면 그 카드로, ×로 닫는다.
/// 연 카드가 없으면 줄이 없다.
fn tab_strip(s: AppState) -> AnyElement {
    let att = attention(s);
    let has = computed(move || s.open_tabs.with(|t| !t.is_empty()));
    let tabs = computed(move || s.open_tabs.get());
    animate_rows(tabs);
    {
        let first = Cell::new(true);
        effect(move || {
            has.get();
            if !first.replace(false) {
                layout_ease(MS_STATE as f32);
            }
        });
    }
    when(has, move || {
        view()
            .test_id("tabs-strip")
            .flex_none()
            .flex_row()
            .items_end()
            .h(px(34.))
            .px(sp(SP_2))
            .gap(px(2.))
            .bg(rgb(SIDEBAR))
            .border_b_1()
            .border_color(rgb(LINE))
            .role(AccessibilityRole::Tablist)
            .child({
                // 처음 그릴 때 있던 탭은 그대로, 그 뒤에 연 탭만 스며든다.
                let initial = tabs.get_untracked();
                each(
                    move || tabs.get(),
                    |p: &String| p.clone(),
                    move |p, _| {
                        let path = p.get_untracked();
                        let fresh = !initial.contains(&path);
                        tab(s, att, path)
                            .bind_motion(&if fresh {
                                motion().entering(fade_in())
                            } else {
                                motion()
                            })
                            .into_element()
                    },
                )
            })
    })
    .into_element()
}

fn tab(s: AppState, att: Memo<HashMap<String, Attention>>, path: String) -> View {
    let p = path.clone();
    let title = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).map(|c| c.title.clone()))
            .unwrap_or_else(|| "사라진 카드".to_string())
    });
    let p = path.clone();
    let a = computed(move || att.with(|m| m.get(&p).copied()));
    let p = path.clone();
    let on = move || {
        s.selected_card.with(|c| c.as_deref() == Some(p.as_str()))
            && s.side.with(|x| *x == Side::Card)
            && s.nav.get() == Nav::Board
    };
    let (on1, on2, on3, on4) = (on.clone(), on.clone(), on.clone(), on);
    let open = path.clone();
    let close = path.clone();
    view()
        .test_id(&format!("tab:{path}"))
        .flex_none()
        .relative()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .h(px(30.))
        .max_w(px(220.))
        .pl(px(10.))
        .pr(px(4.))
        .rounded_t(rad(R_MD))
        .bg(move || if on1() { rgb(BG) } else { rgba_of(BG, 0.) })
        .border_t(px(1.))
        .border_l(px(1.))
        .border_r(px(1.))
        .border_color(move || if on2() { rgb(LINE) } else { rgba_of(LINE, 0.) })
        .group()
        .cursor_pointer()
        .hover(|x| x.bg(rgb(HOVER)))
        .eased_ms(MS_STATE)
        .role(AccessibilityRole::Tab)
        .label(move || title.get())
        .accessibility_state(move || AccessibilityState {
            selected: on3(),
            ..AccessibilityState::default()
        })
        .on_press(move || {
            s.card_tab.set(crate::state::CardTab::Thread);
            s.open_card(open.clone())
        })
        // 고른 탭 위의 강조선.
        .child(
            view()
                .absolute()
                .top(px(0.))
                .left(px(6.))
                .right(px(6.))
                .h(px(2.))
                .rounded_b(px(2.))
                .bg(rgb(ACCENT))
                .pointer_events(PointerEvents::None)
                .opacity(move || if on4() { 1f32 } else { 0. })
                .eased_ms(MS_STATE),
        )
        .child(state_dot(a))
        .child(
            text(move || title.get())
                .text_size(fs(FS_SUB))
                .text_color(rgb(BODY))
                .truncate()
                .min_w(px(0.)),
        )
        .child(
            view()
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .rounded(rad(R_SM))
                .items_center()
                .justify_center()
                .opacity(0.5)
                .group_hover(|x| x.opacity(1.))
                .hover(|x| x.bg(rgb(RAISED)))
                .eased()
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label("탭 닫기")
                .test_id(&format!("tab-close:{path}"))
                .on_press(move || s.close_tab(&close))
                .child(icon(Icon::Close, 12., MUTED)),
        )
}

/// 워크트리형 오른쪽 칸(변경사항·목표). 카드를 열면 밀려 들어오고 가운데가 비켜 선다.
fn review_column(s: AppState) -> AnyElement {
    let shown = computed(move || {
        s.nav.get() == Nav::Board
            && s.side.with(|x| *x == Side::Card)
            && s.selected_card.with(|c| {
                c.as_ref()
                    .is_some_and(|p| s.snap.with(|x| x.card_by_path(p).is_some()))
            })
    });
    {
        let first = Cell::new(true);
        effect(move || {
            shown.get();
            if !first.replace(false) {
                animate_panel_change();
            }
        });
    }
    presence(
        move || shown.get(),
        slide_in_x(16.),
        fade_out(),
        move || {
            view()
                .test_id("review-column")
                .flex_none()
                .flex_col()
                .w(px(REVIEW_W))
                .h_full()
                .bg(rgb(PANEL))
                .border_l_1()
                .border_color(rgb(LINE))
                .child(crate::pages::card::review())
        },
    )
}

// =====================================================================
// 프로젝트형
// =====================================================================

/// 프로젝트 하나의 진행: (전체, 끝남, 일하는 중, 나를 기다림).
fn progress(
    snap: &BoardSnapshot,
    att: &HashMap<String, Attention>,
    slug: &str,
) -> (usize, usize, usize, usize) {
    let mine: Vec<&Card> = snap.cards.iter().filter(|c| c.project == slug).collect();
    let n = |a: Attention| mine.iter().filter(|c| att.get(&c.path) == Some(&a)).count();
    (
        mine.len(),
        n(Attention::Done),
        n(Attention::Running),
        n(Attention::NeedsYou),
    )
}

/// 프로젝트형 왼쪽: 상표·새 일·찾기·확인 요청, 프로젝트 목록(진행 요약), 아래 설정·연결.
fn projects_column(s: AppState) -> View {
    let att = attention(s);
    let rows = computed(move || {
        s.snap.with(|snap| {
            snap.projects
                .iter()
                .map(|p| (p.slug.clone(), crate::state::project_label(snap, &p.slug)))
                .collect::<Vec<(String, String)>>()
        })
    });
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
        .child(when(
            move || s.is_admin(),
            move || {
                icon_btn(Icon::Plus, "새 프로젝트")
                    .accessibility_state(opens(s, Modal::NewProject))
                    .on_press(move || s.open_modal(Modal::NewProject))
            },
        ));
    let list = view()
        .flex_col()
        .gap(px(4.))
        .px(sp(SP_3))
        .pb(sp(SP_2))
        .child(each(
            move || rows.get(),
            |r: &(String, String)| r.clone(),
            move |r, _| {
                let (slug, name) = r.get_untracked();
                project_row(s, att, slug, name).into_element()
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
        .test_id("projects-column")
        .flex_none()
        .flex_col()
        .w(px(PROJECTS_W))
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
                .child(
                    nav_row("확인 요청", Nav::Inbox)
                        .child(badge(move || s.waiting_count(), || true)),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.))
                .flex_col()
                .child(head)
                .child(scroll().flex_1().min_h(px(0.)).child(list)),
        )
        .child(
            view()
                .flex_none()
                .flex_col()
                .px(sp(SP_3))
                .child(update_box())
                .child(bottom()),
        )
}

/// 프로젝트 줄: 색 점·이름·요약 글과 끝난 비율 막대. 누르면 그 프로젝트의 오케스트레이터와 대화.
fn project_row(
    s: AppState,
    att: Memo<HashMap<String, Attention>>,
    slug: String,
    name: String,
) -> View {
    let p = slug.clone();
    let prog = computed(move || {
        let snap = s.snap.get();
        att.with(|a| progress(&snap, a, &p))
    });
    let me = slug.clone();
    let on = move || {
        s.project.with(|x| x.as_deref() == Some(me.as_str()))
            && matches!(s.nav.get(), Nav::Orchestrator | Nav::Board)
    };
    let (on1, on2, on3) = (on.clone(), on.clone(), on);
    let color = project_color(&slug);
    let pick = slug.clone();
    let bar = view()
        .flex_row()
        .h(px(3.))
        .rounded_full()
        .overflow_hidden()
        .bg(rgba_of(TEXT, 0.08))
        .child(
            view()
                .h_full()
                .rounded_full()
                .bg(rgb(color))
                .flex_grow(move || prog.with(|p| p.1 as f32)),
        )
        .child(
            view()
                .h_full()
                .flex_grow(move || prog.with(|p| if p.0 == 0 { 1. } else { (p.0 - p.1) as f32 })),
        );
    pressable(
        view()
            .flex_none()
            .relative()
            .flex_col()
            .gap(px(5.))
            .px(px(10.))
            .py(px(8.))
            .rounded(rad(R_MD))
            .bg(selectable_bg(on1, RAISED, rgba_of(SIDEBAR, 0.)))
            .role(AccessibilityRole::Button)
            .label(format!("프로젝트 {name}"))
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            })
            .on_press(move || {
                s.close_side();
                s.set_project(Some(pick.clone()));
                s.go(Nav::Orchestrator);
            }),
        HOVER,
        RAISED,
    )
    .test_id(&format!("proj-row:{slug}"))
    .child(accent_bar(on3).left(px(-12.)))
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(color_dot(color))
            .child(
                txt(FS_UI, TEXT, name.clone())
                    .font_weight(W_MEDIUM)
                    .flex_1()
                    .truncate(),
            )
            .child(badge(move || prog.with(|p| p.3), || true)),
    )
    .child(
        rtxt(FS_XS, FAINT, move || {
            let (total, done, running, _) = prog.get();
            if total == 0 {
                "아직 작업이 없습니다".to_string()
            } else {
                format!("끝남 {done}/{total} · 진행 {running}")
            }
        })
        .truncate(),
    )
    .child(bar)
}

/// 작업 목록의 줄: 단계 머리 또는 카드.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TaskRow {
    Stage(String),
    Card(String),
}

/// 프로젝트형 오른쪽: 지금 프로젝트의 작업을 단계별로. 작업을 누르면 카드 패널이 이 칸 위에 열린다.
/// 확인 요청·설정 화면에서는 없다(가운데가 넓어진다).
fn tasks_column(s: AppState) -> AnyElement {
    let shown = computed(move || {
        matches!(s.nav.get(), Nav::Orchestrator | Nav::Board)
            && s.snap.with(|x| !x.projects.is_empty())
    });
    {
        let first = Cell::new(true);
        effect(move || {
            shown.get();
            if !first.replace(false) {
                animate_panel_change();
            }
        });
    }
    presence(
        move || shown.get(),
        slide_in_x(16.),
        fade_out(),
        move || tasks_view(s),
    )
}

fn tasks_view(s: AppState) -> View {
    let att = attention(s);
    let project = computed(move || {
        s.project
            .get()
            .or_else(|| s.snap.with(|x| x.projects.first().map(|p| p.slug.clone())))
            .unwrap_or_default()
    });
    let rows = computed(move || {
        let p = project.get();
        s.snap.with(|snap| {
            let mut out = vec![];
            for stage in vm::ordered_stages(snap, Some(&p)) {
                let cards: Vec<String> = snap
                    .cards
                    .iter()
                    .filter(|c| c.project == p && c.stage == stage)
                    .filter(|c| s.card_visible(&c.path))
                    .map(|c| c.path.clone())
                    .collect();
                if cards.is_empty() {
                    continue;
                }
                out.push(TaskRow::Stage(stage));
                out.extend(cards.into_iter().map(TaskRow::Card));
            }
            out
        })
    });
    animate_rows(rows);
    let counts = computed(move || {
        let snap = s.snap.get();
        let p = project.get();
        att.with(|a| progress(&snap, a, &p))
    });
    let card_open = computed(move || {
        s.side.with(|x| *x == Side::Card)
            && s.selected_card.with(|c| {
                c.as_ref()
                    .is_some_and(|p| s.snap.with(|x| x.card_by_path(p).is_some()))
            })
    });
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .h(px(60.))
        .px(sp(SP_5))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(1.))
                .child(txt(FS_BODY, TEXT, "작업").font_weight(W_BOLD))
                .child(
                    rtxt(FS_SUB, FAINT, move || {
                        let (total, done, running, needs) = counts.get();
                        format!("{total}개 · 끝남 {done} · 진행 {running} · 기다림 {needs}")
                    })
                    .truncate(),
                ),
        )
        .child(crate::team::mine_toggle(s))
        .child(crate::insight::issues_button(s))
        .child(
            btn_sm("+ 작업", Btn::Secondary)
                .test_id("task-new")
                .on_press(move || s.open_modal(Modal::NewCard)),
        );
    let list = view()
        .flex_col()
        .gap(px(2.))
        .px(sp(SP_3))
        .py(sp(SP_3))
        .child(each(
            move || rows.get(),
            |r: &TaskRow| r.clone(),
            move |r, _| match r.get_untracked() {
                TaskRow::Stage(st) => stage_head(s, project, st).into_element(),
                TaskRow::Card(path) => task_row(s, att, path).into_element(),
            },
        ))
        .child(when(
            move || rows.with(|r| r.is_empty()),
            move || {
                view().p(sp(SP_4)).child(empty(
                    "아직 작업이 없습니다",
                    "가운데에서 오케스트레이터에게 일을 맡기면 작업이 여기에 생깁니다.",
                ))
            },
        ));
    view()
        .test_id("tasks-column")
        .flex_none()
        .relative()
        .flex_col()
        .w(px(TASKS_W))
        .h_full()
        .bg(rgb(PANEL))
        .border_l_1()
        .border_color(rgb(LINE))
        .child(head)
        .child(scroll().flex_1().min_h(px(0.)).child(list))
        // 카드 패널은 작업 목록 위에 밀려 들어온다(닫으면 목록이 다시 보인다).
        .child(presence(
            move || card_open.get(),
            slide_in_x(24.),
            slide_out_x(24.),
            move || {
                view()
                    .test_id("side")
                    .absolute()
                    .inset(px(0.))
                    .flex_col()
                    .bg(rgb(PANEL))
                    .child(crate::pages::card::panel())
            },
        ))
}

/// 단계 머리: 단계 이름과 그 단계의 작업 수.
fn stage_head(s: AppState, project: Memo<String>, stage: String) -> View {
    let st = stage.clone();
    let n = computed(move || {
        let p = project.get();
        s.snap.with(|x| {
            x.cards
                .iter()
                .filter(|c| c.project == p && c.stage == st)
                .count()
        })
    });
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .pt(sp(SP_3))
        .pb(px(4.))
        .px(px(8.))
        .child(section(format::stage_label(&stage)))
        .child(rtxt(FS_XS, FAINT, move || n.get().to_string()))
}

/// 작업 줄: 맡은 봇 얼굴(없으면 빈 자리), 제목, 상태 알약, 주인·PR 칩 자리.
fn task_row(s: AppState, att: Memo<HashMap<String, Attention>>, path: String) -> View {
    let p = path.clone();
    let card = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).cloned())
            .unwrap_or_default()
    });
    let p = path.clone();
    let a = computed(move || att.with(|m| m.get(&p).copied()));
    // 얼굴은 봇·표정이 바뀔 때만 다시 만든다.
    let face = computed(move || {
        let snap = s.snap.get();
        let needs = a.get() == Some(Attention::NeedsYou);
        card.with(|c| {
            crate::pages::board::card_faces(&snap, c, needs)
                .into_iter()
                .next()
        })
        .map(|(look, mood)| (look.key.clone(), mood))
    });
    let status = computed(move || (card.with(|c| c.status.clone()), a.get()));
    let p = path.clone();
    let on = move || {
        s.selected_card.with(|c| c.as_deref() == Some(p.as_str()))
            && s.side.with(|x| *x == Side::Card)
    };
    let (on1, on2) = (on.clone(), on);
    let open = path.clone();
    pressable(
        view()
            .flex_none()
            .relative()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .min_h(px(40.))
            .px(px(8.))
            .py(px(6.))
            .rounded(rad(R_MD))
            .bg(selectable_bg(on1, RAISED, rgba_of(PANEL, 0.)))
            .role(AccessibilityRole::Button)
            .label(move || format!("{} · {}", card.with(|c| c.title.clone()), att_name(a.get())))
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            })
            .on_press(move || {
                s.card_tab.set(crate::state::CardTab::Thread);
                s.open_card(open.clone())
            }),
        HOVER,
        RAISED,
    )
    .test_id(&format!("task:{path}"))
    .child(crate::insight::kb_ring(s, path.clone(), R_MD + 1.))
    .child(
        view()
            .flex_none()
            .w(px(24.))
            .h(px(24.))
            .items_center()
            .justify_center()
            .child(dynamic(move || match face.get() {
                Some((key, mood)) => avatar_mood(&vm::bot_look(&key), mood, 22.).into_element(),
                None => view()
                    .w(px(20.))
                    .h(px(20.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(LINE2))
                    .into_element(),
            })),
    )
    .child(
        view()
            .flex_1()
            .min_w(px(0.))
            .flex_col()
            .gap(px(3.))
            .child(
                text(move || card.with(|c| c.title.clone()))
                    .text_size(fs(FS_SM))
                    .font_weight(W_MEDIUM)
                    .text_color(rgb(TEXT))
                    .truncate(),
            )
            .child(task_chips(s, path.clone())),
    )
    .child(dynamic(move || {
        let (st, a) = status.get();
        if a == Some(Attention::Running) {
            pill_live("일하는 중").into_element()
        } else {
            status_pill(&st, a == Some(Attention::NeedsYou)).into_element()
        }
    }))
}

/// 작업 줄의 주인·PR 칩 자리. `task_owners`·`pr_links` 기능 깃발이 켜져 있을 때만 칩을 단다
/// (깃발이 꺼져 있으면 단계 글만 보인다).
fn task_chips(s: AppState, path: String) -> View {
    let p = path.clone();
    let stage = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).map(|c| format::stage_label(&c.stage)))
            .unwrap_or_default()
    });
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(rtxt(FS_XS, FAINT, move || stage.get()))
        .child(crate::projects::card_chips(s, path.clone()))
        .child(when(
            move || s.feature(ids::TASK_OWNERS) || s.feature(ids::PR_LINKS),
            move || {
                view()
                    .flex_row()
                    .gap(px(4.))
                    .test_id(&format!("task-chips:{path}"))
                    .child(crate::team::card_chips(s, path.clone()))
            },
        ))
}
