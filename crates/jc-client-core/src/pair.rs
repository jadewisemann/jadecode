//! 휴대폰·원격 데스크톱의 짝짓기: QR(또는 붙여 넣은) URI → 기기 토큰.
//!
//! 순서: URI를 푼다 → 인증 없이 붙어 `server.hello`로 워크스페이스 id를 확인한다(QR의 `ws=`와
//! 다르면 멈춘다) → `pairing.exchange`로 토큰을 받는다 → 그 토큰으로 다시 붙어 인사가 되는지
//! 본다. 토큰 보관(Keychain·Keystore)은 부르는 쪽 몫이다.

use crate::board::Connection;
use anyhow::{bail, Context, Result};
use serde_json::json;

/// `jadecode://pair?host=..&port=..&ws=..&v=2#code=..`를 푼 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairUri {
    pub host: String,
    pub port: u16,
    pub workspace_id: String,
    pub code: String,
}

impl PairUri {
    pub fn parse(uri: &str) -> Result<Self> {
        let rest = uri
            .trim()
            .strip_prefix("jadecode://pair?")
            .context("jadecode://pair 주소가 아니다")?;
        let (query, frag) = rest.split_once('#').context("주소에 코드(#code=)가 없다")?;
        let code = frag
            .strip_prefix("code=")
            .context("주소에 코드(#code=)가 없다")?
            .to_string();
        let (mut host, mut port, mut ws) = (None, None, None);
        for kv in query.split('&') {
            match kv.split_once('=') {
                Some(("host", v)) => host = Some(v.to_string()),
                Some(("port", v)) => port = v.parse().ok(),
                Some(("ws", v)) => ws = Some(v.to_string()),
                _ => {}
            }
        }
        Ok(Self {
            host: host.context("주소에 host가 없다")?,
            port: port.context("주소에 port가 없다")?,
            workspace_id: ws.context("주소에 ws가 없다")?,
            code,
        })
    }

    /// 붙을 WebSocket 주소. IPv6 주소는 대괄호로 감싼다.
    pub fn url(&self) -> String {
        let h = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("ws://{h}:{}/jadecode", self.port)
    }
}

/// 짝짓기 결과. `token`은 비밀이다.
#[derive(Debug, Clone)]
pub struct Paired {
    pub url: String,
    pub token: String,
    pub device_id: String,
    pub workspace_id: String,
    pub scopes: Vec<String>,
}

impl Paired {
    /// 이 서버로 붙는 연결.
    pub fn connection(&self) -> Connection {
        Connection::tcp(self.url.clone(), Some(self.token.clone()))
    }
}

/// 이 기기를 소개하는 말.
#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub name: String,
    pub platform: String,
    pub app_version: String,
}

/// URI로 짝짓는다.
pub async fn pair(uri: &str, device: &DeviceInfo) -> Result<Paired> {
    let p = PairUri::parse(uri)?;
    let url = p.url();
    let mut anon = Connection::tcp(url.clone(), None)
        .open_rpc()
        .await
        .with_context(|| format!("서버에 붙을 수 없다: {url}"))?;
    let hello = anon.hello_info().clone();
    match hello["workspace_id"].as_str() {
        Some(id) if id == p.workspace_id => {}
        Some(id) => bail!(
            "다른 워크스페이스다(QR {} ≠ 서버 {id}). QR을 다시 받아라",
            p.workspace_id
        ),
        None => bail!("서버가 짝짓기를 모른다(옛 판). 서버를 업데이트하라"),
    }
    let r = anon
        .call(
            "pairing.exchange",
            json!({"code": p.code, "device": {
                "name": device.name, "platform": device.platform, "app_version": device.app_version}}),
        )
        .await
        .context("코드를 바꾸지 못했다(만료됐거나 이미 썼을 수 있다)")?;
    let paired = Paired {
        url,
        token: r["token"]
            .as_str()
            .context("응답에 토큰이 없다")?
            .to_string(),
        device_id: r["device_id"].as_str().unwrap_or_default().to_string(),
        workspace_id: p.workspace_id,
        scopes: r["scopes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    };
    // 받은 토큰으로 다시 붙어 본다. 되면 "짝지음"이다.
    let check = paired
        .connection()
        .open_rpc()
        .await
        .context("받은 토큰으로 다시 붙지 못했다")?;
    if check.scope() == "pair" {
        bail!("받은 토큰이 받아들여지지 않았다");
    }
    Ok(paired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uri() {
        let p = PairUri::parse("jadecode://pair?host=100.64.0.2&port=7700&ws=w-1&v=2#code=ABCD")
            .unwrap();
        assert_eq!(p.url(), "ws://100.64.0.2:7700/jadecode");
        assert_eq!(p.code, "ABCD");
        assert_eq!(p.workspace_id, "w-1");
        let v6 = PairUri::parse("jadecode://pair?host=fd7a::1&port=1&ws=w&v=2#code=X").unwrap();
        assert_eq!(v6.url(), "ws://[fd7a::1]:1/jadecode");
        assert!(PairUri::parse("https://x").is_err());
        assert!(PairUri::parse("jadecode://pair?host=a&port=1&ws=w").is_err());
    }
}
