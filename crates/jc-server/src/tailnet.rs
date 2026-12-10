//! Tailscale LocalAPI whois: 원격 연결이 어느 tailnet 노드에서 왔는지 묻는다.
//!
//! - 짝지을 때 연결해 온 노드(`StableID`)를 기기에 묶는다(`devices.node_id`).
//! - 그 뒤 묶인 기기의 토큰으로 붙으면 다시 묻고, 다른 노드면 연결을 4401로 닫는다.
//!   토큰이 새어 나가도 다른 기계에서는 쓸 수 없다.
//! - LocalAPI를 찾지 못하거나 답하지 않으면 묶지 않는다. 묶인 기기인데 답이 없으면,
//!   루프백 연결만 받고 나머지는 거절한다(닫힌 쪽으로 실패).
//!
//! LocalAPI는 HTTP다: `GET /localapi/v0/whois?addr=<ip:port>`. 닿는 길은 둘이다([`Transport`]).
//!
//! - tailscaled의 Unix 소켓(Linux, macOS의 오픈소스 tailscaled).
//! - macOS Tailscale 앱: `127.0.0.1:<port>`의 TCP에 기본 인증(사용자 이름은 비우고 비밀번호는 토큰).
//!   독립 실행형 앱은 `/Library/Tailscale/ipnport`(대상이 포트인 심볼릭 링크)와
//!   `sameuserproof-<port>`(토큰, 읽지 못하면 읽기 전용 `sameuserproof-ro-<port>`)에 적는다.
//!   App Store 앱은 `…/io.tailscale.ipn.macos/sameuserproof-<port>-<token>` 파일을 열어 두므로
//!   `lsof`로 찾는다. tailscale.com/safesocket(`safesocket_darwin.go`)과 같은 방법이다.
//!
//! 찾는 순서: `--tailscale-socket`로 준 소켓이 있으면 그것만 쓴다. 없으면 macOS에서는
//! `/Library/Tailscale`의 파일, `lsof`, 흔한 소켓 자리 순서이고(tailscale의 localclient와 같다),
//! 그 밖에서는 흔한 소켓 자리만 본다. 소켓은 실제로 붙어 보고 고른다(남은 소켓 파일 건너뛰기).
//! 찾은 길은 기억해 두고, 그 길로 묻다 실패하면(앱이 다시 떠서 포트·토큰이 바뀜) 다시 찾는다.
//! 찾지 못했으면 30초 동안 다시 찾지 않는다(인증 없는 짝짓기 시도마다 `lsof`를 띄우지 않게).
//!
//! 믿는 범위: `/Library/Tailscale`과 그 안의 `ipnport`·토큰 파일은 root 소유이고 남이 쓸 수
//! 없어야 쓴다. 토큰은 읽기 전용(`sameuserproof-ro-`)을 먼저 쓴다. whois에는 읽기 권한이면
//! 충분하고, 그 토큰은 원래 누구나 읽을 수 있어서 새어도 잃을 것이 없다. 남는 틈: 앱이 꺼져
//! 있는 동안 같은 기계의 다른 사용자가 그 포트를 먼저 잡으면 whois 답을 꾸밀 수 있다.
//! 그러려면 그 사용자가 묶인 기기의 토큰도 훔쳐야 하므로, 여러 사람이 쓰는 Mac에서만 문제다.

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};

/// tailscaled 소켓을 찾는 곳(Linux 배포판, macOS의 오픈소스 tailscaled).
const DEFAULT_SOCKETS: &[&str] = &[
    "/var/run/tailscale/tailscaled.sock",
    "/run/tailscale/tailscaled.sock",
];

/// macOS 독립 실행형 Tailscale 앱이 포트(`ipnport`)와 토큰(`sameuserproof-<port>`)을 적는 곳.
const MAC_SHARED_DIR: &str = "/Library/Tailscale";

/// 토큰 파일 이름의 앞부분. whois는 읽기만 하므로 읽기 전용 토큰이 먼저다. 읽기·쓰기 토큰은
/// 읽기 전용 파일이 없는 옛 판에서만 쓴다.
const PROOF_PREFIXES: &[&str] = &["sameuserproof-ro-", "sameuserproof-"];

/// App Store 앱이 열어 두는 파일 이름에서 `<port>-<token>` 바로 앞에 오는 부분.
const APP_STORE_PROOF: &str = ".tailscale.ipn.macos/sameuserproof-";

/// whois 요청 하나를 기다리는 시간.
const WHOIS_TIMEOUT: Duration = Duration::from_secs(2);
/// 길 찾기(`lsof` 포함)를 기다리는 시간. whois 시간과 따로 센다.
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(5);
/// 길을 찾지 못했을 때 다시 찾지 않는 시간.
const MISS_TTL: Duration = Duration::from_secs(30);

/// whois가 알려 준 노드.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Node {
    /// 바뀌지 않는 노드 id(`Node.StableID`).
    pub id: String,
    /// 사람이 읽는 이름(`Node.ComputedName`, 없으면 `Node.Name`).
    pub name: String,
    /// 노드 주인의 로그인(`UserProfile.LoginName`).
    pub user: String,
}

/// LocalAPI에 닿는 길.
#[derive(Clone, PartialEq, Eq)]
pub enum Transport {
    /// tailscaled의 Unix 소켓.
    Unix(PathBuf),
    /// macOS Tailscale 앱: `127.0.0.1:<port>`, 기본 인증 비밀번호 `token`.
    Tcp { port: u16, token: String },
}

impl std::fmt::Debug for Transport {
    // 토큰은 로그에 남기지 않는다.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unix(p) => f.debug_tuple("Unix").field(p).finish(),
            Self::Tcp { port, .. } => f
                .debug_struct("Tcp")
                .field("port", port)
                .finish_non_exhaustive(),
        }
    }
}

/// LocalAPI를 찾아볼 곳.
#[derive(Debug, Clone)]
struct Places {
    sockets: Vec<PathBuf>,
    /// `ipnport`·`sameuserproof-*`가 있는 폴더(macOS 독립 실행형 앱).
    mac_dir: Option<PathBuf>,
    /// `mac_dir`과 그 안의 파일이 가져야 할 소유자(실제로는 root).
    mac_owner: u32,
    /// `lsof`로 App Store 앱이 열어 둔 파일을 찾는다.
    lsof: bool,
    /// 찾지 못했을 때 다시 찾지 않는 시간.
    miss_ttl: Duration,
}

impl Places {
    fn system() -> Self {
        let mac = cfg!(target_os = "macos");
        Self {
            sockets: DEFAULT_SOCKETS.iter().map(PathBuf::from).collect(),
            mac_dir: mac.then(|| PathBuf::from(MAC_SHARED_DIR)),
            mac_owner: 0,
            lsof: mac,
            miss_ttl: MISS_TTL,
        }
    }

    /// macOS 앱의 TCP LocalAPI를 먼저, 그다음 붙는 소켓을 찾는다.
    async fn discover(&self) -> Option<Transport> {
        if let Some(dir) = self.mac_dir.clone() {
            let owner = self.mac_owner;
            let found = tokio::task::spawn_blocking(move || macsys_proof(&dir, owner))
                .await
                .ok()
                .flatten();
            if found.is_some() {
                return found;
            }
        }
        if self.lsof {
            if let Some(t) = app_store_proof().await {
                return Some(t);
            }
        }
        for p in &self.sockets {
            if tokio::net::UnixStream::connect(p).await.is_ok() {
                return Some(Transport::Unix(p.clone()));
            }
        }
        None
    }
}

/// `Discover`가 기억하는 것.
#[derive(Debug, Default)]
struct Found {
    transport: Option<Transport>,
    /// 이때까지는 다시 찾지 않는다(지난번에 찾지 못함).
    miss_until: Option<Instant>,
}

#[derive(Debug, Clone)]
enum Source {
    Off,
    Fixed(Transport),
    Discover(Places),
}

/// tailscaled에 묻는 손잡이.
#[derive(Debug, Clone)]
pub struct Tailnet {
    source: Source,
    /// `Discover`가 마지막으로 찾은 길(또는 찾지 못한 때).
    found: Arc<Mutex<Found>>,
}

impl Default for Tailnet {
    fn default() -> Self {
        Self::off()
    }
}

impl Tailnet {
    /// `explicit`이 있으면 그 소켓을, 없으면 물을 때 흔한 자리에서 찾는다(찾은 길은 기억한다).
    pub fn new(explicit: Option<PathBuf>) -> Self {
        match explicit {
            Some(p) => Self::with(Source::Fixed(Transport::Unix(p))),
            None => Self::with(Source::Discover(Places::system())),
        }
    }

    /// 묻지 않는다(시험·tailscale을 끈 서버).
    pub fn off() -> Self {
        Self::with(Source::Off)
    }

    /// `127.0.0.1:<port>`의 LocalAPI에 `token`으로 묻는다(시험에서 macOS 앱을 흉내 낼 때).
    pub fn tcp(port: u16, token: impl Into<String>) -> Self {
        Self::with(Source::Fixed(Transport::Tcp {
            port,
            token: token.into(),
        }))
    }

    fn with(source: Source) -> Self {
        Self {
            source,
            found: Default::default(),
        }
    }

    /// `peer`가 어느 노드인가. LocalAPI가 없거나, tailnet 주소가 아니거나, 답이 없으면 `None`.
    pub async fn whois(&self, peer: SocketAddr) -> Option<Node> {
        match self.ask(peer).await {
            Ok(node) => node,
            Err(e) => {
                log_once(&format!("tailscale whois 실패: {e:#}"));
                None
            }
        }
    }

    async fn ask(&self, peer: SocketAddr) -> anyhow::Result<Option<Node>> {
        let places = match &self.source {
            Source::Off => return Ok(None),
            Source::Fixed(t) => return whois_timed(t, peer).await,
            Source::Discover(places) => places,
        };
        let known = self.lock().transport.clone();
        let t = match known {
            Some(t) => t,
            None => match self.discover(places, None).await {
                Some(t) => t,
                None => return Ok(None),
            },
        };
        match whois_timed(&t, peer).await {
            Ok(node) => Ok(node),
            Err(e) => {
                // 앱이 다시 떠서 포트·토큰이 바뀌었을 수 있다: 다시 찾아 한 번 더 묻는다.
                self.lock().transport = None;
                match self.discover(places, Some(&t)).await {
                    Some(f) if f != t => whois_timed(&f, peer).await,
                    _ => Err(e),
                }
            }
        }
    }

    /// 길을 찾아 기억한다. 최근에 찾지 못했으면 찾지 않는다(`failed`로 방금 실패한 길은 예외).
    async fn discover(&self, places: &Places, failed: Option<&Transport>) -> Option<Transport> {
        if failed.is_none() {
            let g = self.lock();
            if g.miss_until.is_some_and(|t| Instant::now() < t) {
                return None;
            }
        }
        let found = tokio::time::timeout(DISCOVER_TIMEOUT, places.discover())
            .await
            .unwrap_or_else(|_| {
                log_once("tailscale LocalAPI 찾기 시간 초과");
                None
            });
        let mut g = self.lock();
        g.transport = found.clone();
        g.miss_until = found.is_none().then(|| Instant::now() + places.miss_ttl);
        found
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Found> {
        self.found.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 기기에 묶인 노드(`bound`, 비어 있으면 묶이지 않음)로 이 연결을 받아도 되는가.
    pub async fn allows(&self, bound: &str, peer: SocketAddr) -> bool {
        if bound.is_empty() {
            return true;
        }
        match self.whois(peer).await {
            Some(n) => n.id == bound,
            // 같은 기계 안의 연결(`tailscale serve` 같은 프록시 포함)은 받는다.
            None => peer.ip().is_loopback(),
        }
    }
}

fn log_once(msg: &str) {
    static SEEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_deref() != Some(msg) {
        eprintln!("{msg}");
        *g = Some(msg.to_string());
    }
}

/// macOS 독립 실행형 앱: `dir/ipnport`가 가리키는 포트와 그 포트의 토큰 파일.
/// 폴더·링크·토큰 파일이 모두 `owner` 소유이고 남이 쓸 수 없을 때만 믿는다.
fn macsys_proof(dir: &Path, owner: u32) -> Option<Transport> {
    trusted(dir, owner, true)?;
    let link = dir.join("ipnport");
    trusted(&link, owner, false)?;
    let port = parse_port(std::fs::read_link(&link).ok()?.to_str()?)?;
    PROOF_PREFIXES
        .iter()
        .find_map(|prefix| {
            let file = dir.join(format!("{prefix}{port}"));
            // 토큰 파일이 링크면 따라가지 않는다.
            let meta = trusted(&file, owner, false)?;
            if !meta.file_type().is_file() {
                return None;
            }
            parse_proof_token(&std::fs::read_to_string(&file).ok()?)
        })
        .map(|token| Transport::Tcp { port, token })
}

/// `path`(링크는 따라가지 않음)가 `owner` 소유이고 그룹·남이 쓸 수 없는가. 폴더면 폴더여야 한다.
fn trusted(path: &Path, owner: u32, dir: bool) -> Option<std::fs::Metadata> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let writable_by_others = meta.mode() & 0o022 != 0 && !meta.file_type().is_symlink();
    (meta.uid() == owner && !writable_by_others && meta.is_dir() == dir).then_some(meta)
}

/// macOS App Store 앱: 같은 사용자의 `IPNExtension`이 열어 둔 증명 파일 이름에서 포트·토큰을 읽는다.
async fn app_store_proof() -> Option<Transport> {
    // SAFETY: getuid는 늘 성공하고 아무것도 바꾸지 않는다.
    let uid = unsafe { libc::getuid() };
    let out = tokio::process::Command::new("lsof")
        // 이름 풀지 않기, 조건 모두 맞기(AND), 같은 사용자, IPNExtension으로 시작, 기계용 출력.
        .args(["-n", "-a", &format!("-u{uid}"), "-c", "IPNExtension", "-F"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    let (port, token) = parse_lsof(&String::from_utf8_lossy(&out.stdout))?;
    Some(Transport::Tcp { port, token })
}

/// 포트 번호(`ipnport` 링크의 대상, 증명 파일 이름의 한 칸).
fn parse_port(s: &str) -> Option<u16> {
    s.trim().parse().ok().filter(|p| *p != 0)
}

/// `sameuserproof-<port>` 파일 내용(16진 토큰과 줄바꿈).
fn parse_proof_token(contents: &str) -> Option<String> {
    let t = contents.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// `lsof -F` 출력에서 App Store 앱의 증명 파일을 찾는다:
/// `n…/io.tailscale.ipn.macos/sameuserproof-<port>-<token>`.
fn parse_lsof(out: &str) -> Option<(u16, String)> {
    out.lines().find_map(|line| {
        let (_, rest) = line.split_once(APP_STORE_PROOF)?;
        let (port, token) = rest.split_once('-')?;
        let port = parse_port(port)?;
        let token = token.trim();
        (!token.is_empty() && !token.contains('/')).then(|| (port, token.to_string()))
    })
}

/// LocalAPI의 기본 인증 머리글 값: 사용자 이름은 비우고 비밀번호는 토큰.
fn basic_auth(token: &str) -> String {
    format!("Basic {}", base64(format!(":{token}").as_bytes()))
}

/// 표준 base64(채움 문자 포함). 머리글 하나 때문에 상자를 더하지 않는다.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (b(0) << 16) | (b(1) << 8) | b(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// 한 길로 묻되 [`WHOIS_TIMEOUT`]까지만 기다린다.
async fn whois_timed(t: &Transport, peer: SocketAddr) -> anyhow::Result<Option<Node>> {
    tokio::time::timeout(WHOIS_TIMEOUT, whois_via(t, peer))
        .await
        .map_err(|_| anyhow::anyhow!("시간 초과"))?
}

async fn whois_via(t: &Transport, peer: SocketAddr) -> anyhow::Result<Option<Node>> {
    match t {
        Transport::Unix(p) => {
            let s = tokio::net::UnixStream::connect(p).await?;
            whois_over(s, None, peer).await
        }
        Transport::Tcp { port, token } => {
            let s = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, *port)).await?;
            whois_over(s, Some(basic_auth(token)), peer).await
        }
    }
}

async fn whois_over<S>(
    stream: S,
    auth: Option<String>,
    peer: SocketAddr,
) -> anyhow::Result<Option<Node>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut req = hyper::Request::get(format!("/localapi/v0/whois?addr={peer}"))
        .header(hyper::header::HOST, "local-tailscaled.sock");
    if let Some(a) = auth {
        req = req.header(hyper::header::AUTHORIZATION, a);
    }
    let resp = sender
        .send_request(req.body(Empty::<Bytes>::new())?)
        .await?;
    let status = resp.status();
    if status == hyper::StatusCode::UNAUTHORIZED || status == hyper::StatusCode::FORBIDDEN {
        // 토큰이 낡았다(앱이 다시 떴다). 실패로 돌려 다시 찾게 한다.
        anyhow::bail!("LocalAPI가 거절했다({status})");
    }
    if !status.is_success() {
        // tailnet 밖 주소는 404 등으로 답한다.
        return Ok(None);
    }
    let body = resp.into_body().collect().await?.to_bytes();
    let v: Value = serde_json::from_slice(&body)?;
    Ok(parse_whois(&v))
}

/// LocalAPI whois 응답에서 노드를 꺼낸다.
pub fn parse_whois(v: &Value) -> Option<Node> {
    let node = &v["Node"];
    let id = node["StableID"].as_str().filter(|s| !s.is_empty())?;
    let name = node["ComputedName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| node["Name"].as_str())
        .unwrap_or_default()
        .trim_end_matches('.');
    Some(Node {
        id: id.to_string(),
        name: name.to_string(),
        user: v["UserProfile"]["LoginName"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use serde_json::json;

    #[test]
    fn parses_localapi_whois() {
        let v = json!({
            "Node": {"ID": 7, "StableID": "nABC123", "Name": "pixel.tail1234.ts.net.", "ComputedName": "pixel"},
            "UserProfile": {"LoginName": "me@example.com"}
        });
        let n = parse_whois(&v).unwrap();
        assert_eq!(n.id, "nABC123");
        assert_eq!(n.name, "pixel");
        assert_eq!(n.user, "me@example.com");
        let only_name = json!({"Node": {"StableID": "n1", "Name": "box.ts.net."}});
        assert_eq!(parse_whois(&only_name).unwrap().name, "box.ts.net");
        assert!(parse_whois(&json!({"Node": {}})).is_none());
    }

    #[tokio::test]
    async fn unbound_devices_and_missing_tailscaled() {
        let off = Tailnet::off();
        let lan: SocketAddr = "192.168.0.9:5000".parse().unwrap();
        let lo: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        assert!(off.whois(lan).await.is_none());
        // 묶이지 않은 기기는 어디서든.
        assert!(off.allows("", lan).await);
        // 묶인 기기인데 답이 없으면 루프백만.
        assert!(!off.allows("nABC", lan).await);
        assert!(off.allows("nABC", lo).await);
    }

    #[test]
    fn parses_ipnport_and_sameuserproof() {
        assert_eq!(parse_port("49152"), Some(49152));
        assert_eq!(parse_port("49152\n"), Some(49152));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("70000"), None);
        assert_eq!(parse_port("ro"), None);
        assert_eq!(
            parse_proof_token("0a1b2c3d4e5f60718293\n").as_deref(),
            Some("0a1b2c3d4e5f60718293")
        );
        assert_eq!(parse_proof_token(" \n"), None);
    }

    fn write_macsys(dir: &Path, prefix: &str, port: u16, token: &str) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "ipnport" || name.starts_with("sameuserproof-") {
                std::fs::remove_file(e.path()).unwrap();
            }
        }
        std::os::unix::fs::symlink(port.to_string(), dir.join("ipnport")).unwrap();
        std::fs::write(dir.join(format!("{prefix}{port}")), format!("{token}\n")).unwrap();
    }

    fn temp_dir() -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = jc_core::short_temp_root("jctu");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    fn me() -> u32 {
        // SAFETY: getuid는 늘 성공하고 아무것도 바꾸지 않는다.
        unsafe { libc::getuid() }
    }

    fn places(dir: &Path, miss_ttl: Duration) -> Places {
        Places {
            sockets: vec![dir.join("tailscaled.sock")],
            mac_dir: Some(dir.to_path_buf()),
            mac_owner: me(),
            lsof: false,
            miss_ttl,
        }
    }

    #[test]
    fn reads_the_macsys_proof_files() {
        let dir = temp_dir();
        assert_eq!(macsys_proof(&dir, me()), None);
        write_macsys(&dir, "sameuserproof-", 49152, "abcdef0123");
        assert_eq!(
            macsys_proof(&dir, me()),
            Some(Transport::Tcp {
                port: 49152,
                token: "abcdef0123".into()
            })
        );
        // admin 그룹이 아니면 읽기 전용 토큰만 보인다.
        write_macsys(&dir, "sameuserproof-ro-", 49153, "0123abcdef");
        assert_eq!(
            macsys_proof(&dir, me()),
            Some(Transport::Tcp {
                port: 49153,
                token: "0123abcdef".into()
            })
        );
        // 포트 링크만 있고 토큰 파일이 없으면 못 쓴다.
        std::fs::remove_file(dir.join("sameuserproof-ro-49153")).unwrap();
        assert_eq!(macsys_proof(&dir, me()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefers_the_read_only_token() {
        let dir = temp_dir();
        write_macsys(&dir, "sameuserproof-", 49152, "readwrite");
        std::fs::write(dir.join("sameuserproof-ro-49152"), "readonly\n").unwrap();
        assert_eq!(
            macsys_proof(&dir, me()),
            Some(Transport::Tcp {
                port: 49152,
                token: "readonly".into()
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn distrusts_files_others_could_plant() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        write_macsys(&dir, "sameuserproof-ro-", 49152, "tok");
        assert!(macsys_proof(&dir, me()).is_some());
        // 다른 소유자(실제로는 root가 아닌 사용자).
        assert_eq!(macsys_proof(&dir, me() + 1), None);
        // 남이 쓸 수 있는 토큰 파일.
        let tok = dir.join("sameuserproof-ro-49152");
        std::fs::set_permissions(&tok, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(macsys_proof(&dir, me()), None);
        std::fs::set_permissions(&tok, std::fs::Permissions::from_mode(0o644)).unwrap();
        // 남이 쓸 수 있는 폴더.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(macsys_proof(&dir, me()), None);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // 토큰 파일이 링크면 따라가지 않는다.
        std::fs::remove_file(&tok).unwrap();
        std::fs::write(dir.join("elsewhere"), "tok\n").unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), &tok).unwrap();
        assert_eq!(macsys_proof(&dir, me()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_lsof_output() {
        // `lsof -n -a -u501 -c IPNExtension -F`: 프로세스(p), 파일(f) 줄 다음 이름(n) 줄.
        let out = "p812\ncIPNExtension\nu501\nfcwd\nn/\nftxt\n\
            n/Applications/Tailscale.app/Contents/PlugIns/IPNExtension.appex/Contents/MacOS/IPNExtension\n\
            f3\nn/Users/x/Library/Group Containers/io.tailscale.ipn.macos/IPN/tailscaled.log.conf\n\
            f12\nn/Users/x/Library/Group Containers/io.tailscale.ipn.macos/sameuserproof-49152-abcdef0123\n\
            f13\nn127.0.0.1:49152\n";
        assert_eq!(parse_lsof(out), Some((49152, "abcdef0123".into())));
        // 팀 접두가 붙은 그룹 컨테이너 이름.
        let team = "p9\nf7\nn/Users/y/Library/Group Containers/W5364U7YZB.io.tailscale.ipn.macos/sameuserproof-50001-0a1b2c3d4e5f60718293\n";
        assert_eq!(
            parse_lsof(team),
            Some((50001, "0a1b2c3d4e5f60718293".into()))
        );
        assert_eq!(parse_lsof(""), None);
        assert_eq!(parse_lsof("p812\ncIPNExtension\nf3\nn/dev/null\n"), None);
        // 포트가 아닌 칸이나 빈 토큰은 건너뛴다.
        assert_eq!(
            parse_lsof("n/G/io.tailscale.ipn.macos/sameuserproof-ro-1-x\nn/G/io.tailscale.ipn.macos/sameuserproof-49152-\n"),
            None
        );
    }

    #[test]
    fn basic_auth_has_an_empty_user() {
        assert_eq!(basic_auth("abcdef0123"), "Basic OmFiY2RlZjAxMjM=");
        assert_eq!(basic_auth(""), "Basic Og==");
        for (raw, enc) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("foobar", "Zm9vYmFy"),
            ("Aladdin:open sesame", "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="),
        ] {
            assert_eq!(base64(raw.as_bytes()), enc, "{raw}");
        }
    }

    #[test]
    fn transport_debug_hides_the_token() {
        let t = Transport::Tcp {
            port: 49152,
            token: "s3cret".into(),
        };
        let s = format!("{t:?}");
        assert!(s.contains("49152") && !s.contains("s3cret"), "{s}");
    }

    /// 가짜 macOS 앱 LocalAPI: `Authorization`이 `want`(이미 인코딩한 값)이면 `id` 노드라고,
    /// 아니면 401로 답한다. 받은 요청과 거절한 요청을 센다.
    struct FakeApp {
        port: u16,
        task: tokio::task::JoinHandle<()>,
        hits: Arc<std::sync::atomic::AtomicUsize>,
        rejected: Arc<std::sync::atomic::AtomicUsize>,
    }

    async fn fake_app(want: &str, id: &str) -> FakeApp {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let want = want.to_string();
        let id = id.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let rejected = Arc::new(AtomicUsize::new(0));
        let (h, r) = (hits.clone(), rejected.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else {
                    break;
                };
                let (want, id, h, r) = (want.clone(), id.clone(), h.clone(), r.clone());
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(
                        move |req: hyper::Request<hyper::body::Incoming>| {
                            let ok = req
                                .headers()
                                .get(hyper::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                == Some(want.as_str());
                            h.fetch_add(1, Ordering::SeqCst);
                            if !ok {
                                r.fetch_add(1, Ordering::SeqCst);
                            }
                            let body = json!({"Node": {"StableID": id}}).to_string();
                            async move {
                                let resp = if ok {
                                    hyper::Response::new(Full::new(Bytes::from(body)))
                                } else {
                                    hyper::Response::builder()
                                        .status(401)
                                        .body(Full::new(Bytes::new()))
                                        .unwrap()
                                };
                                Ok::<_, std::convert::Infallible>(resp)
                            }
                        },
                    );
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });
        FakeApp {
            port,
            task,
            hits,
            rejected,
        }
    }

    #[tokio::test]
    async fn tcp_whois_sends_the_token() {
        use std::sync::atomic::Ordering;
        // 구현의 인코더와 따로 적은 값: base64(":abcdef0123").
        let app = fake_app("Basic OmFiY2RlZjAxMjM=", "nMAC").await;
        let peer: SocketAddr = "100.64.0.2:5000".parse().unwrap();
        let n = Tailnet::tcp(app.port, "abcdef0123")
            .whois(peer)
            .await
            .unwrap();
        assert_eq!(n.id, "nMAC");
        assert!(Tailnet::tcp(app.port, "wrong").whois(peer).await.is_none());
        assert_eq!(app.hits.load(Ordering::SeqCst), 2);
        assert_eq!(app.rejected.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn skips_a_stale_socket_file() {
        let dir = temp_dir();
        // 듣는 쪽이 없는 소켓 파일이 남아 있다.
        drop(std::os::unix::net::UnixListener::bind(dir.join("tailscaled.sock")).unwrap());
        assert!(dir.join("tailscaled.sock").exists());
        let app = fake_app(&basic_auth("tok"), "nAPP").await;
        write_macsys(&dir, "sameuserproof-ro-", app.port, "tok");
        let tn = Tailnet::with(Source::Discover(places(&dir, MISS_TTL)));
        let peer: SocketAddr = "100.64.0.2:5000".parse().unwrap();
        assert_eq!(tn.whois(peer).await.unwrap().id, "nAPP");
        // macOS 앱 파일이 없으면 남은 소켓은 고르지 않는다.
        std::fs::remove_file(dir.join("ipnport")).unwrap();
        assert_eq!(places(&dir, MISS_TTL).discover().await, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_miss_is_remembered_for_a_while() {
        let dir = temp_dir();
        let tn = Tailnet::with(Source::Discover(places(&dir, Duration::from_secs(60))));
        let peer: SocketAddr = "100.64.0.2:5000".parse().unwrap();
        assert!(tn.whois(peer).await.is_none());
        let app = fake_app(&basic_auth("tok"), "nAPP").await;
        write_macsys(&dir, "sameuserproof-ro-", app.port, "tok");
        // 찾지 못한 뒤 한동안은 다시 찾지 않는다.
        assert!(tn.whois(peer).await.is_none());
        // 잊는 시간이 지나면(여기서는 0) 다시 찾는다.
        let tn0 = Tailnet::with(Source::Discover(places(&dir, Duration::ZERO)));
        assert!(tn0.whois(peer).await.is_some());
        tn.lock().miss_until = None;
        assert_eq!(tn.whois(peer).await.unwrap().id, "nAPP");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn finds_the_app_again_after_it_restarts() {
        let dir = temp_dir();
        let tn = Tailnet::with(Source::Discover(places(&dir, Duration::ZERO)));
        let peer: SocketAddr = "100.64.0.2:5000".parse().unwrap();
        // 아직 아무것도 없다.
        assert!(tn.whois(peer).await.is_none());

        let app1 = fake_app(&basic_auth("tok1"), "nONE").await;
        write_macsys(&dir, "sameuserproof-", app1.port, "tok1");
        assert_eq!(tn.whois(peer).await.unwrap().id, "nONE");

        // 앱이 다시 떠서 포트와 토큰이 바뀐다. 기억한 길이 실패하면 다시 찾는다.
        app1.task.abort();
        let _ = app1.task.await;
        let app2 = fake_app(&basic_auth("tok2"), "nTWO").await;
        write_macsys(&dir, "sameuserproof-ro-", app2.port, "tok2");
        assert_eq!(tn.whois(peer).await.unwrap().id, "nTWO");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
