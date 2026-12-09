//! 화면이 그리기 전에 데이터를 고르고 묶는 순수 함수들.
//!
//! GPUI 없이 테스트할 수 있도록 화면(`ui`)과 나눴다. 화면은 여기서 나온 값을 그리기만 한다.

use crate::board::{BoardSnapshot, Card, EventRow};
use jc_core::proto::body::{
    CardExitChecked, CardFileInvalid, CardStatusChanged, CardWorktreePreserved,
    CardWorktreeRemoved, CardWorktreeSetup, InstanceFailed, InstanceTurnError, MsgInstruction,
    MsgReply, SetupStep, SharedLink,
};
use jc_core::proto::kind::Group;
use jc_core::proto::params::{CardPrResult, ExitCondition, PrInfo};
use jc_core::proto::{
    kind, CardStatus, CleanupTrigger, Decision, InstanceState, KeepReason, PrState, Role,
    DEFAULT_PATH,
};
use jc_core::proto::{Reason, RpcError};
use jc_core::text::ellipsize;
use jc_rpc::ClientError;
use std::collections::HashSet;
use std::path::Path;

/// 카드가 사람에게 얼마나 급한가(목록 묶음 순서).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Attention {
    /// 승인·답·확인이 필요하다.
    NeedsYou,
    /// 에이전트가 일하는 중.
    Running,
    /// 아무도 일하지 않는다.
    Idle,
    /// 끝남.
    Done,
}

impl Attention {
    pub fn label(self) -> &'static str {
        match self {
            Attention::NeedsYou => "확인 필요",
            Attention::Running => "진행 중",
            Attention::Idle => "대기",
            Attention::Done => "끝남",
        }
    }
}

/// `work/<p>/<c>` → 이벤트 주제 `project/<p>/card/<c>`.
pub fn card_topic(card_path: &str) -> String {
    jc_core::topic::card_topic(card_path)
}

fn topic_is_card(topic: &str, card_path: &str) -> bool {
    jc_core::topic::topic_matches(&card_topic(card_path), topic)
}

/// 카드에 걸린 미해결 권한 요청 수.
pub fn pending_permissions_of(s: &BoardSnapshot, card_path: &str) -> usize {
    s.pending_permissions
        .iter()
        .filter(|p| topic_is_card(&p.topic, card_path))
        .count()
}

pub fn attention(s: &BoardSnapshot, c: &Card) -> Attention {
    let q = open_questions(s);
    let g = gate_waits(s);
    AttentionCtx::new(s, &q, &g).of(c)
}

/// 급한 정도를 가르는 데 필요한 것을 한 번만 모은다.
/// 카드마다 권한·질문 목록을 훑으면 카드 수 × 요청 수만큼 할당했다.
struct AttentionCtx<'a> {
    /// 권한 요청·열린 질문·승인 대기 주제의 마디 앞부분 전부.
    need: HashSet<&'a str>,
    /// 인스턴스가 붙은 카드 경로.
    busy: HashSet<&'a str>,
}

impl<'a> AttentionCtx<'a> {
    fn new(s: &'a BoardSnapshot, questions: &'a [EventRow], gates: &'a [EventRow]) -> Self {
        let topics = s
            .pending_permissions
            .iter()
            .chain(questions.iter())
            .chain(gates.iter())
            .map(|e| e.topic.as_str());
        Self {
            need: topic_prefixes(topics),
            busy: s
                .instances
                .iter()
                .filter_map(|i| i.card.as_deref())
                .collect(),
        }
    }

    fn of(&self, c: &Card) -> Attention {
        let status = CardStatus::parse(&c.status);
        if status == Some(CardStatus::Done) {
            return Attention::Done;
        }
        if matches!(
            status,
            Some(CardStatus::Blocked | CardStatus::WaitingHuman | CardStatus::Failed)
        ) || self.need.contains(card_topic(&c.path).as_str())
        {
            return Attention::NeedsYou;
        }
        if status == Some(CardStatus::Working) || self.busy.contains(c.path.as_str()) {
            return Attention::Running;
        }
        Attention::Idle
    }
}

/// 주제마다 `/` 마디 앞부분을 모두 모은다. `topic_matches(p, t)`는
/// `p`가 이 집합에 있는 것과 같다.
fn topic_prefixes<'a>(topics: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
    let mut set = HashSet::new();
    for t in topics {
        set.insert(t);
        for (i, b) in t.bytes().enumerate() {
            if b == b'/' {
                set.insert(&t[..i]);
            }
        }
    }
    set
}

/// 모든 카드의 급한 정도(카드 경로 → 묶음). 질문 목록을 한 번만 계산한다.
pub fn attention_map(s: &BoardSnapshot) -> std::collections::HashMap<String, Attention> {
    let q = open_questions(s);
    let g = gate_waits(s);
    let ctx = AttentionCtx::new(s, &q, &g);
    s.cards
        .iter()
        .map(|c| (c.path.clone(), ctx.of(c)))
        .collect()
}

/// 목록 보기: 급한 순서로 묶은 카드.
pub fn group_cards(s: &BoardSnapshot, project: Option<&str>) -> Vec<(Attention, Vec<Card>)> {
    let mut groups: Vec<(Attention, Vec<Card>)> = vec![
        (Attention::NeedsYou, vec![]),
        (Attention::Running, vec![]),
        (Attention::Idle, vec![]),
        (Attention::Done, vec![]),
    ];
    let map = attention_map(s);
    for c in &s.cards {
        if let Some(p) = project {
            if c.project != p {
                continue;
            }
        }
        let a = map.get(&c.path).copied().unwrap_or(Attention::Idle);
        if let Some(g) = groups.iter_mut().find(|g| g.0 == a) {
            g.1.push(c.clone());
        }
    }
    for g in &mut groups {
        // 대화가 최근에 오간 카드가 위, 대화가 없으면 최근 카드가 위(ULID는 시간 순이다).
        g.1.sort_by(|a, b| {
            let (ta, tb) = (
                a.last.as_ref().map(|l| l.seq).unwrap_or(0),
                b.last.as_ref().map(|l| l.seq).unwrap_or(0),
            );
            tb.cmp(&ta).then_with(|| b.id.cmp(&a.id))
        });
    }
    groups.retain(|g| !g.1.is_empty());
    groups
}

/// 칸반 열: 기본 단계 순서(`DEFAULT_PATH`)를 먼저, 그 밖의 단계는 등장 순서대로.
pub fn ordered_stages(s: &BoardSnapshot, project: Option<&str>) -> Vec<String> {
    let seen = s.stages(project);
    // 기본 단계는 비어 있어도 열을 보인다(칸반에서 끌어다 놓을 자리).
    let mut out: Vec<String> = DEFAULT_PATH.iter().map(|x| x.to_string()).collect();
    for st in seen {
        if !out.contains(&st) {
            out.push(st);
        }
    }
    if out.is_empty() {
        out = DEFAULT_PATH.iter().map(|x| x.to_string()).collect();
    }
    out
}

/// 사람의 답을 기다리는 질문·올림·오류(뒤에 사람 말이나 그 봇에게 간 답이 없는 것).
pub fn open_questions(s: &BoardSnapshot) -> Vec<EventRow> {
    let mut out: Vec<EventRow> = vec![];
    let mut all: Vec<&EventRow> = s.messages.iter().chain(s.recent.iter()).collect();
    all.sort_by_key(|e| e.seq);
    all.dedup_by_key(|e| e.seq);
    for e in &all {
        match e.kind.as_str() {
            k if kind::group(k) == Group::Question => {
                out.push((*e).clone());
            }
            // 사람이 직접 한 말은 그 주제의 질문을 모두 닫는다(봇이 보낸 예전 `msg.human`은 아니다).
            kind::MSG_HUMAN => {
                if is_human_msg(e) {
                    out.retain(|q| q.topic != e.topic);
                }
            }
            // 봇끼리의 답·지시는 받는 봇(`to`)이 물은 것만 닫는다.
            // 오케스트레이터가 다른 봇에게 지시해도 자기 질문은 열려 있다.
            // 오케스트레이터의 질문은 사람에게 한 것이라 워커의 답으로는 닫히지 않는다.
            kind::MSG_REPLY | kind::MSG_INSTRUCTION => {
                let to = e
                    .body_as::<MsgReply>()
                    .map(|m| m.0.to)
                    .or_else(|| e.body_as::<MsgInstruction>().map(|m| m.0.to));
                if let Some(to) = to {
                    out.retain(|q| {
                        q.topic != e.topic
                            || speaker_of(q).as_deref() != Some(to.as_str())
                            || asked_by_orchestrator(s, q)
                    });
                }
            }
            // 카드가 끝났으면 질문도 닫힌 것으로 본다.
            kind::CARD_STATUS_CHANGED
                if e.body_as::<CardStatusChanged>()
                    .is_some_and(|b| b.to == CardStatus::Done.as_str()) =>
            {
                out.retain(|q| q.topic != e.topic);
            }
            _ => {}
        }
    }
    out
}

/// 오케스트레이터가 한 질문인가: 본문 `actor.role` → 떠 있는 인스턴스의 역할.
fn asked_by_orchestrator(s: &BoardSnapshot, q: &EventRow) -> bool {
    if q.body["actor"]["role"].as_str().map(Role::parse) == Some(Role::Orchestrator) {
        return true;
    }
    speaker_of(q).is_some_and(|i| s.instances.iter().any(|x| x.id == i && x.is_orchestrator()))
}

/// 받은편지함 한 줄.
#[derive(Debug, Clone, PartialEq)]
pub enum InboxItem {
    Permission(EventRow),
    Question(EventRow),
    /// 단계 승인 대기: 사람 승인이 빠져 단계를 넘기지 못한 확인(`card.exit_checked`).
    Gate(EventRow),
}

impl InboxItem {
    pub fn event(&self) -> &EventRow {
        match self {
            InboxItem::Permission(e) | InboxItem::Question(e) | InboxItem::Gate(e) => e,
        }
    }
}

/// 받은편지함: 권한 승인 먼저, 그다음 단계 승인, 질문(최근 것이 위). 정책이 바로 허용한 요청은 뺀다.
pub fn inbox(s: &BoardSnapshot) -> Vec<InboxItem> {
    let mut v: Vec<InboxItem> = s
        .pending_permissions
        .iter()
        .filter(|e| crate::board::needs_human(e))
        .cloned()
        .map(InboxItem::Permission)
        .collect();
    v.extend(gate_waits(s).into_iter().map(InboxItem::Gate));
    let mut q = open_questions(s);
    q.reverse();
    v.extend(q.into_iter().map(InboxItem::Question));
    v
}

// ---------- 단계 종료 조건 ----------

/// 종료 조건 한 줄의 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    Met,
    /// 아직 채우지 못했다(보고·리뷰·승인을 기다린다).
    Unmet,
    /// 명령이 실패했다(종료 코드·시간 초과).
    Failed,
    /// 명령을 이 단계에서 아직 돌리지 않았다('다음 단계'를 누르면 서버가 돌린다).
    NotRun,
}

/// 카드 패널 조건 목록의 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRow {
    pub state: GateState,
    /// 종류 이름(명령·완료 보고·리뷰·사람 승인).
    pub label: String,
    /// 조건 값(명령 글, 리뷰 봇 이름). 없으면 빈 글.
    pub arg: String,
    /// 상태 설명. 서버 설명을 짧게 옮긴다.
    pub detail: String,
    /// 실패한 명령이 남긴 마지막 줄(왜 실패했나). 없으면 빈 글.
    pub output: String,
}

/// 조건 종류 이름.
pub fn gate_label(kind: &str) -> String {
    match kind {
        "command" => "명령".into(),
        "report" => "완료 보고".into(),
        "review" => "리뷰".into(),
        "human" => "사람 승인".into(),
        "skip" => "단계 건너뛰기".into(),
        other => other.to_string(),
    }
}

/// 서버의 명령 결과 글(`exit 1`, `timed out after 600s`, `failed to start: …`, `wait failed: …`,
/// `killed by signal`)을 짧은 한국어로. 셋업 명령과 단계 조건이 함께 쓴다. 모르는 모양이면 `None`.
pub fn run_result_text(detail: &str) -> Option<String> {
    let d = detail.trim();
    if let Some(n) = d.strip_prefix("exit ").filter(|n| n.parse::<i64>().is_ok()) {
        return Some(format!("종료 코드 {n}"));
    }
    if let Some(n) = d
        .strip_prefix("timed out after ")
        .and_then(|r| r.strip_suffix('s'))
        .filter(|n| n.parse::<u64>().is_ok())
    {
        return Some(format!("시간 초과({n}초)"));
    }
    if d.starts_with("failed to start") {
        return Some("실행하지 못함".into());
    }
    if d.starts_with("wait failed") {
        return Some("끝을 기다리지 못함".into());
    }
    if d == "killed by signal" {
        return Some("신호로 멈춤".into());
    }
    None
}

/// 명령을 시작하거나 기다리지 못한 까닭. io 오류 종류(`error_kind`)로 만들고, 모르는 종류면
/// 서버의 io 글을 그대로 쓴다. `direct`는 셸 없이 바로 실행한 명령(셋업)이다.
fn spawn_error_text(kind: Option<&str>, detail: &str, direct: bool) -> String {
    match kind {
        Some("not_found") if direct => "명령을 찾지 못했습니다".into(),
        Some("not_found") => "셸이나 작업 폴더를 찾지 못했습니다".into(),
        Some("permission_denied") => "실행 권한이 없습니다".into(),
        _ => ["failed to start: ", "wait failed: "]
            .iter()
            .find_map(|p| detail.trim().strip_prefix(p))
            .unwrap_or("")
            .to_string(),
    }
}

/// 명령 결과 설명. 모르는 모양이면 서버 글을 줄여 그대로 쓴다.
fn command_detail(state: GateState, detail: &str) -> String {
    match state {
        GateState::NotRun => "아직 돌리지 않음".into(),
        GateState::Met => "통과".into(),
        _ => run_result_text(detail).unwrap_or_else(|| ellipsize(detail, 40)),
    }
}

/// 실패한 명령의 이유 한 줄: 출력의 마지막 줄, 없으면 시작·기다리기 실패 까닭.
fn command_output(c: &ExitCondition) -> String {
    let out = c.output.clone().flatten().unwrap_or_default();
    let last = out.lines().rev().map(str::trim).find(|l| !l.is_empty());
    let why = last
        .map(String::from)
        .unwrap_or_else(|| spawn_error_text(c.error_kind.as_deref(), &c.detail, false));
    ellipsize(&why, 80)
}

/// 조건 한 줄을 화면 글로.
pub fn gate_row(c: &ExitCondition) -> GateRow {
    let state = match c.ok {
        Some(true) => GateState::Met,
        Some(false) if c.kind == "command" => GateState::Failed,
        Some(false) => GateState::Unmet,
        None => GateState::NotRun,
    };
    let met = state == GateState::Met;
    let (arg, detail) = match c.kind.as_str() {
        "command" => (
            c.command.clone().unwrap_or_default(),
            command_detail(state, &c.detail),
        ),
        "report" => {
            // 완료 보고가 아니면 상태를 적는다(진행·막힘 보고).
            let arg = match c.report.as_deref().unwrap_or("") {
                "done" => String::new(),
                "progress" => "진행".into(),
                "blocked" => "막힘".into(),
                other => other.to_string(),
            };
            (
                arg,
                if met {
                    "받음".into()
                } else {
                    "아직 없음".into()
                },
            )
        }
        "review" => (
            c.review
                .as_deref()
                .map(|b| bot_look(b).name)
                .unwrap_or_default(),
            if met {
                "받음".into()
            } else {
                "아직 없음".into()
            },
        ),
        "human" => (
            String::new(),
            if met {
                "승인됨".into()
            } else {
                "승인 대기".into()
            },
        ),
        "skip" => (
            c.stage
                .as_deref()
                .map(crate::format::stage_label)
                .unwrap_or_default(),
            "한 단계씩 옮겨야 합니다".into(),
        ),
        _ => (String::new(), ellipsize(&c.detail, 40)),
    };
    let output = if state == GateState::Failed && c.kind == "command" {
        command_output(c)
    } else {
        String::new()
    };
    GateRow {
        state,
        label: gate_label(&c.kind),
        arg,
        detail,
        output,
    }
}

pub fn gate_rows(conds: &[ExitCondition]) -> Vec<GateRow> {
    conds.iter().map(gate_row).collect()
}

/// 카드 패널에 보일 줄. 못 채운 조건이 있으면 채운 줄(둘 이상)은 한 줄 요약으로 접어
/// 패널을 덜 차지한다(`✓ 명령 · 완료 보고`). 요약이 없으면 모든 줄을 그대로 보인다.
pub fn gate_lines(conds: &[ExitCondition]) -> (Option<String>, Vec<GateRow>) {
    let rows = gate_rows(conds);
    let met = rows.iter().filter(|r| r.state == GateState::Met).count();
    if met < 2 || met == rows.len() {
        return (None, rows);
    }
    // 같은 종류는 한 번만 적고 수를 붙인다(`명령 2개`).
    let mut kinds: Vec<(String, usize)> = vec![];
    for r in rows.iter().filter(|r| r.state == GateState::Met) {
        match kinds.iter_mut().find(|(l, _)| *l == r.label) {
            Some((_, n)) => *n += 1,
            None => kinds.push((r.label.clone(), 1)),
        }
    }
    let summary = kinds
        .into_iter()
        .map(|(l, n)| if n > 1 { format!("{l} {n}개") } else { l })
        .collect::<Vec<_>>()
        .join(" · ");
    (
        Some(summary),
        rows.into_iter()
            .filter(|r| r.state != GateState::Met)
            .collect(),
    )
}

/// (채운 조건 수, 전체).
pub fn gate_count(conds: &[ExitCondition]) -> (usize, usize) {
    (conds.iter().filter(|c| c.met()).count(), conds.len())
}

/// '다음 단계' 단추를 어떻게 보이나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvanceGate {
    /// 조건이 없거나 모두 채웠다.
    Open,
    /// 명령만 남았다. 누르면 서버가 명령을 돌려 본다.
    Check,
    /// 명령 말고도 못 채운 조건이 있다(눌러도 거절된다). 남은 조건 수.
    Blocked(usize),
}

pub fn advance_gate(conds: &[ExitCondition]) -> AdvanceGate {
    let unmet: Vec<&ExitCondition> = conds.iter().filter(|c| !c.met()).collect();
    if unmet.is_empty() {
        AdvanceGate::Open
    } else if unmet.iter().all(|c| c.kind == "command") {
        AdvanceGate::Check
    } else {
        AdvanceGate::Blocked(unmet.len())
    }
}

/// 사람 승인이 남았나(승인 단추를 보인다).
pub fn needs_approval(conds: &[ExitCondition]) -> bool {
    conds.iter().any(|c| c.kind == "human" && !c.met())
}

/// `exit_unmet` 거절 안내: 오류 글 대신 못 채운 조건을 적는다.
pub fn refusal_text(stage: &str, rows: &[ExitCondition]) -> String {
    let unmet: Vec<String> = rows
        .iter()
        .filter(|r| !r.met())
        .map(|r| {
            let g = gate_row(r);
            if g.arg.is_empty() {
                format!("{} · {}", g.label, g.detail)
            } else {
                format!("{} {} · {}", g.label, g.arg, g.detail)
            }
        })
        .collect();
    let stage = crate::format::stage_label(stage);
    if unmet.is_empty() {
        format!("{stage} 단계를 넘기지 못했습니다")
    } else {
        format!("{stage} 단계를 넘기지 못했습니다 · {}", unmet.join(", "))
    }
}

// ---------- PR ----------

/// 카드 PR 알약(카드 칸·카드 패널).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrPill {
    /// 열려 있고 체크가 모두 통과(체크가 없어도 막힌 것이 없으니 통과로 본다).
    Passing,
    /// 실패한 체크가 하나라도 있다.
    Failing,
    /// 체크가 도는 중이거나 아직 확인하지 않았다.
    Pending,
    Merged,
    Closed,
}

impl PrPill {
    pub fn label(self) -> &'static str {
        match self {
            PrPill::Passing => "통과",
            PrPill::Failing => "실패",
            PrPill::Pending => "진행 중",
            PrPill::Merged => "병합됨",
            PrPill::Closed => "닫힘",
        }
    }
}

/// PR 상태 → 알약. 병합·닫힘이 먼저, 열려 있으면 실패 → 진행 중 → 통과 순으로 본다.
pub fn pr_pill(p: &PrInfo) -> PrPill {
    match p.state {
        PrState::Merged => PrPill::Merged,
        PrState::Closed => PrPill::Closed,
        PrState::Open => match p.checks {
            None => PrPill::Pending,
            Some(c) if c.failing > 0 => PrPill::Failing,
            Some(c) if c.pending > 0 => PrPill::Pending,
            Some(_) => PrPill::Passing,
        },
    }
}

/// 알약 앞에 보일 번호(`#123`).
pub fn pr_number(p: &PrInfo) -> String {
    format!("#{}", p.number)
}

/// 브라우저로 열 PR 주소. http(s)만 열고(여는 명령에 옵션이나 다른 스킴이 가지 않게) 나머지는 `None`.
pub fn pr_link(p: &PrInfo) -> Option<&str> {
    let u = p.url.trim();
    ((u.starts_with("https://") || u.starts_with("http://")) && !u.chars().any(char::is_whitespace))
        .then_some(u)
}

/// 패널에 보일 설명: 체크 수, 초안, 리뷰.
pub fn pr_hint(p: &PrInfo) -> String {
    let mut parts: Vec<String> = vec![];
    match p.checks {
        None => parts.push("체크 확인 전".into()),
        Some(c) if c.total() == 0 => parts.push("체크 없음".into()),
        Some(c) => {
            let mut v = vec![];
            for (n, what) in [
                (c.passing, "통과"),
                (c.failing, "실패"),
                (c.pending, "진행 중"),
            ] {
                if n > 0 {
                    v.push(format!("{n}개 {what}"));
                }
            }
            parts.push(format!("체크 {}", v.join(" · ")));
        }
    }
    if p.draft && p.state.is_open() {
        parts.push("초안".into());
    }
    match p.review.as_str() {
        "APPROVED" => parts.push("리뷰 승인".into()),
        "CHANGES_REQUESTED" => parts.push("수정 요청".into()),
        "REVIEW_REQUIRED" => parts.push("리뷰 기다림".into()),
        _ => {}
    }
    parts.join(" · ")
}

/// PR 단추를 보이나: PR이 없거나 병합·닫혀 새로 열 수 있을 때.
pub fn can_open_pr(pr: Option<&PrInfo>) -> bool {
    pr.is_none_or(|p| !p.state.is_open())
}

/// 확인 칸에 미리 채울 제목(카드 제목).
pub fn pr_title_default(card_title: &str) -> String {
    card_title.trim().to_string()
}

/// `card.pr_open` 답 알림.
pub fn pr_opened_text(r: &CardPrResult) -> String {
    if r.existing {
        format!("이미 열린 PR이 있습니다 · {}", pr_number(&r.pr))
    } else {
        format!("PR을 열었습니다 · {}", pr_number(&r.pr))
    }
}

/// PR을 열지 못한 이유(서버 거절 이유 → 사람이 할 일). 도구 출력은 마지막 줄만 붙인다.
pub fn pr_refusal_text(r: &RpcError) -> String {
    let detail = r.message.trim();
    match r.reason().as_ref().map(Reason::as_str) {
        Some("no_commits") if detail.contains("커밋하지 않은") => {
            "PR에 올릴 커밋이 없습니다 · 커밋하지 않은 변경이 있으니 먼저 커밋해 주세요".into()
        }
        Some("no_commits") => {
            "PR에 올릴 커밋이 없습니다 · 워커가 커밋한 뒤 다시 눌러 주세요".into()
        }
        Some("no_repo") => "이 카드에는 레포 워크트리가 없습니다 · 워커를 시작하면 열립니다".into(),
        Some("gh_missing") => {
            "gh를 찾지 못했습니다 · gh를 설치하고 `gh auth login`을 해 주세요".into()
        }
        Some("push_failed") => with_tail("브랜치를 올리지 못했습니다", &tool_tail(r)),
        Some("gh_failed") => with_tail("gh가 실패했습니다", &tool_tail(r)),
        _ => match timeout_text(r) {
            Some(t) => format!("PR을 열지 못했습니다 · {t}"),
            None => with_tail("PR을 열지 못했습니다", &last_line(detail)),
        },
    }
}

/// 커넥터 실패(거절 `data.kind`·상태의 `kind`)를 한국어로. 종류가 없는 예전 서버면 원문.
pub fn connector_error_text(kind: Option<&str>, command: Option<&str>, raw: &str) -> String {
    let cmd = command.filter(|c| !c.is_empty()).unwrap_or("MCP 서버");
    let raw = raw.trim();
    match kind.unwrap_or("") {
        "not_found" if cmd == "npx" => "npx 명령을 찾지 못했습니다 · Node.js를 설치하세요".into(),
        "not_found" => format!("{cmd} 명령을 찾지 못했습니다"),
        "permission_denied" => format!("{cmd} 실행 권한이 없습니다"),
        "spawn_failed" => format!("{cmd} 명령을 실행하지 못했습니다"),
        "timeout" => "MCP 서버가 답하지 않았습니다(시간 초과)".into(),
        "closed" => "MCP 서버가 답 없이 끝났습니다".into(),
        "mcp_error" => with_tail(
            "MCP 서버 오류",
            raw.split_once("MCP 오류: ").map(|(_, t)| t).unwrap_or(raw),
        ),
        "tool_failed" => match raw.split_once(" 실패: ") {
            Some((tool, why)) => with_tail(&format!("도구 {tool} 실패"), &last_line(why)),
            None => with_tail("도구가 실패했습니다", &last_line(raw)),
        },
        _ => ellipsize(raw, 160),
    }
}

/// 앱 안 동작(서비스·업데이트·폴더 열기) 실패 → `{무엇} · {까닭}`. `chain`은 오류 사슬
/// (바깥부터). 맨 바깥과 맨 안쪽 원인의 마지막 줄만 쓴다(사슬 전체는 로그로).
pub fn local_error_text(what: &str, chain: &[String]) -> String {
    let mut parts: Vec<String> = vec![];
    for c in [chain.first(), chain.last().filter(|_| chain.len() > 1)]
        .into_iter()
        .flatten()
    {
        // 머리(`… 실패`)는 두고, 도구 출력은 마지막 줄만.
        let p = polite(c);
        let t = match p.split_once(" · ") {
            Some((h, r)) => with_tail(h, &last_line(r)),
            None => last_line(&p),
        };
        if !t.is_empty() && !parts.contains(&t) {
            parts.push(t);
        }
    }
    with_tail(what, &parts.join(" · "))
}

/// 바깥 명령을 띄우지 못한 io 오류의 한국어 까닭.
pub fn spawn_io_text(cmd: &str, e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::NotFound => format!("{cmd} 명령을 찾지 못했습니다"),
        K::PermissionDenied => format!("{cmd} 실행 권한이 없습니다"),
        _ => format!("{cmd} 명령을 실행하지 못했습니다 · {e}"),
    }
}

/// 서비스 코드(CLI와 같이 씀)의 `-다` 말끝을 앱 말투(`-습니다`)로, `실패: `·`없다: ` 같은
/// 쌍점은 ` · `로 바꾼다. 도구 출력은 건드리지 않는다.
pub fn polite(s: &str) -> String {
    const ENDS: &[(&str, &str)] = &[
        ("지원하지 않는다", "지원하지 않습니다"),
        ("수 없다", "수 없습니다"),
        ("아니다", "아닙니다"),
        ("남겨 두었다", "남겨 두었습니다"),
        ("확인하라", "확인하세요"),
        ("여야 한다", "여야 합니다"),
        ("멈춘다", "멈춥니다"),
        ("이 없다", "이 없습니다"),
        ("가 없다", "가 없습니다"),
    ];
    let s = s.trim();
    // 파일 일(`만들 수 없다: <경로>`)은 무엇을 못 했는지 앞에.
    for (verb, obj) in [
        ("만들", "폴더를"),
        ("쓸", "파일을"),
        ("읽을", "파일을"),
        ("지울", "파일을"),
        ("옮길", "파일을"),
        ("비울", "파일을"),
    ] {
        if let Some(path) = s.strip_prefix(&format!("{verb} 수 없다: ")) {
            return format!("{obj} {verb} 수 없습니다 · {path}");
        }
    }
    let mut out = s.to_string();
    for (from, to) in ENDS {
        // 말끝 자리(글 끝, 쌍점, 괄호, 마침표 앞)에서만 바꾼다.
        for tail in ["", ":", " (", "(", ")", "."] {
            let pat = format!("{from}{tail}");
            if tail.is_empty() {
                if let Some(head) = out.strip_suffix(from) {
                    out = format!("{head}{to}");
                }
            } else {
                out = out.replace(&pat, &format!("{to}{tail}"));
            }
        }
    }
    // 앞의 한국어 머리와 뒤 까닭을 잇는 첫 쌍점만 바꾼다.
    for head in ["실패: ", "습니다: ", "): "] {
        if let Some(i) = out.find(head) {
            let cut = i + head.len() - 2;
            out = format!("{} · {}", &out[..cut], &out[cut + 2..]);
            break;
        }
    }
    out
}

/// 업데이트 확인(`curl -f`)이 실패한 까닭. `code`는 curl 종료 코드(신호로 끝나면 `None`).
pub fn update_check_error_text(code: Option<i32>, stderr: &str) -> String {
    const NET: &str = "인터넷 연결을 확인하세요";
    match code {
        Some(6) => format!("GitHub 주소를 찾지 못했습니다 · {NET}"),
        Some(7) => format!("GitHub에 연결하지 못했습니다 · {NET}"),
        Some(22) => {
            // `The requested URL returned error: 403`
            let http = stderr
                .rsplit(':')
                .next()
                .map(str::trim)
                .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()));
            match http {
                Some("403") | Some("429") => {
                    "GitHub가 요청을 막았습니다(요청 한도) · 잠시 뒤 다시 확인하세요".into()
                }
                Some(h) => format!("GitHub가 요청을 거절했습니다(HTTP {h})"),
                None => "GitHub가 요청을 거절했습니다".into(),
            }
        }
        Some(28) => "GitHub가 10초 안에 답하지 않았습니다".into(),
        Some(35) | Some(60) => "보안 연결(TLS)을 맺지 못했습니다".into(),
        None => "curl이 중간에 끝났습니다".into(),
        Some(c) => with_tail(&format!("curl 종료 코드 {c}"), &last_line(stderr)),
    }
}

fn with_tail(head: &str, tail: &str) -> String {
    if tail.is_empty() {
        head.to_string()
    } else {
        format!("{head} · {}", ellipsize(tail, 120))
    }
}

/// 글의 마지막 빈 줄 아닌 줄.
fn last_line(s: &str) -> String {
    s.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// 바깥 도구(git·gh) 출력의 마지막 줄. 새 서버는 `data.stderr_tail`에, 예전 서버는
/// 메시지(`git push origin b 실패: <stderr>`) 끝에 있다.
fn tool_tail(r: &RpcError) -> String {
    if let Some(t) = r
        .data
        .as_ref()
        .and_then(|d| d.get("stderr_tail"))
        .and_then(|v| v.as_str())
    {
        return t.trim().to_string();
    }
    let m = r.message.trim();
    let after = m.split_once(" 실패: ").map(|(_, t)| t).unwrap_or(m);
    last_line(after)
}

/// 시간 초과(`timeout` 거절, 예전 서버는 `<명령> timed out after <n>s` 글)를 한국어로.
fn timeout_text(r: &RpcError) -> Option<String> {
    let d = r.data.as_ref();
    let (cmd, secs) = match (
        d.and_then(|d| d.get("command")).and_then(|v| v.as_str()),
        d.and_then(|d| d.get("timeout_sec"))
            .and_then(|v| v.as_u64()),
    ) {
        (Some(c), Some(n)) => (c.to_string(), n),
        _ => {
            let (c, rest) = r.message.trim().split_once(" timed out after ")?;
            (c.to_string(), rest.strip_suffix('s')?.parse().ok()?)
        }
    };
    Some(format!("{cmd}가 {secs}초 안에 끝나지 않았습니다"))
}

/// RPC 실패 알림 한 줄(`{무엇} · {까닭}`). 숫자 코드와 영어 이유 이름은 보이지 않는다.
/// 거절 이유·연결 오류는 한국어로 옮기고, 모르는 거절·서버 오류는 서버 메시지만 붙인다.
/// 원문(메서드 이름·serde 글 등)은 부르는 쪽이 로그에 남긴다.
pub fn rpc_error_text(what: &str, e: &anyhow::Error) -> String {
    let why = match e.chain().find_map(|c| c.downcast_ref::<ClientError>()) {
        Some(c) => client_error_text(c),
        None => format!("{e:#}"),
    };
    if why.is_empty() {
        what.to_string()
    } else {
        format!("{what} · {why}")
    }
}

/// 클라이언트 오류 하나의 까닭.
fn client_error_text(c: &ClientError) -> String {
    const AGAIN: &str = "다음 동작 때 다시 붙습니다";
    match c {
        ClientError::Connect { source, .. } => match source.kind() {
            std::io::ErrorKind::NotFound => format!("서버 소켓이 없습니다 · {AGAIN}"),
            std::io::ErrorKind::ConnectionRefused => format!("서버가 응답하지 않습니다 · {AGAIN}"),
            _ => format!("서버에 붙지 못했습니다 · {AGAIN}"),
        },
        ClientError::Closed => format!("서버 연결이 끊겼습니다 · {AGAIN}"),
        ClientError::Timeout { after, .. } => {
            format!("서버가 {}초 안에 답하지 않았습니다", after.as_secs())
        }
        ClientError::Protocol(_) => "서버 답을 읽지 못했습니다 (도움말 → 로그 폴더 열기)".into(),
        ClientError::Rpc(r) => refusal_reason_text(r),
    }
}

/// 서버 거절(`data.reason`)을 한국어로. `data`의 단계·로그 칸이 있으면 붙인다.
/// 이유가 없거나 모르는 이유면 서버 메시지만.
pub fn refusal_reason_text(r: &RpcError) -> String {
    let field = |k: &str| {
        r.data
            .as_ref()
            .and_then(|d| d.get(k))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    };
    let stage = field("stage").map(crate::format::stage_label);
    let msg = ellipsize(&r.message, 160);
    let Some(reason) = r.reason() else {
        // 에이전트를 띄우지 못한 서버 오류는 까닭 이름을 싣는다.
        return field("failure")
            .and_then(|c| driver_failure_text(c, None))
            .unwrap_or(msg);
    };
    match reason {
        Reason::Stale => match stage {
            Some(s) => {
                format!("다른 곳에서 단계가 이미 바뀌었습니다(지금 {s}) · 다시 시도해 주세요")
            }
            None => "다른 곳에서 단계가 이미 바뀌었습니다 · 다시 시도해 주세요".into(),
        },
        Reason::NotOnPath => match stage {
            Some(s) => format!("{s} 단계는 이 카드의 경로에 없습니다"),
            None => "이 카드의 경로에 없는 단계입니다".into(),
        },
        Reason::PathEnd => "마지막 단계입니다".into(),
        Reason::Reserved => "서버만 쓰는 이벤트 종류입니다".into(),
        Reason::HumanOnly => "사람만 할 수 있는 일입니다".into(),
        Reason::Limit => "한도를 넘었습니다".into(),
        Reason::Instance => "봇이 이미 끝났거나 없습니다".into(),
        Reason::Permission => "이미 답했거나 사라진 권한 요청입니다".into(),
        Reason::ExitConfig => format!("설정 파일 오류 · {msg}"),
        Reason::ExitUnmet => "단계 종료 조건을 충족하지 못했습니다".into(),
        Reason::Exists => "이미 있습니다".into(),
        Reason::State => "지금 상태에서는 할 수 없습니다".into(),
        Reason::NotFound => "찾지 못했습니다".into(),
        Reason::Ambiguous => "여럿이 맞습니다 · 더 정확히 골라 주세요".into(),
        Reason::NoConnector => "보낼 커넥터가 없습니다".into(),
        Reason::GhMissing => {
            "gh를 찾지 못했습니다 · gh를 설치하고 `gh auth login`을 해 주세요".into()
        }
        Reason::Timeout => timeout_text(r).unwrap_or_else(|| "시간 안에 끝나지 않았습니다".into()),
        Reason::PushFailed | Reason::GhFailed => last_line(&tool_tail(r)),
        Reason::SetupFailed => match field("log") {
            Some(log) => format!("워크트리 준비가 실패해 워커를 띄우지 않았습니다 · 로그 {log}"),
            None => "워크트리 준비가 실패해 워커를 띄우지 않았습니다 · 로그를 보세요".into(),
        },
        Reason::TestFailed | Reason::FetchFailed | Reason::ReplyFailed => {
            connector_error_text(field("kind"), field("command"), &r.message)
        }
        // 그 밖은 서버가 한국어 머리에 바깥 도구의 글을 붙여 준다.
        Reason::NoRepo | Reason::NoCommits | Reason::Other(_) => msg,
    }
}

/// 고른 카드의 조건 목록을 다시 읽어야 하는 이벤트인가.
/// 조건은 카드 주제의 이 종류들로만 바뀐다(`jc-server/src/stages.rs`): 확인 결과(명령),
/// 승인(사람), 단계 진입, 보고(완료 보고·리뷰), 봇 시작(리뷰 봇을 이 단계에서 띄웠나).
pub fn gate_refetch(e: &EventRow, card_path: &str) -> bool {
    matches!(
        e.kind.as_str(),
        kind::CARD_EXIT_CHECKED
            | kind::CARD_APPROVED
            | kind::CARD_STAGE_CHANGED
            | kind::CARD_RECONCILED
            | kind::MSG_REPORT
            | kind::MSG_REPORT_DONE
            | kind::INSTANCE_STARTED
    ) && e.topic == card_topic(card_path)
}

/// 확인 결과 줄(`card.exit_checked`의 `results`). 모양이 어긋난 줄은 건너뛴다.
pub fn checked_rows(e: &EventRow) -> Vec<ExitCondition> {
    e.body_as::<CardExitChecked>()
        .map(|b| {
            b.results
                .into_iter()
                .filter_map(|r| serde_json::from_value(r).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// 사람 승인을 기다리는 카드의 마지막 확인(`card.exit_checked`). 오래된 것부터.
/// 스냅숏이 모아 둔 확인(`gate_checks`: 그 뒤 승인·단계 이동·완료가 없었다) 가운데
/// 카드가 아직 그 단계에 있는 것. 연결한 뒤 받은 꼬리보다 오래된 확인은 모른다
/// (한 번도 확인하지 않은 카드처럼 카드 패널에만 보인다).
pub fn gate_waits(s: &BoardSnapshot) -> Vec<EventRow> {
    let mut out: Vec<EventRow> = s
        .gate_checks
        .iter()
        .filter(|e| {
            let stage = e.body["stage"].as_str().unwrap_or("");
            card_of_topic(&e.topic)
                .and_then(|p| s.card_by_path(&p))
                .is_some_and(|c| {
                    c.stage == stage && CardStatus::parse(&c.status) != Some(CardStatus::Done)
                })
        })
        .cloned()
        .collect();
    out.sort_by_key(|e| e.seq);
    out
}

/// 승인 대기 한 줄: `검증 → PR`.
pub fn gate_wait_line(e: &EventRow) -> String {
    let from = e.body["stage"].as_str().unwrap_or("");
    let to = e.body["to"].as_str().unwrap_or("");
    format!(
        "{} → {}",
        crate::format::stage_label(from),
        crate::format::stage_label(to)
    )
}

/// 질문에 딸린 고를 답(없으면 빈 목록).
pub fn ask_options(e: &EventRow) -> Vec<String> {
    e.body["options"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(String::from)
                        .or_else(|| v["label"].as_str().map(String::from))
                })
                .filter(|s| !s.trim().is_empty())
                .take(4)
                .collect()
        })
        .unwrap_or_default()
}

/// 확인 요청에 답을 보낼 곳.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerTo {
    /// 카드의 봇(인스턴스가 떠 있으면 그 id).
    Card {
        card: String,
        instance: Option<String>,
    },
    /// 프로젝트 오케스트레이터.
    Orchestrator { project: String },
}

/// 질문 이벤트의 답을 받을 곳.
pub fn answer_target(e: &EventRow, live: &[crate::board::Instance]) -> Option<AnswerTo> {
    let inst = speaker_of(e).filter(|i| live.iter().any(|x| &x.id == i));
    if let Some(card) = card_of_topic(&e.topic) {
        return Some(AnswerTo::Card {
            card,
            instance: inst,
        });
    }
    project_of_topic(&e.topic).map(|project| AnswerTo::Orchestrator { project })
}

/// 주제의 카드 경로(`project/p/card/c/...` → `work/p/c`). 카드 주제가 아니면 `None`.
pub fn card_of_topic(topic: &str) -> Option<String> {
    jc_core::topic::card_rel_from_topic(topic)
}

/// 주제의 프로젝트(`project/<p>/...` → `<p>`). 프로젝트 아래 주제가 아니면 `None`.
pub fn project_of_topic(topic: &str) -> Option<String> {
    if let Some(rel) = card_of_topic(topic) {
        return Some(jc_core::topic::project_of_rel(&rel).to_string());
    }
    // 카드 밖: `project/<p>`, `project/<p>/intake`
    let p = topic.strip_prefix("project/")?.split('/').next()?;
    (!p.is_empty()).then(|| p.to_string())
}

/// 스레드에 보이는 이벤트 종류인가(등록부의 `thread` 표시).
pub fn is_thread_event(kind: &str) -> bool {
    kind::is_thread(kind)
}

/// 여러 주제를 정확히 맞춰 모은 스레드(오케스트레이터 대화: 프로젝트 주제 + 들어온 일 주제).
pub fn thread_topics(
    history: &[EventRow],
    recent: &[EventRow],
    topics: &[String],
) -> Vec<EventRow> {
    let hit = |e: &EventRow| topics.iter().any(|t| t == &e.topic) && is_thread_event(&e.kind);
    let auto = |e: &EventRow| kind::is_auto_report(&e.kind, &e.body);
    let last = history.iter().map(|e| e.seq).max().unwrap_or(0);
    let mut out: Vec<EventRow> = history
        .iter()
        .filter(|e| hit(e) && !auto(e))
        .cloned()
        .collect();
    out.extend(
        recent
            .iter()
            .filter(|e| e.seq > last && hit(e) && !auto(e))
            .cloned(),
    );
    out.sort_by_key(|e| e.seq);
    out.dedup_by_key(|e| e.seq);
    out
}

/// 카드 대화를 처음 불러올 때 읽는 이벤트 수(이어 붙여도 이 길이를 넘기지 않는다).
pub const CARD_HISTORY_LIMIT: usize = 600;
/// 오케스트레이터 대화를 처음 불러올 때 읽는 이벤트 수.
pub const ORCH_HISTORY_LIMIT: usize = 1000;

/// 이력 키의 최대 길이: 불러올 때와 같다(열어 둔 대화가 끝없이 길어지지 않게).
pub fn history_cap(key: &str) -> usize {
    if key.starts_with("orch/") {
        ORCH_HISTORY_LIMIT
    } else {
        CARD_HISTORY_LIMIT
    }
}

/// 이력에 `recent`의 새 이벤트를 붙인다. `synced`는 이력이 빠짐없이 반영한 마지막 seq.
/// 키는 카드 주제 또는 `orch/<프로젝트>`. `recent`가 `synced` 바로 뒤부터 이어지지 않으면
/// 그 사이를 모르므로 아무것도 하지 않고 false(다시 불러야 한다).
pub fn sync_history(
    key: &str,
    hist: &mut Vec<EventRow>,
    synced: &mut u64,
    recent: &[EventRow],
) -> bool {
    let (Some(first), Some(last)) = (recent.first(), recent.last()) else {
        return true;
    };
    if last.seq <= *synced {
        return true;
    }
    if first.seq > *synced + 1 {
        return false;
    }
    let orch = key.strip_prefix("orch/").map(orchestrator_topics);
    let hit = |e: &EventRow| match &orch {
        Some(ts) => ts.iter().any(|t| t == &e.topic),
        None => jc_core::topic::topic_matches(key, &e.topic),
    };
    let start = recent.partition_point(|e| e.seq <= *synced);
    hist.extend(
        recent[start..]
            .iter()
            .filter(|e| is_thread_event(&e.kind) && hit(e))
            .cloned(),
    );
    let cap = history_cap(key);
    if hist.len() > cap {
        let cut = hist.len() - cap;
        hist.drain(..cut);
    }
    *synced = last.seq;
    true
}

/// 최근에 쓴 키 순서(오래 안 쓴 것부터 버린다).
#[derive(Debug, Default, Clone)]
pub struct RecentKeys(Vec<String>);

impl RecentKeys {
    /// 맨 뒤(가장 최근)로 옮긴다.
    pub fn touch(&mut self, key: &str) {
        self.0.retain(|k| k != key);
        self.0.push(key.to_string());
    }

    /// `max`개를 넘으면 가장 오래된 것부터 꺼낸다(`keep`에 든 것은 남긴다).
    pub fn evict(&mut self, max: usize, keep: &[&str]) -> Vec<String> {
        let mut out = vec![];
        let mut i = 0;
        while self.0.len() - out.len() > max && i < self.0.len() {
            if !keep.contains(&self.0[i].as_str()) {
                out.push(self.0[i].clone());
            }
            i += 1;
        }
        self.0.retain(|k| !out.contains(k));
        out
    }

    pub fn forget(&mut self, key: &str) {
        self.0.retain(|k| k != key);
    }
}

/// 오케스트레이터 대화가 읽는 주제들.
pub fn orchestrator_topics(project: &str) -> Vec<String> {
    vec![
        format!("project/{project}"),
        format!("project/{project}/intake"),
    ]
}

/// 이력(서버에서 받은 것) + 그 뒤 실시간 이벤트를 합친 스레드.
/// `exact`이면 주제가 정확히 같은 것만(프로젝트 대화는 하위 카드 주제를 빼야 한다).
pub fn thread(
    history: &[EventRow],
    recent: &[EventRow],
    topic: &str,
    exact: bool,
) -> Vec<EventRow> {
    let matches = |e: &EventRow| {
        if exact {
            e.topic == topic
        } else {
            jc_core::topic::topic_matches(topic, &e.topic)
        }
    };
    let last = history.iter().map(|e| e.seq).max().unwrap_or(0);
    let mut out: Vec<EventRow> = history
        .iter()
        .filter(|e| matches(e) && is_thread_event(&e.kind))
        .filter(|e| !kind::is_auto_report(&e.kind, &e.body))
        .cloned()
        .collect();
    for e in recent {
        if e.seq > last
            && matches(e)
            && is_thread_event(&e.kind)
            && !kind::is_auto_report(&e.kind, &e.body)
        {
            out.push(e.clone());
        }
    }
    out.sort_by_key(|e| e.seq);
    out.dedup_by_key(|e| e.seq);
    out
}

/// 스레드 한 칸의 모양.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bubble {
    /// 사람이 보낸 말(오른쪽).
    Human,
    /// 에이전트 본문.
    Agent,
    /// 도구 호출 한 줄.
    Tool,
    /// 보고·질문·제안·오류 같은 구조화 메시지.
    Notice,
    /// 상태 변화 같은 시스템 줄.
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadItem {
    pub seq: u64,
    pub bubble: Bubble,
    /// 머리글(누가·무엇).
    pub head: String,
    pub text: String,
    /// 색 키: "ok" "warn" "err" "info" "muted".
    pub tone: &'static str,
}

/// 공백을 한 칸으로 줄이고 `n`글자에서 자른다.
fn short(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    ellipsize(&one, n)
}

/// `task.md`를 읽지 못한 까닭. `code`(새 칸)로 만들고, 없는 예전 일지는 파서 글을 읽는다.
/// YAML 오류는 파서 글을 괄호에 덧붙인다(줄·칸 꼬리는 뗀다).
pub fn file_invalid_text(b: &CardFileInvalid) -> String {
    let raw = b.error.trim();
    let code = b.code.as_deref().or(match raw {
        "no frontmatter" => Some("no_frontmatter"),
        "frontmatter not closed" => Some("not_closed"),
        "frontmatter not a mapping" => Some("not_mapping"),
        _ => None,
    });
    match code {
        Some("no_frontmatter") => "앞머리(---)가 없습니다".into(),
        Some("not_closed") => "앞머리가 닫히지 않았습니다(--- 줄이 없습니다)".into(),
        Some("not_mapping") => "앞머리가 `이름: 값` 모양이 아닙니다".into(),
        Some("yaml") => {
            let head = match b.line {
                Some(l) => format!("{l}번째 줄 YAML 오류"),
                None => "앞머리 YAML 오류".into(),
            };
            let why = raw.split(" at line ").next().unwrap_or("").trim();
            if why.is_empty() {
                head
            } else {
                format!("{head} ({})", ellipsize(why, 80))
            }
        }
        _ => ellipsize(raw, 120),
    }
}

/// 에이전트를 띄우거나 몰다 실패한 까닭(`jc_driver::failure_code`). 모르는 이름이면 `None`.
pub fn driver_failure_text(code: &str, agent: Option<&str>) -> Option<String> {
    let who = agent
        .filter(|a| !a.is_empty())
        .map(crate::format::agent_label)
        .unwrap_or_else(|| "에이전트".into());
    Some(match code {
        "not_found" => format!("{who} 실행 파일을 찾지 못했습니다"),
        "permission_denied" => format!("{who}를 실행할 권한이 없습니다"),
        "spawn_failed" => format!("{who}를 실행하지 못했습니다"),
        "no_cwd" => "작업 폴더가 없습니다".into(),
        "timeout" => "에이전트가 답하지 않았습니다(시간 초과)".into(),
        "closed" => "에이전트 프로세스가 끝났습니다".into(),
        "protocol" => "에이전트 답을 읽지 못했습니다".into(),
        _ => return None,
    })
}

/// `instance.failed` 한 줄(언제 · 왜). 새 칸이 없는 예전 일지는 원문 글로 까닭을 찾는다.
/// 실행 인자 목록(`spawn claude ["-p", …]`)은 보이지 않는다.
pub fn instance_failed_text(b: &InstanceFailed) -> String {
    let head = match b.phase.as_deref() {
        Some("brief") => "봇에게 첫 지시를 넣지 못했습니다",
        Some("respawn") | Some("mcp_respawn") => "봇을 다시 띄우지 못했습니다",
        _ => "봇을 띄우지 못했습니다",
    };
    let raw = b.error.trim();
    let code = b.code.clone().unwrap_or_else(|| {
        // 예전 원문은 바깥 글(`spawn <bin> [인자]`)만 남아 io 원인이 없다.
        match jc_driver::failure_code(&anyhow::anyhow!(raw.to_string())) {
            "other" if raw.starts_with("spawn ") => "spawn_failed".into(),
            c => c.into(),
        }
    });
    // 예전 글 `opencode not found in PATH`·`spawn /x/claude …`에서 에이전트 이름을 읽는다.
    let legacy_agent = raw
        .strip_suffix(" not found in PATH")
        .or_else(|| {
            raw.strip_prefix("spawn ")
                .and_then(|r| r.split_whitespace().next())
                .and_then(|bin| bin.rsplit('/').next())
        })
        .filter(|_| b.agent.is_none());
    let why =
        driver_failure_text(&code, b.agent.as_deref().or(legacy_agent)).unwrap_or_else(|| {
            // 모르는 까닭: 원문 첫 줄만(실행 인자 목록은 뗀다).
            let first = raw.lines().next().unwrap_or("");
            let first = match first.strip_prefix("spawn ") {
                Some(r) => r.split(" [").next().unwrap_or(r),
                None => first,
            };
            ellipsize(first, 100)
        });
    if why.is_empty() {
        head.to_string()
    } else {
        format!("{head} · {why}")
    }
}

/// 실패한 턴 한 줄. 알려진 끝 종류는 한국어로, 내용은 한 줄로 줄여 뒤에 붙인다. 빈 줄은 없다.
pub fn turn_error_text(t: &InstanceTurnError) -> String {
    let head = match t.subtype.as_deref() {
        Some("error_max_turns") => "턴 한도에 닿았습니다",
        Some("error_during_execution") => "실행 중 오류",
        _ => "턴 오류",
    };
    let text = t.text.as_deref().unwrap_or("").trim();
    let first = text.lines().next().unwrap_or("").trim();
    match (head, first.is_empty()) {
        ("턴 오류", true) => "턴이 오류로 끝났습니다".into(),
        (h, true) => h.to_string(),
        (h, false) => format!("{h} · {}", ellipsize(first, 120)),
    }
}

/// 턴 끝 한 줄: `1번째 턴 완료 · 토큰 9,732 · $0.031`. 0인 값은 뺀다.
pub fn turn_end_text(turn: u64, tokens: u64, cost: f64, is_error: bool) -> String {
    let end = if is_error {
        "오류로 끝남"
    } else {
        "완료"
    };
    let mut t = if turn > 0 {
        format!("{turn}번째 턴 {end}")
    } else {
        format!("턴 {end}")
    };
    if tokens > 0 {
        t.push_str(&format!(" · 토큰 {}", thousands(tokens)));
    }
    if cost > 0.0 {
        t.push_str(&format!(" · ${cost:.3}"));
    }
    t
}

/// 세 자리마다 쉼표(`9732` → `9,732`).
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 도구 호출 입력에서 사람이 알아볼 한 줄을 뽑는다.
pub fn tool_summary(tool: &str, input: &serde_json::Value) -> String {
    let detail = input["command"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .or_else(|| input["path"].as_str())
        .or_else(|| input["pattern"].as_str())
        .or_else(|| input["url"].as_str())
        .or_else(|| input["summary"].as_str())
        .or_else(|| input["question"].as_str())
        .or_else(|| input["text"].as_str())
        .unwrap_or("");
    let name = crate::format::tool_label(tool);
    if detail.is_empty() {
        name
    } else {
        format!("{name} · {}", short(detail, 140))
    }
}

pub fn thread_item(e: &EventRow) -> ThreadItem {
    let b = &e.body;
    let txt = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let who = b["actor"]["instance"]
        .as_str()
        .or_else(|| b["instance"].as_str())
        .unwrap_or("")
        .to_string();
    let (bubble, head, text, tone) = match e.kind.as_str() {
        kind::MSG_HUMAN if is_human_msg(e) => {
            (Bubble::Human, "나".to_string(), txt("text"), "info")
        }
        // 예전 일지: 오케스트레이터가 보낸 말도 `msg.human`(`from`으로 가른다). 지금은 `msg.instruction`.
        kind::MSG_HUMAN => (Bubble::Notice, "지시".to_string(), txt("text"), "info"),
        kind::INSTANCE_OUTPUT => (Bubble::Agent, who.clone(), txt("text"), "muted"),
        kind::INSTANCE_TOOL_USE => (
            Bubble::Tool,
            String::new(),
            tool_summary(b["tool"].as_str().unwrap_or(""), &b["input"]),
            "muted",
        ),
        kind::INSTANCE_FILE_WRITTEN => (
            Bubble::Tool,
            String::new(),
            format!("파일 씀 · {}", b["path"].as_str().unwrap_or("")),
            "muted",
        ),
        kind::INSTANCE_TURN_END => {
            let u = &b["usage"];
            let tokens = u["input"].as_u64().unwrap_or(0) + u["output"].as_u64().unwrap_or(0);
            let cost = u["cost_usd"].as_f64().unwrap_or(0.0);
            let err = b["is_error"].as_bool() == Some(true);
            let t = turn_end_text(b["turn"].as_u64().unwrap_or(0), tokens, cost, err);
            (
                Bubble::System,
                String::new(),
                t,
                if err { "err" } else { "muted" },
            )
        }
        // 실패 내용은 `text`에, 끝 종류는 `subtype`에 있다.
        kind::INSTANCE_TURN_ERROR => (
            Bubble::System,
            String::new(),
            turn_error_text(&e.body_as::<InstanceTurnError>().unwrap_or_default()),
            "err",
        ),
        kind::INSTANCE_STARTED => (
            Bubble::System,
            String::new(),
            format!(
                "{}가 들어왔습니다 · {}",
                bot_look(b["bot"].as_str().unwrap_or("")).name,
                crate::format::agent_label(b["agent"].as_str().unwrap_or("claude"))
            ),
            "info",
        ),
        kind::CARD_ADDED => (
            Bubble::System,
            String::new(),
            format!("카드를 만들었습니다 · {}", txt("title")),
            "info",
        ),
        kind::INTAKE_RECEIVED => (
            Bubble::System,
            String::new(),
            format!(
                "새 일이 들어왔습니다 · {} · {}",
                crate::format::intake_source_line(&txt("source"), &txt("connector"), &txt("from")),
                txt("title")
            ),
            "info",
        ),
        kind::INTAKE_TRIAGED => (
            Bubble::System,
            String::new(),
            match b["decision"].as_str() {
                Some("card") => "들어온 일을 카드로 만들었습니다".to_string(),
                Some("archive") => "들어온 일을 보관했습니다".to_string(),
                _ => "들어온 일을 분류했습니다".to_string(),
            },
            "muted",
        ),
        kind::INSTANCE_EXITED => (
            Bubble::System,
            String::new(),
            "인스턴스 끝남".into(),
            "muted",
        ),
        kind::INSTANCE_FAILED => (
            Bubble::System,
            String::new(),
            instance_failed_text(&e.body_as::<InstanceFailed>().unwrap_or_else(|| {
                InstanceFailed {
                    error: txt("error"),
                    ..Default::default()
                }
            })),
            "err",
        ),
        kind::INSTANCE_RESTARTED => (Bubble::System, String::new(), "다시 띄움".into(), "warn"),
        // 반쯤 쓴 파일에서도 나온다. 고친 사람이 무엇이 틀렸는지 본다.
        kind::CARD_FILE_INVALID => (
            Bubble::System,
            String::new(),
            format!(
                "{} · {}",
                kind::label(kind::CARD_FILE_INVALID).unwrap_or(kind::CARD_FILE_INVALID),
                e.body_as::<CardFileInvalid>()
                    .map(|b| file_invalid_text(&b))
                    .unwrap_or_else(|| txt("error"))
            ),
            "warn",
        ),
        kind::CARD_CREATED => (
            Bubble::System,
            String::new(),
            format!("카드 생성 · {}", txt("title")),
            "muted",
        ),
        kind::CARD_FROM_INTAKE => (
            Bubble::System,
            String::new(),
            format!(
                "출처 · {}{}{}",
                crate::format::source_label(b["source"].as_str().unwrap_or("")),
                if txt("from").is_empty() {
                    String::new()
                } else {
                    format!(" · {}", txt("from"))
                },
                if txt("url").is_empty() {
                    String::new()
                } else {
                    format!(" · {}", txt("url"))
                }
            ),
            "info",
        ),
        kind::CARD_PR_OPENED => (
            Bubble::System,
            String::new(),
            format!(
                "PR을 열었습니다 · #{} · {} → {}",
                b["number"].as_u64().unwrap_or(0),
                txt("branch"),
                txt("base")
            ),
            "ok",
        ),
        kind::CARD_STAGE_CHANGED => (
            Bubble::System,
            String::new(),
            format!(
                "단계 {} → {}",
                crate::format::stage_label(b["from"].as_str().unwrap_or("")),
                crate::format::stage_label(b["to"].as_str().unwrap_or(""))
            ),
            "info",
        ),
        kind::CARD_STATUS_CHANGED => (
            Bubble::System,
            String::new(),
            format!(
                "상태 → {}",
                crate::format::status_label(b["to"].as_str().unwrap_or(""))
            ),
            "muted",
        ),
        kind::PERMISSION_REQUESTED => (
            Bubble::Notice,
            "권한 요청".to_string(),
            crate::format::permission_line(e),
            "warn",
        ),
        // 생산자는 `allow`가 아니라 `decision`을 쓴다.
        // `instance`·`tool`이 없는 예전 줄(데모 시드·옛 일지)도 있으니 `decision`만 본다.
        kind::PERMISSION_RESOLVED => {
            let allowed = b["decision"]
                .as_str()
                .and_then(Decision::parse)
                .is_some_and(|d| d.is_allow());
            (
                Bubble::System,
                String::new(),
                {
                    // 무엇을 답했는지 도구로 말한다. 도구가 없는 예전 줄은 '권한 요청'.
                    let what = crate::format::tool_label(b["tool"].as_str().unwrap_or(""));
                    let what = if what.is_empty() {
                        "권한 요청".into()
                    } else {
                        what
                    };
                    format!("{what} {}", if allowed { "승인됨" } else { "거절됨" })
                },
                "muted",
            )
        }
        // 워크트리 셋업·정리. 레포 이름을 앞에 붙인다.
        kind::CARD_WORKTREE_SETUP | kind::CARD_WORKTREE_PRESERVED | kind::CARD_WORKTREE_REMOVED
            if worktree_thread_text(e).is_some() =>
        {
            let (text, tone) = worktree_thread_text(e).unwrap_or_default();
            (Bubble::System, String::new(), text, tone)
        }
        k => {
            let (head, text) = crate::format::event_line(e);
            let tone = match k {
                kind::MSG_ASK | kind::MSG_PROPOSE | kind::MSG_ESCALATION => "warn",
                kind::MSG_ERROR => "err",
                kind::MSG_REPORT_DONE => "ok",
                _ => "info",
            };
            (Bubble::Notice, head, text, tone)
        }
    };
    ThreadItem {
        seq: e.seq,
        bubble,
        head,
        text,
        tone,
    }
}

/// 수집 항목 상태 라벨.
pub fn intake_state_label(s: &str) -> &'static str {
    match s {
        "new" => "새로 들어옴",
        "carded" => "카드로 진행 중",
        "reply_pending" => "회신 대기",
        "archived" => "보관",
        "closed" => "닫힘",
        _ => "기타",
    }
}

/// 수집함 묶음: 새로 들어옴 → 회신 대기 → 진행 중 → (보관·닫힘).
pub fn group_intake(
    items: &[crate::board::IntakeItem],
    project: Option<&str>,
) -> Vec<(&'static str, Vec<crate::board::IntakeItem>)> {
    let mut out = vec![];
    for st in ["new", "reply_pending", "carded", "closed", "archived"] {
        let mut v: Vec<_> = items
            .iter()
            .filter(|i| i.state == st && project.map(|p| i.project == p).unwrap_or(true))
            .cloned()
            .collect();
        v.sort_by_key(|i| std::cmp::Reverse(i.seq));
        if !v.is_empty() {
            out.push((st, v));
        }
    }
    out
}

/// 사람이 챙길 외부 일 수(새로 들어옴 + 회신 대기).
pub fn intake_attention(items: &[crate::board::IntakeItem]) -> usize {
    items
        .iter()
        .filter(|i| i.state == "new" || i.state == "reply_pending")
        .count()
}

/// 수집 항목에서 카드 본문으로 넘길 짧은 요약(원문 앞부분).
pub fn default_brief(body: &str, title: &str) -> String {
    let t = body.trim();
    let base = if t.is_empty() { title.trim() } else { t };
    short(base, 400)
}

/// 마크다운 블록(화면이 쓰는 최소 집합).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading(u8, String),
    Para(String),
    Bullet(u8, String),
    Check(bool, String),
    Code(Vec<String>),
    Quote(String),
    Rule,
}

/// task.md에서 한 줄 목표: "목표" 제목 아래 첫 문단, 없으면 첫 문단이나 첫 항목.
pub fn goal_summary(md: &str) -> String {
    let blocks = markdown_blocks(md);
    let mut after_goal = false;
    let mut first: Option<String> = None;
    for b in &blocks {
        match b {
            MdBlock::Heading(_, t) => {
                let t = t.to_lowercase();
                after_goal = t.contains("목표") || t.contains("goal");
            }
            MdBlock::Para(t) | MdBlock::Bullet(_, t) | MdBlock::Check(_, t) => {
                if after_goal {
                    return t.clone();
                }
                first.get_or_insert_with(|| t.clone());
            }
            _ => {}
        }
    }
    first
        .or_else(|| {
            blocks.iter().find_map(|b| match b {
                MdBlock::Heading(_, t) => Some(t.clone()),
                _ => None,
            })
        })
        .unwrap_or_default()
}

/// 앞머리(`---` … `---`)를 떼고 블록으로 나눈다.
pub fn markdown_blocks(md: &str) -> Vec<MdBlock> {
    let mut lines = md.lines().peekable();
    // 앞머리
    if md.starts_with("---") {
        lines.next();
        for l in lines.by_ref() {
            if l.trim() == "---" {
                break;
            }
        }
    }
    let mut out: Vec<MdBlock> = vec![];
    let mut para: Vec<String> = vec![];
    let flush = |para: &mut Vec<String>, out: &mut Vec<MdBlock>| {
        if !para.is_empty() {
            out.push(MdBlock::Para(para.join(" ")));
            para.clear();
        }
    };
    while let Some(l) = lines.next() {
        let t = l.trim_end();
        let trimmed = t.trim_start();
        if trimmed.starts_with("```") {
            flush(&mut para, &mut out);
            let mut code = vec![];
            for c in lines.by_ref() {
                if c.trim_start().starts_with("```") {
                    break;
                }
                code.push(c.to_string());
            }
            out.push(MdBlock::Code(code));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut out);
            continue;
        }
        if let Some(h) = heading(trimmed) {
            flush(&mut para, &mut out);
            out.push(h);
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            flush(&mut para, &mut out);
            out.push(MdBlock::Rule);
            continue;
        }
        let indent = ((t.len() - trimmed.len()) / 2).min(4) as u8;
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush(&mut para, &mut out);
            if let Some(x) = rest.strip_prefix("[ ] ") {
                out.push(MdBlock::Check(false, x.to_string()));
            } else if let Some(x) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                out.push(MdBlock::Check(true, x.to_string()));
            } else {
                out.push(MdBlock::Bullet(indent, rest.to_string()));
            }
            continue;
        }
        if let Some(pos) = trimmed.find(". ") {
            if pos > 0 && pos <= 3 && trimmed[..pos].chars().all(|c| c.is_ascii_digit()) {
                flush(&mut para, &mut out);
                out.push(MdBlock::Bullet(indent, trimmed.to_string()));
                continue;
            }
        }
        if let Some(q) = trimmed.strip_prefix("> ") {
            flush(&mut para, &mut out);
            out.push(MdBlock::Quote(q.to_string()));
            continue;
        }
        para.push(trimmed.to_string());
    }
    flush(&mut para, &mut out);
    out
}

fn heading(l: &str) -> Option<MdBlock> {
    let n = l.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&n) && l[n..].starts_with(' ') {
        Some(MdBlock::Heading(n as u8, l[n + 1..].trim().to_string()))
    } else {
        None
    }
}

/// 화면에 바로 그릴 블록: 제목·문단·항목의 인라인 서식을 미리 지운다.
pub fn display_blocks(md: &str) -> Vec<MdBlock> {
    markdown_blocks(md)
        .into_iter()
        .map(|b| match b {
            MdBlock::Heading(l, t) => MdBlock::Heading(l, strip_inline(&t)),
            MdBlock::Para(t) => MdBlock::Para(strip_inline(&t)),
            MdBlock::Bullet(i, t) => MdBlock::Bullet(i, strip_inline(&t)),
            MdBlock::Check(d, t) => MdBlock::Check(d, strip_inline(&t)),
            b => b,
        })
        .collect()
}

/// 대화에서 말한 인스턴스마다 머리 이름. 같은 봇이 여럿이면 처음 말한 순서로 번호를 붙인다
/// (`워커`, `워커 2`). 인스턴스 id는 보이지 않는다.
pub fn speaker_names(rows: &[ChatRow]) -> std::collections::HashMap<String, String> {
    let mut by_bot: Vec<(String, Vec<String>)> = vec![];
    for r in rows {
        let ChatRow::Bot { instance, bot, .. } = r else {
            continue;
        };
        match by_bot.iter_mut().find(|(b, _)| b == bot) {
            Some((_, ids)) if !ids.contains(instance) => ids.push(instance.clone()),
            Some(_) => {}
            None => by_bot.push((bot.clone(), vec![instance.clone()])),
        }
    }
    let mut m = std::collections::HashMap::new();
    for (bot, ids) in by_bot {
        let name = bot_look(&bot).name;
        for (i, id) in ids.iter().enumerate() {
            let n = if i == 0 {
                name.clone()
            } else {
                format!("{name} {}", i + 1)
            };
            m.insert(id.clone(), n);
        }
    }
    m
}

/// 채팅 칸에서 마크다운으로 그릴 글(봇 말, 권한 요청이 아닌 알림)을 seq별로 미리 나눈다.
pub fn chat_markdown(rows: &[ChatRow]) -> std::collections::HashMap<u64, Vec<MdBlock>> {
    let mut m = std::collections::HashMap::new();
    for r in rows {
        let ChatRow::Bot { entries, .. } = r else {
            continue;
        };
        for en in entries {
            match en {
                ChatEntry::Text { seq, text } => {
                    m.insert(*seq, display_blocks(text));
                }
                ChatEntry::Notice {
                    seq, kind, text, ..
                } if kind != kind::PERMISSION_REQUESTED => {
                    m.insert(*seq, display_blocks(text));
                }
                _ => {}
            }
        }
    }
    m
}

/// 인라인 서식(`**굵게**`, `` `코드` ``)을 화면에서 지운다. 글자는 그대로 둔다.
pub fn strip_inline(s: &str) -> String {
    s.replace("**", "").replace("__", "")
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 변경사항 읽기 전체 기한.
const DIFF_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
/// 한 명령에서 읽을 최대 바이트(아주 긴 줄 대비).
const DIFF_MAX_BYTES: usize = 8 << 20;

/// 내용을 보일 새 파일(추적하지 않는 파일) 수 상한.
const UNTRACKED_MAX_FILES: usize = 30;
/// 내용을 보일 새 파일 하나의 최대 크기.
const UNTRACKED_MAX_BYTES: u64 = 256 << 10;

/// 명령 출력을 줄 수 상한까지만 읽는다. 넘거나 기한이 지나면 자식을 죽인다.
/// 돌려주는 값은 (출력, 잘렸는가). 실행 실패·0 아닌 종료면 None.
pub fn read_lines_limited(
    cmd: std::process::Command,
    max_lines: usize,
    deadline: std::time::Instant,
) -> Option<(String, bool)> {
    read_lines_codes(cmd, max_lines, deadline, &[0])
}

/// `read_lines_limited`와 같고, 성공으로 볼 종료 코드를 고른다(`git diff --no-index`는 다르면 1).
fn read_lines_codes(
    mut cmd: std::process::Command,
    max_lines: usize,
    deadline: std::time::Instant,
    ok_codes: &[i32],
) -> Option<(String, bool)> {
    use std::io::BufRead;
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = std::io::BufReader::new(stdout);
        let mut out = String::new();
        let mut buf = Vec::new();
        let mut n = 0;
        let mut more = false;
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if n == max_lines || out.len() + buf.len() > DIFF_MAX_BYTES {
                more = true;
                break;
            }
            out.push_str(&String::from_utf8_lossy(&buf));
            n += 1;
        }
        let _ = tx.send((out, more));
    });
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    let (out, more) = match rx.recv_timeout(left) {
        Ok(v) => v,
        Err(_) => {
            // 기한 초과: 죽이면 파이프가 닫혀 읽던 데까지 돌아온다.
            let _ = child.kill();
            let _ = child.wait();
            let (o, _) = rx.recv().ok()?;
            return Some((o, true));
        }
    };
    if more {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    if !more && !status.code().is_some_and(|c| ok_codes.contains(&c)) {
        return None;
    }
    Some((out, more))
}

/// 카드 폴더 안의 git 저장소(워크트리)를 찾아 바뀐 내용을 모은다.
/// 카드 폴더 자체가 저장소 안에 있으면 그 폴더 범위만 본다.
/// 출력은 `max_lines`줄까지만 읽고, 오래 걸리면 기한에서 끊는다.
pub fn collect_diff(card_dir: &Path, max_lines: usize) -> String {
    collect_diff_until(
        card_dir,
        max_lines,
        std::time::Instant::now() + DIFF_DEADLINE,
    )
}

fn collect_diff_until(card_dir: &Path, max_lines: usize, deadline: std::time::Instant) -> String {
    let mut repos: Vec<std::path::PathBuf> = vec![];
    if let Ok(rd) = std::fs::read_dir(card_dir) {
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() && p.join(".git").exists() {
                repos.push(p);
            }
        }
    }
    // 사용자 설정(접두어 없음·경로 이스케이프·외부 diff)과 상관없이 같은 모양으로 읽는다.
    const DIFF_OPTS: [&str; 6] = [
        "--no-color",
        "--no-ext-diff",
        "-M",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--",
    ];
    let git_l = |dir: &Path, args: &[&str], ok: &[i32]| {
        let mut c = std::process::Command::new("git");
        c.arg("-C")
            .arg(dir)
            .args(["-c", "core.quotepath=false"])
            .args(args);
        read_lines_codes(c, max_lines, deadline, ok)
    };
    let mut out = String::new();
    let mut cut = false;
    let mut push_repo = |label: &str, dir: &Path, scope: Option<&str>| {
        let mut args_new = vec!["ls-files", "--others", "--exclude-standard", "-z"];
        let mut args_diff = vec!["diff", "HEAD"];
        args_diff.extend(DIFF_OPTS);
        if let Some(s) = scope {
            args_new.extend(["--", s]);
            args_diff.push(s);
        }
        let (untracked, c1) = git_l(dir, &args_new, &[0]).unwrap_or_default();
        let (diff, c2) = git_l(dir, &args_diff, &[0])
            .or_else(|| {
                // 첫 커밋 전에는 HEAD가 없다.
                let mut a = vec!["diff"];
                a.extend(DIFF_OPTS);
                a.extend(scope);
                git_l(dir, &a, &[0])
            })
            .unwrap_or_default();
        cut |= c1 || c2;
        let untracked: Vec<&str> = untracked.split('\0').filter(|p| !p.is_empty()).collect();
        if untracked.is_empty() && diff.trim().is_empty() {
            return;
        }
        out.push_str(&format!("## {label}\n"));
        out.push_str(&diff);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        // 새 파일은 내용까지 보인다(작으면). 나머지는 `?? 경로` 한 줄만.
        for (i, p) in untracked.iter().enumerate() {
            let small =
                std::fs::metadata(dir.join(p)).is_ok_and(|m| m.len() <= UNTRACKED_MAX_BYTES);
            let body = (i < UNTRACKED_MAX_FILES && small && !cut)
                .then(|| {
                    let mut a = vec!["diff", "--no-index"];
                    a.extend(DIFF_OPTS);
                    a.extend(["/dev/null", p]);
                    git_l(dir, &a, &[0, 1])
                })
                .flatten();
            match body {
                Some((d, c)) if !d.is_empty() => {
                    cut |= c;
                    out.push_str(&d);
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                _ => out.push_str(&format!("?? {p}\n")),
            }
        }
    };
    for r in &repos {
        let label = r
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        push_repo(&label, r, None);
    }
    if repos.is_empty() && git(card_dir, &["rev-parse", "--is-inside-work-tree"]).is_some() {
        push_repo("카드 폴더", card_dir, Some("."));
    }
    let lines: Vec<&str> = out.lines().collect();
    if lines.len() > max_lines || cut {
        let mut t = lines[..lines.len().min(max_lines)].join("\n");
        if cut {
            t.push_str("\n… 더 있음 (터미널에서 git diff로 보세요)\n");
        } else {
            t.push_str(&format!(
                "\n… {}줄 더 있음 (터미널에서 git diff로 보세요)\n",
                lines.len() - max_lines
            ));
        }
        return t;
    }
    out
}

// ---------- 봇과의 대화(채팅) ----------

/// 봇 하나가 화면에서 어떻게 보이는가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotLook {
    /// 봇 이름 그대로(아바타 그림을 고른다).
    pub key: String,
    /// 사람이 읽는 이름(워커·리뷰어…).
    pub name: String,
    /// 아바타 글자.
    pub glyph: String,
    /// 고유 색(0xRRGGBB).
    pub color: u32,
}

/// 봇 이름 → 아바타·이름·색. 모르는 봇은 이름에서 색을 고른다.
pub fn bot_look(bot: &str) -> BotLook {
    let (name, glyph, color) = match bot {
        "orchestrator" => ("오케스트레이터", "O", 0xa78bfa),
        "worker" => ("워커", "W", 0x6e98ff),
        "reviewer" => ("리뷰어", "R", 0xf0b04a),
        "researcher" => ("리서처", "S", 0x3fc1b0),
        "" => ("에이전트", "A", 0x8a91a2),
        other => {
            const PALETTE: [u32; 4] = [0xf472b6, 0x84cc16, 0xfb923c, 0x38bdf8];
            let h = other
                .bytes()
                .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
            let g: String = other.chars().take(1).collect::<String>().to_uppercase();
            return BotLook {
                key: other.to_string(),
                name: other.to_string(),
                glyph: g,
                color: PALETTE[(h as usize) % PALETTE.len()],
            };
        }
    };
    BotLook {
        key: bot.to_string(),
        name: name.into(),
        glyph: glyph.into(),
        color,
    }
}

/// 사람이 직접 보낸 말인가. `from`이 없던 예전 기록은 사람 말로 본다.
pub fn is_human_msg(e: &EventRow) -> bool {
    e.kind == kind::MSG_HUMAN && e.body["from"].as_str().is_none_or(|f| f == "human")
}

/// 이벤트를 낸 인스턴스 id(사람·시스템이면 None).
pub fn speaker_of(e: &EventRow) -> Option<String> {
    if e.kind == kind::MSG_HUMAN {
        return None;
    }
    e.body["actor"]["instance"]
        .as_str()
        .or_else(|| e.body["instance"].as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// 인스턴스 id → 봇 이름. 대화 이벤트와 살아 있는 인스턴스에서 모은다.
pub fn bot_map(
    events: &[EventRow],
    live: &[crate::board::Instance],
) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    for e in events {
        if let (Some(i), Some(b)) = (speaker_of(e), e.body["bot"].as_str()) {
            if !b.is_empty() {
                m.insert(i, b.to_string());
            }
        }
    }
    for i in live {
        if !i.bot.is_empty() {
            m.entry(i.id.clone()).or_insert_with(|| i.bot.clone());
        }
    }
    m
}

/// 봇 이름 찾기: 이벤트에 적힌 bot → 지도 → id 앞글자(o-=오케스트레이터, w-=워커).
pub fn bot_of(e: &EventRow, map: &std::collections::HashMap<String, String>) -> String {
    if let Some(b) = e.body["bot"].as_str().filter(|b| !b.is_empty()) {
        return b.to_string();
    }
    if e.body["actor"]["role"].as_str().map(Role::parse) == Some(Role::Orchestrator) {
        return "orchestrator".into();
    }
    // 예전 일지: `instance.send`에 `from`을 넘긴 봇의 말이 `msg.human`으로 남았다.
    if e.kind == kind::MSG_HUMAN && !is_human_msg(e) {
        return e.body["from"].as_str().unwrap_or("").to_string();
    }
    let Some(i) = speaker_of(e) else {
        return String::new();
    };
    if let Some(b) = map.get(&i) {
        return b.clone();
    }
    if i.starts_with("o-") {
        "orchestrator".into()
    } else if i.starts_with("w-") {
        "worker".into()
    } else {
        String::new()
    }
}

/// 이벤트를 낸 봇: 말한 인스턴스(`actor.instance`·`instance`) → 떠 있는 인스턴스 목록 → 그 봇.
/// 목록에 없으면 `bot_of`의 다른 단서(본문 `bot`, 역할, id 앞글자)를 쓴다. 사람·시스템이면 None.
/// `msg.*`·`permission.requested`는 본문에 `bot`이 없으므로 인스턴스로 찾아야 한다.
pub fn speaker_bot(e: &EventRow, live: &[crate::board::Instance]) -> Option<String> {
    let inst = speaker_of(e)?;
    if let Some(i) = live.iter().find(|i| i.id == inst && !i.bot.is_empty()) {
        return Some(i.bot.clone());
    }
    Some(bot_of(e, &Default::default())).filter(|b| !b.is_empty())
}

/// 봇 말 묶음 안의 한 줄.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEntry {
    /// 봇의 말.
    Text { seq: u64, text: String },
    /// 이어진 도구 호출(접어서 보인다).
    Tools { first_seq: u64, lines: Vec<String> },
    /// 권한 요청·질문·보고처럼 사람이 볼 구조화 메시지.
    Notice {
        seq: u64,
        kind: String,
        head: String,
        text: String,
        tone: &'static str,
    },
    /// 턴 끝(토큰·비용).
    TurnEnd { text: String, tone: &'static str },
    /// 봇이 한 일(카드 만들기·봇 붙이기·단계 넘기기). 누르면 그 카드를 연다.
    Action(ChatAction),
}

/// 대화 속 행동 카드.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatAction {
    pub seq: u64,
    /// "카드를 만들었습니다"처럼 한 일.
    pub verb: String,
    /// 카드 제목(모르면 빈칸: 화면이 카드 경로로 찾는다).
    pub title: String,
    /// 카드 경로(`work/p/c`).
    pub card: Option<String>,
    /// 아이콘 종류: card · bot · stage · intake.
    pub icon: &'static str,
}

/// 이벤트가 행동 카드로 보일 것이면 그 모양.
pub fn action_of(e: &EventRow) -> Option<ChatAction> {
    let b = &e.body;
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    match e.kind.as_str() {
        kind::CARD_ADDED => Some(ChatAction {
            seq: e.seq,
            verb: "카드를 만들었습니다".into(),
            title: s(&b["title"]),
            card: b["card"].as_str().map(String::from),
            icon: "card",
        }),
        kind::INSTANCE_TOOL_USE => {
            let name = crate::format::tool_name(b["tool"].as_str().unwrap_or(""));
            let input = &b["input"];
            let card = input["card"]
                .as_str()
                .filter(|c| !c.is_empty())
                .map(String::from);
            match name {
                "instance_start" => Some(ChatAction {
                    seq: e.seq,
                    verb: format!(
                        "{}를 붙였습니다",
                        bot_look(input["bot"].as_str().unwrap_or("worker")).name
                    ),
                    title: String::new(),
                    card,
                    icon: "bot",
                }),
                "card_advance" => Some(ChatAction {
                    seq: e.seq,
                    verb: "다음 단계로 넘겼습니다".into(),
                    title: String::new(),
                    card,
                    icon: "stage",
                }),
                "intake_triage" => Some(ChatAction {
                    seq: e.seq,
                    verb: match input["decision"].as_str() {
                        Some("archive") => "들어온 일을 보관했습니다".into(),
                        _ => "들어온 일을 카드로 옮겼습니다".into(),
                    },
                    title: s(&input["title"]),
                    card: None,
                    icon: "intake",
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// 채팅 한 칸.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatRow {
    Human {
        seq: u64,
        ts: u64,
        text: String,
    },
    Bot {
        instance: String,
        bot: String,
        ts: u64,
        entries: Vec<ChatEntry>,
    },
    System {
        seq: u64,
        text: String,
        tone: &'static str,
    },
    /// 말한 봇 없이 일어난 행동(사람이 만든 카드 등).
    Action(ChatAction),
}

/// 스레드 이벤트를 채팅 칸으로 묶는다. 같은 봇이 이어 말하면 한 묶음이 된다.
pub fn chat_rows(
    events: &[EventRow],
    map: &std::collections::HashMap<String, String>,
) -> Vec<ChatRow> {
    let mut out: Vec<ChatRow> = vec![];
    for e in events {
        // 행동 카드: 말한 봇의 묶음에 붙이고, 말한 봇이 없으면 바로 앞 봇 묶음에 붙인다.
        if let Some(act) = action_of(e) {
            let who = speaker_of(e);
            if let Some(ChatRow::Bot {
                instance,
                entries,
                ts,
                ..
            }) = out.last_mut()
            {
                // 말한 봇이 없는 행동은 바로 앞(5분 안) 봇 말에만 붙인다.
                let near = e.ts.saturating_sub(*ts) < 5 * 60 * 1000;
                if who.as_ref().map_or(near, |w| w == instance) {
                    entries.push(ChatEntry::Action(act));
                    continue;
                }
            }
            match who {
                Some(inst) => out.push(ChatRow::Bot {
                    bot: bot_of(e, map),
                    instance: inst,
                    ts: e.ts,
                    entries: vec![ChatEntry::Action(act)],
                }),
                None => out.push(ChatRow::Action(act)),
            }
            continue;
        }
        let it = thread_item(e);
        if it.bubble == Bubble::Human {
            out.push(ChatRow::Human {
                seq: e.seq,
                ts: e.ts,
                text: it.text,
            });
            continue;
        }
        // 예전 일지의 봇이 보낸 `msg.human`: 보낸 봇을 밝힌 시스템 줄로.
        if e.kind == kind::MSG_HUMAN {
            out.push(ChatRow::System {
                seq: e.seq,
                text: format!(
                    "{} {} · {}",
                    bot_look(&bot_of(e, map)).name,
                    it.head,
                    it.text
                ),
                tone: it.tone,
            });
            continue;
        }
        let who = speaker_of(e);
        let speaking = matches!(it.bubble, Bubble::Agent | Bubble::Tool | Bubble::Notice)
            || e.kind == kind::INSTANCE_TURN_END
            || e.kind == kind::INSTANCE_TURN_ERROR;
        let Some(inst) = who.filter(|_| speaking) else {
            out.push(ChatRow::System {
                seq: e.seq,
                text: it.text,
                tone: it.tone,
            });
            continue;
        };
        let entry = match (it.bubble, e.kind.as_str()) {
            (Bubble::Agent, _) => ChatEntry::Text {
                seq: e.seq,
                text: it.text,
            },
            (Bubble::Tool, _) => ChatEntry::Tools {
                first_seq: e.seq,
                lines: vec![it.text],
            },
            (_, kind::INSTANCE_TURN_END) | (_, kind::INSTANCE_TURN_ERROR) => ChatEntry::TurnEnd {
                text: it.text,
                tone: it.tone,
            },
            _ => ChatEntry::Notice {
                seq: e.seq,
                kind: e.kind.clone(),
                // 누가 했는지는 묶음 머리가 이미 말한다.
                head: it.head.split(" · ").next().unwrap_or("").to_string(),
                text: it.text,
                tone: it.tone,
            },
        };
        // 같은 봇이 이어 말하면 앞 묶음에 붙인다.
        if let Some(ChatRow::Bot {
            instance, entries, ..
        }) = out.last_mut()
        {
            if *instance == inst {
                match (entries.last_mut(), entry) {
                    (Some(ChatEntry::Tools { lines, .. }), ChatEntry::Tools { lines: l2, .. }) => {
                        lines.extend(l2)
                    }
                    (_, en) => entries.push(en),
                }
                continue;
            }
        }
        if matches!(entry, ChatEntry::TurnEnd { .. }) {
            // 말 없이 턴만 끝난 것은 시스템 줄로.
            if let ChatEntry::TurnEnd { text, tone } = entry {
                out.push(ChatRow::System {
                    seq: e.seq,
                    text,
                    tone,
                });
            }
            continue;
        }
        out.push(ChatRow::Bot {
            bot: bot_of(e, map),
            instance: inst,
            ts: e.ts,
            entries: vec![entry],
        });
    }
    out
}

/// 카드 대화의 참여 봇: 지금 떠 있는 봇과 대화에 말한 적 있는 봇(봇 이름당 하나).
/// 떠 있는 봇이 앞, 그다음은 마지막으로 말한 순서.
pub fn card_members(
    events: &[EventRow],
    live: &[crate::board::Instance],
    card: &str,
) -> Vec<(String, Option<crate::board::Instance>)> {
    let mut out: Vec<(String, Option<crate::board::Instance>)> = vec![];
    for i in live
        .iter()
        .filter(|i| i.card.as_deref() == Some(card) && !i.is_orchestrator())
    {
        if !out.iter().any(|(b, _)| b == &i.bot) {
            out.push((i.bot.clone(), Some(i.clone())));
        }
    }
    let map = bot_map(events, live);
    let mut spoke: Vec<String> = vec![];
    for e in events.iter().rev() {
        if speaker_of(e).is_none() {
            continue;
        }
        let b = bot_of(e, &map);
        if b.is_empty() || b == "orchestrator" || spoke.contains(&b) {
            continue;
        }
        spoke.push(b);
    }
    for b in spoke {
        if !out.iter().any(|(x, _)| x == &b) {
            out.push((b, None));
        }
    }
    out
}

/// 대화 목록 미리보기: (누가, 무엇).
pub fn chat_preview(e: &EventRow) -> (String, String) {
    let it = thread_item(e);
    if is_human_msg(e) {
        return ("나".into(), short(&it.text, 120));
    }
    let who = bot_look(&bot_of(e, &Default::default())).name;
    let text = match e.kind.as_str() {
        kind::INSTANCE_OUTPUT => it.text,
        _ if it.head.is_empty() => it.text,
        _ => format!(
            "{} · {}",
            it.head.split(" · ").next().unwrap_or(""),
            it.text
        ),
    };
    (who, short(&text, 120))
}

/// SVG 안의 `#RRGGBB` 색을 `#BBGGRR`로 바꾼다.
///
/// gpui 0.2.2는 SVG 그림을 RGBA 그대로 BGRA 텍스처에 올려 빨강과 파랑이 뒤바뀐다
/// (PNG·GIF는 바꿔 주는데 SVG만 빠졌다). 미리 뒤집어 두면 제 색으로 보인다.
pub fn swap_red_blue(svg: &[u8]) -> Vec<u8> {
    let mut out = svg.to_vec();
    let mut i = 0;
    while i + 7 <= out.len() {
        if out[i] == b'#' && out[i + 1..i + 7].iter().all(|c| c.is_ascii_hexdigit()) {
            let end_ok = out
                .get(i + 7)
                .map(|c| !c.is_ascii_hexdigit())
                .unwrap_or(true);
            if end_ok {
                out.swap(i + 1, i + 5);
                out.swap(i + 2, i + 6);
                i += 7;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// 봇의 지금 상태. 따로 점이나 배지를 달지 않고 아바타의 눈으로 보여 준다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mood {
    /// 대화 속 얼굴: 눈을 뜨고 정면을 본다.
    Talk,
    /// 쉬는 중: 눈을 감고 있다.
    Rest,
    /// 일하는 중: 눈꺼풀을 내리고 아래를 본다.
    Work,
    /// 사람을 기다림(승인·질문): 눈썹을 올리고 위를 본다.
    Wait,
    /// 막힘·실패: 걱정하는 눈썹.
    Stuck,
    /// 끝남: 웃는 눈.
    Done,
}

impl Mood {
    pub fn label(self) -> &'static str {
        match self {
            Mood::Talk => "",
            Mood::Rest => "쉬는 중",
            Mood::Work => "일하는 중",
            Mood::Wait => "답을 기다림",
            Mood::Stuck => "막힘",
            Mood::Done => "끝남",
        }
    }
}

/// 카드와 그 카드의 봇 인스턴스 상태로 표정을 고른다.
pub fn mood_of(card_status: &str, needs_you: bool, instance_state: Option<&str>) -> Mood {
    if needs_you {
        return Mood::Wait;
    }
    match CardStatus::parse(card_status) {
        Some(CardStatus::Blocked | CardStatus::Failed) => return Mood::Stuck,
        Some(CardStatus::Done) => return Mood::Done,
        Some(CardStatus::WaitingHuman) => return Mood::Wait,
        _ => {}
    }
    match instance_state.and_then(InstanceState::parse) {
        Some(InstanceState::Busy | InstanceState::Starting) => Mood::Work,
        _ => Mood::Rest,
    }
}

/// 봇 아바타 SVG: 둥근 사각형 몸에 눈 두 개, 봇마다 소품 하나.
/// 세부는 줄이고(작은 크기에서도 읽히게) 눈으로 상태를 보여 준다.
pub fn bot_svg(key: &str, color: u32, mood: Mood) -> String {
    const INK: &str = "#141824";
    let body = format!("#{color:06x}");
    let mut s = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 64 64">"##,
    );
    // 소품(몸 뒤)
    match key {
        "researcher" => s.push_str(&format!(
            r##"<rect x="30.5" y="3" width="3" height="10" rx="1.5" fill="{INK}"/><circle cx="32" cy="4.5" r="4" fill="#ffe27a"/>"##
        )),
        "orchestrator" => s.push_str(
            r##"<path d="M19 15 L21 3 L27 9 L32 1 L37 9 L43 3 L45 15 Z" fill="#ffd25e"/>"##,
        ),
        _ => {}
    }
    s.push_str(&format!(
        r##"<rect x="5" y="11" width="54" height="51" rx="20" fill="{body}"/>"##
    ));
    if key == "worker" {
        s.push_str(r##"<path d="M13 21 Q13 5 32 5 Q51 5 51 21 Z" fill="#ffc83d"/><rect x="9" y="18" width="46" height="5" rx="2.5" fill="#f2a900"/>"##);
    }
    // 눈
    let (lx, rx, ey) = (23.0f32, 41.0f32, 39.0f32);
    match mood {
        Mood::Rest => {
            for x in [lx, rx] {
                s.push_str(&format!(
                    r##"<path d="M{} {ey} Q{x} {} {} {ey}" stroke="{INK}" stroke-width="3" fill="none" stroke-linecap="round"/>"##,
                    x - 6.0,
                    ey + 4.0,
                    x + 6.0
                ));
            }
        }
        Mood::Done => {
            for x in [lx, rx] {
                s.push_str(&format!(
                    r##"<path d="M{} {} Q{x} {} {} {}" stroke="{INK}" stroke-width="3" fill="none" stroke-linecap="round"/>"##,
                    x - 6.0,
                    ey + 2.0,
                    ey - 6.0,
                    x + 6.0,
                    ey + 2.0
                ));
            }
        }
        _ => {
            let (ry, dx, dy) = match mood {
                Mood::Wait => (8.5, 0.0, -3.0),
                Mood::Work => (7.0, 1.5, 2.5),
                _ => (7.5, 0.0, 0.5),
            };
            for x in [lx, rx] {
                s.push_str(&format!(
                    r##"<ellipse cx="{x}" cy="{ey}" rx="6.5" ry="{ry}" fill="#ffffff"/><circle cx="{}" cy="{}" r="3.4" fill="{INK}"/>"##,
                    x + dx,
                    ey + dy
                ));
            }
            match mood {
                // 눈꺼풀: 몸 색으로 눈 위쪽을 덮는다
                Mood::Work => {
                    for x in [lx, rx] {
                        s.push_str(&format!(
                            r##"<rect x="{}" y="{}" width="15" height="6" fill="{body}"/>"##,
                            x - 7.5,
                            ey - 9.0
                        ));
                    }
                }
                Mood::Wait => s.push_str(&format!(
                    r##"<path d="M17 26 Q23 22 29 26 M35 26 Q41 22 47 26" stroke="{INK}" stroke-width="2.6" fill="none" stroke-linecap="round"/>"##
                )),
                Mood::Stuck => s.push_str(&format!(
                    r##"<path d="M17 29 L28 26 M36 26 L47 29" stroke="{INK}" stroke-width="2.6" fill="none" stroke-linecap="round"/>"##
                )),
                _ => {}
            }
        }
    }
    if key == "reviewer" {
        s.push_str(&format!(
            r##"<g fill="none" stroke="{INK}" stroke-width="2.4"><circle cx="{lx}" cy="{ey}" r="9.5"/><circle cx="{rx}" cy="{ey}" r="9.5"/><path d="M32.5 38 L31.5 38"/></g>"##
        ));
    }
    s.push_str("</svg>");
    s
}

// ---------- 백엔드와 상주 서비스(설정 → 일반) ----------

/// 백엔드 칸의 제목과 설명.
pub fn backend_text(kind: crate::local::BackendKind) -> (&'static str, &'static str) {
    use crate::local::BackendKind as K;
    match kind {
        K::Service => (
            "서비스로 상주 중",
            "로그인하면 뜨고, 앱을 닫아도 워커가 계속 돕니다",
        ),
        K::External => (
            "따로 띄운 서버",
            "앱을 닫아도 서버는 계속 돕니다. 앱은 붙기만 합니다",
        ),
        K::Embedded => (
            "앱 안의 로컬 백엔드",
            "앱을 닫으면 백엔드와 워커가 함께 멈춥니다",
        ),
    }
}

/// 서비스 상태 한 줄.
pub fn service_line(v: &crate::local::ServiceView) -> String {
    let st = &v.status;
    let state = match (st.installed, st.running, st.starting, st.loaded) {
        (false, ..) => "설치 안 됨",
        (true, true, _, _) => "실행 중",
        (true, false, true, _) => "멈춤 · 곧 다시 띄웁니다",
        (true, false, false, true) => "멈춤",
        (true, false, false, false) => "설치됨 · 올라가 있지 않음",
    };
    format!("백그라운드 서비스 · {state}")
}

/// 서비스 줄 아래 흐린 줄: 서비스 관리자와 pid.
pub fn service_detail(v: &crate::local::ServiceView) -> String {
    match (v.status.running, v.status.pid) {
        (true, Some(p)) => format!("{} · pid {p}", v.platform),
        _ => v.platform.to_string(),
    }
}

/// 설치 단추 아래 안내. 누르면 무엇이 바뀌는지 미리 알린다.
pub fn service_hint(v: &crate::local::ServiceView) -> Option<&'static str> {
    use crate::local::BackendKind as K;
    match (v.status.installed, v.current) {
        (false, K::Embedded) => {
            Some("설치하면 로컬 백엔드를 닫고 서비스가 이어받습니다. 돌던 워커는 멈춥니다")
        }
        (false, K::External) => Some("지금 서버가 끝나면 서비스가 이어받습니다"),
        (true, K::Service) => {
            Some("제거하면 서비스와 워커가 멈추고, 앱 안의 로컬 백엔드로 돌아갑니다")
        }
        _ => None,
    }
}

// ---------- 워크트리 수명 ----------

/// 카드 패널의 워크트리 한 줄(레포마다 마지막 셋업·정리 이벤트).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLine {
    pub repo: String,
    /// 한 줄 설명.
    pub text: String,
    /// 서버가 남긴 자세한 설명(실패한 명령·남긴 파일). 없으면 빈 글.
    pub detail: String,
    /// 색 키: "ok" "warn" "err" "muted".
    pub tone: &'static str,
}

/// 셋업 단계의 결과를 짧은 한국어로(단계 조건과 같은 글).
fn setup_step_text(s: &SetupStep) -> String {
    run_result_text(&s.detail).unwrap_or_else(|| match s.exit_code {
        Some(c) => format!("종료 코드 {c}"),
        None => ellipsize(&s.detail, 40),
    })
}

/// 공유 경로를 걸지 못한 까닭. `code`(새 칸)로 만들고, 없는 예전 일지는 서버 영어 글을 읽는다.
pub fn link_problem(l: &SharedLink) -> String {
    let d = l.detail.trim();
    let code = l.code.as_deref().or_else(|| legacy_link_code(d));
    match code {
        Some("refused_path") => "쓸 수 없는 경로입니다(레포 안의 상대 경로만)".into(),
        Some("not_in_main") => "원본 체크아웃에 없습니다".into(),
        Some("outside_repo") => "레포 밖을 가리킵니다".into(),
        Some("tracked") => "git이 추적하는 경로라 공유하지 않습니다".into(),
        Some("outside_worktree") => "워크트리 밖을 가리킵니다".into(),
        Some("exists") => "워크트리에 이미 있습니다".into(),
        Some("no_main") => "원본 체크아웃을 찾지 못했습니다".into(),
        Some("io") => format!("링크를 걸지 못했습니다 · {}", ellipsize(d, 80)),
        _ => ellipsize(d, 80),
    }
}

/// 예전 일지의 공유 경로 오류 글 → 까닭 이름.
fn legacy_link_code(d: &str) -> Option<&'static str> {
    let starts = |p: &str| d.starts_with(p);
    if matches!(
        d,
        "empty path" | "absolute paths are refused" | ".git is refused" | ".. is refused"
    ) || starts("only plain relative paths")
    {
        Some("refused_path")
    } else if d == "not in the main checkout" {
        Some("not_in_main")
    } else if d == "resolves outside the repository" {
        Some("outside_repo")
    } else if starts("tracked by git") {
        Some("tracked")
    } else if d == "resolves outside the worktree" {
        Some("outside_worktree")
    } else if starts("already exists in the worktree") {
        Some("exists")
    } else if d == "main checkout not found" {
        Some("no_main")
    } else if [
        "cannot resolve: ",
        "mkdir: ",
        "symlink: ",
        "exclude: ",
        "git ",
    ]
    .iter()
    .any(|p| starts(p))
    {
        Some("io")
    } else {
        None
    }
}

/// 걸린 시간(밀리초)을 짧게.
fn short_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}초", ms as f64 / 1000.0)
    } else {
        format!("{}분 {}초", ms / 60_000, (ms % 60_000) / 1000)
    }
}

/// 남긴 이유. 대화 알약과 카드 패널 머리 줄이 함께 쓰므로 짧게(자세한 것은 `keep_detail`).
pub fn keep_reason_short(r: KeepReason) -> &'static str {
    match r {
        KeepReason::Dirty => "커밋하지 않은 변경",
        KeepReason::Unpushed => "올리지 않은 커밋",
        KeepReason::Running => "봇이 일하는 중",
        KeepReason::Error => "git 확인 실패",
    }
}

/// 남긴 까닭의 자세한 글. 새 칸(`facts`)으로 만들고, 없는 예전 일지는 서버 영어 글을 읽는다.
/// `running`은 이유 이름이 이미 말하므로 빈 글이다.
pub fn keep_detail(b: &CardWorktreePreserved) -> String {
    let f = &b.facts;
    match b.reason {
        KeepReason::Running => String::new(),
        KeepReason::Dirty if !f.shared_not_link.is_empty() => {
            not_link_text(&f.shared_not_link.join(", "))
        }
        KeepReason::Dirty if f.count > 0 => dirty_text(f.count, &f.files.join(", ")),
        KeepReason::Unpushed if f.commits > 0 => unpushed_text(f.commits, f.branch.as_deref()),
        KeepReason::Error => git_error_text(&b.detail),
        _ => keep_detail_legacy(&b.detail),
    }
}

fn not_link_text(list: &str) -> String {
    format!("공유 경로에 링크 대신 실제 파일이 있습니다: {list}")
}

fn dirty_text(n: u64, list: &str) -> String {
    let list = list.trim_end_matches(", …");
    let shown = list.split(", ").filter(|s| !s.is_empty()).count() as u64;
    let more = if n > shown && shown > 0 {
        format!(" 외 {}개", n - shown)
    } else {
        String::new()
    };
    if list.is_empty() {
        format!("커밋하지 않은 파일 {n}개")
    } else {
        format!("커밋하지 않은 파일 {n}개: {list}{more}")
    }
}

fn unpushed_text(n: u64, branch: Option<&str>) -> String {
    match branch {
        Some(b) if !b.is_empty() => format!("{b} 브랜치의 커밋 {n}개"),
        _ => format!("브랜치 밖(detached HEAD)의 커밋 {n}개"),
    }
}

/// git 오류: 마지막 줄만(도구 출력 그대로). `git <인자>: ` 머리는 뗀다.
fn git_error_text(detail: &str) -> String {
    let last = detail.lines().rev().map(str::trim).find(|l| !l.is_empty());
    let Some(last) = last else {
        return String::new();
    };
    let tail = match last.split_once(": ") {
        Some((head, rest)) if head.starts_with("git ") || head == "rev-list" => rest,
        _ => last,
    };
    format!("git 오류 · {}", ellipsize(tail, 120))
}

/// 예전 일지(새 칸 없음): 서버가 쓰던 영어 모양을 읽는다. 모르는 모양이면 그대로.
fn keep_detail_legacy(d: &str) -> String {
    let d = d.trim();
    if let Some(list) = d.strip_prefix("shared path is a real file or folder here, not the link: ")
    {
        return not_link_text(list);
    }
    if let Some((n, list)) = d
        .split_once(" uncommitted or untracked ")
        .and_then(|(n, r)| Some((n.parse::<u64>().ok()?, r.split_once(": ")?.1)))
    {
        return dirty_text(n, list);
    }
    if let Some((n, rest)) = d.split_once(' ') {
        if let (Ok(n), Some(on)) = (
            n.parse::<u64>(),
            rest.strip_prefix("commits on ")
                .or_else(|| rest.strip_prefix("commit on "))
                .and_then(|r| r.strip_suffix(" not pushed or merged")),
        ) {
            return unpushed_text(n, Some(on).filter(|b| *b != "detached HEAD"));
        }
    }
    d.to_string()
}

/// 대화에 쓰는 워크트리 한 줄(레포 이름 + 글, 색). 남긴 워크트리는 대화 알약이 좁아
/// 짧은 이유만 쓴다(자세한 것은 카드 패널).
fn worktree_thread_text(e: &EventRow) -> Option<(String, &'static str)> {
    let repo = e.body["repo"].as_str().unwrap_or("");
    let (text, tone) = match e.body_as::<CardWorktreePreserved>() {
        Some(b) if e.kind == kind::CARD_WORKTREE_PRESERVED => {
            let mut t = format!("워크트리 남김 · {}", keep_reason_short(b.reason));
            if b.reason == KeepReason::Running && b.trigger == CleanupTrigger::Done {
                t.push_str(" · 봇이 끝나면 다시 정리");
            }
            (t, "warn")
        }
        _ => worktree_event(e).map(|(t, _, tone)| (t, tone))?,
    };
    Some((format!("{repo} {text}").trim().to_string(), tone))
}

/// 워크트리 이벤트 하나의 (한 줄, 자세히, 색). 워크트리 종류가 아니거나 본문이 어긋나면 `None`.
pub fn worktree_event(e: &EventRow) -> Option<(String, String, &'static str)> {
    match e.kind.as_str() {
        kind::CARD_WORKTREE_SETUP => {
            let b = e.body_as::<CardWorktreeSetup>()?;
            let bad_links = b.shared.iter().filter(|l| !l.ok).count();
            let links = b.shared.len() - bad_links;
            let mut text = if b.ok {
                let total: u64 = b.steps.iter().map(|s| s.ms).sum();
                if b.steps.is_empty() {
                    "워크트리를 준비했습니다".to_string()
                } else {
                    format!("준비 완료 · 명령 {}개 · {}", b.steps.len(), short_ms(total))
                }
            } else {
                let last = b.steps.last();
                let mut t = format!(
                    "준비 명령 실패 · {}",
                    last.map(|s| format!("`{}` {}", ellipsize(&s.cmd, 40), setup_step_text(s)))
                        .unwrap_or_default()
                );
                if b.required {
                    t.push_str(" · 워커를 띄우지 않습니다");
                }
                t
            };
            if links > 0 {
                text.push_str(&format!(" · 공유 경로 {links}개 연결"));
            }
            if bad_links > 0 {
                text.push_str(&format!(" · 공유 경로 {bad_links}개 연결 실패"));
            }
            let mut detail: Vec<String> = vec![];
            // 시작하지 못한 명령은 까닭을 먼저 적는다(출력은 로그에 있다).
            if let Some(s) = b.steps.last().filter(|s| {
                !b.ok
                    && (s.detail.starts_with("failed to start")
                        || s.detail.starts_with("wait failed"))
            }) {
                detail.push(spawn_error_text(s.error_kind.as_deref(), &s.detail, true));
            }
            detail.extend(
                b.shared
                    .iter()
                    .filter(|l| !l.ok)
                    .map(|l| format!("{}: {}", l.path, link_problem(l))),
            );
            if !b.ok && !b.log.is_empty() {
                detail.push(format!("로그 {}", b.log));
            }
            let tone = if !b.ok {
                "err"
            } else if bad_links > 0 {
                "warn"
            } else {
                "ok"
            };
            Some((text, detail.join(" · "), tone))
        }
        kind::CARD_WORKTREE_PRESERVED => {
            let b = e.body_as::<CardWorktreePreserved>()?;
            // 머리 줄은 패널 폭에 들게 짧게, 자세한 것은 아래 줄에.
            let text = format!("워크트리 남김 · {}", keep_reason_short(b.reason));
            let mut detail = keep_detail(&b);
            // 끝난 카드의 봇이 멈추면 서버가 다시 정리한다.
            if b.reason == KeepReason::Running && b.trigger == CleanupTrigger::Done {
                if !detail.is_empty() {
                    detail.push_str(" · ");
                }
                detail.push_str("봇이 끝나면 다시 정리합니다");
            }
            Some((text, detail, "warn"))
        }
        kind::CARD_WORKTREE_REMOVED => {
            let b = e.body_as::<CardWorktreeRemoved>()?;
            let text = if b.forced {
                "워크트리를 강제로 지웠습니다"
            } else {
                "워크트리를 정리했습니다"
            };
            Some((text.to_string(), String::new(), "muted"))
        }
        _ => None,
    }
}

/// 설치가 끝난 뒤 알릴 말.
pub fn service_installed_text(r: &jc_server::service::Installed) -> String {
    use jc_server::service::Change;
    let head = match (r.change, r.started) {
        (Change::Created, _) => "서비스로 설치했습니다. 이제 앱을 닫아도 워커가 계속 돕니다",
        (Change::Updated, _) => "서비스 설정을 고쳐 다시 띄웠습니다",
        (Change::Unchanged, true) => "서비스를 다시 올렸습니다",
        (Change::Unchanged, false) => "이미 서비스로 설치돼 있습니다",
    };
    match r.notes.first() {
        Some(n) => format!("{head} · {}", polite(n)),
        None => head.to_string(),
    }
}

/// 카드 이벤트에서 레포마다 마지막 워크트리 상태를 뽑는다(처음 나온 레포 순서).
pub fn worktree_lines(events: &[EventRow]) -> Vec<WorktreeLine> {
    let mut out: Vec<(u64, WorktreeLine)> = vec![];
    for e in events {
        let Some((text, detail, tone)) = worktree_event(e) else {
            continue;
        };
        let repo = e.body["repo"].as_str().unwrap_or("").to_string();
        let line = WorktreeLine {
            repo: repo.clone(),
            text,
            detail,
            tone,
        };
        match out.iter_mut().find(|(_, l)| l.repo == repo) {
            Some((seq, l)) if e.seq >= *seq => {
                *seq = e.seq;
                *l = line;
            }
            Some(_) => {}
            None => out.push((e.seq, line)),
        }
    }
    out.into_iter().map(|(_, l)| l).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Instance;

    #[test]
    fn service_texts_follow_state() {
        use crate::local::{BackendKind as K, ServiceView};
        use jc_server::service::{Change, Installed, Status};
        let mut v = ServiceView {
            current: K::Embedded,
            platform: "launchd",
            id: "jadecode-a-1".into(),
            unit: "/u".into(),
            log: "/l".into(),
            status: Status::default(),
        };
        assert_eq!(service_line(&v), "백그라운드 서비스 · 설치 안 됨");
        assert_eq!(service_detail(&v), "launchd");
        assert!(service_hint(&v).unwrap().contains("로컬 백엔드를 닫고"));
        v.current = K::External;
        assert!(service_hint(&v).unwrap().contains("이어받습니다"));
        v.status = Status {
            installed: true,
            loaded: true,
            running: true,
            starting: false,
            pid: Some(42),
        };
        v.current = K::Service;
        assert_eq!(service_line(&v), "백그라운드 서비스 · 실행 중");
        assert_eq!(service_detail(&v), "launchd · pid 42");
        assert!(service_hint(&v)
            .unwrap()
            .contains("로컬 백엔드로 돌아갑니다"));
        v.status.running = false;
        v.status.starting = true;
        assert_eq!(
            service_line(&v),
            "백그라운드 서비스 · 멈춤 · 곧 다시 띄웁니다"
        );
        assert_eq!(service_detail(&v), "launchd");
        v.status.starting = false;
        assert_eq!(service_line(&v), "백그라운드 서비스 · 멈춤");
        v.status.loaded = false;
        assert_eq!(
            service_line(&v),
            "백그라운드 서비스 · 설치됨 · 올라가 있지 않음"
        );
        // 서비스가 설치돼 있는데 다른 서버에 붙어 있으면 따로 말하지 않는다.
        v.current = K::External;
        assert_eq!(service_hint(&v), None);

        assert_eq!(backend_text(K::Service).0, "서비스로 상주 중");
        assert!(backend_text(K::Embedded).1.contains("함께 멈춥니다"));

        let mut r = Installed {
            change: Change::Created,
            started: true,
            unit: "/u".into(),
            log: "/l".into(),
            notes: vec![],
        };
        assert!(service_installed_text(&r).starts_with("서비스로 설치했습니다"));
        r.change = Change::Unchanged;
        r.started = false;
        r.notes = vec!["로그아웃하면 멈춘다".into()];
        assert_eq!(
            service_installed_text(&r),
            "이미 서비스로 설치돼 있습니다 · 로그아웃하면 멈춥니다"
        );
    }

    #[test]
    fn local_errors_are_korean_with_a_dot() {
        let t = |what: &str, chain: &[&str]| {
            let c: Vec<String> = chain.iter().map(|s| s.to_string()).collect();
            local_error_text(what, &c)
        };
        // 서비스 명령 실패: 머리는 두고 도구 출력은 마지막 줄만.
        assert_eq!(
            t(
                "서비스를 설치하지 못했습니다",
                &["systemctl --user enable --now 실패: 종료 코드 1"]
            ),
            "서비스를 설치하지 못했습니다 · systemctl --user enable --now 실패 · 종료 코드 1"
        );
        assert_eq!(
            t(
                "서비스를 설치하지 못했습니다",
                &["systemctl --user daemon-reload 실패: Failed to connect\nbus down (사용자 systemd가 도는지 확인하라)"]
            ),
            "서비스를 설치하지 못했습니다 · systemctl --user daemon-reload 실패 · bus down (사용자 systemd가 도는지 확인하세요)"
        );
        assert_eq!(
            t(
                "서비스를 지우지 못했습니다",
                &["launchctl bootout 실패: 종료 코드 5 (유닛은 남겨 두었다: /u.plist)"]
            ),
            "서비스를 지우지 못했습니다 · launchctl bootout 실패 · 종료 코드 5 (유닛은 남겨 두었습니다: /u.plist)"
        );
        // 파일 일: 바깥 맥락과 맨 안쪽 io 까닭.
        assert_eq!(
            t(
                "서비스를 설치하지 못했습니다",
                &["만들 수 없다: /h/.config/systemd/user", "Permission denied (os error 13)"]
            ),
            "서비스를 설치하지 못했습니다 · 폴더를 만들 수 없습니다 · /h/.config/systemd/user · Permission denied (os error 13)"
        );
        // `-다` 말끝.
        for (raw, want) in [
            (
                "이 운영체제에는 서비스 설치를 지원하지 않는다",
                "이 운영체제에는 서비스 설치를 지원하지 않습니다",
            ),
            (
                "jadecode 워크스페이스가 아니다(jadecode.toml 없음): /w",
                "jadecode 워크스페이스가 아닙니다(jadecode.toml 없음) · /w",
            ),
            (
                "jadecode 실행 파일을 찾을 수 없다(절대 경로여야 한다): x",
                "jadecode 실행 파일을 찾을 수 없습니다(절대 경로여야 합니다) · x",
            ),
            (
                "환경 변수 \"A\"에 제어 문자가 있어 서비스로 설치할 수 없다",
                "환경 변수 \"A\"에 제어 문자가 있어 서비스로 설치할 수 없습니다",
            ),
            (
                "워크스페이스 경로에 제어 문자가 있어 서비스로 설치할 수 없다: \"/a\\nb\"",
                "워크스페이스 경로에 제어 문자가 있어 서비스로 설치할 수 없습니다 · \"/a\\nb\"",
            ),
            ("HOME이 없다", "HOME이 없습니다"),
            ("쓸 수 없다: /u.tmp", "파일을 쓸 수 없습니다 · /u.tmp"),
            ("지울 수 없다: /u", "파일을 지울 수 없습니다 · /u"),
            // 도구 출력(영어)은 그대로.
            (
                "curl: (6) Could not resolve host",
                "curl: (6) Could not resolve host",
            ),
        ] {
            assert_eq!(polite(raw), want, "{raw}");
        }
        // 까닭이 없으면 머리만, 같은 줄은 한 번만.
        assert_eq!(t("업데이트하지 못했습니다", &[]), "업데이트하지 못했습니다");
        assert_eq!(
            t("업데이트하지 못했습니다", &["종료 코드 1", "종료 코드 1"]),
            "업데이트하지 못했습니다 · 종료 코드 1"
        );
        let nf = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(
            spawn_io_text("xdg-open", &nf),
            "xdg-open 명령을 찾지 못했습니다"
        );
        let pd = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(spawn_io_text("open", &pd), "open 실행 권한이 없습니다");
        let other = std::io::Error::other("boom");
        assert_eq!(
            spawn_io_text("open", &other),
            "open 명령을 실행하지 못했습니다 · boom"
        );
    }

    #[test]
    fn goal_summary_prefers_goal_section() {
        let md = "# Safari 버튼\n\n배경 설명입니다.\n\n## 목표\n\n내보내기 버튼이 Safari에서 동작한다.\n";
        assert_eq!(goal_summary(md), "내보내기 버튼이 Safari에서 동작한다.");
        assert_eq!(goal_summary("# 제목만\n"), "제목만");
        assert_eq!(goal_summary("첫 문단\n"), "첫 문단");
    }

    #[test]
    fn moods_follow_card_and_instance() {
        assert_eq!(mood_of("working", false, Some("busy")), Mood::Work);
        assert_eq!(mood_of("working", true, Some("busy")), Mood::Wait);
        assert_eq!(mood_of("blocked", false, None), Mood::Stuck);
        assert_eq!(mood_of("done", false, None), Mood::Done);
        assert_eq!(mood_of("working", false, Some("idle")), Mood::Rest);
    }

    #[test]
    fn bot_svg_is_well_formed_for_every_mood() {
        for key in ["orchestrator", "worker", "reviewer", "researcher", "custom"] {
            for m in [
                Mood::Talk,
                Mood::Rest,
                Mood::Work,
                Mood::Wait,
                Mood::Stuck,
                Mood::Done,
            ] {
                let s = bot_svg(key, 0x6e98ff, m);
                assert!(s.starts_with("<svg") && s.ends_with("</svg>"));
                assert!(s.contains("#6e98ff"));
                assert!(!s.contains("NaN"));
            }
        }
    }
    use serde_json::json;

    fn ev(seq: u64, topic: &str, kind: &str, body: serde_json::Value) -> EventRow {
        EventRow {
            seq,
            ts: 0,
            topic: topic.into(),
            kind: kind.into(),
            body,
        }
    }

    fn card(path: &str, status: &str, stage: &str) -> Card {
        Card {
            path: path.into(),
            id: path.into(),
            title: path.into(),
            project: path.split('/').nth(1).unwrap_or("").into(),
            stage: stage.into(),
            status: status.into(),
            last: None,
            pr: None,
        }
    }

    #[test]
    fn groups_by_attention() {
        let mut s = BoardSnapshot::default();
        s.cards.push(card("work/a/1", "idle", "refine"));
        s.cards.push(card("work/a/2", "blocked", "implement"));
        s.cards.push(card("work/a/3", "done", "report"));
        s.cards.push(card("work/a/4", "idle", "implement"));
        s.cards.push(card("work/b/5", "idle", "implement"));
        s.instances.push(Instance {
            id: "w1".into(),
            card: Some("work/a/4".into()),
            ..Default::default()
        });
        s.pending_permissions
            .push(ev(9, "project/a/card/1", "permission.requested", json!({})));
        let g = group_cards(&s, Some("a"));
        let labels: Vec<_> = g.iter().map(|x| x.0).collect();
        assert_eq!(
            labels,
            vec![Attention::NeedsYou, Attention::Running, Attention::Done]
        );
        assert_eq!(g[0].1.len(), 2);
        assert_eq!(
            group_cards(&s, None)
                .iter()
                .map(|x| x.1.len())
                .sum::<usize>(),
            5
        );
    }

    /// 집합으로 찾는 결과가 카드마다 `topic_matches`로 훑던 것과 같다.
    #[test]
    fn attention_map_matches_segment_prefixes() {
        let mut s = BoardSnapshot::default();
        for p in ["work/a/1", "work/a/11", "work/a/2", "work/a/3", "work/b/1"] {
            s.cards.push(card(p, "idle", "implement"));
        }
        // 하위 주제는 그 카드에 맞고, 이름이 겹치는 다른 카드(11)에는 맞지 않는다.
        s.pending_permissions.push(ev(
            1,
            "project/a/card/1/sub",
            "permission.requested",
            json!({}),
        ));
        s.messages.push(ev(
            2,
            "project/a/card/2",
            "msg.ask",
            json!({"question":"?"}),
        ));
        s.instances.push(Instance {
            id: "w".into(),
            card: Some("work/a/3".into()),
            ..Default::default()
        });
        let m = attention_map(&s);
        assert_eq!(m["work/a/1"], Attention::NeedsYou);
        assert_eq!(m["work/a/11"], Attention::Idle);
        assert_eq!(m["work/a/2"], Attention::NeedsYou);
        assert_eq!(m["work/a/3"], Attention::Running);
        assert_eq!(m["work/b/1"], Attention::Idle);
        let q: Vec<String> = open_questions(&s).into_iter().map(|e| e.topic).collect();
        for c in &s.cards {
            let slow = pending_permissions_of(&s, &c.path) > 0
                || q.iter().any(|t| topic_is_card(t, &c.path));
            assert_eq!(m[&c.path] == Attention::NeedsYou, slow, "{}", c.path);
            assert_eq!(attention(&s, c), m[&c.path]);
        }
    }

    #[test]
    fn history_follows_recent_and_detects_gaps() {
        let key = "project/a/card/1";
        let mut hist = vec![ev(10, key, "msg.ask", json!({}))];
        let mut synced = 12;
        let recent = vec![
            ev(11, key, "msg.human", json!({})),
            ev(13, "project/a/card/1/sub", "instance.output", json!({})),
            ev(14, "project/a/card/2", "msg.ask", json!({})),
            ev(15, key, "card.file_changed", json!({})),
            ev(16, key, "msg.report", json!({})),
        ];
        assert!(sync_history(key, &mut hist, &mut synced, &recent));
        assert_eq!(
            hist.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![10, 13, 16]
        );
        assert_eq!(synced, 16);
        // 다시 불러도 같은 것을 두 번 붙이지 않는다.
        assert!(sync_history(key, &mut hist, &mut synced, &recent));
        assert_eq!(hist.len(), 3);
        // recent가 앞부분을 잃었다(전역 상한·재연결): 빈틈이니 다시 불러야 한다.
        let later = vec![ev(40, key, "msg.ask", json!({}))];
        assert!(!sync_history(key, &mut hist, &mut synced, &later));
        assert_eq!(hist.len(), 3);
        assert_eq!(synced, 16);
        // 오케스트레이터는 프로젝트 주제와 정확히 같은 것만.
        let mut oh = vec![];
        let mut os = 0;
        let r = vec![
            ev(1, "project/a", "msg.report", json!({})),
            ev(2, "project/a/card/1", "msg.report", json!({})),
            ev(3, "project/a/intake", "msg.ask", json!({})),
        ];
        assert!(sync_history("orch/a", &mut oh, &mut os, &r));
        assert_eq!(oh.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 3]);
    }

    #[test]
    fn open_history_stays_within_load_limit() {
        // 열어 둔 카드 대화는 실시간으로 이어 붙여도 처음 불러온 길이를 넘지 않는다.
        let key = "project/a/card/1";
        let mut hist: Vec<EventRow> = (1..=CARD_HISTORY_LIMIT as u64)
            .map(|s| ev(s, key, "msg.report", json!({})))
            .collect();
        let mut synced = CARD_HISTORY_LIMIT as u64;
        let recent: Vec<EventRow> = (synced + 1..=synced + 300)
            .map(|s| ev(s, key, "msg.report", json!({})))
            .collect();
        assert!(sync_history(key, &mut hist, &mut synced, &recent));
        assert_eq!(hist.len(), CARD_HISTORY_LIMIT);
        assert_eq!(hist.first().map(|e| e.seq), Some(301));
        assert_eq!(hist.last().map(|e| e.seq), Some(synced));
        assert_eq!(history_cap("orch/a"), ORCH_HISTORY_LIMIT);
    }

    #[test]
    fn chat_markdown_parses_bot_text_and_skips_permissions() {
        let rows = vec![ChatRow::Bot {
            instance: "w-1".into(),
            bot: "worker".into(),
            ts: 0,
            entries: vec![
                ChatEntry::Text {
                    seq: 1,
                    text: "# **제목**\n\n- __항목__".into(),
                },
                ChatEntry::Notice {
                    seq: 2,
                    kind: "permission.requested".into(),
                    head: String::new(),
                    text: "Bash **x**".into(),
                    tone: "warn",
                },
                ChatEntry::Notice {
                    seq: 3,
                    kind: "msg.ask".into(),
                    head: String::new(),
                    text: "고를까요?".into(),
                    tone: "warn",
                },
            ],
        }];
        let m = chat_markdown(&rows);
        assert_eq!(
            m[&1],
            vec![
                MdBlock::Heading(1, "제목".into()),
                MdBlock::Bullet(0, "항목".into())
            ]
        );
        assert!(!m.contains_key(&2));
        assert_eq!(m[&3], vec![MdBlock::Para("고를까요?".into())]);
    }

    #[test]
    fn recent_keys_evict_oldest_but_keep_open() {
        let mut k = RecentKeys::default();
        for x in ["a", "b", "c", "d"] {
            k.touch(x);
        }
        k.touch("a");
        // 순서: b c d a. b는 열려 있으니 남기고 c를 버린다.
        assert_eq!(k.evict(3, &["b"]), vec!["c".to_string()]);
        assert_eq!(k.evict(3, &["b"]), Vec::<String>::new());
    }

    #[test]
    fn stages_keep_default_order() {
        let mut s = BoardSnapshot::default();
        s.cards.push(card("work/a/1", "idle", "verify"));
        s.cards.push(card("work/a/2", "idle", "custom"));
        s.cards.push(card("work/a/3", "idle", "refine"));
        assert_eq!(
            ordered_stages(&s, None),
            vec!["refine", "implement", "verify", "pr", "report", "custom"]
        );
        assert_eq!(ordered_stages(&BoardSnapshot::default(), None).len(), 5);
    }

    #[test]
    fn questions_close_after_human_reply() {
        let mut s = BoardSnapshot::default();
        s.messages.push(ev(
            1,
            "project/a/card/1",
            "msg.ask",
            json!({"question":"q?"}),
        ));
        s.messages.push(ev(
            2,
            "project/a/card/2",
            "msg.ask",
            json!({"question":"r?"}),
        ));
        s.recent.push(ev(
            3,
            "project/a/card/1",
            "msg.human",
            json!({"text":"yes"}),
        ));
        let q = open_questions(&s);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].seq, 2);
        assert_eq!(inbox(&s).len(), 1);
    }

    fn actor(role: &str, inst: &str, card: Option<&str>) -> serde_json::Value {
        json!({"role":role,"instance":inst,"card":card})
    }

    fn direct(to: &str, from: serde_json::Value) -> serde_json::Value {
        json!({"to":to,"text":"이렇게 해","reply_to":null,"actor":from})
    }

    /// 오케스트레이터가 워커에게 지시하면 그 워커의 질문은 닫힌다.
    #[test]
    fn instruction_to_the_asker_closes_its_question() {
        let card = "project/p/card/c1";
        let mut s = BoardSnapshot::default();
        s.messages.push(ev(
            1,
            card,
            "msg.ask",
            json!({"question":"어느 쪽?","actor":actor("worker","w-1",Some("work/p/c1"))}),
        ));
        assert_eq!(open_questions(&s).len(), 1);
        s.messages.push(ev(
            2,
            card,
            "msg.instruction",
            direct("w-1", actor("orchestrator", "o-1", None)),
        ));
        assert!(open_questions(&s).is_empty());
    }

    /// 오케스트레이터가 카드 없는 워커에게 지시해도(같은 프로젝트 주제) 자기 질문은 열려 있다.
    #[test]
    fn instruction_to_another_bot_keeps_own_question() {
        let topic = "project/p";
        let mut s = BoardSnapshot::default();
        s.messages.push(ev(
            1,
            topic,
            "msg.ask",
            json!({"question":"배포할까요?","actor":actor("orchestrator","o-1",None)}),
        ));
        s.messages.push(ev(
            2,
            topic,
            "msg.instruction",
            direct("w-2", actor("orchestrator", "o-1", None)),
        ));
        s.messages.push(ev(
            3,
            topic,
            "msg.reply",
            direct("w-2", actor("orchestrator", "o-1", None)),
        ));
        let q = open_questions(&s);
        assert_eq!(q.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1]);
        assert_eq!(inbox(&s).len(), 1);
    }

    /// 워커가 오케스트레이터에게 답해도(오케스트레이터 주제에 남는다) 사람에게 한 질문은 열려 있다.
    #[test]
    fn worker_reply_to_orchestrator_keeps_its_question() {
        let topic = "project/p";
        let mut s = BoardSnapshot::default();
        s.messages.push(ev(
            1,
            topic,
            "msg.ask",
            json!({"question":"배포할까요?","actor":actor("orchestrator","o-1",None)}),
        ));
        s.messages.push(ev(
            2,
            topic,
            "msg.reply",
            direct("o-1", actor("worker", "w-1", Some("work/p/c1"))),
        ));
        let q = open_questions(&s);
        assert_eq!(q.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1]);
        assert_eq!(inbox(&s).len(), 1);
        // 본문에 역할이 없는 예전 질문은 떠 있는 인스턴스의 역할로 안다.
        let mut s = BoardSnapshot::default();
        s.instances.push(crate::board::Instance {
            id: "o-1".into(),
            role: "orchestrator".into(),
            ..Default::default()
        });
        s.messages.push(ev(
            1,
            topic,
            "msg.ask",
            json!({"question":"배포할까요?","instance":"o-1"}),
        ));
        s.messages.push(ev(
            2,
            topic,
            "msg.instruction",
            direct("o-1", actor("worker", "w-1", None)),
        ));
        assert_eq!(open_questions(&s).len(), 1);
        // 사람이 답하면 닫힌다.
        s.recent
            .push(ev(3, topic, "msg.human", json!({"text":"네"})));
        assert!(open_questions(&s).is_empty());
    }

    /// 사람이 직접 답하면 닫힌다. 봇이 보낸 예전 `msg.human`(`from`이 사람이 아님)은 닫지 않는다.
    #[test]
    fn human_message_closes_worker_question() {
        let card = "project/p/card/c1";
        let mut s = BoardSnapshot::default();
        s.messages.push(ev(
            1,
            card,
            "msg.ask",
            json!({"question":"어느 쪽?","actor":actor("worker","w-1",Some("work/p/c1"))}),
        ));
        s.recent.push(ev(
            2,
            card,
            "msg.human",
            json!({"instance":"w-1","text":"계속","from":"orchestrator"}),
        ));
        assert_eq!(open_questions(&s).len(), 1);
        s.recent.push(ev(
            3,
            card,
            "msg.human",
            json!({"instance":"w-1","text":"A로","from":"human"}),
        ));
        assert!(open_questions(&s).is_empty());
    }

    #[test]
    fn thread_merges_history_and_live() {
        let hist = vec![
            ev(1, "project/a/card/1", "card.created", json!({"title":"t"})),
            ev(
                2,
                "project/a/card/1",
                "instance.output",
                json!({"text":"hi"}),
            ),
        ];
        let recent = vec![
            ev(
                2,
                "project/a/card/1",
                "instance.output",
                json!({"text":"hi"}),
            ),
            ev(3, "project/a/card/1", "msg.human", json!({"text":"go"})),
            ev(4, "project/a/card/2", "msg.human", json!({"text":"other"})),
            ev(5, "project/a/card/1", "card.file_changed", json!({})),
            ev(6, "project/a", "msg.human", json!({"text":"orch"})),
        ];
        let t = thread(&hist, &recent, "project/a/card/1", false);
        assert_eq!(t.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2, 3]);
        let o = thread(&[], &recent, "project/a", true);
        assert_eq!(o.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![6]);
        assert_eq!(thread_item(&t[2]).bubble, Bubble::Human);
    }

    #[test]
    fn topics_name_their_card_and_project() {
        assert_eq!(
            card_of_topic("project/a/card/1/instance/i").as_deref(),
            Some("work/a/1")
        );
        assert_eq!(card_of_topic("project/a"), None);
        assert_eq!(project_of_topic("project/a/card/1").as_deref(), Some("a"));
        assert_eq!(project_of_topic("project/a/intake").as_deref(), Some("a"));
        assert_eq!(project_of_topic("project/a").as_deref(), Some("a"));
        assert_eq!(project_of_topic("global"), None);
        assert_eq!(project_of_topic("instance/i1"), None);
        assert_eq!(short("  가  나다라 ", 3), "가 나…");
        assert_eq!(default_brief("", " 제목 "), "제목");
    }

    /// 카드 미리보기의 봇은 말한 인스턴스로 찾는다(질문·권한 요청에는 `bot`이 없다).
    #[test]
    fn speaker_bot_resolves_through_instances() {
        let live = vec![Instance {
            id: "w-1".into(),
            bot: "reviewer".into(),
            card: Some("work/p/c1".into()),
            ..Default::default()
        }];
        let ask = ev(
            1,
            "project/p/card/c1",
            "msg.ask",
            json!({"question":"?","actor":{"role":"worker","instance":"w-1","card":"work/p/c1"}}),
        );
        assert_eq!(speaker_bot(&ask, &live).as_deref(), Some("reviewer"));
        let perm = ev(
            2,
            "project/p/card/c1",
            "permission.requested",
            json!({"instance":"w-1","tool":"Bash","tool_use_id":"t","input":{},"mode":"ask_human"}),
        );
        assert_eq!(speaker_bot(&perm, &live).as_deref(), Some("reviewer"));
        // 이미 끝난 인스턴스: id 앞글자로.
        assert_eq!(speaker_bot(&ask, &[]).as_deref(), Some("worker"));
        let human = ev(3, "project/p/card/c1", "msg.human", json!({"text":"go"}));
        assert_eq!(speaker_bot(&human, &live), None);
    }

    /// 실패한 턴은 그 내용(`text`)을 보인다.
    #[test]
    fn turn_error_shows_its_text() {
        let e = ev(
            3,
            "project/a/card/1",
            "instance.turn_error",
            json!({"instance":"w-1","turn":2,"text":"rate limited"}),
        );
        let it = thread_item(&e);
        assert_eq!(it.text, "턴 오류 · rate limited");
        assert_eq!(it.tone, "err");
        // 채팅에서도 그 봇의 턴 끝 줄로 보인다.
        let rows = chat_rows(&[e], &Default::default());
        assert!(
            matches!(&rows[0], ChatRow::System { text, .. } if text == "턴 오류 · rate limited"),
            "{rows:?}"
        );
        let text = |b: serde_json::Value| {
            thread_item(&ev(3, "project/a/card/1", "instance.turn_error", b)).text
        };
        // 알려진 끝 종류는 한국어로. 내용이 없어도 빈 줄이 아니다.
        assert_eq!(
            text(json!({"instance":"w-1","turn":2,"text":null,"subtype":"error_max_turns"})),
            "턴 한도에 닿았습니다"
        );
        assert_eq!(
            text(
                json!({"instance":"w-1","turn":2,"text":"API Error: 529 {\"type\":\"error\"}\nmore",
                "subtype":"error_during_execution"})
            ),
            "실행 중 오류 · API Error: 529 {\"type\":\"error\"}"
        );
        assert_eq!(
            text(json!({"instance":"w-1","turn":2,"text":"","subtype":"error_new"})),
            "턴이 오류로 끝났습니다"
        );
        assert_eq!(
            text(json!({"instance":"w-1","turn":2,"text":null})),
            "턴이 오류로 끝났습니다"
        );
    }

    #[test]
    fn instance_failures_read_in_korean() {
        let text = |b: serde_json::Value| {
            thread_item(&ev(3, "project/a/card/1", "instance.failed", b)).text
        };
        assert_eq!(
            text(
                json!({"instance":"w-1","error":"spawn /usr/local/bin/claude [\"-p\", \"--output-format\"]: No such file or directory (os error 2)",
                "phase":"respawn","code":"not_found","agent":"claude"})
            ),
            "봇을 다시 띄우지 못했습니다 · Claude Code 실행 파일을 찾지 못했습니다"
        );
        assert_eq!(
            text(
                json!({"instance":"w-1","error":"acp response timeout: deadline has elapsed",
                "phase":"brief","code":"timeout","agent":"opencode"})
            ),
            "봇에게 첫 지시를 넣지 못했습니다 · 에이전트가 답하지 않았습니다(시간 초과)"
        );
        for (code, want) in [
            ("permission_denied", "OpenCode를 실행할 권한이 없습니다"),
            ("spawn_failed", "OpenCode를 실행하지 못했습니다"),
            ("no_cwd", "작업 폴더가 없습니다"),
            ("closed", "에이전트 프로세스가 끝났습니다"),
            ("protocol", "에이전트 답을 읽지 못했습니다"),
        ] {
            assert_eq!(
                text(
                    json!({"instance":"w-1","error":"x","phase":"mcp_respawn","code":code,"agent":"opencode"})
                ),
                format!("봇을 다시 띄우지 못했습니다 · {want}")
            );
        }
        assert_eq!(driver_failure_text("other", None), None);
        // 예전 일지(새 칸 없음): 원문 글로 까닭을 찾고, 실행 인자 목록은 보이지 않는다.
        assert_eq!(
            text(json!({"instance":"w-1","error":"opencode not found in PATH"})),
            "봇을 띄우지 못했습니다 · OpenCode 실행 파일을 찾지 못했습니다"
        );
        assert_eq!(
            text(json!({"instance":"w-1","error":"acp response timeout"})),
            "봇을 띄우지 못했습니다 · 에이전트가 답하지 않았습니다(시간 초과)"
        );
        let s = text(
            json!({"instance":"w-1","error":"spawn /usr/local/bin/claude [\"-p\", \"--output-format\", \"stream-json\"]"}),
        );
        assert_eq!(
            s,
            "봇을 띄우지 못했습니다 · Claude Code를 실행하지 못했습니다"
        );
        assert!(!s.contains("stream-json"));
        assert_eq!(
            text(json!({"instance":"w-1","error":"boom"})),
            "봇을 띄우지 못했습니다 · boom"
        );
        assert_eq!(
            text(json!({"instance":"w-1","error":""})),
            "봇을 띄우지 못했습니다"
        );
    }

    /// 권한 결정은 `decision`에 있다. 허용이 거절로 보이면 안 된다.
    #[test]
    fn resolved_permission_shows_decision() {
        let body = |d: &str| json!({"instance":"w-1","tool":"Bash","decision":d,"source":"human","request_seq":7,"message":"사람"});
        let ok = thread_item(&ev(
            8,
            "project/a/card/1",
            "permission.resolved",
            body("allow"),
        ));
        assert_eq!(ok.text, "명령 실행 승인됨");
        let no = thread_item(&ev(
            9,
            "project/a/card/1",
            "permission.resolved",
            body("deny"),
        ));
        assert_eq!(no.text, "명령 실행 거절됨");
        // 정책 허용은 `message`가 없다.
        let policy = json!({"instance":"w-1","tool":"Read","decision":"allow","source":"policy","request_seq":3});
        let p = thread_item(&ev(4, "project/a/card/1", "permission.resolved", policy));
        assert_eq!(p.text, "파일 읽기 승인됨");
        // 데모 시드·옛 일지의 줄에는 `instance`·`tool`이 없다.
        let legacy = json!({"decision":"allow","source":"human","message":"","request_seq":3});
        let l = thread_item(&ev(5, "project/a/card/1", "permission.resolved", legacy));
        assert_eq!(l.text, "권한 요청 승인됨");
    }

    /// task.md를 읽지 못하면 스레드에 그 까닭이 보인다.
    #[test]
    fn file_invalid_shows_its_error() {
        let e = ev(
            5,
            "project/a/card/1",
            "card.file_invalid",
            json!({"hash":"h1","error":"앞머리 YAML 오류","source":"watch"}),
        );
        assert!(is_thread_event(&e.kind));
        let it = thread_item(&e);
        assert_eq!(it.bubble, Bubble::System);
        assert_eq!(it.text, "task.md 오류 · 앞머리 YAML 오류");
        let text = |b: serde_json::Value| {
            thread_item(&ev(5, "project/a/card/1", "card.file_invalid", b)).text
        };
        // 새 칸으로 만든다.
        assert_eq!(
            text(
                json!({"hash":"h","error":"no frontmatter","source":"watch","code":"no_frontmatter"})
            ),
            "task.md 오류 · 앞머리(---)가 없습니다"
        );
        assert_eq!(
            text(
                json!({"hash":"h","error":"mapping values are not allowed in this context at line 2 column 7",
                "source":"watch","code":"yaml","line":3,"column":7})
            ),
            "task.md 오류 · 3번째 줄 YAML 오류 (mapping values are not allowed in this context)"
        );
        assert_eq!(
            text(json!({"hash":"h","error":"","source":"watch","code":"yaml"})),
            "task.md 오류 · 앞머리 YAML 오류"
        );
        // 예전 일지는 파서 글로 까닭을 찾는다.
        for (raw, want) in [
            ("no frontmatter", "앞머리(---)가 없습니다"),
            (
                "frontmatter not closed",
                "앞머리가 닫히지 않았습니다(--- 줄이 없습니다)",
            ),
            (
                "frontmatter not a mapping",
                "앞머리가 `이름: 값` 모양이 아닙니다",
            ),
            ("something else", "something else"),
        ] {
            assert_eq!(
                text(json!({"hash":"h","error":raw,"source":"watch"})),
                format!("task.md 오류 · {want}")
            );
        }
        // 예전 목록과 같은 것은 그대로 보인다.
        assert!(is_thread_event("msg.ack") && is_thread_event("msg.anything"));
        assert!(!is_thread_event("card.file_changed"));
    }

    #[test]
    fn tool_lines_are_short() {
        let s = tool_summary("Bash", &json!({"command": "cargo test\n  --all"}));
        assert_eq!(s, "명령 실행 · cargo test --all");
        assert_eq!(
            tool_summary("mcp__jadecode__report", &json!({"summary":"done"})),
            "보고 · done"
        );
        assert_eq!(tool_summary("TodoWrite", &json!({})), "할 일 정리");
    }

    #[test]
    fn markdown_parses_common_blocks() {
        let md = "---\nid: x\n---\n# 제목\n\n본문 한 줄\n이어짐\n\n- 하나\n  - 둘\n- [x] 끝\n1. 첫째\n```\ncode\n```\n> 인용\n";
        let b = markdown_blocks(md);
        assert_eq!(
            b,
            vec![
                MdBlock::Heading(1, "제목".into()),
                MdBlock::Para("본문 한 줄 이어짐".into()),
                MdBlock::Bullet(0, "하나".into()),
                MdBlock::Bullet(1, "둘".into()),
                MdBlock::Check(true, "끝".into()),
                MdBlock::Bullet(0, "1. 첫째".into()),
                MdBlock::Code(vec!["code".into()]),
                MdBlock::Quote("인용".into()),
            ]
        );
    }

    #[test]
    fn intake_groups_and_counts() {
        use crate::board::IntakeItem;
        let it = |id: &str, st: &str, p: &str, seq: u64| IntakeItem {
            id: id.into(),
            state: st.into(),
            project: p.into(),
            seq,
            ..Default::default()
        };
        let items = vec![
            it("a", "new", "p", 1),
            it("b", "new", "p", 2),
            it("c", "reply_pending", "p", 3),
            it("d", "archived", "p", 4),
            it("e", "new", "q", 5),
        ];
        let g = group_intake(&items, Some("p"));
        assert_eq!(
            g.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec!["new", "reply_pending", "archived"]
        );
        assert_eq!(g[0].1[0].id, "b");
        assert_eq!(intake_attention(&items), 4);
        assert_eq!(default_brief("  a\n b  ", "t"), "a b");
        assert_eq!(default_brief("", "제목"), "제목");
    }

    #[test]
    fn collect_diff_in_card_repo() {
        let tmp = jc_core::testkit::TempRoot::new("jcvd");
        let root = tmp.path();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap()
        };
        if g(&["init", "-q"]).status.success() {
            std::fs::write(repo.join("a.txt"), "one\n").unwrap();
            g(&["add", "."]);
            g(&[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "init",
            ]);
            std::fs::write(repo.join("a.txt"), "two\n").unwrap();
            std::fs::write(repo.join("b.txt"), "new\n").unwrap();
            std::fs::write(repo.join("big.txt"), "x\n".repeat(200 << 10)).unwrap();
            let d = collect_diff(root, 1000);
            assert!(d.contains("## repo"), "{d}");
            assert!(d.contains("+two"), "{d}");
            // 작은 새 파일은 내용까지, 큰 새 파일은 이름만.
            assert!(d.contains("new file mode"), "{d}");
            assert!(d.contains("+new"), "{d}");
            assert!(d.contains("?? big.txt"), "{d}");
            let p = crate::diff::parse(&d);
            let paths: Vec<_> = p.files.iter().map(|f| f.path()).collect();
            assert_eq!(paths, ["a.txt", "b.txt", "big.txt"]);
            assert!(p.files[2].untracked);
        }
    }

    #[test]
    fn diff_reading_stops_at_line_cap() {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "yes x | head -n 100000"]);
        let far = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let (out, more) = read_lines_limited(c, 10, far).unwrap();
        assert!(more);
        assert_eq!(out.lines().count(), 10);
    }

    #[test]
    fn diff_reading_stops_at_deadline() {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "echo a; exec sleep 30"]);
        let t0 = std::time::Instant::now();
        let soon = t0 + std::time::Duration::from_millis(300);
        let (out, more) = read_lines_limited(c, 100, soon).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        assert!(more);
        assert_eq!(out, "a\n");
    }

    fn row(seq: u64, kind: &str, body: serde_json::Value) -> EventRow {
        EventRow {
            seq,
            ts: seq * 1000,
            topic: "project/p/card/c".into(),
            kind: kind.into(),
            body,
        }
    }

    #[test]
    fn chat_groups_by_speaker_and_folds_tools() {
        use serde_json::json;
        let me = json!({"instance": "w-01"});
        let evs = vec![
            row(
                1,
                "instance.started",
                json!({"instance":"w-01","bot":"reviewer"}),
            ),
            row(2, "msg.human", json!({"text":"봐 줘"})),
            row(
                3,
                "instance.output",
                json!({"instance":"w-01","text":"읽겠습니다"}),
            ),
            row(
                4,
                "instance.tool_use",
                json!({"instance":"w-01","tool":"Read","input":{"file_path":"a.rs"}}),
            ),
            row(
                5,
                "instance.tool_use",
                json!({"instance":"w-01","tool":"Grep","input":{"pattern":"x"}}),
            ),
            row(
                6,
                "instance.output",
                json!({"instance":"w-01","text":"괜찮습니다"}),
            ),
            row(7, "instance.turn_end", json!({"instance":"w-01","turn":1})),
            row(8, "msg.ask", json!({"actor": me, "question":"계속할까요?"})),
        ];
        let map = bot_map(&evs, &[]);
        let rows = chat_rows(&evs, &map);
        assert!(matches!(rows[0], ChatRow::System { .. }));
        assert!(matches!(rows[1], ChatRow::Human { .. }));
        let ChatRow::Bot { bot, entries, .. } = &rows[2] else {
            panic!("{rows:?}")
        };
        assert_eq!(bot, "reviewer");
        assert_eq!(entries.len(), 5, "{entries:?}");
        assert!(matches!(&entries[1], ChatEntry::Tools { lines, .. } if lines.len() == 2));
        assert!(matches!(entries[3], ChatEntry::TurnEnd { .. }));
        assert!(matches!(entries[4], ChatEntry::Notice { .. }));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn orchestrator_actions_become_cards() {
        use serde_json::json;
        let mut evs = vec![
            row(
                1,
                "intake.received",
                json!({"id":"i1","source":"slack","connector":"slack-c1","from":"하늘","title":"쿠폰이 두 번 적용돼요"}),
            ),
            row(
                2,
                "instance.output",
                json!({"instance":"o-01","text":"카드로 만들겠습니다"}),
            ),
            row(
                3,
                "card.added",
                json!({"card":"work/p/coupon","title":"쿠폰 중복 적용"}),
            ),
            row(
                4,
                "instance.tool_use",
                json!({"instance":"o-01","tool":"mcp__jadecode__instance_start","input":{"card":"work/p/coupon"}}),
            ),
        ];
        for e in &mut evs {
            e.topic = "project/p".into();
        }
        evs[0].topic = "project/p/intake".into();
        let topics = orchestrator_topics("p");
        let feed = thread_topics(&evs, &[], &topics);
        assert_eq!(feed.len(), 4);
        let rows = chat_rows(&feed, &bot_map(&feed, &[]));
        let ChatRow::System { text, .. } = &rows[0] else {
            panic!("{rows:?}")
        };
        assert!(text.contains("slack-c1") && text.contains("쿠폰"), "{text}");
        let ChatRow::Bot { bot, entries, .. } = &rows[1] else {
            panic!("{rows:?}")
        };
        assert_eq!(bot, "orchestrator");
        assert_eq!(entries.len(), 3, "{entries:?}");
        let ChatEntry::Action(a) = &entries[1] else {
            panic!("{entries:?}")
        };
        assert_eq!(a.title, "쿠폰 중복 적용");
        assert_eq!(a.card.as_deref(), Some("work/p/coupon"));
        let ChatEntry::Action(b) = &entries[2] else {
            panic!("{entries:?}")
        };
        assert_eq!(b.verb, "워커를 붙였습니다");
        // 다른 프로젝트의 주제는 섞이지 않는다.
        let other = thread_topics(&evs, &[], &orchestrator_topics("q"));
        assert!(other.is_empty());
    }

    #[test]
    fn answers_go_to_the_asker() {
        use serde_json::json;
        let mut e = row(
            1,
            "msg.ask",
            json!({"question":"Safari 15도?","options":["지원함","지원 안 함"],"actor":{"instance":"w-9"}}),
        );
        assert_eq!(ask_options(&e), vec!["지원함", "지원 안 함"]);
        assert_eq!(
            answer_target(&e, &[]),
            Some(AnswerTo::Card {
                card: "work/p/c".into(),
                instance: None
            })
        );
        e.topic = "project/p".into();
        assert_eq!(
            answer_target(&e, &[]),
            Some(AnswerTo::Orchestrator {
                project: "p".into()
            })
        );
    }

    #[test]
    fn lone_card_added_stands_alone() {
        use serde_json::json;
        let evs = vec![row(
            1,
            "card.added",
            json!({"card":"work/p/x","title":"직접 만든 카드"}),
        )];
        let rows = chat_rows(&evs, &Default::default());
        assert!(matches!(&rows[0], ChatRow::Action(a) if a.title == "직접 만든 카드"));
    }

    #[test]
    fn orchestrator_send_is_not_shown_as_human() {
        let human = row(
            1,
            "msg.human",
            serde_json::json!({"instance":"w-1","text":"봐 줘"}),
        );
        let orch = row(
            2,
            "msg.human",
            serde_json::json!({"instance":"w-1","text":"테스트 돌려","from":"orchestrator"}),
        );
        assert_eq!(thread_item(&human).bubble, Bubble::Human);
        assert_ne!(thread_item(&orch).bubble, Bubble::Human);
        assert_eq!(chat_preview(&human).0, "나");
        assert_eq!(chat_preview(&orch).0, "오케스트레이터");
        let rows = chat_rows(&[human, orch], &Default::default());
        assert!(matches!(rows[0], ChatRow::Human { .. }));
        match &rows[1] {
            ChatRow::System { text, .. } => {
                assert!(text.starts_with("오케스트레이터"), "{text}");
                assert!(text.ends_with("테스트 돌려"), "{text}");
            }
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn bot_looks_are_distinct() {
        assert_ne!(bot_look("worker").color, bot_look("reviewer").color);
        assert_eq!(bot_look("orchestrator").name, "오케스트레이터");
        assert_eq!(bot_look("docs").glyph, "D");
        let (who, text) = chat_preview(&row(
            1,
            "instance.output",
            serde_json::json!({"instance":"w-1","bot":"worker","text":"원인을\n찾았습니다"}),
        ));
        assert_eq!(who, "워커");
        assert_eq!(text, "원인을 찾았습니다");
    }

    #[test]
    fn members_include_bots_that_spoke() {
        use serde_json::json;
        let evs = vec![
            row(
                1,
                "instance.output",
                json!({"instance":"w-a","bot":"worker","text":"a"}),
            ),
            row(
                2,
                "instance.output",
                json!({"instance":"w-b","bot":"reviewer","text":"b"}),
            ),
            row(
                3,
                "instance.output",
                json!({"instance":"w-c","bot":"worker","text":"c"}),
            ),
        ];
        let live = vec![crate::board::Instance {
            id: "w-d".into(),
            role: "worker".into(),
            bot: "researcher".into(),
            card: Some("work/p/c".into()),
            ..Default::default()
        }];
        let m = card_members(&evs, &live, "work/p/c");
        let names: Vec<&str> = m.iter().map(|(b, _)| b.as_str()).collect();
        assert_eq!(names, vec!["researcher", "worker", "reviewer"]);
        assert!(m[0].1.is_some() && m[1].1.is_none());
    }

    #[test]
    fn svg_colors_swap_red_and_blue() {
        let s = br##"<a fill="#6e98ff" b="#fff" c="url(#g-x)" d="#12345678"/>"##;
        let out = String::from_utf8(swap_red_blue(s)).unwrap();
        assert!(out.contains("#ff986e"), "{out}");
        assert!(out.contains("#fff\""));
        assert!(out.contains("#g-x"));
        assert!(out.contains("#12345678"));
    }

    fn cond(v: serde_json::Value) -> ExitCondition {
        serde_json::from_value(v).unwrap()
    }

    /// 서버가 주는 조건 네 종류(+건너뛰기) 그대로.
    fn sample_conds() -> Vec<ExitCondition> {
        vec![
            cond(
                json!({"kind":"command","command":"git diff --check","timeout_sec":600,
                "ok":true,"detail":"exit 0","exit_code":0,"output":"","checked_seq":40}),
            ),
            cond(json!({"kind":"report","report":"done","ok":true,"detail":"done report #31"})),
            cond(json!({"kind":"review","review":"reviewer","ok":false,
                "detail":"no done report from bot reviewer since entering verify"})),
            cond(json!({"kind":"human","human":true,"ok":false,
                "detail":"waiting for human approval (card.approve)"})),
        ]
    }

    #[test]
    fn gate_rows_use_short_korean_labels() {
        let rows = gate_rows(&sample_conds());
        let flat: Vec<(GateState, &str, &str, &str)> = rows
            .iter()
            .map(|r| (r.state, r.label.as_str(), r.arg.as_str(), r.detail.as_str()))
            .collect();
        assert_eq!(
            flat,
            vec![
                (GateState::Met, "명령", "git diff --check", "통과"),
                (GateState::Met, "완료 보고", "", "받음"),
                (GateState::Unmet, "리뷰", "리뷰어", "아직 없음"),
                (GateState::Unmet, "사람 승인", "", "승인 대기"),
            ]
        );
        // 아직 돌리지 않은 명령, 시간 초과, 승인됨, 진행 보고, 건너뛰기.
        let more = gate_rows(&[
            cond(json!({"kind":"command","command":"cargo test","ok":null,"detail":"not run"})),
            cond(json!({"kind":"command","command":"cargo test","ok":false,
                "detail":"timed out after 600s","exit_code":null,"output":null})),
            cond(json!({"kind":"human","human":true,"ok":true,"detail":"approved #52"})),
            cond(
                json!({"kind":"report","report":"progress","ok":false,"detail":"no progress report"}),
            ),
            cond(json!({"kind":"skip","stage":"verify","ok":false,"detail":"x"})),
        ]);
        assert_eq!(more[0].state, GateState::NotRun);
        assert_eq!(more[0].detail, "아직 돌리지 않음");
        assert_eq!(more[1].state, GateState::Failed);
        assert_eq!(more[1].detail, "시간 초과(600초)");
        assert_eq!(more[2].detail, "승인됨");
        assert_eq!(
            (more[3].arg.as_str(), more[3].detail.as_str()),
            ("진행", "아직 없음")
        );
        assert_eq!(
            (more[4].label.as_str(), more[4].arg.as_str()),
            ("단계 건너뛰기", "검증")
        );
        assert_eq!(gate_count(&sample_conds()), (2, 4));
    }

    #[test]
    fn command_results_read_in_korean_with_the_reason() {
        let row = |v| gate_row(&cond(v));
        let r = row(
            json!({"kind":"command","command":"cargo test","ok":false,"detail":"exit 101",
            "exit_code":101,"output":"running 3 tests\ntest a ... FAILED\n\nerror: test failed\n  \n"}),
        );
        assert_eq!(r.state, GateState::Failed);
        assert_eq!(r.detail, "종료 코드 101");
        assert_eq!(r.output, "error: test failed");
        // 예전 줄(io 종류 없음)은 io 글 그대로.
        let r = row(json!({"kind":"command","command":"x","ok":false,
            "detail":"failed to start: No such file or directory (os error 2)"}));
        assert_eq!(r.detail, "실행하지 못함");
        assert_eq!(r.output, "No such file or directory (os error 2)");
        // io 종류가 있으면 한국어로.
        let r = row(json!({"kind":"command","command":"x","ok":false,
            "detail":"failed to start: No such file or directory (os error 2)",
            "error_kind":"not_found"}));
        assert_eq!(r.output, "셸이나 작업 폴더를 찾지 못했습니다");
        let r = row(json!({"kind":"command","command":"x","ok":false,
            "detail":"failed to start: Permission denied (os error 13)",
            "error_kind":"permission_denied"}));
        assert_eq!(r.output, "실행 권한이 없습니다");
        let r = row(json!({"kind":"command","command":"x","ok":false,
            "detail":"wait failed: odd", "error_kind":"interrupted"}));
        assert_eq!(r.output, "odd");
        let r = row(
            json!({"kind":"command","command":"x","ok":false,"detail":"killed by signal",
            "exit_code":null,"output":""}),
        );
        assert_eq!((r.detail.as_str(), r.output.as_str()), ("신호로 멈춤", ""));
        let r =
            row(json!({"kind":"command","command":"x","ok":false,"detail":"wait failed: boom"}));
        assert_eq!(
            (r.detail.as_str(), r.output.as_str()),
            ("끝을 기다리지 못함", "boom")
        );
        // 모르는 모양은 서버 글 그대로, 통과한 명령은 이유를 적지 않는다.
        let r = row(json!({"kind":"command","command":"x","ok":false,"detail":"exit later"}));
        assert_eq!(r.detail, "exit later");
        let r = row(
            json!({"kind":"command","command":"x","ok":true,"detail":"exit 0",
            "output":"ok\n"}),
        );
        assert_eq!((r.detail.as_str(), r.output.as_str()), ("통과", ""));
    }

    #[test]
    fn met_rows_fold_into_one_summary_while_others_wait() {
        let (sum, rows) = gate_lines(&sample_conds());
        assert_eq!(sum.as_deref(), Some("명령 · 완료 보고"));
        assert_eq!(
            rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            vec!["리뷰", "사람 승인"]
        );
        // 같은 종류는 수로 묶는다.
        let mut two = sample_conds();
        two.insert(0, two[0].clone());
        assert_eq!(gate_lines(&two).0.as_deref(), Some("명령 2개 · 완료 보고"));
        // 채운 줄이 하나뿐이면 접어도 줄지 않으니 그대로, 모두 채웠으면 접지 않는다.
        let one = &sample_conds()[1..];
        assert_eq!(gate_lines(one), (None, gate_rows(one)));
        let mut all = sample_conds();
        for c in &mut all {
            c.ok = Some(true);
        }
        assert_eq!(gate_lines(&all).0, None);
        assert_eq!(gate_lines(&all).1.len(), 4);
    }

    #[test]
    fn advance_gate_and_approval_follow_unmet_kinds() {
        let all = sample_conds();
        assert_eq!(advance_gate(&all), AdvanceGate::Blocked(2));
        assert!(needs_approval(&all));
        assert_eq!(advance_gate(&[]), AdvanceGate::Open);
        assert!(!needs_approval(&[]));
        // 명령만 남았으면 눌러서 돌려 본다(아직 안 돌렸거나 실패).
        let only_cmd = vec![
            cond(json!({"kind":"command","command":"cargo test","ok":null,"detail":"not run"})),
            all[1].clone(),
        ];
        assert_eq!(advance_gate(&only_cmd), AdvanceGate::Check);
        let mut met = all.clone();
        for c in &mut met {
            c.ok = Some(true);
        }
        assert_eq!(advance_gate(&met), AdvanceGate::Open);
        assert!(!needs_approval(&met));
    }

    #[test]
    fn refusal_names_the_failed_conditions() {
        let t = refusal_text("verify", &sample_conds());
        assert_eq!(
            t,
            "검증 단계를 넘기지 못했습니다 · 리뷰 리뷰어 · 아직 없음, 사람 승인 · 승인 대기"
        );
        assert_eq!(refusal_text("pr", &[]), "PR 단계를 넘기지 못했습니다");
    }

    #[test]
    fn refetch_only_for_the_selected_card_and_gate_kinds() {
        let c = "work/p/c1";
        let t = "project/p/card/c1";
        for k in [
            "card.exit_checked",
            "card.approved",
            "card.stage_changed",
            "card.reconciled",
            "msg.report",
            "msg.report_done",
            "instance.started",
        ] {
            assert!(gate_refetch(&ev(1, t, k, json!({})), c), "{k}");
            // 다른 카드의 이벤트는 다시 읽지 않는다.
            assert!(
                !gate_refetch(&ev(1, "project/p/card/c2", k, json!({})), c),
                "{k}"
            );
        }
        for k in [
            "instance.output",
            "instance.tool_use",
            "msg.human",
            "card.status_changed",
            "instance.turn_end",
        ] {
            assert!(!gate_refetch(&ev(1, t, k, json!({})), c), "{k}");
        }
    }

    fn checked(seq: u64, topic: &str, stage: &str, human_ok: bool) -> EventRow {
        ev(
            seq,
            topic,
            "card.exit_checked",
            json!({"stage": stage, "to": "pr", "ok": false, "results": [
                {"kind":"command","command":"make","timeout_sec":600,"ok":true,"detail":"exit 0"},
                {"kind":"review","review":"reviewer","ok":false,"detail":"no"},
                {"kind":"human","human":true,"ok":human_ok,"detail":"waiting"}]}),
        )
    }

    #[test]
    fn gate_waits_until_approved_or_moved() {
        let mut s = BoardSnapshot::default();
        s.cards.push(card("work/p/c1", "idle", "verify"));
        s.cards.push(card("work/p/c2", "idle", "verify"));
        s.cards.push(card("work/p/c3", "done", "verify"));
        for e in [
            checked(10, "project/p/card/c1", "verify", false),
            // 사람 승인은 채웠고 리뷰만 남았다: 사람이 할 일이 아니다.
            checked(11, "project/p/card/c2", "verify", true),
            // 끝난 카드는 기다리지 않는다.
            checked(12, "project/p/card/c3", "verify", false),
        ] {
            s.apply(&e);
        }
        let w = gate_waits(&s);
        assert_eq!(w.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![10]);
        assert_eq!(gate_wait_line(&w[0]), "검증 → PR");
        assert!(matches!(inbox(&s).as_slice(), [InboxItem::Gate(e)] if e.seq == 10));
        assert_eq!(
            attention_map(&s).get("work/p/c1"),
            Some(&Attention::NeedsYou)
        );
        // 승인하면 빠진다.
        s.apply(&ev(
            13,
            "project/p/card/c1",
            "card.approved",
            json!({"stage":"verify","note":"","source":"human"}),
        ));
        assert!(gate_waits(&s).is_empty());
        assert_eq!(attention_map(&s).get("work/p/c1"), Some(&Attention::Idle));
        // 다시 확인해서 또 빠졌으면 다시 보인다.
        s.apply(&checked(14, "project/p/card/c1", "verify", false));
        assert_eq!(gate_waits(&s).len(), 1);
        // 출력이 쏟아져 최근 일지에서 밀려나도 받은함에 남는다.
        for k in 0..crate::board::RECENT_CAP as u64 + 10 {
            s.apply(&ev(
                100 + k,
                "project/p/card/c2",
                "instance.output",
                json!({"instance":"i1","text":"."}),
            ));
        }
        assert!(s.recent.iter().all(|e| e.seq != 14));
        assert_eq!(gate_waits(&s).len(), 1);
        // 단계를 옮겼으면(뒤로라도) 그 확인은 지난 것이다.
        s.cards[0].stage = "implement".into();
        assert!(gate_waits(&s).is_empty());
    }

    fn pr(state: PrState, checks: Option<(u32, u32, u32)>) -> PrInfo {
        PrInfo {
            number: 123,
            url: "https://github.com/o/r/pull/123".into(),
            repo: "app".into(),
            branch: "jc/c".into(),
            base: "main".into(),
            state,
            draft: false,
            checks: checks.map(
                |(passing, failing, pending)| jc_core::proto::body::PrChecks {
                    passing,
                    failing,
                    pending,
                },
            ),
            review: String::new(),
            mergeable: String::new(),
            seq: 1,
        }
    }

    #[test]
    fn pr_pill_maps_state_and_checks() {
        assert_eq!(
            pr_pill(&pr(PrState::Open, Some((3, 0, 0)))),
            PrPill::Passing
        );
        assert_eq!(
            pr_pill(&pr(PrState::Open, Some((0, 0, 0)))),
            PrPill::Passing
        );
        assert_eq!(
            pr_pill(&pr(PrState::Open, Some((3, 1, 2)))),
            PrPill::Failing
        );
        assert_eq!(
            pr_pill(&pr(PrState::Open, Some((3, 0, 2)))),
            PrPill::Pending
        );
        assert_eq!(pr_pill(&pr(PrState::Open, None)), PrPill::Pending);
        // 병합·닫힘은 체크보다 먼저다.
        assert_eq!(
            pr_pill(&pr(PrState::Merged, Some((0, 1, 0)))),
            PrPill::Merged
        );
        assert_eq!(pr_pill(&pr(PrState::Closed, None)), PrPill::Closed);
        let labels: Vec<&str> = [
            PrPill::Passing,
            PrPill::Failing,
            PrPill::Pending,
            PrPill::Merged,
            PrPill::Closed,
        ]
        .iter()
        .map(|p| p.label())
        .collect();
        assert_eq!(labels, ["통과", "실패", "진행 중", "병합됨", "닫힘"]);
        assert_eq!(pr_number(&pr(PrState::Open, None)), "#123");
    }

    #[test]
    fn pr_link_opens_only_web_urls() {
        let mut p = pr(PrState::Open, None);
        assert_eq!(pr_link(&p), Some("https://github.com/o/r/pull/123"));
        p.url = "http://ghe.local/o/r/pull/1".into();
        assert_eq!(pr_link(&p), Some("http://ghe.local/o/r/pull/1"));
        for bad in [
            "",
            "--help",
            "-a /bin/sh",
            "file:///etc/passwd",
            "javascript:x",
            "https://x/a b",
        ] {
            p.url = bad.into();
            assert_eq!(pr_link(&p), None, "{bad}");
        }
    }

    #[test]
    fn pr_hint_lists_checks_draft_and_review() {
        assert_eq!(pr_hint(&pr(PrState::Open, None)), "체크 확인 전");
        assert_eq!(pr_hint(&pr(PrState::Open, Some((0, 0, 0)))), "체크 없음");
        assert_eq!(
            pr_hint(&pr(PrState::Open, Some((3, 1, 0)))),
            "체크 3개 통과 · 1개 실패"
        );
        let mut p = pr(PrState::Open, Some((0, 0, 2)));
        p.draft = true;
        p.review = "CHANGES_REQUESTED".into();
        assert_eq!(pr_hint(&p), "체크 2개 진행 중 · 초안 · 수정 요청");
        p.state = PrState::Merged;
        p.review = "APPROVED".into();
        assert_eq!(
            pr_hint(&p),
            "체크 2개 진행 중 · 리뷰 승인",
            "병합된 PR은 초안이 아니다"
        );
    }

    #[test]
    fn pr_button_and_texts() {
        assert!(can_open_pr(None));
        assert!(!can_open_pr(Some(&pr(PrState::Open, None))));
        assert!(can_open_pr(Some(&pr(PrState::Merged, None))));
        assert!(can_open_pr(Some(&pr(PrState::Closed, None))));
        assert_eq!(pr_title_default("  로그인 막기 "), "로그인 막기");
        let r = CardPrResult {
            path: "work/p/c".into(),
            pr: pr(PrState::Open, None),
            existing: false,
            changed: false,
            seqs: vec![],
        };
        assert_eq!(pr_opened_text(&r), "PR을 열었습니다 · #123");
        let r = CardPrResult {
            existing: true,
            ..r
        };
        assert_eq!(pr_opened_text(&r), "이미 열린 PR이 있습니다 · #123");
    }

    #[test]
    fn pr_refusals_say_what_to_do() {
        let pr = |reason: Option<&str>, msg: &str, data: serde_json::Value| {
            let mut e = match reason {
                Some(r) => RpcError::refused(msg, r),
                None => RpcError::internal(msg),
            };
            if let (Some(m), Some(r)) = (data.as_object(), e.reason()) {
                e = RpcError::refused_with(msg, r, m.clone());
            }
            pr_refusal_text(&e)
        };
        let none = json!(null);
        assert!(pr(
            Some("no_commits"),
            "브랜치 x에 기준 main보다 앞선 커밋이 없다",
            none.clone()
        )
        .contains("워커가 커밋한 뒤"));
        assert!(pr(
            Some("no_commits"),
            "앞선 커밋이 없다(커밋하지 않은 변경이 있다: 먼저 커밋한다)",
            none.clone()
        )
        .contains("먼저 커밋해"));
        assert!(pr(Some("gh_missing"), "x", none.clone()).contains("gh auth login"));
        assert!(pr(Some("no_repo"), "x", none.clone()).contains("워크트리"));
        // 도구 출력은 마지막 줄만(새 서버는 `stderr_tail`, 예전 서버는 메시지 끝).
        assert_eq!(
            pr(
                Some("push_failed"),
                "git push origin jc/x 실패: remote: Permission to o/r.git denied to u.\nfatal: unable to access",
                json!({"command": "git push", "stderr_tail": "fatal: unable to access"})
            ),
            "브랜치를 올리지 못했습니다 · fatal: unable to access"
        );
        assert_eq!(
            pr(
                Some("push_failed"),
                "git push origin jc/x 실패: remote: denied\nfatal: unable to access\n",
                none.clone()
            ),
            "브랜치를 올리지 못했습니다 · fatal: unable to access"
        );
        assert_eq!(
            pr(
                Some("gh_failed"),
                "gh pr create 실패: GraphQL: boom",
                none.clone()
            ),
            "gh가 실패했습니다 · GraphQL: boom"
        );
        assert_eq!(
            pr(Some("push_failed"), "", none.clone()),
            "브랜치를 올리지 못했습니다"
        );
        // 시간 초과: 새 서버는 `timeout` 이유와 칸, 예전 서버는 이유 없는 영어 글.
        assert_eq!(
            pr(
                Some("timeout"),
                "git push timed out after 60s",
                json!({"command": "git push", "timeout_sec": 60})
            ),
            "PR을 열지 못했습니다 · git push가 60초 안에 끝나지 않았습니다"
        );
        assert_eq!(
            pr(None, "git push timed out after 60s", none.clone()),
            "PR을 열지 못했습니다 · git push가 60초 안에 끝나지 않았습니다"
        );
        assert_eq!(pr(None, "e", none), "PR을 열지 못했습니다 · e");
    }

    #[test]
    fn pr_opened_shows_in_the_thread() {
        let e = ev(
            5,
            "project/p/card/c",
            "card.pr_opened",
            serde_json::json!({"number":7,"url":"u","branch":"jc/c","base":"main","repo":"app","draft":false}),
        );
        let t = thread_item(&e);
        assert_eq!(t.text, "PR을 열었습니다 · #7 · jc/c → main");
        assert_eq!(t.tone, "ok");
        assert!(kind::is_thread("card.pr_opened"));
        assert!(!kind::is_thread("card.pr_status"));
    }

    fn wt_setup(seq: u64, body: serde_json::Value) -> EventRow {
        ev(seq, "project/p/card/c", kind::CARD_WORKTREE_SETUP, body)
    }

    #[test]
    fn worktree_lines_map_setup_results() {
        let ok = wt_setup(
            1,
            json!({"repo": "app", "ok": true, "required": false,
                "steps": [{"cmd": "pnpm install", "exit_code": 0, "ms": 1500, "detail": "exit 0"},
                          {"cmd": "cargo fetch", "exit_code": 0, "ms": 500, "detail": "exit 0"}],
                "shared": [{"path": "node_modules", "ok": true, "detail": "linked"}],
                "log": ".jadecode/logs/worktree/p/c/app.log"}),
        );
        let l = worktree_lines(&[ok]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].repo, "app");
        assert_eq!(
            l[0].text,
            "준비 완료 · 명령 2개 · 2.0초 · 공유 경로 1개 연결"
        );
        assert_eq!(l[0].tone, "ok");
        assert_eq!(l[0].detail, "");

        let failed = wt_setup(
            2,
            json!({"repo": "app", "ok": false, "required": true,
                "steps": [{"cmd": "pnpm install", "exit_code": 1, "ms": 30, "detail": "exit 1"}],
                "shared": [{"path": "../x", "ok": false, "detail": ".. is refused"}],
                "log": ".jadecode/logs/worktree/p/c/app.log"}),
        );
        let l = worktree_lines(&[failed]);
        assert_eq!(
            l[0].text,
            "준비 명령 실패 · `pnpm install` 종료 코드 1 · 워커를 띄우지 않습니다 · 공유 경로 1개 연결 실패"
        );
        assert_eq!(l[0].tone, "err");
        assert_eq!(
            l[0].detail,
            "../x: 쓸 수 없는 경로입니다(레포 안의 상대 경로만) · 로그 .jadecode/logs/worktree/p/c/app.log"
        );

        let timeout = wt_setup(
            3,
            json!({"repo": "api", "ok": false, "required": false,
                "steps": [{"cmd": "make", "exit_code": null, "ms": 600000, "detail": "timed out after 600s"}],
                "shared": [], "log": "l"}),
        );
        assert_eq!(
            worktree_lines(&[timeout])[0].text,
            "준비 명령 실패 · `make` 시간 초과(600초)"
        );
        let nostart = wt_setup(
            4,
            json!({"repo": "api", "ok": false, "required": false,
                "steps": [{"cmd": "nope", "exit_code": null, "ms": 1, "detail": "failed to start: No such file"}],
                "shared": [], "log": "l"}),
        );
        let l = worktree_lines(&[nostart]);
        assert_eq!(l[0].text, "준비 명령 실패 · `nope` 실행하지 못함");
        assert_eq!(l[0].detail, "No such file · 로그 l");
        // io 종류가 있으면 한국어로. 기다리지 못함·신호는 신호로 끝났다고 하지 않는다.
        let nostart = wt_setup(
            4,
            json!({"repo": "api", "ok": false, "required": false,
                "steps": [{"cmd": "nope", "exit_code": null, "ms": 1,
                    "detail": "failed to start: No such file or directory (os error 2)",
                    "error_kind": "not_found"}],
                "shared": [], "log": "l"}),
        );
        assert_eq!(
            worktree_lines(&[nostart])[0].detail,
            "명령을 찾지 못했습니다 · 로그 l"
        );
        let waited = wt_setup(
            4,
            json!({"repo": "api", "ok": false, "required": false,
                "steps": [{"cmd": "make", "exit_code": null, "ms": 1, "detail": "wait failed: boom"}],
                "shared": [], "log": "l"}),
        );
        assert_eq!(
            worktree_lines(&[waited])[0].text,
            "준비 명령 실패 · `make` 끝을 기다리지 못함"
        );
        let signal = wt_setup(
            4,
            json!({"repo": "api", "ok": false, "required": false,
                "steps": [{"cmd": "make", "exit_code": null, "ms": 1, "detail": "killed by signal"}],
                "shared": [], "log": "l"}),
        );
        assert_eq!(
            worktree_lines(&[signal])[0].text,
            "준비 명령 실패 · `make` 신호로 멈춤"
        );
        let links_only = wt_setup(
            5,
            json!({"repo": "api", "ok": true, "required": false, "steps": [],
                "shared": [{"path": "a", "ok": true, "detail": "linked"},
                           {"path": "b", "ok": false, "detail": "tracked by git"}], "log": ""}),
        );
        let l = worktree_lines(&[links_only]);
        assert_eq!(
            l[0].text,
            "워크트리를 준비했습니다 · 공유 경로 1개 연결 · 공유 경로 1개 연결 실패"
        );
        assert_eq!(l[0].tone, "warn");
        assert_eq!(l[0].detail, "b: git이 추적하는 경로라 공유하지 않습니다");
    }

    #[test]
    fn run_results_read_the_same_for_setup_and_gates() {
        for (d, want) in [
            ("exit 0", Some("종료 코드 0")),
            ("exit -1", Some("종료 코드 -1")),
            ("timed out after 600s", Some("시간 초과(600초)")),
            ("failed to start: x", Some("실행하지 못함")),
            ("wait failed: x", Some("끝을 기다리지 못함")),
            ("killed by signal", Some("신호로 멈춤")),
            ("exit later", None),
            ("timed out after soon", None),
        ] {
            assert_eq!(run_result_text(d).as_deref(), want, "{d}");
        }
    }

    #[test]
    fn shared_link_problems_are_korean() {
        let link = |detail: &str, code: Option<&str>| SharedLink {
            path: "p".into(),
            ok: false,
            detail: detail.into(),
            code: code.map(String::from),
        };
        for (code, want) in [
            (
                "refused_path",
                "쓸 수 없는 경로입니다(레포 안의 상대 경로만)",
            ),
            ("not_in_main", "원본 체크아웃에 없습니다"),
            ("outside_repo", "레포 밖을 가리킵니다"),
            ("tracked", "git이 추적하는 경로라 공유하지 않습니다"),
            ("outside_worktree", "워크트리 밖을 가리킵니다"),
            ("exists", "워크트리에 이미 있습니다"),
            ("no_main", "원본 체크아웃을 찾지 못했습니다"),
        ] {
            assert_eq!(link_problem(&link("x", Some(code))), want, "{code}");
        }
        assert_eq!(
            link_problem(&link("symlink: File exists (os error 17)", Some("io"))),
            "링크를 걸지 못했습니다 · symlink: File exists (os error 17)"
        );
        // 예전 일지는 영어 글로 까닭을 찾는다.
        for (d, want) in [
            ("empty path", "쓸 수 없는 경로입니다(레포 안의 상대 경로만)"),
            (
                "absolute paths are refused",
                "쓸 수 없는 경로입니다(레포 안의 상대 경로만)",
            ),
            (
                ".git is refused",
                "쓸 수 없는 경로입니다(레포 안의 상대 경로만)",
            ),
            (
                "only plain relative paths are allowed: ./a",
                "쓸 수 없는 경로입니다(레포 안의 상대 경로만)",
            ),
            ("not in the main checkout", "원본 체크아웃에 없습니다"),
            ("resolves outside the repository", "레포 밖을 가리킵니다"),
            (
                "tracked by git (only untracked paths are shared)",
                "git이 추적하는 경로라 공유하지 않습니다",
            ),
            ("resolves outside the worktree", "워크트리 밖을 가리킵니다"),
            ("already exists in the worktree", "워크트리에 이미 있습니다"),
            ("main checkout not found", "원본 체크아웃을 찾지 못했습니다"),
            (
                "cannot resolve: loop",
                "링크를 걸지 못했습니다 · cannot resolve: loop",
            ),
            ("mkdir: denied", "링크를 걸지 못했습니다 · mkdir: denied"),
            ("something new", "something new"),
        ] {
            assert_eq!(link_problem(&link(d, None)), want, "{d}");
        }
    }

    #[test]
    fn worktree_lines_keep_the_last_event_per_repo() {
        let t = "project/p/card/c";
        let setup = wt_setup(
            1,
            json!({"repo": "app", "ok": true, "required": false, "steps": [], "shared": [], "log": ""}),
        );
        let kept = ev(
            5,
            t,
            kind::CARD_WORKTREE_PRESERVED,
            json!({"repo": "app", "path": "work/p/c/app", "reason": "unpushed",
                "detail": "2 commits on jc/c not pushed or merged", "trigger": "done"}),
        );
        let other = ev(
            6,
            t,
            kind::CARD_WORKTREE_PRESERVED,
            json!({"repo": "api", "path": "work/p/c/api", "reason": "dirty",
                "detail": "1 uncommitted or untracked file: a.txt", "trigger": "manual"}),
        );
        let l = worktree_lines(&[setup.clone(), kept.clone(), other.clone()]);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].repo, "app");
        assert_eq!(l[0].text, "워크트리 남김 · 올리지 않은 커밋");
        // 예전 일지(새 칸 없음)는 영어 글을 읽어 옮긴다.
        assert_eq!(l[0].detail, "jc/c 브랜치의 커밋 2개");
        assert_eq!(l[1].detail, "커밋하지 않은 파일 1개: a.txt");
        assert_eq!(l[0].tone, "warn");
        assert_eq!(l[1].text, "워크트리 남김 · 커밋하지 않은 변경");
        let removed = ev(
            7,
            t,
            kind::CARD_WORKTREE_REMOVED,
            json!({"repo": "app", "path": "work/p/c/app", "forced": true, "trigger": "manual"}),
        );
        // 순서가 섞여 와도 seq가 큰 것이 이긴다.
        let l = worktree_lines(&[removed, setup, kept, other]);
        assert_eq!(l[0].text, "워크트리를 강제로 지웠습니다");
        assert_eq!(l[0].tone, "muted");
        // 다른 종류·어긋난 본문은 건너뛴다.
        let bad = ev(8, t, kind::CARD_WORKTREE_PRESERVED, json!({"repo": "x"}));
        let note = ev(9, t, kind::CARD_NOTE, json!({"repo": "x"}));
        assert!(worktree_lines(&[bad, note]).is_empty());
    }

    #[test]
    fn worktree_events_are_thread_lines() {
        let e = ev(
            1,
            "project/p/card/c",
            kind::CARD_WORKTREE_PRESERVED,
            json!({"repo": "app", "path": "work/p/c/app", "reason": "running",
                "detail": "an instance is still running", "trigger": "done"}),
        );
        assert!(is_thread_event(&e.kind));
        let it = thread_item(&e);
        assert_eq!(it.bubble, Bubble::System);
        assert_eq!(
            it.text,
            "app 워크트리 남김 · 봇이 일하는 중 · 봇이 끝나면 다시 정리"
        );
        // 카드 패널은 짧은 머리 줄 + 다시 정리한다는 말을 아래 줄에.
        let l = worktree_lines(std::slice::from_ref(&e));
        assert_eq!(l[0].text, "워크트리 남김 · 봇이 일하는 중");
        assert_eq!(l[0].detail, "봇이 끝나면 다시 정리합니다");
        assert_eq!(it.tone, "warn");
        // 손으로 부른 정리는 다시 하지 않는다.
        let manual = ev(
            2,
            "project/p/card/c",
            kind::CARD_WORKTREE_PRESERVED,
            json!({"repo": "app", "path": "work/p/c/app", "reason": "running",
                "detail": "an instance is still running", "trigger": "manual"}),
        );
        assert_eq!(
            thread_item(&manual).text,
            "app 워크트리 남김 · 봇이 일하는 중"
        );
        let labels: Vec<_> = KeepReason::ALL
            .iter()
            .map(|r| keep_reason_short(*r))
            .collect();
        assert_eq!(
            labels,
            [
                "커밋하지 않은 변경",
                "올리지 않은 커밋",
                "봇이 일하는 중",
                "git 확인 실패"
            ]
        );
    }

    fn kept(reason: &str, detail: &str, extra: serde_json::Value) -> CardWorktreePreserved {
        let mut b = json!({"repo": "app", "path": "work/p/c/app", "reason": reason,
            "detail": detail, "trigger": "manual"});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            b[k] = v;
        }
        serde_json::from_value(b).unwrap()
    }

    #[test]
    fn keep_details_are_korean() {
        // 새 칸으로 만든다.
        let d = kept(
            "dirty",
            "5 uncommitted or untracked files: a, b, c, …",
            json!({"files": ["a", "b", "c"], "count": 5}),
        );
        assert_eq!(keep_detail(&d), "커밋하지 않은 파일 5개: a, b, c 외 2개");
        let d = kept(
            "dirty",
            "1 uncommitted or untracked file: package-lock.json",
            json!({"files": ["package-lock.json"], "count": 1}),
        );
        assert_eq!(keep_detail(&d), "커밋하지 않은 파일 1개: package-lock.json");
        let d = kept(
            "dirty",
            "shared path is a real file or folder here, not the link: node_modules",
            json!({"shared_not_link": ["node_modules"]}),
        );
        assert_eq!(
            keep_detail(&d),
            "공유 경로에 링크 대신 실제 파일이 있습니다: node_modules"
        );
        let d = kept(
            "unpushed",
            "2 commits on jc/card-e3 not pushed or merged",
            json!({"branch": "jc/card-e3", "commits": 2}),
        );
        assert_eq!(keep_detail(&d), "jc/card-e3 브랜치의 커밋 2개");
        let d = kept(
            "unpushed",
            "1 commit on detached HEAD not pushed or merged",
            json!({"commits": 1}),
        );
        assert_eq!(keep_detail(&d), "브랜치 밖(detached HEAD)의 커밋 1개");
        let d = kept(
            "running",
            "an instance is still running on this card; stop it first",
            json!({}),
        );
        assert_eq!(keep_detail(&d), "");
        // git 오류는 마지막 줄만, 도구 글 그대로.
        let d = kept(
            "error",
            "git status --porcelain=v1 -z --untracked-files=all: fatal: not a git repository",
            json!({}),
        );
        assert_eq!(keep_detail(&d), "git 오류 · fatal: not a git repository");
        let d = kept(
            "error",
            "git worktree remove /x: warning\nfatal: locked",
            json!({}),
        );
        assert_eq!(keep_detail(&d), "git 오류 · fatal: locked");
        let d = kept("error", "rev-list: invalid digit", json!({}));
        assert_eq!(keep_detail(&d), "git 오류 · invalid digit");
        let d = kept(
            "error",
            "unlink a: Permission denied (os error 13)",
            json!({}),
        );
        assert_eq!(
            keep_detail(&d),
            "git 오류 · unlink a: Permission denied (os error 13)"
        );
        assert_eq!(keep_detail(&kept("error", "", json!({}))), "");
    }

    #[test]
    fn keep_details_read_old_journals() {
        let old = |reason: &str, d: &str| keep_detail(&kept(reason, d, json!({})));
        assert_eq!(
            old(
                "dirty",
                "1 uncommitted or untracked file: package-lock.json"
            ),
            "커밋하지 않은 파일 1개: package-lock.json"
        );
        assert_eq!(
            old("dirty", "4 uncommitted or untracked files: a, b, c, …"),
            "커밋하지 않은 파일 4개: a, b, c 외 1개"
        );
        assert_eq!(
            old(
                "dirty",
                "shared path is a real file or folder here, not the link: x, y"
            ),
            "공유 경로에 링크 대신 실제 파일이 있습니다: x, y"
        );
        assert_eq!(
            old("unpushed", "1 commit on jc/x not pushed or merged"),
            "jc/x 브랜치의 커밋 1개"
        );
        assert_eq!(
            old(
                "unpushed",
                "3 commits on detached HEAD not pushed or merged"
            ),
            "브랜치 밖(detached HEAD)의 커밋 3개"
        );
        // 모르는 모양은 그대로.
        assert_eq!(
            old("dirty", "1 changed file: a.txt"),
            "1 changed file: a.txt"
        );
        assert_eq!(old("unpushed", "two commits"), "two commits");
    }

    #[test]
    fn rpc_errors_read_in_korean() {
        use jc_core::proto::{Reason, RpcError};
        use jc_rpc::ClientError;
        let refused = |msg: &str, reason: Reason, data: serde_json::Value| {
            let e = match data.as_object() {
                Some(m) => RpcError::refused_with(msg, reason, m.clone()),
                None => RpcError::refused(msg, reason),
            };
            anyhow::Error::from(ClientError::Rpc(e))
        };
        let t = |e: anyhow::Error| rpc_error_text("단계 이동 실패", &e);
        // 코드·이유 이름·영어 메시지는 나오지 않는다.
        let s = t(refused(
            "card is at verify (expected implement)",
            Reason::Stale,
            json!({"stage": "verify", "expected": "implement"}),
        ));
        assert_eq!(
            s,
            "단계 이동 실패 · 다른 곳에서 단계가 이미 바뀌었습니다(지금 검증) · 다시 시도해 주세요"
        );
        assert!(!s.contains("4000") && !s.contains("stale"));
        assert_eq!(
            t(refused(
                "card is at x (expected y)",
                Reason::Stale,
                json!(null)
            )),
            "단계 이동 실패 · 다른 곳에서 단계가 이미 바뀌었습니다 · 다시 시도해 주세요"
        );
        assert_eq!(
            t(refused(
                "stage qa is not on this card's path",
                Reason::NotOnPath,
                json!({"stage": "qa"})
            )),
            "단계 이동 실패 · qa 단계는 이 카드의 경로에 없습니다"
        );
        let plain = |reason: Reason| rpc_error_text("x", &refused("english", reason, json!(null)));
        for (reason, want) in [
            (Reason::NotOnPath, "x · 이 카드의 경로에 없는 단계입니다"),
            (Reason::PathEnd, "x · 마지막 단계입니다"),
            (Reason::Reserved, "x · 서버만 쓰는 이벤트 종류입니다"),
            (Reason::HumanOnly, "x · 사람만 할 수 있는 일입니다"),
            (Reason::Limit, "x · 한도를 넘었습니다"),
            (Reason::Instance, "x · 봇이 이미 끝났거나 없습니다"),
            (
                Reason::Permission,
                "x · 이미 답했거나 사라진 권한 요청입니다",
            ),
            (Reason::ExitConfig, "x · 설정 파일 오류 · english"),
            (
                Reason::ExitUnmet,
                "x · 단계 종료 조건을 충족하지 못했습니다",
            ),
            (Reason::Exists, "x · 이미 있습니다"),
            (Reason::State, "x · 지금 상태에서는 할 수 없습니다"),
            (Reason::NotFound, "x · 찾지 못했습니다"),
            (
                Reason::Ambiguous,
                "x · 여럿이 맞습니다 · 더 정확히 골라 주세요",
            ),
            (Reason::NoConnector, "x · 보낼 커넥터가 없습니다"),
            (
                Reason::GhMissing,
                "x · gh를 찾지 못했습니다 · gh를 설치하고 `gh auth login`을 해 주세요",
            ),
            (
                Reason::SetupFailed,
                "x · 워크트리 준비가 실패해 워커를 띄우지 않았습니다 · 로그를 보세요",
            ),
            (Reason::Timeout, "x · 시간 안에 끝나지 않았습니다"),
            (Reason::TestFailed, "x · english"),
            (Reason::FetchFailed, "x · english"),
            (Reason::ReplyFailed, "x · english"),
            (Reason::GhFailed, "x · english"),
            (Reason::PushFailed, "x · english"),
            (Reason::NoRepo, "x · english"),
            (Reason::NoCommits, "x · english"),
            (Reason::Other("new_thing".into()), "x · english"),
        ] {
            assert_eq!(plain(reason.clone()), want, "{reason}");
        }
        // 알려진 이유는 모두 위에서 다룬다(늘면 여기도 늘린다).
        assert_eq!(Reason::KNOWN.len(), 25);
        assert_eq!(
            rpc_error_text(
                "워커 부르기 실패",
                &refused(
                    "worktree setup failed and setup_required is set: app `pnpm install`: exit 1 (log l)",
                    Reason::SetupFailed,
                    json!({"repo": "app", "log": ".jadecode/logs/worktree/p/c/app.log"}),
                )
            ),
            "워커 부르기 실패 · 워크트리 준비가 실패해 워커를 띄우지 않았습니다 · 로그 .jadecode/logs/worktree/p/c/app.log"
        );
        // 이유 없는 서버 오류는 메시지만.
        let internal = anyhow::Error::from(ClientError::Rpc(RpcError::internal("boom")));
        assert_eq!(
            rpc_error_text("보내기 실패", &internal),
            "보내기 실패 · boom"
        );
        let mut spawn = RpcError::internal("opencode not found in PATH");
        spawn.data = Some(json!({"failure": "not_found"}));
        assert_eq!(
            rpc_error_text(
                "워커 부르기 실패",
                &anyhow::Error::from(ClientError::Rpc(spawn))
            ),
            "워커 부르기 실패 · 에이전트 실행 파일을 찾지 못했습니다"
        );
        // 연결 오류.
        let io = |k| {
            anyhow::Error::from(ClientError::Connect {
                endpoint: "/x.sock".into(),
                source: std::io::Error::from(k),
            })
        };
        assert_eq!(
            rpc_error_text("보내기 실패", &io(std::io::ErrorKind::NotFound)),
            "보내기 실패 · 서버 소켓이 없습니다 · 다음 동작 때 다시 붙습니다"
        );
        assert_eq!(
            rpc_error_text("보내기 실패", &io(std::io::ErrorKind::ConnectionRefused)),
            "보내기 실패 · 서버가 응답하지 않습니다 · 다음 동작 때 다시 붙습니다"
        );
        assert_eq!(
            rpc_error_text("보내기 실패", &io(std::io::ErrorKind::PermissionDenied)),
            "보내기 실패 · 서버에 붙지 못했습니다 · 다음 동작 때 다시 붙습니다"
        );
        let closed = anyhow::Error::from(ClientError::Closed).context("보내기");
        assert_eq!(
            rpc_error_text("보내기 실패", &closed),
            "보내기 실패 · 서버 연결이 끊겼습니다 · 다음 동작 때 다시 붙습니다"
        );
        let slow = anyhow::Error::from(ClientError::Timeout {
            method: "card.advance".into(),
            after: std::time::Duration::from_secs(30),
        });
        let s = rpc_error_text("단계 이동 실패", &slow);
        assert_eq!(s, "단계 이동 실패 · 서버가 30초 안에 답하지 않았습니다");
        assert!(!s.contains("JADECODE_RPC_TIMEOUT"));
        let bad = anyhow::Error::from(ClientError::Protocol(
            "card.detail: result: invalid type: null".into(),
        ));
        assert_eq!(
            rpc_error_text("카드 읽기 실패", &bad),
            "카드 읽기 실패 · 서버 답을 읽지 못했습니다 (도움말 → 로그 폴더 열기)"
        );
        // 클라이언트 오류가 아니면 글 그대로.
        assert_eq!(
            rpc_error_text("x", &anyhow::anyhow!("로컬 오류")),
            "x · 로컬 오류"
        );
    }

    #[test]
    fn intake_lines_name_the_source_in_korean() {
        let t = |b: serde_json::Value| {
            thread_item(&ev(1, "project/p/intake", "intake.received", b)).text
        };
        assert_eq!(
            t(json!({"id":"i1","source":"memo","from":"나","title":"로그인 페이지가 깨져요"})),
            "새 일이 들어왔습니다 · 메모 · 로그인 페이지가 깨져요"
        );
        assert_eq!(
            t(
                json!({"id":"i1","source":"slack","connector":"slack","from":"김하늘","title":"쿠폰"})
            ),
            "새 일이 들어왔습니다 · Slack · 김하늘 · 쿠폰"
        );
        assert_eq!(
            t(json!({"id":"i1","source":"mcp","connector":"team-ops","from":"","title":"x"})),
            "새 일이 들어왔습니다 · team-ops · x"
        );
        let from = thread_item(&ev(
            2,
            "project/p/card/c",
            "card.from_intake",
            json!({"intake":"i1","source":"github","url":"","from":"octocat"}),
        ));
        assert_eq!(from.text, "출처 · GitHub · octocat");
    }

    #[test]
    fn connector_failures_read_in_korean() {
        let t = |k: &str, cmd: &str, raw: &str| connector_error_text(Some(k), Some(cmd), raw);
        for (got, want) in [
            (
                t("not_found", "npx", "MCP 서버를 띄우지 못했다: npx"),
                "npx 명령을 찾지 못했습니다 · Node.js를 설치하세요",
            ),
            (t("not_found", "uvx", "x"), "uvx 명령을 찾지 못했습니다"),
            (
                t("permission_denied", "./srv", "x"),
                "./srv 실행 권한이 없습니다",
            ),
            (
                t("spawn_failed", "srv", "x"),
                "srv 명령을 실행하지 못했습니다",
            ),
            (
                t("timeout", "npx", "MCP 응답 시간 초과(tools/list)"),
                "MCP 서버가 답하지 않았습니다(시간 초과)",
            ),
            (t("closed", "npx", "x"), "MCP 서버가 답 없이 끝났습니다"),
            (
                t("mcp_error", "npx", "MCP initialize: MCP 오류: bad token"),
                "MCP 서버 오류 · bad token",
            ),
            (
                t("tool_failed", "npx", "list_items 실패: line 1\nnot authed"),
                "도구 list_items 실패 · not authed",
            ),
            (
                t("other", "npx", "가져오기 도구 x가 없다"),
                "가져오기 도구 x가 없다",
            ),
        ] {
            assert_eq!(got, want);
        }
        // 명령이 비면 'MCP 서버', 종류가 없는 예전 상태는 원문.
        assert_eq!(
            connector_error_text(Some("not_found"), None, "x"),
            "MCP 서버 명령을 찾지 못했습니다"
        );
        assert_eq!(connector_error_text(None, None, " old text "), "old text");

        // 거절에 종류가 실려 오면 같은 글.
        let e = RpcError::refused_with(
            "MCP 서버를 띄우지 못했다: npx: No such file",
            Reason::TestFailed,
            json!({"kind": "not_found", "command": "npx"})
                .as_object()
                .cloned()
                .unwrap(),
        );
        assert_eq!(
            rpc_error_text("연결 시험 실패", &anyhow::Error::from(ClientError::Rpc(e))),
            "연결 시험 실패 · npx 명령을 찾지 못했습니다 · Node.js를 설치하세요"
        );
    }

    #[test]
    fn update_check_failures_read_in_korean() {
        let t = update_check_error_text;
        assert_eq!(
            t(Some(6), "curl: (6) Could not resolve host: api.github.com"),
            "GitHub 주소를 찾지 못했습니다 · 인터넷 연결을 확인하세요"
        );
        assert_eq!(
            t(Some(7), "x"),
            "GitHub에 연결하지 못했습니다 · 인터넷 연결을 확인하세요"
        );
        assert_eq!(
            t(Some(22), "curl: (22) The requested URL returned error: 403"),
            "GitHub가 요청을 막았습니다(요청 한도) · 잠시 뒤 다시 확인하세요"
        );
        assert_eq!(
            t(Some(22), "curl: (22) The requested URL returned error: 404"),
            "GitHub가 요청을 거절했습니다(HTTP 404)"
        );
        assert_eq!(t(Some(22), ""), "GitHub가 요청을 거절했습니다");
        assert_eq!(t(Some(28), "x"), "GitHub가 10초 안에 답하지 않았습니다");
        assert_eq!(t(Some(60), "x"), "보안 연결(TLS)을 맺지 못했습니다");
        assert_eq!(t(None, ""), "curl이 중간에 끝났습니다");
        assert_eq!(
            t(Some(3), "curl: (3) URL rejected\n"),
            "curl 종료 코드 3 · curl: (3) URL rejected"
        );
        assert_eq!(t(Some(3), ""), "curl 종료 코드 3");
    }

    /// 머리 이름에 인스턴스 id는 없다. 같은 봇이 여럿이면 번호로 가른다.
    #[test]
    fn speakers_are_named_without_ids() {
        let bot = |instance: &str, bot: &str| ChatRow::Bot {
            instance: instance.into(),
            bot: bot.into(),
            ts: 0,
            entries: vec![],
        };
        let rows = vec![
            bot("w-1a2b", "worker"),
            bot("o-01", "orchestrator"),
            bot("w-9z", "worker"),
            bot("w-1a2b", "worker"),
            bot("r-7", "reviewer"),
            bot("x-1", "linter"),
        ];
        let n = speaker_names(&rows);
        assert_eq!(n["w-1a2b"], "워커");
        assert_eq!(n["w-9z"], "워커 2");
        assert_eq!(n["o-01"], "오케스트레이터");
        assert_eq!(n["r-7"], "리뷰어");
        assert_eq!(n["x-1"], "linter");
        assert_eq!(n.len(), 5);
    }

    #[test]
    fn turn_end_lines_read_naturally() {
        assert_eq!(
            turn_end_text(1, 9732, 0.0312, false),
            "1번째 턴 완료 · 토큰 9,732 · $0.031"
        );
        assert_eq!(turn_end_text(3, 0, 0.0, false), "3번째 턴 완료");
        assert_eq!(
            turn_end_text(2, 120, 0.0, true),
            "2번째 턴 오류로 끝남 · 토큰 120"
        );
        assert_eq!(turn_end_text(0, 0, 0.0, false), "턴 완료");
        for (n, want) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (9732, "9,732"),
            (1234567, "1,234,567"),
        ] {
            assert_eq!(thousands(n), want);
        }
        let e = ev(
            9,
            "project/a/card/1",
            "instance.turn_end",
            json!({"instance":"w-1","turn":1,"usage":{"input":9000,"output":732,"cost_usd":0.0312}}),
        );
        assert_eq!(thread_item(&e).text, "1번째 턴 완료 · 토큰 9,732 · $0.031");
    }
}
