//! 셸: 사이드바 + 화면 + 모달·토스트. GPUI `mod.rs` `render`·`sidebar`.

use crate::parts::*;
use crate::state::{Nav, TOAST_MS, st};
use crate::{overlay, pages};
use nsh_core::prelude::*;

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
    view()
        .flex_1()
        .flex_row()
        .bg(rgb(BG))
        .child(sidebar())
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .child(dynamic(move || {
                    let empty = s.snap.with(|x| x.projects.is_empty() && x.cards.is_empty());
                    let nav = s.nav.get();
                    if empty && nav != Nav::Settings {
                        return pages::welcome::page().into_element();
                    }
                    match nav {
                        Nav::Orchestrator => pages::orchestrator::page().into_element(),
                        Nav::Inbox => pages::inbox::page().into_element(),
                        Nav::Board => pages::board::page().into_element(),
                        Nav::Settings => pages::settings::page().into_element(),
                    }
                })),
        )
        .child(overlay::modal_host())
        .child(overlay::toast_host())
}

fn nav_row(label: &'static str, me: Nav) -> impl IntoElement {
    let s = st();
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .mx(px(8.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(8.))
        .bg(move || {
            if s.nav.get() == me {
                rgb(SELECTED)
            } else {
                rgb(SIDEBAR)
            }
        })
        .hover(|x| x.bg(rgb(HOVER)))
        .role(AccessibilityRole::Button)
        .label(label)
        .on_press(move || s.go(me))
        .child(rtxt(FS_UI, TEXT, move || label.to_string()).flex_1())
}

fn sidebar() -> impl IntoElement {
    let s = st();
    view()
        .w(px(240.))
        .flex_col()
        .gap(px(2.))
        .pt(px(44.))
        .bg(rgb(SIDEBAR))
        .border_r_1()
        .border_color(rgb(LINE))
        .child(nav_row("오케스트레이터", Nav::Orchestrator))
        .child(nav_row("확인 요청", Nav::Inbox))
        .child(nav_row("보드", Nav::Board))
        .child(view().flex_1())
        .child(nav_row("설정", Nav::Settings))
        .child(
            view()
                .px(px(18.))
                .py(px(12.))
                .child(rtxt(FS_XS, FAINT, move || {
                    s.backend.with(|b| b.label.clone())
                })),
        )
}
