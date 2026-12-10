//! 워크트리 정리(`worktree_cleanup`, 다른 ADE에서 온 기능).
//!
//! 카드마다 레포 워크트리(`work/<p>/<카드>/<레포>`)를 연다. 카드가 끝나거나 카드 폴더가 지워지면
//! 워크트리가 디스크에 남는다. 여기서는 그런 것을 찾아 보여 주고 지운다.
//!
//! - 찾기(`worktrees.list`): 프로젝트의 레포 원본(`project.toml`의 `[[repos]]`, `repository/*`)마다
//!   `git worktree list`를 읽고, 카드 폴더 안의 워크트리도 훑는다. 워크스페이스의 `work/` 아래에
//!   있는 것 중에서
//!   - `done`: 카드가 끝났다(`status: done`). 나이는 카드 문서가 마지막으로 바뀐 때부터.
//!   - `missing`: 카드 문서(`task.md`)가 없다(카드 폴더를 지웠거나 옮겼다).
//!   - `gone`: git에는 적혀 있는데 폴더가 없다(정리만 하면 된다).
//!
//!   를 고른다. 봇이 떠 있는 카드는 빼고, 크기·나이·커밋하지 않은 변경(dirty)을 함께 준다.
//! - 지우기(`worktrees.clean {paths, force}`): 다시 찾은 목록에 있는 것만 지운다. 커밋하지 않은
//!   변경이 있으면 `force`가 없을 때 건너뛴다. `git worktree remove --force` 뒤 `prune`하고, 브랜치는
//!   남긴다(커밋한 일은 잃지 않는다). `worktrees.cleaned`(global)를 남긴다.
//! - 자동 정리(`worktrees.auto {days}`): N일이 지난 깨끗한 것을 한 시간마다 지운다
//!   (`.jadecode/worktree_cleanup.json`). 정하면 바로 한 번 돈다.
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고 자동 정리도 돌지 않는다.

use crate::projects::need;
use crate::rpc::Error;
use crate::server::Shared;
use jc_core::features::ids;
use jc_core::NewEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

/// 자동 정리를 살피는 간격.
const AUTO_EVERY: Duration = Duration::from_secs(3600);
/// 크기를 셀 때 보는 가장 많은 항목 수(아주 큰 폴더에서 오래 걸리지 않게).
const WALK_MAX: usize = 200_000;
const DAY_MS: u64 = 86_400_000;

/// 정리할 수 있는 워크트리 하나.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    /// 절대 경로.
    pub path: String,
    /// 워크스페이스 기준 경로.
    pub rel: String,
    /// 카드 경로(`work/<p>/<카드>`).
    pub card: String,
    pub repo: String,
    /// done | missing | gone
    pub reason: String,
    pub branch: String,
    pub bytes: u64,
    /// 마지막으로 바뀐 뒤 지난 시간.
    pub age_ms: u64,
    /// 커밋하지 않은 변경이 있다.
    pub dirty: bool,
    /// 레포 원본(알면).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cfg {
    /// 이 날수가 지난 깨끗한 워크트리를 자동으로 지운다. 없으면 끈다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_days: Option<u32>,
}

pub fn cfg_path(root: &Path) -> PathBuf {
    root.join(".jadecode").join("worktree_cleanup.json")
}

pub fn load_cfg(root: &Path) -> Cfg {
    std::fs::read_to_string(cfg_path(root))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_cfg(root: &Path, c: &Cfg) -> Result<(), Error> {
    let p = cfg_path(root);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| Error::internal(e.to_string()))?;
    }
    let tmp = p.with_extension(format!("tmp-{}", jc_core::ulid::new_id()));
    let text = serde_json::to_string_pretty(c).map_err(|e| Error::internal(e.to_string()))?;
    std::fs::write(&tmp, text).map_err(|e| Error::internal(e.to_string()))?;
    std::fs::rename(&tmp, &p).map_err(|e| Error::internal(e.to_string()))
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

fn now_ms() -> u64 {
    jc_core::event::now_ms()
}

fn mtime_ms(p: &Path) -> Option<u64> {
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

/// 폴더 크기(링크는 따라가지 않는다).
pub fn dir_size(p: &Path) -> u64 {
    let mut total = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > WALK_MAX {
                return total;
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                total += m.len();
            }
        }
    }
    total
}

/// 살펴볼 레포 원본들(있는 것만, 겹치지 않게).
fn sources(root: &Path) -> Vec<PathBuf> {
    let mut out: BTreeSet<PathBuf> = BTreeSet::new();
    if let Ok(rd) = std::fs::read_dir(root.join("work")) {
        for e in rd.flatten() {
            let p = e.file_name().to_string_lossy().to_string();
            if !e.path().is_dir() {
                continue;
            }
            for r in crate::worktree::project_repos(root, &p) {
                if let Some(src) = crate::worktree::source_of(root, &p, &r.name) {
                    out.insert(src.canonicalize().unwrap_or(src));
                }
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(root.join("repository")) {
        for e in rd.flatten() {
            let p = e.path();
            if crate::worktree::is_git_repo(&p) {
                out.insert(p.canonicalize().unwrap_or(p));
            }
        }
    }
    out.into_iter().collect()
}

/// `git worktree list --porcelain` → (경로, 브랜치).
fn listed(src: &Path) -> Vec<(PathBuf, String)> {
    let Some(text) = git(src, &["worktree", "list", "--porcelain"]) else {
        return vec![];
    };
    let mut out = vec![];
    let mut cur: Option<(PathBuf, String)> = None;
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(p) = line.strip_prefix("worktree ") {
            if let Some(c) = cur.take() {
                out.push(c);
            }
            cur = Some((PathBuf::from(p), String::new()));
        } else if let Some(b) = line.strip_prefix("branch ") {
            if let Some(c) = cur.as_mut() {
                c.1 = b.trim_start_matches("refs/heads/").to_string();
            }
        } else if line.is_empty() {
            if let Some(c) = cur.take() {
                out.push(c);
            }
        }
    }
    out
}

/// `path`가 워크스페이스의 `work/<p>/<카드>/…` 아래면 (상대 경로, 카드, 레포).
fn under_work(roots: &[PathBuf], path: &Path) -> Option<(String, String, String)> {
    for r in roots {
        if let Ok(rest) = path.strip_prefix(r) {
            let parts: Vec<String> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            if parts.len() >= 4 && parts[0] == "work" {
                let card = format!("work/{}/{}", parts[1], parts[2]);
                let repo = parts[3..].join("/");
                return Some((parts.join("/"), card, repo));
            }
        }
    }
    None
}

/// 정리할 수 있는 워크트리를 찾는다. `busy`는 봇이 떠 있는 카드(빼고 본다).
pub fn scan(root: &Path, busy: &BTreeSet<String>) -> Vec<Entry> {
    let mut roots = vec![root.to_path_buf()];
    if let Ok(c) = root.canonicalize() {
        if c != root {
            roots.push(c);
        }
    }
    // 경로 → (원본, 브랜치)
    let mut found: BTreeMap<String, (PathBuf, Option<PathBuf>, String)> = BTreeMap::new();
    for src in sources(root) {
        for (p, branch) in listed(&src) {
            if let Some((rel, _, _)) = under_work(&roots, &p) {
                found
                    .entry(rel)
                    .or_insert((p.clone(), Some(src.clone()), branch));
            }
        }
    }
    // 카드 폴더 안의 워크트리(원본이 사라졌어도 남은 것).
    if let Ok(projects) = std::fs::read_dir(root.join("work")) {
        for p in projects.flatten().filter(|e| e.path().is_dir()) {
            let Ok(cards) = std::fs::read_dir(p.path()) else {
                continue;
            };
            for c in cards.flatten().filter(|e| e.path().is_dir()) {
                let Ok(repos) = std::fs::read_dir(c.path()) else {
                    continue;
                };
                for r in repos.flatten() {
                    let wt = r.path();
                    // 워크트리의 `.git`은 파일이다(폴더면 따로 받은 레포라 건드리지 않는다).
                    if !wt.join(".git").is_file() {
                        continue;
                    }
                    if let Some((rel, _, _)) = under_work(&roots, &wt) {
                        found.entry(rel).or_insert_with(|| {
                            let branch = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"])
                                .map(|s| s.trim().to_string())
                                .unwrap_or_default();
                            (wt.clone(), None, branch)
                        });
                    }
                }
            }
        }
    }
    let now = now_ms();
    let mut out = vec![];
    for (rel, (path, source, branch)) in found {
        let Some((_, card, repo)) = under_work(&roots, &path).or_else(|| {
            let parts: Vec<&str> = rel.split('/').collect();
            (parts.len() >= 4).then(|| (rel.clone(), parts[..3].join("/"), parts[3..].join("/")))
        }) else {
            continue;
        };
        if busy.contains(&card) {
            continue;
        }
        let task = root.join(&card).join("task.md");
        let (reason, age_ms) = if !path.exists() {
            ("gone", 0)
        } else if !task.is_file() {
            (
                "missing",
                now.saturating_sub(mtime_ms(&path).unwrap_or(now)),
            )
        } else {
            let done = std::fs::read_to_string(&task)
                .ok()
                .and_then(|t| jc_core::taskmd::card_state(&t).ok())
                .is_some_and(|cs| cs.front.status == "done");
            if !done {
                continue;
            }
            ("done", now.saturating_sub(mtime_ms(&task).unwrap_or(now)))
        };
        let exists = path.exists();
        let dirty =
            exists && git(&path, &["status", "--porcelain"]).is_some_and(|s| !s.trim().is_empty());
        let source = source.or_else(|| {
            exists
                .then(|| {
                    git(
                        &path,
                        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                    )
                })
                .flatten()
                .map(|s| PathBuf::from(s.trim()))
                .and_then(|common| {
                    // `<원본>/.git` → `<원본>`.
                    if common.file_name().is_some_and(|n| n == ".git") {
                        common.parent().map(Path::to_path_buf)
                    } else {
                        Some(common)
                    }
                })
        });
        out.push(Entry {
            path: path.display().to_string(),
            rel,
            card,
            repo,
            reason: reason.into(),
            branch,
            bytes: if exists { dir_size(&path) } else { 0 },
            age_ms,
            dirty,
            source: source.map(|s| s.display().to_string()),
        });
    }
    out
}

/// 워크트리 하나를 지운다. 브랜치는 남긴다.
fn remove(root: &Path, e: &Entry) -> Result<(), String> {
    let path = PathBuf::from(&e.path);
    if let Some(src) = &e.source {
        let src = PathBuf::from(src);
        if path.exists() {
            let _ = git(
                &src,
                &["worktree", "remove", "--force", &path.display().to_string()],
            );
        }
        let _ = git(&src, &["worktree", "prune"]);
    }
    if path.exists() {
        // 원본을 모르거나 git이 지우지 못했다: 워크스페이스 `work/` 아래인 것만 직접 지운다.
        let inside = path
            .canonicalize()
            .ok()
            .zip(root.join("work").canonicalize().ok())
            .is_some_and(|(p, w)| p.starts_with(w));
        if !inside {
            return Err("워크스페이스 밖이라 지우지 않았습니다".into());
        }
        std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        if let Some(src) = &e.source {
            let _ = git(Path::new(src), &["worktree", "prune"]);
        }
    }
    Ok(())
}

async fn busy_cards(sh: &Shared) -> BTreeSet<String> {
    sh.instances
        .list()
        .await
        .into_iter()
        .filter(|i| i.state != "exited")
        .filter_map(|i| i.card)
        .collect()
}

async fn scan_now(sh: &Arc<Shared>) -> Result<Vec<Entry>, Error> {
    let busy = busy_cards(sh).await;
    let root = sh.root.clone();
    tokio::task::spawn_blocking(move || scan(&root, &busy))
        .await
        .map_err(crate::server::blocking_err)
}

fn report(root: &Path, entries: &[Entry]) -> Value {
    let total: u64 = entries.iter().map(|e| e.bytes).sum();
    json!({"entries": entries, "total_bytes": total, "auto_days": load_cfg(root).auto_days})
}

/// `worktrees.list` → `{entries, total_bytes, auto_days}`.
pub async fn rpc_list(sh: Arc<Shared>) -> Result<Value, Error> {
    need(&sh, ids::WORKTREE_CLEANUP)?;
    let entries = scan_now(&sh).await?;
    Ok(report(&sh.root, &entries))
}

/// 고른 것을 지우고 `(지운 것, 건너뛴 것, 늘어난 바이트)`.
async fn clean(
    sh: &Arc<Shared>,
    pick: impl Fn(&Entry) -> bool,
    force: bool,
    auto: bool,
) -> Result<(Vec<String>, Vec<Value>, u64), Error> {
    let entries = scan_now(sh).await?;
    let chosen: Vec<Entry> = entries.into_iter().filter(|e| pick(e)).collect();
    let root = sh.root.clone();
    let (removed, skipped, freed) = tokio::task::spawn_blocking(move || {
        let (mut removed, mut skipped, mut freed) = (vec![], vec![], 0u64);
        for e in chosen {
            if e.dirty && !force {
                skipped.push(json!({"rel": e.rel, "reason": "dirty"}));
                continue;
            }
            match remove(&root, &e) {
                Ok(()) => {
                    freed += e.bytes;
                    removed.push(e.rel.clone());
                }
                Err(why) => skipped.push(json!({"rel": e.rel, "reason": why})),
            }
        }
        (removed, skipped, freed)
    })
    .await
    .map_err(crate::server::blocking_err)?;
    if !removed.is_empty() {
        sh.append(vec![NewEvent::new(
            "global",
            "worktrees.cleaned",
            json!({"removed": removed, "freed": freed, "auto": auto}),
        )])
        .await?;
    }
    Ok((removed, skipped, freed))
}

/// `worktrees.clean {paths: [rel|abs], force?}` → `{removed, skipped, freed, entries, total_bytes, auto_days}`.
/// 목록(다시 찾은 것)에 없는 경로는 `skipped`(`not_listed`)로 돌려준다.
pub async fn rpc_clean(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::WORKTREE_CLEANUP)?;
    let want: BTreeSet<String> = params["paths"]
        .as_array()
        .ok_or_else(|| Error::invalid_params("params.paths required"))?
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let force = params["force"].as_bool() == Some(true);
    // 커밋하지 않은 변경까지 지우는 것은 관리자 연결만(자동 정리 날수와 같은 선).
    if force && !crate::access::current_is_admin() {
        return Err(Error::refused(
            "커밋하지 않은 변경도 지우기는 서버 머신의 앱에서 합니다",
            "admin_only",
        ));
    }
    let w = want.clone();
    let (removed, mut skipped, freed) = clean(
        &sh,
        move |e| w.contains(&e.rel) || w.contains(&e.path),
        force,
        false,
    )
    .await?;
    let entries = scan_now(&sh).await?;
    for p in want {
        let handled = removed
            .iter()
            .any(|r| *r == p || p.ends_with(&format!("/{r}")))
            || skipped.iter().any(|s| s["rel"] == p.as_str());
        if !handled && !entries.iter().any(|e| e.rel == p || e.path == p) {
            skipped.push(json!({"rel": p, "reason": "not_listed"}));
        }
    }
    let mut out = report(&sh.root, &entries);
    out["removed"] = json!(removed);
    out["skipped"] = json!(skipped);
    out["freed"] = json!(freed);
    Ok(out)
}

/// 자동 정리 한 번: 정한 날수가 지난 깨끗한 것. 꺼져 있으면 아무것도 하지 않는다.
pub async fn auto_pass(sh: &Arc<Shared>) -> Result<Vec<String>, Error> {
    if !sh.features.on(ids::WORKTREE_CLEANUP) {
        return Ok(vec![]);
    }
    let Some(days) = load_cfg(&sh.root).auto_days else {
        return Ok(vec![]);
    };
    let min_age = u64::from(days) * DAY_MS;
    let (removed, _, _) = clean(
        sh,
        move |e| !e.dirty && (e.reason == "gone" || e.age_ms >= min_age),
        false,
        true,
    )
    .await?;
    Ok(removed)
}

/// `worktrees.auto {days: n | null}` → 목록. 날수를 정하면 바로 한 번 돈다.
pub async fn rpc_auto(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::WORKTREE_CLEANUP)?;
    let days = match &params["days"] {
        Value::Null => None,
        v => Some(
            v.as_u64()
                .filter(|d| (1..=3650).contains(d))
                .ok_or_else(|| Error::invalid_params("days는 1~3650"))? as u32,
        ),
    };
    let mut cfg = load_cfg(&sh.root);
    cfg.auto_days = days;
    save_cfg(&sh.root, &cfg)?;
    let removed = auto_pass(&sh).await?;
    let entries = scan_now(&sh).await?;
    let mut out = report(&sh.root, &entries);
    out["removed"] = json!(removed);
    Ok(out)
}

/// 한 시간마다 자동 정리를 살핀다(깃발과 날수가 있을 때만 일한다). 깃발이 꺼져 있으면 타이머 없이
/// 켜지기를 기다린다.
pub fn spawn(sh: Arc<Shared>) {
    tokio::spawn(async move {
        let flag = &[ids::WORKTREE_CLEANUP];
        loop {
            sh.features.wait_any(flag).await;
            tokio::select! {
                _ = tokio::time::sleep(AUTO_EVERY) => {}
                _ = sh.features.wait_all_off(flag) => continue,
            }
            if let Err(e) = auto_pass(&sh).await {
                eprintln!("jadecode: 워크트리 자동 정리 실패: {}", e.message);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_work_splits_card_and_repo() {
        let r = PathBuf::from("/ws");
        let (rel, card, repo) =
            under_work(std::slice::from_ref(&r), Path::new("/ws/work/p/c1/api")).unwrap();
        assert_eq!(rel, "work/p/c1/api");
        assert_eq!(card, "work/p/c1");
        assert_eq!(repo, "api");
        assert!(under_work(std::slice::from_ref(&r), Path::new("/ws/work/p/c1")).is_none());
        assert!(under_work(std::slice::from_ref(&r), Path::new("/other/work/p/c/a")).is_none());
        assert!(under_work(
            std::slice::from_ref(&r),
            Path::new("/ws/.jadecode/attempts/p/c/1/a")
        )
        .is_none());
    }

    #[test]
    fn sizes_add_up() {
        let d = jc_core::short_temp_root("jcwts");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/x"), vec![0u8; 100]).unwrap();
        std::fs::write(d.join("a/b/y"), vec![0u8; 50]).unwrap();
        assert_eq!(dir_size(&d), 150);
    }
}
