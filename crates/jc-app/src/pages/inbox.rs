//! 확인 요청: 봇이 사람을 기다리는 승인·질문. GPUI `pages.rs` `inbox_page`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn page() -> impl IntoElement {
    let _s = st();
    empty("확인 요청", "(준비 중)")
}
