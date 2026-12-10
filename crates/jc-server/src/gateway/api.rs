//! 휴대폰 페이지와 그 API. 워크스페이스 서버에는 `ALLOWED_RPC`에 있는 메서드만 부른다.
//! 아무 메서드나 넘겨주는 길은 없다: 경로마다 부를 메서드와 인자를 여기서 정한다.

use super::http::{read_request, Request, Response, MAX_BODY};
use super::store::{self, Devices, Paths};
use super::Gateway;
use jc_core::event::Event;
use jc_core::proto::body::RemoteFrom;
use jc_core::proto::method::Method;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 게이트웨이가 워크스페이스 서버에 부르는 메서드 전부.
pub const ALLOWED_RPC: &[Method] = &[
    Method::InboxList,
    Method::PermissionResolve,
    Method::CardApprove,
    Method::InstanceSend,
    Method::InstanceStart,
    Method::InstancesList,
    Method::ProjectsList,
    Method::CardsList,
    Method::EventsTail,
    Method::CardAdd,
];

/// 휴대폰 페이지(글, CSS, 스크립트가 한 파일에 다 있다).
const PAGE: &str = include_str!("page.html");

/// 페이지와 그 CSP(인라인 스크립트·스타일은 해시로만 허용한다).
pub struct Page {
    pub html: String,
    pub csp: String,
}

impl Page {
    pub fn new() -> Self {
        let hash = |open: &str, close: &str| -> String {
            let s = PAGE.find(open).map(|i| i + open.len()).unwrap_or(0);
            let e = PAGE[s..].find(close).map(|i| s + i).unwrap_or(s);
            use sha2::Digest;
            let d = sha2::Sha256::digest(&PAGE.as_bytes()[s..e]);
            format!("'sha256-{}'", super::http::base64(&d))
        };
        let csp = format!(
            "default-src 'none'; script-src {}; style-src {}; img-src data:; connect-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            hash("<script>", "</script>"),
            hash("<style>", "</style>")
        );
        Self {
            html: PAGE.to_string(),
            csp,
        }
    }
}

impl Default for Page {
    fn default() -> Self {
        Self::new()
    }
}

/// 오류 응답을 짧게.
struct ApiErr(u16, String);

impl ApiErr {
    fn bad(m: impl Into<String>) -> Self {
        Self(400, m.into())
    }
}

impl From<anyhow::Error> for ApiErr {
    fn from(e: anyhow::Error) -> Self {
        Self(400, format!("{e:#}"))
    }
}

type ApiResult = Result<Response, ApiErr>;

/// 연결 하나를 처리한다.
pub async fn handle_conn(
    gw: Arc<Gateway>,
    mut sock: tokio::net::TcpStream,
    local: SocketAddr,
    peer: SocketAddr,
) {
    let req = match read_request(&mut sock).await {
        Ok(r) => r,
        Err(e) => {
            let _ = Response::error(400, &e.to_string()).write(&mut sock).await;
            return;
        }
    };
    let g2 = gw.clone();
    let agent = tokio::task::spawn_blocking(move || g2.is_agent_peer(local, peer))
        .await
        .unwrap_or(true);
    let resp = if agent {
        gw.seclog.note(
            "agent",
            &format!(
                "에이전트 프로세스의 연결을 거절했다 ({} {})",
                req.method, req.path
            ),
        );
        Response::error(403, "에이전트는 원격 접속을 쓸 수 없습니다")
    } else {
        match route(&gw, &req, peer).await {
            Ok(r) => r,
            Err(ApiErr(code, msg)) => Response::error(code, &msg),
        }
    };
    let resp = secure_headers(resp, &gw, &req);
    let _ = resp.write(&mut sock).await;
}

fn secure_headers(r: Response, gw: &Gateway, req: &Request) -> Response {
    let csp = if req.path == "/" {
        gw.page.csp.clone()
    } else {
        "default-src 'none'; frame-ancestors 'none'".to_string()
    };
    r.with("Content-Security-Policy", csp)
        .with("X-Content-Type-Options", "nosniff")
        .with("Referrer-Policy", "no-referrer")
        .with("X-Frame-Options", "DENY")
        .with("Cache-Control", "no-store")
}

/// `Host` 머리가 이 게이트웨이를 가리키는가(DNS 재바인딩 막기).
/// IP 주소, `localhost`, `*.ts.net`, 설정의 `url` 호스트만 받는다.
pub fn host_allowed(host: &str, url: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    let name = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else {
        h.rsplit_once(':')
            .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()))
            .map(|(n, _)| n.to_string())
            .unwrap_or(h.clone())
    };
    if name.is_empty() {
        return false;
    }
    if name.parse::<std::net::IpAddr>().is_ok() || name == "localhost" || name.ends_with(".ts.net")
    {
        return true;
    }
    let want = url
        .trim()
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    !want.is_empty() && name == want
}

/// 쓰기 요청의 출처 검사: 정해 둔 머리(`X-Jadecode: 1`)와 JSON 본문, 같은 출처.
fn check_post(req: &Request) -> Result<(), ApiErr> {
    if req.method != "POST" {
        return Err(ApiErr(405, "POST만 받습니다".into()));
    }
    if req.header("x-jadecode") != Some("1") {
        return Err(ApiErr(403, "요청 머리가 빠졌습니다".into()));
    }
    let ct = req.header("content-type").unwrap_or("");
    if !ct.starts_with("application/json") {
        return Err(ApiErr(415, "JSON만 받습니다".into()));
    }
    if let Some(site) = req.header("sec-fetch-site") {
        if site != "same-origin" && site != "none" {
            return Err(ApiErr(403, "다른 사이트의 요청입니다".into()));
        }
    }
    if let Some(origin) = req.header("origin") {
        let host = req.header("host").unwrap_or("");
        let o = origin.split("://").nth(1).unwrap_or("");
        if o != host {
            return Err(ApiErr(403, "다른 출처의 요청입니다".into()));
        }
    }
    Ok(())
}

fn body(req: &Request) -> Result<Value, ApiErr> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    if req.body.len() > MAX_BODY {
        return Err(ApiErr(413, "본문이 너무 큽니다".into()));
    }
    serde_json::from_slice(&req.body).map_err(|_| ApiErr::bad("JSON이 아닙니다"))
}

/// 쿠키를 `Secure`로 낼까: TLS 프록시(Tailscale Serve 등)를 거쳐 왔거나 설정 주소가 https다.
fn secure_cookie(gw: &Gateway, req: &Request) -> bool {
    req.header("x-forwarded-proto") == Some("https")
        || gw.config().url.trim().starts_with("https://")
}

fn cookie(name: &str, value: &str, path: &str, max_age: u64, secure: bool) -> String {
    format!(
        "{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Strict{}",
        if secure { "; Secure" } else { "" }
    )
}

/// 로그인한 기기.
struct Who {
    device: String,
    name: String,
}

impl Who {
    fn remote(&self) -> RemoteFrom {
        RemoteFrom {
            device: self.device.clone(),
            name: self.name.clone(),
        }
    }
}

/// 세션 쿠키와 CSRF 머리를 본다. 그사이 지운 기기의 세션은 닫는다.
fn authed(gw: &Gateway, req: &Request) -> Result<Who, ApiErr> {
    let no = || ApiErr(401, "다시 연결해 주세요".into());
    let token = req.cookie(super::auth::SESSION_COOKIE).ok_or_else(no)?;
    let s = gw.sessions.get(token).ok_or_else(no)?;
    let csrf = req.header("x-csrf").unwrap_or("");
    if !store::ct_eq(csrf.as_bytes(), s.csrf.as_bytes()) {
        return Err(ApiErr(403, "요청 토큰이 맞지 않습니다".into()));
    }
    let devices = Devices::load(&gw.paths).unwrap_or_default();
    if !devices.devices.iter().any(|d| d.id == s.device) {
        let ids: Vec<String> = devices.devices.iter().map(|d| d.id.clone()).collect();
        gw.sessions.keep_devices(&ids);
        return Err(no());
    }
    Ok(Who {
        device: s.device,
        name: s.name,
    })
}

async fn route(gw: &Arc<Gateway>, req: &Request, peer: SocketAddr) -> ApiResult {
    let cfg = gw.config();
    if !cfg.enabled {
        return Err(ApiErr(503, "원격 접속이 꺼져 있습니다".into()));
    }
    let url = cfg.url;
    if !host_allowed(req.header("host").unwrap_or(""), &url) {
        gw.seclog.note(
            "host",
            &format!(
                "모르는 Host를 거절했다: {:?}",
                req.header("host").unwrap_or("")
            ),
        );
        return Err(ApiErr(421, "모르는 주소입니다".into()));
    }
    let path = req.path.as_str();
    if path == "/" {
        if req.method != "GET" {
            return Err(ApiErr(405, "GET만 받습니다".into()));
        }
        return Ok(Response::new(
            200,
            "text/html; charset=utf-8",
            gw.page.html.clone(),
        ));
    }
    let Some(api) = path.strip_prefix("/api/") else {
        return Err(ApiErr(404, "없는 주소입니다".into()));
    };
    match api {
        "pair" => return pair(gw, req, peer),
        "login" => return login(gw, req, peer),
        _ => {}
    }
    let who = authed(gw, req)?;
    if req.method == "POST" {
        check_post(req)?;
    } else if req.method != "GET" {
        return Err(ApiErr(405, "GET·POST만 받습니다".into()));
    }
    match (req.method.as_str(), api) {
        ("POST", "forget") => {
            let mut d = Devices::load(&gw.paths)?;
            d.revoke(&who.device);
            d.save(&gw.paths)?;
            gw.sessions.drop_device(&who.device);
            let secure = secure_cookie(gw, req);
            Ok(Response::json(200, &json!({"ok": true}))
                .with(
                    "Set-Cookie",
                    cookie(super::auth::SESSION_COOKIE, "", "/api", 0, secure),
                )
                .with(
                    "Set-Cookie",
                    cookie(super::auth::DEVICE_COOKIE, "", "/api/login", 0, secure),
                ))
        }
        ("GET", "home") => home(gw, &who).await,
        ("POST", "workspaces") => create_ws(gw, req, &who).await,
        _ => {
            let Some(rest) = api.strip_prefix("ws/") else {
                return Err(ApiErr(404, "없는 주소입니다".into()));
            };
            let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
            let root = gw
                .find(id)
                .ok_or_else(|| ApiErr(404, "모르는 워크스페이스입니다".into()))?;
            ws_action(gw, req, &who, &root, action).await
        }
    }
}

/// 연결 코드로 새 기기를 연결한다.
fn pair(gw: &Gateway, req: &Request, peer: SocketAddr) -> ApiResult {
    check_post(req)?;
    if gw.limiter.blocked(peer.ip()) {
        gw.seclog
            .note("limit", &format!("실패가 많아 막았다: {}", peer.ip()));
        return Err(ApiErr(429, "잠시 뒤에 다시 해 주세요".into()));
    }
    let b = body(req)?;
    let code = b["code"].as_str().unwrap_or("");
    if !store::take_pairing(&gw.paths, code)? {
        gw.limiter.fail(peer.ip());
        gw.seclog
            .note("pair", &format!("틀린 연결 코드: {}", peer.ip()));
        return Err(ApiErr(401, "코드가 맞지 않거나 시간이 지났습니다".into()));
    }
    let (d, token) = store::new_device(b["name"].as_str().unwrap_or(""));
    let mut list = Devices::load(&gw.paths)?;
    list.devices.push(d.clone());
    list.save(&gw.paths)?;
    eprintln!(
        "[remote] {} 기기를 연결했다: {} ({}) from {}",
        jc_core::event::now_ms(),
        d.name,
        d.id,
        peer.ip()
    );
    Ok(start_session(gw, req, &d.id, &d.name, Some(&token)))
}

/// 기기 쿠키로 세션을 연다.
fn login(gw: &Gateway, req: &Request, peer: SocketAddr) -> ApiResult {
    check_post(req)?;
    if gw.limiter.blocked(peer.ip()) {
        gw.seclog
            .note("limit", &format!("실패가 많아 막았다: {}", peer.ip()));
        return Err(ApiErr(429, "잠시 뒤에 다시 해 주세요".into()));
    }
    let Some(token) = req.cookie(super::auth::DEVICE_COOKIE) else {
        return Err(ApiErr(401, "연결되지 않은 기기입니다".into()));
    };
    let mut list = Devices::load(&gw.paths)?;
    let Some(d) = list.check(token).cloned() else {
        gw.limiter.fail(peer.ip());
        gw.seclog
            .note("login", &format!("모르는 기기 비밀: {}", peer.ip()));
        return Err(ApiErr(401, "연결되지 않은 기기입니다".into()));
    };
    if let Some(x) = list.devices.iter_mut().find(|x| x.id == d.id) {
        x.last_seen = jc_core::event::now_ms();
    }
    let _ = list.save(&gw.paths);
    Ok(start_session(gw, req, &d.id, &d.name, None))
}

fn start_session(
    gw: &Gateway,
    req: &Request,
    device: &str,
    name: &str,
    device_token: Option<&str>,
) -> Response {
    let (token, csrf) = gw.sessions.open(device, name);
    let secure = secure_cookie(gw, req);
    let mut r = Response::json(
        200,
        &json!({"csrf": csrf, "device": {"id": device, "name": name}}),
    )
    .with(
        "Set-Cookie",
        cookie(
            super::auth::SESSION_COOKIE,
            &token,
            "/api",
            super::auth::SESSION_TTL.as_secs(),
            secure,
        ),
    );
    if let Some(t) = device_token {
        r = r.with(
            "Set-Cookie",
            cookie(
                super::auth::DEVICE_COOKIE,
                t,
                "/api/login",
                400 * 24 * 3600,
                secure,
            ),
        );
    }
    r
}

/// 워크스페이스 서버에 부른다. `ALLOWED_RPC`에 없으면 부르지 않는다.
async fn rpc(root: &Path, method: Method, params: Value) -> Result<Value, ApiErr> {
    if !ALLOWED_RPC.contains(&method) {
        return Err(ApiErr(
            403,
            format!("허용하지 않은 메서드: {}", method.name()),
        ));
    }
    let ep = super::endpoint_of(root)
        .ok_or_else(|| ApiErr(503, "서버가 유닉스 소켓으로 떠 있지 않습니다".into()))?;
    jc_rpc::client::call(&ep, method.name(), params)
        .await
        .map_err(|e| {
            if e.is_connection_lost() || e.rpc().is_none() {
                ApiErr(503, "서버가 꺼져 있습니다".into())
            } else {
                ApiErr(409, e.rpc().map(|r| r.message.clone()).unwrap_or_default())
            }
        })
}

/// 첫 화면: 워크스페이스와 기다리는 일 수.
async fn home(gw: &Gateway, who: &Who) -> ApiResult {
    let cfg = gw.config();
    let mut list = vec![];
    for root in gw.workspaces() {
        list.push(ws_summary(&root).await);
    }
    let roots: Vec<Value> = cfg
        .root_dirs()
        .iter()
        .map(|p| json!({"path": p.display().to_string(), "label": short_path(p)}))
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "device": {"id": who.device, "name": who.name},
            "roots": roots,
            "workspaces": list,
        }),
    ))
}

async fn ws_summary(root: &Path) -> Value {
    let name = jc_core::Workspace::open(root)
        .map(|w| w.name())
        .unwrap_or_default();
    let mut v = json!({
        "id": store::workspace_id(root),
        "name": name,
        "path": root.display().to_string(),
        "short": short_path(root),
        "running": false,
        "waiting": {"permission": 0, "question": 0, "gate": 0},
    });
    let call = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        rpc(root, Method::InboxList, json!({})),
    )
    .await;
    if let Ok(Ok(r)) = call {
        v["running"] = json!(true);
        for it in r["items"].as_array().into_iter().flatten() {
            if let Some(k) = it["kind"].as_str() {
                let n = v["waiting"][k].as_u64().unwrap_or(0);
                v["waiting"][k] = json!(n + 1);
            }
        }
    }
    v
}

/// 보이는 경로: 홈 아래면 `~/…`.
fn short_path(p: &Path) -> String {
    let s = p.display().to_string();
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && s.starts_with(&format!("{h}/")) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

async fn create_ws(gw: &Gateway, req: &Request, who: &Who) -> ApiResult {
    let b = body(req)?;
    let r: super::create::CreateReq = serde_json::from_value(b)
        .map_err(|e| ApiErr::bad(format!("요청 모양이 틀렸습니다: {e}")))?;
    let cfg = gw.config();
    let root = super::create::create(&gw.paths, &cfg, &r, who.remote()).await?;
    eprintln!(
        "[remote] {} 워크스페이스를 만들었다: {} (기기 {})",
        jc_core::event::now_ms(),
        root.display(),
        who.device
    );
    let started = gw.start_server(&root).await;
    let mut v = ws_summary(&root).await;
    if let Err(e) = started {
        v["error"] = json!(format!("{e:#}"));
    }
    Ok(Response::json(200, &v))
}

fn s(v: &Value, k: &str) -> Result<String, ApiErr> {
    v[k].as_str()
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .ok_or_else(|| ApiErr::bad(format!("{k}가 비었습니다")))
}

fn text(v: &Value) -> Result<String, ApiErr> {
    let t = s(v, "text")?;
    if t.chars().count() > 8000 {
        return Err(ApiErr::bad("글이 너무 깁니다"));
    }
    Ok(t)
}

async fn ws_action(gw: &Gateway, req: &Request, who: &Who, root: &Path, action: &str) -> ApiResult {
    let get = req.method == "GET";
    let ok = |v: Value| Ok(Response::json(200, &v));
    match (get, action) {
        (false, "start") => {
            gw.start_server(root).await?;
            ok(ws_summary(root).await)
        }
        (true, "inbox") => ok(rpc(root, Method::InboxList, json!({})).await?),
        (false, "resolve") => {
            let b = body(req)?;
            let seq = b["seq"]
                .as_u64()
                .ok_or_else(|| ApiErr::bad("seq가 없습니다"))?;
            let allow = b["allow"]
                .as_bool()
                .ok_or_else(|| ApiErr::bad("allow가 없습니다"))?;
            let mut p = json!({"request_seq": seq, "allow": allow, "remote": who.remote()});
            if let Some(m) = b["message"].as_str().filter(|m| !m.trim().is_empty()) {
                p["message"] = json!(m);
            }
            ok(rpc(root, Method::PermissionResolve, p).await?)
        }
        (false, "approve") => {
            let b = body(req)?;
            let mut p = json!({"card": card_rel(&b["card"])?, "remote": who.remote()});
            if let Some(n) = b["note"].as_str().filter(|n| !n.trim().is_empty()) {
                p["note"] = json!(n);
            }
            ok(rpc(root, Method::CardApprove, p).await?)
        }
        (false, "answer") => {
            let b = body(req)?;
            let inst = s(&b, "instance")?;
            let p = json!({"instance": inst, "text": text(&b)?, "remote": who.remote()});
            ok(rpc(root, Method::InstanceSend, p).await?)
        }
        (true, "projects") => ok(rpc(root, Method::ProjectsList, json!({})).await?),
        (true, "chat") => {
            let project = project_param(req)?;
            let topics = [
                format!("project/{project}"),
                format!("project/{project}/intake"),
            ];
            let r = rpc(
                root,
                Method::EventsTail,
                json!({"topics": topics, "limit": 400}),
            )
            .await?;
            let evs: Vec<Event> = events_of(&r)
                .into_iter()
                .filter(|e| topics.contains(&e.topic))
                .collect();
            let live = orchestrator(root, &project).await?.is_some();
            ok(json!({"rows": rows(&evs, 80), "live": live}))
        }
        (false, "chat") => {
            let b = body(req)?;
            let project = s(&b, "project")?;
            jc_core::names::check_project(&project).map_err(ApiErr::from)?;
            let t = text(&b)?;
            let inst = match orchestrator(root, &project).await? {
                Some(i) => i,
                None => {
                    let r = rpc(
                        root,
                        Method::InstanceStart,
                        json!({"role": "orchestrator", "project": project, "bot": "orchestrator"}),
                    )
                    .await?;
                    r["instance"]["id"]
                        .as_str()
                        .map(String::from)
                        .ok_or_else(|| ApiErr(502, "오케스트레이터를 띄우지 못했습니다".into()))?
                }
            };
            let p = json!({"instance": inst, "text": t, "remote": who.remote()});
            ok(rpc(root, Method::InstanceSend, p).await?)
        }
        (true, "board") => {
            let project = project_param(req)?;
            let r = rpc(root, Method::CardsList, json!({"project": project})).await?;
            ok(json!({"stages": board(&r)}))
        }
        (true, "card") => {
            let card = card_rel(&json!(req.param("card").unwrap_or_default()))?;
            let topic = jc_core::topic::card_topic(&card);
            let project = jc_core::topic::project_of_rel(&card).to_string();
            let list = rpc(root, Method::CardsList, json!({"project": project})).await?;
            let info = list["cards"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| c["path"].as_str() == Some(card.as_str()))
                .cloned()
                .ok_or_else(|| ApiErr(404, "없는 카드입니다".into()))?;
            let r = rpc(
                root,
                Method::EventsTail,
                json!({"topics": [topic], "limit": 300}),
            )
            .await?;
            let evs: Vec<Event> = events_of(&r)
                .into_iter()
                .filter(|e| e.topic == topic)
                .collect();
            let bot = card_bot(root, &card).await?;
            ok(json!({
                "card": {"path": card, "title": info["title"], "stage": info["stage"], "status": info["status"]},
                "rows": rows(&evs, 120),
                "bot": bot.map(|(i, b)| json!({"instance": i, "bot": b})),
            }))
        }
        (false, "card/send") => {
            let b = body(req)?;
            let card = card_rel(&b["card"])?;
            let (inst, _) = card_bot(root, &card)
                .await?
                .ok_or_else(|| ApiErr(409, "이 카드에 떠 있는 봇이 없습니다".into()))?;
            let p = json!({"instance": inst, "text": text(&b)?, "remote": who.remote()});
            ok(rpc(root, Method::InstanceSend, p).await?)
        }
        (false, "cards") => {
            let b = body(req)?;
            let project = s(&b, "project")?;
            jc_core::names::check_project(&project).map_err(ApiErr::from)?;
            let title = s(&b, "title")?;
            if title.chars().count() > 200 {
                return Err(ApiErr::bad("제목이 너무 깁니다"));
            }
            let mut p = json!({"project": project, "title": title, "remote": who.remote()});
            if let Some(bd) = b["body"].as_str().filter(|x| !x.trim().is_empty()) {
                if bd.len() > 32 * 1024 {
                    return Err(ApiErr::bad("본문이 너무 깁니다"));
                }
                p["body"] = json!(bd);
            }
            ok(rpc(root, Method::CardAdd, p).await?)
        }
        _ => Err(ApiErr(404, "없는 주소입니다".into())),
    }
}

fn project_param(req: &Request) -> Result<String, ApiErr> {
    let p = req.param("project").unwrap_or_default();
    jc_core::names::check_project(&p).map_err(ApiErr::from)?;
    Ok(p)
}

fn card_rel(v: &Value) -> Result<String, ApiErr> {
    let c = v.as_str().unwrap_or("").trim();
    if !jc_core::names::is_card_rel(c) || c.split('/').count() != 3 {
        return Err(ApiErr::bad("카드 경로가 틀렸습니다"));
    }
    Ok(c.to_string())
}

fn events_of(r: &Value) -> Vec<Event> {
    r["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect()
}

/// 이 프로젝트의 떠 있는 오케스트레이터.
async fn orchestrator(root: &Path, project: &str) -> Result<Option<String>, ApiErr> {
    let r = rpc(root, Method::InstancesList, json!({})).await?;
    Ok(r["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["role"] == "orchestrator" && i["project"] == project)
        .and_then(|i| i["id"].as_str().map(String::from)))
}

/// 카드에 떠 있는 봇(오케스트레이터 말고): (인스턴스, 봇 이름).
async fn card_bot(root: &Path, card: &str) -> Result<Option<(String, String)>, ApiErr> {
    let r = rpc(root, Method::InstancesList, json!({})).await?;
    Ok(r["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["card"] == card && i["role"] != "orchestrator")
        .map(|i| {
            (
                i["id"].as_str().unwrap_or("").to_string(),
                i["bot"].as_str().unwrap_or("").to_string(),
            )
        }))
}

/// 대화 줄: 사람 말, 봇 말, 짧은 시스템 줄. 마지막 `max`개.
pub fn rows(evs: &[Event], max: usize) -> Vec<Value> {
    use jc_core::proto::kind;
    let mut out = vec![];
    for e in evs {
        let b = &e.body;
        let t = |k: &str| b[k].as_str().unwrap_or("").to_string();
        let row = match e.kind.as_str() {
            kind::MSG_HUMAN if jc_core::inbox::is_human_msg(e) => {
                json!({"who": "me", "text": t("text"), "remote": b.get("remote").is_some()})
            }
            kind::CARD_ADDED => {
                json!({"who": "sys", "text": format!("카드를 만들었습니다 · {}", t("title"))})
            }
            kind::CARD_STAGE_CHANGED => {
                json!({"who": "sys", "text": format!("단계 {} → {}", t("from"), t("to"))})
            }
            kind::CARD_APPROVED => json!({"who": "sys", "text": format!("승인 · {}", t("stage"))}),
            kind::PERMISSION_REQUESTED => {
                json!({"who": "sys", "text": format!("권한 요청 · {}", t("tool"))})
            }
            k if kind::spec(k).is_some_and(|s| s.conversation)
                && k != kind::INSTANCE_WAKE_DIGEST =>
            {
                let msg = ["text", "question", "summary", "message"]
                    .iter()
                    .find_map(|x| b[*x].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or("")
                    .to_string();
                if msg.is_empty() {
                    continue;
                }
                let bot = b["bot"]
                    .as_str()
                    .or_else(|| b["actor"]["bot"].as_str())
                    .unwrap_or("")
                    .to_string();
                let label = kind::spec(k).and_then(|s| s.label).unwrap_or("");
                json!({"who": "bot", "bot": bot, "label": label, "text": msg})
            }
            _ => continue,
        };
        let mut row = row;
        row["seq"] = json!(e.seq);
        row["ts"] = json!(e.ts);
        out.push(row);
    }
    let from = out.len().saturating_sub(max);
    out.split_off(from)
}

/// 단계 순서(알려진 단계 먼저, 나머지는 나온 차례).
const STAGE_ORDER: &[&str] = &["refine", "implement", "verify", "pr", "report", "done"];

fn board(r: &Value) -> Vec<Value> {
    let cards: Vec<&Value> = r["cards"].as_array().into_iter().flatten().collect();
    let mut stages: Vec<String> = STAGE_ORDER.iter().map(|s| s.to_string()).collect();
    for c in &cards {
        let st = c["stage"].as_str().unwrap_or("").to_string();
        if !st.is_empty() && !stages.contains(&st) {
            stages.push(st);
        }
    }
    stages
        .iter()
        .map(|st| {
            let list: Vec<Value> = cards
                .iter()
                .filter(|c| c["stage"].as_str() == Some(st))
                .map(|c| json!({"path": c["path"], "title": c["title"], "status": c["status"]}))
                .collect();
            json!({"stage": st, "cards": list})
        })
        .filter(|s| s["cards"].as_array().is_some_and(|a| !a.is_empty()))
        .collect()
}

/// 앱·CLI가 쓰는 관리 동작(같은 사용자, 사람이 직접 연 프로세스에서만).
pub mod manage {
    use super::*;

    /// 기기 목록(비밀·해시는 빼고).
    pub fn devices(paths: &Paths) -> anyhow::Result<Vec<Value>> {
        Ok(Devices::load(paths)?
            .devices
            .iter()
            .map(|d| json!({"id": d.id, "name": d.name, "created": d.created, "last_seen": d.last_seen}))
            .collect())
    }

    /// 기기를 지운다(이름이나 id). 떠 있는 게이트웨이는 다음 요청에서 그 세션을 닫는다.
    pub fn revoke(paths: &Paths, who: &str) -> anyhow::Result<bool> {
        let mut d = Devices::load(paths)?;
        let had = d.revoke(who);
        if had {
            d.save(paths)?;
        }
        Ok(had)
    }

    /// 워크스페이스 경로들(목록 파일).
    pub fn known(paths: &Paths) -> Vec<PathBuf> {
        store::Registry::load(paths)
            .unwrap_or_default()
            .workspaces
            .into_iter()
            .map(|k| PathBuf::from(k.path))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_checked_against_rebinding() {
        for ok in [
            "127.0.0.1:7391",
            "[::1]:7391",
            "localhost:7391",
            "mac.tail1234.ts.net",
            "100.64.0.3",
        ] {
            assert!(host_allowed(ok, ""), "{ok}");
        }
        assert!(host_allowed("box.example.com", "https://box.example.com/"));
        for bad in ["evil.com", "evil.com:7391", "", "127.0.0.1.evil.com"] {
            assert!(!host_allowed(bad, "https://box.example.com"), "{bad}");
        }
    }

    #[test]
    fn page_has_a_strict_csp() {
        let p = Page::new();
        assert!(p.csp.contains("script-src 'sha256-"), "{}", p.csp);
        assert!(!p.csp.contains("unsafe-inline"));
        for ext in ["src=", "<link", "@import", "url("] {
            assert!(!p.html.contains(ext), "외부 자원이 없어야 한다: {ext}");
        }
    }

    #[test]
    fn allowed_rpc_has_no_dangerous_methods() {
        for m in [
            "events.append",
            "card.advance",
            "card.set_status",
            "permission.request",
            "connectors.save",
            "policy.get",
            "msg.post",
            "card.append_event",
            "instance.stop",
        ] {
            let m = jc_core::proto::method::Method::parse(m).expect(m);
            assert!(!ALLOWED_RPC.contains(&m), "{}", m.name());
        }
        // 사람만 부를 수 있는 것 중에는 정해 둔 둘만 있다.
        let human: Vec<&str> = ALLOWED_RPC
            .iter()
            .filter(|m| m.spec().human_only)
            .map(|m| m.name())
            .collect();
        assert_eq!(human, ["permission.resolve", "card.approve"]);
    }
}
