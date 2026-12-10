//! 자동 실행(`automations`): 프로젝트마다 일정·조건을 정해 두면 서버가 그때 오케스트레이터에게
//! 정해 둔 지시를 보낸다(Cursor Projects의 구독, Orca의 일정·트리거).
//!
//! - **규칙**은 `.jadecode/automations/<프로젝트>.json`에 둔다: `{"rules": [Rule]}`. 이름·지시·켜짐과
//!   언제(`when`), 마지막 실행 때와 결과를 담는다.
//! - **일정**: `every {minutes}`(N분·N시간마다), `daily {at:"HH:MM"}`(매일), `weekdays {at}`(평일).
//!   시각은 서버 머신의 지역 시간이다.
//! - **조건**: `intake {connector}`(그 커넥터로 새 일이 들어옴, 빈 글이면 아무 출처나),
//!   `stuck {minutes}`(일하는 중·막힘·기다림 카드에 N분 동안 아무 이벤트가 없음, 한 번 막힐 때 한 번),
//!   `card_done`(카드가 끝남).
//! - **실행**: 프로젝트 오케스트레이터에게 `[자동 실행 · 이름] 까닭` + 지시를 보낸다. 떠 있지 않으면
//!   띄운다. 프로젝트 주제에 `automation.fired {id, name, trigger, prompt, delivered, instance}`를 남기고
//!   규칙 파일에 마지막 실행 때와 결과를 적는다.
//!
//! 서버는 [`spawn`]이 띄운 따라가기 루프 하나로 새 이벤트를 읽는다. 이 루프는 PR 주소 찾기
//! (`cardmeta::on_event`)도 함께 맡는다. 깃발이 모두 꺼져 있으면 이벤트를 읽지 않고 커서만 옮긴다.

use crate::projects::need;
use crate::rpc::Error;
use crate::server::{blocking_err, instance_start, require_str, Shared};
use jc_core::features::ids;
use jc_core::index;
use jc_core::topic::{card_topic, project_topic};
use jc_core::NewEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 자동 실행이 남기는 이벤트의 주체.
pub const ACTOR: &str = "system:automation";
/// 규칙 하나의 지시 길이 상한(글자).
pub const PROMPT_MAX: usize = 4000;
/// 프로젝트 하나의 규칙 수 상한.
pub const RULES_MAX: usize = 50;

/// 언제 실행하나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    /// N분마다(시간 단위는 60의 배수로 둔다).
    Every { minutes: u32 },
    /// 매일 `HH:MM`(지역 시간).
    Daily { at: String },
    /// 평일(월~금) `HH:MM`.
    Weekdays { at: String },
    /// 새 일이 들어왔을 때. `connector`가 비었으면 아무 출처나.
    Intake {
        #[serde(default)]
        connector: String,
    },
    /// 카드가 N분 동안 멈춰 있을 때.
    Stuck { minutes: u32 },
    /// 카드가 끝났을 때.
    CardDone,
}

impl Default for When {
    fn default() -> Self {
        When::Every { minutes: 60 }
    }
}

impl When {
    /// 시간으로 도는 일정인가(아니면 이벤트 조건).
    pub fn is_schedule(&self) -> bool {
        matches!(
            self,
            When::Every { .. } | When::Daily { .. } | When::Weekdays { .. }
        )
    }
}

fn yes() -> bool {
    true
}

/// 자동 실행 규칙 하나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub when: When,
    /// 만든(또는 일정을 바꾼) 때. 그 전 일정은 따라잡지 않는다.
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub last_run_ms: u64,
    /// 마지막 실행 결과(사람이 읽는 짧은 글).
    #[serde(default)]
    pub last_result: String,
    #[serde(default)]
    pub runs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    rules: Vec<Rule>,
}

/// 규칙 파일을 읽고 쓰는 동안 잡는 잠금(따라가기 루프와 RPC가 함께 쓴다).
static LOCK: Mutex<()> = Mutex::new(());

pub fn path(root: &Path, project: &str) -> PathBuf {
    root.join(".jadecode/automations")
        .join(format!("{project}.json"))
}

/// 규칙 목록(없거나 깨졌으면 빈 목록).
pub fn load(root: &Path, project: &str) -> Vec<Rule> {
    std::fs::read_to_string(path(root, project))
        .ok()
        .and_then(|t| serde_json::from_str::<File>(&t).ok())
        .map(|f| f.rules)
        .unwrap_or_default()
}

fn save(root: &Path, project: &str, rules: &[Rule]) -> anyhow::Result<()> {
    let p = path(root, project);
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&File {
            rules: rules.to_vec(),
        })?,
    )?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

/// 잠근 채로 규칙 목록을 고친다.
fn edit<T>(root: &Path, project: &str, f: impl FnOnce(&mut Vec<Rule>) -> T) -> anyhow::Result<T> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut rules = load(root, project);
    let out = f(&mut rules);
    save(root, project, &rules)?;
    Ok(out)
}

// =====================================================================
// 시간
// =====================================================================

/// `HH:MM` → 자정부터 분.
pub fn parse_at(at: &str) -> Option<u32> {
    let (h, m) = at.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && at.trim().len() <= 5).then_some(h * 60 + m)
}

/// 서버 머신의 지역 시간 차(초, UTC보다 빠르면 +).
pub fn local_offset_secs(now_ms: u64) -> i64 {
    let t = (now_ms / 1000) as libc::time_t;
    // SAFETY: localtime_r는 넘긴 칸에만 쓴다.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff
    }
}

const DAY_MS: i64 = 86_400_000;

/// `now` 이전(같아도 됨)의 가장 최근 일정 시각(ms). 평일만이면 토·일은 건너뛴다.
pub fn last_slot(now_ms: u64, offset_secs: i64, at_min: u32, weekdays_only: bool) -> u64 {
    let local = now_ms as i64 + offset_secs * 1000;
    let day = local.div_euclid(DAY_MS);
    let mut slot_day = day;
    let mut slot = day * DAY_MS + at_min as i64 * 60_000;
    if slot > local {
        slot -= DAY_MS;
        slot_day -= 1;
    }
    if weekdays_only {
        // 1970-01-01은 목요일이다(0=일요일).
        while matches!((slot_day + 4).rem_euclid(7), 0 | 6) {
            slot -= DAY_MS;
            slot_day -= 1;
        }
    }
    (slot - offset_secs * 1000).max(0) as u64
}

/// 일정 규칙이 지금 돌 때인가.
pub fn is_due(r: &Rule, now_ms: u64, offset_secs: i64) -> bool {
    if !r.enabled {
        return false;
    }
    let since = r.last_run_ms.max(r.created_ms);
    match &r.when {
        When::Every { minutes } => now_ms >= since + (*minutes as u64).max(1) * 60_000,
        When::Daily { at } | When::Weekdays { at } => {
            let Some(m) = parse_at(at) else {
                return false;
            };
            let weekdays = matches!(r.when, When::Weekdays { .. });
            last_slot(now_ms, offset_secs, m, weekdays) > since
        }
        _ => false,
    }
}

// =====================================================================
// 검사
// =====================================================================

/// 사람이 보낸 규칙을 다듬고 검사한다.
pub fn validate(mut r: Rule) -> Result<Rule, String> {
    r.prompt = r.prompt.trim().to_string();
    if r.prompt.is_empty() {
        return Err("지시가 비어 있습니다".into());
    }
    if r.prompt.chars().count() > PROMPT_MAX {
        return Err(format!("지시가 너무 깁니다({PROMPT_MAX}자까지)"));
    }
    r.name = r.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if r.name.is_empty() {
        r.name = r
            .prompt
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(30)
            .collect();
    }
    r.name = r.name.chars().take(60).collect();
    match &mut r.when {
        When::Every { minutes } | When::Stuck { minutes } => {
            if *minutes == 0 || *minutes > 7 * 24 * 60 {
                return Err("분은 1분에서 7일 사이로 정합니다".into());
            }
        }
        When::Daily { at } | When::Weekdays { at } => {
            let m = parse_at(at).ok_or_else(|| format!("시각은 HH:MM으로 씁니다: {at}"))?;
            *at = format!("{:02}:{:02}", m / 60, m % 60);
        }
        When::Intake { connector } => *connector = connector.trim().to_string(),
        When::CardDone => {}
    }
    Ok(r)
}

/// 사람이 읽는 "언제" 글.
pub fn when_label(w: &When) -> String {
    match w {
        When::Every { minutes } if minutes % 60 == 0 => format!("{}시간마다", minutes / 60),
        When::Every { minutes } => format!("{minutes}분마다"),
        When::Daily { at } => format!("매일 {at}"),
        When::Weekdays { at } => format!("평일 {at}"),
        When::Intake { connector } if connector.is_empty() => "새 일이 들어오면".into(),
        When::Intake { connector } => format!("{connector}로 새 일이 들어오면"),
        When::Stuck { minutes } => format!("카드가 {minutes}분 멈추면"),
        When::CardDone => "카드가 끝나면".into(),
    }
}

// =====================================================================
// RPC
// =====================================================================

fn project_param(sh: &Shared, params: &Value) -> Result<String, Error> {
    let p = require_str(params, "project")?;
    if p.is_empty()
        || p.starts_with('.')
        || p.contains(['/', '\\', '\0'])
        || !sh.root.join("work").join(&p).is_dir()
    {
        return Err(Error::invalid_params(format!("no such project: {p}")));
    }
    Ok(p)
}

fn rule_json(r: &Rule) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
    v["when_label"] = json!(when_label(&r.when));
    v
}

/// `automations.list {project}` → `{project, rules, now_ms}`.
pub fn list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::AUTOMATIONS)?;
    let p = project_param(sh, params)?;
    let rules: Vec<Value> = load(&sh.root, &p).iter().map(rule_json).collect();
    Ok(json!({"project": p, "rules": rules, "now_ms": jc_core::event::now_ms()}))
}

async fn announce(sh: &Shared, project: &str, kind: &str, body: Value) -> Vec<u64> {
    sh.append(vec![NewEvent::new(
        project_topic(&format!("work/{project}")),
        kind,
        body,
    )
    .with_actor(ACTOR)])
        .await
        .unwrap_or_default()
}

/// `automations.save {project, rule}` → `{rule}`. `rule.id`가 없거나 모르는 것이면 새로 만든다.
/// 일정을 바꾸면 그 때부터 다시 센다(지난 일정을 따라잡지 않는다).
pub async fn save_rule(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AUTOMATIONS)?;
    let p = project_param(&sh, params)?;
    let raw: Rule = serde_json::from_value(params.get("rule").cloned().unwrap_or(Value::Null))
        .map_err(|e| Error::invalid_params(format!("rule: {e}")))?;
    let r = validate(raw).map_err(Error::invalid_params)?;
    let root = sh.root.clone();
    let p2 = p.clone();
    let saved = tokio::task::spawn_blocking(move || {
        edit(&root, &p2, |rules| -> Result<Rule, Error> {
            let now = jc_core::event::now_ms();
            match rules.iter_mut().find(|x| !r.id.is_empty() && x.id == r.id) {
                Some(old) => {
                    let mut next = r.clone();
                    next.last_run_ms = old.last_run_ms;
                    next.last_result = old.last_result.clone();
                    next.runs = old.runs;
                    next.created_ms = if old.when == r.when && old.enabled == r.enabled {
                        old.created_ms
                    } else {
                        now
                    };
                    *old = next.clone();
                    Ok(next)
                }
                None => {
                    if rules.len() >= RULES_MAX {
                        return Err(Error::invalid_params(format!(
                            "규칙은 프로젝트마다 {RULES_MAX}개까지입니다"
                        )));
                    }
                    let mut next = r.clone();
                    next.id = format!("au-{}", jc_core::ulid::new_id().to_lowercase());
                    next.created_ms = now;
                    next.last_run_ms = 0;
                    next.last_result = String::new();
                    next.runs = 0;
                    rules.push(next.clone());
                    Ok(next)
                }
            }
        })
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| Error::internal(e.to_string()))??;
    announce(
        &sh,
        &p,
        "automation.saved",
        json!({"id": saved.id, "name": saved.name}),
    )
    .await;
    Ok(json!({"project": p, "rule": rule_json(&saved)}))
}

/// `automations.remove {project, id}` → `{removed}`.
pub async fn remove(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AUTOMATIONS)?;
    let p = project_param(&sh, params)?;
    let id = require_str(params, "id")?;
    let root = sh.root.clone();
    let (p2, id2) = (p.clone(), id.clone());
    let removed = tokio::task::spawn_blocking(move || {
        edit(&root, &p2, |rules| {
            let n = rules.len();
            rules.retain(|r| r.id != id2);
            n != rules.len()
        })
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| Error::internal(e.to_string()))?;
    if removed {
        announce(&sh, &p, "automation.removed", json!({"id": id})).await;
    }
    Ok(json!({"project": p, "id": id, "removed": removed}))
}

/// `automations.run {project, id}` → 지금 한 번 실행한다(꺼져 있어도).
pub async fn run_now(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AUTOMATIONS)?;
    let p = project_param(&sh, params)?;
    let id = require_str(params, "id")?;
    let rule = load(&sh.root, &p)
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| Error::invalid_params(format!("no rule {id}")))?;
    let fired = fire(&sh, &p, &rule, "지금 실행").await;
    Ok(json!({"project": p, "fired": fired}))
}

// =====================================================================
// 실행
// =====================================================================

/// 오케스트레이터에게 지시를 보낸다(떠 있지 않으면 띄운다). 결과를 이벤트와 규칙 파일에 남긴다.
pub async fn fire(sh: &Arc<Shared>, project: &str, rule: &Rule, why: &str) -> Value {
    let text = format!(
        "[자동 실행 · {}] {why}\n\n{}\n\n(사람이 정해 둔 자동 실행이다. 끝나면 짧게 결과를 남겨라.)",
        rule.name, rule.prompt
    );
    let live = sh.instances.list().await;
    let found = live
        .iter()
        .find(|i| i.role == "orchestrator" && i.project == project && i.state != "exited")
        .map(|i| i.id.clone());
    let mut error = String::new();
    let inst = match found {
        Some(i) => Some(i),
        None => {
            let p = json!({"role": "orchestrator", "project": project, "bot": "orchestrator"});
            match instance_start(sh.clone(), &p).await {
                Ok(v) => v["instance"]["id"].as_str().map(String::from),
                Err(e) => {
                    error = e.message;
                    None
                }
            }
        }
    };
    let delivered = match &inst {
        Some(i) => match sh.instances.send(i, &text).await {
            Ok(()) => true,
            Err(e) => {
                error = e.to_string();
                false
            }
        },
        None => false,
    };
    let result = if delivered {
        "보냄".to_string()
    } else if error.is_empty() {
        "보내지 못함".to_string()
    } else {
        format!(
            "보내지 못함: {}",
            error.chars().take(120).collect::<String>()
        )
    };
    let body = json!({"id": rule.id, "name": rule.name, "trigger": why, "prompt": rule.prompt,
                      "when": when_label(&rule.when), "instance": inst, "delivered": delivered,
                      "error": error});
    let seqs = announce(sh, project, "automation.fired", body.clone()).await;
    let root = sh.root.clone();
    let (p, id) = (project.to_string(), rule.id.clone());
    let _ = tokio::task::spawn_blocking(move || {
        edit(&root, &p, |rules| {
            if let Some(r) = rules.iter_mut().find(|r| r.id == id) {
                r.last_run_ms = jc_core::event::now_ms();
                r.last_result = result;
                r.runs += 1;
            }
        })
    })
    .await;
    let mut out = body;
    out["seq"] = json!(seqs.last());
    out
}

/// 모든 프로젝트 이름.
fn projects(root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(root.join("work")) else {
        return vec![];
    };
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

/// 조건 규칙 고르기(이 이벤트에 걸리는 `when`인가).
type Picker = Box<dyn Fn(&When) -> bool + Send + Sync>;

/// 새 이벤트 하나가 조건 규칙에 걸리는지 보고 실행한다.
async fn on_event(sh: &Arc<Shared>, topic: &str, kind: &str, body: &Value, actor: &str) {
    if actor == ACTOR {
        return;
    }
    let seg: Vec<&str> = topic.split('/').collect();
    let (project, why, pick): (&str, String, Picker) = match (kind, seg.as_slice()) {
        ("intake.received", ["project", p, "intake"]) => {
            let conn = body["connector"].as_str().unwrap_or("").to_string();
            let src = body["source"].as_str().unwrap_or("").to_string();
            (
                p,
                format!(
                    "새로 들어온 일 {}: {}",
                    body["id"].as_str().unwrap_or(""),
                    body["title"].as_str().unwrap_or("")
                ),
                Box::new(move |w: &When| match w {
                    When::Intake { connector } => {
                        connector.is_empty() || *connector == conn || *connector == src
                    }
                    _ => false,
                }),
            )
        }
        ("card.status_changed", ["project", p, "card", c])
            if body["to"].as_str() == Some("done") =>
        {
            (
                p,
                format!("카드가 끝났습니다: work/{p}/{c}"),
                Box::new(|w: &When| matches!(w, When::CardDone)),
            )
        }
        _ => return,
    };
    let hits: Vec<Rule> = load(&sh.root, project)
        .into_iter()
        .filter(|r| r.enabled && pick(&r.when))
        .collect();
    for r in &hits {
        fire(sh, project, r, &why).await;
    }
}

/// 멈춘 카드: `(카드, 상태, 마지막 이벤트 seq, 마지막 이벤트 ts)`.
fn quiet_cards(root: &Path, project: &str) -> Vec<(String, String, u64, u64)> {
    let Ok(conn) = index::open_index_ro(root) else {
        return vec![];
    };
    let Ok(rows) = index::card_rows(&conn) else {
        return vec![];
    };
    let mut out = vec![];
    for r in rows.into_iter().filter(|r| {
        r.project == project && matches!(r.status.as_str(), "working" | "blocked" | "waiting_human")
    }) {
        let t = card_topic(&r.path);
        let last: Option<(i64, i64)> = conn
            .query_row(
                "SELECT MAX(seq), MAX(ts) FROM events WHERE topic = ?1 OR topic LIKE ?1 || '/%'",
                [&t],
                |x| Ok((x.get::<_, Option<i64>>(0)?, x.get::<_, Option<i64>>(1)?)),
            )
            .ok()
            .and_then(|(a, b)| Some((a?, b?)));
        if let Some((seq, ts)) = last {
            out.push((r.path, r.status, seq as u64, ts as u64));
        }
    }
    out
}

/// 일정과 멈춘 카드 조건을 본다. `stuck_seen`은 이미 알린 (규칙, 카드) → 그때의 마지막 seq.
async fn tick(sh: &Arc<Shared>, stuck_seen: &mut HashMap<(String, String), u64>) {
    let now = jc_core::event::now_ms();
    let offset = local_offset_secs(now);
    for p in projects(&sh.root) {
        let rules = load(&sh.root, &p);
        if rules.is_empty() {
            continue;
        }
        for r in rules.iter().filter(|r| r.when.is_schedule()) {
            if is_due(r, now, offset) {
                fire(sh, &p, r, &format!("일정: {}", when_label(&r.when))).await;
            }
        }
        let stuck: Vec<&Rule> = rules
            .iter()
            .filter(|r| r.enabled && matches!(r.when, When::Stuck { .. }))
            .collect();
        if stuck.is_empty() {
            continue;
        }
        let root = sh.root.clone();
        let p2 = p.clone();
        let cards = tokio::task::spawn_blocking(move || quiet_cards(&root, &p2))
            .await
            .unwrap_or_default();
        for r in stuck {
            let When::Stuck { minutes } = r.when else {
                continue;
            };
            for (card, status, seq, ts) in &cards {
                if now < ts + minutes as u64 * 60_000 {
                    continue;
                }
                let key = (r.id.clone(), card.clone());
                if stuck_seen.get(&key) == Some(seq) {
                    continue;
                }
                stuck_seen.insert(key, *seq);
                let why = format!(
                    "카드가 {minutes}분 넘게 멈춰 있습니다({}): {card}",
                    jc_client_status(status)
                );
                fire(sh, &p, r, &why).await;
            }
        }
    }
}

fn jc_client_status(s: &str) -> &'static str {
    match s {
        "working" => "일하는 중",
        "blocked" => "막힘",
        "waiting_human" => "사람을 기다림",
        _ => "기타",
    }
}

/// 새 이벤트를 따라가며 자동 실행 조건과 PR 주소 찾기를 돌리고, `tick`마다 일정을 본다.
/// `ci`는 CI·리뷰 되먹임(`ci_feedback`)의 `(PR을 다시 보는 간격, 저절로 보내는 가장 짧은 간격)`이다.
/// 턴이 끝날 때의 체크포인트(`checkpoints`)도 여기서 찍는다.
pub fn spawn(sh: Arc<Shared>, tick_every: Duration, ci: (Duration, Duration)) {
    tokio::spawn(async move {
        let mut head_rx = sh.head.clone();
        let mut cursor = *head_rx.borrow();
        let mut stuck_seen: HashMap<(String, String), u64> = HashMap::new();
        let mut last_tick = Instant::now();
        let mut last_pr = Instant::now();
        let mut last_ci = Instant::now();
        let (ci_tick, ci_gap) = ci;
        let nap = tick_every.min(ci_tick);
        // 이 고리가 맡은 깃발. 모두 꺼져 있으면 타이머도 이벤트 깨움도 없이 켜지기를 기다린다.
        const GROUP: &[&str] = &[
            ids::AUTOMATIONS,
            ids::PR_LINKS,
            ids::CHECKPOINTS,
            ids::CI_FEEDBACK,
        ];
        loop {
            if !GROUP.iter().any(|id| sh.features.on(id)) {
                sh.features.wait_any(GROUP).await;
                // 꺼져 있던 동안의 이벤트는 읽지 않는다(꺼져 있을 때와 같다).
                cursor = *head_rx.borrow_and_update();
            }
            tokio::select! {
                r = head_rx.changed() => if r.is_err() { return; },
                _ = tokio::time::sleep(nap) => {}
                _ = sh.features.wait_all_off(GROUP) => continue,
            }
            let head = *head_rx.borrow();
            let autos = sh.features.on(ids::AUTOMATIONS);
            let prs = sh.features.on(ids::PR_LINKS);
            let ckpt = sh.features.on(ids::CHECKPOINTS);
            if head > cursor {
                if autos || prs || ckpt {
                    let root = sh.root.clone();
                    let from = cursor;
                    let rows = tokio::task::spawn_blocking(move || read_after(&root, from))
                        .await
                        .unwrap_or_default();
                    for (seq, topic, kind, line) in rows {
                        cursor = cursor.max(seq);
                        let Ok(v) = serde_json::from_str::<Value>(&line) else {
                            continue;
                        };
                        let actor = v["actor"].as_str().unwrap_or("");
                        if autos {
                            on_event(&sh, &topic, &kind, &v["body"], actor).await;
                        }
                        if prs {
                            crate::cardmeta::on_event(&sh, &topic, &kind, &v["body"]).await;
                        }
                        if ckpt && kind == "instance.turn_end" {
                            crate::gitwork::on_turn_end(&sh, &topic, &v["body"]).await;
                        }
                    }
                    // 색인이 head를 아직 따라오지 못했으면 다음 차례에 마저 읽는다.
                } else {
                    cursor = head;
                }
            }
            if autos && last_tick.elapsed() >= tick_every {
                last_tick = Instant::now();
                tick(&sh, &mut stuck_seen).await;
            }
            if prs && last_pr.elapsed() >= Duration::from_secs(600) {
                last_pr = Instant::now();
                crate::cardmeta::refresh_open(&sh, Duration::from_secs(600)).await;
            }
            if sh.features.on(ids::CI_FEEDBACK) && last_ci.elapsed() >= ci_tick {
                last_ci = Instant::now();
                crate::gitwork::ci_poll(&sh, ci_gap).await;
            }
        }
    });
}

type Row = (u64, String, String, String);

fn read_after(root: &Path, from: u64) -> Vec<Row> {
    let Ok(conn) = index::open_index_ro(root) else {
        return vec![];
    };
    let Ok(mut st) = conn
        .prepare("SELECT seq, topic, kind, line FROM events WHERE seq > ?1 ORDER BY seq LIMIT 500")
    else {
        return vec![];
    };
    st.query_map([from as i64], |r| {
        Ok((
            r.get::<_, i64>(0)? as u64,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })
    .map(|it| it.filter_map(|x| x.ok()).collect())
    .unwrap_or_default()
}

/// 자동 실행 안내(오케스트레이터 브리프 덧말).
pub fn brief() -> &'static str {
    "\n\n## 자동 실행\n\n\
     - `[자동 실행 · 이름]`으로 시작하는 턴은 사람이 정해 둔 일정·조건이 보낸 지시다. 지시대로 하고, 끝나면 짧게 결과를 남겨라.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3_600_000;
    const M: u64 = 60_000;

    #[test]
    fn at_parse() {
        assert_eq!(parse_at("09:30"), Some(570));
        assert_eq!(parse_at("0:05"), Some(5));
        for bad in ["24:00", "9", "09:60", "a:b", "09:300"] {
            assert!(parse_at(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn slots() {
        // 2026-12-10(목) 12:00 UTC.
        let now = 1_796_904_000_000u64;
        assert_eq!((now / 86_400_000 + 4) % 7, 4);
        let day = now - 12 * H;
        assert_eq!(last_slot(now, 0, 9 * 60, false), day + 9 * H);
        assert_eq!(last_slot(now, 0, 13 * 60, false), day - 24 * H + 13 * H);
        // 지역 시간 +9: 지역 21:00이 지금이다. 지역 09:00은 UTC 00:00.
        assert_eq!(last_slot(now, 9 * 3600, 9 * 60, false), day);
        // 일요일 12:00이면 평일 09:00은 금요일.
        let sunday = now + 3 * 24 * H;
        assert_eq!(
            last_slot(sunday, 0, 9 * 60, true),
            day + 24 * H + 9 * H // 금요일
        );
        // 월요일 08:00이면 금요일 09:00, 10:00이면 월요일 09:00.
        let monday = now + 4 * 24 * H;
        assert_eq!(
            last_slot(monday - 4 * H, 0, 9 * 60, true),
            day + 24 * H + 9 * H
        );
        assert_eq!(last_slot(monday - 2 * H, 0, 9 * 60, true), monday - 3 * H);
    }

    #[test]
    fn due() {
        let now = 1_796_904_000_000u64; // 12:00 UTC
        let mut r = Rule {
            enabled: true,
            prompt: "x".into(),
            when: When::Every { minutes: 30 },
            created_ms: now - 20 * M,
            ..Default::default()
        };
        assert!(!is_due(&r, now, 0));
        r.created_ms = now - 31 * M;
        assert!(is_due(&r, now, 0));
        r.last_run_ms = now - 5 * M;
        assert!(!is_due(&r, now, 0));
        // 매일 09:00: 오늘 10시에 만들었으면 내일까지 기다린다.
        r.when = When::Daily { at: "09:00".into() };
        r.last_run_ms = 0;
        r.created_ms = now - 2 * H;
        assert!(!is_due(&r, now, 0));
        r.created_ms = now - 4 * H;
        assert!(is_due(&r, now, 0));
        r.last_run_ms = now - 2 * H;
        assert!(!is_due(&r, now, 0));
        r.enabled = false;
        r.last_run_ms = 0;
        assert!(!is_due(&r, now, 0));
        // 조건 규칙은 일정이 아니다.
        r.enabled = true;
        r.when = When::CardDone;
        assert!(!is_due(&r, now, 0));
    }

    #[test]
    fn validates() {
        let ok = validate(Rule {
            prompt: "  막힌 카드 정리\n둘째 줄 ".into(),
            when: When::Daily { at: "7:5".into() },
            ..Default::default()
        })
        .unwrap();
        assert_eq!(ok.name, "막힌 카드 정리");
        assert_eq!(ok.when, When::Daily { at: "07:05".into() });
        assert!(validate(Rule::default()).is_err());
        assert!(validate(Rule {
            prompt: "x".into(),
            when: When::Every { minutes: 0 },
            ..Default::default()
        })
        .is_err());
        assert!(validate(Rule {
            prompt: "x".into(),
            when: When::Weekdays { at: "25:00".into() },
            ..Default::default()
        })
        .is_err());
        assert_eq!(when_label(&When::Every { minutes: 120 }), "2시간마다");
        assert_eq!(
            when_label(&When::Stuck { minutes: 15 }),
            "카드가 15분 멈추면"
        );
        let j = serde_json::to_value(When::Intake {
            connector: "slack".into(),
        })
        .unwrap();
        assert_eq!(j, json!({"kind": "intake", "connector": "slack"}));
        let w: When = serde_json::from_value(json!({"kind": "card_done"})).unwrap();
        assert_eq!(w, When::CardDone);
    }

    #[test]
    fn load_save_roundtrip() {
        let d = jc_core::short_temp_root("jca");
        assert!(load(&d, "p1").is_empty());
        edit(&d, "p1", |r| {
            r.push(Rule {
                id: "a".into(),
                prompt: "x".into(),
                enabled: true,
                ..Default::default()
            })
        })
        .unwrap();
        let l = load(&d, "p1");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].when, When::Every { minutes: 60 });
        std::fs::write(path(&d, "p2"), "{broken").unwrap();
        assert!(load(&d, "p2").is_empty());
    }
}
