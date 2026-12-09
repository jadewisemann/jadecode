//! `card.*` 본문.

use super::EventBody;
use crate::proto::kind as k;
use crate::proto::status::{CardStatus, PrState, Source};
use crate::taskmd::RepoRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 단계·상태 한 쌍.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageStatus {
    pub stage: String,
    pub status: String,
}

/// `card.created` — 카드를 만들었다(카드 주제).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardCreated {
    pub id: String,
    pub title: String,
    pub project: String,
    pub path: Vec<String>,
    pub repos: Vec<RepoRef>,
    pub depends_on: Vec<String>,
    pub parent: Option<String>,
}

/// `card.added` — 프로젝트에 카드가 생겼다(프로젝트 주제).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardAdded {
    pub card: String,
    pub id: String,
    pub title: String,
}

/// `card.status_changed`. `source`는 rpc·cli(예전 시험 줄에는 없다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardStatusChanged {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

/// `card.stage_changed`. 단계를 옮기면 상태는 idle이 된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardStageChanged {
    pub from: String,
    pub to: String,
    pub source: Source,
}

/// `card.exit_checked` — 단계 종료 조건을 확인했다. `results`는 조건마다 한 객체.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardExitChecked {
    pub stage: String,
    pub to: String,
    pub ok: bool,
    pub results: Vec<Value>,
}

/// `card.approved` — 사람이 지금 단계를 승인했다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardApproved {
    pub stage: String,
    pub note: String,
    pub source: Source,
}

/// `card.blocked_on_permission` — 권한 요청 때문에 사람 대기가 됐다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardBlockedOnPermission {
    pub instance: String,
    pub tool: String,
    pub request_seq: u64,
}

/// `card.permission_resolved` — 권한 대기가 끝났다.
/// 보통 `{instance, allow, request_seq, restarted}`, 재시작 정리는 `{allow: false, source: "restart"}`.
/// `to`는 새로 더하는 칸: 있으면 바뀐 상태 그대로다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPermissionResolved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub allow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<CardStatus>,
}

impl CardPermissionResolved {
    /// 바뀐 카드 상태. `to`가 없으면 허용·재시작이면 working, 아니면 blocked(서버 규칙).
    pub fn status(&self) -> CardStatus {
        self.to
            .unwrap_or(if self.allow || self.restarted == Some(true) {
                CardStatus::Working
            } else {
                CardStatus::Blocked
            })
    }
}

/// `card.from_intake` — 수집함 항목에서 만든 카드.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFromIntake {
    pub intake: String,
    pub source: String,
    pub url: String,
    pub from: String,
}

/// `card.reconciled` — 복구 때 파일과 색인이 달라 파일을 따랐다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardReconciled {
    pub source: String,
    pub prev_hash: String,
    pub hash: String,
    pub prev: StageStatus,
    pub now: StageStatus,
}

/// `card.file_invalid` — `task.md`를 읽지 못했다(반쯤 쓴 파일일 수 있다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFileInvalid {
    pub hash: String,
    pub error: String,
    pub source: String,
}

/// `card.file_changed` — 본문이 바뀌었다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFileChanged {
    pub prev_hash: Option<String>,
    pub hash: String,
    pub source: String,
}

/// `card.state_change_rejected` — 바깥에서 서버 칸을 바꿔 되돌렸다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardStateChangeRejected {
    pub attempted: StageStatus,
    pub kept: StageStatus,
    pub source: String,
}

/// `card.pr_opened` — 카드 브랜치로 PR을 열었다(또는 이미 열린 PR을 찾았다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPrOpened {
    pub number: u64,
    pub url: String,
    pub branch: String,
    pub base: String,
    /// 카드의 레포 이름(`repos[].repo`).
    pub repo: String,
    pub draft: bool,
}

/// PR 체크 요약(통과·실패·진행 중 수).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrChecks {
    pub passing: u32,
    pub failing: u32,
    pub pending: u32,
}

impl PrChecks {
    pub fn total(&self) -> u32 {
        self.passing + self.failing + self.pending
    }
}

/// `card.pr_status` — PR 상태를 확인했다. 요약이 바뀔 때만 남긴다.
/// `review`·`mergeable`은 gh 값 그대로다(`APPROVED`, `MERGEABLE` 등, 없으면 빈 글).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPrStatus {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    pub draft: bool,
    pub checks: PrChecks,
    pub review: String,
    pub mergeable: String,
}

super::event_body! {
    CardCreated => k::CARD_CREATED,
    CardAdded => k::CARD_ADDED,
    CardStatusChanged => k::CARD_STATUS_CHANGED,
    CardStageChanged => k::CARD_STAGE_CHANGED,
    CardExitChecked => k::CARD_EXIT_CHECKED,
    CardApproved => k::CARD_APPROVED,
    CardBlockedOnPermission => k::CARD_BLOCKED_ON_PERMISSION,
    CardPermissionResolved => k::CARD_PERMISSION_RESOLVED,
    CardFromIntake => k::CARD_FROM_INTAKE,
    CardReconciled => k::CARD_RECONCILED,
    CardFileInvalid => k::CARD_FILE_INVALID,
    CardFileChanged => k::CARD_FILE_CHANGED,
    CardStateChangeRejected => k::CARD_STATE_CHANGE_REJECTED,
    CardPrOpened => k::CARD_PR_OPENED,
    CardPrStatus => k::CARD_PR_STATUS,
}
