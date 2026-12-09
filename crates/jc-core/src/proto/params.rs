//! RPC 메서드의 인자(params)와 결과(result) 모양.
//!
//! - 칸 이름은 지금 선(wire) 이름 그대로다.
//! - 모르는 칸은 거절하지 않는다(`deny_unknown_fields` 없음). 예전 클라이언트가 보내는 여분 칸
//!   (`permission.request`의 `card` 등)이 그대로 통한다.
//! - 기본값이 있는 칸은 `Option`이고 같은 이름의 메서드가 기본값을 채운다. `null`도 "없음"이다.
//! - 정수 칸은 너그럽다: 숫자나 숫자 문자열(`"30"`)을 받는다. 모델이 넘긴 인자를 MCP가 그대로 전한다.
//! - 참·거짓 칸은 엄격하다(`"true"` 문자열은 오류).
//! - 모양이 열린 결과는 `Value`다.

use super::body::{CardPrOpened, CardPrStatus, PrChecks, RemoteFrom};
use super::status::{default_path, PrState, ReportStatus, Role, DEFAULT_PATH};
use crate::taskmd::RepoRef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 인자 칸 하나의 설명(`server.info`가 알려 줄 수 있다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ParamSpec {
    pub name: &'static str,
    pub required: bool,
    /// `string`·`integer`·`boolean`·`object`·`array`·`string[]`·`any`.
    pub ty: &'static str,
}

/// 인자 구조체가 자기 칸 목록을 알려 준다.
pub trait ParamFields {
    const FIELDS: &'static [ParamSpec];

    /// 있는 칸을 하나씩 읽어 보고 처음 틀린 칸과 이유를 돌려준다(오류 문구에 칸 이름을 넣는다).
    fn field_error(_obj: &Map<String, Value>) -> Option<(&'static str, String)> {
        None
    }
}

/// 메서드 하나: 이름과 인자·결과 형. `proto::method::m`의 표지 형이 구현한다.
pub trait Rpc {
    const METHOD: super::method::Method;
    type Params: Serialize + serde::de::DeserializeOwned + ParamFields;
    type Result: Serialize + serde::de::DeserializeOwned;
}

/// 인자 JSON을 구조체로 읽는다. `null`은 `{}`로 본다. 오류는 모두 -32602다.
/// - 빠진 필수 칸: `params.<칸> required`
/// - 칸의 모양이 틀림: `params.<칸>: <이유>`
/// - 인자 전체가 객체가 아님 등: `params: <이유>`
pub fn from_params<P: serde::de::DeserializeOwned + ParamFields>(
    v: &Value,
) -> Result<P, super::error::RpcError> {
    let empty;
    let v = if v.is_null() {
        empty = Value::Object(Map::new());
        &empty
    } else {
        v
    };
    P::deserialize(v).map_err(|e| {
        let m = e.to_string();
        let missing = m
            .strip_prefix("missing field `")
            .and_then(|r| r.split('`').next())
            .filter(|f| P::FIELDS.iter().any(|s| s.name == *f));
        let msg = match (missing, v.as_object().and_then(P::field_error)) {
            (Some(f), _) => format!("params.{f} required"),
            (None, Some((f, why))) => format!("params.{f}: {why}"),
            (None, None) => format!("params: {m}"),
        };
        super::error::RpcError::invalid_params(msg)
    })
}

/// 칸 하나를 그 칸의 형으로 읽어 본다(`field_error`가 쓴다).
#[doc(hidden)]
pub fn check_field<'de, T, F>(
    obj: &'de Map<String, Value>,
    name: &'static str,
    read: F,
) -> Option<(&'static str, String)>
where
    F: FnOnce(&'de Value) -> Result<T, serde_json::Error>,
{
    let v = obj.get(name)?;
    read(v).err().map(|e| (name, e.to_string()))
}

/// 너그러운 정수 읽기.
pub mod lenient {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    /// 숫자 또는 숫자 문자열 → `Some(n)`, `null`·없음 → `None`, 그 밖은 오류.
    pub fn opt_u64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        match Option::<Value>::deserialize(d)? {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
                serde::de::Error::custom(format!("expected a non-negative integer, got {n}"))
            }),
            Some(Value::String(s)) => {
                s.trim().parse::<u64>().map(Some).map_err(|_| {
                    serde::de::Error::custom(format!("expected an integer, got {s:?}"))
                })
            }
            Some(other) => Err(serde::de::Error::custom(format!(
                "expected an integer, got {other}"
            ))),
        }
    }

    /// 꼭 있어야 하는 정수. `opt_u64`와 같고 `null`이면 오류다(칸이 없으면 serde가 `missing field`).
    pub fn u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        opt_u64(d)?.ok_or_else(|| serde::de::Error::custom("expected an integer, got null"))
    }
}

/// 인자 구조체와 칸 목록을 한 번에 만든다.
/// 칸마다 `이름: 형 => req|req_int|opt|int "형 이름",`. `opt`·`int`는 `Option`이고 없거나 `null`이면
/// `None`, `int`·`req_int`는 너그러운 정수다. `req`·`req_int`는 없으면 오류다.
macro_rules! params_struct {
    // 다 모았다.
    (@build [$(#[$sm:meta])*] $name:ident [$($done:tt)*] [$($spec:tt)*] [$($chk:tt)*]) => {
        $(#[$sm])*
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        pub struct $name { $($done)* }
        impl ParamFields for $name {
            const FIELDS: &'static [ParamSpec] = &[$($spec)*];
            fn field_error(obj: &Map<String, Value>) -> Option<(&'static str, String)> {
                type Check = fn(&Map<String, Value>) -> Option<(&'static str, String)>;
                let checks: &[Check] = &[$($chk)*];
                checks.iter().find_map(|c| c(obj))
            }
        }
    };
    (@build [$(#[$sm:meta])*] $name:ident [$($done:tt)*] [$($spec:tt)*] [$($chk:tt)*]
        $(#[$fm:meta])* $f:ident : $t:ty => req $ty:literal, $($rest:tt)*) => {
        params_struct!(@build [$(#[$sm])*] $name
            [$($done)* $(#[$fm])* pub $f: $t,]
            [$($spec)* ParamSpec { name: stringify!($f), required: true, ty: $ty },]
            [$($chk)* |obj: &Map<String, Value>| check_field(obj, stringify!($f), <$t as Deserialize>::deserialize),]
            $($rest)*);
    };
    (@build [$(#[$sm:meta])*] $name:ident [$($done:tt)*] [$($spec:tt)*] [$($chk:tt)*]
        $(#[$fm:meta])* $f:ident : $t:ty => req_int $ty:literal, $($rest:tt)*) => {
        params_struct!(@build [$(#[$sm])*] $name
            [$($done)* $(#[$fm])* #[serde(deserialize_with = "lenient::u64")] pub $f: $t,]
            [$($spec)* ParamSpec { name: stringify!($f), required: true, ty: $ty },]
            [$($chk)* |obj: &Map<String, Value>| check_field(obj, stringify!($f), lenient::u64),]
            $($rest)*);
    };
    (@build [$(#[$sm:meta])*] $name:ident [$($done:tt)*] [$($spec:tt)*] [$($chk:tt)*]
        $(#[$fm:meta])* $f:ident : $t:ty => opt $ty:literal, $($rest:tt)*) => {
        params_struct!(@build [$(#[$sm])*] $name
            [$($done)* $(#[$fm])* #[serde(default, skip_serializing_if = "Option::is_none")] pub $f: $t,]
            [$($spec)* ParamSpec { name: stringify!($f), required: false, ty: $ty },]
            [$($chk)* |obj: &Map<String, Value>| check_field(obj, stringify!($f), <$t as Deserialize>::deserialize),]
            $($rest)*);
    };
    (@build [$(#[$sm:meta])*] $name:ident [$($done:tt)*] [$($spec:tt)*] [$($chk:tt)*]
        $(#[$fm:meta])* $f:ident : $t:ty => int $ty:literal, $($rest:tt)*) => {
        params_struct!(@build [$(#[$sm])*] $name
            [$($done)* $(#[$fm])*
             #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient::opt_u64")]
             pub $f: $t,]
            [$($spec)* ParamSpec { name: stringify!($f), required: false, ty: $ty },]
            [$($chk)* |obj: &Map<String, Value>| check_field(obj, stringify!($f), lenient::opt_u64),]
            $($rest)*);
    };
    ($( $(#[$sm:meta])* pub struct $name:ident { $($body:tt)* } )*) => {
        $( params_struct!(@build [$(#[$sm])*] $name [] [] [] $($body)*); )*
    };
}

params_struct! {
    /// 인자 없음(`{}`·`null` 모두 받는다).
    pub struct NoParams {}

    /// `events.append {topic, kind?, body?}`
    pub struct EventsAppendParams {
        topic: String => req "string",
        kind: Option<String> => opt "string",
        body: Option<Value> => opt "any",
    }

    /// `events.subscribe {topics?, from_seq?}`
    pub struct EventsSubscribeParams {
        topics: Option<Vec<String>> => opt "string[]",
        from_seq: Option<u64> => int "integer",
    }

    /// `events.tail {topics?, limit?, before_seq?}`
    pub struct EventsTailParams {
        topics: Option<Vec<String>> => opt "string[]",
        limit: Option<u64> => int "integer",
        before_seq: Option<u64> => int "integer",
    }

    /// `cards.list {project?, stage?}`
    pub struct CardsListParams {
        project: Option<String> => opt "string",
        stage: Option<String> => opt "string",
    }

    /// `card.get {card}`·`card.exit_status {card}`
    pub struct CardRefParams {
        card: String => req "string",
    }

    /// `card.set_status {card, status}`
    pub struct CardSetStatusParams {
        card: String => req "string",
        status: String => req "string",
    }

    /// `card.advance {card, to?, expect_stage?}`
    pub struct CardAdvanceParams {
        card: String => req "string",
        to: Option<String> => opt "string",
        expect_stage: Option<String> => opt "string",
    }

    /// `card.approve {card, note?}`
    pub struct CardApproveParams {
        card: String => req "string",
        note: Option<String> => opt "string",
        /// 원격 접속에서 한 일이면 그 기기(사람 연결만, 기록용).
        remote: Option<RemoteFrom> => opt "object",
    }

    /// `card.worktree_cleanup {card, force?}` — `force`는 사람만(커밋하지 않은 작업도 지운다).
    pub struct CardWorktreeCleanupParams {
        card: String => req "string",
        force: Option<bool> => opt "boolean",
    }

    /// `card.append_event {card, kind?, body?}`
    pub struct CardAppendEventParams {
        card: String => req "string",
        kind: Option<String> => opt "string",
        body: Option<Value> => opt "any",
    }

    /// `card.add {project, title, path?, repos?, depends_on?, parent?, body?}`
    pub struct CardAddParams {
        project: String => req "string",
        title: String => req "string",
        path: Option<Vec<String>> => opt "string[]",
        repos: Option<Vec<RepoRef>> => opt "array",
        depends_on: Option<Vec<String>> => opt "string[]",
        parent: Option<String> => opt "string",
        body: Option<String> => opt "string",
        /// 원격 접속에서 만든 카드면 그 기기(사람 연결만, 기록용).
        remote: Option<RemoteFrom> => opt "object",
    }

    /// `project.add {name, repo_path?, repo?}`
    pub struct ProjectAddParams {
        name: String => req "string",
        repo_path: Option<String> => opt "string",
        repo: Option<String> => opt "string",
    }

    /// `instance.start {role?, project, bot?, card?, model?, agent?, id?}`
    pub struct InstanceStartParams {
        role: Option<Role> => opt "string",
        project: String => req "string",
        bot: Option<String> => opt "string",
        card: Option<String> => opt "string",
        model: Option<String> => opt "string",
        agent: Option<String> => opt "string",
        id: Option<String> => opt "string",
    }

    /// `instance.send {instance, text, from?}`
    pub struct InstanceSendParams {
        instance: String => req "string",
        text: String => req "string",
        from: Option<String> => opt "string",
        /// 원격 접속에서 보낸 말이면 그 기기(사람 연결만, `msg.human`에 남는다).
        remote: Option<RemoteFrom> => opt "object",
    }

    /// `instance.stop {instance}`
    pub struct InstanceStopParams {
        instance: String => req "string",
    }

    /// `permission.request {instance, tool_name?, input?, tool_use_id?, card?}`.
    /// `card`(MCP·pi가 보낸다)가 있으면 서버가 인스턴스의 카드와 맞춰 본다.
    pub struct PermissionRequestParams {
        instance: String => req "string",
        tool_name: Option<String> => opt "string",
        input: Option<Value> => opt "any",
        tool_use_id: Option<String> => opt "string",
        card: Option<String> => opt "string",
    }

    /// `permission.resolve {request_seq, allow, message?}`
    pub struct PermissionResolveParams {
        request_seq: u64 => req_int "integer",
        allow: bool => req "boolean",
        message: Option<String> => opt "string",
        /// 원격 접속에서 답했으면 그 기기(기록용).
        remote: Option<RemoteFrom> => opt "object",
    }

    /// `intake.add {project, title, source?, body?, url?, from?, external_id?, connector?, raw_id?}`
    pub struct IntakeAddParams {
        project: String => req "string",
        title: String => req "string",
        source: Option<String> => opt "string",
        body: Option<String> => opt "string",
        url: Option<String> => opt "string",
        from: Option<String> => opt "string",
        external_id: Option<String> => opt "string",
        connector: Option<String> => opt "string",
        raw_id: Option<String> => opt "string",
    }

    /// `intake.list {project?, state?}`
    pub struct IntakeListParams {
        project: Option<String> => opt "string",
        state: Option<String> => opt "string",
    }

    /// `intake.get {id}`
    pub struct IntakeIdParams {
        id: String => req "string",
    }

    /// `intake.triage {id, decision?, title?, brief?, done_when?, note?}`
    pub struct IntakeTriageParams {
        id: String => req "string",
        decision: Option<String> => opt "string",
        title: Option<String> => opt "string",
        brief: Option<String> => opt "string",
        done_when: Option<String> => opt "string",
        note: Option<String> => opt "string",
    }

    /// `intake.close {id, note?}`
    pub struct IntakeCloseParams {
        id: String => req "string",
        note: Option<String> => opt "string",
    }

    /// `intake.reply {id, text}`
    pub struct IntakeReplyParams {
        id: String => req "string",
        text: String => req "string",
    }

    /// `intake.sync_github {project, repo, limit?}`
    pub struct IntakeSyncGithubParams {
        project: String => req "string",
        repo: String => req "string",
        limit: Option<u64> => int "integer",
    }

    /// `connectors.save {name, project, preset, fields?}`
    pub struct ConnectorsSaveParams {
        name: String => req "string",
        project: String => req "string",
        preset: String => req "string",
        fields: Option<Map<String, Value>> => opt "object",
    }

    /// `connectors.remove {name}`·`connectors.test {name}`
    pub struct ConnectorNameParams {
        name: String => req "string",
    }

    /// `connectors.sync {name?}`
    pub struct ConnectorsSyncParams {
        name: Option<String> => opt "string",
    }

    /// `card.pr_open {card, title?, body?, draft?, repo?}`. 제목·본문이 없으면 카드에서 만든다.
    /// `repo`가 없으면 워크트리가 열린 첫 레포.
    pub struct CardPrOpenParams {
        card: String => req "string",
        title: Option<String> => opt "string",
        body: Option<String> => opt "string",
        draft: Option<bool> => opt "boolean",
        repo: Option<String> => opt "string",
    }
}

/// `msg.post`의 `msg`. `kind`로 갈린다. 말한 쪽(`actor`)과 주제는 서버가 정한다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AgentMsg {
    /// 카드 상태 칸도 함께 바뀐다(`ReportStatus::card_status`).
    Report {
        status: ReportStatus,
        summary: String,
        #[serde(default)]
        evidence: Vec<String>,
    },
    Ask {
        question: String,
        #[serde(default)]
        options: Vec<String>,
    },
    /// 사람 절차 제안.
    Propose {
        summary: String,
        #[serde(default)]
        detail: String,
    },
    Error {
        message: String,
    },
    Escalation {
        summary: String,
        #[serde(default)]
        detail: String,
        #[serde(default)]
        escalated_from: Value,
    },
    Ack {
        #[serde(deserialize_with = "lenient::u64")]
        upto: u64,
    },
    /// 받는 인스턴스에 전하고 그쪽 주제에 남긴다.
    Reply {
        to: String,
        text: String,
        #[serde(default)]
        reply_to: Value,
    },
    /// `reply`와 같고 종류만 다르다.
    Instruction {
        to: String,
        text: String,
        #[serde(default)]
        reply_to: Value,
    },
}

impl AgentMsg {
    /// 선 이름(`kind` 칸).
    pub fn kind(&self) -> &'static str {
        match self {
            AgentMsg::Report { .. } => "report",
            AgentMsg::Ask { .. } => "ask",
            AgentMsg::Propose { .. } => "propose",
            AgentMsg::Error { .. } => "error",
            AgentMsg::Escalation { .. } => "escalation",
            AgentMsg::Ack { .. } => "ack",
            AgentMsg::Reply { .. } => "reply",
            AgentMsg::Instruction { .. } => "instruction",
        }
    }
}

/// `msg.post {msg}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MsgPostParams {
    pub msg: AgentMsg,
}

impl ParamFields for MsgPostParams {
    const FIELDS: &'static [ParamSpec] = &[ParamSpec {
        name: "msg",
        required: true,
        ty: "object",
    }];
    fn field_error(obj: &Map<String, Value>) -> Option<(&'static str, String)> {
        check_field(obj, "msg", AgentMsg::deserialize)
    }
}

impl EventsAppendParams {
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or(super::kind::DEFAULT_APPEND)
    }
    pub fn body(&self) -> Value {
        self.body.clone().unwrap_or(Value::Null)
    }
}

impl EventsSubscribeParams {
    pub fn topics(&self) -> Vec<String> {
        self.topics.clone().unwrap_or_default()
    }
    pub fn from_seq(&self) -> u64 {
        self.from_seq.unwrap_or(0)
    }
}

impl EventsTailParams {
    pub const DEFAULT_LIMIT: u64 = 50;
    pub const MAX_LIMIT: u64 = 1000;
    pub fn topics(&self) -> Vec<String> {
        self.topics.clone().unwrap_or_default()
    }
    /// 기본 50, 많아야 1000.
    pub fn limit(&self) -> u64 {
        self.limit
            .unwrap_or(Self::DEFAULT_LIMIT)
            .min(Self::MAX_LIMIT)
    }
}

impl CardApproveParams {
    pub fn note(&self) -> &str {
        self.note.as_deref().unwrap_or("")
    }
}

impl CardAppendEventParams {
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or(super::kind::CARD_NOTE)
    }
    pub fn body(&self) -> Value {
        self.body.clone().unwrap_or(Value::Null)
    }
}

impl CardAddParams {
    /// 경로가 없으면 기본 단계(`DEFAULT_PATH`).
    pub fn path(&self) -> Vec<String> {
        self.path.clone().unwrap_or_else(default_path)
    }
    pub fn default_path() -> &'static [&'static str] {
        DEFAULT_PATH
    }
}

impl InstanceStartParams {
    pub fn role(&self) -> Role {
        self.role.unwrap_or(Role::Worker)
    }
    pub fn bot(&self) -> &str {
        self.bot.as_deref().unwrap_or("worker")
    }
}

impl InstanceSendParams {
    /// 보낸 쪽. 없으면 사람.
    pub fn from(&self) -> &str {
        self.from.as_deref().unwrap_or("human")
    }
    pub fn is_human(&self) -> bool {
        self.from() == "human"
    }
}

impl PermissionRequestParams {
    pub fn tool_name(&self) -> &str {
        self.tool_name.as_deref().unwrap_or("")
    }
    pub fn input(&self) -> Value {
        self.input
            .clone()
            .unwrap_or_else(|| Value::Object(Map::new()))
    }
    pub fn tool_use_id(&self) -> &str {
        self.tool_use_id.as_deref().unwrap_or("")
    }
}

impl PermissionResolveParams {
    pub fn message(&self) -> &str {
        self.message.as_deref().unwrap_or("")
    }
}

impl IntakeAddParams {
    pub fn source(&self) -> &str {
        match self.source.as_deref().map(str::trim) {
            None | Some("") => "memo",
            Some(s) => s,
        }
    }
}

impl IntakeTriageParams {
    pub fn decision(&self) -> &str {
        self.decision.as_deref().unwrap_or("card")
    }
}

impl IntakeSyncGithubParams {
    pub const DEFAULT_LIMIT: u64 = 30;
    pub const MAX_LIMIT: u64 = 200;
    /// 기본 30, 많아야 200.
    pub fn limit(&self) -> u64 {
        self.limit
            .unwrap_or(Self::DEFAULT_LIMIT)
            .min(Self::MAX_LIMIT)
    }
}

impl ConnectorsSaveParams {
    pub fn fields(&self) -> Map<String, Value> {
        self.fields.clone().unwrap_or_default()
    }
}

// ---------- 결과 ----------

/// `events.append` → `{seqs, seq}`(`seq`는 마지막, 비었으면 null).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventsAppendResult {
    pub seqs: Vec<u64>,
    pub seq: Option<u64>,
}

/// `events.subscribe` → `{subscription, head_seq, from_seq}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventsSubscribeResult {
    pub subscription: u64,
    pub head_seq: u64,
    pub from_seq: u64,
}

/// `events.head` → `{seq}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventsHeadResult {
    pub seq: u64,
}

/// `events.tail`·`permissions.pending` → `{events, head_seq}`(줄은 일지 한 줄 그대로).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventsPage {
    pub events: Vec<Value>,
    pub head_seq: u64,
}

/// `cards.list` → `{cards, head_seq}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardsListResult {
    pub cards: Vec<Value>,
    pub head_seq: u64,
}

/// `card.append_event` → `{path, kind, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardAppendEventResult {
    pub path: String,
    pub kind: String,
    pub seqs: Vec<u64>,
}

/// `card.set_status` → `{path, status, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardSetStatusResult {
    pub path: String,
    pub status: String,
    pub seqs: Vec<u64>,
}

/// 워크트리 하나의 정리 결과. `removed`가 거짓이면 `reason`이 남긴 이유다
/// (워크트리가 없던 레포는 `removed: false`, `reason: None`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorktreeCleanupRow {
    pub repo: String,
    pub removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<super::status::KeepReason>,
    pub detail: String,
    /// 남긴 까닭의 자세한 칸(새로 더함, 빈 칸은 쓰지 않는다).
    #[serde(flatten)]
    pub facts: super::body::KeepFacts,
}

/// 확인 요청 한 줄의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxKind {
    /// 규칙 밖 권한 요청(`permission.requested`).
    Permission,
    /// 답을 기다리는 질문·제안·오류·올림.
    Question,
    /// 사람 승인을 기다리는 단계(`card.exit_checked`).
    Gate,
}

/// `inbox.list`의 한 줄: 사람을 기다리는 일. 규칙은 `jc_core::inbox`와 `permissions.pending`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxEntry {
    pub kind: InboxKind,
    /// 그 일의 이벤트 seq(권한 요청은 `request_seq`).
    pub seq: u64,
    pub ts: u64,
    pub topic: String,
    /// 프로젝트(주제에서 읽는다, 없으면 빈 글).
    pub project: String,
    /// 카드 경로(`work/p/c`)와 제목.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_title: Option<String>,
    /// 물은 인스턴스와 그 봇.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// 한 줄 제목(도구 이름, 질문, 단계 이동 `verify → pr`).
    pub title: String,
    /// 자세한 글(명령·경로, 제안 내용). 길면 줄인다.
    #[serde(default)]
    pub detail: String,
    /// 질문에 딸린 고를 답.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// 단계 승인: 지금 단계와 넘어갈 단계.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// `inbox.list` → `{items, head_seq}`. 권한 요청, 단계 승인, 질문 순(각각 오래된 것부터).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxListResult {
    pub items: Vec<InboxEntry>,
    pub head_seq: u64,
}

/// `card.worktree_cleanup` → `{path, results}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardWorktreeCleanupResult {
    pub path: String,
    pub results: Vec<WorktreeCleanupRow>,
}

impl CardWorktreeCleanupParams {
    pub fn force(&self) -> bool {
        self.force.unwrap_or(false)
    }
}

/// `card.advance`·`card.approve` → `{path, stage, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardStageResult {
    pub path: String,
    pub stage: String,
    pub seqs: Vec<u64>,
}

/// 종료 조건 한 줄. `card.exit_status`의 `conditions` 줄이고, `exit_unmet` 거절의 `data.results`
/// 줄도 이 모양으로 읽힌다(칸 순서는 서버가 쓰는 `json!` 순서와 같다).
///
/// 조건 칸은 종류마다 하나다: `command`(+`timeout_sec`)·`report`·`review`·`human`.
/// `skip`(조건 있는 단계를 건너뛰려 함)은 거절 결과에만 있고 `stage`를 싣는다.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExitCondition {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// 통과했나. 명령을 이 단계에서 아직 돌리지 않았으면 null.
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub detail: String,
    /// 명령 결과 칸. 없으면 쓰지 않고, 확인했지만 값이 없으면 null(`Some(None)`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::body::nullable::deserialize"
    )]
    pub exit_code: Option<Option<i64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::body::nullable::deserialize"
    )]
    pub output: Option<Option<String>>,
    /// 명령 결과를 읽은 `card.exit_checked`의 seq.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::body::nullable::deserialize"
    )]
    pub checked_seq: Option<Option<u64>>,
    /// 명령을 시작하지 못했거나 기다리지 못한 io 오류 종류(`not_found` 등). 새로 더함.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
}

impl ExitCondition {
    /// 통과했다(null은 아니다).
    pub fn met(&self) -> bool {
        self.ok == Some(true)
    }
}

/// `card.exit_status` → `{path, stage, conditions, ok, config}`.
/// 조건 파일을 읽지 못하면 `{path, stage, conditions: [], ok: false, error}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardExitStatusResult {
    pub path: String,
    pub stage: String,
    pub conditions: Vec<ExitCondition>,
    pub ok: bool,
    /// 조건 파일 경로(`policy/stages.toml`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// 조건 파일 오류.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `card.add` → `{path, id, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CardAddResult {
    pub path: String,
    pub id: String,
    pub seqs: Vec<u64>,
}

/// `project.add` → `{path, slug, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectAddResult {
    pub path: String,
    pub slug: String,
    pub seqs: Vec<u64>,
}

/// `instance.send` → `{instance, sent, topic}`(`topic`은 받는 쪽 주제, 모르면 null).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InstanceSendResult {
    pub instance: String,
    pub sent: bool,
    pub topic: Option<String>,
}

/// `instance.stop` → `{instance, stopped}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InstanceStopResult {
    pub instance: String,
    pub stopped: bool,
}

/// `permission.resolve` → `{request_seq, allow}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionResolveResult {
    pub request_seq: u64,
    pub allow: bool,
}

/// `intake.close` → `{id, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IntakeCloseResult {
    pub id: String,
    pub seqs: Vec<u64>,
}

/// `intake.reply` → `{id, sent, seqs}`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IntakeReplyResult {
    pub id: String,
    pub sent: bool,
    pub seqs: Vec<u64>,
}

/// 카드의 PR: `card.pr_opened`·`card.pr_status`를 차례로 접은 것.
/// `cards.list` 줄의 `pr`, `card.pr_open`·`card.pr_status` 결과의 `pr`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrInfo {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub base: String,
    pub state: PrState,
    #[serde(default)]
    pub draft: bool,
    /// 체크 요약. 아직 확인하지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PrChecks>,
    #[serde(default)]
    pub review: String,
    #[serde(default)]
    pub mergeable: String,
    /// 마지막으로 접은 이벤트 seq.
    #[serde(default)]
    pub seq: u64,
}

impl PrInfo {
    /// 이벤트 하나를 접는다. PR 이벤트가 아니거나 읽지 못하면 그대로다.
    /// 새로 연 PR은 앞 PR을 바꾸고, 상태는 같은 번호의 PR에만 붙는다(앞에 연 기록이 없으면 상태로 만든다).
    pub fn apply(cur: Option<PrInfo>, ev: &crate::event::Event) -> Option<PrInfo> {
        if let Some(o) = ev.body_as::<CardPrOpened>() {
            return Some(PrInfo {
                number: o.number,
                url: o.url,
                repo: o.repo,
                branch: o.branch,
                base: o.base,
                state: PrState::Open,
                draft: o.draft,
                checks: None,
                review: String::new(),
                mergeable: String::new(),
                seq: ev.seq,
            });
        }
        let Some(s) = ev.body_as::<CardPrStatus>() else {
            return cur;
        };
        let mut p = match cur {
            Some(p) if p.number == s.number => p,
            _ => PrInfo {
                number: s.number,
                url: String::new(),
                repo: String::new(),
                branch: String::new(),
                base: String::new(),
                state: s.state,
                draft: s.draft,
                checks: None,
                review: String::new(),
                mergeable: String::new(),
                seq: 0,
            },
        };
        if !s.url.is_empty() {
            p.url = s.url;
        }
        p.state = s.state;
        p.draft = s.draft;
        p.checks = Some(s.checks);
        p.review = s.review;
        p.mergeable = s.mergeable;
        p.seq = ev.seq;
        Some(p)
    }

    /// 이 상태가 마지막 상태 기록과 같은 요약인가(같으면 다시 남기지 않는다).
    pub fn same_status(&self, s: &CardPrStatus) -> bool {
        self.number == s.number
            && self.state == s.state
            && self.draft == s.draft
            && self.checks == Some(s.checks)
            && self.review == s.review
            && self.mergeable == s.mergeable
    }
}

/// `card.pr_open`·`card.pr_status` → `{path, pr, existing, changed, seqs}`.
/// `existing`: 이미 열려 있던 PR을 찾았다. `changed`: 상태 요약이 바뀌어 `card.pr_status`를 남겼다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPrResult {
    pub path: String,
    pub pr: PrInfo,
    #[serde(default)]
    pub existing: bool,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub seqs: Vec<u64>,
}

/// `msg.post` → `{kind, topic, seqs}`(`kind`는 남긴 이벤트 종류, `topic`은 남긴 주제).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MsgPostResult {
    pub kind: String,
    pub topic: String,
    pub seqs: Vec<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lenient_ints() {
        let p: EventsTailParams = serde_json::from_value(json!({"limit": "30"})).unwrap();
        assert_eq!(p.limit(), 30);
        let p: EventsTailParams = serde_json::from_value(json!({"limit": 30})).unwrap();
        assert_eq!(p.limit(), 30);
        let p: EventsTailParams = serde_json::from_value(json!({"limit": null})).unwrap();
        assert_eq!(p.limit(), 50);
        assert!(serde_json::from_value::<EventsTailParams>(json!({"limit": "abc"})).is_err());
        assert!(serde_json::from_value::<EventsTailParams>(json!({"limit": -1})).is_err());
    }

    #[test]
    fn no_params_takes_empty_object() {
        assert!(serde_json::from_value::<NoParams>(json!({})).is_ok());
        assert!(serde_json::from_value::<NoParams>(json!({"extra": 1})).is_ok());
        assert!(from_params::<NoParams>(&Value::Null).is_ok());
    }

    #[test]
    fn missing_field_message() {
        let e = from_params::<CardRefParams>(&json!({})).unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert_eq!(e.message, "params.card required");
        let e = from_params::<CardRefParams>(&json!({"card": 3})).unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert!(e.message.starts_with("params.card: "), "{}", e.message);
        let e = from_params::<CardRefParams>(&json!("x")).unwrap_err();
        assert!(e.message.starts_with("params: "), "{}", e.message);
        // 참·거짓은 엄격하다.
        assert!(from_params::<PermissionResolveParams>(&json!({"allow": "true"})).is_err());
        let p: PermissionResolveParams =
            from_params(&json!({"request_seq": "7", "allow": true})).unwrap();
        assert_eq!((p.request_seq, p.allow), (7, true));
    }

    #[test]
    fn type_errors_name_the_field() {
        let e = from_params::<PermissionResolveParams>(&json!({"request_seq": 7, "allow": "true"}))
            .unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert!(e.message.starts_with("params.allow: "), "{}", e.message);
        // 목록 안의 틀린 항목도 그 칸 이름으로 알린다(안쪽 칸이 빠진 것도).
        for bad in [json!(["app"]), json!([{"branch": "x"}])] {
            let e =
                from_params::<CardAddParams>(&json!({"project": "p", "title": "t", "repos": bad}))
                    .unwrap_err();
            assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
            assert!(e.message.starts_with("params.repos: "), "{}", e.message);
        }
        let e = from_params::<EventsTailParams>(&json!({"limit": "abc"})).unwrap_err();
        assert!(e.message.starts_with("params.limit: "), "{}", e.message);
    }

    #[test]
    fn resolve_needs_allow() {
        // 빠진 allow를 거절로 읽지 않는다.
        let e = from_params::<PermissionResolveParams>(&json!({"request_seq": 7})).unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert_eq!(e.message, "params.allow required");
        for bad in [json!("true"), json!(1), json!(null)] {
            let e =
                from_params::<PermissionResolveParams>(&json!({"request_seq": 7, "allow": bad}))
                    .unwrap_err();
            assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        }
        let p: PermissionResolveParams =
            from_params(&json!({"request_seq": 7, "allow": false})).unwrap();
        assert!(!p.allow);
        let spec = PermissionResolveParams::FIELDS;
        assert!(spec.iter().any(|f| f.name == "allow" && f.required));
    }

    #[test]
    fn append_needs_topic() {
        // 예전엔 빈 주제로 쓰기까지 가서 -32603이 났다.
        let e = from_params::<EventsAppendParams>(&json!({"kind": "card.note"})).unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert_eq!(e.message, "params.topic required");
        let p: EventsAppendParams = from_params(&json!({"topic": "card/x"})).unwrap();
        assert_eq!(p.topic, "card/x");
        assert!(EventsAppendParams::FIELDS
            .iter()
            .any(|f| f.name == "topic" && f.required));
    }

    #[test]
    fn required_lenient_int() {
        // 없으면 0으로 채우지 않는다(예전엔 seq 0을 찾다 refused).
        let e = from_params::<PermissionResolveParams>(&json!({"allow": true})).unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        assert_eq!(e.message, "params.request_seq required");
        let e =
            from_params::<PermissionResolveParams>(&json!({"request_seq": null, "allow": true}))
                .unwrap_err();
        assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        for bad in [json!("x"), json!(-1), json!(true)] {
            let e =
                from_params::<PermissionResolveParams>(&json!({"request_seq": bad, "allow": true}))
                    .unwrap_err();
            assert_eq!(e.code, super::super::error::codes::INVALID_PARAMS);
        }
        let p: PermissionResolveParams =
            from_params(&json!({"request_seq": 7, "allow": false})).unwrap();
        assert_eq!(p.request_seq, 7);
        let spec = PermissionResolveParams::FIELDS;
        assert!(spec.iter().any(|f| f.name == "request_seq" && f.required));
    }

    #[test]
    fn optional_fields_are_not_serialized_when_absent() {
        let p = CardAdvanceParams {
            card: "c".into(),
            ..Default::default()
        };
        assert_eq!(serde_json::to_value(&p).unwrap(), json!({"card": "c"}));
    }

    fn ev<B: crate::proto::EventBody>(seq: u64, b: &B) -> crate::event::Event {
        crate::event::Event {
            seq,
            ts: 0,
            topic: "project/p/card/c".into(),
            kind: B::KIND.into(),
            body: serde_json::to_value(b).unwrap(),
        }
    }

    #[test]
    fn pr_info_folds_opened_then_status() {
        let opened = CardPrOpened {
            number: 7,
            url: "https://example.com/o/r/pull/7".into(),
            branch: "jc/c".into(),
            base: "main".into(),
            repo: "app".into(),
            draft: true,
        };
        let p = PrInfo::apply(None, &ev(3, &opened)).unwrap();
        assert_eq!(
            (p.number, p.state, p.checks, p.seq),
            (7, PrState::Open, None, 3)
        );
        let st = CardPrStatus {
            number: 7,
            url: String::new(),
            state: PrState::Open,
            draft: false,
            checks: PrChecks {
                passing: 2,
                failing: 0,
                pending: 1,
            },
            review: "APPROVED".into(),
            mergeable: "MERGEABLE".into(),
        };
        let p = PrInfo::apply(Some(p), &ev(5, &st)).unwrap();
        assert_eq!(
            p.url, "https://example.com/o/r/pull/7",
            "빈 url은 덮지 않는다"
        );
        assert_eq!(p.branch, "jc/c");
        assert!(!p.draft);
        assert_eq!(p.checks.unwrap().pending, 1);
        assert!(p.same_status(&st));
        let merged = CardPrStatus {
            state: PrState::Merged,
            ..st.clone()
        };
        assert!(!p.same_status(&merged));
        let p = PrInfo::apply(Some(p), &ev(6, &merged)).unwrap();
        assert_eq!((p.state, p.seq), (PrState::Merged, 6));
        // 다른 번호의 상태는 새 PR로 본다(연 기록이 없어도 보인다).
        let other = CardPrStatus { number: 9, ..st };
        let q = PrInfo::apply(Some(p.clone()), &ev(8, &other)).unwrap();
        assert_eq!((q.number, q.branch.as_str()), (9, ""));
        // PR 이벤트가 아니면 그대로.
        let note = crate::event::Event {
            seq: 10,
            ts: 0,
            topic: "t".into(),
            kind: "card.note".into(),
            body: json!({}),
        };
        assert_eq!(PrInfo::apply(Some(p.clone()), &note), Some(p));
        assert_eq!(PrInfo::apply(None, &note), None);
    }

    #[test]
    fn pr_open_params() {
        let p: CardPrOpenParams = from_params(&json!({"card": "c", "draft": true})).unwrap();
        assert_eq!(p.draft, Some(true));
        assert!(from_params::<CardPrOpenParams>(&json!({"card": "c", "draft": "yes"})).is_err());
        let e = from_params::<CardPrOpenParams>(&json!({})).unwrap_err();
        assert!(e.message.contains("params.card required"), "{}", e.message);
    }
}
