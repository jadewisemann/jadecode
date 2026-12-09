//! RPC 메서드 표. 이름·인자 형·결과 형·성질(사람만, 기다림)을 한 곳에 둔다.
//!
//! 순서는 예전 `Method::names()`(핵심 26개 뒤에 수집함·커넥터 13개)와 같고 새 메서드는 끝에 붙인다
//! (`msg.post`, `card.pr_open`, `card.pr_status`, `card.worktree_cleanup`, `inbox.list`).
//! `server.info`가 이 순서로 메서드를 알려 준다.

use super::params::*;

/// 응답을 얼마나 기다리나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// 보통 한도(`JADECODE_RPC_TIMEOUT`, 기본 30초).
    Default,
    /// 바깥 서비스를 부른다(보통 한도의 10배).
    Long,
    /// 사람 답을 기다린다(권한 요청).
    Human,
    /// 단계 종료 조건 명령(`card.advance`)이나 새 워크트리의 셋업 명령(`instance.start`)을 돌리고 답한다.
    /// 명령마다 서버가 한도(`timeout_sec`)를 두므로 부르는 쪽은 끝없이 기다린다
    /// (보통 한도로 끊으면 서버는 일을 마쳤는데 부른 쪽은 실패로 안다).
    Gate,
}

impl Wait {
    /// 사람 대기 한도(초): 권한 처리 상한 25분 + 여유 1분. CLI 무응답 중단(1800초)보다 짧다.
    pub const HUMAN_SECS: u64 = 1560;
}

/// 메서드 하나의 성질.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodSpec {
    pub name: &'static str,
    /// 사람만 부를 수 있다(에이전트 연결은 거절).
    pub human_only: bool,
    pub wait: Wait,
}

/// 메서드 표. 줄마다 `(변형, "이름", 인자 형, 결과 형; human=참거짓, wait=기다림)`.
/// 바깥에는 `for_each_method!`로 네 칸만 보인다.
#[doc(hidden)]
#[macro_export]
macro_rules! __jc_method_table {
    ([$($cb:tt)+] $mode:tt) => {
        $($cb)+! { $mode
            (ServerInfo, "server.info", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (ServerStats, "server.stats", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (EventsAppend, "events.append", $crate::proto::params::EventsAppendParams, $crate::proto::params::EventsAppendResult; human = false, wait = Default),
            (EventsSubscribe, "events.subscribe", $crate::proto::params::EventsSubscribeParams, $crate::proto::params::EventsSubscribeResult; human = false, wait = Default),
            (EventsHead, "events.head", $crate::proto::params::NoParams, $crate::proto::params::EventsHeadResult; human = false, wait = Default),
            (EventsTail, "events.tail", $crate::proto::params::EventsTailParams, $crate::proto::params::EventsPage; human = false, wait = Default),
            (CardsList, "cards.list", $crate::proto::params::CardsListParams, $crate::proto::params::CardsListResult; human = false, wait = Default),
            (CardGet, "card.get", $crate::proto::params::CardRefParams, $crate::__serde_json::Value; human = false, wait = Default),
            (CardSetStatus, "card.set_status", $crate::proto::params::CardSetStatusParams, $crate::proto::params::CardSetStatusResult; human = false, wait = Default),
            (CardAdvance, "card.advance", $crate::proto::params::CardAdvanceParams, $crate::proto::params::CardStageResult; human = false, wait = Gate),
            (CardApprove, "card.approve", $crate::proto::params::CardApproveParams, $crate::proto::params::CardStageResult; human = true, wait = Default),
            (CardExitStatus, "card.exit_status", $crate::proto::params::CardRefParams, $crate::proto::params::CardExitStatusResult; human = false, wait = Default),
            (CardAppendEvent, "card.append_event", $crate::proto::params::CardAppendEventParams, $crate::proto::params::CardAppendEventResult; human = false, wait = Default),
            (CardAdd, "card.add", $crate::proto::params::CardAddParams, $crate::proto::params::CardAddResult; human = false, wait = Default),
            (ProjectAdd, "project.add", $crate::proto::params::ProjectAddParams, $crate::proto::params::ProjectAddResult; human = false, wait = Default),
            (ProjectsList, "projects.list", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (InstancesList, "instances.list", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (InstanceStart, "instance.start", $crate::proto::params::InstanceStartParams, $crate::__serde_json::Value; human = false, wait = Gate),
            (InstanceSend, "instance.send", $crate::proto::params::InstanceSendParams, $crate::proto::params::InstanceSendResult; human = false, wait = Default),
            (InstanceStop, "instance.stop", $crate::proto::params::InstanceStopParams, $crate::proto::params::InstanceStopResult; human = false, wait = Default),
            (PermissionRequest, "permission.request", $crate::proto::params::PermissionRequestParams, $crate::__serde_json::Value; human = false, wait = Human),
            (PermissionResolve, "permission.resolve", $crate::proto::params::PermissionResolveParams, $crate::proto::params::PermissionResolveResult; human = true, wait = Default),
            (PermissionsPending, "permissions.pending", $crate::proto::params::NoParams, $crate::proto::params::EventsPage; human = false, wait = Default),
            (BotsList, "bots.list", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (AgentsList, "agents.list", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (PolicyGet, "policy.get", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (IntakeAdd, "intake.add", $crate::proto::params::IntakeAddParams, $crate::__serde_json::Value; human = false, wait = Default),
            (IntakeList, "intake.list", $crate::proto::params::IntakeListParams, $crate::__serde_json::Value; human = false, wait = Default),
            (IntakeGet, "intake.get", $crate::proto::params::IntakeIdParams, $crate::__serde_json::Value; human = false, wait = Default),
            (IntakeTriage, "intake.triage", $crate::proto::params::IntakeTriageParams, $crate::__serde_json::Value; human = false, wait = Default),
            (IntakeClose, "intake.close", $crate::proto::params::IntakeCloseParams, $crate::proto::params::IntakeCloseResult; human = false, wait = Default),
            (IntakeReply, "intake.reply", $crate::proto::params::IntakeReplyParams, $crate::proto::params::IntakeReplyResult; human = true, wait = Default),
            (IntakeSyncGithub, "intake.sync_github", $crate::proto::params::IntakeSyncGithubParams, $crate::__serde_json::Value; human = false, wait = Long),
            (ConnectorsList, "connectors.list", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (ConnectorsPresets, "connectors.presets", $crate::proto::params::NoParams, $crate::__serde_json::Value; human = false, wait = Default),
            (ConnectorsSave, "connectors.save", $crate::proto::params::ConnectorsSaveParams, $crate::__serde_json::Value; human = true, wait = Default),
            (ConnectorsRemove, "connectors.remove", $crate::proto::params::ConnectorNameParams, $crate::__serde_json::Value; human = true, wait = Default),
            (ConnectorsSync, "connectors.sync", $crate::proto::params::ConnectorsSyncParams, $crate::__serde_json::Value; human = false, wait = Long),
            (ConnectorsTest, "connectors.test", $crate::proto::params::ConnectorNameParams, $crate::__serde_json::Value; human = false, wait = Long),
            (MsgPost, "msg.post", $crate::proto::params::MsgPostParams, $crate::proto::params::MsgPostResult; human = false, wait = Default),
            // 에이전트도 부를 수 있다(일을 끝낸 워커). 워커는 자기 카드만, 오케스트레이터는 자기 프로젝트 카드만, 늘 초안으로 연다.
            (CardPrOpen, "card.pr_open", $crate::proto::params::CardPrOpenParams, $crate::proto::params::CardPrResult; human = false, wait = Long),
            (CardPrStatus, "card.pr_status", $crate::proto::params::CardRefParams, $crate::proto::params::CardPrResult; human = false, wait = Long),
            (CardWorktreeCleanup, "card.worktree_cleanup", $crate::proto::params::CardWorktreeCleanupParams, $crate::proto::params::CardWorktreeCleanupResult; human = false, wait = Default),
            // 사람을 기다리는 일 목록(권한·질문·단계 승인). 원격 접속 게이트웨이가 부른다.
            (InboxList, "inbox.list", $crate::proto::params::NoParams, $crate::proto::params::InboxListResult; human = false, wait = Default),
        }
    };
}

/// 표의 줄을 부르는 쪽 매크로에 `(변형, "이름", 인자 형, 결과 형)` 묶음으로 넘긴다.
///
/// ```ignore
/// macro_rules! dispatch { ($( ($v:ident, $n:literal, $p:ty, $r:ty) ),* $(,)?) => { ... } }
/// jc_core::for_each_method!(dispatch);
/// ```
#[macro_export]
macro_rules! for_each_method {
    ($cb:ident) => {
        $crate::__jc_method_table! { [$crate::__jc_forward][$cb] }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __jc_forward {
    ([$cb:ident] $( ($v:ident, $n:literal, $p:ty, $r:ty; human = $h:literal, wait = $w:ident) ),* $(,)?) => {
        $cb! { $( ($v, $n, $p, $r) ),* }
    };
}

macro_rules! define_methods {
    ([] $( ($v:ident, $n:literal, $p:ty, $r:ty; human = $h:literal, wait = $w:ident) ),* $(,)?) => {
        /// RPC 메서드. 변형 이름은 예전 `rpc::Method`와 같다(수집함·커넥터도 이제 변형이다).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Method { $($v),* }

        impl Method {
            /// 표 순서 그대로.
            pub const ALL: &'static [Method] = &[$(Method::$v),*];

            pub fn name(&self) -> &'static str {
                match self { $(Method::$v => $n),* }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s { $($n => Some(Method::$v),)* _ => None }
            }

            pub fn spec(&self) -> &'static MethodSpec {
                match self {
                    $(Method::$v => &MethodSpec { name: $n, human_only: $h, wait: Wait::$w }),*
                }
            }

            /// 인자 칸 설명.
            pub fn params_spec(&self) -> &'static [ParamSpec] {
                match self { $(Method::$v => <$p as ParamFields>::FIELDS),* }
            }
        }

        /// 메서드마다 하나씩 있는 표지 형. `Rpc`로 인자·결과 형을 알려 준다.
        pub mod m {
            $(
                #[doc = concat!("`", $n, "`")]
                #[derive(Debug, Clone, Copy)]
                pub struct $v;
                impl super::Rpc for $v {
                    const METHOD: super::Method = super::Method::$v;
                    type Params = $p;
                    type Result = $r;
                }
            )*
        }
    };
}

crate::__jc_method_table!([define_methods] []);

/// 이름으로 성질을 찾는다.
pub fn spec(name: &str) -> Option<&'static MethodSpec> {
    Method::parse(name).map(|m| m.spec())
}

/// 사람만 부를 수 있는 메서드 이름(표 순서).
pub fn human_only() -> Vec<&'static str> {
    Method::ALL
        .iter()
        .filter(|m| m.spec().human_only)
        .map(|m| m.name())
        .collect()
}

/// 구독 알림 이름. `events.subscribe` 뒤 서버가 이 이름으로 이벤트를 밀어 준다.
/// 부를 수 있는 메서드가 아니라서 표(`names()`)에는 없다.
pub const EVENTS_EVENT: &str = "events.event";

/// 모든 이름(표 순서).
pub fn names() -> Vec<&'static str> {
    Method::ALL.iter().map(|m| m.name()).collect()
}
