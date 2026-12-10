//! 보드: 들어온 일 · 단계 열 · 회신 대기 칸반, 오른쪽 패널. GPUI `board_view.rs`.

use crate::parts::*;
use crate::state::st;
use nsh_core::prelude::*;

pub fn page() -> impl IntoElement {
    let _s = st();
    empty("보드", "(준비 중)")
}
