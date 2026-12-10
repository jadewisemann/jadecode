//! 종류마다 정해진 본문 모양.
//!
//! - 칸 순서는 지금 생산자의 `json!` 글자 순서와 같다(순서를 지키는 모드에서도 같은 줄이 나온다).
//! - 어떤 생산자가 빼먹는 칸은 `Option` + 없으면 쓰지 않음. `null`로 쓰는 칸은 그냥 `Option`.
//! - 새로 더한 칸(`InstanceStarted.project`, `CardPermissionResolved.to`, `ProjectCreated.repo_path`)은
//!   없으면 쓰지 않으므로 예전 줄과 바이트가 같다.
//! - 일지에 쓸 때는 `NewEvent::typed`가 `serde_json::to_value`를 거친다. 그래서 줄의 키 순서는
//!   예전처럼 `serde_json::Map`이 정한다(기본은 이름순, `preserve_order`면 넣은 순서).

use super::kind as k;
use super::status::CardStatus;
use crate::event::{Event, NewEvent};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// 정해진 모양의 본문. `KIND`가 그 종류 이름이다.
pub trait EventBody: Serialize + DeserializeOwned {
    const KIND: &'static str;
}

/// `EventBody` 구현을 줄줄이 적는다.
macro_rules! event_body {
    ($($T:ident => $K:expr),* $(,)?) => {
        $( impl EventBody for $T { const KIND: &'static str = $K; } )*
    };
}
pub(crate) use event_body;

/// "칸 없음"과 "null"을 가르는 읽기(`Option<Option<T>>`). 없으면 `None`, null이면 `Some(None)`.
pub mod nullable {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

pub mod card;
pub mod instance;
pub mod intake;
pub mod msg;
pub mod permission;
pub mod project;
pub mod security;

pub use card::*;
pub use instance::*;
pub use intake::*;
pub use msg::*;
pub use permission::*;
pub use project::*;
pub use security::*;

macro_rules! bodies {
    ($($V:ident),* $(,)?) => {
        /// 정해진 모양으로 읽은 본문.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Body { $($V($V)),* }

        impl Body {
            pub fn kind(&self) -> &'static str {
                match self { $(Body::$V(_) => <$V as EventBody>::KIND),* }
            }

            /// 다시 JSON으로(일지에 쓰는 모양).
            pub fn to_value(&self) -> Value {
                match self { $(Body::$V(b) => serde_json::to_value(b).expect("body serializes")),* }
            }
        }

        /// 종류와 본문을 읽는다. 모양이 정해진 종류가 아니면 `Unknown`, 모양이 어긋나면 `Malformed`.
        /// 절대 패닉하지 않는다.
        pub fn decode(kind: &str, body: &Value) -> Decoded {
            $(
                if kind == <$V as EventBody>::KIND {
                    return match <$V as serde::Deserialize>::deserialize(body) {
                        Ok(b) => Decoded::Typed(Body::$V(b)),
                        Err(e) => Decoded::Malformed {
                            kind: kind.to_string(),
                            body: body.clone(),
                            error: e.to_string(),
                        },
                    };
                }
            )*
            Decoded::Unknown { kind: kind.to_string(), body: body.clone() }
        }

        /// 모양이 정해진 종류 전부.
        pub const TYPED_KINDS: &[&str] = &[$(<$V as EventBody>::KIND),*];
    };
}

bodies! {
    CardCreated,
    CardAdded,
    CardStatusChanged,
    CardStageChanged,
    CardExitChecked,
    CardApproved,
    CardBlockedOnPermission,
    CardPermissionResolved,
    CardFromIntake,
    CardReconciled,
    CardFileInvalid,
    CardFileChanged,
    CardStateChangeRejected,
    CardPrOpened,
    CardPrStatus,
    CardWorktreeSetup,
    CardWorktreeRemoved,
    CardWorktreePreserved,
    InstanceStarted,
    InstanceBriefed,
    InstanceFailed,
    InstanceExited,
    InstanceRestarted,
    InstanceInit,
    InstanceMcpMissing,
    InstanceOutput,
    InstanceToolUse,
    InstanceTurnEnd,
    InstanceTurnError,
    InstanceWakeDigest,
    InstanceFileWritten,
    IntakeReceived,
    IntakeTriaged,
    IntakeClosed,
    MsgReport,
    MsgReportDone,
    MsgAsk,
    MsgPropose,
    MsgError,
    MsgEscalation,
    MsgAck,
    MsgReply,
    MsgInstruction,
    MsgHuman,
    PermissionRequested,
    PermissionResolved,
    ProjectCreated,
    SecurityRefused,
    WorkspaceCreated,
}

/// 읽은 결과.
#[derive(Debug, Clone, PartialEq)]
pub enum Decoded {
    Typed(Body),
    /// 모양이 정해지지 않은 종류(자유 메모·시험 종류·모르는 종류).
    Unknown {
        kind: String,
        body: Value,
    },
    /// 정해진 모양과 어긋남(옛 도구가 쓴 줄 등).
    Malformed {
        kind: String,
        body: Value,
        error: String,
    },
}

impl Decoded {
    pub fn typed(&self) -> Option<&Body> {
        match self {
            Decoded::Typed(b) => Some(b),
            _ => None,
        }
    }
}

impl Body {
    /// 이 이벤트가 카드 상태 칸을 무엇으로 바꾸나(서버가 `task.md`에 쓰는 값과 같다).
    pub fn card_status_effect(&self) -> Option<CardStatus> {
        match self {
            Body::CardCreated(_) => Some(CardStatus::Idle),
            Body::CardStatusChanged(b) => CardStatus::parse(&b.to),
            Body::CardStageChanged(_) => Some(CardStatus::Idle),
            Body::CardBlockedOnPermission(_) => Some(CardStatus::WaitingHuman),
            Body::CardPermissionResolved(b) => Some(b.status()),
            Body::CardStateChangeRejected(b) => CardStatus::parse(&b.kept.status),
            _ => None,
        }
    }
}

impl NewEvent {
    /// 정해진 모양의 본문으로 새 이벤트를 만든다. 본문은 `serde_json::to_value`를 거친다.
    pub fn typed<B: EventBody>(topic: impl Into<String>, body: &B) -> Self {
        Self::new(
            topic,
            B::KIND,
            serde_json::to_value(body).expect("event body serializes"),
        )
    }
}

impl Event {
    /// 이 줄이 `B`의 종류면 그 모양으로 읽는다. 종류가 다르거나 모양이 어긋나면 `None`.
    pub fn body_as<B: EventBody>(&self) -> Option<B> {
        if self.kind != B::KIND {
            return None;
        }
        B::deserialize(&self.body).ok()
    }

    /// 종류에 맞춰 본문을 읽는다.
    pub fn decode(&self) -> Decoded {
        decode(&self.kind, &self.body)
    }
}

/// 등록부와 모양 목록이 어긋나지 않았는지(시험용).
#[doc(hidden)]
pub fn untyped_registered_kinds() -> Vec<&'static str> {
    k::ALL
        .iter()
        .map(|s| s.name)
        .filter(|n| !TYPED_KINDS.contains(n))
        .collect()
}
