//! 설정: 일반·연결·에이전트와 봇. GPUI `pages.rs` `settings_page`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn page() -> impl IntoElement {
    let _s = st();
    empty("설정", "(준비 중)")
}
