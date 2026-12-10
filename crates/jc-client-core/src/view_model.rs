//! 화면이 그리기 전에 데이터를 고르고 묶는 순수 함수들.
//!
//! 화면 도구 없이 테스트할 수 있도록 화면과 나눴다. 화면은 여기서 나온 값을 그리기만 한다.

use crate::board::{BoardSnapshot, Card, EventRow};

/// 기본 단계 순서. 프로젝트가 다른 단계를 쓰면 그 뒤에 등장 순서대로 붙는다.
pub const DEFAULT_STAGES: [&str; 5] = ["refine", "implement", "verify", "pr", "report"];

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
    jc_proto::topic::card_topic(card_path)
}

fn topic_is_card(topic: &str, card_path: &str) -> bool {
    jc_proto::topic::topic_matches(&card_topic(card_path), topic)
}

/// 카드에 걸린 미해결 권한 요청 수.
pub fn pending_permissions_of(s: &BoardSnapshot, card_path: &str) -> usize {
    s.pending_permissions
        .iter()
        .filter(|p| topic_is_card(&p.topic, card_path))
        .count()
}

pub fn attention(s: &BoardSnapshot, c: &Card) -> Attention {
    let q: Vec<String> = open_questions(s).into_iter().map(|e| e.topic).collect();
    attention_with(s, c, &q)
}

fn attention_with(s: &BoardSnapshot, c: &Card, question_topics: &[String]) -> Attention {
    if c.status == "done" {
        return Attention::Done;
    }
    if matches!(c.status.as_str(), "blocked" | "waiting_human" | "failed")
        || pending_permissions_of(s, &c.path) > 0
        || question_topics.iter().any(|t| topic_is_card(t, &c.path))
    {
        return Attention::NeedsYou;
    }
    if c.status == "working" || !s.instances_of(&c.path).is_empty() {
        return Attention::Running;
    }
    Attention::Idle
}

/// 모든 카드의 급한 정도(카드 경로 → 묶음). 질문 목록을 한 번만 계산한다.
pub fn attention_map(s: &BoardSnapshot) -> std::collections::HashMap<String, Attention> {
    let q: Vec<String> = open_questions(s).into_iter().map(|e| e.topic).collect();
    s.cards
        .iter()
        .map(|c| (c.path.clone(), attention_with(s, c, &q)))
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

/// 칸반 열: 기본 단계 순서를 먼저, 그 밖의 단계는 등장 순서대로.
pub fn ordered_stages(s: &BoardSnapshot, project: Option<&str>) -> Vec<String> {
    let seen = s.stages(project);
    // 기본 단계는 비어 있어도 열을 보인다(칸반에서 끌어다 놓을 자리).
    let mut out: Vec<String> = DEFAULT_STAGES.iter().map(|x| x.to_string()).collect();
    for st in seen {
        if !out.contains(&st) {
            out.push(st);
        }
    }
    if out.is_empty() {
        out = DEFAULT_STAGES.iter().map(|x| x.to_string()).collect();
    }
    out
}

/// 사람의 답을 기다리는 질문·올림·오류(뒤에 그 질문을 닫는 사람 말·답·닫기가 없는 것).
pub fn open_questions(s: &BoardSnapshot) -> Vec<EventRow> {
    let mut out: Vec<EventRow> = vec![];
    let mut all: Vec<&EventRow> = s.messages.iter().chain(s.recent.iter()).collect();
    all.sort_by_key(|e| e.seq);
    all.dedup_by_key(|e| e.seq);
    for e in &all {
        match e.kind.as_str() {
            "msg.ask" | "msg.escalation" | "msg.error" | "msg.propose" => {
                out.push((*e).clone());
            }
            // 서버 `inbox::compute`와 같은 규칙: `reply_to`가 있으면 그 질문 하나만 닫고,
            // 없는 사람 말은 같은 주제의 질문을 모두 닫는다. `msg.dismissed`는 늘 하나만.
            "msg.human" | "msg.reply" | "msg.instruction" | "msg.dismissed" => {
                match e.body["reply_to"].as_u64() {
                    Some(q) => out.retain(|x| x.seq != q),
                    None if e.kind != "msg.dismissed" => out.retain(|q| q.topic != e.topic),
                    None => {}
                }
            }
            // 카드가 끝났으면 질문도 닫힌 것으로 본다.
            "card.status_changed" if e.body["to"].as_str() == Some("done") => {
                out.retain(|q| q.topic != e.topic);
            }
            _ => {}
        }
    }
    out
}

/// 최근 이벤트 중 마지막 `features.changed`(seq와 바뀐 뒤 깃발 값 전부). 다른 기기가 깃발을
/// 바꾸면 이것으로 따라간다. 없으면 `None`.
pub fn latest_features(s: &BoardSnapshot) -> Option<(u64, jc_proto::features::FeatureSet)> {
    s.recent
        .iter()
        .rev()
        .find(|e| e.kind == "features.changed")
        .map(|e| {
            (
                e.seq,
                jc_proto::features::FeatureSet::from_json(&e.body["features"]),
            )
        })
}

/// 완료 후 검토 질문(`review_return`)인가: 워커가 끝냈다고 보고해 사람이 받거나 돌려보낼 일.
pub fn is_review(e: &EventRow) -> bool {
    e.kind == "msg.ask" && e.body["review"].as_bool() == Some(true)
}

/// 이 카드에 열린 검토 질문(가장 최근 것).
pub fn open_review(s: &BoardSnapshot, card: &str) -> Option<EventRow> {
    let topic = card_topic(card);
    open_questions(s)
        .into_iter()
        .rev()
        .find(|e| e.topic == topic && is_review(e))
}

/// 하위 카드(`fan_out`): `links`(자식 → 부모)에서 이 카드의 자식들(보드에 있는 것만, 만든 순).
pub fn children_of<'a>(
    s: &'a BoardSnapshot,
    links: &std::collections::HashMap<String, String>,
    parent: &str,
) -> Vec<&'a Card> {
    let mut v: Vec<&Card> = s
        .cards
        .iter()
        .filter(|c| links.get(&c.path).map(String::as_str) == Some(parent))
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// 하위 카드 진행: (끝난 수, 전체). 하위 카드가 없으면 `None`.
pub fn subcard_progress(
    s: &BoardSnapshot,
    links: &std::collections::HashMap<String, String>,
    parent: &str,
) -> Option<(usize, usize)> {
    let kids = children_of(s, links, parent);
    if kids.is_empty() {
        return None;
    }
    let done = kids.iter().filter(|c| c.status == "done").count();
    Some((done, kids.len()))
}

/// "내 일"만 볼 때 이 카드가 보이는가(`task_owners`): 내가 담당인 카드만.
pub fn is_mine(meta: &crate::board::CardMeta, card: &str) -> bool {
    !meta.me.is_empty() && meta.owners.get(card).map(String::as_str) == Some(meta.me.as_str())
}

/// 이름의 첫 글자(담당자 동그라미).
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// 받은편지함 한 줄.
#[derive(Debug, Clone, PartialEq)]
pub enum InboxItem {
    Permission(EventRow),
    Question(EventRow),
}

impl InboxItem {
    pub fn event(&self) -> &EventRow {
        match self {
            InboxItem::Permission(e) | InboxItem::Question(e) => e,
        }
    }
}

/// 받은편지함: 권한 승인 먼저, 그다음 질문(최근 것이 위).
pub fn inbox(s: &BoardSnapshot) -> Vec<InboxItem> {
    let mut v: Vec<InboxItem> = s
        .pending_permissions
        .iter()
        .cloned()
        .map(InboxItem::Permission)
        .collect();
    let mut q = open_questions(s);
    q.reverse();
    v.extend(q.into_iter().map(InboxItem::Question));
    v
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
    let seg: Vec<&str> = e.topic.split('/').collect();
    match seg.as_slice() {
        ["project", p, ..] => Some(AnswerTo::Orchestrator {
            project: p.to_string(),
        }),
        _ => None,
    }
}

/// 주제의 카드 경로(`project/p/card/c/...` → `work/p/c`). 카드 주제가 아니면 `None`.
pub fn card_of_topic(topic: &str) -> Option<String> {
    let seg: Vec<&str> = topic.split('/').collect();
    match seg.as_slice() {
        ["project", p, "card", c, ..] => Some(format!("work/{p}/{c}")),
        _ => None,
    }
}

/// 스레드에 보이는 이벤트 종류인가.
pub fn is_thread_event(kind: &str) -> bool {
    kind.starts_with("msg.")
        || matches!(
            kind,
            "instance.output"
                | "instance.tool_use"
                | "instance.turn_end"
                | "instance.turn_error"
                | "instance.started"
                | "instance.exited"
                | "instance.failed"
                | "instance.restarted"
                | "card.created"
                | "card.stage_changed"
                | "card.status_changed"
                | "permission.requested"
                | "permission.resolved"
                | "instance.file_written"
                | "card.from_intake"
                | "card.added"
                | "intake.received"
                | "intake.triaged"
                // 기능 깃발이 켜져 있을 때만 생기는 종류(꺼져 있으면 일지에 없다).
                | "card.owner_changed"
                | "card.pr_linked"
                | "automation.fired"
                | "card.paused"
                | "card.resumed"
                | "card.agent_switched"
                | "instance.stopped"
                | "card.setup_ran"
                | "card.run_started"
                | "card.run_stopped"
        )
}

/// 스레드에 넣지 않는 이벤트: 자동 보고, 자동 승인의 "승인됨" 줄(요청 줄이 이미 "자동 승인"이다).
fn hidden_in_thread(e: &EventRow) -> bool {
    (e.kind == "msg.report" && e.body["auto"].as_bool() == Some(true))
        || (e.kind == "permission.resolved" && e.body["source"] == "auto_approve")
}

/// 여러 주제를 정확히 맞춰 모은 스레드(오케스트레이터 대화: 프로젝트 주제 + 들어온 일 주제).
pub fn thread_topics(
    history: &[EventRow],
    recent: &[EventRow],
    topics: &[String],
) -> Vec<EventRow> {
    let hit = |e: &EventRow| topics.iter().any(|t| t == &e.topic) && is_thread_event(&e.kind);
    let auto = hidden_in_thread;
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
            jc_proto::topic::topic_matches(topic, &e.topic)
        }
    };
    let last = history.iter().map(|e| e.seq).max().unwrap_or(0);
    let mut out: Vec<EventRow> = history
        .iter()
        .filter(|e| matches(e) && is_thread_event(&e.kind))
        .filter(|e| !hidden_in_thread(e))
        .cloned()
        .collect();
    for e in recent {
        if e.seq > last && matches(e) && is_thread_event(&e.kind) && !hidden_in_thread(e) {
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

fn short(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        let mut t: String = one.chars().take(n).collect();
        t.push('…');
        t
    }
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
    let name = tool
        .strip_prefix("mcp__jadecode__")
        .or_else(|| tool.strip_prefix("jadecode_"))
        .unwrap_or(tool);
    if detail.is_empty() {
        name.to_string()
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
        "msg.human" => (Bubble::Human, "나".to_string(), txt("text"), "info"),
        "instance.output" => (Bubble::Agent, who.clone(), txt("text"), "muted"),
        "instance.tool_use" => (
            Bubble::Tool,
            String::new(),
            tool_summary(b["tool"].as_str().unwrap_or(""), &b["input"]),
            "muted",
        ),
        "instance.file_written" => (
            Bubble::Tool,
            String::new(),
            format!("파일 씀 · {}", b["path"].as_str().unwrap_or("")),
            "muted",
        ),
        "instance.turn_end" => {
            let u = &b["usage"];
            let tokens = u["input"].as_u64().unwrap_or(0) + u["output"].as_u64().unwrap_or(0);
            let cost = u["cost_usd"].as_f64().unwrap_or(0.0);
            let mut t = format!("턴 {} 끝", b["turn"].as_u64().unwrap_or(0));
            if tokens > 0 {
                t.push_str(&format!(" · {tokens} 토큰"));
            }
            if cost > 0.0 {
                t.push_str(&format!(" · ${cost:.3}"));
            }
            let tone = if b["is_error"].as_bool() == Some(true) {
                "err"
            } else {
                "muted"
            };
            (Bubble::System, String::new(), t, tone)
        }
        "instance.turn_error" => (
            Bubble::System,
            String::new(),
            format!("턴 오류: {}", txt("error")),
            "err",
        ),
        "instance.started" => (
            Bubble::System,
            String::new(),
            format!(
                "{}가 들어왔습니다 · {}",
                bot_look(b["bot"].as_str().unwrap_or("")).name,
                crate::format::agent_label(b["agent"].as_str().unwrap_or("claude"))
            ),
            "info",
        ),
        "card.added" => (
            Bubble::System,
            String::new(),
            format!("카드를 만들었습니다 · {}", txt("title")),
            "info",
        ),
        "intake.received" => {
            let src = if txt("connector").is_empty() {
                txt("source")
            } else {
                txt("connector")
            };
            let from = txt("from");
            (
                Bubble::System,
                String::new(),
                format!(
                    "새 일이 들어왔습니다 · {} · {}",
                    if from.is_empty() || from == "나" {
                        src
                    } else {
                        format!("{src} {from}")
                    },
                    txt("title")
                ),
                "info",
            )
        }
        "intake.triaged" => (
            Bubble::System,
            String::new(),
            match b["decision"].as_str() {
                Some("card") => "들어온 일을 카드로 만들었습니다".to_string(),
                Some("archive") => "들어온 일을 보관했습니다".to_string(),
                _ => "들어온 일을 분류했습니다".to_string(),
            },
            "muted",
        ),
        "instance.exited" => (
            Bubble::System,
            String::new(),
            "인스턴스 끝남".into(),
            "muted",
        ),
        "instance.failed" => (
            Bubble::System,
            String::new(),
            format!("인스턴스 실패: {}", txt("error")),
            "err",
        ),
        "instance.restarted" => (Bubble::System, String::new(), "다시 띄움".into(), "warn"),
        "card.created" => (
            Bubble::System,
            String::new(),
            format!("카드 생성 · {}", txt("title")),
            "muted",
        ),
        "card.from_intake" => (
            Bubble::System,
            String::new(),
            format!(
                "출처 · {}{}{}",
                b["source"].as_str().unwrap_or(""),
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
        "card.owner_changed" => {
            let from = txt("from");
            let to = txt("to");
            let note = txt("note");
            let line = match (from.is_empty(), to.is_empty()) {
                (_, true) => "담당을 비웠습니다".to_string(),
                (false, false) if from != to => format!("{from} → {to} 담당을 넘겼습니다"),
                _ => format!("{to} 담당"),
            };
            let line = if note.is_empty() {
                line
            } else {
                format!("{line} · {note}")
            };
            (Bubble::System, String::new(), line, "info")
        }
        "card.pr_linked" => (
            Bubble::System,
            String::new(),
            if b["pr"].is_object() {
                format!(
                    "PR #{} · {}",
                    b["pr"]["number"].as_u64().unwrap_or(0),
                    crate::format::pr_state_label(b["pr"]["state"].as_str().unwrap_or(""))
                )
            } else {
                "PR 연결을 뗐습니다".to_string()
            },
            "info",
        ),
        "automation.fired" => (
            Bubble::System,
            String::new(),
            format!(
                "자동 실행 · {} · {}{}",
                txt("name"),
                txt("trigger"),
                if b["delivered"].as_bool() == Some(false) {
                    " · 보내지 못함"
                } else {
                    ""
                }
            ),
            if b["delivered"].as_bool() == Some(false) {
                "warn"
            } else {
                "info"
            },
        ),
        "card.paused" => {
            let n = b["commits"]
                .as_array()
                .map(|a| a.iter().filter(|c| c.get("sha").is_some()).count())
                .unwrap_or(0);
            let mut t = "일시정지했습니다".to_string();
            if n > 0 {
                t.push_str(&format!(" · 하던 변경을 커밋 {n}개로 남김"));
            }
            if !txt("note").is_empty() {
                t.push_str(&format!(" · {}", txt("note")));
            }
            (Bubble::System, String::new(), t, "warn")
        }
        "card.resumed" => (
            Bubble::System,
            String::new(),
            format!(
                "이어서 합니다 · {}",
                crate::format::agent_label(b["agent"].as_str().unwrap_or("claude"))
            ),
            "info",
        ),
        "card.agent_switched" => {
            let label = |v: &serde_json::Value| {
                v["agent"]
                    .as_str()
                    .filter(|a| !a.is_empty())
                    .map(crate::format::agent_label)
                    .unwrap_or_default()
            };
            let from = label(&b["from"]);
            let to = match b["to"]["profile"].as_str() {
                Some(p) => format!("{} (프로필 {p})", label(&b["to"])),
                None => label(&b["to"]),
            };
            let mut t = if from.is_empty() {
                format!("{to}에게 넘겼습니다")
            } else {
                format!("{from} → {to} 넘겼습니다")
            };
            if !txt("note").is_empty() {
                t.push_str(&format!(" · {}", txt("note")));
            }
            (Bubble::System, String::new(), t, "info")
        }
        "instance.stopped" => (
            Bubble::System,
            String::new(),
            match b["reason"].as_str() {
                Some("paused") => "봇을 멈췄습니다(일시정지)".to_string(),
                Some("switched") => "봇을 멈췄습니다(바꿔 넘김)".to_string(),
                _ => "봇을 멈췄습니다".to_string(),
            },
            "muted",
        ),
        "card.setup_ran" => {
            let ok = b["ok"].as_bool() == Some(true);
            (
                Bubble::System,
                String::new(),
                if ok {
                    "준비 스크립트 끝남".to_string()
                } else {
                    let last = b["tail"]
                        .as_array()
                        .and_then(|a| a.iter().rev().find_map(|l| l.as_str()))
                        .unwrap_or("");
                    format!("준비 스크립트 실패 · {}", short(last, 120))
                },
                if ok { "ok" } else { "err" },
            )
        }
        "card.run_started" => (
            Bubble::System,
            String::new(),
            format!("실행 · 포트 {}", b["port"].as_u64().unwrap_or(0)),
            "info",
        ),
        "card.run_stopped" => (
            Bubble::System,
            String::new(),
            match (b["by"].as_str(), b["code"].as_i64()) {
                (Some("stop"), _) => "실행을 멈췄습니다".to_string(),
                (_, Some(c)) => format!("실행이 끝났습니다 · 코드 {c}"),
                _ => "실행이 끝났습니다".to_string(),
            },
            "muted",
        ),
        "card.stage_changed" => (
            Bubble::System,
            String::new(),
            format!(
                "단계 {} → {}",
                crate::format::stage_label(b["from"].as_str().unwrap_or("")),
                crate::format::stage_label(b["to"].as_str().unwrap_or(""))
            ),
            "info",
        ),
        "card.status_changed" => (
            Bubble::System,
            String::new(),
            format!(
                "상태 → {}",
                crate::format::status_label(b["to"].as_str().unwrap_or(""))
            ),
            "muted",
        ),
        // 자동 승인(`auto_approve`)이 묻지 않고 허용한 것.
        "permission.requested" if b["mode"] == "auto_approve" => (
            Bubble::System,
            String::new(),
            format!("자동 승인 · {}", crate::format::permission_line(e)),
            "muted",
        ),
        "permission.requested" => (
            Bubble::Notice,
            "권한 요청".to_string(),
            match b["deny_match"].as_str() {
                // 자동 승인이 켜져 있지만 막을 목록에 걸려 사람에게 묻는다.
                Some(d) => format!("{} · 막을 목록: {d}", crate::format::permission_line(e)),
                None => crate::format::permission_line(e),
            },
            "warn",
        ),
        "permission.resolved" => (
            Bubble::System,
            String::new(),
            format!(
                "권한 #{} {}",
                b["request_seq"].as_u64().unwrap_or(0),
                if b["allow"].as_bool() == Some(true) {
                    "승인됨"
                } else {
                    "거절됨"
                }
            ),
            "muted",
        ),
        k => {
            let (head, text) = crate::format::event_line(e);
            let tone = match k {
                "msg.ask" | "msg.propose" | "msg.escalation" => "warn",
                "msg.error" => "err",
                "msg.report_done" => "ok",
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
    let one: String = base.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 400 {
        one.chars().take(400).collect::<String>() + "…"
    } else {
        one
    }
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

/// 인라인 서식(`**굵게**`, `` `코드` ``)을 화면에서 지운다. 글자는 그대로 둔다.
pub fn strip_inline(s: &str) -> String {
    s.replace("**", "").replace("__", "")
}

/// diff 줄 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    File,
    Hunk,
    Add,
    Del,
    Context,
    Meta,
}

pub fn diff_lines(text: &str) -> Vec<(DiffKind, String)> {
    text.lines()
        .map(|l| {
            let k = if l.starts_with("diff --git") || l.starts_with("## ") {
                DiffKind::File
            } else if l.starts_with("@@") {
                DiffKind::Hunk
            } else if l.starts_with("+++") || l.starts_with("---") || l.starts_with("index ") {
                DiffKind::Meta
            } else if l.starts_with('+') {
                DiffKind::Add
            } else if l.starts_with('-') {
                DiffKind::Del
            } else if l.starts_with("new file")
                || l.starts_with("deleted file")
                || l.starts_with("?? ")
            {
                DiffKind::Meta
            } else {
                DiffKind::Context
            };
            (k, l.to_string())
        })
        .collect()
}

/// diff 요약: 바뀐 파일 수·더한 줄·뺀 줄.
pub fn diff_stat(lines: &[(DiffKind, String)]) -> (usize, usize, usize) {
    let files = lines
        .iter()
        .filter(|(k, l)| *k == DiffKind::File && l.starts_with("diff --git"))
        .count();
    let add = lines.iter().filter(|(k, _)| *k == DiffKind::Add).count();
    let del = lines.iter().filter(|(k, _)| *k == DiffKind::Del).count();
    (files, add, del)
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

/// 이벤트를 낸 인스턴스 id(사람·시스템이면 None).
pub fn speaker_of(e: &EventRow) -> Option<String> {
    if e.kind == "msg.human" {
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
    if e.body["actor"]["role"].as_str() == Some("orchestrator") {
        return "orchestrator".into();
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
        "card.added" => Some(ChatAction {
            seq: e.seq,
            verb: "카드를 만들었습니다".into(),
            title: s(&b["title"]),
            card: b["card"].as_str().map(String::from),
            icon: "card",
        }),
        "instance.tool_use" => {
            let tool = b["tool"].as_str().unwrap_or("");
            let name = tool
                .strip_prefix("mcp__jadecode__")
                .or_else(|| tool.strip_prefix("jadecode_"))
                .unwrap_or(tool);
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
        let who = speaker_of(e);
        let speaking = matches!(it.bubble, Bubble::Agent | Bubble::Tool | Bubble::Notice)
            || e.kind == "instance.turn_end"
            || e.kind == "instance.turn_error";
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
            (_, "instance.turn_end") | (_, "instance.turn_error") => ChatEntry::TurnEnd {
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
        .filter(|i| i.card.as_deref() == Some(card) && i.role != "orchestrator")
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
    if e.kind == "msg.human" {
        return ("나".into(), short(&it.text, 120));
    }
    let who = bot_look(&bot_of(e, &Default::default())).name;
    let text = match e.kind.as_str() {
        "instance.output" => it.text,
        _ if it.head.is_empty() => it.text,
        _ => format!(
            "{} · {}",
            it.head.split(" · ").next().unwrap_or(""),
            it.text
        ),
    };
    (who, short(&text, 120))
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
    match card_status {
        "blocked" | "failed" => return Mood::Stuck,
        "done" => return Mood::Done,
        "waiting_human" => return Mood::Wait,
        _ => {}
    }
    match instance_state {
        Some("busy" | "starting") => Mood::Work,
        _ => Mood::Rest,
    }
}

/// 봇 아바타 SVG: 둥근 사각형 머리 하나에 눈 두 개, 짧은 안테나.
/// 18px에서도 읽히도록 세부는 최소로 두고, 상태는 눈(과 안테나 높이)으로만 보여 준다.
/// 역할 차이도 작게 둔다: 오케스트레이터는 금색 안테나 끝, 워커는 이마 띠(안테나 없음),
/// 리뷰어는 한쪽 눈에 렌즈, 리서처는 빛나는 전구 끝이다.
pub fn bot_svg(key: &str, color: u32, mood: Mood) -> String {
    const INK: &str = "#141824";
    let body = format!("#{color:06x}");
    // 안테나 줄기와 이마 띠에 쓰는 한 톤 어두운 몸 색이다.
    let dark = {
        let ch = |shift: u32| ((((color >> shift) & 0xff) as f32) * 0.7) as u32;
        format!("#{:02x}{:02x}{:02x}", ch(16), ch(8), ch(0))
    };
    let mut s = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 64 64">"##,
    );
    // 안테나(머리 뒤). 기다릴 때는 살짝 올라온다.
    if key != "worker" {
        let top = if mood == Mood::Wait { 4.5f32 } else { 6.5 };
        s.push_str(&format!(
            r##"<rect x="30.5" y="{top}" width="3" height="{}" rx="1.5" fill="{dark}"/>"##,
            16.0 - top
        ));
        let tip = match key {
            "orchestrator" => "#ffd25e",
            "researcher" => {
                s.push_str(&format!(
                    r##"<circle cx="32" cy="{top}" r="7" fill="#ffe680" fill-opacity="0.28"/>"##
                ));
                "#fff1a8"
            }
            _ => body.as_str(),
        };
        s.push_str(&format!(
            r##"<circle cx="32" cy="{top}" r="4.5" fill="{tip}"/>"##
        ));
    }
    // 머리
    s.push_str(&format!(
        r##"<rect x="5" y="14" width="54" height="46" rx="15" fill="{body}"/>"##
    ));
    if key == "worker" {
        // 둥근 모서리 밖으로 삐져나가지 않게 조금 들여 그린다.
        s.push_str(&format!(
            r##"<rect x="6.5" y="23" width="51" height="4.5" fill="{dark}"/>"##
        ));
    }
    let (lx, rx, ey) = (22.5f32, 41.5f32, 40.0f32);
    if key == "reviewer" {
        s.push_str(&format!(
            r##"<circle cx="{rx}" cy="{ey}" r="10" fill="#ffffff" fill-opacity="0.45" stroke="{INK}" stroke-width="2.5"/>"##
        ));
    }
    // 눈
    let line = format!(
        r##"stroke="{INK}" stroke-width="4.5" fill="none" stroke-linecap="round" stroke-linejoin="round""##
    );
    for x in [lx, rx] {
        let eye = match mood {
            // 정면을 보는 세로 알약
            Mood::Talk => format!(
                r##"<rect x="{}" y="{}" width="8" height="13" rx="4" fill="{INK}"/>"##,
                x - 4.0,
                ey - 6.5
            ),
            // 감은 눈: 납작한 선
            Mood::Rest => format!(
                r##"<path d="M{} {} H{}" {line}/>"##,
                x - 4.5,
                ey + 1.0,
                x + 4.5
            ),
            // 일하는 중: 눈꺼풀을 반쯤 내리고 아래를 본다
            Mood::Work => format!(
                r##"<path d="M{} {} H{} A5 5 0 0 1 {} {} Z" fill="{INK}"/>"##,
                x - 5.0,
                ey - 0.5,
                x + 5.0,
                x - 5.0,
                ey - 0.5
            ),
            // 기다림: 위를 보는 동그란 눈
            Mood::Wait => format!(
                r##"<circle cx="{x}" cy="{}" r="4.5" fill="{INK}"/>"##,
                ey - 3.5
            ),
            // 막힘: x 눈
            Mood::Stuck => format!(
                r##"<path d="M{a} {b} L{c} {d} M{c} {b} L{a} {d}" {line}/>"##,
                a = x - 3.5,
                b = ey - 3.5,
                c = x + 3.5,
                d = ey + 3.5
            ),
            // 끝남: 웃는 눈
            Mood::Done => format!(
                r##"<path d="M{} {} Q{x} {} {} {}" {line}/>"##,
                x - 4.5,
                ey + 2.5,
                ey - 6.0,
                x + 4.5,
                ey + 2.5
            ),
        };
        s.push_str(&eye);
    }
    s.push_str("</svg>");
    s
}

#[cfg(test)]
mod feature_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn latest_feature_event_wins() {
        let e = |seq, body| EventRow {
            seq,
            ts: 0,
            topic: "global".into(),
            kind: "features.changed".into(),
            body,
        };
        let mut s = BoardSnapshot::default();
        assert!(latest_features(&s).is_none());
        s.recent.push(e(3, json!({"features": {"fan_out": true}})));
        s.recent.push(e(
            7,
            json!({"features": {"fan_out": false, "pr_links": true}}),
        ));
        let (seq, f) = latest_features(&s).unwrap();
        assert_eq!(seq, 7);
        assert!(!f.on("fan_out") && f.on("pr_links"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Instance;

    #[test]
    fn goal_summary_prefers_goal_section() {
        let md = "# Safari 버튼\n\n배경 설명입니다.\n\n## 목표\n\n내보내기 버튼이 Safari에서 동작한다.\n";
        assert_eq!(goal_summary(md), "내보내기 버튼이 Safari에서 동작한다.");
        assert_eq!(goal_summary("# 제목만\n"), "제목만");
        assert_eq!(goal_summary("첫 문단\n"), "첫 문단");
    }

    #[test]
    fn questions_close_like_the_server_inbox() {
        let e = |seq: u64, topic: &str, kind: &str, body: serde_json::Value| EventRow {
            seq,
            ts: 0,
            topic: topic.into(),
            kind: kind.into(),
            body,
        };
        let c = "project/p/card/c";
        let mut s = BoardSnapshot {
            recent: vec![
                e(1, c, "msg.ask", json!({"question": "a"})),
                e(2, c, "msg.ask", json!({"question": "b"})),
                e(3, "project/p", "msg.ask", json!({"question": "o"})),
            ],
            ..Default::default()
        };
        let open = |s: &BoardSnapshot| open_questions(s).iter().map(|e| e.seq).collect::<Vec<_>>();
        assert_eq!(open(&s), vec![1, 2, 3]);
        // `reply_to`가 있는 답은 그 질문 하나만 닫는다.
        s.recent
            .push(e(4, c, "msg.human", json!({"text": "A", "reply_to": 1})));
        assert_eq!(open(&s), vec![2, 3]);
        // 닫기도 하나만.
        s.recent
            .push(e(5, "project/p", "msg.dismissed", json!({"reply_to": 3})));
        assert_eq!(open(&s), vec![2]);
        // `reply_to` 없는 사람 말은 그 주제의 질문을 모두 닫는다.
        s.recent
            .push(e(6, c, "msg.human", json!({"text": "다 됐어"})));
        assert!(open(&s).is_empty());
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
    fn tool_lines_are_short() {
        let s = tool_summary("Bash", &json!({"command": "cargo test\n  --all"}));
        assert_eq!(s, "Bash · cargo test --all");
        assert_eq!(
            tool_summary("mcp__jadecode__report", &json!({"summary":"done"})),
            "report · done"
        );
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
    fn diff_classifies_lines() {
        let d = "## repo\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n ctx\n";
        let l = diff_lines(d);
        assert_eq!(diff_stat(&l), (1, 1, 1));
        assert_eq!(l[4].0, DiffKind::Hunk);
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
    fn review_and_subcards() {
        let mut s = BoardSnapshot::default();
        let mk = |p: &str, status: &str| Card {
            path: format!("work/a/{p}"),
            id: p.into(),
            title: p.into(),
            project: "a".into(),
            stage: "implement".into(),
            status: status.into(),
            last: None,
        };
        s.cards = vec![
            mk("p", "idle"),
            mk("k1", "done"),
            mk("k2", "working"),
            mk("x", "idle"),
        ];
        let links: std::collections::HashMap<String, String> = [
            ("work/a/k1".to_string(), "work/a/p".to_string()),
            ("work/a/k2".to_string(), "work/a/p".to_string()),
            ("work/a/gone".to_string(), "work/a/p".to_string()),
        ]
        .into_iter()
        .collect();
        assert_eq!(subcard_progress(&s, &links, "work/a/p"), Some((1, 2)));
        assert_eq!(subcard_progress(&s, &links, "work/a/x"), None);
        assert_eq!(children_of(&s, &links, "work/a/p")[0].path, "work/a/k1");

        let ev = |seq: u64, kind: &str, body: serde_json::Value| EventRow {
            seq,
            ts: 0,
            topic: "project/a/card/p".into(),
            kind: kind.into(),
            body,
        };
        s.recent = vec![
            ev(1, "msg.ask", serde_json::json!({"question": "q"})),
            ev(
                2,
                "msg.ask",
                serde_json::json!({"question": "검토", "review": true}),
            ),
        ];
        let r = open_review(&s, "work/a/p").unwrap();
        assert_eq!(r.seq, 2);
        assert!(open_review(&s, "work/a/x").is_none());
        s.recent
            .push(ev(3, "msg.human", serde_json::json!({"reply_to": 2})));
        assert!(open_review(&s, "work/a/p").is_none());
    }

    #[test]
    fn owner_pr_automation_lines() {
        let ev = |kind: &str, body: serde_json::Value| EventRow {
            seq: 1,
            ts: 0,
            topic: "project/a/card/c".into(),
            kind: kind.into(),
            body,
        };
        for k in ["card.owner_changed", "card.pr_linked", "automation.fired"] {
            assert!(is_thread_event(k), "{k}");
        }
        let t = |e: EventRow| thread_item(&e).text;
        assert_eq!(
            t(ev(
                "card.owner_changed",
                serde_json::json!({"from": "나", "to": "민지", "note": "로그인만 남음"})
            )),
            "나 → 민지 담당을 넘겼습니다 · 로그인만 남음"
        );
        assert_eq!(
            t(ev(
                "card.owner_changed",
                serde_json::json!({"from": null, "to": "나", "note": ""})
            )),
            "나 담당"
        );
        assert_eq!(
            t(ev(
                "card.owner_changed",
                serde_json::json!({"from": "나", "to": null})
            )),
            "담당을 비웠습니다"
        );
        assert_eq!(
            t(ev(
                "card.pr_linked",
                serde_json::json!({"pr": {"url": "u", "number": 4, "state": "merged"}})
            )),
            "PR #4 · 병합됨"
        );
        let fired = thread_item(&ev(
            "automation.fired",
            serde_json::json!({"name": "아침 정리", "trigger": "일정: 평일 09:00", "delivered": false}),
        ));
        assert_eq!(
            fired.text,
            "자동 실행 · 아침 정리 · 일정: 평일 09:00 · 보내지 못함"
        );
        assert_eq!(fired.tone, "warn");

        let mut meta = crate::board::CardMeta {
            me: "나".into(),
            ..Default::default()
        };
        meta.owners.insert("work/a/c".into(), "나".into());
        meta.owners.insert("work/a/d".into(), "민지".into());
        assert!(is_mine(&meta, "work/a/c"));
        assert!(!is_mine(&meta, "work/a/d"));
        assert!(!is_mine(&meta, "work/a/e"));
        assert_eq!(initial(" minji"), "M");
        assert_eq!(initial(""), "");
    }

    #[test]
    fn agentops_lines_and_auto_approve_hidden() {
        let t = "project/a/card/c";
        let mk = |seq: u64, kind: &str, body: serde_json::Value| ev(seq, t, kind, body);
        let rows = vec![
            mk(
                1,
                "permission.requested",
                serde_json::json!({"tool": "Bash", "input": {"command": "cargo test"}, "mode": "auto_approve"}),
            ),
            mk(
                2,
                "permission.resolved",
                serde_json::json!({"request_seq": 1, "source": "auto_approve", "decision": "allow"}),
            ),
            mk(
                3,
                "permission.requested",
                serde_json::json!({"tool": "Bash", "input": {"command": "rm -rf x"}, "mode": "ask_human", "deny_match": "rm -rf"}),
            ),
            mk(
                4,
                "card.paused",
                serde_json::json!({"commits": [{"repo": "api", "sha": "abc"}], "note": "점심"}),
            ),
            mk(
                5,
                "card.agent_switched",
                serde_json::json!({"from": {"agent": "claude"}, "to": {"agent": "codex", "profile": null}, "note": ""}),
            ),
            mk(
                6,
                "card.setup_ran",
                serde_json::json!({"ok": false, "tail": ["a", "boom"]}),
            ),
        ];
        let th = thread(&rows, &[], t, true);
        // 자동 승인의 "승인됨" 줄은 빠진다.
        assert!(th.iter().all(|e| e.seq != 2), "{th:?}");
        assert_eq!(th.len(), 5);
        let it = |seq: u64| thread_item(rows.iter().find(|e| e.seq == seq).unwrap());
        assert_eq!(it(1).bubble, Bubble::System);
        assert_eq!(it(1).text, "자동 승인 · #1 Bash: cargo test");
        assert_eq!(it(3).bubble, Bubble::Notice);
        assert!(it(3).text.ends_with("막을 목록: rm -rf"), "{}", it(3).text);
        assert_eq!(
            it(4).text,
            "일시정지했습니다 · 하던 변경을 커밋 1개로 남김 · 점심"
        );
        assert!(it(5).text.contains("→"), "{}", it(5).text);
        assert_eq!(it(6).tone, "err");
        assert!(it(6).text.ends_with("boom"));
    }
}
