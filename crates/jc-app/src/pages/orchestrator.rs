//! 오케스트레이터: 프로젝트의 오케스트레이터와 나누는 대화. GPUI `pages.rs` `orchestrator_page`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn page() -> impl IntoElement {
    let _s = st();
    empty("오케스트레이터", "(준비 중)")
}
