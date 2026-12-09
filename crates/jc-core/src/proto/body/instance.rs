//! `instance.*` 본문.

use super::EventBody;
use crate::proto::kind as k;
use crate::proto::status::Role;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `instance.started`. `project`는 새로 더하는 칸이다(예전 줄에는 없다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceStarted {
    pub instance: String,
    pub role: Role,
    pub bot: String,
    pub bot_model: Option<String>,
    pub session_id: String,
    pub pid: u32,
    pub agent: String,
    pub protocol: String,
    pub cwd: String,
    pub card: Option<String>,
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// `instance.briefed` — 감사용 기록(첫 브리프 글자 수).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceBriefed {
    pub instance: String,
    pub chars: u64,
}

/// `instance.failed`. `error`는 드라이버의 원문이다. 새로 더한 칸으로 클라이언트가 글을 만든다:
/// `phase`(`brief`·`respawn`·`mcp_respawn`), `code`(`jc_driver::failure_code`), `agent`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceFailed {
    pub instance: String,
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// `instance.exited`. 재시작 정리는 `{instance, reason: "server_restart"}`만 쓴다.
/// `reason`: process_end·stopped·ended·server_restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceExited {
    pub instance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarts: Option<u64>,
    pub reason: String,
}

/// `instance.restarted`. MCP가 빠져 다시 띄우면 `reason: "mcp_missing"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceRestarted {
    pub instance: String,
    pub resume: bool,
    pub attempt: u64,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `instance.init` — 턴 시작(세션·모델·MCP 연결).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceInit {
    pub instance: String,
    pub session_id: String,
    pub model: String,
    pub mcp_jadecode: Option<String>,
    pub mcp_connected: bool,
}

/// `instance.mcp_missing` — 감사용 기록. `servers`는 에이전트가 알린 MCP 목록 그대로.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceMcpMissing {
    pub instance: String,
    pub servers: Value,
}

/// `instance.output` — 모델 글. 본문 칸 이름이 `kind`라 이름을 바꿔 든다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceOutput {
    pub instance: String,
    pub bot: String,
    #[serde(rename = "kind")]
    pub output_kind: String,
    pub text: String,
}

/// `instance.tool_use`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceToolUse {
    pub instance: String,
    pub bot: String,
    pub tool: String,
    pub input: Value,
}

/// 턴 사용량.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub input: u64,
    pub output: u64,
    pub cache_create: u64,
    pub cache_read: u64,
    pub cost_usd: f64,
    pub model: Option<String>,
}

/// `instance.turn_end`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InstanceTurnEnd {
    pub instance: String,
    pub turn: u64,
    pub num_turns: u64,
    pub is_error: bool,
    pub usage: TurnUsage,
    pub text: Option<String>,
}

/// `instance.turn_error` — 실패한 턴. 내용은 `text`다. `subtype`(새로 더함)은 에이전트 CLI가 준
/// 끝 종류(`error_max_turns`·`error_during_execution` 등)다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceTurnError {
    pub instance: String,
    pub turn: u64,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
}

/// `instance.wake_digest` — 오케스트레이터에게 넣은 이벤트 수와 마지막 seq.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceWakeDigest {
    pub events: u64,
    pub upto: u64,
}

/// `instance.file_written`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceFileWritten {
    pub instance: String,
    pub path: String,
    pub ok: bool,
}

super::event_body! {
    InstanceStarted => k::INSTANCE_STARTED,
    InstanceBriefed => k::INSTANCE_BRIEFED,
    InstanceFailed => k::INSTANCE_FAILED,
    InstanceExited => k::INSTANCE_EXITED,
    InstanceRestarted => k::INSTANCE_RESTARTED,
    InstanceInit => k::INSTANCE_INIT,
    InstanceMcpMissing => k::INSTANCE_MCP_MISSING,
    InstanceOutput => k::INSTANCE_OUTPUT,
    InstanceToolUse => k::INSTANCE_TOOL_USE,
    InstanceTurnEnd => k::INSTANCE_TURN_END,
    InstanceTurnError => k::INSTANCE_TURN_ERROR,
    InstanceWakeDigest => k::INSTANCE_WAKE_DIGEST,
    InstanceFileWritten => k::INSTANCE_FILE_WRITTEN,
}
