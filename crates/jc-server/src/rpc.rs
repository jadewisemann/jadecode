//! JSON-RPC 2.0 요청/응답 형태.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Error {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

pub mod error_codes {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    /// 서버가 거절함(정책·상태). `data.reason`에 이유.
    pub const REFUSED: i64 = 4000;
    /// 이 연결의 범위로는 부를 수 없는 메서드.
    pub const FORBIDDEN: i64 = 4003;
}

/// 연결이 가진 권한 범위. 위 단계는 아래 단계를 모두 포함한다.
///
/// - `Read`: 보기만(목록, 이력, 구독).
/// - `Act`: 사람이 하는 일(말 걸기, 승인, 카드 옮기기, 수집함 처리).
/// - `Admin`: 서버 머신을 건드리는 일(커넥터, 프로젝트 레포 경로, 이벤트 직접 쓰기, 정책).
///   Unix 소켓(0600, 같은 사용자)만 갖는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// 짝짓기 전 원격 연결: 인사와 코드 교환만.
    Pair,
    Read,
    Act,
    Admin,
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Scope::Pair => "pair",
            Scope::Read => "read",
            Scope::Act => "act",
            Scope::Admin => "admin",
        }
    }
}

impl Error {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
    pub fn refused(message: impl Into<String>, reason: &str) -> Self {
        Self {
            code: error_codes::REFUSED,
            message: message.into(),
            data: Some(json!({ "reason": reason })),
        }
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(error_codes::INVALID_PARAMS, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(error_codes::INTERNAL, message)
    }
}

pub fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
}

pub fn err(id: &Value, e: Error) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":e}).to_string()
}

pub fn notify(method: &str, params: Value) -> String {
    json!({"jsonrpc":"2.0","method":method,"params":params}).to_string()
}

/// 지원 메서드 이름(자기 서술·계약 테스트용).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    ServerInfo,
    ServerHello,
    ServerStats,
    EventsAppend,
    EventsSubscribe,
    EventsUnsubscribe,
    EventsHead,
    EventsTail,
    CardsList,
    CardGet,
    CardSetStatus,
    CardAdvance,
    CardAppendEvent,
    CardAdd,
    CardDiff,
    ProjectAdd,
    ProjectsList,
    InstancesList,
    InstanceStart,
    InstanceSend,
    InstanceStop,
    PermissionRequest,
    PermissionResolve,
    BotsList,
    AgentsList,
    PolicyGet,
    EventsGet,
    InboxList,
    InboxAnswer,
    InboxDismiss,
    SyncState,
    SyncChanges,
    PairingCreate,
    PairingExchange,
    DevicesList,
    DevicesRename,
    DevicesRevoke,
    PreviewList,
    PreviewRegister,
    PreviewRemove,
    PreviewOpen,
    /// 기능 깃발 읽기(모두)·바꾸기(관리자).
    FeaturesGet,
    FeaturesSet,
    /// 수집함·커넥터(외부 사이클) 메서드. 이름을 그대로 들고 있다.
    Ext(&'static str),
}

/// 외부 사이클 메서드 이름.
pub const EXT_METHODS: &[&str] = &[
    "intake.add",
    "intake.list",
    "intake.get",
    "intake.triage",
    "intake.close",
    "intake.reply",
    "intake.sync_github",
    "connectors.list",
    "connectors.presets",
    "connectors.save",
    "connectors.remove",
    "connectors.sync",
    "connectors.test",
    // Cursor Projects 풍 기능(깃발이 꺼져 있으면 `feature_off`로 거절한다).
    "context.list",
    "context.get",
    "context.put",
    "cards.links",
    "card.split",
    "cards.meta",
    "card.set_owner",
    "card.set_pr",
    "card.pr_refresh",
    "automations.list",
    "automations.save",
    "automations.remove",
    "automations.run",
    "mail.send",
    "mail.list",
    "mail.stop",
    "mail.archive",
    // 다른 ADE에서 온 기능(깃발이 꺼져 있으면 `feature_off`로 거절한다).
    "card.notes_send",
    "git.status",
    "git.draft",
    "git.commit",
    "git.push",
    "git.pr",
    "ci.check",
    "ci.status",
    "checkpoints.list",
    "checkpoints.create",
    "checkpoints.restore",
    "bestof.start",
    "bestof.get",
    "bestof.pick",
    "bestof.cancel",
    "card.ops",
    "autoapprove.get",
    "autoapprove.set",
    "autoapprove.deny",
    "profiles.list",
    "profiles.save",
    "profiles.remove",
    "card.pause",
    "card.resume",
    "card.switch_agent",
    "scripts.get",
    "scripts.save",
    "scripts.setup",
    "run.start",
    "run.stop",
    "run.log",
    "worktrees.list",
    "worktrees.clean",
    "worktrees.auto",
    "files.list",
    "files.read",
    "attach.put",
    "memory.list",
    "memory.get",
    "memory.put",
    "card.raw",
    "usage.get",
    "issues.list",
    "issues.start",
];

impl Method {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "server.info" => Method::ServerInfo,
            "server.hello" => Method::ServerHello,
            "server.stats" => Method::ServerStats,
            "events.append" => Method::EventsAppend,
            "events.subscribe" => Method::EventsSubscribe,
            "events.unsubscribe" => Method::EventsUnsubscribe,
            "events.head" => Method::EventsHead,
            "events.tail" => Method::EventsTail,
            "cards.list" => Method::CardsList,
            "card.get" => Method::CardGet,
            "card.set_status" => Method::CardSetStatus,
            "card.advance" => Method::CardAdvance,
            "card.append_event" => Method::CardAppendEvent,
            "card.add" => Method::CardAdd,
            "card.diff" => Method::CardDiff,
            "project.add" => Method::ProjectAdd,
            "projects.list" => Method::ProjectsList,
            "instances.list" => Method::InstancesList,
            "instance.start" => Method::InstanceStart,
            "instance.send" => Method::InstanceSend,
            "instance.stop" => Method::InstanceStop,
            "permission.request" => Method::PermissionRequest,
            "permission.resolve" => Method::PermissionResolve,
            "bots.list" => Method::BotsList,
            "agents.list" => Method::AgentsList,
            "policy.get" => Method::PolicyGet,
            "events.get" => Method::EventsGet,
            "inbox.list" => Method::InboxList,
            "inbox.answer" => Method::InboxAnswer,
            "inbox.dismiss" => Method::InboxDismiss,
            "sync.state" => Method::SyncState,
            "sync.changes" => Method::SyncChanges,
            "pairing.create" => Method::PairingCreate,
            "pairing.exchange" => Method::PairingExchange,
            "devices.list" => Method::DevicesList,
            "devices.rename" => Method::DevicesRename,
            "devices.revoke" => Method::DevicesRevoke,
            "preview.list" => Method::PreviewList,
            "preview.register" => Method::PreviewRegister,
            "preview.remove" => Method::PreviewRemove,
            "preview.open" => Method::PreviewOpen,
            "features.get" => Method::FeaturesGet,
            "features.set" => Method::FeaturesSet,
            other => Method::Ext(EXT_METHODS.iter().find(|m| **m == other)?),
        })
    }

    /// 이 메서드를 부르는 데 필요한 범위.
    pub fn scope(&self) -> Scope {
        match self {
            Method::ServerHello | Method::PairingExchange => Scope::Pair,
            Method::ServerInfo
            | Method::EventsSubscribe
            | Method::EventsUnsubscribe
            | Method::EventsHead
            | Method::EventsTail
            | Method::CardsList
            | Method::CardGet
            | Method::CardDiff
            | Method::ProjectsList
            | Method::InstancesList
            | Method::BotsList
            | Method::AgentsList
            | Method::EventsGet
            | Method::InboxList
            | Method::SyncState
            | Method::SyncChanges
            | Method::PreviewList
            | Method::FeaturesGet => Scope::Read,
            Method::CardSetStatus
            | Method::CardAdvance
            | Method::CardAdd
            | Method::InstanceStart
            | Method::InstanceSend
            | Method::InstanceStop
            | Method::PermissionResolve
            | Method::InboxAnswer
            | Method::InboxDismiss
            | Method::PreviewRegister
            | Method::PreviewRemove
            | Method::PreviewOpen => Scope::Act,
            Method::ServerStats
            | Method::EventsAppend
            | Method::CardAppendEvent
            | Method::ProjectAdd
            | Method::PermissionRequest
            | Method::PolicyGet
            | Method::PairingCreate
            | Method::DevicesList
            | Method::DevicesRename
            | Method::DevicesRevoke
            | Method::FeaturesSet => Scope::Admin,
            Method::Ext(name) => {
                match *name {
                    "intake.list" | "intake.get" => Scope::Read,
                    "context.list" | "context.get" | "cards.links" => Scope::Read,
                    "context.put" | "card.split" => Scope::Act,
                    "cards.meta" | "automations.list" | "mail.list" => Scope::Read,
                    "card.set_owner" | "card.set_pr" | "card.pr_refresh" => Scope::Act,
                    "automations.save" | "automations.remove" | "automations.run" => Scope::Act,
                    "mail.stop" | "mail.archive" => Scope::Act,
                    "git.status" | "ci.status" | "checkpoints.list" | "bestof.get" => Scope::Read,
                    "card.notes_send"
                    | "git.draft"
                    | "git.commit"
                    | "git.push"
                    | "git.pr"
                    | "ci.check"
                    | "checkpoints.create"
                    | "checkpoints.restore"
                    | "bestof.start"
                    | "bestof.pick"
                    | "bestof.cancel" => Scope::Act,
                    "card.ops" | "autoapprove.get" | "profiles.list" | "scripts.get"
                    | "run.log" => Scope::Read,
                    "card.pause" | "card.resume" | "card.switch_agent" | "scripts.setup"
                    | "run.start" | "run.stop" => Scope::Act,
                    // 자동 승인(사람에게 묻지 않기)·막을 목록·프로필(인자·환경)·스크립트는 서버
                    // 머신에서 무엇이 돌지를 정한다.
                    "autoapprove.set" | "autoapprove.deny" | "profiles.save"
                    | "profiles.remove" | "scripts.save" => Scope::Admin,
                    "worktrees.list" | "files.list" | "files.read" | "memory.list"
                    | "memory.get" => Scope::Read,
                    // `worktrees.clean`의 `force`(커밋하지 않은 변경도 지우기)는 처리하는 곳에서
                    // 관리자만 받는다.
                    "worktrees.clean" | "attach.put" | "memory.put" => Scope::Act,
                    "card.raw" | "usage.get" => Scope::Read,
                    // 이슈 목록은 `gh`를 돌리고(커넥터 프로세스는 관리자 연결일 때만 띄운다), 시작은
                    // 카드를 만든다.
                    "issues.list" | "issues.start" => Scope::Act,
                    // 자동 정리 날수는 서버 머신에서 무엇이 지워질지를 정한다.
                    "worktrees.auto" => Scope::Admin,
                    // 오케스트레이터끼리 메시지는 봇(관리자 소켓의 MCP)만 보낸다.
                    "mail.send" => Scope::Admin,
                    "intake.add" | "intake.triage" | "intake.close" | "intake.reply" => Scope::Act,
                    // 커넥터(`custom`은 임의 명령을 돌린다)와 GitHub 동기화.
                    _ => Scope::Admin,
                }
            }
        }
    }

    pub fn names() -> Vec<&'static str> {
        let mut v: Vec<&'static str> = vec![
            "server.info",
            "server.hello",
            "server.stats",
            "events.append",
            "events.subscribe",
            "events.unsubscribe",
            "events.head",
            "events.tail",
            "cards.list",
            "card.get",
            "card.set_status",
            "card.advance",
            "card.append_event",
            "card.add",
            "card.diff",
            "project.add",
            "projects.list",
            "instances.list",
            "instance.start",
            "instance.send",
            "instance.stop",
            "permission.request",
            "permission.resolve",
            "bots.list",
            "agents.list",
            "policy.get",
            "events.get",
            "inbox.list",
            "inbox.answer",
            "inbox.dismiss",
            "sync.state",
            "sync.changes",
            "pairing.create",
            "pairing.exchange",
            "devices.list",
            "devices.rename",
            "devices.revoke",
            "preview.list",
            "preview.register",
            "preview.remove",
            "preview.open",
            "features.get",
            "features.set",
        ];
        v.extend_from_slice(EXT_METHODS);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse() {
        for n in &Method::names() {
            assert!(Method::parse(n).is_some(), "{n}");
        }
        assert!(Method::parse("nope").is_none());
    }

    #[test]
    fn scopes() {
        let sc = |n: &str| Method::parse(n).unwrap().scope();
        assert_eq!(sc("cards.list"), Scope::Read);
        assert_eq!(sc("permission.resolve"), Scope::Act);
        assert_eq!(sc("connectors.save"), Scope::Admin);
        assert_eq!(sc("connectors.list"), Scope::Admin);
        assert_eq!(sc("events.append"), Scope::Admin);
        assert_eq!(sc("project.add"), Scope::Admin);
        assert_eq!(sc("intake.reply"), Scope::Act);
        assert_eq!(sc("preview.open"), Scope::Act);
        assert_eq!(sc("preview.list"), Scope::Read);
        assert_eq!(sc("features.get"), Scope::Read);
        assert_eq!(sc("features.set"), Scope::Admin);
        assert_eq!(sc("context.list"), Scope::Read);
        assert_eq!(sc("context.put"), Scope::Act);
        assert_eq!(sc("cards.links"), Scope::Read);
        assert_eq!(sc("card.split"), Scope::Act);
        assert_eq!(sc("cards.meta"), Scope::Read);
        assert_eq!(sc("card.set_owner"), Scope::Act);
        assert_eq!(sc("card.set_pr"), Scope::Act);
        assert_eq!(sc("automations.list"), Scope::Read);
        assert_eq!(sc("automations.run"), Scope::Act);
        assert_eq!(sc("mail.list"), Scope::Read);
        assert_eq!(sc("mail.stop"), Scope::Act);
        assert_eq!(sc("mail.send"), Scope::Admin);
        assert_eq!(sc("git.status"), Scope::Read);
        assert_eq!(sc("git.push"), Scope::Act);
        assert_eq!(sc("checkpoints.restore"), Scope::Act);
        assert_eq!(sc("bestof.get"), Scope::Read);
        assert_eq!(sc("card.notes_send"), Scope::Act);
        assert_eq!(sc("card.ops"), Scope::Read);
        assert_eq!(sc("run.log"), Scope::Read);
        assert_eq!(sc("card.pause"), Scope::Act);
        assert_eq!(sc("card.switch_agent"), Scope::Act);
        assert_eq!(sc("run.start"), Scope::Act);
        assert_eq!(sc("autoapprove.set"), Scope::Admin);
        assert_eq!(sc("autoapprove.deny"), Scope::Admin);
        assert_eq!(sc("profiles.save"), Scope::Admin);
        assert_eq!(sc("scripts.save"), Scope::Admin);
        assert_eq!(sc("files.list"), Scope::Read);
        assert_eq!(sc("files.read"), Scope::Read);
        assert_eq!(sc("worktrees.list"), Scope::Read);
        assert_eq!(sc("worktrees.clean"), Scope::Act);
        assert_eq!(sc("worktrees.auto"), Scope::Admin);
        assert_eq!(sc("attach.put"), Scope::Act);
        assert_eq!(sc("memory.list"), Scope::Read);
        assert_eq!(sc("memory.put"), Scope::Act);
        assert_eq!(sc("card.raw"), Scope::Read);
        assert_eq!(sc("usage.get"), Scope::Read);
        assert_eq!(sc("issues.list"), Scope::Act);
        assert_eq!(sc("issues.start"), Scope::Act);
        assert!(Scope::Admin > Scope::Act && Scope::Act > Scope::Read);
    }
}
