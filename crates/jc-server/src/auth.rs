//! 짝짓기와 기기 토큰.
//!
//! - 짝짓기 코드: 헷갈리는 글자(I·L·O·0·1)를 뺀 12자. 해시만 저장하고 5분 뒤 만료된다.
//! - 코드를 내면 기기와 오래 사는 토큰을 만든다. 토큰도 해시만 저장한다. 통제 수단은 해지다.
//! - 원격 연결은 `Authorization: Bearer <토큰>`으로 기기임을 밝힌다.

use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 12;
/// 원격 연결이 가질 수 있는 범위 이름(기기에 줄 수 있는 것).
pub const DEVICE_SCOPES: &[&str] = &["read", "act"];

fn random_bytes<const N: usize>() -> [u8; N] {
    rand::random()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hash(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

/// 새 짝짓기 코드(12자).
pub fn new_code() -> String {
    // 거절 표본 추출로 치우침 없이 고른다.
    let mut out = String::with_capacity(CODE_LEN);
    while out.len() < CODE_LEN {
        for b in random_bytes::<32>() {
            let limit = 256 - (256 % ALPHABET.len());
            if (b as usize) < limit && out.len() < CODE_LEN {
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    out
}

/// 사람이 읽기 쉽게 4자씩 끊는다(`ABCD-EFGH-JKMN`).
pub fn display_code(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).to_string())
        .collect::<Vec<_>>()
        .join("-")
}

/// 입력한 코드를 저장할 때의 모양으로(대문자, 끊는 글자 없음).
pub fn normalize_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn new_token() -> String {
    format!("jcd_{}", hex(&random_bytes::<32>()))
}

pub fn new_device_id() -> String {
    format!("dev_{}", hex(&random_bytes::<6>()))
}

/// 요청한 범위 중 기기에 줄 수 있는 것만(비면 `read`·`act`).
pub fn device_scopes(asked: &[String]) -> Vec<String> {
    let v: Vec<String> = asked
        .iter()
        .filter(|s| DEVICE_SCOPES.contains(&s.as_str()))
        .cloned()
        .collect();
    if v.is_empty() {
        DEVICE_SCOPES.iter().map(|s| s.to_string()).collect()
    } else {
        v
    }
}

/// 기기 범위 목록 → 연결 범위(가장 높은 것, 최대 `Act`).
pub fn scope_of(scopes: &[String]) -> crate::rpc::Scope {
    use crate::rpc::Scope;
    if scopes.iter().any(|s| s == "act") {
        Scope::Act
    } else if scopes.iter().any(|s| s == "read") {
        Scope::Read
    } else {
        Scope::Pair
    }
}

/// `jadecode://pair?...#code=` URI. 코드는 조각(#)에 둬서 요청 줄·로그에 남지 않게 한다.
pub fn pair_uri(host: Option<&str>, port: Option<u16>, workspace_id: &str, code: &str) -> String {
    let mut q = vec![];
    if let Some(h) = host {
        q.push(format!("host={h}"));
    }
    if let Some(p) = port {
        q.push(format!("port={p}"));
    }
    q.push(format!("ws={workspace_id}"));
    q.push("v=2".into());
    format!("jadecode://pair?{}#code={code}", q.join("&"))
}

/// 코드 교환 시도 속도 제한(서버 전체, 1분에 `max`번).
pub struct RateLimit {
    hits: Mutex<VecDeque<Instant>>,
    max: usize,
    window: Duration,
}

impl RateLimit {
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            hits: Mutex::new(VecDeque::new()),
            max,
            window,
        }
    }

    pub fn allow(&self) -> bool {
        let mut h = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while h
            .front()
            .is_some_and(|t| now.duration_since(*t) > self.window)
        {
            h.pop_front();
        }
        if h.len() >= self.max {
            return false;
        }
        h.push_back(now);
        true
    }
}

impl Default for RateLimit {
    fn default() -> Self {
        Self::new(10, Duration::from_secs(60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let c = new_code();
        assert_eq!(c.len(), CODE_LEN);
        assert!(c.bytes().all(|b| ALPHABET.contains(&b)));
        assert_ne!(c, new_code());
        let shown = display_code(&c);
        assert_eq!(shown.len(), 14);
        assert_eq!(normalize_code(&shown.to_lowercase()), c);
    }

    #[test]
    fn scopes_are_capped() {
        let s = device_scopes(&["admin".into(), "read".into()]);
        assert_eq!(s, vec!["read"]);
        assert_eq!(scope_of(&s), crate::rpc::Scope::Read);
        assert_eq!(scope_of(&device_scopes(&[])), crate::rpc::Scope::Act);
    }

    #[test]
    fn uri_keeps_code_in_fragment() {
        let u = pair_uri(Some("mac.tail.ts.net"), Some(7700), "w1", "ABCD");
        assert_eq!(
            u,
            "jadecode://pair?host=mac.tail.ts.net&port=7700&ws=w1&v=2#code=ABCD"
        );
    }

    #[test]
    fn rate_limit() {
        let r = RateLimit::new(2, Duration::from_secs(60));
        assert!(r.allow() && r.allow());
        assert!(!r.allow());
    }
}
