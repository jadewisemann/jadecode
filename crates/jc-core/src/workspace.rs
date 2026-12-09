//! 워크스페이스 — 정본 파일의 뿌리.
//!
//! ```text
//! <workspace>/
//!   jadecode.toml          # 워크스페이스 설정(이름, 기본 에이전트)
//!   events/global.jsonl    # 봇·정책·전역 이벤트 일지
//!   work/<project>/        # 프로젝트: project.toml + events.jsonl
//!     <card>/              # 카드: task.md + events.jsonl + 레포별 워크트리
//!   arxiv/<YYYY-MM>/       # 끝난 카드 문서
//!   log/YYYY-MM-DD.md      # 오케스트레이터 일일 기록
//!   .jadecode/             # 색인·세션·복구 메모(정본 아님)
//! ```

use crate::event::NewEvent;
use crate::index;
use crate::store::{Fsync, Store};
use crate::taskmd::{card_state, CardState};
use crate::topic::project_topic;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct CardEntry {
    pub rel: String,
    pub state: CardState,
}

impl Workspace {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let abs = if root.is_absolute() {
            root
        } else {
            std::env::current_dir()?.join(root)
        };
        if !abs.join("jadecode.toml").exists() && !abs.join("work").exists() {
            bail!("not a jadecode workspace: {}", abs.display());
        }
        Ok(Self {
            root: std::fs::canonicalize(&abs).unwrap_or(abs),
        })
    }

    /// 워크스페이스를 만든다. 이미 있으면 손대지 않고 알린다.
    pub fn init(root: impl Into<PathBuf>, name: &str) -> Result<(Self, bool)> {
        let root = root.into();
        let abs = if root.is_absolute() {
            root
        } else {
            std::env::current_dir()?.join(root)
        };
        let created = !abs.join("jadecode.toml").exists();
        std::fs::create_dir_all(&abs).with_context(|| format!("create {}", abs.display()))?;
        for d in ["work", "events", "arxiv", "log", ".jadecode"] {
            std::fs::create_dir_all(abs.join(d))?;
        }
        if created {
            std::fs::write(
                abs.join("jadecode.toml"),
                format!(
                    "# jadecode 워크스페이스\nname = \"{}\"\nversion = \"0.1\"\n\n[agents]\ndefault = \"claude\"\n",
                    name.replace('"', "'")
                ),
            )?;
            std::fs::write(
                abs.join("AGENTS.md"),
                "# 워크스페이스 공통 지침\n\njadecode 워크스페이스다. 카드 폴더의 `task.md`가 정본이다.\n",
            )?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(abs.join("events/global.jsonl"))?;
            // 기본 봇 네 개와 정책(사람이 정하는 값)을 심는다.
            crate::scaffold::install(&abs)?;
        }
        Ok((
            Self {
                root: std::fs::canonicalize(&abs).unwrap_or(abs),
            },
            created,
        ))
    }

    pub fn name(&self) -> String {
        std::fs::read_to_string(self.root.join("jadecode.toml"))
            .ok()
            .and_then(|s| s.parse::<toml::Table>().ok())
            .and_then(|t| t.get("name").and_then(|v| v.as_str().map(String::from)))
            .unwrap_or_else(|| {
                self.root
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            })
    }

    /// 프로젝트 폴더를 만든다.
    pub fn add_project(&mut self, name: &str, repo: Option<&str>) -> Result<PathBuf> {
        let slug = slugify(name);
        if slug.is_empty() {
            bail!("project name needs ascii letters or digits: {name:?}");
        }
        crate::names::check_project(&slug)?;
        let rel = format!("work/{slug}");
        let abs = self.root.join(&rel);
        if abs.exists() {
            bail!("project exists: {slug}");
        }
        std::fs::create_dir_all(&abs)?;
        write_project_toml(&abs, name, &slug, repo, None)?;
        let mut store = self.store()?;
        // 서버와 달리 repo_path 칸을 쓰지 않는다.
        let body = crate::proto::body::ProjectCreated {
            name: name.to_string(),
            slug: slug.clone(),
            repos: repo.map(String::from),
            repo_path: None,
        };
        store.append(vec![NewEvent::typed(project_topic(&rel), &body)])?;
        Ok(abs)
    }

    /// 카드 목록. 파일이 정본이므로 색인이 아니라 파일을 읽는다.
    pub fn cards(&self) -> Result<Vec<CardEntry>> {
        let layout = index::scan_layout(&self.root)?;
        let mut out = vec![];
        for rel in layout.cards {
            let p = self.root.join(&rel).join("task.md");
            let content = match std::fs::read_to_string(&p) {
                Ok(c) => c,
                Err(_) => continue,
            };
            match card_state(&content) {
                Ok(state) => out.push(CardEntry { rel, state }),
                Err(e) => eprintln!("skip {}: {e}", p.display()),
            }
        }
        out.sort_by(|a, b| a.state.front.id.cmp(&b.state.front.id));
        Ok(out)
    }

    /// 카드 하나. 폴더 이름·상대 경로·ULID(앞부분)로 찾는다.
    pub fn find_card(&self, needle: &str) -> Result<CardEntry> {
        let cards = self.cards()?;
        let needle = needle.trim_end_matches('/');
        let hits: Vec<CardEntry> = cards
            .into_iter()
            .filter(|c| card_matches(&c.rel, &c.state.front.id, needle))
            .collect();
        Ok(pick_one(hits, needle)?)
    }

    pub fn store(&self) -> Result<Store> {
        Ok(Store::open(&self.root, Fsync::Batch)?.0)
    }

    pub fn store_with(&self, fsync: Fsync) -> Result<Store> {
        Ok(Store::open(&self.root, fsync)?.0)
    }

    pub fn journal_path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

/// 프로젝트 이름 → slug. 영문·숫자는 소문자로, 나머지는 `-`로 바꾸고 연속·앞뒤 `-`를 없앤다.
/// 서버 `project.add`와 CLI가 같은 규칙을 써야 같은 폴더를 가리킨다.
pub fn slugify(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// 카드가 찾는 말에 맞는가(경로·폴더 이름·ULID·ULID 앞부분). 빈 칸·빈 말은 보지 않는다.
pub fn card_matches(path: &str, id: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let dir = path.rsplit('/').next().unwrap_or("");
    (!path.is_empty() && (dir == needle || path == needle))
        || (!id.is_empty() && id.starts_with(needle))
}

/// 하나만 골라야 할 때 실패 이유.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickError {
    NotFound { needle: String },
    Ambiguous { needle: String, n: usize },
}

impl std::fmt::Display for PickError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PickError::NotFound { needle } => write!(f, "no card matches {needle:?}"),
            PickError::Ambiguous { needle, n } => {
                write!(f, "{n} cards match {needle:?}; be more specific")
            }
        }
    }
}

impl std::error::Error for PickError {}

/// 후보가 꼭 하나일 때만 돌려준다.
pub fn pick_one<T>(mut hits: Vec<T>, needle: &str) -> std::result::Result<T, PickError> {
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => Err(PickError::NotFound {
            needle: needle.to_string(),
        }),
        n => Err(PickError::Ambiguous {
            needle: needle.to_string(),
            n,
        }),
    }
}

/// `start`에서 위로 올라가며 `jadecode.toml`이 있는 폴더를 찾는다.
pub fn find_root(start: &std::path::Path) -> Option<PathBuf> {
    let mut d = start.to_path_buf();
    loop {
        if d.join("jadecode.toml").exists() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

/// `project.toml`을 쓴다. 값은 TOML 문자열로 이스케이프한다(따옴표·줄바꿈이 든 레포 이름이
/// 파일을 깨뜨리거나 다른 항목을 끼워 넣지 못하게). 이름의 `"`는 예전처럼 `'`로 바꾼다.
pub fn write_project_toml(
    dir: &std::path::Path,
    name: &str,
    slug: &str,
    repo: Option<&str>,
    repo_path: Option<&str>,
) -> Result<()> {
    let q = |s: &str| toml::Value::String(s.to_string()).to_string();
    let repos = match (repo, repo_path) {
        (Some(r), Some(p)) => format!("[[repos]]\nname = {}\npath = {}\n", q(r), q(p)),
        (Some(r), None) => format!("[[repos]]\nname = {}\n", q(r)),
        _ => String::new(),
    };
    std::fs::write(
        dir.join("project.toml"),
        format!(
            "# jadecode 프로젝트\nname = {}\nslug = {}\n{repos}",
            q(&name.replace('"', "'")),
            q(slug)
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_and_reopen() {
        let d = tempdir();
        let (ws, created) = Workspace::init(d.path(), "acme").unwrap();
        assert!(created);
        assert!(ws.root.join("jadecode.toml").exists());
        assert!(ws.root.join("work").is_dir());
        assert_eq!(ws.name(), "acme");
        let (ws2, created2) = Workspace::init(d.path(), "other").unwrap();
        assert!(!created2);
        assert_eq!(ws2.name(), "acme");
        assert!(Workspace::open(d.path()).is_ok());
        assert!(Workspace::open(d.path().join("nope")).is_err());
    }

    #[test]
    fn add_project_and_card() {
        let d = tempdir();
        let (mut ws, _) = Workspace::init(d.path(), "acme").unwrap();
        ws.add_project("Rate Limit", Some("api")).unwrap();
        assert!(ws.root.join("work/rate-limit/project.toml").exists());
        assert!(ws.add_project("rate limit", None).is_err());
        let p = ws
            .add_card(crate::NewCard {
                project: "rate-limit".into(),
                title: "login throttle".into(),
                path: vec!["refine".into(), "implement".into()],
                ..Default::default()
            })
            .unwrap();
        assert!(p.join("task.md").exists());
        let cards = ws.cards().unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].state.front.stage, "refine");
        assert!(cards[0].rel.starts_with("work/rate-limit/login-throttle-"));
        let found = ws.find_card(&cards[0].state.front.id[..10]).unwrap();
        assert_eq!(found.rel, cards[0].rel);
        // 카드 이벤트는 카드 일지로, 카드 추가 알림은 프로젝트 일지로
        let cj = std::fs::read_to_string(ws.root.join(&cards[0].rel).join("events.jsonl")).unwrap();
        assert!(cj.contains("card.created"), "{cj}");
        let pj = std::fs::read_to_string(ws.root.join("work/rate-limit/events.jsonl")).unwrap();
        assert!(pj.contains("card.added"), "{pj}");
    }

    #[test]
    fn full_check_clean_after_writes() {
        let d = tempdir();
        let (mut ws, _) = Workspace::init(d.path(), "acme").unwrap();
        ws.add_project("p1", None).unwrap();
        for i in 0..3 {
            ws.add_card(crate::NewCard {
                project: "p1".into(),
                title: format!("card {i}"),
                path: vec!["refine".into()],
                ..Default::default()
            })
            .unwrap();
        }
        let r = crate::store::full_check(&ws.root).unwrap();
        assert!(r.ok, "{r:?}");
        assert_eq!(r.seq_gaps, 0);
        assert_eq!(r.line_mismatch, 0);
    }

    #[test]
    fn project_toml_escapes_repo_name() {
        // 따옴표·줄바꿈이 든 레포 이름이 파일을 깨거나 표를 끼워 넣으면 안 된다.
        let d = tempdir();
        let (mut ws, _) = Workspace::init(d.path(), "acme").unwrap();
        let evil = "a\"b\n[evil]\nk = \"v";
        let p = ws.add_project("p1", Some(evil)).unwrap();
        let text = std::fs::read_to_string(p.join("project.toml")).unwrap();
        let t: toml::Table = text.parse().expect("valid toml");
        assert!(t.get("evil").is_none(), "{text}");
        let repos = t["repos"].as_array().unwrap();
        assert_eq!(repos[0]["name"].as_str(), Some(evil));
        assert_eq!(t["slug"].as_str(), Some("p1"));
    }

    #[test]
    fn project_toml_plain_bytes_unchanged() {
        // 평범한 이름은 예전과 같은 바이트로 쓴다.
        let d = tempdir();
        write_project_toml(d.path(), "Rate \"Limit\"", "rate-limit", Some("api"), None).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.path().join("project.toml")).unwrap(),
            "# jadecode 프로젝트\nname = \"Rate 'Limit'\"\nslug = \"rate-limit\"\n[[repos]]\nname = \"api\"\n"
        );
    }

    /// 예전 slug 규칙(workspace.rs·server.rs에 똑같이 있던 코드)을 그대로 옮긴 사본.
    fn old_slug(name: &str) -> String {
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        slug
    }

    #[test]
    fn slugify_matches_old_rule() {
        for n in [
            "Rate Limit",
            "  a--b  ",
            "로그인 API v2",
            "x.y_z",
            "---",
            "",
            "ABC123",
            "a\"b'c",
        ] {
            assert_eq!(slugify(n), old_slug(n), "{n:?}");
        }
        assert_eq!(slugify("Rate Limit"), "rate-limit");
    }

    #[test]
    fn add_project_refuses_long_slug() {
        let d = tempdir();
        let (mut ws, _) = Workspace::init(d.path(), "acme").unwrap();
        assert!(ws.add_project(&"a".repeat(129), None).is_err());
        assert!(ws.add_project(&"b".repeat(128), None).is_ok());
    }

    #[test]
    fn matching_and_picking() {
        assert!(card_matches("work/p/c1", "01ABC", "c1"));
        assert!(card_matches("work/p/c1", "01ABC", "work/p/c1"));
        assert!(card_matches("work/p/c1", "01ABC", "01A"));
        assert!(!card_matches("work/p/c1", "01ABC", ""));
        assert!(!card_matches("", "", "x"));
        assert_eq!(pick_one(vec![1], "x"), Ok(1));
        let e = pick_one::<u8>(vec![], "x").unwrap_err();
        assert_eq!(e.to_string(), "no card matches \"x\"");
        let e = pick_one(vec![1, 2], "x").unwrap_err();
        assert_eq!(e.to_string(), "2 cards match \"x\"; be more specific");
    }

    #[test]
    fn find_root_walks_up() {
        let d = tempdir();
        let (ws, _) = Workspace::init(d.path(), "acme").unwrap();
        let deep = ws.root.join("work/a/b");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(find_root(&deep), Some(ws.root.clone()));
        let other = tempdir();
        assert_eq!(find_root(other.path()), None);
    }

    /// 시험이 끝나면 지우는 임시 폴더.
    pub fn tempdir() -> crate::testkit::TempRoot {
        crate::testkit::TempRoot::new("jct")
    }
}

/// 짧은 임시 워크스페이스 경로를 만든다.
///
/// macOS 유닉스 도메인 소켓은 경로가 104바이트를 넘으면 `bind`가 실패한다
/// (`sun_path[104]`, NUL 포함). `std::env::temp_dir()`은 macOS에서
/// `/var/folders/XX/…/T`(약 50자)라 그 아래에 긴 이름을 붙이면 넘친다.
/// 그래서 `/tmp/jc<번호>`처럼 짧게 쓰고, 없으면 임시 폴더로 물러난다.
pub fn short_temp_root(prefix: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    // 경로는 짧아야 하지만(macOS 소켓 104자), 동시에 절대 겹치면 안 된다.
    // PID + 원자 카운터 + ULID 조각을 넣는다. **기존 폴더를 지우지 않는다**
    // (다른 테스트가 쓰는 폴더를 지워 잠금 충돌을 만든 적이 있다).
    for _ in 0..1000 {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let tag = crate::ulid::new_id()[22..].to_lowercase(); // 4자
        let short = format!("/tmp/{prefix}{}-{n}-{tag}", std::process::id());
        if std::fs::create_dir(&short).is_ok() {
            return PathBuf::from(short);
        }
        // 이미 있으면 다음 이름으로. /tmp 를 못 쓰면 임시 폴더로 물러난다.
        if !std::path::Path::new("/tmp").is_dir() {
            break;
        }
    }
    let fallback = std::env::temp_dir().join(format!(
        "{prefix}{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        crate::ulid::new_id()[20..].to_lowercase()
    ));
    let _ = std::fs::create_dir(&fallback);
    fallback
}

/// 워크스페이스의 기본 서버 소켓 경로.
///
/// `<워크스페이스>/.jadecode/jadecode.sock`이 소켓 길이 한도(100자)를 넘으면
/// 사용자 전용 폴더에 `jc-<이름>-<경로 해시>.sock`을 쓴다. CLI 서버와 앱에 내장된
/// 로컬 백엔드가 같은 규칙을 써야 서로를 찾는다. 이름만 쓰면 같은 이름의 다른
/// 워크스페이스와 겹쳐 쓰기가 엉뚱한 서버로 갔다.
pub fn default_socket(root: &std::path::Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let inside = root.join(".jadecode/jadecode.sock");
    if inside.as_os_str().len() <= 100 {
        return inside;
    }
    let tag: String = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "ws".into())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(12)
        .collect();
    let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let h = crate::index::sha(canon.as_os_str().as_bytes());
    match private_socket_dir() {
        Some(d) => d.join(format!("jc-{tag}-{}.sock", &h[..12])),
        // 믿을 만한 폴더가 없다: 남의 폴더 대신 긴 경로를 돌려 bind가 분명히 실패하게 한다.
        None => inside,
    }
}

/// 사용자 전용 소켓 폴더(0700, 내 uid 소유). 차례로 `/tmp/jc-<uid>` →
/// `$XDG_RUNTIME_DIR/jc` → `<임시 폴더>/jc-<uid>` → `$HOME/.jc-sock`.
/// 다른 사용자가 먼저 만들어 둔 폴더(공유 /tmp)는 건너뛰고, 검증된 폴더가 없으면 `None`.
fn private_socket_dir() -> Option<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let mut cands = vec![PathBuf::from(format!("/tmp/jc-{uid}"))];
    if let Some(x) = std::env::var_os("XDG_RUNTIME_DIR").filter(|x| !x.is_empty()) {
        cands.push(PathBuf::from(x).join("jc"));
    }
    cands.push(std::env::temp_dir().join(format!("jc-{uid}")));
    if let Some(h) = std::env::var_os("HOME").filter(|x| !x.is_empty()) {
        cands.push(PathBuf::from(h).join(".jc-sock"));
    }
    pick_private_dir(&cands, uid)
}

/// 후보 중 `uid` 소유의 진짜 폴더(링크 아님)이고 0700인 첫 폴더. 없으면 만든다.
/// 검증을 통과하지 못한 폴더는 절대 돌려주지 않는다.
fn pick_private_dir(cands: &[PathBuf], uid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    for d in cands {
        let _ = std::fs::DirBuilder::new().mode(0o700).create(d);
        let Ok(m) = std::fs::symlink_metadata(d) else {
            continue;
        };
        if !m.is_dir() || m.uid() != uid {
            continue;
        }
        if m.mode() & 0o077 != 0
            && std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).is_err()
        {
            continue;
        }
        return Some(d.clone());
    }
    None
}

/// 유닉스 소켓 경로가 플랫폼 한도 안에 드는지(진단용).
pub fn socket_path_len_ok(p: &std::path::Path) -> bool {
    // macOS 104, 리눅스 108. 양쪽 다 안전한 100을 기준으로 본다.
    p.as_os_str().len() <= 100
}

#[cfg(test)]
mod sock_tests {
    use super::*;

    #[test]
    fn short_temp_root_is_short() {
        let p = short_temp_root("jcx");
        let s = p.to_string_lossy().to_string();
        assert!(s.len() < 40, "{s}");
        assert!(p.is_dir());
        // 두 번 불러도 서로 다르다.
        let q = short_temp_root("jcx");
        assert_ne!(p, q);
    }

    #[test]
    fn socket_len_check() {
        assert!(socket_path_len_ok(std::path::Path::new("/tmp/a.sock")));
        let long = format!("/var/folders/xx/{}/s.sock", "a".repeat(120));
        assert!(!socket_path_len_ok(std::path::Path::new(&long)));
    }

    #[test]
    fn long_roots_with_same_name_get_different_sockets() {
        // 이름이 같은 긴 경로 두 워크스페이스가 같은 소켓을 쓰면 안 된다.
        let tmp = crate::testkit::TempRoot::new("jcl");
        let base = tmp.path();
        let long = "x".repeat(90);
        let a = base.join(&long).join("A").join("work");
        let b = base.join(&long).join("B").join("work");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let sa = default_socket(&a);
        let sb = default_socket(&b);
        assert_ne!(sa, sb);
        assert_eq!(sa, default_socket(&a), "같은 워크스페이스는 같은 경로");
        assert!(socket_path_len_ok(&sa), "{}", sa.display());
        assert!(!sa.starts_with(&a));
        // 소켓 폴더는 나만 쓴다.
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(sa.parent().unwrap()).unwrap();
        assert_eq!(m.mode() & 0o077, 0);
    }

    #[test]
    fn private_dir_skips_untrusted_candidates() {
        use std::os::unix::fs::MetadataExt;
        let tmp = crate::testkit::TempRoot::new("jcp");
        let base = tmp.path();
        let uid = unsafe { libc::getuid() };
        // 폴더가 아닌 것(파일), 남의 폴더로 가는 링크는 건너뛴다.
        let file = base.join("f");
        std::fs::write(&file, "x").unwrap();
        let target = base.join("t");
        std::fs::create_dir(&target).unwrap();
        let link = base.join("l");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let good = base.join("g");
        let got = pick_private_dir(&[file.clone(), link.clone(), good.clone()], uid);
        assert_eq!(got.as_deref(), Some(good.as_path()));
        assert_eq!(std::fs::metadata(&good).unwrap().mode() & 0o077, 0);
        // 남이 가진 폴더만 있으면(다른 uid로 흉내) 아무것도 돌려주지 않는다.
        let other = uid.wrapping_add(1);
        assert_eq!(
            pick_private_dir(&[good.clone(), target.clone()], other),
            None
        );
    }
}

#[cfg(test)]
mod unique_temp_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn temp_roots_never_collide() {
        let mut seen = HashSet::new();
        for _ in 0..200 {
            let p = short_temp_root("jcu");
            assert!(p.is_dir(), "{}", p.display());
            assert!(seen.insert(p.clone()), "중복 경로: {}", p.display());
            let s = p.to_string_lossy().to_string();
            assert!(s.len() < 40, "너무 길다: {s}");
            let _ = std::fs::remove_dir(&p);
        }
    }

    #[test]
    fn temp_root_does_not_delete_existing() {
        // 같은 이름이 이미 있으면 지우지 않고 다른 이름을 준다.
        let a = short_temp_root("jcd");
        std::fs::write(a.join("marker"), "keep").unwrap();
        let b = short_temp_root("jcd");
        assert_ne!(a, b);
        assert!(a.join("marker").exists(), "기존 폴더를 지웠다");
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }
}
