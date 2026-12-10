//! `card.*` 본문.

use super::EventBody;
use crate::proto::kind as k;
use crate::proto::status::{CardStatus, CleanupTrigger, KeepReason, PrState, Source};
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
    /// 원격 접속에서 만들었으면 그 기기(새로 더한 칸).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<super::RemoteFrom>,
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
    /// 원격 승인 페이지에서 승인했으면 그 기기(새로 더한 칸).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<super::RemoteFrom>,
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
/// `error`는 파서의 영어 글이다. 새로 더한 `code`(`no_frontmatter`·`not_closed`·`not_mapping`·`yaml`)와
/// `line`·`column`(YAML 오류, 파일 기준)으로 클라이언트가 글을 만든다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardFileInvalid {
    pub hash: String,
    pub error: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u64>,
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

/// 셋업 명령 한 단계의 결과. `cmd`는 사람이 읽는 한 줄(인자를 셸 인용으로 이은 것)이다.
/// `exit_code`는 시작하지 못했거나 신호·시간 초과로 끝났으면 `None`이다.
/// `error_kind`(새로 더함)는 시작·기다리기가 실패한 io 오류 종류(`not_found` 등)다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStep {
    pub cmd: String,
    pub exit_code: Option<i32>,
    pub ms: u64,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
}

/// 공유 경로 하나의 결과(원본 체크아웃 → 워크트리 심볼릭 링크).
/// `code`(새로 더함)는 걸지 못한 까닭(`tracked`, `not_in_main` 등)이고, `detail`은 영어 한 줄이다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    pub path: String,
    pub ok: bool,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// `card.worktree_setup` — 새 워크트리를 준비했다. `ok`는 셋업 명령이 모두 통과했나다
/// (명령이 하나도 없으면 참). 실패한 단계 뒤의 명령은 돌리지 않는다. `log`는 워크스페이스 기준 경로.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardWorktreeSetup {
    pub repo: String,
    pub ok: bool,
    pub required: bool,
    pub steps: Vec<SetupStep>,
    pub shared: Vec<SharedLink>,
    pub log: String,
}

/// `card.worktree_removed` — 카드 워크트리를 지웠다(브랜치는 남긴다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardWorktreeRemoved {
    pub repo: String,
    pub path: String,
    pub forced: bool,
    pub trigger: CleanupTrigger,
}

/// `card.worktree_preserved` — 워크트리를 지우지 않고 남겼다.
/// `detail`은 사람이 읽는 영어 한 줄이고, 클라이언트는 `facts`(새로 더함)로 글을 만든다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardWorktreePreserved {
    pub repo: String,
    pub path: String,
    pub reason: KeepReason,
    pub detail: String,
    pub trigger: CleanupTrigger,
    #[serde(flatten)]
    pub facts: KeepFacts,
}

/// 워크트리를 남긴 까닭의 자세한 칸. 빈 칸은 쓰지 않는다(예전 일지에는 없다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepFacts {
    /// 바뀐 파일 앞 세 개(`dirty`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// 바뀐 파일 수(`dirty`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: u64,
    /// 올리지 않은 커밋이 있는 브랜치(`unpushed`). 떨어진 HEAD면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 올리지 않은 커밋 수(`unpushed`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub commits: u64,
    /// 링크 대신 진짜 파일·폴더가 있는 공유 경로(`dirty`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_not_link: Vec<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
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
    CardWorktreeSetup => k::CARD_WORKTREE_SETUP,
    CardWorktreeRemoved => k::CARD_WORKTREE_REMOVED,
    CardWorktreePreserved => k::CARD_WORKTREE_PRESERVED,
}
