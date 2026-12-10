//! jadecode 프로토콜 공용 정의.
//!
//! 서버(`jc-core`·`jc-server`)와 클라이언트(`jc-client-core`, 데스크톱·휴대폰)가 같이 쓴다.
//! 휴대폰 빌드에 SQLite·YAML 같은 서버 의존성을 끌고 가지 않도록 여기에는 순수 함수와 상수만 둔다.

pub mod topic;
pub mod version;

/// 대화 화면에 보이는 이벤트 종류. 색인의 "마지막 대화 줄"과 클라이언트의 대화 목록이 같은 목록을 쓴다.
pub const CHAT_KINDS: &[&str] = &[
    "msg.human",
    "instance.output",
    "msg.ask",
    "msg.report",
    "msg.report_done",
    "msg.propose",
    "msg.escalation",
    "msg.error",
    "permission.requested",
];

/// 서버·클라이언트 프로토콜 판(`server.hello`). 서버는 판 N과 N-1을 받는다.
pub const PROTOCOL: u32 = 2;
/// 이 서버가 받는 가장 낮은 클라이언트 프로토콜 판.
pub const MIN_CLIENT_PROTOCOL: u32 = 1;
