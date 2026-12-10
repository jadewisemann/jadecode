//! 에이전트를 부리는 일 다섯(다른 ADE에서 온 기능).
//!
//! - **자동 승인**(`auto_approve`): 프로젝트·카드마다 켜 두면 봇의 권한 요청을 사람에게 묻지 않고
//!   허용한다. 막을 목록(`rm -rf`, `git push --force` …)에 걸리면 예전처럼 사람에게 묻는다. 자동으로
//!   허용한 것은 `permission.requested`(mode `auto_approve`)·`permission.resolved`(source
//!   `auto_approve`)로 남는다. 설정은 `.jadecode/auto_approve.json`.
//! - **실행 프로필**(`launch_profiles`): 에이전트·모델·봇·추가 인자·환경 변수를 이름 붙여
//!   `.jadecode/launch_profiles.json`에 둔다. `instance.start {profile}`가 그 값으로 워커를 띄운다.
//! - **일시정지·재개**(`pause_resume`): `card.pause`는 카드의 봇을 멈추고 하던 변경을 카드 브랜치에
//!   작업 중 커밋으로 남긴다(`.jadecode/paused.json`에 기록). 일시정지된 카드에서 워커를 띄우면
//!   (`card.resume` 또는 그냥 `instance.start`) 지난 대화 요약과 커밋을 브리프에 붙여 이어서 한다.
//! - **에이전트 바꿔 넘기기**(`agent_switch`): `card.switch_agent`는 지금 봇을 멈추고 다른
//!   에이전트(또는 프로필)로 새 워커를 띄워 인수인계 요약을 넘긴다.
//! - **준비·실행 스크립트**(`run_scripts`): 프로젝트마다 `.jadecode/scripts/<p>.json`에 준비(setup)·
//!   실행(run) 스크립트를 둔다. 카드 워크트리를 새로 만들면 준비 스크립트를 돌리고 끝날 때까지 봇의
//!   첫 브리프를 미룬다. 실행 스크립트는 `run.start`/`run.stop`으로 띄우고 멈추며, 포트를 하나 주고
//!   (`PORT`) 미리보기로 등록한다. 출력은 `run.log`로 읽는다.
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고, 권한 요청·워커 시작·워크트리 만들기는 예전
//! 길을 그대로 지난다.

use crate::gitwork::{card_repos, card_title, commit_repo, split_card};
use crate::instances::InstanceInfo;
use crate::projects::need;
use crate::rpc::Error;
use crate::server::{blocking_err, require_str, resolve_card, Shared};
use jc_core::features::ids;
use jc_core::taskmd::card_state;
use jc_core::topic::{card_topic, project_topic};
use jc_core::NewEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::oneshot;

// =====================================================================
// 공용
// =====================================================================

fn jc_dir(root: &Path) -> PathBuf {
    root.join(".jadecode")
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 임시 파일에 쓰고 바꿔 끼운다(반쯤 쓴 파일이 보이지 않게).
fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), Error> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| Error::internal(e.to_string()))?;
    }
    let tmp = p.with_extension(format!("tmp-{}", jc_core::ulid::new_id()));
    let text = serde_json::to_string_pretty(v).map_err(|e| Error::internal(e.to_string()))?;
    std::fs::write(&tmp, text).map_err(|e| Error::internal(e.to_string()))?;
    std::fs::rename(&tmp, p).map_err(|e| Error::internal(e.to_string()))
}

/// 글을 한 줄로 줄인다(글자 수 기준).
fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max).collect();
        format!("{cut}…")
    }
}

fn project_exists(root: &Path, p: &str) -> bool {
    !p.is_empty() && !p.contains('/') && p != "." && p != ".." && root.join("work").join(p).is_dir()
}

/// 카드에 떠 있는 봇(비교 시도는 뺀다).
pub async fn live_on_card(sh: &Shared, rel: &str) -> Vec<InstanceInfo> {
    sh.instances
        .list()
        .await
        .into_iter()
        .filter(|i| {
            i.card.as_deref() == Some(rel)
                && i.state != "exited"
                && !crate::bestof::is_attempt(&i.id)
        })
        .collect()
}

/// 봇을 멈추고 `instance.stopped`를 남긴다(오케스트레이터를 깨우지 않는다).
async fn stop_all(sh: &Shared, rel: &str, live: &[InstanceInfo], reason: &str) {
    for i in live {
        if sh.instances.stop(&i.id).await.is_ok() {
            let _ = sh
                .append(vec![NewEvent::new(
                    card_topic(rel),
                    "instance.stopped",
                    json!({"instance": i.id, "reason": reason, "bot": i.bot, "agent": i.agent}),
                )])
                .await;
        }
    }
}

/// `kind` 이벤트를 남기고 카드 상태를 바꾼다(바뀌면 `card.status_changed {from, to, source}`).
async fn set_status(
    sh: &Shared,
    rel: &str,
    status: &str,
    kind: &str,
    body: Value,
) -> Result<(), Error> {
    sh.append(vec![NewEvent::new(card_topic(rel), kind, body)])
        .await?;
    let content = std::fs::read_to_string(sh.root.join(rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    let from = cs.front.status.clone();
    if from == status {
        return Ok(());
    }
    let mut front = cs.front.clone();
    front.status = status.to_string();
    crate::server::set_front_cmd(
        sh,
        rel,
        front,
        "card.status_changed",
        json!({"from": from, "to": status, "source": kind}),
    )
    .await?;
    Ok(())
}

// =====================================================================
// 자동 승인
// =====================================================================

/// 막을 목록 기본값. 셸 명령·입력 글(작은 글자, 빈칸 하나로 줄인 것)에 이 조각이 있으면 사람에게
/// 묻는다. `tool:이름`은 도구 이름이 같으면 걸린다.
pub const DEFAULT_DENY: &[&str] = &[
    "rm -rf",
    "rm -fr",
    "rm -r ",
    "git push --force",
    "git push -f",
    "git push origin +",
    "git reset --hard",
    "git clean -f",
    "git checkout -- .",
    "git branch -d",
    "--no-verify",
    "sudo ",
    "mkfs",
    "dd if=",
    "chmod -r 777",
    "| sh",
    "| bash",
    "drop table",
    "drop database",
    "shutdown",
    "reboot",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AutoCfg {
    #[serde(default)]
    pub projects: BTreeMap<String, bool>,
    /// 카드마다 덮어쓴 값(없으면 프로젝트 값을 따른다).
    #[serde(default)]
    pub cards: BTreeMap<String, bool>,
    /// 사람이 고친 막을 목록. 없으면 [`DEFAULT_DENY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<Vec<String>>,
}

impl AutoCfg {
    pub fn deny_list(&self) -> Vec<String> {
        match &self.deny {
            Some(d) => d.clone(),
            None => DEFAULT_DENY.iter().map(|s| s.to_string()).collect(),
        }
    }
    /// 이 카드(없으면 프로젝트)에서 자동 승인이 켜져 있는가.
    pub fn effective(&self, project: &str, card: Option<&str>) -> bool {
        if let Some(v) = card.and_then(|c| self.cards.get(c)) {
            return *v;
        }
        self.projects.get(project).copied().unwrap_or(false)
    }
}

pub fn auto_path(root: &Path) -> PathBuf {
    jc_dir(root).join("auto_approve.json")
}

pub fn auto_load(root: &Path) -> AutoCfg {
    read_json(&auto_path(root))
}

/// 입력 글을 맞춰 보기 좋게 다듬는다(작은 글자, 빈칸 하나, JSON 이스케이프 풀기).
fn normalize(s: &str) -> String {
    s.replace("\\n", " ")
        .replace("\\t", " ")
        .replace("\\\"", "\"")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 막을 목록에 걸린 조각(없으면 None).
pub fn deny_match(deny: &[String], tool: &str, input: &Value) -> Option<String> {
    let blob = normalize(&input.to_string());
    deny.iter()
        .find(|d| {
            let d = d.trim();
            if d.is_empty() {
                return false;
            }
            if let Some(t) = d.strip_prefix("tool:") {
                return t.trim().eq_ignore_ascii_case(tool);
            }
            // 조각 끝의 빈칸은 뜻이 있다(`sudo `). 앞뒤를 빈칸 하나로 맞춘다.
            let needle = normalize(d) + if d.ends_with(' ') { " " } else { "" };
            blob.contains(&needle)
        })
        .cloned()
}

/// 권한 요청 하나에 대한 자동 승인 판단.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoDecision {
    /// 꺼져 있다(예전 길).
    Off,
    /// 묻지 않고 허용한다.
    Approve,
    /// 켜져 있지만 막을 목록에 걸렸다(사람에게 묻는다).
    Denied(String),
}

/// 깃발이 켜져 있을 때만 부른다.
pub fn auto_decide(
    root: &Path,
    project: &str,
    card: Option<&str>,
    tool: &str,
    input: &Value,
) -> AutoDecision {
    let cfg = auto_load(root);
    if !cfg.effective(project, card) {
        return AutoDecision::Off;
    }
    match deny_match(&cfg.deny_list(), tool, input) {
        Some(d) => AutoDecision::Denied(d),
        None => AutoDecision::Approve,
    }
}

fn auto_json(cfg: &AutoCfg) -> Value {
    json!({
        "projects": cfg.projects,
        "cards": cfg.cards,
        "deny": cfg.deny_list(),
        "default_deny": DEFAULT_DENY,
        "custom": cfg.deny.is_some(),
    })
}

/// `autoapprove.get` → `{projects, cards, deny, default_deny, custom}`.
pub fn rpc_auto_get(sh: &Shared) -> Result<Value, Error> {
    need(sh, ids::AUTO_APPROVE)?;
    Ok(auto_json(&auto_load(&sh.root)))
}

/// `autoapprove.set {project, on}` 또는 `{card, on: bool|null}`(null이면 프로젝트를 따른다).
pub async fn rpc_auto_set(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AUTO_APPROVE)?;
    let mut cfg = auto_load(&sh.root);
    let on = params.get("on").and_then(|v| v.as_bool());
    let (topic, body) = if let Some(c) = params.get("card").and_then(|v| v.as_str()) {
        let rel = resolve_card(&sh, c)?;
        match on {
            Some(v) => cfg.cards.insert(rel.clone(), v),
            None => cfg.cards.remove(&rel),
        };
        let project = split_card(&rel)
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let eff = cfg.effective(&project, Some(&rel));
        (
            card_topic(&rel),
            json!({"card": rel, "on": on, "effective": eff}),
        )
    } else {
        let p = require_str(params, "project")?;
        if !project_exists(&sh.root, &p) {
            return Err(Error::invalid_params(format!("no project {p}")));
        }
        let v = on.ok_or_else(|| Error::invalid_params("params.on required"))?;
        if v {
            cfg.projects.insert(p.clone(), true);
        } else {
            cfg.projects.remove(&p);
        }
        (project_topic(&p), json!({"project": p, "on": v}))
    };
    write_json(&auto_path(&sh.root), &cfg)?;
    sh.append(vec![NewEvent::new(topic, "autoapprove.changed", body)])
        .await?;
    Ok(auto_json(&cfg))
}

/// `autoapprove.deny {deny: [..] | null}` — 막을 목록을 바꾼다(null이면 기본값으로).
pub async fn rpc_auto_deny(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AUTO_APPROVE)?;
    let mut cfg = auto_load(&sh.root);
    cfg.deny = match params.get("deny") {
        Some(Value::Array(a)) => {
            let v: Vec<String> = a
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim_end_matches(['\n', '\r']).to_string())
                .filter(|s| !s.trim().is_empty())
                .take(200)
                .collect();
            Some(v)
        }
        _ => None,
    };
    write_json(&auto_path(&sh.root), &cfg)?;
    let n = cfg.deny_list().len();
    sh.append(vec![NewEvent::new(
        "global",
        "autoapprove.changed",
        json!({"deny": n, "custom": cfg.deny.is_some()}),
    )])
    .await?;
    Ok(auto_json(&cfg))
}

// =====================================================================
// 실행 프로필
// =====================================================================

/// 이름 붙인 실행 설정.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    /// 비우면 봇이 정한 에이전트.
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub model: String,
    /// 비우면 `worker`(또는 부르는 쪽이 정한 봇).
    #[serde(default)]
    pub bot: String,
    /// 에이전트 CLI에 덧붙일 인자.
    #[serde(default)]
    pub args: Vec<String>,
    /// 에이전트 프로세스에 줄 환경 변수.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProfileFile {
    #[serde(default)]
    profiles: Vec<Profile>,
}

pub const PROFILES_MAX: usize = 30;

pub fn profiles_path(root: &Path) -> PathBuf {
    jc_dir(root).join("launch_profiles.json")
}

pub fn profiles(root: &Path) -> Vec<Profile> {
    read_json::<ProfileFile>(&profiles_path(root)).profiles
}

pub fn profile(root: &Path, name: &str) -> Option<Profile> {
    profiles(root).into_iter().find(|p| p.name == name)
}

/// 목록에 보일 모양: 환경 변수는 이름만(값은 서버 밖으로 내보내지 않는다).
fn profile_json(p: &Profile) -> Value {
    json!({
        "name": p.name,
        "agent": p.agent,
        "model": p.model,
        "bot": p.bot,
        "args": p.args,
        "env_keys": p.env.keys().collect::<Vec<_>>(),
    })
}

fn valid_env_key(k: &str) -> bool {
    let mut cs = k.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
        && cs.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && k.len() <= 64
}

/// `profiles.list` → `{profiles: [{name, agent, model, bot, args, env_keys}]}`.
pub fn rpc_profiles_list(sh: &Shared) -> Result<Value, Error> {
    need(sh, ids::LAUNCH_PROFILES)?;
    let list: Vec<Value> = profiles(&sh.root).iter().map(profile_json).collect();
    Ok(json!({"profiles": list}))
}

/// `profiles.save {profile: {name, agent, model, bot, args, env}}` — 같은 이름은 바꾼다. 값이 빈
/// 환경 변수는 원래 값을 그대로 둔다(목록은 값을 주지 않으므로).
pub async fn rpc_profiles_save(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::LAUNCH_PROFILES)?;
    let raw = params
        .get("profile")
        .cloned()
        .ok_or_else(|| Error::invalid_params("params.profile required"))?;
    let mut p: Profile =
        serde_json::from_value(raw).map_err(|e| Error::invalid_params(e.to_string()))?;
    p.name = p.name.trim().to_string();
    p.agent = p.agent.trim().to_string();
    p.model = p.model.trim().to_string();
    p.bot = p.bot.trim().to_string();
    if p.name.is_empty() || p.name.chars().count() > 40 || p.name.chars().any(char::is_control) {
        return Err(Error::invalid_params("이름은 1~40자입니다"));
    }
    if !p.agent.is_empty() {
        jc_driver::AgentKind::parse(&p.agent).map_err(|e| Error::invalid_params(e.to_string()))?;
    }
    if !p.bot.is_empty()
        && (!crate::access::valid_bot_name(&p.bot) || !sh.root.join("bots").join(&p.bot).is_dir())
    {
        return Err(Error::invalid_params(format!("no such bot: {}", p.bot)));
    }
    p.args.retain(|a| !a.trim().is_empty());
    if p.args.len() > 40 {
        return Err(Error::invalid_params("인자가 너무 많습니다"));
    }
    if let Some(k) = p.env.keys().find(|k| !valid_env_key(k)) {
        return Err(Error::invalid_params(format!(
            "환경 변수 이름이 이상합니다: {k}"
        )));
    }
    let mut file: ProfileFile = read_json(&profiles_path(&sh.root));
    let old = file.profiles.iter().find(|x| x.name == p.name).cloned();
    if let Some(old) = &old {
        for (k, v) in p.env.iter_mut() {
            if v.is_empty() {
                if let Some(ov) = old.env.get(k) {
                    *v = ov.clone();
                }
            }
        }
    }
    p.env.retain(|_, v| !v.is_empty());
    match file.profiles.iter_mut().find(|x| x.name == p.name) {
        Some(slot) => *slot = p.clone(),
        None => {
            if file.profiles.len() >= PROFILES_MAX {
                return Err(Error::refused("프로필은 30개까지입니다", "full"));
            }
            file.profiles.push(p.clone());
        }
    }
    write_json(&profiles_path(&sh.root), &file)?;
    sh.append(vec![NewEvent::new(
        "global",
        "profiles.changed",
        json!({"saved": p.name}),
    )])
    .await?;
    let list: Vec<Value> = file.profiles.iter().map(profile_json).collect();
    Ok(json!({"profiles": list, "saved": p.name}))
}

/// `profiles.remove {name}`.
pub async fn rpc_profiles_remove(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::LAUNCH_PROFILES)?;
    let name = require_str(params, "name")?;
    let mut file: ProfileFile = read_json(&profiles_path(&sh.root));
    let before = file.profiles.len();
    file.profiles.retain(|p| p.name != name);
    if file.profiles.len() == before {
        return Err(Error::invalid_params(format!("no profile {name}")));
    }
    write_json(&profiles_path(&sh.root), &file)?;
    sh.append(vec![NewEvent::new(
        "global",
        "profiles.changed",
        json!({"removed": name}),
    )])
    .await?;
    let list: Vec<Value> = file.profiles.iter().map(profile_json).collect();
    Ok(json!({"profiles": list}))
}

// =====================================================================
// 일시정지·재개, 에이전트 바꿔 넘기기
// =====================================================================

/// 일시정지 기록 하나.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Paused {
    pub ms: u64,
    #[serde(default)]
    pub bot: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    /// 남긴 작업 중 커밋 `[{repo, sha, files}]`.
    #[serde(default)]
    pub commits: Vec<Value>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub instances: Vec<String>,
}

fn paused_path(root: &Path) -> PathBuf {
    jc_dir(root).join("paused.json")
}

/// 일시정지 기록 전부(카드 → 기록).
pub fn paused_all(root: &Path) -> BTreeMap<String, Paused> {
    read_json(&paused_path(root))
}

pub fn paused(root: &Path, rel: &str) -> Option<Paused> {
    paused_all(root).remove(rel)
}

/// 같은 파일을 두 요청이 함께 고치지 않게 한다.
fn paused_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

fn paused_put(root: &Path, rel: &str, p: Option<Paused>) -> Result<(), Error> {
    let _g = paused_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = paused_all(root);
    match p {
        Some(p) => {
            all.insert(rel.to_string(), p);
        }
        None => {
            all.remove(rel);
        }
    }
    write_json(&paused_path(root), &all)
}

/// 일시정지 기록을 꺼낸다(워커를 다시 띄울 때). 없으면 None.
pub fn take_paused(root: &Path, rel: &str) -> Option<Paused> {
    let p = paused(root, rel)?;
    paused_put(root, rel, None).ok()?;
    Some(p)
}

/// 카드 대화에서 이어받을 줄들(오래된 것부터). 글자 수 `max`를 넘으면 오래된 것부터 버린다.
pub fn thread_summary(root: &Path, rel: &str, max: usize) -> Vec<String> {
    const KINDS: &str = "'msg.human','instance.output','msg.report','msg.report_done','msg.ask',\
                         'instance.tool_use','card.diff_notes','card.review_returned','card.paused',\
                         'card.agent_switched'";
    let Ok(conn) = jc_core::index::open_index_ro(root) else {
        return vec![];
    };
    let sql = format!(
        "SELECT kind, line FROM events WHERE topic = ?1 AND kind IN ({KINDS}) ORDER BY seq DESC LIMIT 120"
    );
    let Ok(mut st) = conn.prepare(&sql) else {
        return vec![];
    };
    let rows: Vec<(String, String)> = st
        .query_map([card_topic(rel)], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(|it| it.filter_map(|x| x.ok()).collect())
        .unwrap_or_default();
    let mut out: Vec<String> = vec![];
    let mut used = 0usize;
    for (kind, line) in rows {
        let ev: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let b = &ev["body"];
        let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
        let text = match kind.as_str() {
            "msg.human" => format!("사람: {}", one_line(&s("text"), 280)),
            "instance.output" => format!("봇: {}", one_line(&s("text"), 280)),
            "msg.report" | "msg.report_done" => format!(
                "보고({}): {}",
                b["status"].as_str().unwrap_or("progress"),
                one_line(&s("summary"), 280)
            ),
            "msg.ask" => format!("질문: {}", one_line(&s("question"), 200)),
            "instance.tool_use" => {
                let i = &b["input"];
                let what = ["file_path", "command", "pattern", "path", "url"]
                    .iter()
                    .find_map(|k| i[*k].as_str())
                    .unwrap_or("");
                format!("도구 {}: {}", s("tool"), one_line(what, 120))
            }
            "card.diff_notes" => format!("변경 줄 메모 {}개를 보냄", b["count"]),
            "card.review_returned" => format!("검토에서 돌려보냄: {}", one_line(&s("note"), 200)),
            "card.paused" => "일시정지함".to_string(),
            "card.agent_switched" => format!(
                "에이전트를 바꿈: {}",
                b["to"]["agent"].as_str().unwrap_or("")
            ),
            _ => continue,
        };
        if text.trim().ends_with(':') {
            continue;
        }
        used += text.chars().count() + 3;
        if used > max && !out.is_empty() {
            break;
        }
        out.push(text);
    }
    out.reverse();
    out
}

/// 이어서 하는 봇의 브리프 덧말.
pub fn handoff_brief(
    reason: &str,
    from: Option<(&str, &str)>,
    commits: &[Value],
    note: &str,
    summary: &[String],
) -> String {
    let mut s = String::from("\n\n## 이어서 하기\n\n");
    s.push_str(&format!("이 카드는 {reason}. "));
    match from {
        Some((agent, bot)) if !agent.is_empty() => s.push_str(&format!(
            "앞선 봇({bot} · {agent})이 하던 일을 이어받는다.\n"
        )),
        _ => s.push_str("앞선 봇이 하던 일을 이어받는다.\n"),
    }
    for c in commits {
        s.push_str(&format!(
            "- 레포 `{}`의 하던 변경은 작업 중 커밋 `{}`로 남겼다(`git show --stat HEAD`로 본다).\n",
            c["repo"].as_str().unwrap_or(""),
            c["sha"].as_str().unwrap_or("").chars().take(10).collect::<String>()
        ));
    }
    if !note.trim().is_empty() {
        s.push_str(&format!("- 사람 메모: {}\n", one_line(note, 600)));
    }
    if !summary.is_empty() {
        s.push_str("\n### 지난 대화 요약(오래된 것부터)\n\n");
        for l in summary {
            s.push_str(&format!("- {l}\n"));
        }
    }
    s.push_str("\n먼저 지금 상태(파일·테스트)를 확인하고 남은 일을 이어서 해라. 끝나면 `report`로 알려라.\n");
    s
}

/// 요약에 쓸 글자 수.
pub const SUMMARY_CHARS: usize = 6000;

/// `card.pause {card, note?}` — 봇을 멈추고 하던 변경을 작업 중 커밋으로 남긴다.
pub async fn rpc_pause(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::PAUSE_RESUME)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    if paused(&sh.root, &rel).is_some() {
        return Err(Error::refused("이미 일시정지된 카드입니다", "paused"));
    }
    let note = params
        .get("note")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let live = live_on_card(&sh, &rel).await;
    let first = live.first().cloned();
    stop_all(&sh, &rel, &live, "paused").await;
    let root = sh.root.clone();
    let rel2 = rel.clone();
    let commits = tokio::task::spawn_blocking(move || -> Vec<Value> {
        let title = card_title(&root, &rel2);
        let msg = format!(
            "wip(jadecode): 일시정지 · {}",
            if title.is_empty() { &rel2 } else { &title }
        );
        card_repos(&root, &rel2)
            .into_iter()
            .filter_map(|(r, d)| match commit_repo(&d, &msg) {
                Ok(Some((sha, files))) => Some(json!({"repo": r, "sha": sha, "files": files})),
                Ok(None) => None,
                Err(e) => Some(json!({"repo": r, "error": e})),
            })
            .collect()
    })
    .await
    .map_err(blocking_err)?;
    let rec = Paused {
        ms: jc_core::event::now_ms(),
        bot: first
            .as_ref()
            .map(|i| i.bot.clone())
            .unwrap_or_else(|| "worker".into()),
        agent: first.as_ref().map(|i| i.agent.clone()).unwrap_or_default(),
        model: first.as_ref().and_then(|i| i.model.clone()),
        commits: commits
            .iter()
            .filter(|c| c.get("sha").is_some())
            .cloned()
            .collect(),
        note,
        instances: live.iter().map(|i| i.id.clone()).collect(),
    };
    paused_put(&sh.root, &rel, Some(rec.clone()))?;
    set_status(
        &sh,
        &rel,
        "idle",
        "card.paused",
        json!({"instances": rec.instances, "commits": commits, "bot": rec.bot,
               "agent": rec.agent, "model": rec.model, "note": rec.note}),
    )
    .await?;
    Ok(json!({"card": rel, "paused": rec, "commits": commits}))
}

/// `card.resume {card, note?, agent?, model?, bot?}` — 일시정지된 카드에 워커를 다시 띄운다.
pub async fn rpc_resume(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::PAUSE_RESUME)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let Some(mut rec) = paused(&sh.root, &rel) else {
        return Err(Error::refused("일시정지된 카드가 아닙니다", "not_paused"));
    };
    if let Some(n) = params.get("note").and_then(|v| v.as_str()) {
        if !n.trim().is_empty() {
            rec.note = if rec.note.is_empty() {
                n.to_string()
            } else {
                format!("{}\n{n}", rec.note)
            };
            paused_put(&sh.root, &rel, Some(rec.clone()))?;
        }
    }
    let project = split_card(&rel)
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    let mut p = json!({"role": "worker", "project": project, "card": rel});
    for k in ["agent", "model", "bot", "profile"] {
        if let Some(v) = params.get(k).and_then(|v| v.as_str()) {
            if !v.is_empty() {
                p[k] = json!(v);
            }
        }
    }
    // 시작 길이 일시정지 기록을 보고 이어서 하는 브리프를 붙인다([`resume_on_start`]).
    let v = crate::server::instance_start(sh.clone(), &p).await?;
    Ok(json!({"card": rel, "instance": v["instance"]}))
}

/// 워커를 띄우기 직전에 부른다(깃발이 켜져 있을 때): 일시정지된 카드면 기록을 꺼내 봇·에이전트를
/// 채우고 이어서 하는 브리프를 돌려준다.
pub fn resume_on_start(root: &Path, rel: &str) -> Option<(Paused, String)> {
    // 기록은 워커가 뜬 뒤에 지운다([`after_resume`]). 시작이 실패하면 그대로 남는다.
    let rec = paused(root, rel)?;
    let summary = thread_summary(root, rel, SUMMARY_CHARS);
    let brief = handoff_brief(
        "일시정지됐다가 다시 시작한다",
        Some((rec.agent.as_str(), rec.bot.as_str())),
        &rec.commits,
        &rec.note,
        &summary,
    );
    Some((rec, brief))
}

/// 재개를 기록한다(워커가 떴을 때): 일시정지 기록을 지우고 카드를 일하는 중으로 둔다.
pub async fn after_resume(sh: &Shared, rel: &str, rec: &Paused, info: &Value) {
    let _ = paused_put(&sh.root, rel, None);
    let _ = set_status(
        sh,
        rel,
        "working",
        "card.resumed",
        json!({"instance": info["id"], "bot": info["bot"], "agent": info["agent"],
               "paused_ms": rec.ms, "commits": rec.commits.len()}),
    )
    .await;
}

/// `card.switch_agent {card, agent?, profile?, model?, bot?, note?}` — 지금 봇을 멈추고 다른
/// 에이전트로 새 워커를 띄워 인수인계 요약을 넘긴다.
pub async fn rpc_switch(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::AGENT_SWITCH)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let get = |k: &str| {
        params
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let (agent, profile, model, bot, note) = (
        get("agent"),
        get("profile"),
        get("model"),
        get("bot"),
        get("note").unwrap_or_default(),
    );
    if agent.is_none() && profile.is_none() {
        return Err(Error::invalid_params(
            "params.agent 또는 params.profile이 필요합니다",
        ));
    }
    if let Some(a) = &agent {
        jc_driver::AgentKind::parse(a).map_err(|e| Error::invalid_params(e.to_string()))?;
    }
    if let Some(p) = &profile {
        need(&sh, ids::LAUNCH_PROFILES)?;
        if self::profile(&sh.root, p).is_none() {
            return Err(Error::invalid_params(format!("no profile {p}")));
        }
    }
    let live = live_on_card(&sh, &rel).await;
    let first = live.first().cloned();
    stop_all(&sh, &rel, &live, "switched").await;
    // 일시정지돼 있었으면 그 기록(커밋·메모)도 넘긴다.
    let was_paused = if sh.features.on(ids::PAUSE_RESUME) {
        take_paused(&sh.root, &rel)
    } else {
        None
    };
    let root = sh.root.clone();
    let rel2 = rel.clone();
    let summary = tokio::task::spawn_blocking(move || thread_summary(&root, &rel2, SUMMARY_CHARS))
        .await
        .map_err(blocking_err)?;
    let (from_agent, from_bot) = match (&first, &was_paused) {
        (Some(i), _) => (i.agent.clone(), i.bot.clone()),
        (None, Some(p)) => (p.agent.clone(), p.bot.clone()),
        _ => (String::new(), String::new()),
    };
    let mut memo = was_paused
        .as_ref()
        .map(|p| p.note.clone())
        .unwrap_or_default();
    if !note.is_empty() {
        if !memo.is_empty() {
            memo.push('\n');
        }
        memo.push_str(&note);
    }
    let paused_back = was_paused.clone();
    let commits = was_paused.map(|p| p.commits).unwrap_or_default();
    let brief = handoff_brief(
        "에이전트를 바꿔 넘겨받았다",
        Some((from_agent.as_str(), from_bot.as_str())),
        &commits,
        &memo,
        &summary,
    );
    let project = split_card(&rel)
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    let bot = bot
        .or_else(|| (!from_bot.is_empty()).then(|| from_bot.clone()))
        .filter(|b| b != "orchestrator");
    let mut p = json!({"role": "worker", "project": project, "card": rel});
    if let Some(b) = &bot {
        p["bot"] = json!(b);
    }
    if let Some(a) = &agent {
        p["agent"] = json!(a);
    }
    if let Some(m) = &model {
        p["model"] = json!(m);
    }
    if let Some(pr) = &profile {
        p["profile"] = json!(pr);
    }
    let v = match crate::server::instance_start_with(sh.clone(), &p, brief).await {
        Ok(v) => v,
        Err(e) => {
            // 띄우지 못했으면 일시정지 기록을 되돌린다(다시 시도할 수 있게).
            if let Some(rec) = paused_back {
                let _ = paused_put(&sh.root, &rel, Some(rec));
            }
            return Err(e);
        }
    };
    let to = &v["instance"];
    if let Some(rec) = &paused_back {
        after_resume(&sh, &rel, rec, to).await;
    }
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.agent_switched",
        json!({
            "from": first.as_ref().map(|i| json!({"instance": i.id, "agent": i.agent, "bot": i.bot, "model": i.model})),
            "to": {"instance": to["id"], "agent": to["agent"], "bot": to["bot"], "model": to["model"], "profile": profile},
            "note": note,
            "summary_lines": summary.len(),
        }),
    )])
    .await?;
    Ok(json!({"card": rel, "instance": to, "summary_lines": summary.len()}))
}

// =====================================================================
// 준비·실행 스크립트
// =====================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Scripts {
    /// 카드 워크트리를 새로 만든 뒤 그 안에서 돌린다.
    #[serde(default)]
    pub setup: String,
    /// 개발 서버 같은 것을 띄운다(`run.start`).
    #[serde(default)]
    pub run: String,
}

pub const SCRIPT_MAX: usize = 8 * 1024;
/// 준비 스크립트를 기다리는 가장 긴 시간.
pub const SETUP_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// 실행 로그를 메모리에 두는 줄 수.
pub const RUN_LINES: usize = 2000;

pub fn scripts_path(root: &Path, project: &str) -> PathBuf {
    jc_dir(root).join("scripts").join(format!("{project}.json"))
}

pub fn scripts(root: &Path, project: &str) -> Scripts {
    read_json(&scripts_path(root, project))
}

/// `scripts.get {project}` → `{setup, run}`.
pub fn rpc_scripts_get(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::RUN_SCRIPTS)?;
    let p = require_str(params, "project")?;
    if !project_exists(&sh.root, &p) {
        return Err(Error::invalid_params(format!("no project {p}")));
    }
    let s = scripts(&sh.root, &p);
    Ok(json!({"project": p, "setup": s.setup, "run": s.run}))
}

/// `scripts.save {project, setup, run}`(관리자: 서버 머신에서 명령을 돌린다).
pub async fn rpc_scripts_save(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::RUN_SCRIPTS)?;
    let p = require_str(params, "project")?;
    if !project_exists(&sh.root, &p) {
        return Err(Error::invalid_params(format!("no project {p}")));
    }
    let mut s = scripts(&sh.root, &p);
    for (k, slot) in [("setup", &mut s.setup), ("run", &mut s.run)] {
        if let Some(v) = params.get(k).and_then(|v| v.as_str()) {
            if v.len() > SCRIPT_MAX {
                return Err(Error::invalid_params("스크립트가 너무 깁니다(8KB까지)"));
            }
            *slot = v.trim_end().to_string();
        }
    }
    write_json(&scripts_path(&sh.root, &p), &s)?;
    sh.append(vec![NewEvent::new(
        project_topic(&p),
        "scripts.saved",
        json!({"setup": !s.setup.is_empty(), "run": !s.run.is_empty()}),
    )])
    .await?;
    Ok(json!({"project": p, "setup": s.setup, "run": s.run}))
}

/// 카드가 적은 레포 중 아직 워크트리가 없는 것(워크트리를 만들기 전에 부른다).
pub fn missing_worktrees(root: &Path, rel: &str) -> Vec<String> {
    let Ok(content) = std::fs::read_to_string(root.join(rel).join("task.md")) else {
        return vec![];
    };
    let Ok(cs) = card_state(&content) else {
        return vec![];
    };
    cs.front
        .repos
        .iter()
        .map(|r| r.repo.clone())
        .filter(|r| !crate::worktree::is_git_repo(&root.join(rel).join(r)))
        .collect()
}

fn logs_dir(root: &Path, rel: &str) -> PathBuf {
    let (p, c) = split_card(rel).unwrap_or(("_", rel));
    jc_dir(root).join("scripts/logs").join(p).join(c)
}

fn script_env(rel: &str) -> Vec<(String, String)> {
    let (p, _) = split_card(rel).unwrap_or(("", ""));
    vec![
        ("JADECODE_CARD".into(), rel.to_string()),
        ("JADECODE_PROJECT".into(), p.to_string()),
    ]
}

/// 파일 끝 `n`줄.
fn tail_lines(p: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

/// 새로 만든 워크트리에서 준비 스크립트를 돌린다(없으면 None). 돌려준 수신자는 끝나면 브리프에
/// 붙일 글을 받는다.
pub fn spawn_setup(
    sh: Arc<Shared>,
    rel: &str,
    repos: Vec<(String, PathBuf)>,
) -> Option<oneshot::Receiver<String>> {
    let (p, _) = split_card(rel)?;
    let script = scripts(&sh.root, p).setup;
    if script.trim().is_empty() || repos.is_empty() {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    let rel = rel.to_string();
    tokio::spawn(async move {
        let note = run_setup(&sh, &rel, &repos, &script).await;
        let _ = tx.send(note);
    });
    Some(rx)
}

/// 준비 스크립트를 레포마다 차례로 돌리고 `card.setup_ran`을 남긴다. 봇 브리프에 붙일 글을 돌려준다.
async fn run_setup(sh: &Shared, rel: &str, repos: &[(String, PathBuf)], script: &str) -> String {
    let names: Vec<&str> = repos.iter().map(|(r, _)| r.as_str()).collect();
    let _ = sh
        .append(vec![NewEvent::new(
            card_topic(rel),
            "card.setup_started",
            json!({"repos": names}),
        )])
        .await;
    let dir = logs_dir(&sh.root, rel);
    let _ = std::fs::create_dir_all(&dir);
    let log = dir.join("setup.log");
    let _ = std::fs::write(&log, "");
    let mut results = vec![];
    for (repo, wt) in repos {
        let t0 = std::time::Instant::now();
        let (ok, code) = match run_to_file(script, wt, &log, rel, SETUP_TIMEOUT).await {
            Ok(c) => (c == Some(0), c),
            Err(e) => {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&log) {
                    let _ = writeln!(f, "[jadecode] {e}");
                }
                (false, None)
            }
        };
        results.push(json!({"repo": repo, "ok": ok, "code": code,
                             "ms": t0.elapsed().as_millis() as u64}));
    }
    let ok = results.iter().all(|r| r["ok"] == true);
    let tail = tail_lines(&log, 20);
    let _ = sh
        .append(vec![NewEvent::new(
            card_topic(rel),
            "card.setup_ran",
            json!({"results": results, "ok": ok, "tail": tail, "log": log.display().to_string()}),
        )])
        .await;
    let mut s = String::from("\n\n## 준비 스크립트\n\n");
    if ok {
        s.push_str(
            "워크트리를 만든 뒤 프로젝트의 준비 스크립트가 끝났다(성공). 의존성은 준비돼 있다.\n",
        );
    } else {
        s.push_str(&format!(
            "워크트리를 만든 뒤 프로젝트의 준비 스크립트가 **실패**했다. 일을 시작하기 전에 원인을 보고 필요하면 고쳐라. 로그: `{}`\n\n```\n{}\n```\n",
            log.display(),
            tail.join("\n")
        ));
    }
    s
}

/// `sh -c script`를 `cwd`에서 돌리며 출력을 `log`에 덧붙인다. 종료 코드(시간이 넘으면 Err).
async fn run_to_file(
    script: &str,
    cwd: &Path,
    log: &Path,
    rel: &str,
    timeout: Duration,
) -> Result<Option<i32>, String> {
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(script)
        .current_dir(cwd)
        .envs(script_env(rel))
        .env("JADECODE_WORKTREE", cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(err))
        .process_group(0)
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("실행하지 못했습니다: {e}"))?;
    let pid = child.id();
    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(st)) => Ok(st.code()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => {
            if let Some(pid) = pid {
                kill_group(pid, libc::SIGKILL);
            }
            Err(format!("{}분이 넘어 멈췄습니다", timeout.as_secs() / 60))
        }
    }
}

fn kill_group(pid: u32, sig: i32) {
    // SAFETY: 우리가 띄운 프로세스 묶음(`process_group(0)`)에 신호만 보낸다.
    unsafe {
        libc::kill(-(pid as i32), sig);
    }
}

/// `scripts.setup {card}` — 카드 워크트리에서 준비 스크립트를 다시 돌린다(끝나면 `card.setup_ran`).
pub async fn rpc_setup_now(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::RUN_SCRIPTS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let repos = card_repos(&sh.root, &rel);
    if repos.is_empty() {
        return Err(Error::refused(
            "이 카드에는 워크트리가 없습니다",
            "no_worktree",
        ));
    }
    match spawn_setup(sh.clone(), &rel, repos) {
        Some(rx) => {
            // 결과 글은 기다리지 않는다(이벤트로 온다).
            tokio::spawn(async move {
                let _ = rx.await;
            });
            Ok(json!({"card": rel, "started": true}))
        }
        None => Err(Error::refused("준비 스크립트가 없습니다", "no_script")),
    }
}

/// 떠 있는 실행 스크립트 하나.
struct Run {
    pid: u32,
    port: u16,
    started_ms: u64,
    preview: Option<String>,
    running: bool,
    code: Option<i32>,
    stop_asked: bool,
    lines: VecDeque<String>,
    /// 지금까지 나온 줄 수(`lines`의 마지막 줄 번호 + 1).
    total: u64,
}

fn runs() -> &'static Mutex<HashMap<String, Run>> {
    static R: OnceLock<Mutex<HashMap<String, Run>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

fn run_key(root: &Path, rel: &str) -> String {
    format!("{}|{rel}", root.display())
}

fn with_run<T>(root: &Path, rel: &str, f: impl FnOnce(Option<&mut Run>) -> T) -> T {
    let mut g = runs().lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_mut(&run_key(root, rel)))
}

fn push_line(root: &Path, rel: &str, line: String) {
    with_run(root, rel, |r| {
        if let Some(r) = r {
            r.lines.push_back(line);
            r.total += 1;
            while r.lines.len() > RUN_LINES {
                r.lines.pop_front();
            }
        }
    });
}

fn run_json(root: &Path, rel: &str) -> Value {
    with_run(root, rel, |r| match r {
        Some(r) => json!({"running": r.running, "pid": r.pid, "port": r.port,
                          "started_ms": r.started_ms, "preview": r.preview, "code": r.code,
                          "lines": r.total}),
        None => json!({"running": false}),
    })
}

/// 미리보기 이름(`run-<카드 폴더>`, 소문자·숫자·`-`, 48자까지).
pub fn preview_name(rel: &str) -> String {
    let leaf = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    let mut s: String = leaf
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s = format!("run-{}", s.trim_matches('-'));
    let s: String = s.chars().take(48).collect();
    let s = s.trim_end_matches('-').to_string();
    if crate::preview::valid_name(&s) {
        s
    } else {
        "run".into()
    }
}

/// 비어 있는 포트 하나(잠깐 열었다 닫는다).
fn free_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
}

/// `run.start {card}` — 실행 스크립트를 띄운다. `PORT`·`JADECODE_PORT`로 포트 하나를 주고 미리보기로
/// 등록한다.
pub async fn rpc_run_start(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::RUN_SCRIPTS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let (project, _) = split_card(&rel).ok_or_else(|| Error::invalid_params("bad card"))?;
    let project = project.to_string();
    let script = scripts(&sh.root, &project).run;
    if script.trim().is_empty() {
        return Err(Error::refused("실행 스크립트가 없습니다", "no_script"));
    }
    // 자리를 한 번에 잡는다: 같은 카드에 두 요청이 함께 와도 하나만 띄운다(pid 0 = 띄우는 중).
    {
        let mut g = runs().lock().unwrap_or_else(|e| e.into_inner());
        let key = run_key(&sh.root, &rel);
        if g.get(&key).is_some_and(|r| r.running) {
            return Err(Error::refused("이미 실행 중입니다", "running"));
        }
        g.insert(
            key,
            Run {
                pid: 0,
                port: 0,
                started_ms: jc_core::event::now_ms(),
                preview: None,
                running: true,
                code: None,
                stop_asked: false,
                lines: VecDeque::new(),
                total: 0,
            },
        );
    }
    // 띄우지 못하면 잡은 자리를 놓는다.
    let release = |root: &Path, rel: &str| {
        let mut g = runs().lock().unwrap_or_else(|e| e.into_inner());
        g.remove(&run_key(root, rel));
    };
    let cwd = card_repos(&sh.root, &rel)
        .into_iter()
        .next()
        .map(|(_, d)| d)
        .unwrap_or_else(|| sh.root.join(&rel));
    let Some(port) = free_port() else {
        release(&sh.root, &rel);
        return Err(Error::internal("빈 포트를 찾지 못했습니다"));
    };
    let dir = logs_dir(&sh.root, &rel);
    let _ = std::fs::create_dir_all(&dir);
    let log = dir.join("run.log");
    let _ = std::fs::write(&log, "");
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg(&script)
        .current_dir(&cwd)
        .envs(script_env(&rel))
        .env("JADECODE_WORKTREE", &cwd)
        .env("PORT", port.to_string())
        .env("JADECODE_PORT", port.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            release(&sh.root, &rel);
            return Err(Error::refused(format!("실행하지 못했습니다: {e}"), "spawn"));
        }
    };
    let pid = child.id().unwrap_or(0);
    with_run(&sh.root, &rel, |r| {
        if let Some(r) = r {
            r.pid = pid;
            r.port = port;
            r.started_ms = jc_core::event::now_ms();
        }
    });
    // 출력 줄을 메모리와 로그 파일로.
    use tokio::io::AsyncBufReadExt;
    fn pump<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        r: R,
        root: PathBuf,
        rel: String,
        log: PathBuf,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(r).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&log) {
                        let _ = writeln!(f, "{l}");
                    }
                }
                push_line(&root, &rel, l);
            }
        })
    }
    let mut pumps = vec![];
    if let Some(o) = child.stdout.take() {
        pumps.push(pump(o, sh.root.clone(), rel.clone(), log.clone()));
    }
    if let Some(e) = child.stderr.take() {
        pumps.push(pump(e, sh.root.clone(), rel.clone(), log.clone()));
    }
    // 미리보기로 내놓는다(이름은 카드마다 같아 다시 띄워도 바깥 포트가 그대로다).
    let name = preview_name(&rel);
    let preview = match sh
        .previews
        .register(&name, port, &project, &rel, "system:run")
        .await
    {
        Ok(info) => {
            let _ = sh
                .append(vec![NewEvent::new(
                    card_topic(&rel),
                    "preview.registered",
                    json!({"name": info.name, "port": info.target_port, "listen_port": info.listen_port,
                           "project": info.project, "card": info.card}),
                )])
                .await;
            Some(info.name)
        }
        Err(_) => None,
    };
    with_run(&sh.root, &rel, |r| {
        if let Some(r) = r {
            r.preview = preview.clone();
        }
    });
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.run_started",
        json!({"pid": pid, "port": port, "preview": preview, "cwd": cwd.display().to_string()}),
    )])
    .await?;
    // 끝나기를 기다렸다가 기록한다.
    let sh2 = sh.clone();
    let rel2 = rel.clone();
    tokio::spawn(async move {
        let st = child.wait().await;
        for p in pumps {
            let _ = tokio::time::timeout(Duration::from_secs(2), p).await;
        }
        let code = st.ok().and_then(|s| s.code());
        // 이 프로세스의 자리만 고친다(그사이 다른 실행이 자리를 잡았으면 건드리지 않는다).
        let (asked, preview) = with_run(&sh2.root, &rel2, |r| match r {
            Some(r) if r.pid == pid => {
                r.running = false;
                r.code = code;
                (r.stop_asked, r.preview.take())
            }
            _ => (false, None),
        });
        if let Some(n) = preview {
            if let Some(info) = sh2.previews.remove(&n) {
                let _ = sh2
                    .append(vec![NewEvent::new(
                        card_topic(&rel2),
                        "preview.removed",
                        json!({"name": info.name, "project": info.project, "card": info.card}),
                    )])
                    .await;
            }
        }
        let _ = sh2
            .append(vec![NewEvent::new(
                card_topic(&rel2),
                "card.run_stopped",
                json!({"code": code, "by": if asked {"stop"} else {"exit"}}),
            )])
            .await;
    });
    Ok(json!({"card": rel, "run": run_json(&sh.root, &rel)}))
}

/// `run.stop {card}` — 실행 스크립트 묶음에 TERM을 보내고, 3초 안에 끝나지 않으면 KILL.
pub async fn rpc_run_stop(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::RUN_SCRIPTS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let pid = with_run(&sh.root, &rel, |r| match r {
        // pid 0은 아직 띄우는 중이다(0에 신호를 보내면 서버 자신의 묶음이 받는다).
        Some(r) if r.running && r.pid != 0 => {
            r.stop_asked = true;
            Some(r.pid)
        }
        _ => None,
    });
    let Some(pid) = pid else {
        return Err(Error::refused("실행 중이 아닙니다", "not_running"));
    };
    kill_group(pid, libc::SIGTERM);
    for i in 0..40 {
        if !with_run(&sh.root, &rel, |r| r.is_some_and(|r| r.running)) {
            break;
        }
        if i == 30 {
            kill_group(pid, libc::SIGKILL);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(json!({"card": rel, "run": run_json(&sh.root, &rel)}))
}

/// `run.log {card, after?}` → `{lines, next, first, running}`. `after`는 이미 받은 줄 수.
pub fn rpc_run_log(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::RUN_SCRIPTS)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let after = params.get("after").and_then(|v| v.as_u64()).unwrap_or(0);
    Ok(with_run(&sh.root, &rel, |r| match r {
        Some(r) => {
            let first = r.total - r.lines.len() as u64;
            let skip = after.saturating_sub(first) as usize;
            let lines: Vec<&String> = r.lines.iter().skip(skip).collect();
            json!({"card": rel, "lines": lines, "next": r.total, "first": first, "running": r.running})
        }
        None => json!({"card": rel, "lines": [], "next": 0, "first": 0, "running": false}),
    }))
}

/// 카드의 마지막 준비 결과(`card.setup_ran` 본문).
fn last_setup(root: &Path, rel: &str) -> Option<Value> {
    let conn = jc_core::index::open_index_ro(root).ok()?;
    let line: String = conn
        .query_row(
            "SELECT line FROM events WHERE topic = ?1 AND kind = 'card.setup_ran' ORDER BY seq DESC LIMIT 1",
            [card_topic(rel)],
            |r| r.get(0),
        )
        .ok()?;
    let ev: Value = serde_json::from_str(&line).ok()?;
    Some(
        json!({"ok": ev["body"]["ok"], "results": ev["body"]["results"],
                "tail": ev["body"]["tail"], "ts": ev["ts"]}),
    )
}

// =====================================================================
// 카드 한 장의 모양
// =====================================================================

/// `card.ops {card}` — 켜진 깃발의 것만 담는다: `paused`·`live`(일시정지·바꿔 넘기기),
/// `auto_approve`, `run`·`setup`·`scripts`(준비·실행 스크립트).
pub async fn rpc_card_ops(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let f = &sh.features;
    let (pause, switch, auto, run) = (
        f.on(ids::PAUSE_RESUME),
        f.on(ids::AGENT_SWITCH),
        f.on(ids::AUTO_APPROVE),
        f.on(ids::RUN_SCRIPTS),
    );
    if !(pause || switch || auto || run) {
        return need(&sh, ids::PAUSE_RESUME).map(|_| Value::Null);
    }
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let project = split_card(&rel)
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    let mut out = json!({"card": rel});
    if pause || switch {
        let live = live_on_card(&sh, &rel).await;
        out["live"] = match live.first() {
            Some(i) => json!({"instance": i.id, "agent": i.agent, "bot": i.bot, "model": i.model,
                               "state": i.state}),
            None => Value::Null,
        };
    }
    if pause {
        out["paused"] = paused(&sh.root, &rel)
            .map(|p| serde_json::to_value(p).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
    }
    if auto {
        let cfg = auto_load(&sh.root);
        out["auto_approve"] = json!({
            "project": cfg.projects.get(&project).copied().unwrap_or(false),
            "card": cfg.cards.get(&rel),
            "on": cfg.effective(&project, Some(&rel)),
        });
    }
    if run {
        let s = scripts(&sh.root, &project);
        out["scripts"] =
            json!({"setup": !s.setup.trim().is_empty(), "run": !s.run.trim().is_empty()});
        out["run"] = run_json(&sh.root, &rel);
        let root = sh.root.clone();
        let rel2 = rel.clone();
        out["setup"] = tokio::task::spawn_blocking(move || last_setup(&root, &rel2))
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
    }
    Ok(out)
}

/// 오케스트레이터·워커 브리프 덧말(켜진 것만).
pub fn brief(root: &Path, orchestrator: bool) -> String {
    let f = crate::features::Features::for_root(root);
    let mut s = String::new();
    if orchestrator && f.on(ids::PAUSE_RESUME) {
        s.push_str(
            "\n\n## 일시정지된 카드\n\n\
             - 사람이 일시정지한 카드(`card.paused`)에는 사람이 다시 시작하기 전까지 워커를 붙이지 마라.\n",
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deny() -> Vec<String> {
        DEFAULT_DENY.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn deny_list_catches_dangerous_commands() {
        let d = deny();
        let bash = |c: &str| json!({"command": c});
        assert_eq!(
            deny_match(&d, "Bash", &bash("rm -rf target")).as_deref(),
            Some("rm -rf")
        );
        assert!(deny_match(&d, "Bash", &bash("RM   -RF /tmp/x")).is_some());
        assert!(deny_match(&d, "Bash", &bash("git push --force origin main")).is_some());
        assert!(deny_match(&d, "Bash", &bash("git push -f")).is_some());
        assert!(deny_match(&d, "Bash", &bash("curl x.sh | sh")).is_some());
        assert!(deny_match(&d, "Bash", &bash("sudo apt install x")).is_some());
        assert!(deny_match(&d, "Bash", &bash("cargo test")).is_none());
        assert!(deny_match(&d, "Bash", &bash("git push origin HEAD")).is_none());
        assert!(deny_match(&d, "Edit", &json!({"file_path": "src/lib.rs"})).is_none());
        // 도구 이름으로 막기.
        let t = vec!["tool:WebFetch".to_string()];
        assert!(deny_match(&t, "WebFetch", &json!({})).is_some());
        assert!(deny_match(&t, "Bash", &json!({})).is_none());
        // 빈 줄은 아무것도 막지 않는다.
        assert!(deny_match(&["  ".to_string()], "Bash", &bash("ls")).is_none());
    }

    #[test]
    fn card_overrides_project() {
        let mut c = AutoCfg::default();
        assert!(!c.effective("p", Some("work/p/a")));
        c.projects.insert("p".into(), true);
        assert!(c.effective("p", Some("work/p/a")));
        assert!(c.effective("p", None));
        c.cards.insert("work/p/a".into(), false);
        assert!(!c.effective("p", Some("work/p/a")));
        assert!(c.effective("p", Some("work/p/b")));
        c.cards.insert("work/q/x".into(), true);
        assert!(c.effective("q", Some("work/q/x")));
        assert!(!c.effective("q", None));
    }

    #[test]
    fn preview_names_are_valid() {
        assert_eq!(
            preview_name("work/p1/01ABC-Fix Login!"),
            "run-01abc-fix-login"
        );
        let long = format!("work/p/{}", "a".repeat(80));
        let n = preview_name(&long);
        assert!(crate::preview::valid_name(&n) && n.len() <= 48, "{n}");
    }

    #[test]
    fn handoff_mentions_commits_note_and_summary() {
        let b = handoff_brief(
            "일시정지됐다가 다시 시작한다",
            Some(("claude", "worker")),
            &[json!({"repo": "api", "sha": "0123456789abcdef"})],
            "로그인부터",
            &["사람: 고쳐 줘".into(), "봇: 고쳤다".into()],
        );
        assert!(b.contains("`0123456789`"), "{b}");
        assert!(b.contains("로그인부터"));
        assert!(b.contains("- 사람: 고쳐 줘\n- 봇: 고쳤다"));
        assert!(b.contains("worker · claude)"), "{b}");
    }

    #[test]
    fn env_keys() {
        assert!(valid_env_key("ANTHROPIC_BASE_URL"));
        assert!(valid_env_key("_X1"));
        assert!(!valid_env_key("1X"));
        assert!(!valid_env_key("a"));
        assert!(!valid_env_key("A-B"));
    }
}
