//! 여러 에이전트로 비교(`best_of_n`): 카드 하나를 에이전트 N개(2~4)에게 따로 맡기고 결과를 골라 남긴다.
//!
//! - `bestof.start {card, attempts: [{agent?, model?, bot?}], prompt?}`: 카드의 레포 워크트리(`<카드>/<레포>`)를
//!   먼저 열고, 그 브랜치 끝에서 시도마다 형제 브랜치(`<카드 브랜치>-try<k>`)와 워크트리를
//!   `.jadecode/attempts/<p>/<카드>/<k>/<레포>`에 만든다. 시도마다 워커를 띄운다(인스턴스 id `bo-<k>-…`).
//!   워커는 자기 시도 워크트리에서 일하고, 카드 문서는 카드 폴더에서 읽는다.
//! - `bestof.get {card}`: 진행 상태와 시도마다 diff·크기·봇 상태.
//! - `bestof.pick {card, k}`: 시도 봇을 모두 멈추고, 고른 시도의 커밋과 아직 커밋하지 않은 변경을 카드
//!   워크트리로 옮긴다(카드 브랜치를 그 시도의 끝으로 옮기고 작업 파일을 그대로 맞춘다). 카드
//!   워크트리에 있던 변경은 `refs/jadecode/bestof/<p>/<카드>/before-<ms>`에 찍어 둔다. 나머지 시도의
//!   워크트리와 브랜치는 지운다.
//! - `bestof.cancel {card}`: 시도를 모두 멈추고 지운다.
//!
//! 진행 상태는 `.jadecode/bestof/<p>/<카드>.json`에 둔다. 시도의 보고·끝남은 오케스트레이터를 깨우지 않고
//! 검토 질문도 열지 않으며, 진행 중에는 봇이 카드를 다음 단계로 옮기지 못한다. 사람이 고른다.

use crate::gitwork::{git, ref_part, restore_tree, snapshot, split_card};
use crate::projects::need;
use crate::rpc::Error;
use crate::server::{blocking_err, require_str, resolve_card, Shared};
use jc_core::features::ids;
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// 시도 수의 범위.
pub const MIN_N: usize = 2;
pub const MAX_N: usize = 4;

/// 시도 인스턴스 id의 머리.
const PREFIX: &str = "bo-";

/// 여러 에이전트 비교의 시도 인스턴스인가.
pub fn is_attempt(instance: &str) -> bool {
    instance.starts_with(PREFIX)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Attempt {
    pub k: u32,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub bot: String,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub branch: String,
    /// 시도 폴더(워크스페이스 기준 상대 경로).
    #[serde(default)]
    pub dir: String,
    /// 레포마다 jadecode가 만든 시도 브랜치(`레포 → <카드 브랜치>-try<k>`). 지울 때는 이것만 지운다.
    #[serde(default)]
    pub branches: BTreeMap<String, String>,
    /// 봇을 띄우지 못했으면 그 까닭.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub card: String,
    /// `running`·`picked`·`cancelled`.
    pub status: String,
    pub created_ms: u64,
    #[serde(default)]
    pub prompt: String,
    pub attempts: Vec<Attempt>,
    #[serde(default)]
    pub winner: Option<u32>,
}

fn run_path(root: &Path, rel: &str) -> PathBuf {
    let (p, c) = split_card(rel).unwrap_or(("x", rel));
    root.join(".jadecode")
        .join("bestof")
        .join(ref_part(p))
        .join(format!("{}.json", ref_part(c)))
}

fn attempts_root(rel: &str) -> String {
    let (p, c) = split_card(rel).unwrap_or(("x", rel));
    format!(".jadecode/attempts/{}/{}", ref_part(p), ref_part(c))
}

pub fn load(root: &Path, rel: &str) -> Option<Run> {
    let t = std::fs::read_to_string(run_path(root, rel)).ok()?;
    serde_json::from_str(&t).ok()
}

fn save(root: &Path, rel: &str, run: &Run) -> Result<(), String> {
    let p = run_path(root, rel);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(run).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    std::fs::rename(tmp, p).map_err(|e| e.to_string())
}

/// 이 카드에서 비교가 진행 중인가.
pub fn running(root: &Path, rel: &str) -> bool {
    load(root, rel).is_some_and(|r| r.status == "running")
}

/// 시도 폴더 아래의 레포 워크트리.
fn attempt_repos(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(".git").exists())
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().to_string(), p)))
        .collect();
    v.sort();
    v
}

/// 시도 워크트리를 만든다: 카드 워크트리 `card_wt`의 지금 커밋에서 `branch`를 새로 낸다.
fn add_attempt_tree(card_wt: &Path, path: &Path, branch: &str) -> Result<(), String> {
    if path.join(".git").exists() {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let base = git(card_wt, &["rev-parse", "HEAD"])?;
    // 지난번에 지우지 못한 같은 이름 브랜치가 있으면 버린다(그 브랜치를 쓰는 워크트리는 없다).
    let _ = git(card_wt, &["worktree", "prune"]);
    if git(
        card_wt,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
    {
        git(card_wt, &["branch", "-D", branch])?;
    }
    git(
        card_wt,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            &path.display().to_string(),
            &base,
        ],
    )?;
    Ok(())
}

/// jadecode가 시도 `k`에 만든 브랜치 이름인가(`…-try<k>`).
fn is_attempt_branch(branch: &str, k: u32) -> bool {
    branch.ends_with(&format!("-try{k}"))
}

/// 시도 워크트리 하나를 지운다. 브랜치는 jadecode가 만든 시도 브랜치(`branch`)만 지운다. 기록이
/// 없던 예전 진행 상태면 지금 받아 둔 브랜치가 시도 브랜치 모양일 때만 지운다(봇이 다른 브랜치로
/// 옮겨 갔으면 그 브랜치는 그대로 둔다).
fn remove_attempt_tree(path: &Path, k: u32, branch: Option<&str>) {
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok();
    let branch = match branch {
        Some(b) => Some(b.to_string()),
        None => git(path, &["rev-parse", "--abbrev-ref", "HEAD"]).ok(),
    }
    .filter(|b| is_attempt_branch(b, k));
    if let Some(c) = &common {
        let g = |args: &[&str]| {
            let _ = Command::new("git")
                .arg("--git-dir")
                .arg(c)
                .args(args)
                .output();
        };
        g(&["worktree", "remove", "--force", &path.display().to_string()]);
        g(&["worktree", "prune"]);
        if let Some(b) = &branch {
            g(&["branch", "-D", b]);
        }
    }
    let _ = std::fs::remove_dir_all(path);
}

fn cleanup(root: &Path, run: &Run) {
    for a in &run.attempts {
        let dir = root.join(&a.dir);
        for (repo, p) in attempt_repos(&dir) {
            let recorded = a.branches.get(&repo).map(String::as_str);
            remove_attempt_tree(&p, a.k, recorded);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    let top = root.join(attempts_root(&run.card));
    let _ = std::fs::remove_dir(&top);
}

/// 시도 봇에게 붙이는 브리프 덧말.
fn attempt_brief(k: u32, n: usize, cwd: &Path, branch: &str, prompt: &str) -> String {
    let mut s = format!(
        "\n\n## 여러 에이전트로 비교 (시도 {k}/{n})\n\n\
         - 이 카드는 에이전트 {n}개가 따로 시도한다. 너는 시도 {k}다. 지금 폴더(`{}`)는 너만 쓰는 워크트리다(브랜치 `{branch}`).\n\
         - 코드는 이 폴더에서만 고친다. 카드 폴더 안의 레포 워크트리는 건드리지 마라.\n\
         - 끝나면 `report`(status=done)로 알려라. 카드를 다음 단계로 옮기지 마라. 사람이 결과를 비교해 하나를 고른다.\n",
        cwd.display()
    );
    if !prompt.trim().is_empty() {
        s.push_str(&format!("\n사람이 덧붙인 말: {}\n", prompt.trim()));
    }
    s
}

/// 만든 시도 하나: `(k, "시도 폴더|브랜치", [(레포, 워크트리)], 레포 → 시도 브랜치)`.
type Planned = (
    u32,
    String,
    Vec<(String, PathBuf)>,
    BTreeMap<String, String>,
);

/// `bestof.start {card, attempts: [{agent?, model?, bot?}] (2~4개), prompt?}`.
pub async fn rpc_start(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::BEST_OF_N)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let specs: Vec<Value> = params
        .get("attempts")
        .and_then(|v| v.as_array())
        .cloned()
        .or_else(|| {
            params
                .get("n")
                .and_then(|v| v.as_u64())
                // 범위 밖이면 아래에서 거절한다: 만들기 전에 크기를 묶는다.
                .map(|n| vec![json!({}); n.min(MAX_N as u64 + 1) as usize])
        })
        .unwrap_or_default();
    if !(MIN_N..=MAX_N).contains(&specs.len()) {
        return Err(Error::invalid_params(format!(
            "시도는 {MIN_N}~{MAX_N}개여야 합니다"
        )));
    }
    let root = sh.root.clone();
    if running(&root, &rel) {
        return Err(Error::refused(
            "이미 여러 에이전트가 하고 있습니다",
            "running",
        ));
    }
    let prompt = params
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(4000)
        .collect::<String>();
    let n = specs.len();
    // 워크트리(블로킹).
    let r2 = rel.clone();
    let trees = tokio::task::spawn_blocking(move || -> Result<Vec<Planned>, String> {
        let card = crate::worktree::ensure_card(&root, &r2);
        if card.is_empty() {
            return Err(
                "레포가 없는 카드는 여러 에이전트로 비교할 수 없습니다(카드에 레포를 붙이세요)"
                    .into(),
            );
        }
        let mut wts = vec![];
        for (repo, r) in card {
            wts.push((repo.clone(), r.map_err(|e| format!("{repo}: {e}"))?));
        }
        let mut out = vec![];
        for k in 1..=n as u32 {
            let dir_rel = format!("{}/{k}", attempts_root(&r2));
            let mut repos = vec![];
            let mut branches = BTreeMap::new();
            let mut branch_shown = String::new();
            for (repo, card_wt) in &wts {
                let cur = git(card_wt, &["rev-parse", "--abbrev-ref", "HEAD"])?;
                let branch = format!("{cur}-try{k}");
                let path = root.join(&dir_rel).join(repo);
                add_attempt_tree(card_wt, &path, &branch)?;
                if branch_shown.is_empty() {
                    branch_shown = branch.clone();
                }
                branches.insert(repo.clone(), branch);
                repos.push((repo.clone(), path));
            }
            out.push((k, format!("{dir_rel}|{branch_shown}"), repos, branches));
        }
        Ok(out)
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| Error::refused(e, "worktree"))?;

    let project = split_card(&rel).map(|x| x.0).unwrap_or("").to_string();
    let card_dir = sh.root.join(&rel);
    let mut attempts = vec![];
    for ((k, dir_branch, repos, branches), spec_in) in trees.into_iter().zip(specs) {
        let (dir_rel, branch) = dir_branch.split_once('|').unwrap_or((&dir_branch, ""));
        let bot = spec_in["bot"].as_str().unwrap_or("worker").to_string();
        let agent = spec_in["agent"].as_str().unwrap_or("").to_string();
        let model = spec_in["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(String::from);
        let mut a = Attempt {
            k,
            agent: agent.clone(),
            model: model.clone(),
            bot: bot.clone(),
            branch: branch.to_string(),
            dir: dir_rel.to_string(),
            branches,
            ..Default::default()
        };
        let id = format!("{PREFIX}{k}-{}", jc_core::ulid::new_id().to_lowercase());
        let cwd = if repos.len() == 1 {
            repos[0].1.clone()
        } else {
            sh.root.join(dir_rel)
        };
        let brief = attempt_brief(k, n, &cwd, branch, &prompt);
        let started = start_attempt(
            &sh,
            AttemptStart {
                id,
                project: project.clone(),
                card: rel.clone(),
                bot,
                model,
                agent,
                cwd,
                card_dir: card_dir.clone(),
                brief,
            },
        )
        .await;
        match started {
            Ok(info) => {
                if a.agent.is_empty() {
                    a.agent = info.agent.clone();
                }
                a.instance = Some(info.id);
            }
            Err(e) => a.error = Some(e),
        }
        attempts.push(a);
    }
    let run = Run {
        card: rel.clone(),
        status: "running".into(),
        created_ms: jc_core::event::now_ms(),
        prompt,
        attempts,
        winner: None,
    };
    let root = sh.root.clone();
    let (r3, run2) = (rel.clone(), run.clone());
    tokio::task::spawn_blocking(move || save(&root, &r3, &run2))
        .await
        .map_err(blocking_err)?
        .map_err(Error::internal)?;
    let rows: Vec<Value> = run
        .attempts
        .iter()
        .map(|a| json!({"k": a.k, "agent": a.agent, "instance": a.instance, "branch": a.branch, "error": a.error}))
        .collect();
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.bestof_started",
        json!({"n": n, "attempts": rows}),
    )])
    .await?;
    Ok(json!({"card": rel, "run": run}))
}

/// 시도 봇 하나를 띄우는 데 드는 것.
struct AttemptStart {
    id: String,
    project: String,
    card: String,
    bot: String,
    model: Option<String>,
    agent: String,
    cwd: PathBuf,
    card_dir: PathBuf,
    brief: String,
}

/// 시도 봇을 띄운다: 카드 워커와 같지만 cwd는 시도 워크트리, 카드 폴더는 함께 연다.
async fn start_attempt(
    sh: &Shared,
    a: AttemptStart,
) -> Result<crate::instances::InstanceInfo, String> {
    if !crate::access::valid_bot_name(&a.bot) || !sh.root.join("bots").join(&a.bot).is_dir() {
        return Err(format!("no such bot: {}", a.bot));
    }
    let mut spec = crate::instances::build_spec(
        &sh.root,
        a.id,
        crate::instances::Role::Worker,
        a.project,
        Some(a.card),
        &a.bot,
        a.model,
    )
    .map_err(|e| e.to_string())?;
    if !a.agent.is_empty() {
        spec.agent = jc_driver::AgentKind::parse(&a.agent).map_err(|e| e.to_string())?;
    }
    let mut add = vec![a.card_dir.clone()];
    add.extend(
        spec.add_dirs
            .iter()
            .filter(|d| !d.starts_with(&a.card_dir))
            .cloned(),
    );
    spec.add_dirs = add;
    spec.extra_brief = a.brief;
    spec.cwd = a.cwd;
    sh.instances.start(spec).await.map_err(|e| e.to_string())
}

/// 시도 하나의 diff와 크기.
fn attempt_view(root: &Path, a: &Attempt) -> Value {
    let dir = root.join(&a.dir);
    let diff = crate::diff::collect_diff(&dir, 3000);
    let (mut add, mut del, mut files) = (0u64, 0u64, 0u64);
    for l in diff.lines() {
        if l.starts_with("diff --git") || l.starts_with("?? ") {
            files += 1;
        } else if l.starts_with('+') && !l.starts_with("+++") {
            add += 1;
        } else if l.starts_with('-') && !l.starts_with("---") {
            del += 1;
        }
    }
    json!({"k": a.k, "agent": a.agent, "model": a.model, "bot": a.bot, "instance": a.instance,
           "branch": a.branch, "error": a.error, "diff": diff, "add": add, "del": del, "files": files})
}

/// `bestof.get {card}` → `{run: null | {status, created_ms, winner, attempts: [{k, agent, …, diff, add, del,
/// files, state, turns}]}}`. 끝난 비교는 diff 없이 준다.
pub async fn rpc_get(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::BEST_OF_N)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let root = sh.root.clone();
    let r2 = rel.clone();
    let got = tokio::task::spawn_blocking(move || {
        let run = load(&root, &r2)?;
        let views: Vec<Value> = if run.status == "running" {
            run.attempts
                .iter()
                .map(|a| attempt_view(&root, a))
                .collect()
        } else {
            vec![]
        };
        Some((run, views))
    })
    .await
    .map_err(blocking_err)?;
    let Some((run, views)) = got else {
        return Ok(json!({"card": rel, "run": null}));
    };
    let live = sh.instances.list().await;
    let attempts: Vec<Value> = if views.is_empty() {
        run.attempts
            .iter()
            .map(|a| json!({"k": a.k, "agent": a.agent, "model": a.model, "branch": a.branch}))
            .collect()
    } else {
        views
            .into_iter()
            .map(|mut v| {
                let info = v["instance"]
                    .as_str()
                    .and_then(|id| live.iter().find(|i| i.id == id));
                v["state"] = json!(info.map(|i| i.state.as_str()).unwrap_or("exited"));
                v["turns"] = json!(info.map(|i| i.turns).unwrap_or(0));
                v
            })
            .collect()
    };
    Ok(json!({"card": rel, "run": {
        "status": run.status, "created_ms": run.created_ms, "winner": run.winner,
        "prompt": run.prompt, "attempts": attempts,
    }}))
}

async fn stop_all(sh: &Shared, run: &Run) {
    for a in &run.attempts {
        if let Some(i) = &a.instance {
            let _ = sh.instances.stop(i).await;
        }
    }
}

/// 고른 시도를 카드 워크트리로 옮긴다(레포마다).
fn adopt(root: &Path, rel: &str, a: &Attempt) -> Result<Vec<Value>, String> {
    let dir = root.join(&a.dir);
    let (p, c) = split_card(rel).unwrap_or(("x", rel));
    let mut out = vec![];
    for (repo, path) in attempt_repos(&dir) {
        let card_wt = root.join(rel).join(&repo);
        if !card_wt.join(".git").exists() {
            return Err(format!("카드 워크트리 {repo}가 없습니다"));
        }
        let snap = snapshot(&path, &format!("jadecode 시도 {}", a.k))?;
        let dirty = !git(&card_wt, &["status", "--porcelain"])?.trim().is_empty();
        // 시도가 갈라진 뒤 카드 브랜치에 새 커밋이 있으면(카드 HEAD가 시도 끝의 조상이 아니면)
        // 깨끗해도 찍어 둔다: 되돌려 놓을 때 그 커밋을 잃지 않게.
        let card_head = git(&card_wt, &["rev-parse", "--verify", "-q", "HEAD"]).ok();
        let moved = match (&card_head, &snap.head) {
            (Some(ch), Some(ah)) => {
                git(&card_wt, &["merge-base", "--is-ancestor", ch, ah]).is_err()
            }
            (Some(_), None) => true,
            _ => false,
        };
        let mut kept = None;
        if dirty || moved {
            let before = if dirty {
                snapshot(&card_wt, "jadecode 비교 전 카드 모습")?.commit
            } else {
                card_head.clone().unwrap_or_default()
            };
            let r = format!(
                "refs/jadecode/bestof/{}/{}/before-{}",
                ref_part(p),
                ref_part(c),
                jc_core::event::now_ms()
            );
            git(&card_wt, &["update-ref", &r, &before])?;
            kept = Some(r);
        }
        if let Some(h) = &snap.head {
            git(&card_wt, &["reset", "-q", "--hard", h])?;
        }
        restore_tree(&card_wt, &snap.tree)?;
        out.push(json!({"repo": repo, "head": snap.head, "kept": kept, "card_moved": moved}));
    }
    Ok(out)
}

/// `bestof.pick {card, k}` — 시도 k를 카드의 결과로 남기고 나머지를 지운다.
pub async fn rpc_pick(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::BEST_OF_N)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let k = params
        .get("k")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| Error::invalid_params("params.k required"))? as u32;
    let Some(mut run) = load(&sh.root, &rel).filter(|r| r.status == "running") else {
        return Err(Error::refused("진행 중인 비교가 없습니다", "no_run"));
    };
    let Some(win) = run.attempts.iter().find(|a| a.k == k).cloned() else {
        return Err(Error::invalid_params(format!("시도 {k}가 없습니다")));
    };
    stop_all(&sh, &run).await;
    let root = sh.root.clone();
    let (r2, w2, run2) = (rel.clone(), win.clone(), run.clone());
    let repos = tokio::task::spawn_blocking(move || {
        let r = adopt(&root, &r2, &w2);
        if r.is_ok() {
            cleanup(&root, &run2);
        }
        r
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| Error::refused(format!("고른 결과를 옮기지 못했습니다: {e}"), "git"))?;
    run.status = "picked".into();
    run.winner = Some(k);
    let root = sh.root.clone();
    let (r3, run3) = (rel.clone(), run.clone());
    tokio::task::spawn_blocking(move || save(&root, &r3, &run3))
        .await
        .map_err(blocking_err)?
        .map_err(Error::internal)?;
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.bestof_picked",
        json!({"k": k, "agent": win.agent, "branch": win.branch, "repos": repos}),
    )])
    .await?;
    Ok(json!({"card": rel, "k": k, "agent": win.agent, "repos": repos}))
}

/// `bestof.cancel {card}` — 시도를 모두 멈추고 지운다. 카드 워크트리는 그대로다.
pub async fn rpc_cancel(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::BEST_OF_N)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let Some(mut run) = load(&sh.root, &rel).filter(|r| r.status == "running") else {
        return Err(Error::refused("진행 중인 비교가 없습니다", "no_run"));
    };
    stop_all(&sh, &run).await;
    run.status = "cancelled".into();
    let root = sh.root.clone();
    let (r2, run2) = (rel.clone(), run.clone());
    tokio::task::spawn_blocking(move || {
        cleanup(&root, &run2);
        save(&root, &r2, &run2)
    })
    .await
    .map_err(blocking_err)?
    .map_err(Error::internal)?;
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.bestof_cancelled",
        json!({"n": run.attempts.len()}),
    )])
    .await?;
    Ok(json!({"card": rel, "cancelled": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempt_ids() {
        assert!(is_attempt("bo-2-01abc"));
        assert!(!is_attempt("w-01abc"));
        let b = attempt_brief(2, 3, Path::new("/x/2/app"), "jc/c-try2", "테스트도");
        assert!(
            b.contains("시도 2/3")
                && b.contains("jc/c-try2")
                && b.contains("사람이 덧붙인 말: 테스트도")
        );
    }
}
