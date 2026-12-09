//! 아주 작은 HTTP/1.1: 연결 하나에 요청 하나(`Connection: close`).
//! 머리는 16KB, 본문은 64KB까지만 받는다.

use anyhow::{bail, Result};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_HEAD: usize = 16 * 1024;
pub const MAX_BODY: usize = 64 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    /// 경로(물음표 앞).
    pub path: String,
    /// 물음표 뒤.
    pub query: String,
    /// 이름은 소문자.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// 쿠키 하나.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == "cookie")
            .flat_map(|(_, v)| v.split(';'))
            .find_map(|kv| {
                let (k, v) = kv.trim().split_once('=')?;
                (k == name).then_some(v)
            })
    }

    /// 쿼리 값 하나(퍼센트 인코딩을 푼다).
    pub fn param(&self, name: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| percent_decode(v))
        })
    }
}

/// 요청 하나를 읽는다.
pub async fn read_request<S: AsyncReadExt + Unpin>(sock: &mut S) -> Result<Request> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let (head_len, mut req) = loop {
        let n = tokio::time::timeout(READ_TIMEOUT, sock.read(&mut chunk)).await??;
        if n == 0 {
            bail!("연결이 닫혔다");
        }
        buf.extend_from_slice(&chunk[..n]);
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut r = httparse::Request::new(&mut headers);
        match r.parse(&buf)? {
            httparse::Status::Complete(len) => {
                let target = r.path.unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let req = Request {
                    method: r.method.unwrap_or("").to_string(),
                    path: path.to_string(),
                    query: query.to_string(),
                    headers: r
                        .headers
                        .iter()
                        .map(|h| {
                            (
                                h.name.to_ascii_lowercase(),
                                String::from_utf8_lossy(h.value).into_owned(),
                            )
                        })
                        .collect(),
                    body: vec![],
                };
                break (len, req);
            }
            httparse::Status::Partial => {
                if buf.len() > MAX_HEAD {
                    bail!("머리가 너무 길다");
                }
            }
        }
    };
    if req.header("transfer-encoding").is_some() {
        bail!("chunked 본문은 받지 않는다");
    }
    let want: usize = match req.header("content-length") {
        Some(v) => v.trim().parse()?,
        None => 0,
    };
    if want > MAX_BODY {
        bail!("본문이 너무 크다");
    }
    let mut body = buf[head_len..].to_vec();
    while body.len() < want {
        let n = tokio::time::timeout(READ_TIMEOUT, sock.read(&mut chunk)).await??;
        if n == 0 {
            bail!("본문 중간에 연결이 닫혔다");
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(want);
    req.body = body;
    Ok(req)
}

/// 응답 하나.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: body.into(),
        }
    }

    pub fn json(status: u16, v: &serde_json::Value) -> Self {
        Self::new(status, "application/json; charset=utf-8", v.to_string())
    }

    /// `{"error": 글}`.
    pub fn error(status: u16, msg: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": msg }))
    }

    pub fn with(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub async fn write<S: AsyncWriteExt + Unpin>(&self, sock: &mut S) -> Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (k, v) in &self.headers {
            // 머리 값에 줄바꿈이 끼지 않게 한다.
            let v: String = v.chars().filter(|c| *c != '\r' && *c != '\n').collect();
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.body.len()
        ));
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(&self.body).await?;
        sock.flush().await?;
        Ok(())
    }
}

fn reason(s: u16) -> &'static str {
    match s {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|x| u8::from_str_radix(x, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 표준 base64(CSP 해시용).
pub fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (c.get(1).copied().unwrap_or(0) as u32) << 8
            | c.get(2).copied().unwrap_or(0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        o.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("work%2Fp1%2Fc"), "work/p1/c");
        assert_eq!(percent_decode("a+b%"), "a b%");
        assert_eq!(percent_decode("%ED%95%9C"), "한");
    }

    #[tokio::test]
    async fn reads_a_request_with_body() {
        let raw = b"POST /api/x?a=1 HTTP/1.1\r\nHost: h\r\nCookie: a=1; jc_s=tok\r\nContent-Length: 2\r\n\r\n{}";
        let mut r = &raw[..];
        let req = read_request(&mut r).await.unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/x");
        assert_eq!(req.param("a").as_deref(), Some("1"));
        assert_eq!(req.cookie("jc_s"), Some("tok"));
        assert_eq!(req.body, b"{}");
    }
}
