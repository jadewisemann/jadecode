//! 연결 권한: 범위 정하기(Unix·TCP), TCP 손잡기 검사, 원격에 보내는 경로 가리기,
//! 이벤트 위조 막기. `docs/architecture/mobile.md` 6.2 「보안 구멍」.

use crate::rpc::Scope;
use serde_json::Value;
use std::path::Path;

/// 누구도 `events.append`·`card.append_event`로 쓸 수 없는 종류(서버만 만든다).
pub fn server_owned_kind(kind: &str) -> bool {
    kind.starts_with("permission.")
        || kind.starts_with("instance.")
        || kind.starts_with("device.")
        || kind.starts_with("pairing.")
        || kind.starts_with("features.")
        || kind == "card.status_changed"
        || kind == "card.stage_changed"
        || kind == "card.created"
        || kind == "project.created"
}

/// 봇 이름: 소문자·숫자·`_`·`-`만(경로 탈출 막기).
pub fn valid_bot_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// 같은 사람이 연 루프백인가.
pub fn is_loopback_host(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host == "localhost",
    }
}

/// TCP 연결의 인증 결과.
#[derive(Debug, PartialEq, Eq)]
pub enum Auth {
    Ok {
        scope: Scope,
        /// 짝지은 기기 토큰으로 붙었으면 그 id.
        device: Option<String>,
    },
    Reject(u16, &'static str),
}

/// TCP 손잡기 머리를 본다.
///
/// - `Origin`이 있으면 403(브라우저 페이지가 붙는 것을 막는다).
/// - `Authorization: Bearer x`가 있으면: 서버 토큰과 같으면 `Act`, 짝지은 기기 토큰이면 그
///   기기 범위(해지됐으면 401), 둘 다 아니면 401.
/// - 없으면: 토큰 없이 루프백에 연 서버(`open_without_token`)는 예전처럼 `Act`,
///   아니면 짝짓기만 할 수 있는 `Pair`.
pub fn authorize_tcp(
    origin: Option<&str>,
    authorization: Option<&str>,
    token: Option<&str>,
    open_without_token: bool,
    lookup: impl Fn(&str) -> Option<crate::state::Device>,
) -> Auth {
    if origin.is_some() {
        return Auth::Reject(403, "origin not allowed");
    }
    let Some(a) = authorization else {
        let scope = if open_without_token {
            Scope::Act
        } else {
            Scope::Pair
        };
        return Auth::Ok {
            scope,
            device: None,
        };
    };
    let got = a.strip_prefix("Bearer ").map(str::trim).unwrap_or("");
    if got.is_empty() {
        return Auth::Reject(401, "bad authorization header");
    }
    if let Some(want) = token {
        if constant_time_eq(got.as_bytes(), want.as_bytes()) {
            return Auth::Ok {
                scope: Scope::Act,
                device: None,
            };
        }
    }
    match lookup(&crate::auth::hash(got)) {
        Some(d) if !d.revoked => Auth::Ok {
            scope: crate::auth::scope_of(&d.scopes),
            device: Some(d.id),
        },
        Some(_) => Auth::Reject(401, "device revoked"),
        None => Auth::Reject(401, "bad or missing token"),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 경로를 담는 칸 이름. 이 칸의 절대 경로는 원격 연결에 그대로 보내지 않는다.
const PATH_KEYS: &[&str] = &[
    "workspace",
    "repo_path",
    "cwd",
    "path",
    "file_path",
    "dir",
    "root",
    "socket",
];

/// `Admin`이 아닌 연결에 보낼 JSON 한 줄에서 서버 머신의 절대 경로를 가린다.
///
/// - 워크스페이스 안이면 워크스페이스 기준 상대 경로로.
/// - 밖이면(레포 폴더 등) 경로 칸에서는 마지막 이름만 남긴다.
///
/// 대부분의 줄에는 절대 경로가 없으므로 먼저 문자열로 걸러 비용을 줄인다.
pub fn redact_line(line: String, root: &Path) -> String {
    let root_s = root.to_string_lossy();
    if !line.contains(root_s.as_ref()) && !line.contains(":\"/") {
        return line;
    }
    let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    redact_value(&mut v, None, &root_s);
    serde_json::to_string(&v).unwrap_or(line)
}

fn redact_value(v: &mut Value, key: Option<&str>, root: &str) {
    match v {
        Value::String(s) => {
            if let Some(new) = redact_str(s, key, root) {
                *s = new;
            }
        }
        Value::Array(a) => {
            for x in a {
                redact_value(x, key, root);
            }
        }
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                redact_value(x, Some(k.as_str()), root);
            }
        }
        _ => {}
    }
}

fn redact_str(s: &str, key: Option<&str>, root: &str) -> Option<String> {
    if !s.starts_with('/') {
        // 글 속의 워크스페이스 경로(봇이 쓴 말 등)도 상대 경로로.
        if !root.is_empty() && s.contains(root) {
            return Some(s.replace(&format!("{root}/"), "").replace(root, "."));
        }
        return None;
    }
    if s == root {
        return Some(".".into());
    }
    if let Some(rest) = s.strip_prefix(&format!("{root}/")) {
        return Some(rest.to_string());
    }
    if key.is_some_and(|k| PATH_KEYS.contains(&k)) {
        let leaf = Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        return Some(leaf);
    }
    None
}

// --- 주체(actor) ---------------------------------------------------------------
//
// 일지에 남는 사건마다 "누가 했나"를 서버가 찍는다. 요청 하나를 처리하는 태스크에
// 주체를 태스크 지역 값으로 두고, 이벤트를 쓰기 스레드로 넘기기 직전에 붙인다.

tokio::task_local! {
    static ACTOR: String;
}

/// 지금 처리 중인 요청의 주체(요청 태스크 밖이면 없음).
pub fn current_actor() -> Option<String> {
    ACTOR.try_with(|a| a.clone()).ok()
}

/// 지금 요청의 주체를 아직 주체가 없는 이벤트에 붙인다.
pub fn stamp(events: Vec<jc_core::event::NewEvent>) -> Vec<jc_core::event::NewEvent> {
    match current_actor() {
        Some(a) => events
            .into_iter()
            .map(|e| e.with_actor(a.clone()))
            .collect(),
        None => events,
    }
}

/// 쓰기 스레드의 마지막 기본값: 본문에 인스턴스가 있으면 그 인스턴스, 아니면 서버 자신.
pub fn default_actor(e: jc_core::event::NewEvent) -> jc_core::event::NewEvent {
    if e.actor.is_some() {
        return e;
    }
    let who = match e.body.get("instance").and_then(|v| v.as_str()) {
        Some(i) if valid_instance_id(i) => format!("instance:{i}"),
        _ => "system".to_string(),
    };
    e.with_actor(who)
}

/// 주체를 정해 요청 태스크를 띄운다.
pub fn spawn_as<F>(actor: String, f: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(ACTOR.scope(actor, f))
}

tokio::task_local! {
    static SCOPE: Scope;
}

/// 요청 태스크에 연결의 권한을 둔다(처리하는 곳에서 인자에 따라 더 높은 권한을 요구할 때 쓴다).
pub fn with_scope<F: std::future::Future>(
    scope: Scope,
    f: F,
) -> tokio::task::futures::TaskLocalFuture<Scope, F> {
    SCOPE.scope(scope, f)
}

/// 지금 요청의 연결이 관리자 권한인가. 요청 태스크 밖(서버 자신이 부른 것)이면 관리자다.
pub fn current_is_admin() -> bool {
    SCOPE.try_with(|s| *s >= Scope::Admin).unwrap_or(true)
}

fn valid_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// 요청의 주체. 유닉스 소켓(관리자)은 `_actor: "instance:<id>"`로 인스턴스를 대신할 수 있다
/// (MCP 다리가 그렇게 부른다). 원격 연결은 주장할 수 없다.
pub fn request_actor(scope: Scope, device: Option<&str>, params: &Value) -> String {
    if let Some(d) = device {
        return format!("human:{d}");
    }
    if scope == Scope::Admin {
        if let Some(id) = params
            .get("_actor")
            .and_then(|v| v.as_str())
            .and_then(|a| a.strip_prefix("instance:"))
            .filter(|id| valid_instance_id(id))
        {
            return format!("instance:{id}");
        }
        "human:local".to_string()
    } else {
        "human:remote".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bot_names() {
        assert!(valid_bot_name("worker"));
        assert!(valid_bot_name("my-bot_2"));
        assert!(!valid_bot_name("../etc"));
        assert!(!valid_bot_name("a/b"));
        assert!(!valid_bot_name("Worker"));
        assert!(!valid_bot_name(""));
    }

    #[test]
    fn owned_kinds() {
        assert!(server_owned_kind("permission.resolved"));
        assert!(server_owned_kind("card.status_changed"));
        assert!(server_owned_kind("instance.started"));
        assert!(server_owned_kind("features.changed"));
        assert!(!server_owned_kind("msg.report"));
        assert!(!server_owned_kind("card.note"));
    }

    #[test]
    fn tcp_authorization() {
        use crate::state::Device;
        let dev = |revoked| {
            move |h: &str| {
                (h == crate::auth::hash("jcd_ok")).then(|| Device {
                    id: "dev_1".into(),
                    name: "폰".into(),
                    scopes: vec!["read".into()],
                    revoked,
                    node_id: String::new(),
                })
            }
        };
        let none = |_: &str| None;
        assert_eq!(
            authorize_tcp(Some("http://evil"), None, None, true, none),
            Auth::Reject(403, "origin not allowed")
        );
        assert_eq!(
            authorize_tcp(None, None, None, true, none),
            Auth::Ok {
                scope: Scope::Act,
                device: None
            }
        );
        assert_eq!(
            authorize_tcp(None, None, Some("s3cret"), false, none),
            Auth::Ok {
                scope: Scope::Pair,
                device: None
            }
        );
        assert_eq!(
            authorize_tcp(None, Some("Bearer s3cret"), Some("s3cret"), false, none),
            Auth::Ok {
                scope: Scope::Act,
                device: None
            }
        );
        assert!(matches!(
            authorize_tcp(None, Some("Bearer nope"), Some("s3cret"), false, none),
            Auth::Reject(401, _)
        ));
        assert_eq!(
            authorize_tcp(None, Some("Bearer jcd_ok"), None, false, dev(false)),
            Auth::Ok {
                scope: Scope::Read,
                device: Some("dev_1".into())
            }
        );
        assert_eq!(
            authorize_tcp(None, Some("Bearer jcd_ok"), None, false, dev(true)),
            Auth::Reject(401, "device revoked")
        );
    }

    #[test]
    fn loopback() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("localhost"));
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("100.64.0.1"));
    }

    #[test]
    fn redacts_paths() {
        let root = Path::new("/home/u/ws");
        let line = json!({"workspace": "/home/u/ws", "event": {"body": {
            "cwd": "/home/u/ws/work/p1/c1", "repo_path": "/home/u/code/app",
            "text": "see /home/u/ws/work/p1/c1/task.md", "url": "/api/x"}}})
        .to_string();
        let out: Value = serde_json::from_str(&redact_line(line, root)).unwrap();
        assert_eq!(out["workspace"], ".");
        assert_eq!(out["event"]["body"]["cwd"], "work/p1/c1");
        assert_eq!(out["event"]["body"]["repo_path"], "app");
        assert_eq!(out["event"]["body"]["text"], "see work/p1/c1/task.md");
        // 경로 칸이 아니고 워크스페이스 밖이면 그대로.
        assert_eq!(out["event"]["body"]["url"], "/api/x");
        // 경로가 없는 줄은 손대지 않는다.
        let plain = json!({"a": 1}).to_string();
        assert_eq!(redact_line(plain.clone(), root), plain);
    }

    #[test]
    fn actor_rules() {
        let p = serde_json::json!({"_actor": "instance:w-1"});
        assert_eq!(request_actor(Scope::Admin, None, &p), "instance:w-1");
        assert_eq!(request_actor(Scope::Act, None, &p), "human:remote");
        let bad = serde_json::json!({"_actor": "human:ceo"});
        assert_eq!(request_actor(Scope::Admin, None, &bad), "human:local");
        let e = jc_core::event::NewEvent::new("x", "k", serde_json::json!({"instance": "w-2"}));
        assert_eq!(default_actor(e).actor.as_deref(), Some("instance:w-2"));
        let e = jc_core::event::NewEvent::new("x", "k", serde_json::json!({}));
        assert_eq!(default_actor(e).actor.as_deref(), Some("system"));
    }
}
