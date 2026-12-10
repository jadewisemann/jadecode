//! 첫 화면: 프로젝트가 하나도 없을 때. GPUI `pages.rs` `welcome`.

use crate::parts::*;
use crate::state::{Modal, st};
use nsh_core::prelude::*;

pub fn page() -> impl IntoElement {
    let s = st();
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(txt(FS_TITLE, TEXT, "jadecode에 오신 것을 환영합니다").font_weight(W_SEMI))
        .child(txt(FS_SM, MUTED, "먼저 프로젝트를 하나 만드세요."))
        .child(
            btn("새 프로젝트", Btn::Primary)
                .test_id("welcome-new-project")
                .on_press(move || s.open_modal(Modal::NewProject)),
        )
}
