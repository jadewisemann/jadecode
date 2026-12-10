//! Tailscale LocalAPI whois: 원격 연결이 어느 tailnet 노드에서 왔는지 묻는다.
//!
//! - 짝지을 때 연결해 온 노드(`StableID`)를 기기에 묶는다(`devices.node_id`).
//! - 그 뒤 묶인 기기의 토큰으로 붙으면 다시 묻고, 다른 노드면 연결을 4401로 닫는다.
//!   토큰이 새어 나가도 다른 기계에서는 쓸 수 없다.
//! - tailscaled가 없거나(데스크톱 앱만 깔린 macOS 등) 답하지 않으면 묶지 않는다. 묶인 기기인데
//!   답이 없으면, 루프백 연결만 받고 나머지는 거절한다(닫힌 쪽으로 실패).
//!
//! LocalAPI는 tailscaled의 Unix 소켓 위 HTTP다: `GET /localapi/v0/whois?addr=<ip:port>`.

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// tailscaled 소켓을 찾는 곳(Linux 배포판, macOS의 오픈소스 tailscaled).
const DEFAULT_SOCKETS: &[&str] = &[
    "/var/run/tailscale/tailscaled.sock",
    "/run/tailscale/tailscaled.sock",
];

/// 한 번 묻는 데 기다리는 시간.
const WHOIS_TIMEOUT: Duration = Duration::from_secs(2);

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

/// tailscaled에 묻는 손잡이.
#[derive(Debug, Clone, Default)]
pub struct Tailnet {
    socket: Option<PathBuf>,
}

impl Tailnet {
    /// `explicit`이 있으면 그 소켓을, 없으면 흔한 자리에서 찾은 소켓을 쓴다.
    pub fn new(explicit: Option<PathBuf>) -> Self {
        let socket = explicit.or_else(|| {
            DEFAULT_SOCKETS
                .iter()
                .map(PathBuf::from)
                .find(|p| p.exists())
        });
        Self { socket }
    }

    /// 묻지 않는다(시험·tailscale을 끈 서버).
    pub fn off() -> Self {
        Self { socket: None }
    }

    pub fn socket(&self) -> Option<&Path> {
        self.socket.as_deref()
    }

    /// `peer`가 어느 노드인가. tailscaled가 없거나, tailnet 주소가 아니거나, 답이 없으면 `None`.
    pub async fn whois(&self, peer: SocketAddr) -> Option<Node> {
        let socket = self.socket.as_ref()?;
        match tokio::time::timeout(WHOIS_TIMEOUT, whois_at(socket, peer)).await {
            Ok(Ok(node)) => node,
            Ok(Err(e)) => {
                log_once(&format!("tailscale whois 실패: {e}"));
                None
            }
            Err(_) => {
                log_once("tailscale whois 시간 초과");
                None
            }
        }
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

async fn whois_at(socket: &Path, peer: SocketAddr) -> anyhow::Result<Option<Node>> {
    let stream = tokio::net::UnixStream::connect(socket).await?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = hyper::Request::get(format!("/localapi/v0/whois?addr={peer}"))
        .header(hyper::header::HOST, "local-tailscaled.sock")
        .body(Empty::<Bytes>::new())?;
    let resp = sender.send_request(req).await?;
    if !resp.status().is_success() {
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
}
