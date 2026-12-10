//! 들어온 일 하나(보드 오른쪽 칸). 회신 대기면 회신 패널. GPUI `board_view.rs` `intake_pane`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn panel(_id: String) -> impl IntoElement {
    let _s = st();
    empty("들어온 일", "(준비 중)")
}
