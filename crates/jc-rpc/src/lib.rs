//! jadecode 서버에 붙는 JSON-RPC 클라이언트(WebSocket over 유닉스 소켓 또는 TCP).
//!
//! CLI·MCP·앱·e2e가 이것 하나를 쓴다. 서버 찾기(`Endpoint::discover`), 대기 한도(`Timeout`),
//! 오류 모양(`ClientError`), 오류 한 줄(`error_text`)이 모두 여기서 같다.

pub mod blocking;
pub mod client;
pub mod endpoint;
pub mod error;
pub mod timeout;

pub use blocking::BlockingClient;
pub use client::{
    call, call_frame, call_frame_within, call_typed, result_of, Client, FrameSink, FrameStream,
};
pub use endpoint::{probe_alive, Endpoint, SERVER_JSON, SOCKET_ENV};
pub use error::ClientError;
pub use jc_core::proto::error::error_text;
pub use jc_core::proto::{Reason, RpcError};
pub use timeout::{Timeout, TIMEOUT_ENV};
