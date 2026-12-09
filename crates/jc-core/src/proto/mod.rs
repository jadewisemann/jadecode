//! 프로토콜 한 곳: 이벤트 종류와 본문, RPC 메서드와 인자·결과·오류.
//!
//! 서버·CLI·MCP·클라이언트가 모두 여기 정의를 쓴다. 선(wire) 이름과 일지 바이트는
//! 예전 그대로다(`tests/proto_registry.rs`, `tests/journal_compat.rs`가 고정한다).

pub mod body;
pub mod error;
pub mod kind;
pub mod method;
pub mod params;
pub mod status;

pub use body::{Body, Decoded, EventBody};
pub use error::{error_text, Reason, RpcError};
pub use method::{Method, MethodSpec, Wait};
pub use params::{ParamSpec, Rpc};
pub use status::{
    CardStatus, CleanupTrigger, Decision, InstanceState, KeepReason, PrState, ReportStatus, Role,
    Source, DEFAULT_PATH,
};
