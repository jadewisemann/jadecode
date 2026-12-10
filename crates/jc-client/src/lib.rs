//! jadecode 데스크톱 호스트: 화면 없이 데스크톱 앱(`jc-app`)이 쓰는 부분.
//!
//! 붙을 서버가 없으면 `local`이 같은 프로세스 안에 로컬 백엔드를 띄우고, `logging`은 로그와
//! 패닉 처리를, `desktop_host`는 운영체제 연동을 맡는다. 데이터 계층은 `jc-client-core`에 있다.
//! (GPUI 화면은 nsh 앱으로 옮긴 뒤 지웠다.)

pub mod desktop_host;
pub mod local;
pub mod logging;

// 데이터 계층은 `jc-client-core`로 옮겼다(휴대폰과 같이 쓴다). 예전 경로를 그대로 둔다.
pub use jc_client_core::{board, controller, format, prefs, theme, view_model};

pub use board::{Board, BoardSnapshot, Card, Connection, Endpoint, SnapshotHandle};
pub use local::{ensure_backend, Backend, BackendKind};
