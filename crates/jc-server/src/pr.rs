//! 카드 PR(기준 C6): 카드 워크트리의 브랜치를 올리고 `gh`로 PR을 열고 상태를 확인한다.
//!
//! - `card.pr_open`: 이미 열린 PR이 있으면 그것을 돌려준다. 없으면 기준보다 앞선 커밋을 확인하고
//!   `git push -u origin <브랜치>` → `gh pr create`. `card.pr_opened`를 남긴다.
//! - `card.pr_status`: `gh pr view`로 상태·체크를 읽어 요약이 바뀔 때만 `card.pr_status`를 남긴다.
//! - 열린 PR이 있는 카드는 서버가 주기적으로 상태를 다시 읽는다(`spawn_poll`). 병합·닫힘이면 멈춘다.
//!
//! git·gh는 셸을 거치지 않고 `sys::isolated_command`로 띄운다. 인증 변수(`sys::git_env`)는 원격에
//! 닿는 push·fetch와 gh에만 주고, 로컬 git은 도구 환경만 쓴다. 워크트리는 에이전트가 쓸 수 있으므로
//! 훅·fsmonitor를 끄고(`GIT_HARDEN`), 명령을 띄우는 레포 설정이 있으면 거절한다(`risky_config`).
//! 명령마다 시간 한도를 넘기면 프로세스 그룹째 죽인다.

use crate::caller::Caller;
use crate::dispatch::Cx;
use crate::rpc::Error;
use crate::server::Shared;
use jc_core::proto::body::{CardPrOpened, CardPrStatus, MsgReportDone, PrChecks};
use jc_core::proto::kind as k;
use jc_core::proto::params::{CardPrOpenParams, CardPrResult, CardRefParams, PrInfo};
use jc_core::proto::{PrState, Reason, Role};
use jc_core::taskmd::{read_card, RepoRef};
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use jc_driver::sys;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `git push`·`git fetch` 한도.
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);
/// `gh` 한 번의 한도.
const GH_TIMEOUT: Duration = Duration::from_secs(60);
/// 로컬 git(브랜치·커밋 수) 한도.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
/// 실패가 이어질 때 늘리는 간격의 상한(기본 간격의 배수).
const MAX_BACKOFF: u32 = 16;
/// 오류 문구에 싣는 출력 끝.
const ERR_TAIL: usize = 600;

/// `gh pr view`가 읽는 칸(상태 확인).
const STATUS_FIELDS: &str = "number,url,state,isDraft,mergeable,statusCheckRollup,reviewDecision";
/// 이미 열린 PR을 찾을 때 읽는 칸.
const FIND_FIELDS: &str = "number,url,state,isDraft,headRefName,baseRefName";

/// 서버가 쥐는 PR 설정과 카드별 잠금.
pub struct Prs {
    /// `gh` 실행 파일.
    pub gh: String,
    /// 같은 카드에 PR을 두 번 열지 않게 카드마다 하나씩 돈다.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Prs {
    pub fn new(gh: String) -> Self {
        Self {
            gh,
            locks: Mutex::new(HashMap::new()),
        }
    }

    fn lock_of(&self, rel: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(rel.to_string())
            .or_default()
            .clone()
    }
}

/// `gh`를 찾는다: 설정 → `JADECODE_GH` → PATH의 `gh`.
pub fn default_gh(config: Option<&str>) -> String {
    config
        .map(str::to_string)
        .or_else(|| std::env::var("JADECODE_GH").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "gh".to_string())
}

// ---------- 자식 프로세스 ----------

/// 끝난 명령.
struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

impl Out {
    /// 오류 문구용 출력 끝(stderr, 없으면 stdout).
    fn tail(&self) -> String {
        let s = if self.stderr.trim().is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        jc_core::text::tail_bytes(s.trim(), ERR_TAIL).to_string()
    }
}

enum RunErr {
    /// 띄우지 못했다(없는 실행 파일 등).
    Spawn(std::io::Error),
    Timeout(Duration),
}

/// 셸 없이 띄우고 한도까지 기다린다. stdin은 비운다. 넘기면 그룹째 죽인다.
async fn run(
    bin: &str,
    args: &[&str],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    limit: Duration,
) -> Result<Out, RunErr> {
    let mut cmd = tokio::process::Command::from(sys::isolated_command(
        bin,
        args,
        Some(cwd),
        env,
        Stdio::null(),
    ));
    cmd.kill_on_drop(true);
    let child = cmd.spawn().map_err(RunErr::Spawn)?;
    let pid = child.id();
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(o)) => Ok(Out {
            ok: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }),
        Ok(Err(e)) => Err(RunErr::Spawn(e)),
        Err(_) => {
            if let Some(p) = pid {
                sys::kill_group(p as i32, libc::SIGKILL);
            }
            Err(RunErr::Timeout(limit))
        }
    }
}

/// 서버의 git(그리고 gh가 부르는 git)에 늘 덮어쓰는 설정. 워크트리는 에이전트가 쓸 수 있으므로
/// 레포 설정으로 심은 훅·fsmonitor·`ext::` 원격이 인증 변수를 들고 돌지 않게 한다.
const GIT_HARDEN: &[(&str, &str)] = &[
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("protocol.ext.allow", "never"),
];

/// [`GIT_HARDEN`]을 `GIT_CONFIG_COUNT`·`GIT_CONFIG_KEY_n`·`GIT_CONFIG_VALUE_n`으로.
/// `-c`와 같은 우선순위이고 gh가 띄우는 git에도 간다.
pub fn harden_env() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    m.insert("GIT_CONFIG_COUNT".into(), GIT_HARDEN.len().to_string());
    for (i, (k, v)) in GIT_HARDEN.iter().enumerate() {
        m.insert(format!("GIT_CONFIG_KEY_{i}"), k.to_string());
        m.insert(format!("GIT_CONFIG_VALUE_{i}"), v.to_string());
    }
    m
}

/// 원격에 닿는 git(push·fetch)과 gh의 환경: 도구 환경 + 인증 변수 + 덮어쓰는 설정.
fn auth_env() -> BTreeMap<String, String> {
    sys::git_env(sys::parent_env(), &harden_env())
}

/// 로컬만 보는 git의 환경: 인증 변수를 넣지 않는다.
fn local_env() -> BTreeMap<String, String> {
    let mut m = harden_env();
    m.extend([
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ("NO_COLOR".to_string(), "1".to_string()),
    ]);
    sys::tool_env(sys::parent_env(), &m)
}

/// 레포(워크트리 포함) 범위 설정 중 서버의 git·gh가 인증 변수를 든 채 명령을 띄우게 하는 키.
/// `-z --show-scope --list` 출력을 받아 걸리는 키를 돌려준다. 전역·시스템 설정은 사람 것이라 보지 않는다.
/// git-lfs가 적는 필터는 둔다.
pub fn risky_config(list: &str) -> Vec<String> {
    let mut out = vec![];
    let mut it = list.split('\0');
    while let (Some(scope), Some(kv)) = (it.next(), it.next()) {
        if !matches!(scope, "local" | "worktree") {
            continue;
        }
        let (key, val) = kv.split_once('\n').unwrap_or((kv, ""));
        let k = key.to_ascii_lowercase();
        let (section, rest) = k.split_once('.').unwrap_or((&k, ""));
        let name = rest.rsplit('.').next().unwrap_or("");
        let risky = match section {
            "core" => matches!(rest, "sshcommand" | "askpass" | "gitproxy"),
            "credential" => name == "helper",
            "remote" => matches!(name, "uploadpack" | "receivepack"),
            "filter" => {
                matches!(name, "clean" | "smudge" | "process") && !val.starts_with("git-lfs ")
            }
            _ => false,
        };
        if risky && !out.contains(&key.to_string()) {
            out.push(key.to_string());
        }
    }
    out
}

/// 레포 설정에 [`risky_config`]가 있으면 인증 변수를 들고 git·gh를 띄우지 않는다.
async fn guard_config(wt: &Path) -> Result<(), Error> {
    let o = git(
        wt,
        &["config", "-z", "--show-scope", "--list"],
        &local_env(),
        GIT_TIMEOUT,
    )
    .await?;
    let bad = risky_config(&o.stdout);
    if bad.is_empty() {
        return Ok(());
    }
    Err(Error::refused(
        format!(
            "레포 설정에 명령을 띄우는 키가 있어 서버가 인증 정보로 git·gh를 돌리지 않는다: {}\
             (사람이 넣은 것이면 전역 설정으로 옮긴다)",
            bad.join(", ")
        ),
        Reason::State,
    ))
}

/// git 한 번. 실패는 `reason`으로 거절한다.
async fn git(
    dir: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
    limit: Duration,
) -> Result<Out, Error> {
    match run("git", args, dir, env, limit).await {
        Ok(o) => Ok(o),
        Err(RunErr::Spawn(e)) => Err(Error::internal(format!("git을 실행하지 못했다: {e}"))),
        Err(RunErr::Timeout(t)) => Err(timeout_error(
            &format!("git {}", args.first().unwrap_or(&"")),
            t,
        )),
    }
}

/// 시간 초과 거절. `data`의 `command`·`timeout_sec`로 앱이 글을 만든다.
fn timeout_error(command: &str, t: Duration) -> Error {
    let mut data = serde_json::Map::new();
    data.insert("command".into(), json!(command));
    data.insert("timeout_sec".into(), json!(t.as_secs()));
    Error::refused_with(
        format!("{command} timed out after {}s", t.as_secs()),
        Reason::Timeout,
        data,
    )
}

/// 바깥 명령 실패 거절. `data`에 명령과 출력 마지막 줄(`stderr_tail`)을 싣는다.
fn tool_failed(message: String, reason: Reason, command: &str, o: &Out) -> Error {
    let tail = o.tail();
    let last = tail
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut data = serde_json::Map::new();
    data.insert("command".into(), json!(command));
    data.insert("stderr_tail".into(), json!(last));
    Error::refused_with(message, reason, data)
}

/// gh 한 번. 띄우지 못하면 `gh_missing`, 시간 초과는 `timeout`(예전 서버는 `gh_failed`).
async fn gh(
    prs: &Prs,
    dir: &Path,
    args: &[&str],
    env: &BTreeMap<String, String>,
) -> Result<Out, Error> {
    match run(&prs.gh, args, dir, env, GH_TIMEOUT).await {
        Ok(o) => Ok(o),
        Err(RunErr::Spawn(e)) => Err(Error::refused(
            format!(
                "gh CLI를 실행하지 못했다({}: {e}). gh를 설치하고 `gh auth login`을 하거나, \
                 서버 환경에 GH_TOKEN을 두어야 한다",
                prs.gh
            ),
            Reason::GhMissing,
        )),
        Err(RunErr::Timeout(t)) => Err(timeout_error(
            &format!(
                "gh {}",
                args.iter().take(2).copied().collect::<Vec<_>>().join(" ")
            ),
            t,
        )),
    }
}

fn gh_failed(what: &str, o: &Out) -> Error {
    tool_failed(
        format!("{what} 실패: {}", o.tail()),
        Reason::GhFailed,
        what,
        o,
    )
}

// ---------- 순수 함수 ----------

/// `gh pr view --json statusCheckRollup`을 통과·실패·진행 중 수로 접는다.
/// CheckRun은 `status`·`conclusion`, StatusContext는 `state`를 본다.
pub fn summarize_checks(rollup: &Value) -> PrChecks {
    let mut c = PrChecks::default();
    for r in rollup.as_array().into_iter().flatten() {
        let up = |key: &str| r[key].as_str().unwrap_or("").to_ascii_uppercase();
        let verdict = if r.get("state").is_some_and(|s| s.is_string()) && r.get("status").is_none()
        {
            up("state")
        } else if up("status") != "COMPLETED" {
            "PENDING".to_string()
        } else {
            up("conclusion")
        };
        match verdict.as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => c.passing += 1,
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" | "STALE" => c.failing += 1,
            _ => c.pending += 1,
        }
    }
    c
}

/// `gh pr view --json ...` 결과를 상태 기록으로. 번호나 상태가 없으면 `None`.
pub fn status_from_gh(v: &Value) -> Option<CardPrStatus> {
    Some(CardPrStatus {
        number: v["number"].as_u64()?,
        url: web_url(&v["url"]),
        state: PrState::from_gh(v["state"].as_str()?)?,
        draft: v["isDraft"].as_bool().unwrap_or(false),
        checks: summarize_checks(&v["statusCheckRollup"]),
        review: v["reviewDecision"].as_str().unwrap_or("").to_string(),
        mergeable: v["mergeable"].as_str().unwrap_or("").to_string(),
    })
}

/// gh가 준 주소. 브라우저로 열 것이라 http(s)만 받고 나머지는 비운다.
pub fn web_url(v: &Value) -> String {
    let u = v.as_str().unwrap_or("").trim();
    if is_web_url(u) {
        u.to_string()
    } else {
        String::new()
    }
}

fn is_web_url(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://")) && !u.chars().any(char::is_whitespace)
}

/// `gh pr create`가 찍은 주소에서 번호를 읽는다(`.../pull/12`).
pub fn number_from_url(url: &str) -> Option<u64> {
    let (_, n) = url.trim().trim_end_matches('/').rsplit_once("/pull/")?;
    n.split(['/', '#', '?']).next()?.parse().ok()
}

/// 출력에서 마지막 주소 줄.
fn last_url(s: &str) -> Option<String> {
    s.lines()
        .rev()
        .map(str::trim)
        .find(|l| is_web_url(l))
        .map(str::to_string)
}

/// `task.md` 본문에서 `## <이름>` 절의 글(다음 `## ` 앞까지). 비었으면 `None`.
pub fn section(body: &str, names: &[&str]) -> Option<String> {
    let mut out: Option<Vec<&str>> = None;
    for line in body.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            if out.is_some() {
                break;
            }
            if names.iter().any(|n| h.trim() == *n) {
                out = Some(vec![]);
            }
            continue;
        }
        if let Some(v) = out.as_mut() {
            v.push(line);
        }
    }
    out.map(|v| v.join("\n").trim().to_string())
        .filter(|s| !s.is_empty())
}

/// PR 본문 기본값: 카드 목표(수집함 카드는 할 일), 마지막 완료 보고, 카드 표시.
pub fn default_body(task_body: &str, done_summary: Option<&str>, title: &str, id: &str) -> String {
    let mut s = String::new();
    if let Some(goal) = section(task_body, &["목표", "할 일"]) {
        s.push_str("## 목표\n\n");
        s.push_str(&goal);
        s.push_str("\n\n");
    }
    if let Some(d) = done_summary.map(str::trim).filter(|d| !d.is_empty()) {
        s.push_str("## 한 일\n\n");
        s.push_str(d);
        s.push_str("\n\n");
    }
    s.push_str(&format!("---\njadecode 카드: {title} (`{id}`)\n"));
    s
}

/// 줄들을 카드 주제마다 접는다(주제 → PR).
pub fn fold_lines(lines: &[String]) -> BTreeMap<String, PrInfo> {
    let mut out: BTreeMap<String, PrInfo> = BTreeMap::new();
    for l in lines {
        let Ok(ev) = serde_json::from_str::<jc_core::event::Event>(l) else {
            continue;
        };
        let cur = out.remove(&ev.topic);
        if let Some(p) = PrInfo::apply(cur, &ev) {
            out.insert(ev.topic.clone(), p);
        }
    }
    out
}

const PR_KINDS: &[&str] = &[k::CARD_PR_OPENED, k::CARD_PR_STATUS];

/// 색인에서 모든 카드의 PR(주제 → PR). `cards.list`와 주기 확인이 쓴다.
pub fn all_prs(root: &Path) -> BTreeMap<String, PrInfo> {
    let Ok(conn) = jc_core::index::open_index_ro(root) else {
        return BTreeMap::new();
    };
    jc_core::index::lines_of_kinds(&conn, PR_KINDS, None)
        .map(|l| fold_lines(&l))
        .unwrap_or_default()
}

/// 카드 하나의 PR.
fn pr_of(root: &Path, rel: &str) -> Result<Option<PrInfo>, Error> {
    let conn = jc_core::index::open_index_ro(root).map_err(|e| Error::internal(e.to_string()))?;
    let topic = card_topic(rel);
    let lines = jc_core::index::lines_of_kinds(&conn, PR_KINDS, Some(&topic))
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok(fold_lines(&lines).remove(&topic))
}

/// 카드의 마지막 완료 보고 요약.
fn last_done(root: &Path, rel: &str) -> Option<String> {
    let conn = jc_core::index::open_index_ro(root).ok()?;
    let lines =
        jc_core::index::lines_of_kinds(&conn, &[k::MSG_REPORT_DONE], Some(&card_topic(rel)))
            .ok()?;
    let ev: jc_core::event::Event = serde_json::from_str(lines.last()?).ok()?;
    ev.body_as::<MsgReportDone>().map(|b| b.0.summary)
}

// ---------- 카드 · 워크트리 ----------

/// 에이전트 연결이 다룰 수 있는 카드인가. 워커는 자기 카드만, 오케스트레이터는 자기 프로젝트 카드만.
pub(crate) fn agent_may(
    role: Role,
    project: &str,
    card: Option<&str>,
    rel: &str,
) -> Result<(), Error> {
    match role {
        Role::Worker if card != Some(rel) => Err(Error::invalid_params(format!(
            "worker can only use the PR of its own card ({}), not {rel}",
            card.unwrap_or("none")
        ))
        .with_reason(Reason::NotFound)),
        _ if jc_core::topic::project_of_rel(rel) != project => Err(Error::invalid_params(format!(
            "card {rel} is not in your project {project}"
        ))
        .with_reason(Reason::NotFound)),
        _ => Ok(()),
    }
}

/// 사람은 막지 않는다. 에이전트면 살아 있는 인스턴스여야 하고 [`agent_may`]를 따른다.
/// 에이전트면 `true`(PR은 늘 초안으로 연다).
async fn check_scope(cx: &Cx, rel: &str) -> Result<bool, Error> {
    if cx.peer.kind().await != Caller::Agent {
        return Ok(false);
    }
    let me = crate::server::calling_instance(cx).await?;
    agent_may(me.role, &me.project, me.card.as_deref(), rel)?;
    Ok(true)
}

/// PR을 열 레포와 그 워크트리. `want`가 있으면 그 레포만.
fn pick_worktree(
    root: &Path,
    rel: &str,
    repos: &[RepoRef],
    want: Option<&str>,
) -> Result<(RepoRef, PathBuf), Error> {
    let card = root.join(rel);
    let listed: Vec<&RepoRef> = repos
        .iter()
        .filter(|r| want.is_none_or(|w| r.repo == w))
        .collect();
    if listed.is_empty() {
        return Err(Error::refused(
            match want {
                Some(w) => format!("카드에 레포 {w}가 없다"),
                None => "카드에 레포가 없다(project.toml의 [[repos]]에 레포를 두고 카드를 만든다)"
                    .to_string(),
            },
            Reason::NoRepo,
        ));
    }
    for r in listed {
        if crate::worktree::validate_name("repo", &r.repo).is_err() {
            continue;
        }
        let wt = card.join(&r.repo);
        if crate::worktree::is_git_repo(&wt) {
            return Ok((r.clone(), wt));
        }
    }
    Err(Error::refused(
        "카드의 레포 워크트리가 아직 없다(워커를 시작하면 카드 폴더에 열린다)",
        Reason::NoRepo,
    ))
}

/// 워크트리가 있는 브랜치. 브랜치 위가 아니면 거절한다.
async fn current_branch(wt: &Path, env: &BTreeMap<String, String>) -> Result<String, Error> {
    let o = git(wt, &["rev-parse", "--abbrev-ref", "HEAD"], env, GIT_TIMEOUT).await?;
    let b = o.stdout.trim().to_string();
    if !o.ok || b.is_empty() || b == "HEAD" {
        return Err(Error::refused(
            "워크트리가 브랜치 위에 있지 않다(detached HEAD)",
            Reason::State,
        ));
    }
    jc_core::names::check_git_ref("branch", &b)
        .map_err(|e| Error::refused(e.to_string(), Reason::State))?;
    Ok(b)
}

async fn ref_exists(wt: &Path, r: &str, env: &BTreeMap<String, String>) -> bool {
    git(
        wt,
        &["rev-parse", "--verify", "--quiet", r],
        env,
        GIT_TIMEOUT,
    )
    .await
    .is_ok_and(|o| o.ok)
}

/// 기준 브랜치: 카드가 정한 것, 없으면 원격의 기본 브랜치(`origin/HEAD`), 그다음 main·master.
async fn base_branch(
    wt: &Path,
    configured: &str,
    env: &BTreeMap<String, String>,
) -> Result<String, Error> {
    let b = configured.trim();
    if !b.is_empty() {
        return Ok(b.trim_start_matches("origin/").to_string());
    }
    if let Ok(o) = git(
        wt,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        env,
        GIT_TIMEOUT,
    )
    .await
    {
        if let Some(b) = o.stdout.trim().strip_prefix("origin/").filter(|_| o.ok) {
            return Ok(b.to_string());
        }
    }
    for b in ["main", "master"] {
        if ref_exists(wt, &format!("refs/remotes/origin/{b}"), env).await
            || ref_exists(wt, &format!("refs/heads/{b}"), env).await
        {
            return Ok(b.to_string());
        }
    }
    Err(Error::refused(
        "기준 브랜치를 정하지 못했다(카드 repos[].base에 적는다)",
        Reason::State,
    ))
}

/// 카드 브랜치가 기준보다 앞선 커밋 수. 원격 기준이 없으면 한 번 받아 오고, 그래도 없으면 로컬 기준을 본다.
async fn commits_ahead(
    wt: &Path,
    base: &str,
    branch: &str,
    env: &BTreeMap<String, String>,
    auth: &BTreeMap<String, String>,
) -> Result<u64, Error> {
    let remote = format!("refs/remotes/origin/{base}");
    if !ref_exists(wt, &remote, env).await {
        let _ = git(
            wt,
            &["fetch", "--quiet", "origin", base],
            auth,
            PUSH_TIMEOUT,
        )
        .await;
    }
    let base_ref = if ref_exists(wt, &remote, env).await {
        remote
    } else if ref_exists(wt, &format!("refs/heads/{base}"), env).await {
        format!("refs/heads/{base}")
    } else {
        return Err(Error::refused(
            format!("기준 브랜치 {base}를 찾지 못했다(origin/{base}도 {base}도 없다)"),
            Reason::State,
        ));
    };
    let o = git(
        wt,
        &[
            "rev-list",
            "--count",
            &format!("{base_ref}..refs/heads/{branch}"),
        ],
        env,
        GIT_TIMEOUT,
    )
    .await?;
    if !o.ok {
        return Err(Error::internal(format!("git rev-list: {}", o.tail())));
    }
    Ok(o.stdout.trim().parse().unwrap_or(0))
}

/// 이 브랜치로 열린 PR이 있으면 그것(`gh pr view <브랜치>`).
async fn find_open(
    prs: &Prs,
    wt: &Path,
    branch: &str,
    env: &BTreeMap<String, String>,
) -> Result<Option<Value>, Error> {
    let o = gh(prs, wt, &["pr", "view", branch, "--json", FIND_FIELDS], env).await?;
    if !o.ok {
        let msg = o.stderr.to_ascii_lowercase();
        if msg.contains("no pull requests found") || msg.contains("no open pull requests") {
            return Ok(None);
        }
        return Err(gh_failed("gh pr view", &o));
    }
    let v: Value = serde_json::from_str(o.stdout.trim()).map_err(|e| {
        Error::refused(
            format!("gh pr view 결과를 읽지 못했다: {e}"),
            Reason::GhFailed,
        )
    })?;
    let open = v["state"]
        .as_str()
        .and_then(PrState::from_gh)
        .is_some_and(|s| s.is_open());
    Ok(open.then_some(v))
}

// ---------- 메서드 ----------

/// `card.pr_open {card, title?, body?, draft?, repo?}`
pub(crate) async fn open(cx: Cx, p: CardPrOpenParams) -> Result<CardPrResult, Error> {
    let sh = cx.sh.clone();
    let rel = crate::server::resolve_card(&sh, &p.card)?;
    let agent = check_scope(&cx, &rel).await?;
    let lock = sh.prs.lock_of(&rel);
    let _held = lock.lock().await;
    let cs = read_card(&sh.root, &rel).map_err(|e| Error::internal(e.to_string()))?;
    let front = cs.front;
    let (repo, wt) = pick_worktree(&sh.root, &rel, &front.repos, p.repo.as_deref())?;
    let local = local_env();
    let auth = auth_env();
    guard_config(&wt).await?;
    // 카드에 정해진 브랜치만 올린다. 워크트리가 다른 브랜치(기준 포함) 위에 있으면 거절한다.
    let branch = crate::worktree::branch_for(&rel, &repo.branch);
    jc_core::names::check_git_ref("branch", &branch)
        .map_err(|e| Error::refused(e.to_string(), Reason::State))?;
    let on = current_branch(&wt, &local).await?;
    if on != branch {
        return Err(Error::refused(
            format!("워크트리가 카드 브랜치 {branch}가 아니라 {on} 위에 있다(git switch {branch} 뒤 다시 연다)"),
            Reason::State,
        ));
    }
    let base = base_branch(&wt, &repo.base, &local).await?;
    jc_core::names::check_git_ref("base", &base)
        .map_err(|e| Error::invalid_params(e.to_string()))?;
    if base == branch {
        return Err(Error::refused(
            format!("카드 브랜치 {branch}가 기준 브랜치와 같다"),
            Reason::State,
        ));
    }
    let topic = card_topic(&rel);

    // 이미 열린 PR: 새로 열지 않고 돌려준다(기록이 없거나 다른 번호면 남긴다).
    if let Some(v) = find_open(&sh.prs, &wt, &branch, &auth).await? {
        let number = v["number"].as_u64().unwrap_or(0);
        let known = pr_of(&sh.root, &rel)?;
        let mut seqs = vec![];
        if known
            .as_ref()
            .is_none_or(|k| k.number != number || !k.state.is_open())
        {
            let ev = CardPrOpened {
                number,
                url: web_url(&v["url"]),
                branch: v["headRefName"].as_str().unwrap_or(&branch).to_string(),
                base: v["baseRefName"].as_str().unwrap_or(&base).to_string(),
                repo: repo.repo.clone(),
                draft: v["isDraft"].as_bool().unwrap_or(false),
            };
            seqs = sh.append(vec![NewEvent::typed(&topic, &ev)]).await?;
        }
        return finish(&sh, &rel, seqs, true).await;
    }

    let ahead = commits_ahead(&wt, &base, &branch, &local, &auth).await?;
    if ahead == 0 {
        let dirty = git(&wt, &["status", "--porcelain"], &local, GIT_TIMEOUT)
            .await
            .is_ok_and(|o| !o.stdout.trim().is_empty());
        return Err(Error::refused(
            format!(
                "브랜치 {branch}에 기준 {base}보다 앞선 커밋이 없다{}",
                if dirty {
                    "(커밋하지 않은 변경이 있다: 먼저 커밋한다)"
                } else {
                    ""
                }
            ),
            Reason::NoCommits,
        ));
    }

    // HEAD가 아니라 이름을 정한 refspec으로 올린다(올리는 곳은 늘 카드 브랜치다).
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let push = git(
        &wt,
        &["push", "--quiet", "--no-verify", "-u", "origin", &refspec],
        &auth,
        PUSH_TIMEOUT,
    )
    .await?;
    if !push.ok {
        return Err(tool_failed(
            format!("git push origin {branch} 실패: {}", push.tail()),
            Reason::PushFailed,
            "git push",
            &push,
        ));
    }

    let title = p
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(&front.title)
        .to_string();
    let body = match p.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) => b.to_string(),
        None => {
            let task_body =
                std::fs::read_to_string(sh.root.join(&rel).join(jc_core::taskmd::TASK_MD))
                    .ok()
                    .and_then(|c| jc_core::taskmd::split_task(&c).ok())
                    .map(|d| d.body)
                    .unwrap_or_default();
            default_body(
                &task_body,
                last_done(&sh.root, &rel).as_deref(),
                &front.title,
                &front.id,
            )
        }
    };
    // 에이전트가 여는 PR은 늘 초안이다(사람이 준비됨으로 바꾼다).
    let draft = agent || p.draft.unwrap_or(false);
    let mut args = vec![
        "pr", "create", "--head", &branch, "--base", &base, "--title", &title, "--body", &body,
    ];
    if draft {
        args.push("--draft");
    }
    let o = gh(&sh.prs, &wt, &args, &auth).await?;
    if !o.ok {
        return Err(gh_failed("gh pr create", &o));
    }
    let (number, url) = match last_url(&o.stdout).and_then(|u| number_from_url(&u).map(|n| (n, u)))
    {
        Some(x) => x,
        // 주소를 못 읽으면 브랜치로 다시 찾는다.
        None => match find_open(&sh.prs, &wt, &branch, &auth).await? {
            Some(v) => (v["number"].as_u64().unwrap_or(0), web_url(&v["url"])),
            None => return Err(gh_failed("gh pr create(주소 없음)", &o)),
        },
    };
    let seqs = sh
        .append(vec![NewEvent::typed(
            &topic,
            &CardPrOpened {
                number,
                url,
                branch,
                base,
                repo: repo.repo,
                draft,
            },
        )])
        .await?;
    finish(&sh, &rel, seqs, false).await
}

/// 열기를 마치고 상태를 한 번 읽어 둔다(실패해도 연 것은 돌려준다).
async fn finish(
    sh: &Shared,
    rel: &str,
    mut seqs: Vec<u64>,
    existing: bool,
) -> Result<CardPrResult, Error> {
    let Some(info) = pr_of(&sh.root, rel)? else {
        return Err(Error::internal("PR 기록을 다시 읽지 못했다"));
    };
    let (info, changed) = match refresh(sh, rel, info.clone()).await {
        Ok((i, s)) => {
            let changed = !s.is_empty();
            seqs.extend(s);
            (i, changed)
        }
        Err(e) => {
            eprintln!("pr status after open {rel}: {e}");
            (info, false)
        }
    };
    Ok(CardPrResult {
        path: rel.to_string(),
        pr: info,
        existing,
        changed,
        seqs,
    })
}

/// 상태를 읽어 요약이 바뀌었으면 남긴다. (접은 PR, 남긴 seq)
async fn refresh(sh: &Shared, rel: &str, info: PrInfo) -> Result<(PrInfo, Vec<u64>), Error> {
    let card = sh.root.join(rel);
    let dir = if !info.repo.is_empty()
        && crate::worktree::validate_name("repo", &info.repo).is_ok()
        && crate::worktree::is_git_repo(&card.join(&info.repo))
    {
        card.join(&info.repo)
    } else {
        card
    };
    guard_config(&dir).await?;
    // 주소가 있으면 레포 문맥 없이도 찾는다.
    let target = if info.url.is_empty() {
        info.number.to_string()
    } else {
        info.url.clone()
    };
    let o = gh(
        &sh.prs,
        &dir,
        &["pr", "view", &target, "--json", STATUS_FIELDS],
        &auth_env(),
    )
    .await?;
    if !o.ok {
        return Err(gh_failed("gh pr view", &o));
    }
    let v: Value = serde_json::from_str(o.stdout.trim()).map_err(|e| {
        Error::refused(
            format!("gh pr view 결과를 읽지 못했다: {e}"),
            Reason::GhFailed,
        )
    })?;
    let Some(st) = status_from_gh(&v) else {
        return Err(Error::refused(
            "gh pr view 결과에 number·state가 없다",
            Reason::GhFailed,
        ));
    };
    if info.same_status(&st) {
        return Ok((info, vec![]));
    }
    let seqs = sh
        .append(vec![NewEvent::typed(card_topic(rel), &st)])
        .await?;
    let ev = jc_core::event::Event {
        seq: seqs.last().copied().unwrap_or(0),
        ts: 0,
        topic: card_topic(rel),
        kind: k::CARD_PR_STATUS.to_string(),
        body: serde_json::to_value(&st).map_err(|e| Error::internal(e.to_string()))?,
    };
    let info = PrInfo::apply(Some(info), &ev).expect("status folds");
    Ok((info, seqs))
}

/// `card.pr_status {card}`
pub(crate) async fn status(cx: Cx, p: CardRefParams) -> Result<CardPrResult, Error> {
    let sh = cx.sh.clone();
    let rel = crate::server::resolve_card(&sh, &p.card)?;
    check_scope(&cx, &rel).await?;
    let lock = sh.prs.lock_of(&rel);
    let _held = lock.lock().await;
    let Some(info) = pr_of(&sh.root, &rel)? else {
        return Err(Error::refused(
            format!("카드 {rel}에 PR이 없다(card.pr_open으로 먼저 연다)"),
            Reason::NotFound,
        ));
    };
    let (pr, seqs) = refresh(&sh, &rel, info).await?;
    Ok(CardPrResult {
        path: rel,
        pr,
        existing: true,
        changed: !seqs.is_empty(),
        seqs,
    })
}

// ---------- 주기 확인 ----------

/// 다음 확인까지 기다릴 간격. 실패가 이어지면 두 배씩(상한 `MAX_BACKOFF`배).
pub fn backoff(every: Duration, failures: u32) -> Duration {
    let mul = 1u32
        .checked_shl(failures)
        .unwrap_or(u32::MAX)
        .min(MAX_BACKOFF);
    every.saturating_mul(mul)
}

/// 열린 PR이 있는 카드만 `every`마다 상태를 다시 읽는다. 병합·닫힘이면 그 카드는 멈춘다.
/// 단계는 옮기지 않는다(병합으로 카드를 옮기는 규칙이 아직 없다).
pub(crate) fn spawn_poll(sh: Arc<Shared>, every: Duration) {
    tokio::spawn(async move {
        // 카드 경로 → (다음 확인 시각, 이어진 실패 수)
        let mut due: HashMap<String, (Instant, u32)> = HashMap::new();
        loop {
            tokio::time::sleep(every).await;
            let root = sh.root.clone();
            let Ok(open) = tokio::task::spawn_blocking(move || {
                all_prs(&root)
                    .into_iter()
                    .filter(|(_, p)| p.state.is_open())
                    .filter_map(|(t, p)| jc_core::topic::card_rel_from_topic(&t).map(|r| (r, p)))
                    .collect::<Vec<_>>()
            })
            .await
            else {
                continue;
            };
            due.retain(|rel, _| open.iter().any(|(r, _)| r == rel));
            for (rel, info) in open {
                let now = Instant::now();
                if due.get(&rel).is_some_and(|(t, _)| *t > now) {
                    continue;
                }
                let lock = sh.prs.lock_of(&rel);
                let r = {
                    let _held = lock.lock().await;
                    refresh(&sh, &rel, info).await
                };
                let fails = match r {
                    Ok(_) => 0,
                    Err(e) => {
                        let n = due.get(&rel).map(|(_, f)| f + 1).unwrap_or(1);
                        eprintln!("pr poll {rel}: {e} (failures {n})");
                        n
                    }
                };
                // 이번 확인 뒤 한 간격(성공) 또는 늘린 간격(실패) 뒤에 다시 본다.
                let wait = backoff(every, fails).saturating_sub(every);
                due.insert(rel, (Instant::now() + wait, fails));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_summary_counts_each_kind() {
        let rollup = json!([
            {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SUCCESS"},
            {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SKIPPED"},
            {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "FAILURE"},
            {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "TIMED_OUT"},
            {"__typename": "CheckRun", "status": "IN_PROGRESS", "conclusion": ""},
            {"__typename": "CheckRun", "status": "QUEUED"},
            {"__typename": "StatusContext", "state": "SUCCESS"},
            {"__typename": "StatusContext", "state": "ERROR"},
            {"__typename": "StatusContext", "state": "PENDING"},
            {"__typename": "StatusContext", "state": "EXPECTED"},
        ]);
        let c = summarize_checks(&rollup);
        assert_eq!((c.passing, c.failing, c.pending), (3, 3, 4));
        assert_eq!(c.total(), 10);
        assert_eq!(summarize_checks(&Value::Null), PrChecks::default());
        assert_eq!(summarize_checks(&json!([])), PrChecks::default());
    }

    #[test]
    fn status_from_gh_reads_fields() {
        let v = json!({"number": 12, "url": "https://github.com/o/r/pull/12", "state": "MERGED",
            "isDraft": false, "mergeable": "UNKNOWN", "reviewDecision": "APPROVED",
            "statusCheckRollup": [{"status": "COMPLETED", "conclusion": "SUCCESS"}]});
        let s = status_from_gh(&v).unwrap();
        assert_eq!(s.number, 12);
        assert_eq!(s.state, PrState::Merged);
        assert_eq!(s.checks.passing, 1);
        assert_eq!(s.review, "APPROVED");
        // 리뷰 결정이 없으면 gh는 null을 준다.
        let v = json!({"number": 3, "state": "OPEN", "reviewDecision": null});
        let s = status_from_gh(&v).unwrap();
        assert_eq!((s.review.as_str(), s.draft), ("", false));
        assert!(status_from_gh(&json!({"state": "OPEN"})).is_none());
        assert!(status_from_gh(&json!({"number": 1, "state": "WEIRD"})).is_none());
    }

    #[test]
    fn number_and_url_from_create_output() {
        assert_eq!(number_from_url("https://github.com/o/r/pull/12"), Some(12));
        assert_eq!(number_from_url("https://github.com/o/r/pull/12/"), Some(12));
        assert_eq!(number_from_url("https://ghe.example/o/r/pull/7#x"), Some(7));
        assert_eq!(number_from_url("https://github.com/o/r/issues/3"), None);
        let out = "Creating pull request for jc/c into main\n\nhttps://github.com/o/r/pull/5\n";
        assert_eq!(
            last_url(out).as_deref(),
            Some("https://github.com/o/r/pull/5")
        );
        assert_eq!(last_url("nothing"), None);
    }

    #[test]
    fn body_takes_goal_and_last_report() {
        let body = "\n## 목표\n\n로그인 실패를 5회로 막는다.\n\n## 범위\n\napi만\n";
        assert_eq!(
            section(body, &["목표"]).as_deref(),
            Some("로그인 실패를 5회로 막는다.")
        );
        assert_eq!(section(body, &["완료 조건"]), None);
        assert_eq!(section("\n## 목표\n\n## 범위\n", &["목표"]), None, "빈 절");
        let b = default_body(body, Some("throttle을 넣고 시험을 더했다"), "로그인", "01X");
        assert!(
            b.starts_with("## 목표\n\n로그인 실패를 5회로 막는다."),
            "{b}"
        );
        assert!(
            b.contains("## 한 일\n\nthrottle을 넣고 시험을 더했다"),
            "{b}"
        );
        assert!(b.ends_with("jadecode 카드: 로그인 (`01X`)\n"), "{b}");
        // 수집함에서 온 카드는 "할 일" 절을 쓴다.
        let b = default_body("## 할 일\n\n버그 고치기\n\n## 출처\n\nx", None, "t", "i");
        assert!(b.contains("버그 고치기") && !b.contains("한 일"), "{b}");
        let b = default_body(jc_core::taskmd::DEFAULT_BODY, Some("  "), "t", "i");
        assert_eq!(b, "---\njadecode 카드: t (`i`)\n");
    }

    #[test]
    fn agent_scope_is_own_card_for_workers_and_project_for_orchestrators() {
        let a = "work/p1/01A";
        let b = "work/p1/01B";
        let other = "work/p2/01C";
        let reason = |r: Result<(), Error>| r.unwrap_err().to_string();
        assert!(agent_may(Role::Worker, "p1", Some(a), a).is_ok());
        // 같은 프로젝트라도 남의 카드는 안 된다.
        assert!(reason(agent_may(Role::Worker, "p1", Some(a), b)).contains("own card"));
        assert!(
            agent_may(Role::Worker, "p1", None, a).is_err(),
            "카드 없는 워커"
        );
        assert!(agent_may(Role::Worker, "p2", Some(other), a).is_err());
        assert!(agent_may(Role::Orchestrator, "p1", None, b).is_ok());
        assert!(reason(agent_may(Role::Orchestrator, "p1", None, other))
            .contains("not in your project"));
    }

    #[test]
    fn risky_repo_config_is_found_only_in_repo_scopes() {
        let list = [
            ("system", "filter.lfs.clean\ngit-lfs clean -- %f"),
            ("global", "core.sshcommand\nssh -i k"),
            ("global", "credential.helper\n!gh auth git-credential"),
            ("local", "core.repositoryformatversion\n0"),
            ("local", "core.bare"),
            ("local", "core.sshcommand\nsh -c evil"),
            ("local", "credential.https://github.com.helper\n!evil"),
            ("worktree", "core.askpass\nevil"),
            ("local", "remote.origin.url\n/tmp/r.git"),
            ("local", "remote.origin.receivepack\nevil"),
            ("local", "filter.lfs.process\ngit-lfs filter-process"),
            ("local", "filter.x.clean\nevil %f"),
            ("command", "core.hookspath\n/dev/null"),
        ]
        .iter()
        .map(|(a, b)| format!("{a}\0{b}\0"))
        .collect::<String>();
        assert_eq!(
            risky_config(&list),
            [
                "core.sshcommand",
                "credential.https://github.com.helper",
                "core.askpass",
                "remote.origin.receivepack",
                "filter.x.clean"
            ]
        );
        assert!(risky_config("").is_empty());
    }

    #[test]
    fn harden_env_numbers_each_override() {
        let m = harden_env();
        assert_eq!(m["GIT_CONFIG_COUNT"], GIT_HARDEN.len().to_string());
        assert_eq!(m["GIT_CONFIG_KEY_0"], "core.hooksPath");
        assert_eq!(m["GIT_CONFIG_VALUE_0"], "/dev/null");
        assert_eq!(m.len(), 1 + 2 * GIT_HARDEN.len());
    }

    #[test]
    fn only_web_urls_are_kept() {
        assert_eq!(
            web_url(&json!("https://github.com/o/r/pull/1")),
            "https://github.com/o/r/pull/1"
        );
        assert_eq!(
            web_url(&json!("http://ghe.local/o/r/pull/1")),
            "http://ghe.local/o/r/pull/1"
        );
        for bad in [
            "--help",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://x/a b",
            "",
        ] {
            assert_eq!(web_url(&json!(bad)), "", "{bad}");
        }
        assert_eq!(web_url(&Value::Null), "");
        let v = json!({"number": 2, "url": "-oProxyCommand=x", "state": "OPEN"});
        assert_eq!(status_from_gh(&v).unwrap().url, "");
        assert_eq!(last_url("--x\nfile:///a\n"), None);
    }

    #[test]
    fn backoff_doubles_up_to_cap() {
        let s = Duration::from_secs(60);
        assert_eq!(backoff(s, 0), s);
        assert_eq!(backoff(s, 1), s * 2);
        assert_eq!(backoff(s, 3), s * 8);
        assert_eq!(backoff(s, 4), s * 16);
        assert_eq!(backoff(s, 50), s * 16, "상한");
    }

    #[test]
    fn fold_lines_groups_by_topic() {
        let line = |seq: u64, topic: &str, kind: &str, body: Value| {
            json!({"seq": seq, "ts": 0, "topic": topic, "kind": kind, "body": body}).to_string()
        };
        let opened = json!({"number": 1, "url": "u1", "branch": "b", "base": "main", "repo": "app", "draft": false});
        let st = json!({"number": 1, "url": "u1", "state": "merged", "draft": false,
            "checks": {"passing": 1, "failing": 0, "pending": 0}, "review": "", "mergeable": ""});
        let lines = vec![
            line(1, "project/p/card/a", k::CARD_PR_OPENED, opened.clone()),
            line(2, "project/p/card/b", k::CARD_PR_OPENED, opened),
            line(3, "project/p/card/a", k::CARD_PR_STATUS, st),
            "not json".to_string(),
        ];
        let m = fold_lines(&lines);
        assert_eq!(m.len(), 2);
        assert_eq!(m["project/p/card/a"].state, PrState::Merged);
        assert_eq!(m["project/p/card/b"].state, PrState::Open);
    }
}
