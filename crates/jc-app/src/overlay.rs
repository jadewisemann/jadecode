//! 모달(새 프로젝트·새 카드·빠른 입력), 명령 팔레트, 토스트. GPUI `overlay.rs`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

/// 열린 모달(없으면 아무것도 그리지 않는다).
pub fn modal_host() -> impl IntoElement {
    let s = st();
    when(
        move || s.modal.get().is_some(),
        move || {
            view()
                .absolute()
                .inset(px(0.))
                .bg(rgba_of(BG, 0.6))
                .items_center()
                .justify_center()
                .on_press(move || s.close_modal())
                .child(txt(FS_UI, TEXT, "(모달 준비 중)"))
        },
    )
}

/// 토스트(오른쪽 아래).
pub fn toast_host() -> impl IntoElement {
    let s = st();
    dynamic(move || match s.toast.get() {
        Some(t) => view()
            .absolute()
            .right(px(20.))
            .bottom(px(20.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(if t.error { rgb(RED) } else { rgb(LINE2) })
            .child(txt(FS_SM, TEXT, t.text))
            .into_element(),
        None => view().into_element(),
    })
}
