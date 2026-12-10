//! jadecode 데스크톱 클라이언트(GPUI).
//!
//! 구조: `jc-client-core`(데이터·컨트롤러) + `ui`(화면). 데이터 계층은 서버와 WebSocket JSON-RPC로 말하고,
//! UI는 그 데이터를 그린다. 붙을 서버가 없으면 `local`이 같은 프로세스 안에 로컬 백엔드를 띄운다.
//! UI를 못 띄우는 환경(헤드리스)에서도 데이터 계층은 테스트할 수 있다.

pub mod desktop_host;
pub mod local;
pub mod local_diff;
pub mod logging;
#[cfg(feature = "ui")]
pub mod ui;

// 데이터 계층은 `jc-client-core`로 옮겼다(휴대폰과 같이 쓴다). 예전 경로를 그대로 둔다.
pub use jc_client_core::{board, controller, format, prefs, theme, view_model};

pub use board::{Board, BoardSnapshot, Card, Connection, Endpoint, SnapshotHandle};
pub use local::{ensure_backend, Backend, BackendKind};
