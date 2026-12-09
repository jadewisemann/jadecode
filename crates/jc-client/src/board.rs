//! 보드 데이터: 서버 스냅숏 + 이벤트 구독.
//!
//! 클라이언트는 정본을 갖지 않는다. 시작할 때 `cards.list`·`instances.list`·`projects.list`로
//! 스냅숏을 받고, `events.subscribe`의 `from_seq`로 그 뒤를 이어 받는다(S5 계약).

use anyhow::{Context, Result};
use jc_core::proto::body::{
    CardExitChecked, CardStageChanged, CardStatusChanged, InstanceStarted, PermissionRequested,
};
use jc_core::proto::method::m;
use jc_core::proto::params::{
    CardAddParams, CardAdvanceParams, CardApproveParams, CardExitStatusResult, CardPrOpenParams,
    CardPrResult, CardRefParams, CardSetStatusParams, CardsListParams, ConnectorNameParams,
    ConnectorsSaveParams, ConnectorsSyncParams, EventsSubscribeParams, EventsTailParams,
    ExitCondition, InstanceSendParams, InstanceStartParams, InstanceStopParams, IntakeAddParams,
    IntakeCloseParams, IntakeListParams, IntakeReplyParams, IntakeTriageParams, NoParams,
    PermissionResolveParams, PrInfo, ProjectAddParams,
};
use jc_core::proto::{kind, CardStatus, InstanceState, Role, Rpc};
use jc_rpc::{ClientError, Timeout};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Card {
    pub path: String,
    pub id: String,
    pub title: String,
    pub project: String,
    pub stage: String,
    pub status: String,
    /// 카드 대화의 마지막 말(목록 미리보기).
    #[serde(default)]
    pub last: Option<EventRow>,
    /// 카드의 PR(`card.pr_opened`·`card.pr_status`를 접은 것). 없으면 None.
    #[serde(default)]
    pub pr: Option<PrInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub role: String,
    pub agent: String,
    pub state: String,
    pub bot: String,
    pub card: Option<String>,
    pub project: String,
    pub turns: u64,
}

impl Instance {
    /// 역할. `orchestrator`가 아니면 워커다.
    pub fn role_of(&self) -> Role {
        Role::parse(&self.role)
    }

    pub fn is_orchestrator(&self) -> bool {
        self.role_of() == Role::Orchestrator
    }

    /// 상태. 모르는 값이면 `None`.
    pub fn live_state(&self) -> Option<InstanceState> {
        InstanceState::parse(&self.state)
    }

    /// 일하는 중인가(띄우는 중 포함).
    pub fn is_active(&self) -> bool {
        matches!(
            self.live_state(),
            Some(InstanceState::Busy | InstanceState::Starting)
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub slug: String,
    pub name: String,
    pub cards: u64,
}

/// `cards.list`의 한 줄. `path`가 없는 줄은 받지 않는다.
impl TryFrom<&Value> for Card {
    type Error = anyhow::Error;
    fn try_from(v: &Value) -> Result<Self> {
        let path = v["path"].as_str().context("cards.list: path 없음")?;
        Ok(Card {
            path: path.to_string(),
            id: str_of(v, "id"),
            title: str_of(v, "title"),
            project: str_of(v, "project"),
            stage: str_of(v, "stage"),
            status: v["status"]
                .as_str()
                .unwrap_or(CardStatus::Idle.as_str())
                .to_string(),
            last: serde_json::from_value(v["last"].clone()).ok(),
            pr: serde_json::from_value(v["pr"].clone()).ok(),
        })
    }
}

/// `instances.list`의 한 줄.
impl From<&Value> for Instance {
    fn from(v: &Value) -> Self {
        Instance {
            id: str_of(v, "id"),
            role: str_of(v, "role"),
            agent: str_of(v, "agent"),
            state: str_of(v, "state"),
            bot: str_of(v, "bot"),
            card: v["card"].as_str().map(String::from),
            project: str_of(v, "project"),
            turns: v["turns"].as_u64().unwrap_or(0),
        }
    }
}

/// `projects.list`의 한 줄. `slug`가 없는 줄은 받지 않는다.
impl TryFrom<&Value> for Project {
    type Error = anyhow::Error;
    fn try_from(v: &Value) -> Result<Self> {
        let slug = v["slug"].as_str().context("projects.list: slug 없음")?;
        Ok(Project {
            slug: slug.to_string(),
            name: str_of(v, "name"),
            cards: v["cards"].as_u64().unwrap_or(0),
        })
    }
}

/// 글자 칸(없으면 빈 글자).
fn str_of(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

/// 이벤트 한 줄(일지 줄 그대로). 본문 읽기는 `body_as`·`decode`.
pub type EventRow = jc_core::event::Event;

/// 화면이 그리는 한 장면.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub projects: Vec<Project>,
    pub cards: Vec<Card>,
    pub instances: Vec<Instance>,
    pub head_seq: u64,
    /// 오케스트레이터 대화(최근 메시지).
    pub messages: Vec<EventRow>,
    /// 사람 답을 기다리는 권한 요청.
    pub pending_permissions: Vec<EventRow>,
    /// 최근 이벤트 전부(카드 스레드·오케스트레이터 대화가 이력 뒤에 이어 붙인다).
    #[serde(default)]
    pub recent: Vec<EventRow>,
    /// 사람 승인을 기다리는 단계 확인(`card.exit_checked`). 카드 주제마다 마지막 것 하나.
    /// `recent`는 출력이 많으면 금세 밀려나므로 따로 둔다(받은함이 기다리는 일을 잃지 않게).
    #[serde(default)]
    pub gate_checks: Vec<EventRow>,
}

/// `recent`에 남기는 최대 이벤트 수.
pub const RECENT_CAP: usize = 1000;
/// `messages`에 남기는 최대 이벤트 수.
pub const MESSAGES_CAP: usize = 500;

/// 최근 목록에 넣나(본문 변경 알림은 많고 화면이 쓰지 않는다).
fn keeps_recent(ev: &EventRow) -> bool {
    ev.kind != kind::CARD_FILE_CHANGED
}

/// 사람 승인을 기다리는 확인 목록을 이 이벤트로 고친다(`from_tail`·`apply`가 같이 쓴다).
/// 새 확인은 그 카드의 앞 확인을 바꾸고, 승인·단계 이동·맞춤·완료는 지운다.
fn note_gate(checks: &mut Vec<EventRow>, ev: &EventRow) {
    let waits = match ev.kind.as_str() {
        kind::CARD_EXIT_CHECKED => ev.body_as::<CardExitChecked>().is_some_and(|b| {
            !b.ok
                && b.results.iter().any(|r| {
                    ExitCondition::deserialize(r).is_ok_and(|c| c.kind == "human" && !c.met())
                })
        }),
        kind::CARD_APPROVED | kind::CARD_STAGE_CHANGED | kind::CARD_RECONCILED => false,
        kind::CARD_STATUS_CHANGED
            if ev
                .body_as::<CardStatusChanged>()
                .is_some_and(|b| b.to == CardStatus::Done.as_str()) =>
        {
            false
        }
        _ => return,
    };
    checks.retain(|e| e.topic != ev.topic);
    if waits {
        checks.push(ev.clone());
    }
}

/// 목록 끝 `cap`개만 남긴다.
fn keep_last<T>(v: &mut Vec<T>, cap: usize) {
    if v.len() > cap {
        let cut = v.len() - cap;
        v.drain(0..cut);
    }
}

/// 카드 미리보기(마지막 말)를 이 이벤트로 바꾼다. 미리보기 종류이고 더 새것일 때만.
fn note_last(cards: &mut [Card], ev: &EventRow) {
    if !kind::chat_preview(&ev.kind, &ev.body) {
        return;
    }
    let path = card_path_from_topic(&ev.topic);
    if let Some(c) = cards.iter_mut().find(|c| c.path == path) {
        if c.last.as_ref().is_none_or(|l| l.seq < ev.seq) {
            c.last = Some(ev.clone());
        }
    }
}

/// 스냅숏 사본을 값싸게 만든다.
///
/// 그냥 `clone()`은 카드·메시지 문자열을 전부 복제한다. 카드 1,000개·메시지 500개면
/// 프레임마다 1.2ms(16ms 예산의 7.8%)를 썼다. 화면은 한 프레임 동안만 읽으므로
/// `Arc`로 감싸 참조 계수만 올린다(측정: 1,242us → 1us 미만).
#[derive(Debug, Clone, Default)]
pub struct SnapshotHandle(std::sync::Arc<BoardSnapshot>);

impl SnapshotHandle {
    pub fn new(s: BoardSnapshot) -> Self {
        Self(std::sync::Arc::new(s))
    }
    pub fn get(&self) -> &BoardSnapshot {
        &self.0
    }
    /// 사본(값). 이벤트 반영처럼 고쳐야 할 때만 쓴다.
    pub fn clone_inner(&self) -> BoardSnapshot {
        (*self.0).clone()
    }
}

impl std::ops::Deref for SnapshotHandle {
    type Target = BoardSnapshot;
    fn deref(&self) -> &BoardSnapshot {
        &self.0
    }
}

impl BoardSnapshot {
    /// 서버 목록과 head까지의 이벤트 꼬리로 만든 스냅숏(`Board::refresh`).
    ///
    /// 대화(`messages`)·카드 미리보기(`last`)·최근 목록은 실시간 `apply`와 같은 규칙으로 고른다:
    /// 대화는 `kind::is_conversation`, 미리보기는 `kind::chat_preview`(자동 보고는 둘 다 뺀다).
    pub fn from_tail(
        projects: Vec<Project>,
        mut cards: Vec<Card>,
        instances: Vec<Instance>,
        head_seq: u64,
        mut rows: Vec<EventRow>,
        older_pending: Vec<EventRow>,
    ) -> Self {
        rows.sort_by_key(|r| r.seq);
        rows.dedup_by_key(|r| r.seq);
        // 서버 미리보기도 같은 규칙으로 거른다. 꼬리에 더 새 말이 있으면 그것으로 바꾼다.
        for c in &mut cards {
            if c.last
                .as_ref()
                .is_some_and(|l| !kind::chat_preview(&l.kind, &l.body))
            {
                c.last = None;
            }
        }
        let mut gate_checks = vec![];
        for r in &rows {
            note_last(&mut cards, r);
            note_gate(&mut gate_checks, r);
        }
        let older: Vec<EventRow> = older_pending.into_iter().filter(needs_human).collect();
        let pending = merge_pending(pending_from_rows(&rows), older);
        let mut messages: Vec<EventRow> = rows
            .iter()
            .filter(|r| kind::is_conversation(&r.kind, &r.body))
            .cloned()
            .collect();
        keep_last(&mut messages, MESSAGES_CAP);
        let mut recent: Vec<EventRow> = rows.into_iter().filter(keeps_recent).collect();
        keep_last(&mut recent, RECENT_CAP);
        Self {
            projects,
            cards,
            instances,
            head_seq,
            messages,
            pending_permissions: pending,
            recent,
            gate_checks,
        }
    }

    /// 단계 목록(보드 열). 프로젝트별로 다를 수 있으므로 등장 순서를 보존한다.
    pub fn stages(&self, project: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for c in &self.cards {
            if let Some(p) = project {
                if c.project != p {
                    continue;
                }
            }
            if !out.contains(&c.stage) {
                out.push(c.stage.clone());
            }
        }
        out
    }

    /// 그 단계의 카드.
    pub fn stage_cards(&self, project: Option<&str>, stage: &str) -> Vec<&Card> {
        let mut v: Vec<&Card> = self
            .cards
            .iter()
            .filter(|c| c.stage == stage && project.map(|p| c.project == p).unwrap_or(true))
            .collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    pub fn card_by_path(&self, path: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.path == path)
    }

    /// 카드에서 일하는 인스턴스.
    pub fn instances_of(&self, card: &str) -> Vec<&Instance> {
        self.instances
            .iter()
            .filter(|i| i.card.as_deref() == Some(card))
            .collect()
    }

    /// 이벤트 하나를 반영한다. 같은 스냅숏에 같은 이벤트를 같은 순서로 반영하면 결과도 같다.
    pub fn apply(&mut self, ev: &EventRow) {
        // 스냅숏 꼬리와 구독 재전송이 겹친 이벤트는 목록에 다시 넣지 않는다.
        let dup = self.recent.last().is_some_and(|r| ev.seq <= r.seq);
        self.head_seq = self.head_seq.max(ev.seq);
        if !dup && keeps_recent(ev) {
            self.recent.push(ev.clone());
            keep_last(&mut self.recent, RECENT_CAP);
        }
        // 대화·미리보기는 `from_tail`과 같은 규칙이다.
        if !dup && kind::is_conversation(&ev.kind, &ev.body) {
            self.messages.push(ev.clone());
            keep_last(&mut self.messages, MESSAGES_CAP);
        }
        if !dup {
            note_gate(&mut self.gate_checks, ev);
        }
        note_last(&mut self.cards, ev);
        if ev.kind == kind::INSTANCE_OUTPUT || ev.kind == kind::INSTANCE_TOOL_USE {
            if let Some(id) = ev.body["instance"].as_str() {
                if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
                    i.state = InstanceState::Busy.as_str().into();
                }
            }
        }
        // 카드 상태 칸은 서버가 task.md에 쓰는 규칙(`card_status_effect`)을 그대로 따른다.
        // 권한 해결은 `to`가 있으면 그 값, 없으면 허용·재시작이면 working이다.
        // 만들기는 아래에서 카드를 넣으며 정한다(다시 온 생성 줄이 상태를 되돌리지 않게).
        // 본문 읽기는 비싸므로 카드를 먼저 찾고, 있을 때만 읽는다.
        if ev.kind.starts_with("card.") && ev.kind != kind::CARD_CREATED {
            if let Some(c) = self.card_mut(&ev.topic) {
                if let Some(st) = ev.decode().typed().and_then(|b| b.card_status_effect()) {
                    c.status = st.as_str().into();
                }
            }
        }
        match ev.kind.as_str() {
            kind::CARD_CREATED => {
                let id = ev.body["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return;
                }
                let path = ev.body["card"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| card_path_from_topic(&ev.topic));
                if self.cards.iter().any(|c| c.path == path) {
                    return;
                }
                self.cards.push(Card {
                    path,
                    id,
                    title: ev.body["title"].as_str().unwrap_or("").to_string(),
                    project: ev.body["project"].as_str().unwrap_or("").to_string(),
                    stage: ev.body["path"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    status: CardStatus::Idle.as_str().into(),
                    last: None,
                    pr: None,
                });
            }
            // 목록이 이미 반영한 것보다 새 이벤트만 접는다(스냅숏 꼬리와 겹친 줄이 상태를 되돌리지 않게).
            kind::CARD_PR_OPENED | kind::CARD_PR_STATUS => {
                if let Some(c) = self.card_mut(&ev.topic) {
                    if c.pr.as_ref().is_none_or(|p| ev.seq > p.seq) {
                        c.pr = PrInfo::apply(c.pr.take(), ev);
                    }
                }
            }
            kind::CARD_STAGE_CHANGED => {
                if let (Some(b), Some(c)) =
                    (ev.body_as::<CardStageChanged>(), self.card_mut(&ev.topic))
                {
                    c.stage = b.to;
                }
            }
            kind::INSTANCE_STARTED => {
                let Some(b) = ev.body_as::<InstanceStarted>() else {
                    return;
                };
                if b.instance.is_empty() || self.instances.iter().any(|i| i.id == b.instance) {
                    return;
                }
                // 예전 줄에는 `project`가 없다: 카드 경로, 없으면(오케스트레이터) 주제에서 읽는다.
                let project = b
                    .project
                    .filter(|p| !p.is_empty())
                    .or_else(|| {
                        b.card
                            .as_deref()
                            .map(|c| jc_core::topic::project_of_rel(c).to_string())
                            .filter(|p| !p.is_empty())
                    })
                    .or_else(|| crate::view_model::project_of_topic(&ev.topic))
                    .unwrap_or_default();
                self.instances.push(Instance {
                    id: b.instance,
                    role: b.role.as_str().into(),
                    agent: b.agent,
                    state: InstanceState::Starting.as_str().into(),
                    bot: b.bot,
                    card: b.card,
                    project,
                    turns: 0,
                });
            }
            kind::INSTANCE_EXITED => {
                if let Some(id) = ev.body["instance"].as_str() {
                    self.instances.retain(|i| i.id != id);
                }
            }
            kind::INSTANCE_INIT => {
                if let Some(id) = ev.body["instance"].as_str() {
                    if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
                        i.state = InstanceState::Idle.as_str().into();
                    }
                }
            }
            kind::INSTANCE_TURN_END => {
                if let Some(id) = ev.body["instance"].as_str() {
                    if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
                        i.state = InstanceState::Idle.as_str().into();
                        i.turns = ev.body["turn"].as_u64().unwrap_or(i.turns);
                    }
                }
            }
            kind::PERMISSION_REQUESTED => {
                if needs_human(ev) && !self.pending_permissions.iter().any(|p| p.seq == ev.seq) {
                    self.pending_permissions.push(ev.clone());
                }
            }
            kind::PERMISSION_RESOLVED => {
                if let Some(s) = ev.body["request_seq"].as_u64() {
                    self.pending_permissions.retain(|p| p.seq != s);
                }
            }
            kind::PROJECT_CREATED => {
                let slug = ev.body["slug"].as_str().unwrap_or("").to_string();
                if !slug.is_empty() && !self.projects.iter().any(|p| p.slug == slug) {
                    self.projects.push(Project {
                        name: ev.body["name"].as_str().unwrap_or(&slug).to_string(),
                        slug,
                        cards: 0,
                    });
                }
            }
            _ => {}
        }
    }

    fn card_mut(&mut self, topic: &str) -> Option<&mut Card> {
        let path = card_path_from_topic(topic);
        let idx = self
            .cards
            .iter()
            .position(|c| c.path == path || c.path.ends_with(&path) || topic.ends_with(&c.path))?;
        self.cards.get_mut(idx)
    }
}

/// 화면과 나누는 스냅숏을 보드와 같게 만든다.
///
/// 화면이 옛 사본을 쥐고 있지 않으면(`Arc`를 혼자 가지면) 같은 이벤트를 제자리에서
/// 반영해 전체 복제를 피한다. 쥐고 있으면 보드의 스냅숏을 복제한다.
/// `slot`은 `rows`를 반영하기 전의 보드 스냅숏과 같아야 한다. 제자리에서 했으면 true.
pub fn publish(
    slot: &mut std::sync::Arc<BoardSnapshot>,
    board: &BoardSnapshot,
    rows: &[EventRow],
) -> bool {
    match std::sync::Arc::get_mut(slot) {
        Some(s) => {
            for e in rows {
                s.apply(e);
            }
            true
        }
        None => {
            *slot = std::sync::Arc::new(board.clone());
            false
        }
    }
}

/// 카드 상세 화면에 필요한 것.
#[derive(Debug, Clone, Default)]
pub struct CardDetail {
    pub path: String,
    pub markdown: String,
    /// 카드 경로(거칠 단계).
    pub stages: Vec<String>,
    /// "레포 · 브랜치"
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AgentInfo {
    pub name: String,
    pub installed: bool,
    pub version: String,
    pub detail: String,
    /// 일반 ACP 줄이면 그 봇 이름(봇마다 한 줄). 아니면 빈 값.
    pub bot: String,
    /// 봇 정의의 화면 이름(`agent_name`).
    pub title: String,
    /// 일반 ACP 명령(argv를 띄어 쓴 것).
    pub command: String,
}

#[derive(Debug, Clone, Default)]
pub struct BotInfo {
    pub name: String,
    pub agent: String,
    pub model: String,
    /// 에이전트 화면 이름(일반 ACP 봇의 `agent_name`).
    pub agent_name: String,
}

/// 수집 항목(외부 사이클).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IntakeItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub connector: String,
    /// new | carded | archived | reply_pending | closed
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub ts: u64,
}

/// 커넥터 한 줄(비밀은 서버가 가린다).
#[derive(Debug, Clone, Default)]
pub struct ConnectorInfo {
    pub name: String,
    pub project: String,
    pub preset: String,
    pub enabled: bool,
    pub can_reply: bool,
    /// 마지막 동기화: (성공, 설명)
    pub status: Option<(bool, String)>,
}

/// 커넥터 프리셋 하나(`connectors.presets`). 화면의 입력 칸이 어느 칸 이름으로 가는지 정한다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetInfo {
    pub preset: String,
    pub label: String,
    /// 입력 칸들. 서버가 화면에 보일 차례대로 준다.
    pub fields: Vec<PresetField>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetField {
    pub key: String,
    pub label: String,
    /// 비밀(토큰)이라 가려 보일 칸.
    pub secret: bool,
}

impl From<&Value> for PresetInfo {
    fn from(v: &Value) -> Self {
        PresetInfo {
            preset: str_of(v, "preset"),
            label: str_of(v, "label"),
            fields: list_of(v, "fields")
                .iter()
                .map(|f| PresetField {
                    key: str_of(f, "key"),
                    label: str_of(f, "label"),
                    secret: f["secret"].as_bool().unwrap_or(false),
                })
                .collect(),
        }
    }
}

impl PresetInfo {
    /// 입력 값들을 칸 이름에 맞춰 `connectors.save`의 `fields`로 만든다.
    /// 값은 칸 차례대로 주고 앞뒤 공백을 지운다. 칸보다 값이 적으면 남은 칸은 비운다.
    pub fn fill(&self, values: &[&str]) -> Value {
        let mut m = serde_json::Map::new();
        for (i, f) in self.fields.iter().enumerate() {
            let v = values.get(i).map(|v| v.trim()).unwrap_or("");
            m.insert(f.key.clone(), Value::String(v.to_string()));
        }
        Value::Object(m)
    }
}

/// 서버 주소(유닉스 소켓 또는 TCP + 토큰). 바깥 크레이트가 `Connection`을 만들 때 쓴다.
pub use jc_rpc::Endpoint;

/// 서버 연결 설정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub endpoint: Endpoint,
}

impl Connection {
    /// 워크스페이스의 서버를 찾는다(`Endpoint::discover`: `JADECODE_SOCKET` →
    /// `server.json`의 소켓 또는 TCP + 토큰 → 기본 소켓, 긴 경로는 해시한 짧은 경로).
    /// 워크스페이스를 안 주면 현재 폴더에서 위로 찾는다.
    pub fn discover(workspace: Option<&Path>) -> Result<Self> {
        let root = match workspace {
            Some(w) => w.to_path_buf(),
            None => {
                let cwd = std::env::current_dir()?;
                match find_workspace(&cwd) {
                    Ok(w) => w,
                    // 워크스페이스 밖이어도 소켓을 바로 정했으면 그것을 쓴다.
                    Err(_)
                        if std::env::var_os(jc_rpc::SOCKET_ENV).is_some_and(|v| !v.is_empty()) =>
                    {
                        cwd
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        Ok(Self {
            endpoint: Endpoint::discover(&root),
        })
    }

    /// 스냅숏 + 구독. 돌려주는 `Board`가 이벤트를 받아 스냅숏을 갱신한다.
    pub async fn open(&self) -> Result<Board> {
        let mut board = self.open_rpc().await?;
        board.refresh().await?;
        board.subscribe().await?;
        Ok(board)
    }

    /// RPC만 하는 연결(스냅숏·구독 없음). 동작 스레드가 쓴다.
    pub async fn open_rpc(&self) -> Result<Board> {
        let client = jc_rpc::Client::connect(&self.endpoint).await?;
        Ok(Board {
            conn: self.clone(),
            snapshot: BoardSnapshot::default(),
            client: Some(client),
            timeout: None,
        })
    }
}

/// 위로 올라가며 `jadecode.toml`이 있는 폴더를 찾는다.
pub fn find_workspace(start: &Path) -> Result<PathBuf> {
    jc_core::workspace::find_root(start)
        .context("jadecode 워크스페이스를 찾을 수 없다(위로 올라가도 jadecode.toml 없음)")
}

pub struct Board {
    pub conn: Connection,
    pub snapshot: BoardSnapshot,
    /// 서버 연결. 끊기거나 늦으면 버리고 `None`이 된다(부르는 쪽이 다시 연다).
    client: Option<jc_rpc::Client>,
    /// 호출 한도. `None`이면 메서드마다 `Timeout::for_method`(시험만 바꾼다).
    timeout: Option<jc_rpc::Timeout>,
}

/// 알림을 기다리는 시간(`poll` 한 번).
const POLL_WAIT: std::time::Duration = std::time::Duration::from_millis(120);

impl Board {
    /// 연결 없이 스냅숏만 다루는 보드(성능 측정·시험용).
    pub fn new_for_bench() -> Self {
        Self {
            conn: Connection {
                endpoint: Endpoint::Unix(PathBuf::new()),
            },
            snapshot: BoardSnapshot::default(),
            client: None,
            timeout: None,
        }
    }

    pub fn snapshot(&self) -> &BoardSnapshot {
        &self.snapshot
    }

    /// 형이 정해진 RPC 한 번(인자·결과 형은 `proto::method::m`의 표에서 온다).
    /// 호출 중에 온 구독 알림은 연결에 쌓여 다음 `poll`이 돌려준다.
    /// 서버 거절은 `jc_rpc::ClientError::Rpc`로 남는다(`data.reason` 포함).
    async fn rpc<P: Rpc>(&mut self, params: P::Params) -> Result<P::Result> {
        let name = P::METHOD.name();
        let t = self.timeout.unwrap_or_else(|| Timeout::for_method(name));
        let p = serde_json::to_value(&params)
            .map_err(|e| ClientError::Protocol(format!("{name}: params: {e}")))?;
        let c = self.client.as_mut().ok_or(ClientError::Closed)?;
        let v = match c.call_within(name, p, t).await {
            Ok(v) => v,
            Err(e) => {
                // 끊겼거나 늦은 연결은 버린다(동작 스레드가 다시 연다).
                if e.is_connection_lost() || matches!(e, ClientError::Timeout { .. }) {
                    self.client = None;
                }
                return Err(e.into());
            }
        };
        serde_json::from_value(v)
            .map_err(|e| ClientError::Protocol(format!("{name}: result: {e}")).into())
    }

    /// 스냅숏을 새로 받는다.
    ///
    /// head를 먼저 정하고, 목록은 그 뒤에 읽고, 이벤트 꼬리는 head까지만 읽는다.
    /// 구독은 head 다음부터 다시 보내므로 꼬리와 겹치지 않고, 그 사이에 생긴
    /// 프로젝트·카드도 놓치지 않는다(생성 이벤트 재적용은 멱등).
    pub async fn refresh(&mut self) -> Result<()> {
        let head = self.rpc::<m::EventsHead>(NoParams {}).await.ok();
        let projects = self.rpc::<m::ProjectsList>(NoParams {}).await?;
        let cards = self.rpc::<m::CardsList>(CardsListParams::default()).await?;
        let instances = self.instances().await?;
        let head = head.map(|h| h.seq).unwrap_or(cards.head_seq);

        let projects: Vec<Project> = list_of(&projects, "projects")
            .iter()
            .filter_map(|v| Project::try_from(v).ok())
            .collect();
        let cards: Vec<Card> = cards
            .cards
            .iter()
            .filter_map(|v| Card::try_from(v).ok())
            .collect();

        // 최근 대화·권한 대기는 이벤트 꼬리에서 만든다(head까지만).
        let tail = self
            .rpc::<m::EventsTail>(EventsTailParams {
                limit: Some(200),
                before_seq: Some(head + 1),
                ..Default::default()
            })
            .await
            .map(|p| p.events)
            .unwrap_or_default();
        let rows = event_rows(&tail);
        // 꼬리 밖으로 밀려난 권한 요청도 되살린다(재시작·재연결 뒤 받은함이 비지 않게).
        let older = self.older_pending().await?;
        self.snapshot = BoardSnapshot::from_tail(projects, cards, instances, head, rows, older);
        Ok(())
    }

    /// 꼬리에 없는 오래된 권한 대기(`permissions.pending`). 서버는 늘 이 메서드를 안다.
    async fn older_pending(&mut self) -> Result<Vec<EventRow>> {
        let page = self.rpc::<m::PermissionsPending>(NoParams {}).await?;
        Ok(event_rows(&page.events)
            .into_iter()
            .filter(|r| r.kind == kind::PERMISSION_REQUESTED)
            .collect())
    }

    /// 이후 이벤트를 구독한다(현재 head부터).
    pub async fn subscribe(&mut self) -> Result<()> {
        let head = self.snapshot.head_seq;
        self.rpc::<m::EventsSubscribe>(EventsSubscribeParams {
            topics: Some(vec![]),
            from_seq: Some(head),
        })
        .await?;
        Ok(())
    }

    /// 다음 이벤트를 읽어 스냅숏에 반영한다. 이벤트가 없으면 `None`.
    /// 호출 중에 쌓인 알림이 먼저다. 없으면 잠깐 기다린다.
    pub async fn poll(&mut self) -> Option<Vec<EventRow>> {
        let c = self.client.as_mut()?;
        let mut notes: Vec<Value> = std::iter::from_fn(|| c.buffered_notification()).collect();
        if notes.is_empty() {
            match tokio::time::timeout(POLL_WAIT, c.next_notification()).await {
                Ok(Ok(n)) => notes.push(n),
                Ok(Err(e)) if e.is_connection_lost() => {
                    // 서버가 닫았다. 다시 붙는 것은 부르는 쪽이 한다.
                    self.client = None;
                    return None;
                }
                _ => return None,
            }
            // 같은 배치에 더 있으면 함께 (블로킹 없이)
            while let Ok(Ok(n)) =
                tokio::time::timeout(std::time::Duration::ZERO, c.next_notification()).await
            {
                notes.push(n);
            }
        }
        let rows: Vec<EventRow> = notes.iter().filter_map(event_of_note).collect();
        if rows.is_empty() {
            return None;
        }
        for e in &rows {
            self.apply(e);
        }
        Some(rows)
    }

    /// 이벤트 하나를 스냅숏에 반영한다(순수 함수 — 테스트 대상).
    pub fn apply(&mut self, ev: &EventRow) {
        self.snapshot.apply(ev);
    }

    // ---------- 사람이 쓰는 동작 ----------

    pub async fn set_status(&mut self, card: &str, status: &str) -> Result<()> {
        self.rpc::<m::CardSetStatus>(CardSetStatusParams {
            card: card.into(),
            status: status.into(),
        })
        .await?;
        Ok(())
    }

    /// 카드를 다음 단계로 옮긴다.
    /// `from`은 화면이 본 지금 단계다. 그 사이 다른 쪽이 옮겼으면 서버가 `stale`로 거절한다.
    pub async fn advance(&mut self, card: &str, from: &str) -> Result<String> {
        let r = self
            .rpc::<m::CardAdvance>(CardAdvanceParams {
                card: card.into(),
                to: None,
                expect_stage: Some(from.into()),
            })
            .await?;
        Ok(r.stage)
    }

    /// 카드를 경로 안의 다른 단계로 옮긴다(칸반 끌어 놓기).
    /// `from`은 화면이 본 지금 단계다. 그 사이 다른 쪽이 옮겼으면 서버가 `stale`로 거절한다.
    pub async fn move_to_stage(&mut self, card: &str, from: &str, stage: &str) -> Result<String> {
        let r = self
            .rpc::<m::CardAdvance>(CardAdvanceParams {
                card: card.into(),
                to: Some(stage.into()),
                expect_stage: Some(from.into()),
            })
            .await?;
        Ok(r.stage)
    }

    /// 지금 단계의 종료 조건과 상태(`card.exit_status`). 명령은 돌리지 않는다
    /// (명령 줄은 이 단계에서 마지막으로 확인한 결과, 없으면 `ok: null`).
    pub async fn exit_status(&mut self, card: &str) -> Result<CardExitStatusResult> {
        self.rpc::<m::CardExitStatus>(CardRefParams { card: card.into() })
            .await
    }

    /// 사람이 지금 단계를 승인한다(`card.approve`, 사람만). 돌려주는 값은 승인한 단계.
    pub async fn approve(&mut self, card: &str, note: Option<&str>) -> Result<String> {
        let r = self
            .rpc::<m::CardApprove>(CardApproveParams {
                card: card.into(),
                note: note
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(String::from),
            })
            .await?;
        Ok(r.stage)
    }

    /// 카드 브랜치로 PR을 연다(`card.pr_open`). 이미 열려 있으면 그것을 돌려준다.
    pub async fn pr_open(&mut self, card: &str, title: Option<&str>) -> Result<CardPrResult> {
        self.rpc::<m::CardPrOpen>(CardPrOpenParams {
            card: card.into(),
            title: title
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(String::from),
            ..Default::default()
        })
        .await
    }

    /// 프로젝트의 오케스트레이터에게 보낸다. 떠 있지 않으면 먼저 띄운다.
    pub async fn send_to_orchestrator(&mut self, project: &str, text: &str) -> Result<()> {
        let inst = self.orchestrator_of(project).await?;
        self.send_to_instance(&inst, text).await
    }

    /// 서버의 인스턴스 목록.
    pub async fn instances(&mut self) -> Result<Vec<Instance>> {
        let v = self.rpc::<m::InstancesList>(NoParams {}).await?;
        Ok(list_of(&v, "instances")
            .iter()
            .map(Instance::from)
            .collect())
    }

    /// 오케스트레이터 인스턴스 id. 없으면 띄운다.
    pub async fn orchestrator_of(&mut self, project: &str) -> Result<String> {
        let found = self
            .instances()
            .await?
            .into_iter()
            .find(|i| i.is_orchestrator() && i.project == project);
        if let Some(i) = found {
            return Ok(i.id);
        }
        let v = self
            .rpc::<m::InstanceStart>(InstanceStartParams {
                role: Some(Role::Orchestrator),
                project: project.into(),
                bot: Some("orchestrator".into()),
                ..Default::default()
            })
            .await
            .context("오케스트레이터를 띄우지 못했다")?;
        v["instance"]["id"]
            .as_str()
            .map(String::from)
            .context("instance.start 응답에 id가 없다")
    }

    /// 인스턴스에 직접 말한다.
    pub async fn send_to_instance(&mut self, instance: &str, text: &str) -> Result<()> {
        self.rpc::<m::InstanceSend>(InstanceSendParams {
            instance: instance.into(),
            text: text.into(),
            from: None,
        })
        .await?;
        Ok(())
    }

    pub async fn stop_instance(&mut self, instance: &str) -> Result<()> {
        self.rpc::<m::InstanceStop>(InstanceStopParams {
            instance: instance.into(),
        })
        .await?;
        Ok(())
    }

    /// 프로젝트를 만든다. `repo_path`는 사람 컴퓨터의 git 레포 폴더(선택). 돌려주는 값은 slug.
    pub async fn add_project(&mut self, name: &str, repo_path: Option<&str>) -> Result<String> {
        let r = self
            .rpc::<m::ProjectAdd>(ProjectAddParams {
                name: name.into(),
                repo_path: repo_path
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(String::from),
                repo: None,
            })
            .await?;
        let slug = r.slug;
        // projects.list는 이벤트로 오지 않으므로 바로 넣는다.
        if !slug.is_empty() && !self.snapshot.projects.iter().any(|p| p.slug == slug) {
            self.snapshot.projects.push(Project {
                slug: slug.clone(),
                name: name.to_string(),
                cards: 0,
            });
        }
        Ok(slug)
    }

    /// 새 카드. 돌려주는 값은 카드 경로(`work/<p>/<c>`).
    pub async fn add_card(
        &mut self,
        project: &str,
        title: &str,
        body: Option<&str>,
    ) -> Result<String> {
        let r = self
            .rpc::<m::CardAdd>(CardAddParams {
                project: project.into(),
                title: title.into(),
                body: body.filter(|b| !b.trim().is_empty()).map(String::from),
                ..Default::default()
            })
            .await?;
        anyhow::ensure!(!r.path.is_empty(), "card.add 응답에 path가 없다");
        Ok(r.path)
    }

    /// `card.get` 결과(task.md 원문 + 앞머리).
    async fn card_get(&mut self, card: &str) -> Result<Value> {
        self.rpc::<m::CardGet>(CardRefParams { card: card.into() })
            .await
    }

    /// 카드 상세(task.md 원문 + 앞머리).
    pub async fn card_detail(&mut self, card: &str) -> Result<CardDetail> {
        let v = self.card_get(card).await?;
        let stages = v["front"]["path"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let repos = v["front"]["repos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| {
                        let name = r["repo"].as_str().or(r["name"].as_str())?;
                        let branch = r["branch"].as_str().unwrap_or("").trim().to_string();
                        // 비어 있으면 서버가 워크트리를 열 때 쓰는 이름과 같게 보인다.
                        let branch = if branch.is_empty() {
                            format!("jc/{}", card.rsplit('/').next().unwrap_or(card))
                        } else {
                            branch
                        };
                        Some(format!("{name} · {branch}"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(CardDetail {
            path: v["path"].as_str().unwrap_or(card).to_string(),
            markdown: v["markdown"].as_str().unwrap_or("").to_string(),
            stages,
            repos,
        })
    }

    /// 주제의 지난 이벤트(오래된 것부터).
    pub async fn history(&mut self, topics: &[String], limit: u64) -> Result<Vec<EventRow>> {
        Ok(self.history_upto(topics, limit).await?.0)
    }

    /// 주제의 지난 이벤트와, 그것을 읽을 때 서버가 아는 마지막 seq.
    /// 이력은 그 seq까지 빠짐없다(그 뒤는 실시간 이벤트로 잇는다).
    pub async fn history_upto(
        &mut self,
        topics: &[String],
        limit: u64,
    ) -> Result<(Vec<EventRow>, u64)> {
        let page = self
            .rpc::<m::EventsTail>(EventsTailParams {
                topics: Some(topics.to_vec()),
                limit: Some(limit),
                before_seq: None,
            })
            .await?;
        let mut rows = event_rows(&page.events);
        rows.sort_by_key(|r| r.seq);
        let last = rows.last().map(|r| r.seq).unwrap_or(0);
        Ok((rows, page.head_seq.max(last)))
    }

    /// 에이전트 백엔드 설치 상태.
    pub async fn agents(&mut self) -> Result<Vec<AgentInfo>> {
        let v = self.rpc::<m::AgentsList>(NoParams {}).await?;
        Ok(list_of(&v, "agents").iter().map(agent_info).collect())
    }

    /// 봇 정의 목록(이름·에이전트).
    pub async fn bots(&mut self) -> Result<Vec<BotInfo>> {
        let v = self.rpc::<m::BotsList>(NoParams {}).await?;
        Ok(list_of(&v, "bots")
            .iter()
            .map(|b| BotInfo {
                name: b["name"].as_str().unwrap_or("").to_string(),
                agent: b["agent"].as_str().unwrap_or("").to_string(),
                model: b["model"].as_str().unwrap_or("").to_string(),
                agent_name: b["agent_name"].as_str().unwrap_or("").to_string(),
            })
            .collect())
    }

    // ---------- 외부 사이클 ----------

    pub async fn intake_list(&mut self, project: Option<&str>) -> Result<Vec<IntakeItem>> {
        let v = self
            .rpc::<m::IntakeList>(IntakeListParams {
                project: project.map(String::from),
                state: None,
            })
            .await?;
        Ok(list_of(&v, "items")
            .iter()
            .filter_map(|x| serde_json::from_value(x.clone()).ok())
            .collect())
    }

    pub async fn intake_add(&mut self, project: &str, title: &str, body: &str) -> Result<String> {
        let v = self
            .rpc::<m::IntakeAdd>(IntakeAddParams {
                project: project.into(),
                title: title.into(),
                body: Some(body.into()),
                source: Some("memo".into()),
                from: Some("나".into()),
                ..Default::default()
            })
            .await?;
        Ok(v["id"].as_str().unwrap_or("").to_string())
    }

    /// 카드로 만들거나(`brief`가 카드 본문) 보관한다. 카드면 경로를 돌려준다.
    /// 끝 조건(`done_when`)은 아직 화면에서 받지 않는다.
    pub async fn intake_triage(
        &mut self,
        id: &str,
        decision: &str,
        title: Option<&str>,
        brief: Option<&str>,
    ) -> Result<Option<String>> {
        let v = self
            .rpc::<m::IntakeTriage>(IntakeTriageParams {
                id: id.into(),
                decision: Some(decision.into()),
                title: title.map(String::from),
                brief: brief.map(String::from),
                done_when: None,
                note: None,
            })
            .await?;
        Ok(v["card"].as_str().map(String::from))
    }

    pub async fn intake_close(&mut self, id: &str) -> Result<()> {
        self.rpc::<m::IntakeClose>(IntakeCloseParams {
            id: id.into(),
            note: None,
        })
        .await?;
        Ok(())
    }

    pub async fn intake_reply(&mut self, id: &str, text: &str) -> Result<()> {
        self.rpc::<m::IntakeReply>(IntakeReplyParams {
            id: id.into(),
            text: text.into(),
        })
        .await?;
        Ok(())
    }

    pub async fn connectors(&mut self) -> Result<Vec<ConnectorInfo>> {
        let v = self.rpc::<m::ConnectorsList>(NoParams {}).await?;
        Ok(list_of(&v, "connectors")
            .iter()
            .map(|c| ConnectorInfo {
                name: c["name"].as_str().unwrap_or("").to_string(),
                project: c["project"].as_str().unwrap_or("").to_string(),
                preset: c["preset"].as_str().unwrap_or("").to_string(),
                enabled: c["enabled"].as_bool().unwrap_or(true),
                can_reply: !c["reply"].is_null(),
                status: if c["status"].is_null() {
                    None
                } else if c["status"]["ok"].as_bool() == Some(true) {
                    Some((
                        true,
                        format!("새 항목 {}개", c["status"]["added"].as_u64().unwrap_or(0)),
                    ))
                } else {
                    let st = &c["status"];
                    Some((
                        false,
                        crate::view_model::connector_error_text(
                            st["kind"].as_str(),
                            st["command"].as_str(),
                            st["error"].as_str().unwrap_or("실패"),
                        ),
                    ))
                },
            })
            .collect())
    }

    /// 커넥터 프리셋들(입력 칸 이름과 설명).
    pub async fn connector_presets(&mut self) -> Result<Vec<PresetInfo>> {
        let v = self.rpc::<m::ConnectorsPresets>(NoParams {}).await?;
        Ok(list_of(&v, "presets")
            .iter()
            .map(PresetInfo::from)
            .collect())
    }

    pub async fn connector_save(
        &mut self,
        name: &str,
        project: &str,
        preset: &str,
        fields: Value,
    ) -> Result<()> {
        self.rpc::<m::ConnectorsSave>(ConnectorsSaveParams {
            name: name.into(),
            project: project.into(),
            preset: preset.into(),
            fields: match fields {
                Value::Object(m) => Some(m),
                _ => None,
            },
        })
        .await?;
        Ok(())
    }

    pub async fn connector_remove(&mut self, name: &str) -> Result<()> {
        self.rpc::<m::ConnectorsRemove>(ConnectorNameParams { name: name.into() })
            .await?;
        Ok(())
    }

    /// 동기화. 돌려주는 값은 (새 항목 수, 오류들).
    pub async fn connector_sync(&mut self, name: Option<&str>) -> Result<(u64, Vec<String>)> {
        let v = self
            .rpc::<m::ConnectorsSync>(ConnectorsSyncParams {
                name: name.map(String::from),
            })
            .await?;
        let mut added = 0;
        let mut errs = vec![];
        for r in list_of(&v, "results") {
            added += r["added"].as_u64().unwrap_or(0);
            if let Some(e) = r["error"].as_str() {
                let why = crate::view_model::connector_error_text(
                    r["kind"].as_str(),
                    r["command"].as_str(),
                    e,
                );
                errs.push(format!("{} · {why}", r["name"].as_str().unwrap_or("?")));
            }
        }
        Ok((added, errs))
    }

    pub async fn connector_test(&mut self, name: &str) -> Result<Vec<String>> {
        let v = self
            .rpc::<m::ConnectorsTest>(ConnectorNameParams { name: name.into() })
            .await?;
        Ok(list_of(&v, "tools")
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect())
    }

    /// 서버가 쓰는 워크스페이스 절대 경로.
    pub async fn workspace(&mut self) -> Result<PathBuf> {
        let v = self.rpc::<m::ServerInfo>(NoParams {}).await?;
        v["workspace"]
            .as_str()
            .map(PathBuf::from)
            .context("server.info에 workspace가 없다")
    }

    pub async fn resolve_permission(&mut self, seq: u64, allow: bool, message: &str) -> Result<()> {
        self.rpc::<m::PermissionResolve>(PermissionResolveParams {
            request_seq: seq,
            allow,
            message: Some(message.into()),
        })
        .await?;
        Ok(())
    }

    /// 워커를 띄우고 인스턴스 id를 돌려준다.
    pub async fn start_worker(
        &mut self,
        project: &str,
        card: &str,
        agent: Option<&str>,
    ) -> Result<String> {
        self.start_bot(project, card, "worker", agent).await
    }

    /// 카드 대화에 다른 봇(리뷰어·리서처 등)을 부른다.
    pub async fn start_bot(
        &mut self,
        project: &str,
        card: &str,
        bot: &str,
        agent: Option<&str>,
    ) -> Result<String> {
        let v = self
            .rpc::<m::InstanceStart>(InstanceStartParams {
                role: Some(Role::Worker),
                project: project.into(),
                card: Some(card.into()),
                bot: Some(bot.into()),
                agent: agent.map(String::from),
                ..Default::default()
            })
            .await?;
        Ok(v["instance"]["id"].as_str().unwrap_or("").to_string())
    }

    /// 연결이 살아 있는가(끊기면 구독 스레드가 다시 붙는다).
    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    pub async fn card_markdown(&mut self, card: &str) -> Result<String> {
        let v = self.card_get(card).await?;
        Ok(v["markdown"].as_str().unwrap_or("").to_string())
    }
}

/// 열린 모양 결과의 목록 칸(없으면 빈 목록).
fn list_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// `agents.list`의 한 줄. 일반 ACP 줄은 봇·화면 이름·명령을 함께 가진다.
pub fn agent_info(a: &Value) -> AgentInfo {
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
    AgentInfo {
        name: a["agent"]
            .as_str()
            .or_else(|| a["name"].as_str())
            .unwrap_or("")
            .to_string(),
        installed: a["available"].as_bool().unwrap_or(false),
        version: s("version"),
        detail: a["binary"]
            .as_str()
            .or_else(|| a["error"].as_str())
            .unwrap_or("")
            .to_string(),
        bot: s("bot"),
        title: s("name"),
        command: a["command"]
            .as_array()
            .map(|c| {
                c.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default(),
    }
}

/// 연결이 끊겨 난 오류인가(다시 붙어 볼 만한가). 서버 거절·시간 초과는 아니다.
/// 오류 글이 아니라 사슬 안의 `jc_rpc::ClientError`를 본다.
pub fn connection_lost(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<ClientError>()
            .is_some_and(ClientError::is_connection_lost)
    })
}

/// 서버 오류 객체(거절·서버 오류). 연결 오류 등 다른 오류면 `None`.
pub fn rpc_error(e: &anyhow::Error) -> Option<jc_core::proto::RpcError> {
    e.chain()
        .find_map(|c| c.downcast_ref::<ClientError>())
        .and_then(ClientError::rpc)
        .cloned()
}

/// 서버 거절이면 (이유, 메시지). 연결 오류 등 다른 오류면 `None`.
pub fn refusal(e: &anyhow::Error) -> Option<(Option<String>, String)> {
    let rpc = e
        .chain()
        .find_map(|c| c.downcast_ref::<ClientError>())
        .and_then(ClientError::rpc)?;
    Some((rpc.reason().map(|r| r.to_string()), rpc.message.clone()))
}

/// 종료 조건 때문에 단계를 옮기지 못한 거절(`exit_unmet`)이면 (단계, 확인한 조건 줄).
/// 다른 오류면 `None`. 줄은 거절의 `data.results`다(모양이 어긋난 줄은 건너뛴다).
pub fn exit_unmet(e: &anyhow::Error) -> Option<(String, Vec<ExitCondition>)> {
    let rpc = e
        .chain()
        .find_map(|c| c.downcast_ref::<ClientError>())
        .and_then(ClientError::rpc)?;
    if rpc.reason() != Some(jc_core::proto::Reason::ExitUnmet) {
        return None;
    }
    let data = rpc.data.as_ref()?;
    let stage = data["stage"].as_str().unwrap_or("").to_string();
    let rows = data["results"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| serde_json::from_value(r.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    Some((stage, rows))
}

/// 구독 알림에서 이벤트를 꺼낸다. 다른 알림이면 `None`.
fn event_of_note(n: &Value) -> Option<EventRow> {
    if n["method"].as_str() != Some(jc_core::proto::method::EVENTS_EVENT) {
        return None;
    }
    serde_json::from_value(n["params"]["event"].clone()).ok()
}

/// 결과의 이벤트 줄들. 모양이 어긋난 줄은 건너뛴다.
fn event_rows(events: &[Value]) -> Vec<EventRow> {
    events
        .iter()
        .filter_map(|x| serde_json::from_value(x.clone()).ok())
        .collect()
}

/// 사람 답을 기다리는 권한 요청인가. 정책이 바로 허용한 요청(`mode: auto_allow`)은 아니다:
/// 서버가 요청과 해결을 따로 남기므로 그 사이에 잠깐 받은함에 보일 수 있었다.
/// 모양이 어긋난 옛 줄은 사람에게 보인다(놓치는 것보다 낫다).
pub fn needs_human(e: &EventRow) -> bool {
    e.kind == kind::PERMISSION_REQUESTED
        && e.body_as::<PermissionRequested>()
            .is_none_or(|p| p.needs_human())
}

/// 이벤트 묶음에서 아직 답이 없고 사람을 기다리는 권한 요청.
pub fn pending_from_rows(rows: &[EventRow]) -> Vec<EventRow> {
    let resolved: std::collections::HashSet<u64> = rows
        .iter()
        .filter(|r| r.kind == kind::PERMISSION_RESOLVED)
        .filter_map(|r| r.body["request_seq"].as_u64())
        .collect();
    rows.iter()
        .filter(|r| needs_human(r) && !resolved.contains(&r.seq))
        .cloned()
        .collect()
}

/// 두 목록을 seq로 합친다(중복 없이, seq 순).
pub fn merge_pending(mut a: Vec<EventRow>, b: Vec<EventRow>) -> Vec<EventRow> {
    for r in b {
        if !a.iter().any(|x| x.seq == r.seq) {
            a.push(r);
        }
    }
    a.sort_by_key(|r| r.seq);
    a
}

/// `project/p/card/c` → `work/p/c`. 카드 주제가 아니면 주제 그대로.
pub fn card_path_from_topic(topic: &str) -> String {
    jc_core::topic::card_rel_from_topic(topic).unwrap_or_else(|| topic.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: u64, topic: &str, kind: &str, body: Value) -> EventRow {
        EventRow {
            seq,
            ts: 0,
            topic: topic.to_string(),
            kind: kind.to_string(),
            body,
        }
    }

    fn board() -> Board {
        Board::new_for_bench()
    }

    #[test]
    fn agent_rows_keep_acp_bot_fields() {
        let a = agent_info(
            &json!({"agent":"codex","protocol":"acp","binary":"/u/codex-acp",
            "available":true,"version":"codex-acp 0.1.0"}),
        );
        assert_eq!(
            (a.name.as_str(), a.installed, a.bot.as_str()),
            ("codex", true, "")
        );
        assert_eq!(a.detail, "/u/codex-acp");
        let g = agent_info(&json!({"agent":"acp","bot":"gem","name":"Gemini CLI",
            "command":["gemini","--experimental-acp"],"binary":null,"available":false,
            "error":"gemini 실행 파일을 찾을 수 없다"}));
        assert_eq!(g.name, "acp");
        assert_eq!(g.bot, "gem");
        assert_eq!(g.title, "Gemini CLI");
        assert_eq!(g.command, "gemini --experimental-acp");
        assert!(!g.installed);
        assert!(g.detail.contains("찾을 수 없다"));
    }

    #[test]
    fn applies_card_lifecycle() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A","title":"로그인","project":"api","path":["refine","implement"]}),
        ));
        assert_eq!(b.snapshot.cards.len(), 1);
        let c = &b.snapshot.cards[0];
        assert_eq!(c.stage, "refine");
        assert_eq!(c.status, "idle");
        assert_eq!(c.path, "work/api/c1");
        // 중복 생성은 무시
        b.apply(&ev(
            2,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A"}),
        ));
        assert_eq!(b.snapshot.cards.len(), 1);
        // 단계/상태 변화
        b.apply(&ev(
            3,
            "project/api/card/c1",
            "card.stage_changed",
            json!({"from":"refine","to":"implement","source":"rpc"}),
        ));
        assert_eq!(b.snapshot.cards[0].stage, "implement");
        b.apply(&ev(
            4,
            "project/api/card/c1",
            "card.status_changed",
            json!({"from":"idle","to":"working"}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "working");
    }

    /// PR 이벤트가 카드의 PR을 고친다. 목록이 이미 반영한 것보다 오래된 줄은 되돌리지 않는다.
    #[test]
    fn applies_pr_events_in_order() {
        let mut b = board();
        let t = "project/api/card/c1";
        b.apply(&ev(
            1,
            t,
            "card.created",
            json!({"id":"01A","title":"로그인","project":"api","path":["pr"]}),
        ));
        let opened = json!({"number":7,"url":"https://github.com/o/r/pull/7","branch":"jc/c1",
            "base":"main","repo":"app","draft":false});
        b.apply(&ev(2, t, "card.pr_opened", opened.clone()));
        let pr = b.snapshot.cards[0].pr.clone().unwrap();
        assert_eq!((pr.number, pr.checks), (7, None));
        let st = json!({"number":7,"url":"https://github.com/o/r/pull/7","state":"open",
            "draft":false,"checks":{"passing":2,"failing":0,"pending":0},"review":"","mergeable":""});
        b.apply(&ev(3, t, "card.pr_status", st));
        assert_eq!(
            b.snapshot.cards[0]
                .pr
                .as_ref()
                .unwrap()
                .checks
                .unwrap()
                .passing,
            2
        );
        // 다시 온 옛 줄(구독 재전송)은 상태를 지우지 않는다.
        b.apply(&ev(2, t, "card.pr_opened", opened));
        let pr = b.snapshot.cards[0].pr.clone().unwrap();
        assert_eq!((pr.seq, pr.checks.unwrap().passing), (3, 2));
        // 목록 줄의 `pr`을 읽는다.
        let row = json!({"path":"work/api/c2","id":"02","pr":{"number":3,"url":"u","state":"merged","seq":9}});
        let c = Card::try_from(&row).unwrap();
        assert_eq!(c.pr.unwrap().state, jc_core::proto::PrState::Merged);
        let c = Card::try_from(&json!({"path":"work/api/c3","pr":null})).unwrap();
        assert!(c.pr.is_none());
    }

    #[test]
    fn stages_and_columns() {
        let mut s = BoardSnapshot::default();
        for (id, stage, project) in [
            ("a", "refine", "api"),
            ("b", "implement", "api"),
            ("c", "refine", "web"),
        ] {
            s.cards.push(Card {
                path: format!("work/{project}/{id}"),
                id: id.into(),
                title: id.into(),
                project: project.into(),
                stage: stage.into(),
                status: "idle".into(),
                last: None,
                pr: None,
            });
        }
        assert_eq!(s.stages(Some("api")), vec!["refine", "implement"]);
        assert_eq!(s.stages(None), vec!["refine", "implement"]);
        assert_eq!(s.stage_cards(Some("api"), "refine").len(), 1);
        assert_eq!(s.stage_cards(None, "refine").len(), 2);
        assert!(s.card_by_path("work/api/a").is_some());
    }

    /// 서버가 쓰는 `instance.started` 본문. `project`는 새로 더한 칸이다(예전 줄에는 없다).
    fn started(id: &str, role: &str, card: Option<&str>, project: Option<&str>) -> Value {
        let mut b = json!({"instance":id,"role":role,"bot":role,"bot_model":null,
            "session_id":"s","pid":1,"agent":"omp","protocol":"acp","cwd":"/w",
            "card":card,"policy":null});
        if let Some(p) = project {
            b["project"] = json!(p);
        }
        b
    }

    /// 실시간 `instance.started`가 프로젝트를 채운다. 예전 줄은 카드 경로나 주제에서 읽는다.
    #[test]
    fn started_instances_know_their_project() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api",
            "instance.started",
            started("o-1", "orchestrator", None, Some("api")),
        ));
        b.apply(&ev(
            2,
            "project/web/card/c1",
            "instance.started",
            started("w-1", "worker", Some("work/web/c1"), None),
        ));
        b.apply(&ev(
            3,
            "project/docs",
            "instance.started",
            started("o-2", "orchestrator", None, None),
        ));
        let p = |id: &str| {
            b.snapshot
                .instances
                .iter()
                .find(|i| i.id == id)
                .map(|i| (i.project.clone(), i.is_orchestrator()))
        };
        assert_eq!(p("o-1"), Some(("api".into(), true)));
        assert_eq!(p("w-1"), Some(("web".into(), false)));
        assert_eq!(p("o-2"), Some(("docs".into(), true)));
    }

    #[test]
    fn instances_track_state() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api/card/c1",
            "instance.started",
            started("i1", "worker", Some("work/api/c1"), Some("api")),
        ));
        assert_eq!(b.snapshot.instances[0].agent, "omp");
        assert_eq!(b.snapshot.instances[0].state, "starting");
        assert!(b.snapshot.instances[0].is_active());
        assert!(!b.snapshot.instances[0].is_orchestrator());
        b.apply(&ev(
            2,
            "instance/i1",
            "instance.init",
            json!({"instance":"i1"}),
        ));
        assert_eq!(b.snapshot.instances[0].state, "idle");
        b.apply(&ev(
            3,
            "instance/i1",
            "instance.turn_end",
            json!({"instance":"i1","turn":3}),
        ));
        assert_eq!(b.snapshot.instances[0].turns, 3);
        assert_eq!(b.snapshot.instances_of("work/api/c1").len(), 1);
        b.apply(&ev(
            4,
            "instance/i1",
            "instance.exited",
            json!({"instance":"i1"}),
        ));
        assert!(b.snapshot.instances.is_empty());
    }

    #[test]
    fn permission_gate_roundtrip() {
        let mut b = board();
        b.apply(&ev(10, "project/api/card/c1", "permission.requested",
            json!({"instance":"i1","tool":"Bash","input":{"command":"chmod +x x"},"request_seq":10})));
        assert_eq!(b.snapshot.pending_permissions.len(), 1);
        b.apply(&ev(
            11,
            "project/api/card/c1",
            "permission.resolved",
            json!({"request_seq":10,"decision":"allow"}),
        ));
        assert!(b.snapshot.pending_permissions.is_empty());
    }

    #[test]
    fn permission_gate_updates_card_status() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A","title":"t","project":"api","path":["implement"]}),
        ));
        b.apply(&ev(
            2,
            "project/api/card/c1",
            "card.blocked_on_permission",
            json!({"instance":"i1","tool":"Bash","request_seq":9}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "waiting_human");
        b.apply(&ev(
            3,
            "project/api/card/c1",
            "card.permission_resolved",
            json!({"instance":"i1","allow":false,"request_seq":9,"restarted":false}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "blocked");
        b.apply(&ev(
            4,
            "project/api/card/c1",
            "card.permission_resolved",
            json!({"instance":"i1","allow":true,"request_seq":10,"restarted":false}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "working");
    }

    /// 서버와 같은 규칙: 거절이어도 인스턴스를 다시 띄웠으면 working, `to`가 있으면 그 값.
    #[test]
    fn permission_resolved_follows_server_status_rule() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A","title":"t","project":"api","path":["implement"]}),
        ));
        b.apply(&ev(
            2,
            "project/api/card/c1",
            "card.permission_resolved",
            json!({"instance":"i1","allow":false,"request_seq":9,"restarted":true}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "working");
        b.apply(&ev(
            3,
            "project/api/card/c1",
            "card.permission_resolved",
            json!({"instance":"i1","allow":true,"request_seq":10,"restarted":false,"to":"blocked"}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "blocked");
        // 재시작 정리 줄(`{allow:false, source:restart}`)은 blocked.
        b.apply(&ev(
            4,
            "project/api/card/c1",
            "card.permission_resolved",
            json!({"allow":false,"source":"restart"}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "blocked");
        // 다시 온 생성 줄은 상태를 되돌리지 않는다.
        b.apply(&ev(
            5,
            "project/api/card/c1",
            "card.status_changed",
            json!({"from":"blocked","to":"working"}),
        ));
        b.apply(&ev(
            6,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A","title":"t","project":"api","path":["implement"]}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "working");
        // 단계를 옮기면 idle.
        b.apply(&ev(
            7,
            "project/api/card/c1",
            "card.stage_changed",
            json!({"from":"implement","to":"verify","source":"rpc"}),
        ));
        assert_eq!(
            (
                b.snapshot.cards[0].stage.as_str(),
                b.snapshot.cards[0].status.as_str()
            ),
            ("verify", "idle")
        );
    }

    #[test]
    fn replayed_events_are_not_duplicated() {
        let mut b = board();
        let req = ev(
            5,
            "project/api/card/c1",
            "permission.requested",
            json!({"instance":"i1","tool":"Bash"}),
        );
        let msg = ev(6, "project/api", "msg.ask", json!({"text":"?"}));
        b.apply(&req);
        b.apply(&msg);
        // 꼬리에 있던 것이 구독으로 다시 온다.
        b.apply(&req);
        b.apply(&msg);
        assert_eq!(b.snapshot.pending_permissions.len(), 1);
        assert_eq!(b.snapshot.messages.len(), 1);
        assert_eq!(b.snapshot.recent.len(), 2);
    }

    /// 정책이 바로 허용한 요청은 받은함·권한 대기에 들어가지 않는다.
    #[test]
    fn auto_allowed_requests_never_wait() {
        let req = |seq: u64, mode: &str| {
            ev(
                seq,
                "project/api/card/c1",
                "permission.requested",
                json!({"instance":"w-1","tool":"Read","tool_use_id":"t","input":{},"mode":mode}),
            )
        };
        let mut b = board();
        b.apply(&req(1, "auto_allow"));
        b.apply(&req(2, "ask_human"));
        let seqs = |v: &[EventRow]| v.iter().map(|r| r.seq).collect::<Vec<_>>();
        assert_eq!(seqs(&b.snapshot.pending_permissions), vec![2]);
        let rows = vec![req(1, "auto_allow"), req(2, "ask_human")];
        assert_eq!(seqs(&pending_from_rows(&rows)), vec![2]);
        let snap = BoardSnapshot::from_tail(vec![], vec![], vec![], 2, vec![], rows);
        assert_eq!(seqs(&snap.pending_permissions), vec![2]);
        // 어디서 들어왔든 받은함은 사람을 기다리는 것만 보인다.
        let s = BoardSnapshot {
            pending_permissions: vec![req(1, "auto_allow"), req(2, "ask_human")],
            ..Default::default()
        };
        let inbox = crate::view_model::inbox(&s);
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].event().seq, 2);
    }

    #[test]
    fn pending_rows_merge_by_seq() {
        let rows = vec![
            ev(1, "a", "permission.requested", json!({})),
            ev(2, "a", "permission.requested", json!({})),
            ev(3, "a", "permission.resolved", json!({"request_seq":1})),
        ];
        let p = pending_from_rows(&rows);
        assert_eq!(p.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![2]);
        let older = vec![ev(0, "b", "permission.requested", json!({})), p[0].clone()];
        let m = merge_pending(p, older);
        assert_eq!(m.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![0, 2]);
    }

    #[test]
    fn messages_ignore_auto_reports() {
        let mut b = board();
        b.apply(&ev(
            1,
            "t",
            "msg.report",
            json!({"summary":"x","auto":true}),
        ));
        assert!(b.snapshot.messages.is_empty());
        b.apply(&ev(2, "t", "msg.report", json!({"summary":"real"})));
        b.apply(&ev(
            3,
            "t",
            "msg.report_done",
            json!({"status":"done","summary":"ok"}),
        ));
        assert_eq!(b.snapshot.messages.len(), 2);
    }

    /// 같은 이벤트를 스냅숏(`from_tail`)으로 받든 실시간(`apply`)으로 받든 대화·미리보기가 같다.
    #[test]
    fn snapshot_and_live_agree() {
        let card = Card {
            path: "work/p/c1".into(),
            id: "c1".into(),
            title: "t".into(),
            project: "p".into(),
            stage: "implement".into(),
            status: "working".into(),
            last: None,
            pr: None,
        };
        let ct = "project/p/card/c1";
        let rows = vec![
            ev(
                1,
                ct,
                "msg.ask",
                json!({"question":"?","actor":{"instance":"w-1"}}),
            ),
            ev(
                2,
                "project/p",
                "instance.wake_digest",
                json!({"events":1,"upto":1}),
            ),
            ev(
                3,
                ct,
                "instance.output",
                json!({"instance":"w-1","bot":"worker","kind":"text","text":"하는 중"}),
            ),
            ev(
                4,
                ct,
                "msg.report",
                json!({"summary":"턴 끝","auto":true,"actor":{"instance":"w-1"}}),
            ),
            ev(
                5,
                ct,
                "card.file_changed",
                json!({"prev_hash":null,"hash":"h","source":"watch"}),
            ),
            ev(
                6,
                "project/p",
                "msg.human",
                json!({"instance":"o-1","text":"봐 줘","from":"human"}),
            ),
        ];
        let snap = BoardSnapshot::from_tail(
            vec![],
            vec![card.clone()],
            vec![],
            6,
            rows.iter().rev().cloned().collect(),
            vec![],
        );
        let mut live = BoardSnapshot {
            cards: vec![card],
            ..Default::default()
        };
        for r in &rows {
            live.apply(r);
        }
        let seqs = |v: &[EventRow]| v.iter().map(|r| r.seq).collect::<Vec<_>>();
        assert_eq!(seqs(&snap.messages), vec![1, 2, 3, 6]);
        assert_eq!(snap.messages, live.messages);
        assert_eq!(snap.cards[0].last.as_ref().map(|l| l.seq), Some(3));
        assert_eq!(snap.cards[0].last, live.cards[0].last);
        assert_eq!(seqs(&snap.recent), seqs(&live.recent));
        // 서버가 준 미리보기가 자동 보고면(예전 서버) 쓰지 않는다.
        let mut auto_last = snap.cards[0].clone();
        auto_last.last = Some(rows[3].clone());
        let s2 = BoardSnapshot::from_tail(vec![], vec![auto_last], vec![], 6, vec![], vec![]);
        assert_eq!(s2.cards[0].last, None);
    }

    /// 사람 승인 대기 확인은 카드마다 마지막 것만 남고, 승인·단계 이동이 지운다.
    /// 꼬리(`from_tail`)로 받든 실시간(`apply`)으로 받든 같다.
    #[test]
    fn gate_checks_track_the_last_waiting_check() {
        let check = |seq, topic: &str, human_ok: bool| {
            ev(
                seq,
                topic,
                "card.exit_checked",
                json!({"stage":"verify","to":"pr","ok":false,"results":[
                    {"kind":"report","report":"done","ok":true,"detail":"done report #1"},
                    {"kind":"human","human":true,"ok":human_ok,"detail":"waiting"}]}),
            )
        };
        let (a, b) = ("project/p/card/a", "project/p/card/b");
        let rows = vec![
            check(1, a, false),
            check(2, b, false),
            // 같은 카드의 새 확인이 앞 것을 바꾼다.
            check(3, a, false),
            ev(
                4,
                b,
                "card.approved",
                json!({"stage":"verify","source":"human"}),
            ),
            // 사람 승인은 채웠다: 기다리지 않는다.
            check(5, "project/p/card/c", true),
            ev(6, a, "msg.report", json!({"summary":"x"})),
        ];
        let snap = BoardSnapshot::from_tail(vec![], vec![], vec![], 6, rows.clone(), vec![]);
        let mut live = BoardSnapshot::default();
        for r in &rows {
            live.apply(r);
        }
        let seqs = |v: &[EventRow]| v.iter().map(|r| r.seq).collect::<Vec<_>>();
        assert_eq!(seqs(&snap.gate_checks), vec![3]);
        assert_eq!(snap.gate_checks, live.gate_checks);
        // 단계를 옮기면 지운다. 다시 온 옛 이벤트는 되살리지 않는다.
        live.apply(&ev(
            7,
            a,
            "card.stage_changed",
            json!({"from":"verify","to":"pr"}),
        ));
        live.apply(&check(3, a, false));
        assert!(live.gate_checks.is_empty());
    }

    #[test]
    fn caps_messages() {
        let mut b = board();
        for i in 0..600 {
            b.apply(&ev(
                i + 1,
                "t",
                "msg.report",
                json!({"summary": format!("{i}")}),
            ));
        }
        assert_eq!(b.snapshot.messages.len(), 500);
        assert_eq!(b.snapshot.messages.last().unwrap().seq, 600);
    }

    /// 가짜 서버가 받은 요청들.
    type Seen = std::sync::Arc<std::sync::Mutex<Vec<Value>>>;

    /// 요청마다 `answer`가 돌려주는 프레임들을 차례로 보내는 가짜 서버(연결 하나).
    /// 돌려주는 것은 소켓이 든 임시 폴더, 소켓, 받은 요청들.
    fn fake_server(
        answer: impl Fn(&Value) -> Vec<Value> + Send + 'static,
    ) -> (jc_core::testkit::TempRoot, PathBuf, Seen) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let dir = jc_core::testkit::TempRoot::new("jcd");
        let sock = dir.path().join("s.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let seen: Seen = Default::default();
        let log = seen.clone();
        tokio::spawn(async move {
            let (st, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                let Message::Text(t) = m else { continue };
                let req: Value = serde_json::from_str(&t).unwrap();
                log.lock().unwrap().push(req.clone());
                for f in answer(&req) {
                    if ws.send(Message::text(f.to_string())).await.is_err() {
                        return;
                    }
                }
            }
        });
        (dir, sock, seen)
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// 서버 거절의 `data.reason`이 오류 글에도, 꺼내 볼 수 있는 값에도 남는다.
    #[test]
    fn rpc_error_keeps_reason() {
        rt().block_on(async {
            let (_dir, sock, _) = fake_server(|req| {
                vec![json!({"jsonrpc":"2.0","id":req["id"],"error":{
                    "code":4000,"message":"exit conditions unmet: tests",
                    "data":{"reason":"exit_unmet"}}})]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            let e = b.advance("work/p/c1", "implement").await.unwrap_err();
            let text = format!("{e:#}");
            assert!(text.contains("(exit_unmet)"), "{text}");
            let ce = e
                .downcast_ref::<jc_rpc::ClientError>()
                .expect("ClientError");
            assert_eq!(ce.reason(), Some(jc_core::proto::Reason::ExitUnmet));
            assert!(b.is_connected(), "거절은 연결을 버리지 않는다");
        });
    }

    /// 종료 조건 거절은 오류 글이 아니라 확인한 조건 줄로 꺼낸다.
    #[test]
    fn exit_unmet_refusal_carries_rows() {
        rt().block_on(async {
            let (_dir, sock, seen) = fake_server(|req| {
                vec![json!({"jsonrpc":"2.0","id":req["id"],"error":{
                    "code":4000,"message":"exit conditions of stage verify are not met: human approval: waiting",
                    "data":{"reason":"exit_unmet","stage":"verify","results":[
                        {"kind":"command","command":"cargo test","timeout_sec":600,
                         "ok":true,"exit_code":0,"detail":"exit 0","output":""},
                        {"kind":"human","human":true,"ok":false,
                         "detail":"waiting for human approval (card.approve)"},
                        "모양이 어긋난 줄"]}}})]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            let e = b.advance("work/p/c1", "verify").await.unwrap_err();
            let (stage, rows) = exit_unmet(&e).expect("exit_unmet");
            assert_eq!(stage, "verify");
            assert_eq!(rows.len(), 2);
            assert!(rows[0].met());
            assert_eq!(rows[1].kind, "human");
            assert!(!rows[1].met());
            assert_eq!(seen.lock().unwrap()[0]["method"], m::CardAdvance::METHOD.name());
            // 다른 거절은 조건 거절이 아니다.
            let other = anyhow::Error::from(ClientError::Rpc(jc_core::proto::RpcError::refused(
                "stale",
                jc_core::proto::Reason::Stale,
            )));
            assert!(exit_unmet(&other).is_none());
        });
    }

    /// 조건 상태와 승인은 정해진 형으로 오간다(빈 메모는 보내지 않는다).
    #[test]
    fn exit_status_and_approve_are_typed() {
        rt().block_on(async {
            let (_dir, sock, seen) = fake_server(|req| {
                let result = if req["method"] == m::CardExitStatus::METHOD.name() {
                    json!({"path":"work/p/c1","stage":"pr","ok":false,"config":"policy/stages.toml",
                        "conditions":[
                            {"kind":"command","command":"make check","timeout_sec":600,
                             "ok":null,"detail":"not run"},
                            {"kind":"human","human":true,"ok":false,
                             "detail":"waiting for human approval (card.approve)"}]})
                } else {
                    json!({"path":req["params"]["card"],"stage":"pr","seqs":[9]})
                };
                vec![json!({"jsonrpc":"2.0","id":req["id"],"result":result})]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            let st = b.exit_status("work/p/c1").await.unwrap();
            assert_eq!(st.stage, "pr");
            assert_eq!(st.conditions.len(), 2);
            assert_eq!(st.conditions[0].ok, None);
            assert_eq!(st.conditions[0].command.as_deref(), Some("make check"));
            assert_eq!(b.approve("work/p/c1", Some("  ")).await.unwrap(), "pr");
            assert_eq!(b.approve("work/p/c1", Some("좋아요")).await.unwrap(), "pr");
            let sent = seen.lock().unwrap().clone();
            assert_eq!(sent[0]["params"], json!({"card":"work/p/c1"}));
            assert_eq!(sent[1]["method"], m::CardApprove::METHOD.name());
            assert_eq!(sent[1]["params"], json!({"card":"work/p/c1"}));
            assert_eq!(
                sent[2]["params"],
                json!({"card":"work/p/c1","note":"좋아요"})
            );
        });
    }

    /// 호출 중에 온 알림은 버리지 않고 다음 `poll`이 돌려준다.
    #[test]
    fn note_during_call_reaches_next_poll() {
        rt().block_on(async {
            let (_dir, sock, _) = fake_server(|req| {
                let ev = json!({"seq":7,"ts":1,"topic":"project/p","kind":"msg.ask",
                    "body":{"question":"?"}});
                vec![
                    json!({"jsonrpc":"2.0","method":jc_core::proto::method::EVENTS_EVENT,"params":{"event":ev}}),
                    json!({"jsonrpc":"2.0","id":req["id"],
                        "result":{"path":"work/p/c1","status":"working","seqs":[8]}}),
                ]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            b.set_status("work/p/c1", "working").await.unwrap();
            let rows = b.poll().await.expect("쌓인 알림");
            assert_eq!(rows.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![7]);
            assert_eq!(b.snapshot().messages.len(), 1);
        });
    }

    /// 끌어 놓기는 화면이 본 단계를 함께 보낸다. 다른 쪽이 먼저 옮겼으면 `stale` 거절이 온다.
    #[test]
    fn stale_drag_is_refused() {
        rt().block_on(async {
            // 서버 쪽 카드는 이미 verify에 있다.
            let (_dir, sock, seen) = fake_server(|req| {
                let p = &req["params"];
                let reply = if p["expect_stage"] == "verify" {
                    json!({"result":{"path":p["card"],"stage":p["to"],"seqs":[3]}})
                } else {
                    json!({"error":{"code":4000,
                        "message":format!("card is at verify (expected {})", p["expect_stage"]),
                        "data":{"reason":"stale"}}})
                };
                let mut f = json!({"jsonrpc":"2.0","id":req["id"]});
                f.as_object_mut()
                    .unwrap()
                    .extend(reply.as_object().unwrap().clone());
                vec![f]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            let e = b
                .move_to_stage("work/p/c1", "implement", "pr")
                .await
                .unwrap_err();
            let ce = e
                .downcast_ref::<jc_rpc::ClientError>()
                .expect("ClientError");
            assert_eq!(ce.reason(), Some(jc_core::proto::Reason::Stale), "{e:#}");
            let sent = seen.lock().unwrap()[0]["params"].clone();
            assert_eq!(
                sent,
                json!({"card":"work/p/c1","to":"pr","expect_stage":"implement"})
            );
            // 지금 단계를 맞게 알면 옮긴다.
            let stage = b.move_to_stage("work/p/c1", "verify", "pr").await.unwrap();
            assert_eq!(stage, "pr");
        });
    }

    /// '다음 단계'도 화면이 본 단계를 함께 보낸다. 다른 쪽이 먼저 옮겼으면 `stale` 거절이 온다.
    #[test]
    fn stale_advance_is_refused() {
        rt().block_on(async {
            // 서버 쪽 카드는 이미 verify에 있다.
            let (_dir, sock, seen) = fake_server(|req| {
                let p = &req["params"];
                let reply = if p["expect_stage"] == "verify" {
                    json!({"result":{"path":p["card"],"stage":"pr","seqs":[3]}})
                } else {
                    json!({"error":{"code":4000,
                        "message":format!("card is at verify (expected {})", p["expect_stage"]),
                        "data":{"reason":"stale"}}})
                };
                let mut f = json!({"jsonrpc":"2.0","id":req["id"]});
                f.as_object_mut()
                    .unwrap()
                    .extend(reply.as_object().unwrap().clone());
                vec![f]
            });
            let mut b = Connection {
                endpoint: Endpoint::Unix(sock),
            }
            .open_rpc()
            .await
            .unwrap();
            let e = b.advance("work/p/c1", "implement").await.unwrap_err();
            let ce = e
                .downcast_ref::<jc_rpc::ClientError>()
                .expect("ClientError");
            assert_eq!(ce.reason(), Some(jc_core::proto::Reason::Stale), "{e:#}");
            let sent = seen.lock().unwrap()[0]["params"].clone();
            assert_eq!(sent, json!({"card":"work/p/c1","expect_stage":"implement"}));
            // 지금 단계를 맞게 알면 옮긴다.
            let stage = b.advance("work/p/c1", "verify").await.unwrap();
            assert_eq!(stage, "pr");
        });
    }

    /// 연결 문제인지는 오류 글이 아니라 형으로 가린다. 예전엔 글에 "연결"·"closed"가 있으면
    /// 멀쩡한 연결을 버렸다(커넥터 "연결 시험 실패", 서버 글의 "closed" 등).
    #[test]
    fn connection_lost_reads_the_error_type() {
        let refused = |msg: &str| {
            anyhow::Error::from(ClientError::Rpc(jc_core::proto::RpcError::refused(
                msg,
                jc_core::proto::Reason::State,
            )))
        };
        assert!(!connection_lost(
            &refused("intake item is closed").context("연결 시험 실패")
        ));
        assert!(!connection_lost(&anyhow::anyhow!("연결 끊김(글만)")));
        assert!(!connection_lost(&anyhow::Error::from(
            ClientError::Timeout {
                method: "card.get".into(),
                after: std::time::Duration::from_secs(1),
            }
        )));
        assert!(connection_lost(
            &anyhow::Error::from(ClientError::Closed).context("보내기 실패")
        ));
        let gone = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert!(connection_lost(&anyhow::Error::from(
            ClientError::Connect {
                endpoint: "/x.sock".into(),
                source: gone,
            }
        )));
    }

    /// 프리셋 칸 이름은 서버가 정한다. 화면은 칸 차례대로 값을 채운다.
    #[test]
    fn preset_fill_uses_server_keys() {
        let p = PresetInfo::from(&json!({"preset":"slack","label":"Slack","fields":[
            {"key":"token","label":"봇 토큰","secret":true},
            {"key":"team_id","label":"워크스페이스 ID"},
            {"key":"channel_id","label":"채널 ID"}]}));
        assert!(p.fields[0].secret && !p.fields[1].secret);
        assert_eq!(
            p.fill(&[" xoxb-1 ", "T1", "C9"]),
            json!({"token":"xoxb-1","team_id":"T1","channel_id":"C9"})
        );
        assert_eq!(
            p.fill(&["x"]),
            json!({"token":"x","team_id":"","channel_id":""})
        );
    }

    /// 알림만 보내고 답하지 않는 서버에서도 RPC는 기한 안에 끝난다.
    #[test]
    fn call_deadline_is_not_reset_by_notifications() {
        rt().block_on(async {
            let dir = jc_core::testkit::TempRoot::new("jcd");
            let sock = dir.path().join("s.sock");
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            tokio::spawn(async move {
                use futures_util::SinkExt;
                use tokio_tungstenite::tungstenite::Message;
                let (st, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
                loop {
                    let n = json!({"jsonrpc":"2.0","method":jc_core::proto::method::EVENTS_EVENT,"params":{"event":{}}});
                    if ws.send(Message::text(n.to_string())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            });
            let conn = Connection {
                endpoint: Endpoint::Unix(sock),
            };
            let mut b = conn.open_rpc().await.unwrap();
            b.timeout = Some(jc_rpc::Timeout::Total(std::time::Duration::from_millis(
                300,
            )));
            let t0 = std::time::Instant::now();
            let r = tokio::time::timeout(std::time::Duration::from_secs(5), b.connector_sync(None))
                .await
                .expect("기한이 알림 때문에 늘어나면 안 된다");
            assert!(r.is_err());
            assert!(t0.elapsed() < std::time::Duration::from_secs(2));
            assert!(!b.is_connected(), "늦은 연결은 버려 다시 열게 한다");
        });
    }

    /// 바깥에서 소켓을 정해 두었으면 찾기 시험은 뜻이 없다.
    fn socket_env_set() -> bool {
        std::env::var_os(jc_rpc::SOCKET_ENV).is_some_and(|v| !v.is_empty())
    }

    /// 경로가 길어 `<ws>/.jadecode/jadecode.sock`을 못 쓰는 워크스페이스는 서버가 해시한 짧은
    /// 소켓에 묶인다. 클라이언트도 그 소켓을 찾아야 한다(예전엔 긴 경로를 그대로 썼다).
    #[test]
    fn discover_long_workspace_finds_hashed_socket() {
        if socket_env_set() {
            return;
        }
        let tmp = jc_core::testkit::TempRoot::new("jcw");
        let ws = tmp.path().join("a".repeat(60)).join("b".repeat(60));
        jc_core::Workspace::init(&ws, "long").unwrap();
        let inside = ws.join(".jadecode/jadecode.sock");
        assert!(inside.as_os_str().len() > 100);
        let hashed = jc_core::workspace::default_socket(&ws);
        assert_ne!(hashed, inside, "긴 경로는 해시한 소켓을 쓴다");
        let _ = std::fs::remove_file(&hashed);
        let listener = std::os::unix::net::UnixListener::bind(&hashed).unwrap();
        let c = Connection::discover(Some(&ws)).unwrap();
        assert_eq!(c.endpoint, Endpoint::Unix(hashed.clone()));
        assert!(jc_rpc::probe_alive(&c.endpoint));
        drop(listener);
        let _ = std::fs::remove_file(&hashed);
    }

    /// TCP로 뜬 서버는 `server.json`에 주소와 토큰만 남긴다(`socket`은 빈 글자).
    #[test]
    fn discover_reads_tcp_endpoint_from_server_json() {
        if socket_env_set() {
            return;
        }
        let tmp = jc_core::testkit::TempRoot::new("jcw");
        std::fs::create_dir_all(tmp.path().join(".jadecode")).unwrap();
        std::fs::write(
            tmp.path().join(jc_rpc::SERVER_JSON),
            json!({"pid": 1, "socket": "", "endpoint":
                {"transport": "tcp", "addr": "127.0.0.1:4100", "token": "tok"}})
            .to_string(),
        )
        .unwrap();
        let c = Connection::discover(Some(tmp.path())).unwrap();
        assert_eq!(
            c.endpoint,
            Endpoint::Tcp {
                addr: "127.0.0.1:4100".into(),
                token: "tok".into()
            }
        );
    }

    #[test]
    fn topic_to_path() {
        assert_eq!(card_path_from_topic("project/api/card/c1"), "work/api/c1");
        assert_eq!(card_path_from_topic("global"), "global");
    }
}

#[cfg(test)]
mod handle_tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: u64, topic: &str, kind: &str, body: Value) -> EventRow {
        EventRow {
            seq,
            ts: seq,
            topic: topic.into(),
            kind: kind.into(),
            body,
        }
    }

    /// 화면이 사본을 놓았으면 제자리 반영, 쥐고 있으면 복제. 어느 쪽이든 보드와 같다.
    #[test]
    fn publish_in_place_or_clone_matches_board() {
        let mut b = Board::new_for_bench();
        let mut slot = std::sync::Arc::new(b.snapshot().clone());
        let batches = [
            vec![
                ev(
                    1,
                    "project/a/card/c",
                    "card.created",
                    json!({"id":"1","title":"t","project":"a","path":["refine"]}),
                ),
                ev(2, "project/a/card/c", "msg.ask", json!({"text":"?"})),
            ],
            vec![
                ev(3, "project/a/card/c", "permission.requested", json!({})),
                ev(
                    4,
                    "project/a/card/c",
                    "card.blocked_on_permission",
                    json!({}),
                ),
            ],
            vec![ev(
                5,
                "project/a/card/c",
                "permission.resolved",
                json!({"request_seq":3}),
            )],
        ];
        for (i, rows) in batches.iter().enumerate() {
            for e in rows {
                b.apply(e);
            }
            let held = (i == 1).then(|| slot.clone());
            let before = std::sync::Arc::as_ptr(&slot);
            let in_place = publish(&mut slot, b.snapshot(), rows);
            assert_eq!(in_place, held.is_none());
            assert_eq!(std::sync::Arc::as_ptr(&slot) == before, in_place);
            assert_eq!(
                serde_json::to_value(&*slot).unwrap(),
                serde_json::to_value(b.snapshot()).unwrap()
            );
            if let Some(h) = held {
                // 화면이 쥔 옛 사본은 그대로다.
                assert_eq!(h.recent.len(), 2);
            }
        }
    }

    #[test]
    fn handle_is_cheap_and_shares() {
        let mut s = BoardSnapshot::default();
        for i in 0..1000 {
            s.cards.push(Card {
                path: format!("work/p/c{i}"),
                id: format!("{i:026}"),
                title: format!("카드 {i}"),
                project: "p".into(),
                stage: "구현".into(),
                status: "idle".into(),
                last: None,
                pr: None,
            });
        }
        let h = SnapshotHandle::new(s);
        let h2 = h.clone();
        // 참조만 늘어난다(같은 주소).
        assert!(std::ptr::eq(h.get(), h2.get()));
        assert_eq!(h2.get().cards.len(), 1000);
        // 고쳐야 할 때만 값 사본.
        let mut copy = h.clone_inner();
        copy.cards.clear();
        assert_eq!(h.get().cards.len(), 1000);
    }
}
