//! 개발 서버 미리보기: 머신 안에서 뜬 개발 서버(`127.0.0.1:<port>`)를 이름을 붙여
//! 서버 주소의 포트 하나로 내놓는다(berth `run`, Vercel portless와 같은 일).
//!
//! - 미리보기마다 포트를 하나씩 연다. 경로로 나누면 절대 경로 자산과 HMR 웹소켓이 깨지므로
//!   포트로 나눈다. 이름은 다시 등록해도 같은 포트를 받는다(`state.sqlite`에 남긴다).
//! - 휴대폰은 앱이 아니라 시스템 브라우저로 연다. 그래서 브라우저 쪽 인증은 쿠키다:
//!   `preview.open`(범위 act)이 1회용 입장권이 붙은 주소를 주고, 입장(`/__jc/enter`)하면
//!   미리보기마다 다른 비밀을 `HttpOnly` 쿠키로 심는다. 쿠키가 없으면 401이다.
//! - 쿠키는 포트를 가리지 않으므로 이름에 포트를 넣고, 개발 서버로 넘길 때는 `jc_pv_` 쿠키를 모두 뺀다.
//! - 기기를 해지하면 모든 비밀을 바꾼다(그 브라우저의 쿠키가 더는 통하지 않는다).

use anyhow::{bail, Result};
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderValue, COOKIE, HOST, LOCATION, SET_COOKIE};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// 입장권 유효 시간.
pub const TICKET_TTL: Duration = Duration::from_secs(120);
/// 입장 경로.
pub const ENTER_PATH: &str = "/__jc/enter";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PreviewInfo {
    pub name: String,
    /// 개발 서버 포트(`127.0.0.1`).
    pub target_port: u16,
    /// 바깥에 연 포트.
    pub listen_port: u16,
    pub project: String,
    pub card: String,
    /// 등록한 쪽(`instance:<id>`, `human:...`).
    pub actor: String,
    pub created_ms: u64,
}

/// 미리보기 포트를 열 곳.
#[derive(Debug, Clone)]
pub struct PreviewConfig {
    pub host: IpAddr,
    /// 첫 포트. `base..base+count`에서 고른다.
    pub base: u16,
    pub count: u16,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            host: IpAddr::from([127, 0, 0, 1]),
            base: 4800,
            count: 64,
        }
    }
}

/// 살아 있는 미리보기 하나(프록시 연결들이 함께 든다).
struct Live {
    target: AtomicU16,
    listen_port: u16,
    secret: RwLock<String>,
    closed: AtomicBool,
}

impl Live {
    fn cookie_name(&self) -> String {
        format!("jc_pv_{}", self.listen_port)
    }
}

struct Entry {
    info: PreviewInfo,
    live: Arc<Live>,
    task: tokio::task::JoinHandle<()>,
}

pub struct Previews {
    cfg: PreviewConfig,
    db: Option<Arc<crate::state::StateDb>>,
    entries: Mutex<BTreeMap<String, Entry>>,
    /// 입장권 해시 → (이름, 만료).
    tickets: Arc<Mutex<HashMap<String, (String, Instant)>>>,
}

/// `preview.open`의 답.
#[derive(Debug, Clone, Serialize)]
pub struct Opened {
    pub name: String,
    pub port: u16,
    /// 호스트 없이 입장 경로와 입장권(클라이언트가 자기가 붙은 호스트를 앞에 붙인다).
    /// 이름이 `path`가 아닌 것은 원격 연결의 경로 가리기가 `path`를 파일 이름으로 줄이기 때문이다.
    pub target: String,
    /// 서버가 아는 주소로 만든 전체 주소(같은 머신에서 쓸 때).
    pub url: String,
    pub expires_in_s: u64,
}

/// 이름: 소문자·숫자·`-`, 1~48자, `-`로 시작하거나 끝나지 않는다.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 입장 후 돌아갈 경로. 같은 출처의 절대 경로만 받는다(열린 리다이렉트 막기).
pub fn safe_return_path(to: &str) -> &str {
    if to.starts_with('/')
        && !to.starts_with("//")
        && !to.contains('\\')
        && !to.contains(['\r', '\n'])
    {
        to
    } else {
        "/"
    }
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Previews {
    pub fn new(cfg: PreviewConfig, db: Option<Arc<crate::state::StateDb>>) -> Self {
        Self {
            cfg,
            db,
            entries: Mutex::new(BTreeMap::new()),
            tickets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn config(&self) -> &PreviewConfig {
        &self.cfg
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 지난 실행에서 등록한 미리보기를 같은 포트로 다시 연다. 포트를 못 열면 건너뛴다.
    pub async fn restore(&self) {
        let Some(db) = &self.db else { return };
        let saved = match db.previews() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("preview restore: {e}");
                return;
            }
        };
        for p in saved {
            match self.listen(p.listen_port).await {
                Ok(l) => self.install(p, l),
                Err(e) => eprintln!("preview {}: port {} 열기 실패: {e}", p.name, p.listen_port),
            }
        }
    }

    pub fn list(&self) -> Vec<PreviewInfo> {
        self.entries().values().map(|e| e.info.clone()).collect()
    }

    pub fn get(&self, name: &str) -> Option<PreviewInfo> {
        self.entries().get(name).map(|e| e.info.clone())
    }

    /// 등록한다. 이미 있는 이름이면 대상 포트와 카드만 바꾸고 바깥 포트는 그대로 둔다.
    pub async fn register(
        &self,
        name: &str,
        target_port: u16,
        project: &str,
        card: &str,
        actor: &str,
    ) -> Result<PreviewInfo> {
        if !valid_name(name) {
            bail!("name must be lowercase letters, digits and '-' (1-48)");
        }
        if target_port == 0 {
            bail!("port must be 1-65535");
        }
        {
            let mut es = self.entries();
            if let Some(e) = es.get_mut(name) {
                e.live.target.store(target_port, Ordering::Relaxed);
                e.info.target_port = target_port;
                if !project.is_empty() {
                    e.info.project = project.to_string();
                }
                if !card.is_empty() {
                    e.info.card = card.to_string();
                }
                let info = e.info.clone();
                drop(es);
                self.persist(&info);
                return Ok(info);
            }
        }
        let (listener, port) = self.allocate().await?;
        let info = PreviewInfo {
            name: name.to_string(),
            target_port,
            listen_port: port,
            project: project.to_string(),
            card: card.to_string(),
            actor: actor.to_string(),
            created_ms: jc_core::event::now_ms(),
        };
        self.install(info.clone(), listener);
        self.persist(&info);
        Ok(info)
    }

    fn persist(&self, info: &PreviewInfo) {
        if let Some(db) = &self.db {
            if let Err(e) = db.preview_put(info) {
                eprintln!("preview save {}: {e}", info.name);
            }
        }
    }

    pub fn remove(&self, name: &str) -> Option<PreviewInfo> {
        let e = self.entries().remove(name)?;
        e.live.closed.store(true, Ordering::Relaxed);
        e.task.abort();
        if let Some(db) = &self.db {
            let _ = db.preview_delete(name);
        }
        Some(e.info)
    }

    /// 1회용 입장권을 만든다.
    pub fn open(&self, name: &str) -> Option<Opened> {
        let port = self.entries().get(name)?.info.listen_port;
        let ticket = random_hex(16);
        let mut t = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        t.retain(|_, (_, exp)| *exp > now);
        t.insert(
            crate::auth::hash(&ticket),
            (name.to_string(), now + TICKET_TTL),
        );
        let target = format!("{ENTER_PATH}?t={ticket}");
        let host = match self.cfg.host {
            h if h.is_unspecified() => "127.0.0.1".to_string(),
            IpAddr::V6(h) => format!("[{h}]"),
            h => h.to_string(),
        };
        Some(Opened {
            name: name.to_string(),
            port,
            url: format!("http://{host}:{port}{target}"),
            target,
            expires_in_s: TICKET_TTL.as_secs(),
        })
    }

    /// 모든 쿠키 비밀을 바꾼다(기기 해지 뒤). 쓰지 않은 입장권도 버린다.
    pub fn rotate_secrets(&self) {
        for e in self.entries().values() {
            *e.live.secret.write().unwrap_or_else(|e| e.into_inner()) = random_hex(32);
        }
        self.tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    async fn listen(&self, port: u16) -> std::io::Result<tokio::net::TcpListener> {
        tokio::net::TcpListener::bind(SocketAddr::new(self.cfg.host, port)).await
    }

    async fn allocate(&self) -> Result<(tokio::net::TcpListener, u16)> {
        let used: Vec<u16> = self
            .entries()
            .values()
            .map(|e| e.info.listen_port)
            .collect();
        let saved: Vec<u16> = self
            .db
            .as_ref()
            .and_then(|d| d.previews().ok())
            .unwrap_or_default()
            .iter()
            .map(|p| p.listen_port)
            .collect();
        for i in 0..self.cfg.count {
            let Some(port) = self.cfg.base.checked_add(i) else {
                break;
            };
            if used.contains(&port) || saved.contains(&port) {
                continue;
            }
            if let Ok(l) = self.listen(port).await {
                return Ok((l, port));
            }
        }
        bail!(
            "no free preview port in {}..{}",
            self.cfg.base,
            self.cfg.base.saturating_add(self.cfg.count)
        )
    }

    fn install(&self, info: PreviewInfo, listener: tokio::net::TcpListener) {
        let live = Arc::new(Live {
            target: AtomicU16::new(info.target_port),
            listen_port: info.listen_port,
            secret: RwLock::new(random_hex(32)),
            closed: AtomicBool::new(false),
        });
        let name = info.name.clone();
        let tickets = self.tickets.clone();
        let l2 = live.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else {
                    continue;
                };
                let live = l2.clone();
                let tickets = tickets.clone();
                let name = name.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req| {
                        handle(req, live.clone(), tickets.clone(), name.clone())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(sock), svc)
                        .with_upgrades()
                        .await;
                });
            }
        });
        let old = self
            .entries()
            .insert(info.name.clone(), Entry { info, live, task });
        if let Some(old) = old {
            old.task.abort();
        }
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        for e in self.entries().values() {
            e.task.abort();
        }
    }
}

type Body = BoxBody<Bytes, hyper::Error>;

fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let html = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <title>jadecode</title><body style=\"font:16px system-ui;margin:2em\"><p>{msg}</p>"
    );
    let mut r = Response::new(
        Full::new(Bytes::from(html))
            .map_err(|never| match never {})
            .boxed(),
    );
    *r.status_mut() = status;
    r.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    r.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    r
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

fn percent_decode(s: &str) -> String {
    fn hex(c: u8) -> Option<u8> {
        (c as char).to_digit(16).map(|d| d as u8)
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match (hex(b[i + 1]), hex(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h * 16 + l);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `Cookie` 헤더들에서 이름이 `jc_pv_`인 것을 빼고, `want` 쿠키 값을 돌려준다.
fn split_cookies(req: &mut Request<Incoming>, want: &str) -> Option<String> {
    let mut found = None;
    let mut keep: Vec<String> = Vec::new();
    for v in req.headers().get_all(COOKIE) {
        let Ok(v) = v.to_str() else { continue };
        for c in v.split(';') {
            let c = c.trim();
            if c.is_empty() {
                continue;
            }
            match c.split_once('=') {
                Some((k, val)) if k == want => found = Some(val.to_string()),
                Some((k, _)) if k.starts_with("jc_pv_") => {}
                _ => keep.push(c.to_string()),
            }
        }
    }
    req.headers_mut().remove(COOKIE);
    if !keep.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&keep.join("; ")) {
            req.headers_mut().insert(COOKIE, v);
        }
    }
    found
}

/// 길이가 같으면 시간 차이 없이 비교한다.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

async fn handle(
    mut req: Request<Incoming>,
    live: Arc<Live>,
    tickets: Arc<Mutex<HashMap<String, (String, Instant)>>>,
    name: String,
) -> Result<Response<Body>, hyper::Error> {
    if live.closed.load(Ordering::Relaxed) {
        return Ok(text(StatusCode::GONE, "이 미리보기는 내려갔습니다."));
    }
    let cookie = live.cookie_name();
    if req.uri().path() == ENTER_PATH {
        let q = req.uri().query().unwrap_or("");
        let ticket = query_param(q, "t").unwrap_or("");
        let to = percent_decode(query_param(q, "to").unwrap_or("/"));
        let ok = {
            let mut t = tickets.lock().unwrap_or_else(|e| e.into_inner());
            match t.remove(&crate::auth::hash(ticket)) {
                Some((n, exp)) => n == name && exp > Instant::now(),
                None => false,
            }
        };
        if !ok {
            return Ok(text(
                StatusCode::UNAUTHORIZED,
                "입장권이 없거나 만료됐습니다. jadecode 앱에서 미리보기를 다시 여세요.",
            ));
        }
        let secret = live
            .secret
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut r = text(StatusCode::FOUND, "이동합니다.");
        r.headers_mut().insert(
            LOCATION,
            HeaderValue::from_str(safe_return_path(&to)).unwrap_or(HeaderValue::from_static("/")),
        );
        if let Ok(v) = HeaderValue::from_str(&format!(
            "{cookie}={secret}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"
        )) {
            r.headers_mut().insert(SET_COOKIE, v);
        }
        return Ok(r);
    }
    let presented = split_cookies(&mut req, &cookie);
    let secret = live
        .secret
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if !presented.is_some_and(|p| same(&p, &secret)) {
        return Ok(text(
            StatusCode::UNAUTHORIZED,
            "jadecode 앱의 \"미리보기 열기\"로 들어오세요.",
        ));
    }
    let target = live.target.load(Ordering::Relaxed);
    proxy(req, target).await
}

async fn proxy(mut req: Request<Incoming>, target: u16) -> Result<Response<Body>, hyper::Error> {
    let up = match tokio::net::TcpStream::connect(("127.0.0.1", target)).await {
        Ok(s) => s,
        Err(_) => {
            return Ok(text(
                StatusCode::BAD_GATEWAY,
                &format!("개발 서버(127.0.0.1:{target})가 응답하지 않습니다."),
            ))
        }
    };
    let (mut sender, conn) = match hyper::client::conn::http1::handshake(TokioIo::new(up)).await {
        Ok(x) => x,
        Err(_) => {
            return Ok(text(
                StatusCode::BAD_GATEWAY,
                "개발 서버와 연결하지 못했습니다.",
            ))
        }
    };
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    // 개발 서버의 호스트 검사(Vite `allowedHosts` 등)를 통과하도록 원래 대상처럼 보낸다.
    let orig_host = req.headers().get(HOST).cloned();
    if let Ok(v) = HeaderValue::from_str(&format!("localhost:{target}")) {
        req.headers_mut().insert(HOST, v);
    }
    if let Some(h) = orig_host {
        req.headers_mut().insert("x-forwarded-host", h);
    }
    req.headers_mut()
        .insert("x-forwarded-proto", HeaderValue::from_static("http"));
    let pq = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    if let Ok(u) = pq.parse() {
        *req.uri_mut() = u;
    }
    let upgrading = req.headers().contains_key(hyper::header::UPGRADE);
    let client_up = upgrading.then(|| hyper::upgrade::on(&mut req));
    let mut resp = match sender.send_request(req).await {
        Ok(r) => r,
        Err(_) => {
            return Ok(text(
                StatusCode::BAD_GATEWAY,
                "개발 서버가 요청 도중 끊었습니다.",
            ))
        }
    };
    if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
        if let Some(client_up) = client_up {
            let server_up = hyper::upgrade::on(&mut resp);
            tokio::spawn(async move {
                if let (Ok(a), Ok(b)) = (client_up.await, server_up.await) {
                    let _ =
                        tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b))
                            .await;
                }
            });
        }
    }
    Ok(resp.map(|b| b.boxed()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_paths() {
        assert!(valid_name("web"));
        assert!(valid_name("c12-web-2"));
        assert!(!valid_name(""));
        assert!(!valid_name("-web"));
        assert!(!valid_name("Web"));
        assert!(!valid_name("a/b"));
        assert_eq!(safe_return_path("/app?x=1"), "/app?x=1");
        assert_eq!(safe_return_path("//evil.com"), "/");
        assert_eq!(safe_return_path("https://evil.com"), "/");
        assert_eq!(safe_return_path("/\\evil.com"), "/");
        assert_eq!(percent_decode("%2Fa%20b"), "/a b");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("ab", "abc"));
    }
}
