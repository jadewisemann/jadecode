//! 카드 워크트리의 수명(기준 C10): 셋업 명령, 공유 경로, 정리.
//!
//! 설정은 사람만 고치는 `policy/stages.toml`에 둔다. 셋업은 명령을 돌리므로 봇이 고칠 수 있는
//! `work/` 아래(`project.toml`)에 두지 않는다(단계 종료 조건과 같은 이유).
//!
//! ```toml
//! [worktree]                           # 모든 프로젝트
//! setup = ["pnpm install", ["cargo", "fetch"]]
//! timeout_sec = 600
//! setup_required = false
//! shared = ["node_modules", ".env.local"]
//! cleanup = "on_done"                  # 또는 "never"(기본)
//! [project.api.worktree]               # 프로젝트 api에서는 적은 칸만 바꾼다
//! setup = []
//! ```
//!
//! - `setup`: 새 워크트리에서 차례로 돌린다. 항목은 인자 배열이거나 문자열이다. 문자열은 셸 규칙
//!   (`shlex`)으로 나눌 뿐 셸로 돌리지 않는다(`&&`·`|`·`$VAR`는 그대로 인자가 된다). 셸이 필요하면
//!   `["sh", "-c", "…"]`로 적는다. 환경은 도구 환경(`sys::tool_env`, API 키 없음), stdin은 비어 있고,
//!   명령마다 `timeout_sec`(기본 600초)을 넘기면 프로세스 그룹째 죽인다. 실패한 단계 뒤는 돌리지 않는다.
//!   출력은 `.jadecode/logs/worktree/<프로젝트>/<카드>/<레포>.log`에 남기고 결과는 `card.worktree_setup`.
//!   실패해도 워크트리는 지우지 않는다. `setup_required`면 워커를 띄우지 않는다(`setup_failed`).
//!   마지막 셋업이 실패한 워크트리는 다음 워커 시작 때 다시 돌린다.
//! - `shared`: 원본 체크아웃의 그 경로가 있고 git이 추적하지 않으면 워크트리에 심볼릭 링크를 건다.
//!   절대 경로, `..`, 레포 밖을 가리키는 경로는 거절한다. 이미 같은 링크면 그대로 둔다.
//!   레포의 `info/exclude`는 원본 체크아웃과 모든 워크트리가 함께 쓰므로, 원본에서 이미 무시하는
//!   경로일 때만 `/<경로>`를 더한다(`node_modules/`처럼 폴더만 맞는 규칙은 링크를 못 가린다).
//!   원본에서 무시하지 않는 경로의 링크는 워크트리에서 추적하지 않는 파일로 보인다.
//! - `cleanup = "on_done"`: 카드 상태가 `done`이 되면 레포 워크트리마다 깨끗하고(공유 링크 말고는
//!   커밋하지 않은 변경·추적하지 않는 파일이 없음) 브랜치의 커밋이 다른 브랜치나 원격에 있을 때만 지운다.
//!   아니면 남기고 `card.worktree_preserved {reason}`을 쓴다. 브랜치는 지우지 않는다.
//!   공유 경로 자리에 링크가 아닌 진짜 파일·폴더가 있으면 git이 무시하더라도 더러운 것으로 본다.
//!   워커가 살아 있어 남긴 카드(`running`)는 그 카드의 마지막 인스턴스가 끝날 때 다시 정리한다.

use crate::rpc::Error;
use crate::server::Shared;
use crate::worktree;
use jc_core::proto::body::{
    CardWorktreePreserved, CardWorktreeRemoved, CardWorktreeSetup, KeepFacts, SetupStep, SharedLink,
};
use jc_core::proto::kind as k;
use jc_core::proto::params::WorktreeCleanupRow;
use jc_core::proto::status::InstanceState;
use jc_core::proto::{CardStatus, CleanupTrigger, KeepReason, Reason};
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use jc_driver::sys;
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use crate::stages::STAGES_FILE as CONFIG_FILE;
pub const DEFAULT_TIMEOUT_SEC: u64 = 600;
/// 셋업 로그 폴더(워크스페이스 기준).
pub const LOG_DIR: &str = ".jadecode/logs/worktree";
/// `info/exclude`에 더한 줄 앞에 붙이는 표시.
const EXCLUDE_MARK: &str = "# jadecode shared";

/// 카드가 끝났을 때 워크트리를 어떻게 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cleanup {
    /// 깨끗하고 푸시·병합된 워크트리를 지운다.
    OnDone,
    /// 지우지 않는다(기본).
    #[default]
    Never,
}

/// 워크트리 설정(전역 `[worktree]` 위에 `[project.<p>.worktree]`의 칸을 덮는다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// 명령마다 인자 배열.
    pub setup: Vec<Vec<String>>,
    pub timeout_sec: u64,
    pub setup_required: bool,
    pub shared: Vec<String>,
    pub cleanup: Cleanup,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            setup: vec![],
            timeout_sec: DEFAULT_TIMEOUT_SEC,
            setup_required: false,
            shared: vec![],
            cleanup: Cleanup::Never,
        }
    }
}

/// 설정을 읽는다. 파일이 없으면 기본값(셋업·공유 없음, 정리 안 함).
pub fn load_config(root: &Path, project: &str) -> Result<Config, String> {
    match std::fs::read_to_string(root.join(CONFIG_FILE)) {
        Ok(text) => parse_config(&text, project),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{CONFIG_FILE}을 읽지 못했습니다: {e}")),
    }
}

/// `[worktree]`와 `[project.<p>.worktree]`를 읽는다. 프로젝트 쪽에 있는 칸만 전역 값을 바꾼다.
pub fn parse_config(text: &str, project: &str) -> Result<Config, String> {
    // 설정 오류 글은 사람이 읽는다. 파서 글은 그대로 붙인다.
    let t: toml::Table = text
        .parse()
        .map_err(|e| format!("{CONFIG_FILE} TOML 오류: {e}"))?;
    let mut cfg = Config::default();
    let global = t.get("worktree");
    let local = t
        .get("project")
        .and_then(|p| p.get(project))
        .and_then(|p| p.get("worktree"));
    let local_name = format!("project.{project}.worktree");
    for (where_, v) in [("worktree", global), (local_name.as_str(), local)] {
        let Some(v) = v else { continue };
        let bad = |what: String| format!("{CONFIG_FILE} · [{where_}] · {what}");
        let tb = v.as_table().ok_or_else(|| bad("표여야 합니다".into()))?;
        for (key, val) in tb {
            match key.as_str() {
                "setup" => cfg.setup = parse_setup(val).map_err(bad)?,
                "timeout_sec" => {
                    cfg.timeout_sec = val
                        .as_integer()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| bad("timeout_sec: 1 이상의 정수여야 합니다".into()))?
                        as u64
                }
                "setup_required" => {
                    cfg.setup_required = val
                        .as_bool()
                        .ok_or_else(|| bad("setup_required: true나 false여야 합니다".into()))?
                }
                "shared" => {
                    let items = val
                        .as_array()
                        .ok_or_else(|| bad("shared: 경로의 배열이어야 합니다".into()))?;
                    cfg.shared = items
                        .iter()
                        .map(|it| {
                            it.as_str()
                                .map(str::to_string)
                                .ok_or_else(|| bad(format!("shared 항목은 글이어야 합니다: {it}")))
                        })
                        .collect::<Result<_, _>>()?;
                }
                "cleanup" => {
                    cfg.cleanup = match val.as_str() {
                        Some("on_done") => Cleanup::OnDone,
                        Some("never") => Cleanup::Never,
                        _ => return Err(bad("cleanup: \"on_done\"이나 \"never\"여야 합니다".into())),
                    }
                }
                other => {
                    return Err(bad(format!(
                        "모르는 칸입니다: {other} (setup·timeout_sec·setup_required·shared·cleanup 중 하나)"
                    )))
                }
            }
        }
    }
    Ok(cfg)
}

/// 셋업 목록: 항목마다 인자 배열 또는 문자열(셸 규칙으로 나눈다, 셸로 돌리지 않는다).
fn parse_setup(v: &toml::Value) -> Result<Vec<Vec<String>>, String> {
    let items = v
        .as_array()
        .ok_or_else(|| "setup: 명령의 배열이어야 합니다".to_string())?;
    items
        .iter()
        .map(|it| {
            let argv = match it {
                toml::Value::String(s) => shlex::split(s)
                    .ok_or_else(|| format!("setup 명령의 따옴표 짝이 맞지 않습니다: {s:?}"))?,
                toml::Value::Array(a) => a
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("setup 인자는 글이어야 합니다: {x}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err(format!("setup 항목은 글이나 배열이어야 합니다: {it}")),
            };
            if argv.first().is_none_or(|a| a.is_empty()) || argv.iter().any(|a| a.contains('\0')) {
                return Err(format!("setup 명령이 비었거나 NUL 바이트가 있습니다: {it}"));
            }
            Ok(argv)
        })
        .collect()
}

/// 사람이 읽는 명령 한 줄.
pub fn display_cmd(argv: &[String]) -> String {
    shlex::try_join(argv.iter().map(String::as_str)).unwrap_or_else(|_| argv.join(" "))
}

// ---------- git ----------

fn git_out(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 워크트리들이 함께 쓰는 git 폴더(원본 체크아웃의 `.git`).
fn common_dir(wt: &Path) -> Result<PathBuf, String> {
    let s = git_out(
        wt,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(PathBuf::from(s.trim()))
}

// ---------- 공유 경로 ----------

/// 공유 경로 검사: 상대 경로이고 `..`·`.`·`.git`이 없어야 한다.
pub fn check_shared_path(p: &str) -> Result<(), String> {
    if p.is_empty() || p.contains('\0') {
        return Err("empty path".into());
    }
    let path = Path::new(p);
    if path.is_absolute() {
        return Err("absolute paths are refused".into());
    }
    for c in path.components() {
        match c {
            Component::Normal(s) if s != ".git" => {}
            Component::Normal(_) => return Err(".git is refused".into()),
            Component::ParentDir => return Err(".. is refused".into()),
            _ => return Err(format!("only plain relative paths are allowed: {p}")),
        }
    }
    Ok(())
}

/// 이미 있는 가장 가까운 조상을 정규화해 `base` 안에 있는지 본다(조상 링크로 밖을 가리키는 것 막기).
fn inside(base: &Path, p: &Path) -> bool {
    let Ok(base) = base.canonicalize() else {
        return false;
    };
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(c) = cur.canonicalize() {
            return c.starts_with(&base);
        }
        if !cur.pop() {
            return false;
        }
    }
}

/// 원본 체크아웃(`src`)의 공유 경로를 워크트리(`wt`)에 심볼릭 링크로 건다. 여러 번 불러도 같다.
pub fn link_shared(src: &Path, wt: &Path, paths: &[String]) -> Vec<SharedLink> {
    paths
        .iter()
        .map(|p| {
            let (ok, detail, code) = match link_one(src, wt, p) {
                Ok(d) => (true, d, None),
                Err((c, d)) => (false, d, Some(c.to_string())),
            };
            SharedLink {
                path: p.clone(),
                ok,
                detail,
                code,
            }
        })
        .collect()
}

/// 링크를 걸지 못한 까닭의 이름(`SharedLink.code`). 화면 글은 클라이언트가 만든다.
pub mod link_code {
    pub const REFUSED_PATH: &str = "refused_path";
    pub const NOT_IN_MAIN: &str = "not_in_main";
    pub const OUTSIDE_REPO: &str = "outside_repo";
    pub const TRACKED: &str = "tracked";
    pub const OUTSIDE_WORKTREE: &str = "outside_worktree";
    pub const EXISTS: &str = "exists";
    pub const NO_MAIN: &str = "no_main";
    pub const IO: &str = "io";
}

fn link_one(src: &Path, wt: &Path, p: &str) -> Result<String, (&'static str, String)> {
    use link_code as c;
    let io = |e: String| (c::IO, e);
    check_shared_path(p).map_err(|e| (c::REFUSED_PATH, e))?;
    let from = src.join(p);
    if std::fs::symlink_metadata(&from).is_err() {
        return Err((c::NOT_IN_MAIN, "not in the main checkout".into()));
    }
    // 링크된 원본도 레포 안이어야 한다.
    let from = from
        .canonicalize()
        .map_err(|e| io(format!("cannot resolve: {e}")))?;
    let src_c = src.canonicalize().map_err(|e| io(format!("{e}")))?;
    if !from.starts_with(&src_c) || from == src_c {
        return Err((c::OUTSIDE_REPO, "resolves outside the repository".into()));
    }
    let tracked = git_out(src, &["ls-files", "-z", "--", p]).map_err(io)?;
    if !tracked.is_empty() {
        return Err((
            c::TRACKED,
            "tracked by git (only untracked paths are shared)".into(),
        ));
    }
    let to = wt.join(p);
    if !inside(wt, to.parent().unwrap_or(wt)) {
        return Err((c::OUTSIDE_WORKTREE, "resolves outside the worktree".into()));
    }
    if let Ok(m) = std::fs::symlink_metadata(&to) {
        if m.file_type().is_symlink() && std::fs::read_link(&to).ok().as_deref() == Some(&from) {
            exclude_if_ignored(src, wt, p).map_err(io)?;
            return Ok("already linked".into());
        }
        return Err((c::EXISTS, "already exists in the worktree".into()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io(format!("mkdir: {e}")))?;
    }
    std::os::unix::fs::symlink(&from, &to).map_err(|e| io(format!("symlink: {e}")))?;
    exclude_if_ignored(src, wt, p).map_err(io)?;
    Ok("linked".into())
}

/// 원본 체크아웃이 이미 무시하는 경로면 공통 `info/exclude`에 더한다. 원본의 `git status`는
/// 바뀌지 않고, 워크트리의 링크는 추적하지 않는 파일로 보이거나 `git add -A`로 커밋되지 않는다.
fn exclude_if_ignored(src: &Path, wt: &Path, p: &str) -> Result<(), String> {
    let ignored = Command::new("git")
        .arg("-C")
        .arg(src)
        .args(["check-ignore", "-q", "--", p])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ignored {
        add_exclude(wt, p)?;
    }
    Ok(())
}

/// 레포의 `info/exclude`에 `/<p>`를 더한다(없을 때만).
fn add_exclude(wt: &Path, p: &str) -> Result<(), String> {
    let info = common_dir(wt)?.join("info");
    std::fs::create_dir_all(&info).map_err(|e| format!("exclude: {e}"))?;
    let file = info.join("exclude");
    let line = format!("/{p}");
    let cur = std::fs::read_to_string(&file).unwrap_or_default();
    if cur.lines().any(|l| l.trim() == line) {
        return Ok(());
    }
    let mut next = cur;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&format!("{EXCLUDE_MARK}\n{line}\n"));
    std::fs::write(&file, next).map_err(|e| format!("exclude: {e}"))
}

/// 공통 `info/exclude`에 이 서버가 더한 경로들(설정에서 빠진 옛 공유 경로도 본다).
fn marked_excludes(wt: &Path) -> Vec<String> {
    let Ok(dir) = common_dir(wt) else {
        return vec![];
    };
    let text = std::fs::read_to_string(dir.join("info/exclude")).unwrap_or_default();
    let mut out = vec![];
    let mut marked = false;
    for l in text.lines() {
        if l.trim() == EXCLUDE_MARK {
            marked = true;
            continue;
        }
        if std::mem::take(&mut marked) {
            if let Some(p) = l.trim().strip_prefix('/') {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// 공유 경로 자리에 링크가 아닌 진짜 파일·폴더가 있는 경로들. git이 무시해도 일이 들어 있을 수 있다.
pub fn shared_not_links(wt: &Path, shared: &[String]) -> Vec<String> {
    let mut all: Vec<String> = shared
        .iter()
        .map(|s| s.trim_end_matches('/').to_string())
        .collect();
    for m in marked_excludes(wt) {
        if !all.contains(&m) {
            all.push(m);
        }
    }
    all.into_iter()
        .filter(|p| check_shared_path(p).is_ok())
        .filter(|p| {
            std::fs::symlink_metadata(wt.join(p)).is_ok_and(|m| !m.file_type().is_symlink())
        })
        .collect()
}

// ---------- 셋업 ----------

/// 셋업 로그 파일(워크스페이스 기준 경로).
pub fn log_rel(card_rel: &str, repo: &str) -> String {
    let tail = card_rel.strip_prefix("work/").unwrap_or(card_rel);
    format!("{LOG_DIR}/{tail}/{repo}.log")
}

/// 셋업 명령을 차례로 돌린다. 실패한 단계에서 멈춘다. 로그는 매번 새로 쓴다(명령이 없으면 쓰지 않고 `""`).
/// 명령의 출력은 파이프가 아니라 로그 파일로 바로 간다(뒤에 남은 자손이 파이프를 쥐고 있어도 멈추지 않는다).
pub async fn run_setup(
    root: &Path,
    card_rel: &str,
    repo: &str,
    wt: &Path,
    cfg: &Config,
) -> (bool, Vec<SetupStep>, String) {
    if cfg.setup.is_empty() {
        return (true, vec![], String::new());
    }
    let log = log_rel(card_rel, repo);
    let path = root.join(&log);
    let mut file = open_log(&path);
    let mut steps = vec![];
    let mut ok = true;
    let env = sys::tool_env(sys::parent_env(), &BTreeMap::new());
    for argv in &cfg.setup {
        let cmd = display_cmd(argv);
        write_log(&mut file, &format!("$ {cmd}\n"));
        let t0 = Instant::now();
        let (code, detail, error_kind) =
            run_step(argv, wt, cfg.timeout_sec, &env, file.as_ref()).await;
        let ms = t0.elapsed().as_millis() as u64;
        write_log(&mut file, &format!("\n[{detail}, {ms} ms]\n\n"));
        let passed = code == Some(0);
        steps.push(SetupStep {
            cmd,
            exit_code: code,
            ms,
            detail,
            error_kind,
        });
        if !passed {
            ok = false;
            break;
        }
    }
    (ok, steps, log)
}

/// 로그 파일을 비우고 덧붙이기로 연다. 열지 못하면 출력은 버린다.
fn open_log(path: &Path) -> Option<std::fs::File> {
    let opened = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(path, ""))
        .and_then(|_| std::fs::OpenOptions::new().append(true).open(path));
    match opened {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("jadecode: 셋업 로그를 쓰지 못했다 {}: {e}", path.display());
            None
        }
    }
}

fn write_log(file: &mut Option<std::fs::File>, text: &str) {
    use std::io::Write;
    if let Some(f) = file {
        let _ = f.write_all(text.as_bytes());
    }
}

/// 명령 하나: (종료 코드, 설명, io 오류 종류). 출력은 `out`(로그)으로 간다. 시간을 넘기면 그룹째 죽이고,
/// 제때 끝났어도 그룹에 남은 자손(배경 프로세스)을 죽인다.
async fn run_step(
    argv: &[String],
    dir: &Path,
    timeout_sec: u64,
    env: &BTreeMap<String, String>,
    out: Option<&std::fs::File>,
) -> (Option<i32>, String, Option<String>) {
    let mut std_cmd = sys::isolated_command(&argv[0], &argv[1..], Some(dir), env, Stdio::null());
    let pipes = out.and_then(|f| Some((f.try_clone().ok()?, f.try_clone().ok()?)));
    match pipes {
        Some((o, e)) => std_cmd.stdout(o).stderr(e),
        None => std_cmd.stdout(Stdio::null()).stderr(Stdio::null()),
    };
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                None,
                format!("failed to start: {e}"),
                Some(jc_core::text::io_kind(&e)),
            )
        }
    };
    let pid = child.id();
    let waited = tokio::time::timeout(Duration::from_secs(timeout_sec), child.wait()).await;
    if let Some(p) = pid {
        sys::kill_group(p as i32, libc::SIGKILL);
    }
    match waited {
        Ok(Ok(st)) => match st.code() {
            Some(c) => (Some(c), format!("exit {c}"), None),
            None => (None, "killed by signal".to_string(), None),
        },
        Ok(Err(e)) => (
            None,
            format!("wait failed: {e}"),
            Some(jc_core::text::io_kind(&e)),
        ),
        Err(_) => {
            let _ = child.wait().await;
            (None, format!("timed out after {timeout_sec}s"), None)
        }
    }
}

// ---------- 정리 ----------

/// 정리 판단. 지울 수 있으면 `Ok(())`, 아니면 (이유, 설명, 자세한 칸).
pub fn check_clean(wt: &Path, shared: &[String]) -> Result<(), (KeepReason, String, KeepFacts)> {
    let err = |e: String| (KeepReason::Error, e, KeepFacts::default());
    let real = shared_not_links(wt, shared);
    if !real.is_empty() {
        return Err((
            KeepReason::Dirty,
            format!(
                "shared path is a real file or folder here, not the link: {}",
                real.join(", ")
            ),
            KeepFacts {
                shared_not_link: real,
                ..Default::default()
            },
        ));
    }
    let out = git_out(
        wt,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .map_err(err)?;
    let changed = dirty_paths(&out, |p| is_shared_link(wt, shared, p));
    if !changed.is_empty() {
        let n = changed.len();
        let mut list: Vec<&str> = changed.iter().take(3).map(String::as_str).collect();
        if n > 3 {
            list.push("…");
        }
        let what = if n == 1 { "file" } else { "files" };
        return Err((
            KeepReason::Dirty,
            format!("{n} uncommitted or untracked {what}: {}", list.join(", ")),
            KeepFacts {
                files: changed.iter().take(3).cloned().collect(),
                count: n as u64,
                ..Default::default()
            },
        ));
    }
    let branch = git_out(wt, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    // 이 브랜치 말고 다른 브랜치·원격 어디에도 없는 커밋 수.
    let mut args = vec!["rev-list", "--count", "HEAD", "--not"];
    let exclude = format!("--exclude={branch}");
    if !branch.is_empty() {
        args.push(&exclude);
    }
    args.extend(["--branches", "--remotes"]);
    let n: u64 = git_out(wt, &args)
        .map_err(err)?
        .trim()
        .parse()
        .map_err(|e| err(format!("rev-list: {e}")))?;
    if n > 0 {
        let what = if n == 1 { "commit" } else { "commits" };
        let on = if branch.is_empty() {
            "detached HEAD"
        } else {
            &branch
        };
        return Err((
            KeepReason::Unpushed,
            format!("{n} {what} on {on} not pushed or merged"),
            KeepFacts {
                branch: (!branch.is_empty()).then(|| branch.clone()),
                commits: n,
                ..Default::default()
            },
        ));
    }
    Ok(())
}

/// `git status --porcelain=v1 -z` 줄에서 바뀐 경로들(`skip`이 참인 것은 뺀다).
pub fn dirty_paths(porcelain: &str, skip: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = vec![];
    let mut it = porcelain.split('\0').filter(|s| !s.is_empty());
    while let Some(rec) = it.next() {
        if rec.len() < 4 {
            continue;
        }
        let (xy, path) = (&rec[..2], &rec[3..]);
        // 이름 바꿈·복사는 뒤에 옛 이름이 한 칸 더 온다.
        if xy.contains('R') || xy.contains('C') {
            it.next();
        }
        let path = path.trim_end_matches('/');
        if !skip(path) {
            out.push(path.to_string());
        }
    }
    out
}

/// 워크트리의 그 경로가 공유 경로의 심볼릭 링크인가.
fn is_shared_link(wt: &Path, shared: &[String], p: &str) -> bool {
    shared.iter().any(|s| s.trim_end_matches('/') == p)
        && std::fs::symlink_metadata(wt.join(p)).is_ok_and(|m| m.file_type().is_symlink())
}

/// 워크트리를 지운다: 공유 링크를 걷고 `git worktree remove`(강제면 `--force`) 뒤 `prune`.
/// git이 거절하면 걷은 링크를 다시 건다.
pub fn remove(wt: &Path, shared: &[String], force: bool) -> Result<(), String> {
    let common = common_dir(wt)?;
    let mut unlinked: Vec<(PathBuf, PathBuf)> = vec![];
    let relink = |links: &[(PathBuf, PathBuf)]| {
        for (p, target) in links {
            let _ = std::os::unix::fs::symlink(target, p);
        }
    };
    for s in shared {
        if check_shared_path(s).is_err() {
            continue;
        }
        let p = wt.join(s);
        if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        let target = std::fs::read_link(&p).map_err(|e| format!("readlink {s}: {e}"));
        let res = target.and_then(|t| {
            std::fs::remove_file(&p)
                .map(|_| t)
                .map_err(|e| format!("unlink {s}: {e}"))
        });
        match res {
            Ok(t) => unlinked.push((p, t)),
            Err(e) => {
                relink(&unlinked);
                return Err(e);
            }
        }
    }
    let wt_s = wt.display().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&wt_s);
    if let Err(e) = git_out(&common, &args) {
        relink(&unlinked);
        return Err(e);
    }
    git_out(&common, &["worktree", "prune"])?;
    Ok(())
}

// ---------- 서버 쪽(이벤트·잠금) ----------

/// 카드마다 하나씩: 셋업과 정리가 겹치지 않게. 키는 카드 폴더의 절대 경로다(한 프로세스에 서버가 여럿일 수 있다).
fn card_lock(root: &Path, rel: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut m = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.entry(root.join(rel)).or_default().clone()
}

/// 이 레포의 마지막 셋업이 실패했나(색인).
fn last_setup_failed(root: &Path, rel: &str, repo: &str) -> bool {
    let Ok(conn) = jc_core::index::open_index_ro(root) else {
        return false;
    };
    let ok: Option<Option<bool>> = conn
        .query_row(
            "SELECT json_extract(line, '$.body.ok') FROM events
             WHERE topic = ?1 AND kind = ?2 AND json_extract(line, '$.body.repo') = ?3
             ORDER BY seq DESC LIMIT 1",
            rusqlite::params![card_topic(rel), k::CARD_WORKTREE_SETUP, repo],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    ok == Some(Some(false))
}

/// 워커를 띄우기 전에 카드 워크트리를 열고 준비한다. 새로 만든 워크트리(또는 마지막 셋업이 실패한
/// 워크트리)면 셋업 명령을 돌리고 `card.worktree_setup`을 남긴다. 공유 링크는 매번 확인한다.
/// `setup_required`인데 셋업이 실패하면 `setup_failed`로 거절한다(워크트리는 남긴다).
pub async fn prepare_card(sh: &Shared, rel: &str) -> Result<(), Error> {
    let lock = card_lock(&sh.root, rel);
    let _g = lock.lock().await;
    let project = jc_core::topic::project_of_rel(rel).to_string();
    let cfg = load_config(&sh.root, &project).map_err(|e| Error::refused(e, Reason::ExitConfig))?;
    let (root, r) = (sh.root.clone(), rel.to_string());
    let opened = tokio::task::spawn_blocking(move || worktree::open_card(&root, &r))
        .await
        .map_err(|e| Error::internal(e.to_string()))?;
    let mut failed = vec![];
    // 거절 `data`에 실을 첫 실패(레포, 로그).
    let mut first_failed: Option<(String, String)> = None;
    for (repo, res) in opened {
        let o = match res {
            Ok(o) => o,
            Err(e) => {
                eprintln!("jadecode: {rel} 레포 {repo} 워크트리를 열지 못했다: {e}");
                continue;
            }
        };
        let shared = if cfg.shared.is_empty() {
            vec![]
        } else {
            let (root, project, repo2, wt, paths) = (
                sh.root.clone(),
                project.clone(),
                repo.clone(),
                o.path.clone(),
                cfg.shared.clone(),
            );
            tokio::task::spawn_blocking(move || {
                match worktree::source_of(&root, &project, &repo2) {
                    Some(src) => link_shared(&src, &wt, &paths),
                    None => paths
                        .iter()
                        .map(|p| SharedLink {
                            path: p.clone(),
                            ok: false,
                            detail: "main checkout not found".into(),
                            code: Some(link_code::NO_MAIN.into()),
                        })
                        .collect(),
                }
            })
            .await
            .map_err(|e| Error::internal(e.to_string()))?
        };
        let retry = !o.created && !cfg.setup.is_empty() && {
            let (root, r, rp) = (sh.root.clone(), rel.to_string(), repo.clone());
            tokio::task::spawn_blocking(move || last_setup_failed(&root, &r, &rp))
                .await
                .unwrap_or(false)
        };
        if !(o.created || retry) || (cfg.setup.is_empty() && shared.is_empty()) {
            continue;
        }
        let (ok, steps, log) = run_setup(&sh.root, rel, &repo, &o.path, &cfg).await;
        sh.append(vec![NewEvent::typed(
            card_topic(rel),
            &CardWorktreeSetup {
                repo: repo.clone(),
                ok,
                required: cfg.setup_required,
                steps: steps.clone(),
                shared,
                log: log.clone(),
            },
        )])
        .await?;
        if !ok {
            let why = steps
                .last()
                .map(|s| format!("`{}`: {}", s.cmd, s.detail))
                .unwrap_or_default();
            failed.push(format!("{repo} {why} (log {log})"));
            first_failed.get_or_insert_with(|| (repo.clone(), log.clone()));
        }
    }
    if cfg.setup_required && !failed.is_empty() {
        let (repo, log) = first_failed.unwrap_or_default();
        return Err(Error::refused_with(
            format!(
                "worktree setup failed and setup_required is set: {}",
                failed.join("; ")
            ),
            Reason::SetupFailed,
            crate::server::refusal_data(&[("repo", &repo), ("log", &log)]),
        ));
    }
    Ok(())
}

/// 카드의 레포 워크트리를 정리한다. 지우거나 남긴 레포마다 이벤트를 쓴다.
/// `force`(사람만)는 더러움·푸시 안 됨을 무시한다. 살아 있는 인스턴스가 있으면 언제나 남긴다.
pub async fn cleanup_card(
    sh: &Shared,
    rel: &str,
    force: bool,
    trigger: CleanupTrigger,
) -> Result<Vec<WorktreeCleanupRow>, Error> {
    let lock = card_lock(&sh.root, rel);
    let _g = lock.lock().await;
    let project = jc_core::topic::project_of_rel(rel).to_string();
    let cfg = load_config(&sh.root, &project).map_err(|e| Error::refused(e, Reason::ExitConfig))?;
    let running = sh
        .instances
        .list()
        .await
        .into_iter()
        .any(|i| i.card.as_deref() == Some(rel) && i.state != InstanceState::Exited);
    let (root, r, shared) = (sh.root.clone(), rel.to_string(), cfg.shared.clone());
    let rows = tokio::task::spawn_blocking(move || {
        worktree::card_repos(&root, &r)
            .into_iter()
            .map(|repo| decide(&root.join(&r).join(&repo), repo, &shared, force, running))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| Error::internal(e.to_string()))?;
    let topic = card_topic(rel);
    let mut events = vec![];
    for row in &rows {
        let path = format!("{rel}/{}", row.repo);
        if row.removed {
            events.push(NewEvent::typed(
                topic.clone(),
                &CardWorktreeRemoved {
                    repo: row.repo.clone(),
                    path,
                    forced: force,
                    trigger,
                },
            ));
        } else if let Some(reason) = row.reason {
            events.push(NewEvent::typed(
                topic.clone(),
                &CardWorktreePreserved {
                    repo: row.repo.clone(),
                    path,
                    reason,
                    detail: row.detail.clone(),
                    trigger,
                    facts: row.facts.clone(),
                },
            ));
        }
    }
    if !events.is_empty() {
        sh.append(events).await?;
    }
    Ok(rows)
}

/// 레포 하나: 지우거나 남길 이유를 정한다.
fn decide(
    wt: &Path,
    repo: String,
    shared: &[String],
    force: bool,
    running: bool,
) -> WorktreeCleanupRow {
    let row = |removed, reason, detail: String| WorktreeCleanupRow {
        repo: repo.clone(),
        removed,
        reason,
        detail,
        facts: KeepFacts::default(),
    };
    if !worktree::is_git_repo(wt) {
        return row(false, None, "no worktree".into());
    }
    if running {
        return row(
            false,
            Some(KeepReason::Running),
            "an instance is still running on this card; stop it first".into(),
        );
    }
    // 강제는 더러움·푸시 안 됨만 넘는다. git으로 확인하지 못했으면 지우지 않는다.
    if let Err((reason, detail, facts)) = check_clean(wt, shared) {
        if !force || reason == KeepReason::Error {
            return WorktreeCleanupRow {
                facts,
                ..row(false, Some(reason), detail)
            };
        }
    }
    match remove(wt, shared, force) {
        Ok(()) => row(true, None, "removed".into()),
        Err(e) => row(false, Some(KeepReason::Error), e),
    }
}

/// 카드가 `done`이 되면(`card.status_changed`, 파일을 고쳐 `card.reconciled`) 설정이 `on_done`일 때
/// 워크트리를 정리한다. 워커가 살아 있어 남긴(`running`) `done` 카드는 그 카드의 인스턴스가 끝날 때
/// (`instance.exited`) 다시 정리한다. head 알림을 따라가며 새 이벤트만 본다.
pub fn spawn_done_watch(sh: Arc<Shared>, from: u64) {
    tokio::spawn(async move {
        let mut head = sh.head.clone();
        let mut cursor = from;
        loop {
            let to = *head.borrow_and_update();
            if to > cursor {
                done_step(&sh, cursor, to).await;
                cursor = to;
            }
            if head.changed().await.is_err() {
                return;
            }
        }
    });
}

/// `(from, to]`의 새 이벤트로 정리할 카드를 찾아 정리한다.
async fn done_step(sh: &Arc<Shared>, from: u64, to: u64) {
    let root = sh.root.clone();
    let done = tokio::task::spawn_blocking(move || {
        let mut cards = done_cards(&root, from, to);
        for c in retry_cards(&root, from, to) {
            if !cards.contains(&c) {
                cards.push(c);
            }
        }
        cards
    })
    .await
    .unwrap_or_default();
    for rel in done {
        let project = jc_core::topic::project_of_rel(&rel).to_string();
        match load_config(&sh.root, &project) {
            Ok(c) if c.cleanup == Cleanup::OnDone => {}
            Ok(_) => continue,
            Err(e) => {
                eprintln!("jadecode: {rel} 워크트리 정리를 건너뛴다: {e}");
                continue;
            }
        }
        if let Err(e) = cleanup_card(sh, &rel, false, CleanupTrigger::Done).await {
            eprintln!("jadecode: {rel} 워크트리 정리 실패: {e:?}");
        }
    }
}

/// `(from, to]` 사이에 `done`이 된 카드들(순서대로, 겹치지 않게). 이미 `done`인 카드를 고친 것은 뺀다.
fn done_cards(root: &Path, from: u64, to: u64) -> Vec<String> {
    let Ok(conn) = jc_core::index::open_index_ro(root) else {
        return vec![];
    };
    let done = CardStatus::Done.as_str();
    let Ok(mut st) = conn.prepare(
        "SELECT topic FROM events WHERE seq > ?1 AND seq <= ?2
           AND ((kind = ?3 AND json_extract(line, '$.body.to') = ?5
                 AND IFNULL(json_extract(line, '$.body.from'), '') != ?5)
             OR (kind = ?4 AND json_extract(line, '$.body.now.status') = ?5
                 AND IFNULL(json_extract(line, '$.body.prev.status'), '') != ?5))
         ORDER BY seq",
    ) else {
        return vec![];
    };
    let rows = st.query_map(
        rusqlite::params![
            from as i64,
            to as i64,
            k::CARD_STATUS_CHANGED,
            k::CARD_RECONCILED,
            done
        ],
        |r| r.get::<_, String>(0),
    );
    topics_to_cards(rows.into_iter().flatten().flatten())
}

fn topics_to_cards(topics: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for t in topics {
        if let Some(rel) = jc_core::topic::card_rel_from_topic(&t) {
            if !out.contains(&rel) {
                out.push(rel);
            }
        }
    }
    out
}

/// `(from, to]` 사이에 인스턴스가 끝난(`instance.exited`, 다시 띄우지 않는 종료) 카드 중 지금 `done`이고
/// 마지막 정리 결과가 `running`으로 남긴 것인 카드들.
fn retry_cards(root: &Path, from: u64, to: u64) -> Vec<String> {
    let Ok(conn) = jc_core::index::open_index_ro(root) else {
        return vec![];
    };
    let Ok(mut st) = conn.prepare(
        "SELECT topic FROM events WHERE seq > ?1 AND seq <= ?2 AND kind = ?3
           AND json_extract(line, '$.body.reason') != 'process_end'
         ORDER BY seq",
    ) else {
        return vec![];
    };
    let rows = st.query_map(
        rusqlite::params![from as i64, to as i64, k::INSTANCE_EXITED],
        |r| r.get::<_, String>(0),
    );
    let cards = topics_to_cards(rows.into_iter().flatten().flatten());
    cards
        .into_iter()
        .filter(|rel| {
            let status: Option<String> = conn
                .query_row("SELECT status FROM cards WHERE path = ?1", [rel], |r| {
                    r.get(0)
                })
                .optional()
                .unwrap_or(None);
            if status.as_deref() != Some(CardStatus::Done.as_str()) {
                return false;
            }
            let last: Option<Option<String>> = conn
                .query_row(
                    "SELECT json_extract(line, '$.body.reason') FROM events
                     WHERE topic = ?1 AND kind IN (?2, ?3) ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![
                        card_topic(rel),
                        k::CARD_WORKTREE_PRESERVED,
                        k::CARD_WORKTREE_REMOVED
                    ],
                    |r| r.get(0),
                )
                .optional()
                .unwrap_or(None);
            last.flatten().as_deref() == Some(KeepReason::Running.as_str())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn steps_that_cannot_start_carry_the_io_kind() {
        let d = std::env::temp_dir();
        let env = sys::tool_env(sys::parent_env(), &BTreeMap::new());
        let argv = vec!["jc-no-such-command-x".to_string()];
        let (code, detail, kind) = run_step(&argv, &d, 10, &env, None).await;
        assert_eq!(code, None);
        assert!(detail.starts_with("failed to start"), "{detail}");
        assert_eq!(kind.as_deref(), Some("not_found"));
        let argv = vec!["sh".to_string(), "-c".to_string(), "exit 2".to_string()];
        let (code, detail, kind) = run_step(&argv, &d, 10, &env, None).await;
        assert_eq!((code, detail.as_str(), kind), (Some(2), "exit 2", None));
    }

    #[test]
    fn parses_global_and_project_overrides() {
        let text = r#"
[worktree]
setup = ["pnpm install --frozen-lockfile", ["cargo", "fetch"], "echo 'a b'"]
shared = ["node_modules", ".env.local"]
cleanup = "on_done"
timeout_sec = 30
[project.api.worktree]
setup = []
setup_required = true
"#;
        let g = parse_config(text, "web").unwrap();
        assert_eq!(
            g.setup,
            vec![
                vec!["pnpm", "install", "--frozen-lockfile"],
                vec!["cargo", "fetch"],
                vec!["echo", "a b"],
            ]
        );
        assert_eq!(g.shared, vec!["node_modules", ".env.local"]);
        assert_eq!(g.cleanup, Cleanup::OnDone);
        assert_eq!(g.timeout_sec, 30);
        assert!(!g.setup_required);
        let a = parse_config(text, "api").unwrap();
        assert!(a.setup.is_empty());
        assert!(a.setup_required);
        // 적지 않은 칸은 전역 값 그대로.
        assert_eq!(a.shared, g.shared);
        assert_eq!(a.cleanup, Cleanup::OnDone);
        // 없으면 기본값.
        assert_eq!(parse_config("", "x").unwrap(), Config::default());
        assert_eq!(
            parse_config("[stage.v]\nexit = []\n", "x").unwrap().cleanup,
            Cleanup::Never
        );
    }

    #[test]
    fn rejects_bad_config() {
        for bad in [
            "[worktree]\ncleanup = \"always\"\n",
            "[worktree]\nsetup = \"pnpm install\"\n",
            "[worktree]\nsetup = [\"echo 'open\"]\n",
            "[worktree]\nsetup = [[]]\n",
            "[worktree]\nsetup = [\"\"]\n",
            "[worktree]\nsetup = [1]\n",
            "[worktree]\ntimeout_sec = 0\n",
            "[worktree]\nsetup_required = \"yes\"\n",
            "[worktree]\nshared = [1]\n",
            "[worktree]\nunknown = 1\n",
            "[project.p.worktree]\ncleanup = 3\n",
            "worktree = 1\n",
        ] {
            assert!(parse_config(bad, "p").is_err(), "{bad}");
        }
        assert_eq!(
            parse_config("[project.p.worktree]\ncleanup = 3\n", "p").unwrap_err(),
            format!("{CONFIG_FILE} · [project.p.worktree] · cleanup: \"on_done\"이나 \"never\"여야 합니다")
        );
        assert_eq!(
            parse_config("[worktree]\nsetup = [\"echo 'open\"]\n", "p").unwrap_err(),
            format!("{CONFIG_FILE} · [worktree] · setup 명령의 따옴표 짝이 맞지 않습니다: \"echo 'open\"")
        );
    }

    #[test]
    fn display_quotes_arguments() {
        let argv: Vec<String> = ["echo", "a b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(display_cmd(&argv), "echo 'a b' c");
    }

    #[test]
    fn shared_paths_must_stay_relative() {
        for ok in ["node_modules", ".env.local", "web/node_modules", "a/b/c"] {
            check_shared_path(ok).unwrap();
        }
        for bad in [
            "",
            "/etc/passwd",
            "..",
            "../x",
            "a/../../x",
            "./x",
            ".git",
            "a/.git/hooks",
            "a\0b",
        ] {
            assert!(check_shared_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn porcelain_paths_skip_shared_links_and_renames() {
        let out = " M src/a.rs\0?? new.txt\0R  b.rs\0old.rs\0?? node_modules\0";
        let all = dirty_paths(out, |_| false);
        assert_eq!(all, vec!["src/a.rs", "new.txt", "b.rs", "node_modules"]);
        let some = dirty_paths(out, |p| p == "node_modules");
        assert_eq!(some, vec!["src/a.rs", "new.txt", "b.rs"]);
        assert!(dirty_paths("", |_| false).is_empty());
    }

    #[test]
    fn log_path_is_under_jadecode() {
        assert_eq!(
            log_rel("work/p1/c1-x", "app"),
            ".jadecode/logs/worktree/p1/c1-x/app.log"
        );
    }
}
