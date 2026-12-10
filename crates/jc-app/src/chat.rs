//! 대화 목록과 컴포저. 오케스트레이터 화면과 카드 패널이 같이 쓴다. GPUI `chat.rs`.
//!
//! 공개할 것(카드 패널·확인 요청 화면이 쓴다):
//! - `chat_view(events: impl Fn() -> Vec<EventRow>, scope: Scope) -> impl IntoElement`
//! - `composer(placeholder, on_send: impl Fn(String)) -> impl IntoElement`
//! - `md(text) -> impl IntoElement` (markdown 본문)
