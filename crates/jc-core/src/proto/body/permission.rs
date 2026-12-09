//! `permission.*` 본문.

use super::EventBody;
use crate::proto::kind as k;
use crate::proto::status::{Decision, Source};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 정책이 바로 허용한 요청.
pub const MODE_AUTO_ALLOW: &str = "auto_allow";
/// 사람에게 묻는 요청.
pub const MODE_ASK_HUMAN: &str = "ask_human";

/// `permission.requested`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequested {
    pub instance: String,
    pub tool: String,
    pub tool_use_id: String,
    pub input: Value,
    /// `auto_allow`·`ask_human`.
    pub mode: String,
}

impl PermissionRequested {
    /// 사람 답을 기다리는 요청인가(정책 자동 허용이 아니다).
    pub fn needs_human(&self) -> bool {
        self.mode != MODE_AUTO_ALLOW
    }
}

/// `permission.resolved`. 정책 허용은 `message`가 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionResolved {
    pub instance: String,
    pub tool: String,
    pub decision: Decision,
    pub source: Source,
    pub request_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 원격 승인 페이지에서 답했으면 그 기기(새로 더한 칸).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<super::RemoteFrom>,
}

super::event_body! {
    PermissionRequested => k::PERMISSION_REQUESTED,
    PermissionResolved => k::PERMISSION_RESOLVED,
}
