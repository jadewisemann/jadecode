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

/// 원격 접속(기계 하나의 원격 게이트웨이, 다른 기기)에서 한 일이면 그 기기.
/// 사람 일의 본문(`permission.resolved`, `card.approved`, `msg.human`, `card.added`,
/// `workspace.created`)에 `remote`로 붙는다(새로 더한 칸, 앱에서 한 일에는 없다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFrom {
    /// 기기 id(`jadecode remote devices`의 id).
    pub device: String,
    /// 기기 이름.
    pub name: String,
}

super::event_body! {
    SecurityRefused => k::SECURITY_REFUSED,
}
