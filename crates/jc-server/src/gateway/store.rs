//! 게이트웨이가 사용자 설정 폴더에 두는 파일들.
//!
//! - `remote.toml`: 켜짐, 주소, 휴대폰에 보일 주소, 새 워크스페이스를 만들 수 있는 폴더(사람이 고친다).
//! - `remote-devices.json`: 연결한 기기. 비밀은 소금 친 해시만 둔다(0600).
//! - `remote-pairing.json`: 아직 쓰지 않은 연결 코드 하나(해시, 만료). 한 번 쓰면 지운다(0600).
//! - `workspaces.json`: 이 컴퓨터의 워크스페이스 목록(`jadecode init`, 앱, 서비스 설치가 더한다).
//! - `remote-state.json`: 떠 있는 게이트웨이의 pid·주소(상태 보기용).
//! - `remote.log`: 게이트웨이 기록(서비스 출력도 여기로 간다).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// 기본 주소: 이 컴퓨터 안에서만 받는다.
pub const DEFAULT_ADDR: &str = "127.0.0.1:7391";
/// 연결 코드가 유효한 시간.
pub const PAIR_TTL_MS: u64 = 10 * 60 * 1000;
/// 연결 코드 글자(헷갈리는 0·1·O·I는 뺐다).
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// 연결 코드 길이(80비트).
const CODE_LEN: usize = 16;

/// 설정 폴더와 그 안의 파일 경로.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub dir: PathBuf,
}

impl Paths {
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 사용자 설정 폴더(앱의 화면 설정과 같은 곳).
    /// macOS `~/Library/Application Support/jadecode`, 그 밖은 `$XDG_CONFIG_HOME/jadecode`(없으면 `~/.config/jadecode`).
    pub fn from_env() -> Result<Self> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .context("HOME이 없다")?;
        let dir = if cfg!(target_os = "macos") {
            home.join("Library/Application Support/jadecode")
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|x| !x.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("jadecode")
        };
        Ok(Self { dir })
    }

    pub fn config(&self) -> PathBuf {
        self.dir.join("remote.toml")
    }
    pub fn devices(&self) -> PathBuf {
        self.dir.join("remote-devices.json")
    }
    pub fn pairing(&self) -> PathBuf {
        self.dir.join("remote-pairing.json")
    }
    pub fn registry(&self) -> PathBuf {
        self.dir.join("workspaces.json")
    }
    pub fn state(&self) -> PathBuf {
        self.dir.join("remote-state.json")
    }
    pub fn log(&self) -> PathBuf {
        self.dir.join("remote.log")
    }

    /// 폴더를 만들고 주인만 들어오게 한다(0700).
    pub fn ensure(&self) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("만들 수 없다: {}", self.dir.display()))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        Ok(())
    }
}

// ---------- 설정 ----------

/// `remote.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    /// 받을 주소. 기본은 `127.0.0.1:7391`.
    pub addr: String,
    /// 휴대폰이 여는 주소(예: Tailscale Serve의 `https://<기기>.<tailnet>.ts.net`). 연결 QR에 쓴다.
    pub url: String,
    /// 새 워크스페이스를 만들 수 있는 폴더들. 비었으면 `~/jadecode` 하나.
    pub roots: Vec<String>,
    /// 원격으로 만든 워크스페이스의 서버를 상주 서비스로 띄운다(아니면 게이트웨이가 띄운다).
    pub workspace_services: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            addr: DEFAULT_ADDR.into(),
            url: String::new(),
            roots: vec![],
            workspace_services: false,
        }
    }
}

impl Config {
    pub fn load(p: &Paths) -> Result<Self> {
        match std::fs::read_to_string(p.config()) {
            Ok(t) => toml::from_str(&t)
                .with_context(|| format!("읽을 수 없다: {}", p.config().display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("읽을 수 없다: {}", p.config().display())),
        }
    }

    pub fn save(&self, p: &Paths) -> Result<()> {
        p.ensure()?;
        let text = format!(
            "# jadecode 원격 접속(이 컴퓨터 전체). `jadecode remote …`나 앱 설정이 고친다.\n{}",
            toml::to_string(self)?
        );
        write_private(&p.config(), &text)
    }

    /// 만들 수 있는 폴더(`~`를 풀었다). 비었으면 `~/jadecode`.
    pub fn root_dirs(&self) -> Vec<PathBuf> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let list: Vec<String> = if self.roots.iter().all(|r| r.trim().is_empty()) {
            vec!["~/jadecode".into()]
        } else {
            self.roots
                .iter()
                .filter(|r| !r.trim().is_empty())
                .cloned()
                .collect()
        };
        list.iter()
            .map(|r| match r.trim().strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None if r.trim() == "~" => home.clone(),
                None => PathBuf::from(r.trim()),
            })
            .filter(|p| p.is_absolute())
            .collect()
    }

    /// 받을 주소가 이 컴퓨터 밖에서도 닿는가.
    pub fn exposed(&self) -> bool {
        !is_loopback_addr(&self.addr)
    }

    /// 연결 QR에 넣을 주소의 앞부분(끝 `/` 없음).
    pub fn base_url(&self) -> String {
        let u = self.url.trim().trim_end_matches('/');
        if !u.is_empty() {
            return u.to_string();
        }
        format!("http://{}", self.addr)
    }
}

/// `127.0.0.1:…`, `[::1]:…`, `localhost:…`인가.
pub fn is_loopback_addr(addr: &str) -> bool {
    let host = match addr.rsplit_once(':') {
        Some((h, _)) => h.trim_start_matches('[').trim_end_matches(']'),
        None => addr,
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

// ---------- 기기 ----------

/// 연결한 기기 하나. 비밀은 해시로만 둔다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub salt: String,
    pub hash: String,
    pub created: u64,
    #[serde(default)]
    pub last_seen: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Devices {
    #[serde(default)]
    pub devices: Vec<Device>,
}

impl Devices {
    pub fn load(p: &Paths) -> Result<Self> {
        read_json(&p.devices())
    }

    pub fn save(&self, p: &Paths) -> Result<()> {
        p.ensure()?;
        write_private(&p.devices(), &serde_json::to_string_pretty(self)?)
    }

    /// 기기 비밀(`<id>.<비밀>`)이 맞으면 그 기기.
    pub fn check(&self, token: &str) -> Option<&Device> {
        let (id, secret) = token.split_once('.')?;
        let d = self.devices.iter().find(|d| d.id == id)?;
        ct_eq(salted(&d.salt, secret).as_bytes(), d.hash.as_bytes()).then_some(d)
    }

    /// 기기를 지운다. 있었으면 true.
    pub fn revoke(&mut self, id_or_name: &str) -> bool {
        let n = self.devices.len();
        self.devices
            .retain(|d| d.id != id_or_name && d.name != id_or_name);
        self.devices.len() != n
    }
}

/// 새 기기를 만들고 (기기, 비밀 토큰 `<id>.<비밀>`)을 돌려준다. 저장은 부른 쪽이 한다.
pub fn new_device(name: &str) -> (Device, String) {
    let id = format!("d{}", random_hex(6));
    let secret = random_hex(32);
    let salt = random_hex(16);
    let d = Device {
        id: id.clone(),
        name: clean_name(name),
        hash: salted(&salt, &secret),
        salt,
        created: jc_core::event::now_ms(),
        last_seen: 0,
    };
    (d, format!("{id}.{secret}"))
}

/// 기기 이름: 제어 문자를 빼고 40자까지. 비었으면 "휴대폰".
pub fn clean_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    let n = n.trim();
    if n.is_empty() {
        "휴대폰".into()
    } else {
        n.to_string()
    }
}

// ---------- 연결 코드 ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    pub salt: String,
    pub hash: String,
    pub expires: u64,
}

/// 새 연결 코드를 만들어 해시만 저장한다(앞 코드는 무효가 된다). 돌려주는 코드는 한 번만 보인다.
pub fn new_pairing(p: &Paths) -> Result<(String, u64)> {
    use rand::Rng;
    let mut rng = rand::rng();
    let code: String = (0..CODE_LEN)
        .map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char)
        .collect();
    let salt = random_hex(16);
    let expires = jc_core::event::now_ms() + PAIR_TTL_MS;
    let rec = Pairing {
        hash: salted(&salt, &code),
        salt,
        expires,
    };
    p.ensure()?;
    write_private(&p.pairing(), &serde_json::to_string(&rec)?)?;
    Ok((code, expires))
}

/// 사람이 읽기 좋게 4자씩 끊는다.
pub fn show_code(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// 연결 코드를 쓴다: 맞고 아직 유효하면 지우고 true. 틀리면 그대로 둔다.
pub fn take_pairing(p: &Paths, code: &str) -> Result<bool> {
    let code: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let rec: Option<Pairing> = match std::fs::read_to_string(p.pairing()) {
        Ok(t) => serde_json::from_str(&t).ok(),
        Err(_) => None,
    };
    let Some(rec) = rec else {
        return Ok(false);
    };
    if rec.expires < jc_core::event::now_ms() {
        let _ = std::fs::remove_file(p.pairing());
        return Ok(false);
    }
    if !ct_eq(salted(&rec.salt, &code).as_bytes(), rec.hash.as_bytes()) {
        return Ok(false);
    }
    std::fs::remove_file(p.pairing()).context("연결 코드를 지우지 못했다")?;
    Ok(true)
}

// ---------- 워크스페이스 목록 ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub path: String,
    #[serde(default)]
    pub added: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub workspaces: Vec<Known>,
}

impl Registry {
    pub fn load(p: &Paths) -> Result<Self> {
        read_json(&p.registry())
    }
}

/// 워크스페이스를 목록에 더한다(이미 있으면 그대로). 경로는 정규화한다.
pub fn register(p: &Paths, root: &Path) -> Result<()> {
    let root = std::fs::canonicalize(root).with_context(|| format!("없다: {}", root.display()))?;
    if !root.join("jadecode.toml").is_file() {
        bail!("jadecode 워크스페이스가 아니다: {}", root.display());
    }
    let s = root.display().to_string();
    let mut r = Registry::load(p).unwrap_or_default();
    if r.workspaces.iter().any(|k| k.path == s) {
        return Ok(());
    }
    r.workspaces.push(Known {
        path: s,
        added: jc_core::event::now_ms(),
    });
    p.ensure()?;
    write_private(&p.registry(), &serde_json::to_string_pretty(&r)?)
}

/// 목록에 더하되 실패는 알리기만 한다(`jadecode init`·앱이 부른다).
pub fn register_quiet(root: &Path) {
    if let Err(e) = Paths::from_env().and_then(|p| register(&p, root)) {
        eprintln!("워크스페이스 목록에 넣지 못했다: {e:#}");
    }
}

/// 워크스페이스 id: 정규화한 경로의 해시 12자.
pub fn workspace_id(root: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    jc_core::index::sha(root.as_os_str().as_bytes())
}

// ---------- 도움 함수 ----------

/// `sha256(소금 + 비밀)`의 16진수.
pub fn salted(salt: &str, secret: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(b":");
    h.update(secret.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 길이가 같으면 끝까지 비교한다.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 무작위 바이트 `n`개의 16진수.
pub fn random_hex(n: usize) -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    (0..n)
        .map(|_| format!("{:02x}", rng.random::<u8>()))
        .collect()
}

fn read_json<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    match std::fs::read_to_string(path) {
        Ok(t) => {
            serde_json::from_str(&t).with_context(|| format!("읽을 수 없다: {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| format!("읽을 수 없다: {}", path.display())),
    }
}

/// 주인만 읽고 쓰는 파일로 쓴다(옆 임시 파일에 다 쓴 뒤 이름을 바꾼다).
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let _ = std::fs::remove_file(&tmp);
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.with_context(|| format!("쓸 수 없다: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_secret_is_checked_by_hash_only() {
        let (d, token) = new_device("내 폰");
        let list = Devices {
            devices: vec![d.clone()],
        };
        assert!(list.check(&token).is_some());
        let secret = token.split_once('.').unwrap().1;
        assert!(!serde_json::to_string(&list).unwrap().contains(secret));
        assert!(list
            .check(&format!("{}.{}", d.id, "0".repeat(64)))
            .is_none());
        assert!(list.check("nodot").is_none());
    }

    #[test]
    fn loopback_addresses() {
        assert!(is_loopback_addr("127.0.0.1:7391"));
        assert!(is_loopback_addr("[::1]:7391"));
        assert!(is_loopback_addr("localhost:1"));
        assert!(!is_loopback_addr("0.0.0.0:7391"));
        assert!(!is_loopback_addr("100.64.1.2:7391"));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  "), "휴대폰");
        assert_eq!(clean_name("a\nb"), "ab");
        assert_eq!(clean_name(&"x".repeat(80)).len(), 40);
    }
}
