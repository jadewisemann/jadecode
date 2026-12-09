//! 상태 값들. 일지·RPC에 문자열로 오가는 닫힌 목록.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 카드가 거치는 기본 단계(`card.add`에 경로가 없을 때).
pub const DEFAULT_PATH: &[&str] = &["refine", "implement", "verify", "pr", "report"];

/// `DEFAULT_PATH`를 `Vec<String>`으로.
pub fn default_path() -> Vec<String> {
    DEFAULT_PATH.iter().map(|s| s.to_string()).collect()
}

/// 이름 목록이 있는 문자열 열거형. `as_str`·`parse`·`ALL`을 만든다.
macro_rules! str_enum {
    ($(#[$m:meta])* pub enum $T:ident { $($(#[$vm:meta])* $V:ident = $s:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $T { $($(#[$vm])* $V),* }

        impl $T {
            pub const ALL: &'static [$T] = &[$($T::$V),*];

            pub fn as_str(&self) -> &'static str {
                match self { $($T::$V => $s),* }
            }

            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some($T::$V),)* _ => None }
            }
        }

        impl std::fmt::Display for $T {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $T {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $T {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                $T::parse(&s).ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        concat!("unknown ", stringify!($T), " {:?}"),
                        s
                    ))
                })
            }
        }
    };
}

str_enum! {
    /// 카드 상태 칸(`task.md` 앞머리 `status`). `card.set_status`가 받는 값.
    pub enum CardStatus {
        Idle = "idle",
        Working = "working",
        Blocked = "blocked",
        WaitingHuman = "waiting_human",
        Done = "done",
        Failed = "failed",
    }
}

str_enum! {
    /// 워커 보고 상태(`report` 도구의 `status`).
    pub enum ReportStatus {
        Done = "done",
        Progress = "progress",
        Blocked = "blocked",
    }
}

impl ReportStatus {
    /// 보고가 카드 상태 칸을 어떻게 바꾸나.
    pub fn card_status(&self) -> CardStatus {
        match self {
            ReportStatus::Done => CardStatus::WaitingHuman,
            ReportStatus::Blocked => CardStatus::Blocked,
            ReportStatus::Progress => CardStatus::Working,
        }
    }

    /// 보고를 남기는 이벤트 종류(완료는 따로 센다).
    pub fn kind(&self) -> &'static str {
        match self {
            ReportStatus::Done => super::kind::MSG_REPORT_DONE,
            _ => super::kind::MSG_REPORT,
        }
    }
}

str_enum! {
    /// 권한 결정(`permission.resolved`의 `decision`).
    pub enum Decision {
        Allow = "allow",
        Deny = "deny",
    }
}

impl Decision {
    pub fn from_allow(allow: bool) -> Self {
        if allow {
            Decision::Allow
        } else {
            Decision::Deny
        }
    }

    pub fn is_allow(&self) -> bool {
        *self == Decision::Allow
    }
}

str_enum! {
    /// 누가·무엇이 바꿨나(`source`). 서버 RPC, 오프라인 CLI, 사람, 정책, 시간 초과, 인스턴스, 서버 재시작.
    pub enum Source {
        Rpc = "rpc",
        Cli = "cli",
        Human = "human",
        Policy = "policy",
        Timeout = "timeout",
        Instance = "instance",
        Restart = "restart",
    }
}

str_enum! {
    /// 카드 워크트리를 지우지 않고 남긴 이유(`card.worktree_preserved`의 `reason`).
    pub enum KeepReason {
        /// 커밋하지 않은 변경이나 추적하지 않는 파일이 있다(공유 경로 링크는 빼고 센다).
        Dirty = "dirty",
        /// 브랜치의 커밋이 다른 브랜치·원격 어디에도 없다(푸시도 병합도 안 됨).
        Unpushed = "unpushed",
        /// 카드에 살아 있는 인스턴스가 있다.
        Running = "running",
        /// git으로 확인하지 못했다.
        Error = "error",
    }
}

str_enum! {
    /// 워크트리 정리를 부른 것: 카드가 끝남(`done`) 또는 사람·봇의 `card.worktree_cleanup`(`manual`).
    pub enum CleanupTrigger {
        Done = "done",
        Manual = "manual",
    }
}

str_enum! {
    /// 인스턴스 상태(`instances.list`의 `state`).
    pub enum InstanceState {
        Starting = "starting",
        Idle = "idle",
        Busy = "busy",
        Exited = "exited",
    }
}

str_enum! {
    /// PR 상태(`card.pr_status`의 `state`). gh가 주는 대문자 값은 `from_gh`로 읽는다.
    pub enum PrState {
        Open = "open",
        Merged = "merged",
        Closed = "closed",
    }
}

impl PrState {
    /// gh `state`(`OPEN`·`MERGED`·`CLOSED`). 모르는 값은 `None`.
    pub fn from_gh(s: &str) -> Option<Self> {
        PrState::parse(&s.trim().to_ascii_lowercase())
    }

    /// 아직 열려 있나(서버가 상태를 계속 확인한다).
    pub fn is_open(&self) -> bool {
        *self == PrState::Open
    }
}

/// 인스턴스 역할. `orchestrator`가 아니면 모두 워커로 읽는다(예전 규칙).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Role {
    #[default]
    Worker,
    Orchestrator,
}

impl Role {
    pub const ALL: &'static [Role] = &[Role::Worker, Role::Orchestrator];

    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Worker => "worker",
            Role::Orchestrator => "orchestrator",
        }
    }

    /// 모르는 값도 워커다(`Option`이 아니다: 서버가 이 모양으로 쓴다).
    pub fn parse(s: &str) -> Self {
        if s == "orchestrator" {
            Role::Orchestrator
        } else {
            Role::Worker
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Role {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Role::parse(&String::deserialize(d)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for s in CardStatus::ALL {
            assert_eq!(CardStatus::parse(s.as_str()), Some(*s));
            let v = serde_json::to_value(s).unwrap();
            assert_eq!(serde_json::from_value::<CardStatus>(v).unwrap(), *s);
        }
        assert_eq!(CardStatus::parse("nope"), None);
        assert!(serde_json::from_value::<CardStatus>(serde_json::json!("nope")).is_err());
        assert_eq!(Role::parse("x"), Role::Worker);
        assert_eq!(
            serde_json::from_value::<Role>(serde_json::json!("orchestrator")).unwrap(),
            Role::Orchestrator
        );
        assert_eq!(Decision::from_allow(true).as_str(), "allow");
        assert_eq!(PrState::from_gh("MERGED"), Some(PrState::Merged));
        assert_eq!(PrState::from_gh(" open "), Some(PrState::Open));
        assert_eq!(PrState::from_gh("DRAFT"), None);
        assert!(PrState::Open.is_open() && !PrState::Closed.is_open());
    }
}
