//! 어디에 붙나. 유닉스 소켓 또는 TCP 주소 + 토큰.

use anyhow::{Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 서버가 남긴 연결 정보 파일(워크스페이스 기준).
pub const SERVER_JSON: &str = ".jadecode/server.json";

/// 소켓 경로를 바로 정하는 환경 변수.
pub const SOCKET_ENV: &str = "JADECODE_SOCKET";

/// 서버 주소.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// 유닉스 소켓 위의 WebSocket.
    Unix(PathBuf),
    /// TCP 위의 WebSocket. 붙을 때 `Authorization: Bearer <token>`을 낸다.
    Tcp { addr: String, token: String },
}

impl Endpoint {
    pub fn unix(p: impl Into<PathBuf>) -> Self {
        Endpoint::Unix(p.into())
    }

    /// 워크스페이스의 서버를 찾는다. 차례로
    /// 1. `JADECODE_SOCKET`,
    /// 2. `.jadecode/server.json`의 `socket`, 또는 TCP `endpoint.addr` + `endpoint.token`,
    /// 3. `jc_core::workspace::default_socket`(긴 경로는 해시한 짧은 경로).
    ///
    /// 살아 있는지는 보지 않는다(`probe_alive`).
    pub fn discover(root: &Path) -> Self {
        if let Some(p) = std::env::var_os(SOCKET_ENV).filter(|p| !p.is_empty()) {
            return Endpoint::Unix(PathBuf::from(p));
        }
        if let Ok(Some(ep)) = Self::from_server_json(&root.join(SERVER_JSON)) {
            return ep;
        }
        Endpoint::Unix(jc_core::workspace::default_socket(root))
    }

    /// `server.json`을 읽는다. 파일이 없거나 쓸 칸이 없으면 `None`.
    pub fn from_server_json(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let v: Value =
            serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(Self::from_server_info(&v))
    }

    /// `server.json` 값에서 주소를 꺼낸다. `socket`이 먼저다.
    pub fn from_server_info(v: &Value) -> Option<Self> {
        if let Some(p) = v["socket"].as_str().filter(|s| !s.is_empty()) {
            return Some(Endpoint::Unix(PathBuf::from(p)));
        }
        let ep = &v["endpoint"];
        match ep["transport"].as_str() {
            Some("tcp") => {
                let addr = ep["addr"].as_str().filter(|s| !s.is_empty())?;
                let token = ep["token"].as_str().unwrap_or("");
                Some(Endpoint::Tcp {
                    addr: addr.to_string(),
                    token: token.to_string(),
                })
            }
            Some("unix") => ep["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|p| Endpoint::Unix(PathBuf::from(p))),
            _ => None,
        }
    }

    /// WebSocket 요청 주소. 경로는 서버가 보지 않는다.
    pub(crate) fn ws_url(&self) -> String {
        match self {
            Endpoint::Unix(_) => "ws://localhost/jadecode".to_string(),
            Endpoint::Tcp { addr, .. } => format!("ws://{addr}/jadecode"),
        }
    }
}

impl From<PathBuf> for Endpoint {
    fn from(p: PathBuf) -> Self {
        Endpoint::Unix(p)
    }
}

impl From<&Path> for Endpoint {
    fn from(p: &Path) -> Self {
        Endpoint::Unix(p.to_path_buf())
    }
}

/// 사람이 읽는 주소. 토큰은 내보이지 않는다.
impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Unix(p) => write!(f, "{}", p.display()),
            Endpoint::Tcp { addr, .. } => write!(f, "tcp://{addr}"),
        }
    }
}

/// 실제로 붙어 보는지(파일만 남은 죽은 소켓을 거른다). WebSocket 인사는 하지 않는다.
pub fn probe_alive(ep: &Endpoint) -> bool {
    match ep {
        Endpoint::Unix(p) => std::os::unix::net::UnixStream::connect(p).is_ok(),
        Endpoint::Tcp { addr, .. } => {
            use std::net::ToSocketAddrs;
            let Ok(addrs) = addr.to_socket_addrs() else {
                return false;
            };
            addrs.into_iter().any(|a| {
                std::net::TcpStream::connect_timeout(&a, Duration::from_millis(500)).is_ok()
            })
        }
    }
}
