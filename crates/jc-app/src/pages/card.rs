//! 카드 패널: 대화·바뀐 내용·목표 탭. 보드 오른쪽 칸에 열린다. GPUI `board_view.rs` 카드 패널.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn panel() -> impl IntoElement {
    let _s = st();
    empty("카드", "(준비 중)")
}
