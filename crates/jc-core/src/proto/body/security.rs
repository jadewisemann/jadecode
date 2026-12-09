//! `security.*` 본문. 서버만 쓴다.

use super::EventBody;
use crate::proto::error::Reason;
use crate::proto::kind as k;
use serde::{Deserialize, Serialize};

/// `security.refused` — 에이전트 연결이 사람만 하는 일을 부르려 했다(주제 `global`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityRefused {
    pub method: String,
    pub pid: Option<i32>,
    pub reason: Reason,
}

super::event_body! {
    SecurityRefused => k::SECURITY_REFUSED,
}
