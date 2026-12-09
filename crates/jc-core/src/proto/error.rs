//! JSON-RPC 오류 모양. 코드·거절 이유·서식은 서버와 모든 클라이언트가 이것 하나를 쓴다.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Map, Value};

/// 오류 코드. 표준 JSON-RPC 코드와 서버 거절(4000).
pub mod codes {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    /// 서버가 거절함(정책·상태). `data.reason`에 이유.
    pub const REFUSED: i64 = 4000;
}

/// 거절 이유(`data.reason`). 문자열이 계약이다. 모르는 값은 `Other`로 그대로 든다.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Reason {
    /// 예상 단계와 다름(`card.advance expect_stage`).
    Stale,
    /// 경로에 없는 단계.
    NotOnPath,
    /// 경로 끝.
    PathEnd,
    /// 서버만 쓰는 이벤트 종류.
    Reserved,
    /// 사람만 하는 일을 에이전트가 부름.
    HumanOnly,
    /// 한도(구독 수 등).
    Limit,
    /// 인스턴스 없음·끝남.
    Instance,
    /// 기다리는 권한 요청 없음.
    Permission,
    /// 단계 조건 파일 오류.
    ExitConfig,
    /// 단계 종료 조건을 못 채움.
    ExitUnmet,
    /// 이미 있음.
    Exists,
    /// 커넥터 시험 실패.
    TestFailed,
    /// 상태가 맞지 않음(수집함).
    State,
    /// 보낼 커넥터 없음.
    NoConnector,
    /// 답장 실패.
    ReplyFailed,
    /// 가져오기 실패.
    FetchFailed,
    /// gh 명령 없음.
    GhMissing,
    /// gh 명령 실패.
    GhFailed,
    /// 찾는 것이 없음.
    NotFound,
    /// 여럿이 맞음.
    Ambiguous,
    /// 카드에 PR을 열 레포 워크트리가 없음.
    NoRepo,
    /// 기준보다 앞선 커밋이 없음(PR에 올릴 것이 없다).
    NoCommits,
    /// `git push` 실패.
    PushFailed,
    /// 워크트리 셋업이 실패했고 워커 시작 전에 꼭 필요하다(`setup_required`).
    SetupFailed,
    /// 바깥 명령(git·gh)이 시간 안에 끝나지 않았다. `data`에 `command`·`timeout_sec`.
    Timeout,
    Other(String),
}

impl Reason {
    /// `Other`를 뺀 알려진 이유 전부.
    pub const KNOWN: &'static [Reason] = &[
        Reason::Stale,
        Reason::NotOnPath,
        Reason::PathEnd,
        Reason::Reserved,
        Reason::HumanOnly,
        Reason::Limit,
        Reason::Instance,
        Reason::Permission,
        Reason::ExitConfig,
        Reason::ExitUnmet,
        Reason::Exists,
        Reason::TestFailed,
        Reason::State,
        Reason::NoConnector,
        Reason::ReplyFailed,
        Reason::FetchFailed,
        Reason::GhMissing,
        Reason::GhFailed,
        Reason::NotFound,
        Reason::Ambiguous,
        Reason::NoRepo,
        Reason::NoCommits,
        Reason::PushFailed,
        Reason::SetupFailed,
        Reason::Timeout,
    ];

    pub fn as_str(&self) -> &str {
        match self {
            Reason::Stale => "stale",
            Reason::NotOnPath => "not_on_path",
            Reason::PathEnd => "path_end",
            Reason::Reserved => "reserved",
            Reason::HumanOnly => "human_only",
            Reason::Limit => "limit",
            Reason::Instance => "instance",
            Reason::Permission => "permission",
            Reason::ExitConfig => "exit_config",
            Reason::ExitUnmet => "exit_unmet",
            Reason::Exists => "exists",
            Reason::TestFailed => "test_failed",
            Reason::State => "state",
            Reason::NoConnector => "no_connector",
            Reason::ReplyFailed => "reply_failed",
            Reason::FetchFailed => "fetch_failed",
            Reason::GhMissing => "gh_missing",
            Reason::GhFailed => "gh_failed",
            Reason::NotFound => "not_found",
            Reason::Ambiguous => "ambiguous",
            Reason::NoRepo => "no_repo",
            Reason::NoCommits => "no_commits",
            Reason::PushFailed => "push_failed",
            Reason::SetupFailed => "setup_failed",
            Reason::Timeout => "timeout",
            Reason::Other(s) => s,
        }
    }
}

impl From<&str> for Reason {
    fn from(s: &str) -> Self {
        Reason::KNOWN
            .iter()
            .find(|r| r.as_str() == s)
            .cloned()
            .unwrap_or_else(|| Reason::Other(s.to_string()))
    }
}

impl From<String> for Reason {
    fn from(s: String) -> Self {
        Reason::from(s.as_str())
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Reason {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Reason {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Reason::from(String::deserialize(d)?))
    }
}

/// JSON-RPC 오류 객체(`error`). 직렬화 모양은 예전 `rpc::Error`와 같다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// 서버 거절. `data = {reason}`.
    pub fn refused(message: impl Into<String>, reason: impl Into<Reason>) -> Self {
        Self {
            code: codes::REFUSED,
            message: message.into(),
            data: Some(json!({ "reason": reason.into() })),
        }
    }

    /// 서버 거절에 칸을 더 싣는다. `data = {reason, ..extra}`(`reason`이 앞).
    pub fn refused_with(
        message: impl Into<String>,
        reason: Reason,
        extra: Map<String, Value>,
    ) -> Self {
        let mut data = Map::new();
        data.insert("reason".into(), Value::String(reason.as_str().to_string()));
        for (k, v) in extra {
            if k != "reason" {
                data.insert(k, v);
            }
        }
        Self {
            code: codes::REFUSED,
            message: message.into(),
            data: Some(Value::Object(data)),
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(codes::INVALID_PARAMS, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(codes::INTERNAL, message)
    }

    /// 이유를 붙이거나 바꾼다(다른 `data` 칸은 둔다).
    pub fn with_reason(mut self, reason: impl Into<Reason>) -> Self {
        let r = Value::String(reason.into().as_str().to_string());
        match &mut self.data {
            Some(Value::Object(m)) => {
                m.insert("reason".into(), r);
            }
            _ => self.data = Some(json!({ "reason": r })),
        }
        self
    }

    /// `data.reason`.
    pub fn reason(&self) -> Option<Reason> {
        self.data
            .as_ref()
            .and_then(|d| d.get("reason"))
            .and_then(|r| r.as_str())
            .map(Reason::from)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let v = serde_json::to_value(self).unwrap_or(Value::Null);
        f.write_str(&error_text(&v))
    }
}

impl std::error::Error for RpcError {}

/// 오류 응답 한 줄: `코드: 메시지 (이유)`. 서버 거절의 `data.reason`(예: `exit_unmet`, `human_only`)을 붙인다.
/// 모양이 어긋난 프레임도 받는다: 코드가 없으면 `null`, 메시지가 없으면 `error`.
pub fn error_text(e: &Value) -> String {
    let mut s = format!(
        "{}: {}",
        e["code"],
        e["message"].as_str().unwrap_or("error")
    );
    if let Some(r) = e["data"]["reason"].as_str() {
        s.push_str(&format!(" ({r})"));
    }
    s
}
