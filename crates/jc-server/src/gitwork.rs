//! 카드 워크트리의 git 일 네 가지(다른 ADE에서 온 기능).
//!
//! - **변경 줄 메모**(`diff_notes`): 사람이 변경사항의 줄에 단 메모를 한 메시지로 묶어 카드의 봇에게
//!   보낸다(`card.notes_send`). 봇이 떠 있지 않으면 워커를 띄운다. 카드 주제에 `card.diff_notes`가 남는다.
//! - **커밋·푸시·PR**(`git_actions`): 카드 워크트리(`<카드>/<레포>`)마다 상태를 읽고(`git.status`),
//!   커밋 메시지 초안을 만들고(`git.draft`: 카드 제목과 바뀐 파일로, 또는 떠 있는 봇에게 부탁),
//!   커밋(`git.commit`)·푸시(`git.push`)하고 PR을 연다(`git.pr`: `gh`가 있으면 `gh pr create`, 없으면
//!   비교 주소를 돌려줘 브라우저로 연다).
//! - **체크포인트**(`checkpoints`): 카드의 봇이 한 턴을 끝낼 때마다(`instance.turn_end`) 워크트리를
//!   통째로(아직 git에 없는 파일까지) 커밋 객체로 찍어 `refs/jadecode/checkpoints/<p>/<카드>/<n>`에
//!   둔다. 브랜치·인덱스·작업 파일은 건드리지 않는다. 되돌리면(`checkpoints.restore`) 먼저 지금 모습을
//!   한 번 더 찍어 두고 작업 파일만 그때 모습으로 바꾼다(커밋 이력은 그대로).
//! - **CI·리뷰 되먹임**(`ci_feedback`): 카드에 PR이 붙어 있으면(`pr_links`가 남긴 값) `gh`로 검사와
//!   리뷰를 읽어, 새로 실패한 검사·바꿔 달라는 리뷰·줄 댓글을 봇에게 보낸다. 같은 것은 한 번만,
//!   저절로 보내는 것은 카드마다 [`CI_MIN_GAP`]에 한 번까지다(사람이 누르면 바로 보낸다).
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고, 턴이 끝나도 아무것도 찍지 않으며 `gh`도 부르지 않는다.

use crate::projects::{deliver_to_card, need};
use crate::rpc::Error;
use crate::server::{blocking_err, require_str, resolve_card, Shared};
use jc_core::features::ids;
use jc_core::taskmd::card_state;
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

// =====================================================================
// git 공용
// =====================================================================

/// `git -C dir args…`(환경 변수 더하기). 실패하면 stderr 첫 줄.
pub(crate) fn git_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    let out = cmd
        .output()
        .map_err(|e| format!("git을 실행하지 못했습니다: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("git 실패");
        return Err(format!("git {}: {first}", args.first().unwrap_or(&"")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_env(dir, args, &[])
}

/// 체크포인트·스냅숏 커밋을 쓰는 이름(사람 설정과 상관없이 늘 같다).
const SNAP_ID: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "jadecode"),
    ("GIT_AUTHOR_EMAIL", "jadecode@localhost"),
    ("GIT_COMMITTER_NAME", "jadecode"),
    ("GIT_COMMITTER_EMAIL", "jadecode@localhost"),
];

/// 카드 폴더 바로 아래의 git 워크트리 `(레포 이름, 경로)`(이름 순).
pub fn card_repos(root: &Path, rel: &str) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else {
        return vec![];
    };
    let mut out: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(".git").exists())
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().to_string(), p)))
        .collect();
    out.sort();
    out
}

/// `work/<p>/<카드>` → `(p, 카드)`.
pub fn split_card(rel: &str) -> Option<(&str, &str)> {
    match rel.split('/').collect::<Vec<_>>().as_slice() {
        ["work", p, c] => Some((p, c)),
        _ => None,
    }
}

/// ref 이름·폴더 이름 조각으로 쓸 수 있게 바꾼다. 서로 다른 이름이 같은 조각이 되지 않는다:
/// 영문·숫자·`-`는 그대로, `_`는 `__`, 나머지는 UTF-8 바이트마다 `_XX`(16진수)다. 빈 이름은 `_`.
pub fn ref_part(s: &str) -> String {
    if s.is_empty() {
        return "_".into();
    }
    let mut t = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            t.push(c);
        } else if c == '_' {
            t.push_str("__");
        } else {
            let mut b = [0u8; 4];
            for x in c.encode_utf8(&mut b).bytes() {
                t.push_str(&format!("_{x:02X}"));
            }
        }
    }
    t
}

/// 작업 파일을 통째로(아직 git에 없는 파일까지, 무시 목록은 빼고) 찍은 커밋.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    pub commit: String,
    pub tree: String,
    pub head: Option<String>,
}

/// 인덱스·브랜치를 건드리지 않고 지금 작업 파일을 커밋 객체로 찍는다(임시 인덱스를 쓴다).
pub fn snapshot(dir: &Path, message: &str) -> Result<Snap, String> {
    let name = format!("jc-snapshot-index-{}", jc_core::ulid::new_id());
    let idx = git(dir, &["rev-parse", "--git-path", &name])?;
    let idx = {
        let p = PathBuf::from(&idx);
        if p.is_absolute() {
            p
        } else {
            dir.join(p)
        }
    };
    let _ = std::fs::remove_file(&idx);
    let idx_s = idx.display().to_string();
    let env = [("GIT_INDEX_FILE", idx_s.as_str())];
    let head = git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).ok();
    let res = (|| {
        match &head {
            Some(h) => git_env(dir, &["read-tree", h], &env)?,
            None => git_env(dir, &["read-tree", "--empty"], &env)?,
        };
        git_env(dir, &["add", "-A"], &env)?;
        git_env(dir, &["write-tree"], &env)
    })();
    let _ = std::fs::remove_file(&idx);
    let tree = res?;
    let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
    if let Some(h) = &head {
        args.extend(["-p", h.as_str()]);
    }
    let commit = git_env(dir, &args, &SNAP_ID)?;
    Ok(Snap { commit, tree, head })
}

/// 작업 파일을 `tree`와 똑같이 만든다(무시한 파일은 둔다). 인덱스는 HEAD로 돌려 둔다(바뀐 것은 아직
/// 커밋하지 않은 변경으로 보인다).
pub fn restore_tree(dir: &Path, tree: &str) -> Result<(), String> {
    git(dir, &["read-tree", "-u", "--reset", tree])?;
    git(dir, &["clean", "-fdq"])?;
    if git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok() {
        git(dir, &["reset", "-q"])?;
    }
    Ok(())
}

/// 두 트리 사이에 바뀐 파일 수.
fn changed_files(dir: &Path, from: Option<&str>, to: &str) -> usize {
    let from = from.unwrap_or("4b825dc642cb6eb9a060e54bf8d69288fbee4904"); // 빈 트리
    git(dir, &["diff-tree", "-r", "--name-only", from, to])
        .map(|o| o.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

// =====================================================================
// 체크포인트
// =====================================================================

/// 카드 하나의 체크포인트 ref 머리.
pub fn checkpoint_base(rel: &str) -> String {
    let (p, c) = split_card(rel).unwrap_or(("x", rel));
    format!("refs/jadecode/checkpoints/{}/{}", ref_part(p), ref_part(c))
}

/// 레포마다 남겨 두는 체크포인트 수.
pub const CHECKPOINT_KEEP: usize = 50;

/// 체크포인트 하나(레포 여럿이 같은 번호를 나눈다).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkpoint {
    pub n: u64,
    pub ms: u64,
    pub label: String,
    /// `(레포, 커밋)`.
    pub repos: Vec<(String, String)>,
}

/// 한 레포의 체크포인트 `(n, 커밋, 초, 제목)`.
fn repo_checkpoints(dir: &Path, base: &str) -> Vec<(u64, String, u64, String)> {
    let fmt = "%(refname)%09%(objectname)%09%(creatordate:unix)%09%(contents:subject)";
    let out = git(
        dir,
        &[
            "for-each-ref",
            &format!("--format={fmt}"),
            &format!("{base}/"),
        ],
    )
    .unwrap_or_default();
    let mut v: Vec<(u64, String, u64, String)> = out
        .lines()
        .filter_map(|l| {
            let mut it = l.split('\t');
            let name = it.next()?;
            let sha = it.next()?.to_string();
            let secs = it.next()?.parse().unwrap_or(0);
            let subject = it.next().unwrap_or("").to_string();
            let n = name.rsplit('/').next()?.parse().ok()?;
            Some((n, sha, secs, subject))
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v
}

/// 체크포인트 제목에서 이름표만(`jadecode 체크포인트 3: 턴 2` → `턴 2`).
fn label_of(subject: &str) -> String {
    subject
        .split_once(": ")
        .map(|(_, l)| l.to_string())
        .unwrap_or_else(|| subject.to_string())
}

/// 카드의 체크포인트(새것이 앞).
pub fn list_checkpoints(root: &Path, rel: &str) -> Vec<Checkpoint> {
    let base = checkpoint_base(rel);
    let mut by_n: BTreeMap<u64, Checkpoint> = BTreeMap::new();
    for (repo, dir) in card_repos(root, rel) {
        for (n, sha, secs, subject) in repo_checkpoints(&dir, &base) {
            let c = by_n.entry(n).or_insert_with(|| Checkpoint {
                n,
                ms: secs * 1000,
                label: label_of(&subject),
                repos: vec![],
            });
            c.repos.push((repo.clone(), sha));
        }
    }
    by_n.into_values().rev().collect()
}

/// 카드의 워크트리를 찍는다. 지난 체크포인트(없으면 HEAD)와 같은 레포는 건너뛰고, 모두 같으면 `None`.
pub fn checkpoint_card(root: &Path, rel: &str, label: &str) -> Result<Option<Value>, String> {
    let repos = card_repos(root, rel);
    if repos.is_empty() {
        return Ok(None);
    }
    let base = checkpoint_base(rel);
    let existing: Vec<Vec<(u64, String, u64, String)>> = repos
        .iter()
        .map(|(_, d)| repo_checkpoints(d, &base))
        .collect();
    let n = existing
        .iter()
        .flat_map(|v| v.iter().map(|x| x.0))
        .max()
        .unwrap_or(0)
        + 1;
    let mut made = vec![];
    for ((repo, dir), old) in repos.iter().zip(&existing) {
        let snap = snapshot(dir, &format!("jadecode 체크포인트 {n}: {label}"))?;
        let last_tree = old
            .last()
            .and_then(|(_, sha, _, _)| git(dir, &["rev-parse", &format!("{sha}^{{tree}}")]).ok());
        let head_tree = snap
            .head
            .as_ref()
            .and_then(|h| git(dir, &["rev-parse", &format!("{h}^{{tree}}")]).ok());
        let same = match &last_tree {
            Some(t) => *t == snap.tree,
            None => head_tree.as_deref() == Some(snap.tree.as_str()),
        };
        if same {
            continue;
        }
        git(dir, &["update-ref", &format!("{base}/{n}"), &snap.commit])?;
        // 오래된 것은 지운다.
        if old.len() + 1 > CHECKPOINT_KEEP {
            for (m, _, _, _) in &old[..old.len() + 1 - CHECKPOINT_KEEP] {
                let _ = git(dir, &["update-ref", "-d", &format!("{base}/{m}")]);
            }
        }
        let files = changed_files(dir, head_tree.as_deref(), &snap.tree);
        made.push(json!({"repo": repo, "sha": snap.commit, "files": files}));
    }
    if made.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({"n": n, "label": label, "repos": made})))
}

/// 체크포인트 `n`의 모습으로 되돌린다. 레포마다 `n` 이하의 가장 늦은 체크포인트를 쓴다(그 번호에
/// 바뀐 것이 없던 레포). 먼저 지금 모습을 "되돌리기 전"으로 찍어 둔다.
pub fn restore_checkpoint(root: &Path, rel: &str, n: u64) -> Result<Value, String> {
    let all = list_checkpoints(root, rel);
    if !all.iter().any(|c| c.n == n) {
        return Err(format!("체크포인트 {n}이 없습니다"));
    }
    // 되돌릴 트리를 먼저 정한다: 안전 체크포인트를 찍으면 오래된 것이 지워질 수 있다(되돌리려는
    // 바로 그것일 수도 있다).
    let base = checkpoint_base(rel);
    let mut targets = vec![];
    for (repo, dir) in card_repos(root, rel) {
        let Some((m, sha, _, _)) = repo_checkpoints(&dir, &base)
            .into_iter()
            .rfind(|x| x.0 <= n)
        else {
            continue;
        };
        let tree = git(&dir, &["rev-parse", &format!("{sha}^{{tree}}")])?;
        targets.push((repo, dir, m, tree));
    }
    if targets.is_empty() {
        return Err(format!("체크포인트 {n}로 되돌릴 레포가 없습니다"));
    }
    let safety = checkpoint_card(root, rel, &format!("{n}로 되돌리기 전"))?;
    let mut restored = vec![];
    for (repo, dir, m, tree) in targets {
        restore_tree(&dir, &tree)?;
        restored.push(json!({"repo": repo, "from": m}));
    }
    Ok(json!({"n": n, "safety": safety.as_ref().map(|s| s["n"].clone()), "repos": restored}))
}

fn checkpoint_json(c: &Checkpoint) -> Value {
    json!({
        "n": c.n,
        "ms": c.ms,
        "label": c.label,
        "repos": c.repos.iter().map(|(r, s)| json!({"repo": r, "sha": s})).collect::<Vec<_>>(),
    })
}

/// 턴이 끝난 카드를 찍고 `card.checkpoint`를 남긴다(이벤트 고리가 부른다).
pub async fn on_turn_end(sh: &Arc<Shared>, topic: &str, body: &Value) {
    if !sh.features.on(ids::CHECKPOINTS) {
        return;
    }
    let Some(rel) = crate::cardmeta::card_of_topic(topic) else {
        return;
    };
    let turn = body["turn"].as_u64().unwrap_or(0);
    let inst = body["instance"].as_str().unwrap_or("").to_string();
    let label = if turn > 0 {
        format!("턴 {turn}")
    } else {
        "턴".to_string()
    };
    let root = sh.root.clone();
    let r2 = rel.clone();
    let made = tokio::task::spawn_blocking(move || checkpoint_card(&root, &r2, &label))
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();
    if let Some(mut v) = made {
        v["turn"] = json!(turn);
        v["instance"] = json!(inst);
        let _ = sh
            .append(vec![NewEvent::new(card_topic(&rel), "card.checkpoint", v)])
            .await;
    }
}

/// `checkpoints.list {card}` → `{checkpoints: [{n, ms, label, repos: [{repo, sha}]}]}`(새것이 앞).
pub async fn rpc_checkpoints_list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::CHECKPOINTS)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let root = sh.root.clone();
    let r2 = rel.clone();
    let list = tokio::task::spawn_blocking(move || list_checkpoints(&root, &r2))
        .await
        .map_err(blocking_err)?;
    Ok(json!({"card": rel, "checkpoints": list.iter().map(checkpoint_json).collect::<Vec<_>>()}))
}

/// `checkpoints.create {card, label?}` — 지금 모습을 찍는다. 바뀐 것이 없으면 `made: false`.
pub async fn rpc_checkpoints_create(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::CHECKPOINTS)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let label = params
        .get("label")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().chars().take(80).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "손으로 저장".to_string());
    let root = sh.root.clone();
    let r2 = rel.clone();
    let made = tokio::task::spawn_blocking(move || checkpoint_card(&root, &r2, &label))
        .await
        .map_err(blocking_err)?
        .map_err(|e| Error::refused(e, "git"))?;
    if let Some(v) = &made {
        sh.append(vec![NewEvent::new(
            card_topic(&rel),
            "card.checkpoint",
            v.clone(),
        )])
        .await?;
    }
    Ok(json!({"card": rel, "made": made.is_some(), "checkpoint": made}))
}

/// `checkpoints.restore {card, n}` — 그때 모습으로 되돌린다(먼저 지금 모습을 찍어 둔다).
pub async fn rpc_checkpoints_restore(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::CHECKPOINTS)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let n = params
        .get("n")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| Error::invalid_params("params.n required"))?;
    let root = sh.root.clone();
    let r2 = rel.clone();
    let v = tokio::task::spawn_blocking(move || restore_checkpoint(&root, &r2, n))
        .await
        .map_err(blocking_err)?
        .map_err(|e| Error::refused(e, "checkpoint"))?;
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.checkpoint_restored",
        v.clone(),
    )])
    .await?;
    Ok(json!({"card": rel, "restored": v}))
}

// =====================================================================
// 변경 줄 메모
// =====================================================================

/// 메모 묶음을 봇에게 보낼 글로.
pub fn notes_message(notes: &[Value]) -> String {
    let mut s = String::from(
        "[변경 줄 메모] 사람이 변경사항의 줄에 메모를 남겼다. 하나씩 보고 고쳐라. 끝나면 `report`로 알려라.\n",
    );
    for (i, n) in notes.iter().enumerate() {
        let file = n["file"].as_str().unwrap_or("");
        let line = n["line"].as_u64().unwrap_or(0);
        let side = if n["side"].as_str() == Some("old") {
            " (지운 줄)"
        } else {
            ""
        };
        s.push_str(&format!("\n{}. `{file}:{line}`{side}\n", i + 1));
        let code = n["code"].as_str().unwrap_or("").trim_end();
        if !code.is_empty() {
            s.push_str(&format!(
                "   > {}\n",
                code.chars().take(300).collect::<String>()
            ));
        }
        s.push_str(&format!(
            "   메모: {}\n",
            n["text"].as_str().unwrap_or("").trim()
        ));
    }
    s
}

/// `card.notes_send {card, notes: [{file, line, side, code, text}]}` — 한 메시지로 묶어 카드의 봇에게
/// 보낸다(떠 있지 않으면 워커를 띄운다). `{delivered, instance, count}`.
pub async fn rpc_notes_send(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::DIFF_NOTES)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let raw = params
        .get("notes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let notes: Vec<Value> = raw
        .iter()
        .filter(|n| !n["text"].as_str().unwrap_or("").trim().is_empty())
        .take(50)
        .map(|n| {
            json!({
                "file": n["file"].as_str().unwrap_or("").chars().take(300).collect::<String>(),
                "line": n["line"].as_u64().unwrap_or(0),
                "side": if n["side"].as_str() == Some("old") { "old" } else { "new" },
                "code": n["code"].as_str().unwrap_or("").chars().take(500).collect::<String>(),
                "text": n["text"].as_str().unwrap_or("").trim().chars().take(2000).collect::<String>(),
            })
        })
        .collect();
    if notes.is_empty() {
        return Err(Error::invalid_params("보낼 메모가 없습니다"));
    }
    let project = split_card(&rel).map(|x| x.0).unwrap_or("").to_string();
    let msg = notes_message(&notes);
    let (inst, delivered) = deliver_to_card(&sh, &project, &rel, None, &msg).await;
    let seqs = sh
        .append(vec![NewEvent::new(
            card_topic(&rel),
            "card.diff_notes",
            json!({"notes": notes, "count": notes.len(), "instance": inst, "delivered": delivered}),
        )])
        .await?;
    Ok(json!({"card": rel, "count": notes.len(), "instance": inst,
              "delivered": delivered, "seq": seqs.last()}))
}

// =====================================================================
// 커밋·푸시·PR
// =====================================================================

/// 원격 주소 → 웹 주소(`https://host/owner/repo`). 모르면 `None`.
pub fn web_base(remote: &str) -> Option<String> {
    let r = remote.trim().trim_end_matches('/');
    let r = r.strip_suffix(".git").unwrap_or(r);
    let (host, path) = if let Some(rest) = r
        .strip_prefix("https://")
        .or_else(|| r.strip_prefix("http://"))
    {
        let rest = rest.rsplit_once('@').map(|x| x.1).unwrap_or(rest);
        rest.split_once('/')?
    } else if let Some(rest) = r.strip_prefix("ssh://") {
        let rest = rest.rsplit_once('@').map(|x| x.1).unwrap_or(rest);
        let (h, p) = rest.split_once('/')?;
        (h.split(':').next()?, p)
    } else if let Some((user_host, p)) = r.split_once(':') {
        // scp 꼴: git@host:owner/repo
        if user_host.contains('/') {
            return None;
        }
        (
            user_host.rsplit_once('@').map(|x| x.1).unwrap_or(user_host),
            p,
        )
    } else {
        return None;
    };
    if host.is_empty()
        || !host.contains('.')
        || path.split('/').filter(|s| !s.is_empty()).count() < 2
    {
        return None;
    }
    Some(format!("https://{host}/{}", path.trim_matches('/')))
}

/// PR을 여는 웹 주소(GitLab이면 새 MR, 아니면 GitHub 비교 화면).
pub fn compare_url(web: &str, branch: &str) -> String {
    if web.contains("gitlab") {
        format!("{web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}")
    } else {
        format!("{web}/compare/{branch}?expand=1")
    }
}

/// 레포 하나의 상태.
fn repo_status(repo: &str, dir: &Path) -> Value {
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let upstream = git(
        dir,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .ok();
    let (behind, ahead) = match &upstream {
        Some(_) => git(dir, &["rev-list", "--left-right", "--count", "@{u}...HEAD"])
            .ok()
            .and_then(|o| {
                let mut it = o.split_whitespace();
                Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
            })
            .unwrap_or((0u64, 0u64)),
        None => (
            0,
            git(dir, &["rev-list", "--count", "HEAD"])
                .ok()
                .and_then(|o| o.trim().parse().ok())
                .unwrap_or(0),
        ),
    };
    let changes = git(dir, &["status", "--porcelain"])
        .map(|o| o.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    let remote = git(dir, &["remote", "get-url", "origin"]).ok();
    let web = remote.as_deref().and_then(web_base);
    let compare = web.as_deref().map(|w| compare_url(w, &branch));
    json!({
        "repo": repo,
        "branch": branch,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "changes": changes,
        "remote": remote.is_some(),
        "web": web,
        "compare_url": compare,
    })
}

/// 바뀐 파일 하나 `(상태 글자, 경로, +, −)`.
pub type Changed = (String, String, u64, u64);

/// 바뀐 파일들.
fn changed(dir: &Path) -> Vec<Changed> {
    let mut nums: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    if let Ok(o) = git(dir, &["diff", "HEAD", "--numstat"]) {
        for l in o.lines() {
            let mut it = l.split('\t');
            let a = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let d = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            if let Some(p) = it.next() {
                nums.insert(p.to_string(), (a, d));
            }
        }
    }
    git(dir, &["status", "--porcelain"])
        .unwrap_or_default()
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| {
            let code = l[..2].trim().to_string();
            let path = l[3..]
                .rsplit(" -> ")
                .next()
                .unwrap_or(&l[3..])
                .trim_matches('"')
                .to_string();
            let (a, d) = nums.get(&path).copied().unwrap_or_else(|| {
                if code == "??" {
                    let n = std::fs::read_to_string(dir.join(&path))
                        .map(|t| t.lines().count() as u64)
                        .unwrap_or(0);
                    (n, 0)
                } else {
                    (0, 0)
                }
            });
            (code, path, a, d)
        })
        .collect()
}

/// 커밋 메시지 초안: 첫 줄은 카드 제목(없으면 바뀐 파일로), 본문은 바뀐 파일 목록.
pub fn draft_message(title: &str, repos: &[(String, Vec<Changed>)]) -> String {
    let files: Vec<(String, &str, u64, u64)> = repos
        .iter()
        .flat_map(|(r, fs)| {
            fs.iter().map(move |(c, p, a, d)| {
                let shown = if repos.len() > 1 {
                    format!("{r}/{p}")
                } else {
                    p.clone()
                };
                (shown, c.as_str(), *a, *d)
            })
        })
        .collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let subject = if !title.is_empty() {
        title
    } else {
        match files.as_slice() {
            [] => "Update".to_string(),
            [(p, c, _, _)] => {
                let verb = match *c {
                    "??" | "A" => "Add",
                    "D" => "Remove",
                    _ => "Update",
                };
                format!("{verb} {p}")
            }
            many => format!("Update {} files", many.len()),
        }
    };
    let subject: String = subject.chars().take(72).collect();
    if files.is_empty() {
        return subject;
    }
    let mut s = format!("{subject}\n\n");
    for (p, _, a, d) in files.iter().take(20) {
        s.push_str(&format!("- {p} (+{a} -{d})\n"));
    }
    if files.len() > 20 {
        s.push_str(&format!("- … {} more\n", files.len() - 20));
    }
    s.trim_end().to_string()
}

pub(crate) fn card_title(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel).join("task.md"))
        .ok()
        .and_then(|c| card_state(&c).ok())
        .map(|cs| cs.front.title)
        .unwrap_or_default()
}

/// 고른 레포(`repo`가 없으면 모두).
fn pick_repos(root: &Path, rel: &str, params: &Value) -> Result<Vec<(String, PathBuf)>, Error> {
    let all = card_repos(root, rel);
    if all.is_empty() {
        return Err(Error::refused(
            "이 카드에는 git 워크트리가 없습니다(프로젝트에 레포를 붙이고 워커를 시작하면 생깁니다)",
            "no_repo",
        ));
    }
    match params
        .get("repo")
        .and_then(|v| v.as_str())
        .filter(|r| !r.is_empty())
    {
        None => Ok(all),
        Some(r) => all
            .into_iter()
            .find(|(n, _)| n == r)
            .map(|x| vec![x])
            .ok_or_else(|| Error::invalid_params(format!("no repo {r} in this card"))),
    }
}

/// `git.status {card}` → `{repos: [{repo, branch, upstream, ahead, behind, changes, remote, web, compare_url}], gh}`.
pub async fn rpc_git_status(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::GIT_ACTIONS)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let root = sh.root.clone();
    let r2 = rel.clone();
    let repos = tokio::task::spawn_blocking(move || {
        card_repos(&root, &r2)
            .iter()
            .map(|(r, d)| repo_status(r, d))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(blocking_err)?;
    let gh = gh_available().await;
    Ok(json!({"card": rel, "repos": repos, "gh": gh}))
}

/// `git.draft {card, ask_agent?}` → `{message, asked, delivered}`. `ask_agent`면 떠 있는 봇에게 초안을
/// 부탁하고(답은 대화에 온다), 늘 바뀐 파일로 만든 초안도 함께 준다.
pub async fn rpc_git_draft(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::GIT_ACTIONS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let root = sh.root.clone();
    let r2 = rel.clone();
    let message = tokio::task::spawn_blocking(move || {
        let repos: Vec<_> = card_repos(&root, &r2)
            .into_iter()
            .map(|(r, d)| (r, changed(&d)))
            .collect();
        draft_message(&card_title(&root, &r2), &repos)
    })
    .await
    .map_err(blocking_err)?;
    let mut asked = false;
    let mut delivered = false;
    if params.get("ask_agent").and_then(|v| v.as_bool()) == Some(true) {
        let live = sh.instances.list().await;
        let inst = live.iter().find(|i| {
            i.card.as_deref() == Some(rel.as_str())
                && i.state != "exited"
                && !crate::bestof::is_attempt(&i.id)
        });
        let Some(inst) = inst else {
            return Err(Error::refused(
                "이 카드에 떠 있는 봇이 없습니다",
                "no_instance",
            ));
        };
        asked = true;
        delivered = sh
            .instances
            .send(
                &inst.id,
                "[커밋 메시지] 지금 변경사항(git diff)을 보고 커밋 메시지 초안을 써서 답해라. \
                 첫 줄은 72자 이내 요약, 빈 줄, 그다음 본문. 커밋은 하지 마라.",
            )
            .await
            .is_ok();
    }
    Ok(json!({"card": rel, "message": message, "asked": asked, "delivered": delivered}))
}

/// 커밋한다. 바뀐 것이 없으면 `None`. 사람 이름이 설정돼 있지 않으면 jadecode 이름을 쓴다.
pub(crate) fn commit_repo(dir: &Path, message: &str) -> Result<Option<(String, usize)>, String> {
    let files = git(dir, &["status", "--porcelain"])?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    if files == 0 {
        return Ok(None);
    }
    git(dir, &["add", "-A"])?;
    let named = git(dir, &["config", "user.email"])
        .map(|e| !e.trim().is_empty())
        .unwrap_or(false);
    let mut args: Vec<&str> = vec![];
    if !named {
        args.extend([
            "-c",
            "user.name=jadecode",
            "-c",
            "user.email=jadecode@localhost",
        ]);
    }
    args.extend(["commit", "-q", "-m", message]);
    git(dir, &args)?;
    let sha = git(dir, &["rev-parse", "HEAD"])?;
    Ok(Some((sha, files)))
}

/// `git.commit {card, message, repo?}` — 바뀐 레포마다 모두 더해 커밋한다. `{commits: [{repo, sha, files}]}`.
pub async fn rpc_git_commit(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::GIT_ACTIONS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let message = params
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if message.is_empty() {
        return Err(Error::invalid_params("커밋 메시지가 비었습니다"));
    }
    let repos = pick_repos(&sh.root, &rel, params)?;
    let msg = message.clone();
    let commits = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
        let mut out = vec![];
        for (r, d) in repos {
            if let Some((sha, files)) = commit_repo(&d, &msg)? {
                out.push(json!({"repo": r, "sha": sha, "files": files}));
            }
        }
        Ok(out)
    })
    .await
    .map_err(blocking_err)?
    .map_err(|e| Error::refused(e, "git"))?;
    if commits.is_empty() {
        return Err(Error::refused("커밋할 변경이 없습니다", "nothing"));
    }
    let subject = message.lines().next().unwrap_or("").to_string();
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.git_committed",
        json!({"commits": commits, "message": subject}),
    )])
    .await?;
    Ok(json!({"card": rel, "commits": commits}))
}

/// `git push -u origin HEAD`(2분까지 기다린다).
async fn push_repo(dir: &Path) -> Result<String, String> {
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    git(dir, &["remote", "get-url", "origin"])
        .map_err(|_| "원격(origin)이 없습니다".to_string())?;
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["push", "-u", "origin", "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(Duration::from_secs(120), cmd.output()).await {
        Err(_) => return Err("푸시가 2분 안에 끝나지 않았습니다".into()),
        Ok(Err(e)) => return Err(e.to_string()),
        Ok(Ok(o)) => o,
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("error") || l.starts_with("fatal") || l.starts_with('!'))
            .or_else(|| err.lines().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or("푸시 실패");
        return Err(line.to_string());
    }
    Ok(branch)
}

/// `git.push {card, repo?}` → `{pushed: [{repo, branch, ok, error}]}`. 하나라도 되면 성공이다.
pub async fn rpc_git_push(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::GIT_ACTIONS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let repos = pick_repos(&sh.root, &rel, params)?;
    let mut rows = vec![];
    for (r, d) in repos {
        match push_repo(&d).await {
            Ok(branch) => rows.push(json!({"repo": r, "branch": branch, "ok": true})),
            Err(e) => rows.push(json!({"repo": r, "ok": false, "error": e})),
        }
    }
    let ok = rows.iter().any(|r| r["ok"] == true);
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.git_pushed",
        json!({"repos": rows}),
    )])
    .await?;
    if !ok {
        let e = rows
            .iter()
            .filter_map(|r| r["error"].as_str())
            .next()
            .unwrap_or("푸시 실패")
            .to_string();
        return Err(Error::refused(format!("푸시하지 못했습니다: {e}"), "push"));
    }
    Ok(json!({"card": rel, "pushed": rows}))
}

/// `gh`가 있는가(`gh --version`).
pub async fn gh_available() -> bool {
    let mut cmd = tokio::process::Command::new(crate::cardmeta::gh_bin());
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(Duration::from_secs(5), cmd.status()).await,
        Ok(Ok(s)) if s.success()
    )
}

/// `gh …`를 돌린다(`dir`에서). `gh`가 없으면 `Ok(None)`. 실패해도 출력은 준다: `(성공, stdout, stderr)`.
pub async fn gh_run(
    dir: Option<&Path>,
    args: &[&str],
) -> Result<Option<(bool, String, String)>, String> {
    let mut cmd = tokio::process::Command::new(crate::cardmeta::gh_bin());
    cmd.args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Err(_) => Err("gh가 답하지 않습니다".into()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(o)) => Ok(Some((
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        ))),
    }
}

/// `git.pr {card, title?, body?, repo?}` — 필요하면 먼저 푸시하고, `gh`가 있으면 PR을 만든다
/// (`created: true`, `pr_links`가 켜져 있으면 카드에 붙인다). 없으면 비교 주소를 준다(`created: false`).
pub async fn rpc_git_pr(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::GIT_ACTIONS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let (repo, dir) = pick_repos(&sh.root, &rel, params)?.remove(0);
    let d2 = dir.clone();
    let r2 = repo.clone();
    let st = tokio::task::spawn_blocking(move || repo_status(&r2, &d2))
        .await
        .map_err(blocking_err)?;
    if st["remote"] != true {
        return Err(Error::refused(
            "원격(origin)이 없어 PR을 열 수 없습니다",
            "no_remote",
        ));
    }
    let branch = st["branch"].as_str().unwrap_or("").to_string();
    let mut pushed = false;
    if st["upstream"].is_null() || st["ahead"].as_u64().unwrap_or(0) > 0 {
        push_repo(&dir)
            .await
            .map_err(|e| Error::refused(format!("푸시하지 못했습니다: {e}"), "push"))?;
        pushed = true;
    }
    let root = sh.root.clone();
    let r3 = rel.clone();
    let title_default = tokio::task::spawn_blocking(move || card_title(&root, &r3))
        .await
        .map_err(blocking_err)?;
    let title = params
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .unwrap_or(if title_default.is_empty() {
            branch.clone()
        } else {
            title_default
        });
    let body = params
        .get("body")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("jadecode 카드 `{rel}`에서 연 PR입니다."));
    let created = gh_run(
        Some(&dir),
        &[
            "pr", "create", "--title", &title, "--body", &body, "--head", &branch,
        ],
    )
    .await
    .map_err(|e| Error::refused(e, "gh"))?;
    let (url, made) = match created {
        None => {
            let Some(u) = st["compare_url"].as_str() else {
                return Err(Error::refused(
                    "gh가 없고 원격 주소로 PR 화면을 찾지 못했습니다",
                    "no_web",
                ));
            };
            (u.to_string(), false)
        }
        Some((ok, out, err)) => {
            let found = crate::cardmeta::find_pr_urls(&format!("{out}\n{err}"))
                .into_iter()
                .last()
                .map(|x| x.0);
            match (ok, found) {
                (_, Some(u)) => (u, true),
                (false, None) => {
                    let line = err
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("gh pr create 실패")
                        .to_string();
                    return Err(Error::refused(
                        format!("PR을 열지 못했습니다: {line}"),
                        "gh",
                    ));
                }
                (true, None) => {
                    return Err(Error::refused("gh가 PR 주소를 주지 않았습니다", "gh"));
                }
            }
        }
    };
    if made && sh.features.on(ids::PR_LINKS) {
        let _ = crate::cardmeta::attach_pr(&sh, &rel, &url).await;
    }
    sh.append(vec![NewEvent::new(
        card_topic(&rel),
        "card.git_pr",
        json!({"url": url, "created": made, "repo": repo, "branch": branch, "pushed": pushed}),
    )])
    .await?;
    Ok(json!({"card": rel, "url": url, "created": made, "pushed": pushed, "branch": branch}))
}

// =====================================================================
// CI·리뷰 되먹임
// =====================================================================

/// 저절로 보내는 되먹임 사이의 가장 짧은 간격(카드마다).
pub const CI_MIN_GAP: Duration = Duration::from_secs(600);

/// 보낸 것·마지막 결과(`.jadecode/ci_feedback.json`).
fn ci_path(root: &Path) -> PathBuf {
    root.join(".jadecode").join("ci_feedback.json")
}

fn ci_load(root: &Path) -> Value {
    std::fs::read_to_string(ci_path(root))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|v: &Value| v["cards"].is_object())
        .unwrap_or_else(|| json!({"cards": {}}))
}

fn ci_save(root: &Path, v: &Value) {
    let p = ci_path(root);
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

/// 검사 하나가 실패인가(`bucket`이 있으면 그것, 없으면 `state`).
pub fn check_failed(c: &Value) -> bool {
    match c["bucket"].as_str() {
        Some(b) => b == "fail" || b == "cancel",
        None => matches!(
            c["state"]
                .as_str()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
        ),
    }
}

/// GitHub PR 주소 → `(호스트, owner/repo, 번호)`.
pub fn gh_parts(url: &str) -> Option<(String, String, u64)> {
    let after = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let seg: Vec<&str> = after.split('/').collect();
    match seg.as_slice() {
        [host, owner, repo, "pull", n, ..] => {
            Some((host.to_string(), format!("{owner}/{repo}"), n.parse().ok()?))
        }
        _ => None,
    }
}

/// 한 번 본 결과: 검사, 리뷰 글(바꿔 달라는 리뷰·줄 댓글), 새것의 열쇠.
#[derive(Debug, Default, Clone)]
pub struct CiReport {
    pub checks: Vec<Value>,
    pub comments: Vec<Value>,
}

impl CiReport {
    /// 되먹임 거리 `(열쇠, 한 줄)`: 실패한 검사와 리뷰 글.
    pub fn items(&self) -> Vec<(String, String)> {
        let mut v = vec![];
        for c in self.checks.iter().filter(|c| check_failed(c)) {
            let name = c["name"].as_str().unwrap_or("");
            let link = c["link"].as_str().unwrap_or("");
            v.push((
                format!("check:{name}:{link}"),
                format!(
                    "- 검사 실패: {name}{}",
                    if link.is_empty() {
                        String::new()
                    } else {
                        format!(" ({link})")
                    }
                ),
            ));
        }
        for c in &self.comments {
            let who = c["author"].as_str().unwrap_or("");
            let body = c["body"].as_str().unwrap_or("").trim();
            let at = match (c["path"].as_str(), c["line"].as_u64()) {
                (Some(p), Some(l)) => format!(" `{p}:{l}`"),
                (Some(p), None) => format!(" `{p}`"),
                _ => String::new(),
            };
            let body1: String = body.chars().take(800).collect();
            v.push((
                format!("c:{}", c["key"].as_str().unwrap_or("")),
                format!("- 리뷰{at} ({who}): {body1}"),
            ));
        }
        v
    }

    pub fn json(&self) -> Value {
        let failed = self.checks.iter().filter(|c| check_failed(c)).count();
        json!({"checks": self.checks, "comments": self.comments, "failed": failed})
    }
}

/// `gh`로 PR의 검사와 리뷰를 읽는다. `gh`가 없으면 `Ok(None)`.
pub async fn ci_read(url: &str) -> Result<Option<CiReport>, String> {
    let checks = match gh_run(
        None,
        &[
            "pr",
            "checks",
            url,
            "--json",
            "name,state,bucket,link,workflow",
        ],
    )
    .await?
    {
        None => return Ok(None),
        // 실패한 검사가 있으면 gh는 0이 아닌 값으로 끝난다. 출력이 JSON이면 쓴다.
        Some((_, out, err)) => match serde_json::from_str::<Value>(out.trim()) {
            Ok(Value::Array(a)) => a,
            _ if err.contains("no checks") => vec![],
            _ => {
                return Err(err
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("gh pr checks 실패")
                    .to_string())
            }
        },
    };
    let checks: Vec<Value> = checks
        .into_iter()
        .map(|c| {
            json!({
                "name": c["name"].as_str().unwrap_or(""),
                "state": c["state"].as_str().unwrap_or(""),
                "bucket": c["bucket"].as_str().unwrap_or(""),
                "link": c["link"].as_str().unwrap_or(""),
                "workflow": c["workflow"].as_str().unwrap_or(""),
            })
        })
        .collect();
    let mut comments = vec![];
    if let Ok(Some((true, out, _))) = gh_run(None, &["pr", "view", url, "--json", "reviews"]).await
    {
        if let Ok(v) = serde_json::from_str::<Value>(out.trim()) {
            for r in v["reviews"].as_array().into_iter().flatten() {
                let state = r["state"].as_str().unwrap_or("");
                let body = r["body"].as_str().unwrap_or("").trim();
                if state != "CHANGES_REQUESTED" && (body.is_empty() || state == "APPROVED") {
                    continue;
                }
                let who = r["author"]["login"].as_str().unwrap_or("");
                let key = r["id"].as_str().map(String::from).unwrap_or_else(|| {
                    format!("{who}@{}", r["submittedAt"].as_str().unwrap_or(""))
                });
                comments.push(json!({"key": format!("r:{key}"), "author": who, "state": state,
                                     "body": if body.is_empty() { "변경을 요청했습니다" } else { body }}));
            }
        }
    }
    if let Some((host, repo, n)) = gh_parts(url) {
        let api = format!("repos/{repo}/pulls/{n}/comments");
        let mut args = vec!["api", api.as_str()];
        if host != "github.com" {
            args.extend(["--hostname", host.as_str()]);
        }
        if let Ok(Some((true, out, _))) = gh_run(None, &args).await {
            if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(out.trim()) {
                for c in a {
                    let id = c["id"].as_u64().map(|x| x.to_string()).unwrap_or_default();
                    comments.push(json!({
                        "key": format!("rc:{id}"),
                        "author": c["user"]["login"].as_str().unwrap_or(""),
                        "path": c["path"].as_str(),
                        "line": c["line"].as_u64().or_else(|| c["original_line"].as_u64()),
                        "body": c["body"].as_str().unwrap_or(""),
                    }));
                }
            }
        }
    }
    Ok(Some(CiReport { checks, comments }))
}

/// 카드의 PR을 보고, `send`면 새 되먹임을 봇에게 보낸다(`force`가 아니면 [`CI_MIN_GAP`]에 한 번).
/// `gh`가 없으면 `gh: false`.
pub async fn ci_check(
    sh: &Arc<Shared>,
    rel: &str,
    send: bool,
    force: bool,
    min_gap: Duration,
) -> Result<Value, Error> {
    let content = std::fs::read_to_string(sh.root.join(rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let pr = card_state(&content)
        .map_err(|e| Error::internal(e.to_string()))?
        .front
        .pr;
    let Some(pr) = pr else {
        return Err(Error::refused(
            "이 카드에는 PR이 없습니다(PR 연결에서 붙이세요)",
            "no_pr",
        ));
    };
    let report = match ci_read(&pr.url).await {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(json!({"card": rel, "gh": false, "pr": pr.url})),
        Err(e) => return Err(Error::refused(format!("검사를 읽지 못했습니다: {e}"), "gh")),
    };
    let now = jc_core::event::now_ms();
    let mut state = ci_load(&sh.root);
    let entry = &mut state["cards"][rel];
    if !entry.is_object() {
        *entry = json!({"sent": [], "last_sent_ms": 0});
    }
    let sent: BTreeSet<String> = entry["sent"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let items = report.items();
    let fresh: Vec<&(String, String)> = items.iter().filter(|(k, _)| !sent.contains(k)).collect();
    let last_sent = entry["last_sent_ms"].as_u64().unwrap_or(0);
    let gap_ok = force || now.saturating_sub(last_sent) >= min_gap.as_millis() as u64;
    let mut delivered = false;
    let mut instance = None;
    let mut rate_limited = false;
    if send && !fresh.is_empty() {
        if gap_ok {
            let mut msg = format!(
                "[CI·리뷰 되먹임] PR {} 에서 새로 걸린 것이다. 고치고 다시 푸시한 뒤 `report`로 알려라.\n\n",
                pr.url
            );
            for (_, line) in &fresh {
                msg.push_str(line);
                msg.push('\n');
            }
            let project = split_card(rel).map(|x| x.0).unwrap_or("").to_string();
            let (inst, ok) = deliver_to_card(sh, &project, rel, None, &msg).await;
            delivered = ok;
            instance = inst;
            let keys: Vec<String> = fresh.iter().map(|(k, _)| k.clone()).collect();
            let mut all: Vec<String> = sent.iter().cloned().collect();
            all.extend(keys.iter().cloned());
            // 너무 길어지지 않게 끝의 것만 둔다.
            let start = all.len().saturating_sub(500);
            entry["sent"] = json!(all[start..].to_vec());
            entry["last_sent_ms"] = json!(now);
            let failed: Vec<&str> = report
                .checks
                .iter()
                .filter(|c| check_failed(c))
                .filter_map(|c| c["name"].as_str())
                .collect();
            let _ = sh
                .append(vec![NewEvent::new(
                    card_topic(rel),
                    "card.ci_feedback",
                    json!({"pr": pr.url, "failed": failed, "comments": report.comments.len(),
                           "items": fresh.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>(),
                           "instance": instance, "delivered": delivered}),
                )])
                .await;
        } else {
            rate_limited = true;
        }
    }
    entry["last_check_ms"] = json!(now);
    entry["last"] = report.json();
    ci_save(&sh.root, &state);
    let mut out = report.json();
    out["card"] = json!(rel);
    out["gh"] = json!(true);
    out["pr"] = json!(pr.url);
    out["new"] = json!(fresh.len());
    out["sent"] = json!(delivered || instance.is_some());
    out["delivered"] = json!(delivered);
    out["rate_limited"] = json!(rate_limited);
    out["checked_ms"] = json!(now);
    Ok(out)
}

/// `ci.check {card, send?}` — 사람이 부르면 간격을 기다리지 않고 보낸다(`send`가 거짓이면 보기만).
pub async fn rpc_ci_check(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::CI_FEEDBACK)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let send = params
        .get("send")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    ci_check(&sh, &rel, send, true, CI_MIN_GAP).await
}

/// `ci.status {card}` — 마지막으로 본 결과(`gh`를 부르지 않는다). 본 적 없으면 `last: null`.
pub fn rpc_ci_status(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::CI_FEEDBACK)?;
    let rel = resolve_card(sh, &require_str(params, "card")?)?;
    let st = ci_load(&sh.root);
    let e = &st["cards"][&rel];
    let mut last = e["last"].clone();
    if last.is_object() {
        last["checked_ms"] = e["last_check_ms"].clone();
        last["pr"] = json!(null);
    }
    Ok(json!({"card": rel, "last": last, "last_sent_ms": e["last_sent_ms"]}))
}

/// PR이 열린 카드를 모두 보고 새 되먹임을 보낸다(이벤트 고리가 `ci_tick`마다 부른다).
pub async fn ci_poll(sh: &Arc<Shared>, min_gap: Duration) {
    if !sh.features.on(ids::CI_FEEDBACK) {
        return;
    }
    let root = sh.root.clone();
    let rows = tokio::task::spawn_blocking(move || crate::cardmeta::scan(&root))
        .await
        .unwrap_or_default();
    for (rel, _, pr) in rows {
        let Some(pr) = pr else { continue };
        if !matches!(pr.state.as_str(), "" | "open" | "draft") {
            continue;
        }
        // 사람이 멈춘 카드, 끝난 카드, 검토를 기다리는 카드, 여러 에이전트로 비교 중인 카드에는
        // 저절로 보내지 않는다(보내면 새 워커가 떠서 멈춤이 풀린다). 사람이 누르면 보낸다.
        if auto_hold(sh, &rel).await {
            continue;
        }
        match ci_check(sh, &rel, true, false, min_gap).await {
            Ok(v) if v["gh"] == false => return, // gh가 없다: 이번에는 더 묻지 않는다.
            _ => continue,
        }
    }
}

/// 저절로 되먹임을 보내지 않을 카드인가: 일시정지, 끝남, 열린 검토 질문, 진행 중인 비교.
async fn auto_hold(sh: &Arc<Shared>, rel: &str) -> bool {
    let root = sh.root.clone();
    let r = rel.to_string();
    let held = tokio::task::spawn_blocking(move || {
        let done = std::fs::read_to_string(root.join(&r).join("task.md"))
            .ok()
            .and_then(|c| card_state(&c).ok())
            .is_some_and(|cs| cs.front.status == "done");
        done || crate::agentops::paused(&root, &r).is_some() || crate::bestof::running(&root, &r)
    })
    .await
    .unwrap_or(true);
    held || (sh.features.on(ids::REVIEW_RETURN)
        && crate::projects::open_review(sh, rel).await.is_some())
}

/// 깃발이 켜졌을 때 봇 브리프에 붙는 말.
pub fn brief() -> &'static str {
    "\n\n## 변경 줄 메모·CI 되먹임\n\n\
     - 사람이 \"[변경 줄 메모]\"나 \"[CI·리뷰 되먹임]\"으로 시작하는 말을 보내면, 적힌 파일·줄·검사를 하나씩 고치고 `report`로 알려라.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_part_is_injective() {
        assert_eq!(ref_part("fix-login"), "fix-login");
        assert_ne!(ref_part("fix.login"), ref_part("fix-login"));
        assert_ne!(ref_part("a_2E"), ref_part("a."));
        assert_ne!(ref_part("가나"), ref_part("다라"));
        assert_ne!(ref_part(""), ref_part("x"));
        for s in ["a.b", "a_b", "로그인 고침", "x/y", ""] {
            let r = ref_part(s);
            assert!(r
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')));
        }
    }

    #[test]
    fn web_base_forms() {
        for (r, want) in [
            (
                "git@github.com:acme/shop.git",
                Some("https://github.com/acme/shop"),
            ),
            (
                "https://github.com/acme/shop.git",
                Some("https://github.com/acme/shop"),
            ),
            (
                "https://tok@github.com/acme/shop",
                Some("https://github.com/acme/shop"),
            ),
            (
                "ssh://git@gitlab.com:22/g/sub/p.git",
                Some("https://gitlab.com/g/sub/p"),
            ),
            ("/tmp/remote.git", None),
            ("file:///tmp/x", None),
        ] {
            assert_eq!(web_base(r).as_deref(), want, "{r}");
        }
        assert_eq!(
            compare_url("https://github.com/a/b", "jc/x"),
            "https://github.com/a/b/compare/jc/x?expand=1"
        );
        assert!(compare_url("https://gitlab.com/a/b", "jc/x").contains("merge_requests/new"));
    }

    #[test]
    fn draft_uses_title_then_files() {
        let one = vec![(
            "app".to_string(),
            vec![("M".to_string(), "src/a.rs".to_string(), 3, 1)],
        )];
        assert_eq!(
            draft_message("", &one),
            "Update src/a.rs\n\n- src/a.rs (+3 -1)"
        );
        let m = draft_message("쿠폰 중복 막기", &one);
        assert!(m.starts_with("쿠폰 중복 막기\n\n- src/a.rs"), "{m}");
        let two = vec![
            (
                "api".to_string(),
                vec![("??".to_string(), "n.rs".to_string(), 2, 0)],
            ),
            (
                "web".to_string(),
                vec![("D".to_string(), "old.ts".to_string(), 0, 9)],
            ),
        ];
        let m = draft_message("", &two);
        assert!(m.starts_with("Update 2 files"), "{m}");
        assert!(
            m.contains("- api/n.rs (+2 -0)") && m.contains("- web/old.ts (+0 -9)"),
            "{m}"
        );
        assert_eq!(draft_message("", &[]), "Update");
    }

    #[test]
    fn ci_items_and_keys() {
        let r = CiReport {
            checks: vec![
                json!({"name": "test", "bucket": "fail", "link": "https://x/1"}),
                json!({"name": "lint", "bucket": "pass", "link": ""}),
                json!({"name": "old", "state": "FAILURE"}),
            ],
            comments: vec![
                json!({"key": "rc:9", "author": "kim", "path": "a.rs", "line": 3, "body": "이름 바꿔 주세요"}),
            ],
        };
        let items = r.items();
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(items[0].0, "check:test:https://x/1");
        assert!(items[2].1.contains("`a.rs:3`") && items[2].1.contains("kim"));
        assert_eq!(r.json()["failed"], 2);
        assert_eq!(
            gh_parts("https://github.com/a/b/pull/7"),
            Some(("github.com".into(), "a/b".into(), 7))
        );
        assert!(gh_parts("https://gitlab.com/a/-/merge_requests/1").is_none());
    }

    #[test]
    fn notes_message_lists_each() {
        let m = notes_message(&[
            json!({"file": "src/a.rs", "line": 12, "side": "new", "code": "let x = 1;", "text": "이름을 바꿔요"}),
            json!({"file": "b.rs", "line": 3, "side": "old", "code": "", "text": "왜 지웠나요?"}),
        ]);
        assert!(m.starts_with("[변경 줄 메모]"));
        assert!(
            m.contains("1. `src/a.rs:12`\n   > let x = 1;\n   메모: 이름을 바꿔요"),
            "{m}"
        );
        assert!(
            m.contains("2. `b.rs:3` (지운 줄)\n   메모: 왜 지웠나요?"),
            "{m}"
        );
    }

    fn sh(dir: &Path, args: &[&str]) {
        let st = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .envs(SNAP_ID)
            .status()
            .unwrap();
        assert!(st.success(), "git {args:?}");
    }

    #[test]
    fn checkpoints_snapshot_list_and_restore() {
        let root = jc_core::short_temp_root("jcckp");
        let rel = "work/p/c1";
        let repo = root.join(rel).join("app");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "target\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-qm", "init"]);
        // 깨끗하면 찍지 않는다.
        assert!(checkpoint_card(&root, rel, "턴 1").unwrap().is_none());
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
        let c1 = checkpoint_card(&root, rel, "턴 1").unwrap().unwrap();
        assert_eq!(c1["n"], 1);
        assert_eq!(c1["repos"][0]["files"], 2);
        // 같으면 건너뛴다.
        assert!(checkpoint_card(&root, rel, "턴 2").unwrap().is_none());
        // 인덱스·브랜치는 그대로다.
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(),
            "main"
        );
        assert!(git(&repo, &["status", "--porcelain"])
            .unwrap()
            .contains("?? new.txt"));
        std::fs::write(repo.join("a.txt"), "three\n").unwrap();
        std::fs::remove_file(repo.join("new.txt")).unwrap();
        std::fs::write(repo.join("later.txt"), "x\n").unwrap();
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/keep"), "ignored\n").unwrap();
        let c2 = checkpoint_card(&root, rel, "턴 3").unwrap().unwrap();
        assert_eq!(c2["n"], 2);
        let list = list_checkpoints(&root, rel);
        assert_eq!(list.iter().map(|c| c.n).collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!(list[1].label, "턴 1");
        // 1로 되돌린다: a는 two, new.txt가 돌아오고 later.txt는 사라진다. 무시한 파일은 둔다.
        let r = restore_checkpoint(&root, rel, 1).unwrap();
        assert_eq!(r["safety"], json!(null), "지금 모습은 2와 같다: {r}");
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "two\n"
        );
        assert!(repo.join("new.txt").exists());
        assert!(!repo.join("later.txt").exists());
        assert!(repo.join("target/keep").exists());
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap(),
            "main"
        );
        // 되돌린 뒤 또 바꾸고 2로 가면 되돌리기 전 모습이 먼저 찍힌다.
        std::fs::write(repo.join("a.txt"), "four\n").unwrap();
        let r = restore_checkpoint(&root, rel, 2).unwrap();
        assert_eq!(r["safety"], 3, "{r}");
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "three\n"
        );
        assert!(restore_checkpoint(&root, rel, 99).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn commit_repo_names_itself() {
        let root = jc_core::short_temp_root("jccm");
        let repo = root.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        assert!(commit_repo(&repo, "nothing").unwrap().is_none());
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        let (sha, files) = commit_repo(&repo, "Add a\n\nbody").unwrap().unwrap();
        assert_eq!(files, 1);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), sha);
        assert_eq!(git(&repo, &["log", "-1", "--format=%s"]).unwrap(), "Add a");
        let _ = std::fs::remove_dir_all(&root);
    }
}
