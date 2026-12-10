//! 보드 데이터: 서버 스냅숏 + 이벤트 구독.
//!
//! 클라이언트는 정본을 갖지 않는다. 시작할 때 `cards.list`·`instances.list`·`projects.list`로
//! 스냅숏을 받고, `events.subscribe`의 `from_seq`로 그 뒤를 이어 받는다(S5 계약).

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Card {
    pub path: String,
    pub id: String,
    pub title: String,
    pub project: String,
    pub stage: String,
    pub status: String,
    /// 카드 대화의 마지막 말(목록 미리보기).
    #[serde(default)]
    pub last: Option<EventRow>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub role: String,
    pub agent: String,
    pub state: String,
    pub bot: String,
    pub card: Option<String>,
    pub project: String,
    pub turns: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub slug: String,
    pub name: String,
    pub cards: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventRow {
    pub seq: u64,
    pub ts: u64,
    pub topic: String,
    pub kind: String,
    pub body: Value,
}

/// 화면이 그리는 한 장면.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub projects: Vec<Project>,
    pub cards: Vec<Card>,
    pub instances: Vec<Instance>,
    pub head_seq: u64,
    /// 오케스트레이터 대화(최근 메시지).
    pub messages: Vec<EventRow>,
    /// 사람 답을 기다리는 권한 요청.
    pub pending_permissions: Vec<EventRow>,
    /// 최근 이벤트 전부(카드 스레드·오케스트레이터 대화가 이력 뒤에 이어 붙인다).
    #[serde(default)]
    pub recent: Vec<EventRow>,
    /// 이 연결의 권한 범위(`server.hello`의 `scope`). 비었으면 모른다(옛 서버·시험): 관리자로 본다.
    #[serde(default)]
    pub scope: String,
}

/// `recent`에 남기는 최대 이벤트 수.
pub const RECENT_CAP: usize = 1000;

/// 스냅숏 사본을 값싸게 만든다.
///
/// 그냥 `clone()`은 카드·메시지 문자열을 전부 복제한다. 카드 1,000개·메시지 500개면
/// 프레임마다 1.2ms(16ms 예산의 7.8%)를 썼다. 화면은 한 프레임 동안만 읽으므로
/// `Arc`로 감싸 참조 계수만 올린다(측정: 1,242us → 1us 미만).
#[derive(Debug, Clone, Default)]
pub struct SnapshotHandle(std::sync::Arc<BoardSnapshot>);

impl SnapshotHandle {
    pub fn new(s: BoardSnapshot) -> Self {
        Self(std::sync::Arc::new(s))
    }
    pub fn get(&self) -> &BoardSnapshot {
        &self.0
    }
    /// 사본(값). 이벤트 반영처럼 고쳐야 할 때만 쓴다.
    pub fn clone_inner(&self) -> BoardSnapshot {
        (*self.0).clone()
    }
}

impl std::ops::Deref for SnapshotHandle {
    type Target = BoardSnapshot;
    fn deref(&self) -> &BoardSnapshot {
        &self.0
    }
}

impl BoardSnapshot {
    /// 관리자 연결인가(커넥터·GitHub 동기화처럼 관리자만 부를 수 있는 화면을 보일지).
    pub fn is_admin(&self) -> bool {
        self.scope.is_empty() || self.scope == "admin"
    }

    /// 단계 목록(보드 열). 프로젝트별로 다를 수 있으므로 등장 순서를 보존한다.
    pub fn stages(&self, project: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for c in &self.cards {
            if let Some(p) = project {
                if c.project != p {
                    continue;
                }
            }
            let key = crate::format::stage_key(&c.stage);
            if !out.iter().any(|x| x == key) {
                out.push(key.to_string());
            }
        }
        out
    }

    /// 그 단계의 카드.
    pub fn stage_cards(&self, project: Option<&str>, stage: &str) -> Vec<&Card> {
        let mut v: Vec<&Card> = self
            .cards
            .iter()
            .filter(|c| {
                crate::format::stage_key(&c.stage) == crate::format::stage_key(stage)
                    && project.map(|p| c.project == p).unwrap_or(true)
            })
            .collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    pub fn card_by_path(&self, path: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.path == path)
    }

    /// 카드에서 일하는 인스턴스.
    pub fn instances_of(&self, card: &str) -> Vec<&Instance> {
        self.instances
            .iter()
            .filter(|i| i.card.as_deref() == Some(card))
            .collect()
    }
}

/// 카드 상세 화면에 필요한 것.
#[derive(Debug, Clone, Default)]
pub struct CardDetail {
    pub path: String,
    pub markdown: String,
    /// 카드 경로(거칠 단계).
    pub stages: Vec<String>,
    /// "레포 · 브랜치"
    pub repos: Vec<String>,
    /// 이 카드에 등록된 개발 서버 미리보기(서버가 `preview`를 알 때만).
    pub previews: Vec<PreviewLink>,
}

/// 카드에 딸린 개발 서버 미리보기 하나(`preview.list`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreviewLink {
    pub name: String,
    /// 머신 안의 개발 서버 포트.
    pub target_port: u16,
    /// 서버가 바깥에 연 포트.
    pub listen_port: u16,
}

#[derive(Debug, Clone, Default)]
pub struct AgentInfo {
    pub name: String,
    pub installed: bool,
    pub version: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct BotInfo {
    pub name: String,
    pub agent: String,
    pub model: String,
}

/// 수집 항목(외부 사이클).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IntakeItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub connector: String,
    /// new | carded | archived | reply_pending | closed
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub ts: u64,
}

/// 카드에 붙은 PR(`pr_links` 깃발, 카드 앞머리의 `pr`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrInfo {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub number: u64,
    /// `open`·`draft`·`merged`·`closed`, 모르면 빈 글.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub checked_ms: u64,
    /// `manual` 또는 `detected`.
    #[serde(default)]
    pub source: String,
}

/// 카드의 담당자와 PR(`cards.meta`). 켜진 깃발의 칸만 채운다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardMeta {
    /// 서버가 본 "나"(이 연결의 사람 이름: 서버 머신이면 사용자 이름, 휴대폰이면 기기 이름).
    pub me: String,
    /// 카드 경로 → 담당자.
    pub owners: std::collections::HashMap<String, String>,
    /// 카드 경로 → PR.
    pub prs: std::collections::HashMap<String, PrInfo>,
}

/// 자동 실행의 "언제"(`automations` 깃발). 서버의 `automations::When`과 같은 모양이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutoWhen {
    Every {
        minutes: u32,
    },
    Daily {
        at: String,
    },
    Weekdays {
        at: String,
    },
    Intake {
        #[serde(default)]
        connector: String,
    },
    Stuck {
        minutes: u32,
    },
    CardDone,
}

impl Default for AutoWhen {
    fn default() -> Self {
        AutoWhen::Every { minutes: 60 }
    }
}

fn yes() -> bool {
    true
}

/// 자동 실행 규칙 하나.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Automation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub when: AutoWhen,
    #[serde(default, skip_serializing)]
    pub when_label: String,
    #[serde(default, skip_serializing)]
    pub last_run_ms: u64,
    #[serde(default, skip_serializing)]
    pub last_result: String,
    #[serde(default, skip_serializing)]
    pub runs: u64,
}

/// 다른 프로젝트 오케스트레이터와 주고받은 메시지 하나(`coordinator_mail`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailMsg {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub ts: u64,
    /// `in`(받음) 또는 `out`(보냄).
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub text: String,
    /// 서버가 가린 비밀의 수.
    #[serde(default)]
    pub redacted: u64,
}

/// 상대 프로젝트 하나와의 메시지 실.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailThread {
    #[serde(default)]
    pub peer: String,
    #[serde(default)]
    pub messages: Vec<MailMsg>,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub last_seq: u64,
}

/// 프로젝트 맥락 파일 하나(`project_context` 깃발, `context.list`의 줄).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextFile {
    #[serde(default)]
    pub name: String,
    /// 첫 `# ` 줄(없으면 파일 이름).
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub modified_ms: u64,
}

/// 커넥터 한 줄(비밀은 서버가 가린다).
#[derive(Debug, Clone, Default)]
pub struct ConnectorInfo {
    pub name: String,
    pub project: String,
    pub preset: String,
    pub enabled: bool,
    pub can_reply: bool,
    /// 마지막 동기화: (성공, 설명)
    pub status: Option<(bool, String)>,
}

/// 짝지은 기기 한 줄(`devices.list`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub scopes: Vec<String>,
    /// 마지막으로 붙은 주소.
    pub peer: String,
    pub created_ms: u64,
    pub last_seen_ms: u64,
    pub revoked: bool,
    /// 묶인 tailnet 노드 이름(없으면 빈 것).
    pub node: String,
}

impl DeviceInfo {
    pub fn list_from(v: &Value) -> Vec<Self> {
        let s = |d: &Value, k: &str| d[k].as_str().unwrap_or("").to_string();
        v["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| DeviceInfo {
                id: s(d, "id"),
                name: s(d, "name"),
                platform: s(d, "platform"),
                app_version: s(d, "app_version"),
                scopes: d["scopes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect(),
                peer: s(d, "peer"),
                created_ms: d["created_ms"].as_u64().unwrap_or(0),
                last_seen_ms: d["last_seen_ms"].as_u64().unwrap_or(0),
                revoked: !d["revoked_ms"].is_null(),
                node: s(d, "node"),
            })
            .collect()
    }
}

/// `pairing.create`가 준 1회용 코드.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairingOffer {
    /// 사람이 읽고 칠 코드(`ABCD-EFGH` 꼴).
    pub display: String,
    /// QR에 담을 `jadecode://pair?…#code=…`.
    pub uri: String,
    pub expires_ms: u64,
    /// 서버가 TCP로 연 주소. 없으면 휴대폰이 닿을 수 없다.
    pub listening: Option<String>,
}

impl PairingOffer {
    pub fn from_json(v: &Value) -> Self {
        Self {
            display: v["display"].as_str().unwrap_or("").to_string(),
            uri: v["uri"].as_str().unwrap_or("").to_string(),
            expires_ms: v["expires_ms"].as_u64().unwrap_or(0),
            listening: v["listening"].as_str().map(String::from),
        }
    }
}

/// 서버에 닿는 길.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// 같은 컴퓨터의 유닉스 소켓(파일 권한 0600이 곧 인증이다).
    Unix(PathBuf),
    /// TCP 위 WebSocket(`ws://host:port/...`). 원격(tailnet)이나 루프백 TCP 서버.
    /// `token`이 있으면 `Authorization: Bearer`로 보낸다.
    Tcp { url: String, token: Option<String> },
}

/// 서버 연결 설정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub endpoint: Endpoint,
}

/// 소켓 종류와 상관없이 WebSocket을 얹을 수 있는 스트림.
pub trait Transport: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Transport for T {}

type Ws = tokio_tungstenite::WebSocketStream<Box<dyn Transport>>;

impl Connection {
    /// `preview.open`의 답을 브라우저로 열 주소로 바꾼다. 원격(TCP)이면 자기가 붙은 호스트에
    /// 미리보기 포트를 붙인다(서버가 아는 바인드 주소는 휴대폰에서 닿지 않을 수 있다).
    pub fn preview_url(&self, opened: &Value) -> Option<String> {
        let port = opened["port"].as_u64()?;
        let target = opened["target"].as_str()?;
        match &self.endpoint {
            Endpoint::Tcp { url, .. } => {
                let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
                let authority = rest.split('/').next().unwrap_or(rest);
                let host = match authority.strip_prefix('[') {
                    Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or(v6)),
                    None => authority
                        .rsplit_once(':')
                        .map(|(h, _)| h)
                        .unwrap_or(authority)
                        .to_string(),
                };
                (!host.is_empty()).then(|| format!("http://{host}:{port}{target}"))
            }
            Endpoint::Unix(_) => opened["url"].as_str().map(String::from),
        }
    }

    /// 같은 컴퓨터의 유닉스 소켓.
    pub fn unix(socket: impl Into<PathBuf>) -> Self {
        Self {
            endpoint: Endpoint::Unix(socket.into()),
        }
    }

    /// TCP 위 WebSocket. `url`은 `ws://host:port` 또는 `ws://host:port/경로`.
    pub fn tcp(url: impl Into<String>, token: Option<String>) -> Self {
        Self {
            endpoint: Endpoint::Tcp {
                url: url.into(),
                token,
            },
        }
    }

    /// 유닉스 소켓이면 그 경로.
    pub fn socket(&self) -> Option<&Path> {
        match &self.endpoint {
            Endpoint::Unix(p) => Some(p),
            Endpoint::Tcp { .. } => None,
        }
    }

    /// 사람이 읽는 주소(토큰은 빼고).
    pub fn describe(&self) -> String {
        match &self.endpoint {
            Endpoint::Unix(p) => p.display().to_string(),
            Endpoint::Tcp { url, .. } => url.clone(),
        }
    }

    /// 워크스페이스에서 소켓 경로를 찾는다(`JADECODE_SOCKET` 우선, `JADECODE_URL`이면 TCP).
    pub fn discover(workspace: Option<&Path>) -> Result<Self> {
        if let Ok(u) = std::env::var("JADECODE_URL") {
            return Ok(Self::tcp(u, std::env::var("JADECODE_TOKEN").ok()));
        }
        if let Ok(p) = std::env::var("JADECODE_SOCKET") {
            return Ok(Self::unix(p));
        }
        let ws = match workspace {
            Some(w) => w.to_path_buf(),
            None => find_workspace(&std::env::current_dir()?)?,
        };
        // 서버가 남긴 실제 소켓 경로를 먼저 본다(--socket 으로 바꿨을 수 있다).
        if let Ok(t) = std::fs::read_to_string(ws.join(".jadecode/server.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                if let Some(p) = v["socket"].as_str().filter(|s| !s.is_empty()) {
                    return Ok(Self::unix(p));
                }
            }
        }
        Ok(Self::unix(ws.join(".jadecode/jadecode.sock")))
    }

    async fn connect_ws(&self) -> Result<Ws> {
        match &self.endpoint {
            Endpoint::Unix(socket) => {
                let stream = connect_unix(socket).await?;
                let (ws, _) =
                    tokio_tungstenite::client_async("ws://localhost/jadecode", stream).await?;
                Ok(ws)
            }
            Endpoint::Tcp { url, token } => {
                use tokio_tungstenite::tungstenite::client::IntoClientRequest;
                let mut req = url
                    .as_str()
                    .into_client_request()
                    .with_context(|| format!("잘못된 서버 주소: {url}"))?;
                if let Some(t) = token {
                    req.headers_mut().insert(
                        "Authorization",
                        format!("Bearer {t}")
                            .parse()
                            .context("토큰에 쓸 수 없는 글자가 있다")?,
                    );
                }
                let host = req.uri().host().context("서버 주소에 호스트가 없다")?;
                let port = req.uri().port_u16().unwrap_or(80);
                let addr = format!(
                    "{}:{port}",
                    host.trim_start_matches('[').trim_end_matches(']')
                );
                let tcp = tokio::net::TcpStream::connect(&addr)
                    .await
                    .with_context(|| format!("서버에 붙을 수 없다: {url}"))?;
                let _ = tcp.set_nodelay(true);
                let stream: Box<dyn Transport> = Box::new(tcp);
                let (ws, _) = tokio_tungstenite::client_async(req, stream).await?;
                Ok(ws)
            }
        }
    }

    /// 스냅숏 + 구독. 돌려주는 `Board`가 이벤트를 받아 스냅숏을 갱신한다.
    pub async fn open(&self) -> Result<Board> {
        let mut board = self.open_rpc().await?;
        board.refresh().await?;
        board.subscribe().await?;
        Ok(board)
    }

    /// 구독 없이 RPC만 하는 연결(동작 스레드용). 읽지 않을 이벤트를 받지 않는다.
    pub async fn open_rpc(&self) -> Result<Board> {
        let ws = self.connect_ws().await?;
        let mut board = Board {
            conn: self.clone(),
            snapshot: BoardSnapshot::default(),
            ws: Some(ws),
            next_id: 100,
            hello: Value::Null,
            subscribed: false,
            card_cache: Default::default(),
        };
        board.hello().await;
        Ok(board)
    }
}

#[cfg(unix)]
async fn connect_unix(socket: &Path) -> Result<Box<dyn Transport>> {
    let s = tokio::net::UnixStream::connect(socket)
        .await
        .with_context(|| format!("서버에 붙을 수 없다: {}", socket.display()))?;
    Ok(Box::new(s))
}

#[cfg(not(unix))]
async fn connect_unix(socket: &Path) -> Result<Box<dyn Transport>> {
    anyhow::bail!(
        "이 플랫폼에는 유닉스 소켓이 없다: {}. TCP 주소로 붙어라",
        socket.display()
    )
}

/// 위로 올라가며 `jadecode.toml`이 있는 폴더를 찾는다.
pub fn find_workspace(start: &Path) -> Result<PathBuf> {
    let mut d = start.to_path_buf();
    loop {
        if d.join("jadecode.toml").exists() {
            return Ok(d);
        }
        if !d.pop() {
            anyhow::bail!("jadecode 워크스페이스를 찾을 수 없다(위로 올라가도 jadecode.toml 없음)");
        }
    }
}

pub struct Board {
    pub conn: Connection,
    pub snapshot: BoardSnapshot,
    ws: Option<Ws>,
    next_id: u64,
    /// `server.hello` 응답(옛 서버면 Null).
    hello: Value,
    subscribed: bool,
    /// `card.get` 결과(카드 → 응답). 다음에 `if_hash`로 물어 같으면 본문을 다시 받지 않는다.
    card_cache: std::collections::HashMap<String, Value>,
}

/// RPC 한 번의 결과: 서버가 답했거나(성공·오류), 연결이 끊겼다.
enum Sent {
    Answer(Result<Value>),
    Lost(anyhow::Error),
}

fn new_op() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{t:x}-{:x}-{:x}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

impl Board {
    /// 연결 없이 스냅숏만 다루는 보드(성능 측정·시험용).
    pub fn new_for_bench() -> Self {
        Self {
            conn: Connection::unix(std::path::PathBuf::new()),
            snapshot: BoardSnapshot::default(),
            ws: None,
            next_id: 0,
            hello: Value::Null,
            subscribed: false,
            card_cache: Default::default(),
        }
    }

    /// 첫 인사(`server.hello`). 옛 서버는 이 메서드가 없으므로 실패해도 넘어간다.
    async fn hello(&mut self) {
        let p = json!({
            "protocol": jc_proto::PROTOCOL,
            "client": {"kind": "desktop", "app_version": jc_proto::version::VERSION},
        });
        self.hello = match self.call_once("server.hello", p).await {
            Sent::Answer(Ok(v)) => v,
            _ => Value::Null,
        };
    }

    /// `server.hello` 응답(옛 서버면 Null).
    /// 개발 서버 미리보기를 연다: 1회용 입장권이 붙은 브라우저 주소를 돌려준다.
    pub async fn preview_open(&mut self, name: &str) -> Result<String> {
        let v = self.call("preview.open", json!({"name": name})).await?;
        self.conn
            .preview_url(&v)
            .ok_or_else(|| anyhow::anyhow!("preview.open: unexpected answer {v}"))
    }

    pub fn hello_info(&self) -> &Value {
        &self.hello
    }

    /// 이 연결의 권한 범위(`read`·`act`·`admin`). 옛 서버는 유닉스 소켓만 있었으므로 `admin`.
    pub fn scope(&self) -> &str {
        self.hello["scope"].as_str().unwrap_or("admin")
    }

    /// 서버가 이 기능을 아는가(`op`, `inbox` …).
    pub fn has_capability(&self, name: &str) -> bool {
        self.hello["capabilities"]
            .as_array()
            .map(|a| a.iter().any(|c| c == name))
            .unwrap_or(false)
    }

    pub fn snapshot(&self) -> &BoardSnapshot {
        &self.snapshot
    }

    async fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// RPC 한 번. 요청 id로 응답을 고른다(구독 알림은 무시).
    ///
    /// 바꾸는 메서드에는 `op`를 붙인다. 서버가 `op`를 알고 이 연결이 구독 중이 아니면,
    /// 응답 전에 연결이 끊겼을 때 다시 붙어 같은 `op`로 한 번 더 보낸다(두 번 실행되지 않는다).
    pub async fn call(&mut self, method: &str, mut params: Value) -> Result<Value> {
        let mutating = jc_proto::MUTATING_METHODS.contains(&method);
        if mutating {
            if let Some(o) = params.as_object_mut() {
                o.entry("op").or_insert_with(|| Value::String(new_op()));
            }
        }
        match self.call_once(method, params.clone()).await {
            Sent::Answer(r) => r,
            Sent::Lost(e) => {
                self.ws = None;
                if !(mutating && !self.subscribed && self.has_capability("op")) {
                    return Err(e);
                }
                self.ws = Some(self.conn.connect_ws().await.context(e)?);
                self.hello().await;
                match self.call_once(method, params).await {
                    Sent::Answer(r) => r,
                    Sent::Lost(e) => {
                        self.ws = None;
                        Err(e)
                    }
                }
            }
        }
    }

    async fn call_once(&mut self, method: &str, params: Value) -> Sent {
        let id = self.next_id().await;
        let Some(ws) = self.ws.as_mut() else {
            return Sent::Lost(anyhow::anyhow!("연결 없음"));
        };
        if let Err(e) = ws
            .send(Message::text(
                json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
            ))
            .await
        {
            return Sent::Lost(anyhow::anyhow!("연결 닫힘: {e}"));
        }
        loop {
            let msg =
                match tokio::time::timeout(std::time::Duration::from_secs(30), ws.next()).await {
                    Err(_) => return Sent::Lost(anyhow::anyhow!("응답 시간 초과")),
                    Ok(None) => return Sent::Lost(anyhow::anyhow!("연결 닫힘")),
                    Ok(Some(Err(e))) => return Sent::Lost(anyhow::anyhow!("연결 닫힘: {e}")),
                    Ok(Some(Ok(m))) => m,
                };
            let Message::Text(t) = msg else { continue };
            let v: Value = match serde_json::from_str(&t) {
                Ok(v) => v,
                Err(e) => return Sent::Answer(Err(e.into())),
            };
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                if let Some(e) = v.get("error") {
                    return Sent::Answer(Err(anyhow::anyhow!(
                        "{}: {}",
                        e["code"],
                        e["message"].as_str().unwrap_or("error")
                    )));
                }
                return Sent::Answer(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
    }

    /// 스냅숏을 새로 받는다.
    pub async fn refresh(&mut self) -> Result<()> {
        let projects = self.call("projects.list", json!({})).await?;
        let cards = self.call("cards.list", json!({})).await?;
        let instances = self.call("instances.list", json!({})).await?;
        let head = cards["head_seq"].as_u64().unwrap_or(0);

        let projects: Vec<Project> = projects["projects"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| {
                Some(Project {
                    slug: v["slug"].as_str()?.to_string(),
                    name: v["name"].as_str().unwrap_or("").to_string(),
                    cards: v["cards"].as_u64().unwrap_or(0),
                })
            })
            .collect();
        let cards: Vec<Card> = cards["cards"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| {
                Some(Card {
                    path: v["path"].as_str()?.to_string(),
                    id: v["id"].as_str().unwrap_or("").to_string(),
                    title: v["title"].as_str().unwrap_or("").to_string(),
                    project: v["project"].as_str().unwrap_or("").to_string(),
                    stage: v["stage"].as_str().unwrap_or("").to_string(),
                    status: v["status"].as_str().unwrap_or("idle").to_string(),
                    last: serde_json::from_value(v["last"].clone()).ok(),
                })
            })
            .collect();
        let instances: Vec<Instance> = instances["instances"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|v| Instance {
                id: v["id"].as_str().unwrap_or("").to_string(),
                role: v["role"].as_str().unwrap_or("").to_string(),
                agent: v["agent"].as_str().unwrap_or("").to_string(),
                state: v["state"].as_str().unwrap_or("").to_string(),
                bot: v["bot"].as_str().unwrap_or("").to_string(),
                card: v["card"].as_str().map(String::from),
                project: v["project"].as_str().unwrap_or("").to_string(),
                turns: v["turns"].as_u64().unwrap_or(0),
            })
            .collect();

        // 최근 대화·권한 대기는 이벤트 꼬리에서 만든다.
        let tail = self
            .call("events.tail", json!({"limit": 200}))
            .await
            .unwrap_or(json!({"events":[]}));
        let rows: Vec<EventRow> = tail["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        let mut resolved: std::collections::HashSet<u64> = Default::default();
        let mut pending: Vec<EventRow> = vec![];
        for r in &rows {
            if r.kind == "permission.resolved" {
                if let Some(s) = r.body["request_seq"].as_u64() {
                    resolved.insert(s);
                }
            }
        }
        for r in &rows {
            // 자동 승인(`auto_approve`)이 허용한 것은 사람이 볼 요청이 아니다.
            if r.kind == "permission.requested"
                && !resolved.contains(&r.seq)
                && r.body["mode"] != "auto_approve"
            {
                pending.push(r.clone());
            }
        }
        let mut recent: Vec<EventRow> = rows.clone();
        recent.sort_by_key(|r| r.seq);
        let messages: Vec<EventRow> = rows
            .into_iter()
            .filter(|r| {
                r.kind.starts_with("msg.")
                    || r.kind.starts_with("instance.output")
                    || r.kind == "instance.wake_digest"
            })
            .filter(|r| !(r.kind == "msg.report" && r.body["auto"].as_bool() == Some(true)))
            .collect();

        self.snapshot = BoardSnapshot {
            projects,
            cards,
            instances,
            head_seq: head,
            messages,
            pending_permissions: pending,
            recent,
            scope: self.scope().to_string(),
        };
        Ok(())
    }

    /// 이후 이벤트를 구독한다(현재 head부터).
    pub async fn subscribe(&mut self) -> Result<()> {
        // 스냅숏과 구독 사이에 이벤트가 너무 많이 쌓였으면(오래 잠든 휴대폰 등) 재생 대신
        // 스냅숏을 새로 받는다. 옛 서버는 `max_replay`를 모르고 그냥 재생한다.
        const MAX_REPLAY: u64 = 5000;
        let head = self.snapshot.head_seq;
        let r = self
            .call(
                "events.subscribe",
                json!({"from_seq": head, "topics": [], "max_replay": MAX_REPLAY}),
            )
            .await?;
        self.subscribed = true;
        if r["resync_required"] == json!(true) {
            // 구독은 서버 head부터 잇고 있다. 새 스냅숏은 그 head 뒤에 읽으므로 빠지는 것이 없고,
            // 겹치는 이벤트는 리듀서가 seq로 걸러 낸다.
            self.refresh().await?;
        }
        Ok(())
    }

    /// 다음 이벤트를 하나 읽어 스냅숏에 반영한다. 이벤트가 없으면 `None`.
    pub async fn poll(&mut self) -> Option<Vec<EventRow>> {
        let mut rows: Vec<EventRow> = vec![];
        {
            let ws = self.ws.as_mut()?;
            let msg = match tokio::time::timeout(std::time::Duration::from_millis(120), ws.next())
                .await
            {
                Ok(Some(Ok(Message::Text(t)))) => t.to_string(),
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => {
                    // 서버가 닫았다. 다시 붙는 것은 부르는 쪽이 한다.
                    self.ws = None;
                    return None;
                }
                _ => return None,
            };
            let v: Value = serde_json::from_str(&msg).ok()?;
            if v.get("method").and_then(|m| m.as_str()) == Some("events.event") {
                if let Ok(ev) = serde_json::from_value::<EventRow>(v["params"]["event"].clone()) {
                    rows.push(ev);
                }
            }
            // 같은 배치에 더 있으면 함께 (블로킹 없이)
            while let Ok(Some(Ok(Message::Text(t)))) =
                tokio::time::timeout(std::time::Duration::from_millis(0), ws.next()).await
            {
                let t: String = t.to_string();
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    if v.get("method").and_then(|m| m.as_str()) == Some("events.event") {
                        if let Ok(e) =
                            serde_json::from_value::<EventRow>(v["params"]["event"].clone())
                        {
                            rows.push(e);
                        }
                    }
                }
            }
        }
        if rows.is_empty() {
            return None;
        }
        for e in &rows {
            self.apply(e);
        }
        Some(rows)
    }

    /// 이벤트 하나를 스냅숏에 반영한다(순수 함수 — 테스트 대상).
    pub fn apply(&mut self, ev: &EventRow) {
        self.snapshot.head_seq = self.snapshot.head_seq.max(ev.seq);
        if ev.kind != "card.file_changed" {
            self.snapshot.recent.push(ev.clone());
            if self.snapshot.recent.len() > RECENT_CAP {
                let cut = self.snapshot.recent.len() - RECENT_CAP;
                self.snapshot.recent.drain(0..cut);
            }
        }
        if jc_proto::CHAT_KINDS.contains(&ev.kind.as_str())
            && !(ev.kind == "msg.report" && ev.body["auto"].as_bool() == Some(true))
        {
            let path = card_path_from_topic(&ev.topic);
            if let Some(c) = self.snapshot.cards.iter_mut().find(|c| c.path == path) {
                if c.last.as_ref().map(|l| l.seq < ev.seq).unwrap_or(true) {
                    c.last = Some(ev.clone());
                }
            }
        }
        if ev.kind == "instance.output" || ev.kind == "instance.tool_use" {
            if let Some(id) = ev.body["instance"].as_str() {
                if let Some(i) = self.snapshot.instances.iter_mut().find(|i| i.id == id) {
                    i.state = "busy".into();
                }
            }
        }
        match ev.kind.as_str() {
            "card.created" => {
                let id = ev.body["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    return;
                }
                let path = ev.body["card"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| card_path_from_topic(&ev.topic));
                if self.snapshot.cards.iter().any(|c| c.path == path) {
                    return;
                }
                self.snapshot.cards.push(Card {
                    path,
                    id,
                    title: ev.body["title"].as_str().unwrap_or("").to_string(),
                    project: ev.body["project"].as_str().unwrap_or("").to_string(),
                    stage: ev.body["path"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    status: "idle".into(),
                    last: None,
                });
            }
            "card.stage_changed" => {
                if let Some(c) = self.card_mut(&ev.topic) {
                    c.stage = ev.body["to"].as_str().unwrap_or(&c.stage).to_string();
                    c.status = "idle".into();
                }
            }
            "card.status_changed" => {
                if let Some(c) = self.card_mut(&ev.topic) {
                    c.status = ev.body["to"].as_str().unwrap_or(&c.status).to_string();
                }
            }
            "card.file_changed" | "card.reconciled" => {
                // 본문 변경은 보드에 영향 없다(상세 화면이 다시 읽는다).
            }
            "card.state_change_rejected" => {
                if let Some(c) = self.card_mut(&ev.topic) {
                    if let Some(k) = ev.body["kept"]["status"].as_str() {
                        c.status = k.to_string();
                    }
                }
            }
            "instance.started" => {
                let id = ev.body["instance"].as_str().unwrap_or("").to_string();
                if id.is_empty() || self.snapshot.instances.iter().any(|i| i.id == id) {
                    return;
                }
                self.snapshot.instances.push(Instance {
                    id,
                    role: ev.body["role"].as_str().unwrap_or("worker").into(),
                    agent: ev.body["agent"].as_str().unwrap_or("claude").into(),
                    state: "starting".into(),
                    bot: ev.body["bot"].as_str().unwrap_or("").into(),
                    card: ev.body["card"].as_str().map(String::from),
                    project: ev.body["project"].as_str().unwrap_or("").into(),
                    turns: 0,
                });
            }
            // `instance.stopped`는 일시정지·에이전트 바꾸기가 봇을 멈췄을 때 남는다.
            "instance.exited" | "instance.stopped" => {
                if let Some(id) = ev.body["instance"].as_str() {
                    self.snapshot.instances.retain(|i| i.id != id);
                }
            }
            "instance.init" => {
                if let Some(id) = ev.body["instance"].as_str() {
                    if let Some(i) = self.snapshot.instances.iter_mut().find(|i| i.id == id) {
                        i.state = "idle".into();
                    }
                }
            }
            "instance.turn_end" => {
                if let Some(id) = ev.body["instance"].as_str() {
                    if let Some(i) = self.snapshot.instances.iter_mut().find(|i| i.id == id) {
                        i.state = "idle".into();
                        i.turns = ev.body["turn"].as_u64().unwrap_or(i.turns);
                    }
                }
            }
            "permission.requested" => {
                if ev.body["mode"] != "auto_approve" {
                    self.snapshot.pending_permissions.push(ev.clone());
                }
            }
            "permission.resolved" => {
                if let Some(s) = ev.body["request_seq"].as_u64() {
                    self.snapshot.pending_permissions.retain(|p| p.seq != s);
                }
            }
            "project.created" => {
                let slug = ev.body["slug"].as_str().unwrap_or("").to_string();
                if !slug.is_empty() && !self.snapshot.projects.iter().any(|p| p.slug == slug) {
                    self.snapshot.projects.push(Project {
                        name: ev.body["name"].as_str().unwrap_or(&slug).to_string(),
                        slug,
                        cards: 0,
                    });
                }
            }
            k if k.starts_with("msg.") || k == "instance.output" => {
                if k == "msg.report" && ev.body["auto"].as_bool() == Some(true) {
                    return;
                }
                self.snapshot.messages.push(ev.clone());
                if self.snapshot.messages.len() > 500 {
                    let cut = self.snapshot.messages.len() - 500;
                    self.snapshot.messages.drain(0..cut);
                }
            }
            _ => {}
        }
    }

    fn card_mut(&mut self, topic: &str) -> Option<&mut Card> {
        let path = card_path_from_topic(topic);
        let idx =
            self.snapshot.cards.iter().position(|c| {
                c.path == path || c.path.ends_with(&path) || topic.ends_with(&c.path)
            })?;
        self.snapshot.cards.get_mut(idx)
    }

    // ---------- 사람이 쓰는 동작 ----------

    pub async fn set_status(&mut self, card: &str, status: &str) -> Result<()> {
        self.call("card.set_status", json!({"card": card, "status": status}))
            .await?;
        Ok(())
    }

    pub async fn advance(&mut self, card: &str) -> Result<String> {
        let v = self.call("card.advance", json!({"card": card})).await?;
        Ok(v["stage"].as_str().unwrap_or("").to_string())
    }

    /// 카드를 경로 안의 다른 단계로 옮긴다(칸반 끌어 놓기).
    pub async fn move_to_stage(&mut self, card: &str, stage: &str) -> Result<String> {
        let v = self
            .call("card.advance", json!({"card": card, "to": stage}))
            .await?;
        Ok(v["stage"].as_str().unwrap_or("").to_string())
    }

    /// 프로젝트의 오케스트레이터에게 보낸다. 떠 있지 않으면 먼저 띄운다.
    pub async fn send_to_orchestrator(&mut self, project: &str, text: &str) -> Result<()> {
        let inst = self.orchestrator_of(project).await?;
        self.call("instance.send", json!({"instance": inst, "text": text}))
            .await?;
        Ok(())
    }

    /// 오케스트레이터 인스턴스 id. 없으면 띄운다.
    pub async fn orchestrator_of(&mut self, project: &str) -> Result<String> {
        let list = self.call("instances.list", json!({})).await?;
        let found = list["instances"].as_array().and_then(|a| {
            a.iter()
                .find(|i| i["role"] == "orchestrator" && i["project"] == project)
                .and_then(|i| i["id"].as_str().map(String::from))
        });
        if let Some(id) = found {
            return Ok(id);
        }
        let v = self
            .call(
                "instance.start",
                json!({"role":"orchestrator","project":project,"bot":"orchestrator"}),
            )
            .await
            .context("오케스트레이터를 띄우지 못했다")?;
        v["instance"]["id"]
            .as_str()
            .map(String::from)
            .context("instance.start 응답에 id가 없다")
    }

    /// 인스턴스에 직접 말한다.
    pub async fn send_to_instance(&mut self, instance: &str, text: &str) -> Result<()> {
        self.call("instance.send", json!({"instance": instance, "text": text}))
            .await?;
        Ok(())
    }

    pub async fn stop_instance(&mut self, instance: &str) -> Result<()> {
        self.call("instance.stop", json!({"instance": instance}))
            .await?;
        Ok(())
    }

    /// 새 프로젝트. 돌려주는 값은 slug.
    /// 프로젝트를 만든다. `repo_path`는 사람 컴퓨터의 git 레포 폴더(선택).
    pub async fn add_project(&mut self, name: &str, repo_path: Option<&str>) -> Result<String> {
        let mut p = json!({"name": name});
        if let Some(r) = repo_path.filter(|r| !r.trim().is_empty()) {
            p["repo_path"] = json!(r.trim());
        }
        let v = self.call("project.add", p).await?;
        let slug = v["slug"].as_str().unwrap_or("").to_string();
        // projects.list는 이벤트로 오지 않으므로 바로 넣는다.
        if !slug.is_empty() && !self.snapshot.projects.iter().any(|p| p.slug == slug) {
            self.snapshot.projects.push(Project {
                slug: slug.clone(),
                name: name.to_string(),
                cards: 0,
            });
        }
        Ok(slug)
    }

    /// 새 카드. 돌려주는 값은 카드 경로(`work/<p>/<c>`).
    pub async fn add_card(
        &mut self,
        project: &str,
        title: &str,
        body: Option<&str>,
    ) -> Result<String> {
        let mut p = json!({"project": project, "title": title});
        if let Some(b) = body.filter(|b| !b.trim().is_empty()) {
            p["body"] = json!(b);
        }
        let v = self.call("card.add", p).await?;
        v["path"]
            .as_str()
            .map(String::from)
            .context("card.add 응답에 path가 없다")
    }

    /// 카드 상세(task.md 원문 + 앞머리).
    pub async fn card_detail(&mut self, card: &str) -> Result<CardDetail> {
        let v = self.get_card(card).await?;
        let stages = v["front"]["path"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let repos = v["front"]["repos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| {
                        let name = r["repo"].as_str().or(r["name"].as_str())?;
                        let branch = r["branch"].as_str().unwrap_or("").trim().to_string();
                        // 비어 있으면 서버가 워크트리를 열 때 쓰는 이름과 같게 보인다.
                        let branch = if branch.is_empty() {
                            format!("jc/{}", card.rsplit('/').next().unwrap_or(card))
                        } else {
                            branch
                        };
                        Some(format!("{name} · {branch}"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let previews = if self.has_capability("preview") {
            self.previews_of(card).await.unwrap_or_default()
        } else {
            vec![]
        };
        Ok(CardDetail {
            path: v["path"].as_str().unwrap_or(card).to_string(),
            markdown: v["markdown"].as_str().unwrap_or("").to_string(),
            stages,
            repos,
            previews,
        })
    }

    /// 카드의 개발 서버 미리보기.
    pub async fn previews_of(&mut self, card: &str) -> Result<Vec<PreviewLink>> {
        let v = self.call("preview.list", json!({"card": card})).await?;
        Ok(v["previews"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| {
                        Some(PreviewLink {
                            name: p["name"].as_str()?.to_string(),
                            target_port: p["target_port"].as_u64().unwrap_or(0) as u16,
                            listen_port: p["listen_port"].as_u64().unwrap_or(0) as u16,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// 주제의 지난 이벤트(오래된 것부터).
    pub async fn history(&mut self, topics: &[String], limit: u64) -> Result<Vec<EventRow>> {
        let v = self
            .call("events.tail", json!({"topics": topics, "limit": limit}))
            .await?;
        let mut rows: Vec<EventRow> = v["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        rows.sort_by_key(|r| r.seq);
        Ok(rows)
    }

    /// 에이전트 백엔드 설치 상태.
    pub async fn agents(&mut self) -> Result<Vec<AgentInfo>> {
        let v = self.call("agents.list", json!({})).await?;
        Ok(v["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|a| AgentInfo {
                name: a["agent"]
                    .as_str()
                    .or_else(|| a["name"].as_str())
                    .unwrap_or("")
                    .to_string(),
                installed: a["available"].as_bool().unwrap_or(false),
                version: a["version"].as_str().unwrap_or("").to_string(),
                detail: a["binary"]
                    .as_str()
                    .or_else(|| a["error"].as_str())
                    .unwrap_or("")
                    .to_string(),
            })
            .collect())
    }

    /// 봇 정의 목록(이름·에이전트).
    pub async fn bots(&mut self) -> Result<Vec<BotInfo>> {
        let v = self.call("bots.list", json!({})).await?;
        Ok(v["bots"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|b| BotInfo {
                name: b["name"].as_str().unwrap_or("").to_string(),
                agent: b["agent"].as_str().unwrap_or("").to_string(),
                model: b["model"].as_str().unwrap_or("").to_string(),
            })
            .collect())
    }

    // ---------- Cursor Projects 풍 기능 ----------

    /// 프로젝트 맥락 파일 목록(`project_context`).
    pub async fn context_list(&mut self, project: &str) -> Result<Vec<ContextFile>> {
        let v = self
            .call("context.list", json!({"project": project}))
            .await?;
        Ok(v["files"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|x| serde_json::from_value(x).ok())
            .collect())
    }

    /// 맥락 파일 하나의 글.
    pub async fn context_get(&mut self, project: &str, name: &str) -> Result<String> {
        let v = self
            .call("context.get", json!({"project": project, "name": name}))
            .await?;
        Ok(v["text"].as_str().unwrap_or_default().to_string())
    }

    /// 맥락 파일을 쓴다. 서버가 고른 파일 이름(`.md`가 붙는다)을 돌려준다.
    pub async fn context_put(&mut self, project: &str, name: &str, text: &str) -> Result<String> {
        let v = self
            .call(
                "context.put",
                json!({"project": project, "name": name, "text": text}),
            )
            .await?;
        Ok(v["name"].as_str().unwrap_or(name).to_string())
    }

    /// 하위 카드 짝 `(자식, 부모)` 전부(`fan_out`).
    pub async fn card_links(&mut self) -> Result<Vec<(String, String)>> {
        let v = self.call("cards.links", json!({})).await?;
        Ok(v["links"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| {
                        Some((
                            l["card"].as_str()?.to_string(),
                            l["parent"].as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// 카드를 하위 카드로 쪼갠다. 만든 하위 카드 경로를 돌려준다.
    pub async fn card_split(&mut self, card: &str, titles: &[String]) -> Result<Vec<String>> {
        let v = self
            .call("card.split", json!({"card": card, "children": titles}))
            .await?;
        Ok(v["cards"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    // ---------- 담당자·PR·자동 실행·메시지 ----------

    /// 카드의 담당자·PR(`task_owners`·`pr_links`).
    pub async fn card_meta(&mut self) -> Result<CardMeta> {
        let v = self.call("cards.meta", json!({})).await?;
        let owners = v["owners"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let prs = v["prs"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), serde_json::from_value(v.clone()).ok()?)))
                    .collect()
            })
            .unwrap_or_default();
        Ok(CardMeta {
            me: v["me"].as_str().unwrap_or("").to_string(),
            owners,
            prs,
        })
    }

    /// 담당자를 바꾼다. `owner`가 없으면 부른 사람이 맡고, 빈 글이면 비운다.
    pub async fn set_owner(
        &mut self,
        card: &str,
        owner: Option<&str>,
        note: &str,
    ) -> Result<Value> {
        let mut p = json!({"card": card, "note": note});
        if let Some(o) = owner {
            p["owner"] = json!(o);
        }
        self.call("card.set_owner", p).await
    }

    /// PR 주소를 붙인다(빈 글이면 뗀다). `(PR, gh가 있었나)`.
    pub async fn set_pr(&mut self, card: &str, url: &str) -> Result<(Option<PrInfo>, bool)> {
        let v = self
            .call("card.set_pr", json!({"card": card, "url": url}))
            .await?;
        Ok((
            serde_json::from_value(v["pr"].clone()).ok(),
            v["gh"].as_bool() == Some(true),
        ))
    }

    /// PR 상태를 다시 읽는다. `(PR, gh가 있었나)`.
    pub async fn pr_refresh(&mut self, card: &str) -> Result<(Option<PrInfo>, bool)> {
        let v = self.call("card.pr_refresh", json!({"card": card})).await?;
        Ok((
            serde_json::from_value(v["pr"].clone()).ok(),
            v["gh"].as_bool() == Some(true),
        ))
    }

    /// 자동 실행 규칙 목록(`automations`).
    pub async fn automations(&mut self, project: &str) -> Result<Vec<Automation>> {
        let v = self
            .call("automations.list", json!({"project": project}))
            .await?;
        Ok(v["rules"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|x| serde_json::from_value(x).ok())
            .collect())
    }

    /// 규칙을 저장한다(새것이면 만든다). 저장된 규칙을 돌려준다.
    pub async fn automation_save(
        &mut self,
        project: &str,
        rule: &Automation,
    ) -> Result<Automation> {
        let v = self
            .call(
                "automations.save",
                json!({"project": project, "rule": rule}),
            )
            .await?;
        Ok(serde_json::from_value(v["rule"].clone()).unwrap_or_default())
    }

    pub async fn automation_remove(&mut self, project: &str, id: &str) -> Result<()> {
        self.call("automations.remove", json!({"project": project, "id": id}))
            .await?;
        Ok(())
    }

    /// 지금 한 번 실행한다. `(오케스트레이터에게 보냈나, 결과 글)`.
    pub async fn automation_run(&mut self, project: &str, id: &str) -> Result<(bool, String)> {
        let v = self
            .call("automations.run", json!({"project": project, "id": id}))
            .await?;
        Ok((
            v["fired"]["delivered"].as_bool() == Some(true),
            v["fired"]["name"].as_str().unwrap_or("").to_string(),
        ))
    }

    /// 다른 프로젝트와 주고받은 메시지 실들(`coordinator_mail`).
    pub async fn mail(&mut self, project: &str) -> Result<Vec<MailThread>> {
        let v = self.call("mail.list", json!({"project": project})).await?;
        Ok(v["threads"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|x| serde_json::from_value(x).ok())
            .collect())
    }

    /// 실을 멈추거나(`mail.stop`, `on:false`면 다시 연다) 보관한다(`mail.archive`).
    pub async fn mail_mark(
        &mut self,
        method: &str,
        project: &str,
        peer: &str,
        on: bool,
    ) -> Result<()> {
        self.call(method, json!({"project": project, "peer": peer, "on": on}))
            .await?;
        Ok(())
    }

    // ---------- 외부 사이클 ----------

    pub async fn intake_list(&mut self, project: Option<&str>) -> Result<Vec<IntakeItem>> {
        let mut p = json!({});
        if let Some(pr) = project {
            p["project"] = json!(pr);
        }
        let v = self.call("intake.list", p).await?;
        Ok(v["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|x| serde_json::from_value(x).ok())
            .collect())
    }

    pub async fn intake_add(&mut self, project: &str, title: &str, body: &str) -> Result<String> {
        let v = self
            .call(
                "intake.add",
                json!({"project": project, "title": title, "body": body, "source": "memo", "from": "나"}),
            )
            .await?;
        Ok(v["id"].as_str().unwrap_or("").to_string())
    }

    /// 카드로 만들거나(`brief`가 카드 본문) 보관한다. 카드면 경로를 돌려준다.
    pub async fn intake_triage(
        &mut self,
        id: &str,
        decision: &str,
        title: Option<&str>,
        brief: Option<&str>,
    ) -> Result<Option<String>> {
        let mut p = json!({"id": id, "decision": decision});
        if let Some(t) = title {
            p["title"] = json!(t);
        }
        if let Some(b) = brief {
            p["brief"] = json!(b);
        }
        let v = self.call("intake.triage", p).await?;
        Ok(v["card"].as_str().map(String::from))
    }

    pub async fn intake_close(&mut self, id: &str) -> Result<()> {
        self.call("intake.close", json!({"id": id})).await?;
        Ok(())
    }

    pub async fn intake_reply(&mut self, id: &str, text: &str) -> Result<()> {
        self.call("intake.reply", json!({"id": id, "text": text}))
            .await?;
        Ok(())
    }

    pub async fn connectors(&mut self) -> Result<Vec<ConnectorInfo>> {
        let v = self.call("connectors.list", json!({})).await?;
        Ok(v["connectors"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|c| ConnectorInfo {
                name: c["name"].as_str().unwrap_or("").to_string(),
                project: c["project"].as_str().unwrap_or("").to_string(),
                preset: c["preset"].as_str().unwrap_or("").to_string(),
                enabled: c["enabled"].as_bool().unwrap_or(true),
                can_reply: !c["reply"].is_null(),
                status: if c["status"].is_null() {
                    None
                } else if c["status"]["ok"].as_bool() == Some(true) {
                    Some((
                        true,
                        format!("새 항목 {}개", c["status"]["added"].as_u64().unwrap_or(0)),
                    ))
                } else {
                    Some((
                        false,
                        c["status"]["error"].as_str().unwrap_or("실패").to_string(),
                    ))
                },
            })
            .collect())
    }

    /// 기능 깃발 값. 옛 서버(`features` 능력이 없음)면 모두 꺼짐.
    pub async fn features(&mut self) -> Result<jc_proto::features::FeatureSet> {
        if !self.has_capability("features") {
            return Ok(Default::default());
        }
        let v = self.call("features.get", json!({})).await?;
        Ok(jc_proto::features::FeatureSet::from_json(&v["features"]))
    }

    /// 기능 깃발 하나를 켜거나 끈다(관리자). 바뀐 뒤 값 전부를 돌려준다.
    pub async fn set_feature(
        &mut self,
        id: &str,
        on: bool,
    ) -> Result<jc_proto::features::FeatureSet> {
        if !self.has_capability("features") {
            anyhow::bail!("이 서버는 기능 설정을 모릅니다(서버를 업데이트하세요)");
        }
        let v = self
            .call("features.set", json!({"id": id, "on": on}))
            .await?;
        Ok(jc_proto::features::FeatureSet::from_json(&v["features"]))
    }

    /// 짝지은 기기(해지한 것 포함). 관리자 연결에서만 된다.
    pub async fn devices(&mut self) -> Result<Vec<DeviceInfo>> {
        let v = self.call("devices.list", json!({})).await?;
        Ok(DeviceInfo::list_from(&v))
    }

    pub async fn device_rename(&mut self, id: &str, name: &str) -> Result<()> {
        self.call("devices.rename", json!({"id": id, "name": name}))
            .await?;
        Ok(())
    }

    /// 기기 토큰을 못 쓰게 한다(그 기기의 연결도 끊긴다).
    pub async fn device_revoke(&mut self, id: &str) -> Result<()> {
        self.call("devices.revoke", json!({"id": id})).await?;
        Ok(())
    }

    /// 휴대폰이 읽을 1회용 짝짓기 코드를 만든다.
    pub async fn pairing_create(&mut self, label: &str) -> Result<PairingOffer> {
        let v = self.call("pairing.create", json!({"label": label})).await?;
        Ok(PairingOffer::from_json(&v))
    }

    pub async fn connector_save(
        &mut self,
        name: &str,
        project: &str,
        preset: &str,
        fields: Value,
    ) -> Result<()> {
        self.call(
            "connectors.save",
            json!({"name": name, "project": project, "preset": preset, "fields": fields}),
        )
        .await?;
        Ok(())
    }

    pub async fn connector_remove(&mut self, name: &str) -> Result<()> {
        self.call("connectors.remove", json!({"name": name}))
            .await?;
        Ok(())
    }

    /// 동기화. 돌려주는 값은 (새 항목 수, 오류들).
    pub async fn connector_sync(&mut self, name: Option<&str>) -> Result<(u64, Vec<String>)> {
        let mut p = json!({});
        if let Some(n) = name {
            p["name"] = json!(n);
        }
        let v = self.call("connectors.sync", p).await?;
        let mut added = 0;
        let mut errs = vec![];
        for r in v["results"].as_array().cloned().unwrap_or_default() {
            added += r["added"].as_u64().unwrap_or(0);
            if let Some(e) = r["error"].as_str() {
                errs.push(format!("{}: {e}", r["name"].as_str().unwrap_or("?")));
            }
        }
        Ok((added, errs))
    }

    pub async fn connector_test(&mut self, name: &str) -> Result<Vec<String>> {
        let v = self.call("connectors.test", json!({"name": name})).await?;
        Ok(v["tools"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// 서버가 쓰는 워크스페이스 절대 경로.
    pub async fn workspace(&mut self) -> Result<PathBuf> {
        let v = self.call("server.info", json!({})).await?;
        v["workspace"]
            .as_str()
            .map(PathBuf::from)
            .context("server.info에 workspace가 없다")
    }

    pub async fn resolve_permission(&mut self, seq: u64, allow: bool, message: &str) -> Result<()> {
        self.call(
            "permission.resolve",
            json!({"request_seq": seq, "allow": allow, "message": message}),
        )
        .await?;
        Ok(())
    }

    /// 워커를 띄우고 인스턴스 id를 돌려준다.
    pub async fn start_worker(
        &mut self,
        project: &str,
        card: &str,
        agent: Option<&str>,
    ) -> Result<String> {
        let mut p = json!({"role":"worker","project":project,"card":card,"bot":"worker"});
        if let Some(a) = agent {
            p["agent"] = json!(a);
        }
        let v = self.call("instance.start", p).await?;
        Ok(v["instance"]["id"].as_str().unwrap_or("").to_string())
    }

    /// 카드 대화에 다른 봇(리뷰어·리서처 등)을 부른다.
    pub async fn start_bot(
        &mut self,
        project: &str,
        card: &str,
        bot: &str,
        agent: Option<&str>,
    ) -> Result<String> {
        let mut p = json!({"role":"worker","project":project,"card":card,"bot":bot});
        if let Some(a) = agent {
            p["agent"] = json!(a);
        }
        let v = self.call("instance.start", p).await?;
        Ok(v["instance"]["id"].as_str().unwrap_or("").to_string())
    }

    /// 연결이 살아 있는가(끊기면 구독 스레드가 다시 붙는다).
    pub fn is_connected(&self) -> bool {
        self.ws.is_some()
    }

    pub async fn card_markdown(&mut self, card: &str) -> Result<String> {
        let v = self.get_card(card).await?;
        Ok(v["markdown"].as_str().unwrap_or("").to_string())
    }

    /// `card.get`. 앞서 받은 판의 해시를 `if_hash`로 보내, 파일이 그대로면 본문 없이 답을 받고
    /// 들고 있던 것을 쓴다(휴대폰에서 카드 패널을 다시 읽을 때 task.md를 매번 받지 않는다).
    async fn get_card(&mut self, card: &str) -> Result<Value> {
        const KEEP: usize = 64;
        let mut params = json!({"card": card});
        if let Some(h) = self
            .card_cache
            .get(card)
            .and_then(|v| v["file_hash"].as_str())
        {
            params["if_hash"] = json!(h);
        }
        let v = self.call("card.get", params).await?;
        if v["unchanged"] == json!(true) {
            if let Some(c) = self.card_cache.get(card) {
                return Ok(c.clone());
            }
        }
        // 옛 서버는 해시를 주지 않는다: 들고 있지 않는다.
        if v["file_hash"].is_string() {
            if self.card_cache.len() >= KEEP {
                self.card_cache.clear();
            }
            self.card_cache.insert(card.to_string(), v.clone());
        }
        Ok(v)
    }
}

/// `project/p/card/c` → `work/p/c`
pub fn card_path_from_topic(topic: &str) -> String {
    let seg: Vec<&str> = topic.split('/').collect();
    match seg.as_slice() {
        ["project", p, "card", c, ..] => format!("work/{p}/{c}"),
        _ => topic.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_and_pairing_parse() {
        let v = json!({"devices": [
            {"id": "dev_1", "name": "폰", "platform": "android", "app_version": "0.1",
             "scopes": ["read", "act"], "peer": "100.64.0.2:5000", "created_ms": 5,
             "last_seen_ms": 9, "revoked_ms": null, "node": "pixel"},
            {"id": "dev_2", "name": "옛 폰", "platform": "ios", "scopes": [],
             "revoked_ms": 7}
        ]});
        let d = DeviceInfo::list_from(&v);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].scopes, vec!["read", "act"]);
        assert!(!d[0].revoked && d[1].revoked);
        assert_eq!(d[0].node, "pixel");
        assert!(DeviceInfo::list_from(&json!({})).is_empty());

        let p = PairingOffer::from_json(&json!({"display": "ABCD-EFGH",
            "uri": "jadecode://pair?host=h#code=x", "expires_ms": 10, "listening": null}));
        assert_eq!(p.display, "ABCD-EFGH");
        assert_eq!(p.listening, None);
        let p = PairingOffer::from_json(&json!({"listening": "0.0.0.0:7810"}));
        assert_eq!(p.listening.as_deref(), Some("0.0.0.0:7810"));
    }

    #[test]
    fn korean_stage_names_share_the_english_columns() {
        let card = |id: &str, stage: &str| Card {
            path: format!("work/p/{id}"),
            id: id.into(),
            title: id.into(),
            project: "p".into(),
            stage: stage.into(),
            status: "idle".into(),
            last: None,
        };
        let s = BoardSnapshot {
            cards: vec![
                card("a", "구체화"),
                card("b", "refine"),
                card("c", "디자인"),
            ],
            ..Default::default()
        };
        assert_eq!(s.stages(None), vec!["refine", "디자인"]);
        assert_eq!(s.stage_cards(None, "refine").len(), 2);
        assert_eq!(s.stage_cards(Some("p"), "구체화").len(), 2);
        assert_eq!(s.stage_cards(None, "디자인").len(), 1);
    }

    #[test]
    fn preview_url_uses_connected_host() {
        let opened = json!({"port": 4801, "target": "/__jc/enter?t=ab", "url": "http://127.0.0.1:4801/__jc/enter?t=ab"});
        let tcp = |u: &str| Connection {
            endpoint: Endpoint::Tcp {
                url: u.into(),
                token: None,
            },
        };
        assert_eq!(
            tcp("ws://100.64.0.7:7777/jadecode")
                .preview_url(&opened)
                .as_deref(),
            Some("http://100.64.0.7:4801/__jc/enter?t=ab")
        );
        assert_eq!(
            tcp("ws://[fd7a::1]:7777/jadecode")
                .preview_url(&opened)
                .as_deref(),
            Some("http://[fd7a::1]:4801/__jc/enter?t=ab")
        );
        assert_eq!(
            tcp("ws://box.tail.ts.net:7777")
                .preview_url(&opened)
                .as_deref(),
            Some("http://box.tail.ts.net:4801/__jc/enter?t=ab")
        );
        assert_eq!(
            Connection::unix("/x.sock").preview_url(&opened).as_deref(),
            Some("http://127.0.0.1:4801/__jc/enter?t=ab")
        );
        assert_eq!(Connection::unix("/x.sock").preview_url(&json!({})), None);
    }

    fn ev(seq: u64, topic: &str, kind: &str, body: Value) -> EventRow {
        EventRow {
            seq,
            ts: 0,
            topic: topic.to_string(),
            kind: kind.to_string(),
            body,
        }
    }

    fn board() -> Board {
        Board {
            conn: Connection::unix(PathBuf::from("/nonexistent")),
            snapshot: BoardSnapshot::default(),
            ws: None,
            next_id: 0,
            hello: Value::Null,
            subscribed: false,
            card_cache: Default::default(),
        }
    }

    #[test]
    fn applies_card_lifecycle() {
        let mut b = board();
        b.apply(&ev(
            1,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A","title":"로그인","project":"api","path":["refine","implement"]}),
        ));
        assert_eq!(b.snapshot.cards.len(), 1);
        let c = &b.snapshot.cards[0];
        assert_eq!(c.stage, "refine");
        assert_eq!(c.status, "idle");
        assert_eq!(c.path, "work/api/c1");
        // 중복 생성은 무시
        b.apply(&ev(
            2,
            "project/api/card/c1",
            "card.created",
            json!({"id":"01A"}),
        ));
        assert_eq!(b.snapshot.cards.len(), 1);
        // 단계/상태 변화
        b.apply(&ev(
            3,
            "project/api/card/c1",
            "card.stage_changed",
            json!({"from":"refine","to":"implement"}),
        ));
        assert_eq!(b.snapshot.cards[0].stage, "implement");
        b.apply(&ev(
            4,
            "project/api/card/c1",
            "card.status_changed",
            json!({"from":"idle","to":"working"}),
        ));
        assert_eq!(b.snapshot.cards[0].status, "working");
    }

    #[test]
    fn stages_and_columns() {
        let mut s = BoardSnapshot::default();
        for (id, stage, project) in [
            ("a", "refine", "api"),
            ("b", "implement", "api"),
            ("c", "refine", "web"),
        ] {
            s.cards.push(Card {
                path: format!("work/{project}/{id}"),
                id: id.into(),
                title: id.into(),
                project: project.into(),
                stage: stage.into(),
                status: "idle".into(),
                last: None,
            });
        }
        assert_eq!(s.stages(Some("api")), vec!["refine", "implement"]);
        assert_eq!(s.stages(None), vec!["refine", "implement"]);
        assert_eq!(s.stage_cards(Some("api"), "refine").len(), 1);
        assert_eq!(s.stage_cards(None, "refine").len(), 2);
        assert!(s.card_by_path("work/api/a").is_some());
    }

    #[test]
    fn instances_track_state() {
        let mut b = board();
        b.apply(&ev(1, "instance/i1", "instance.started",
            json!({"instance":"i1","role":"worker","agent":"omp","bot":"worker","card":"work/api/c1","project":"api"})));
        assert_eq!(b.snapshot.instances[0].agent, "omp");
        assert_eq!(b.snapshot.instances[0].state, "starting");
        b.apply(&ev(
            2,
            "instance/i1",
            "instance.init",
            json!({"instance":"i1"}),
        ));
        assert_eq!(b.snapshot.instances[0].state, "idle");
        b.apply(&ev(
            3,
            "instance/i1",
            "instance.turn_end",
            json!({"instance":"i1","turn":3}),
        ));
        assert_eq!(b.snapshot.instances[0].turns, 3);
        assert_eq!(b.snapshot.instances_of("work/api/c1").len(), 1);
        b.apply(&ev(
            4,
            "instance/i1",
            "instance.exited",
            json!({"instance":"i1"}),
        ));
        assert!(b.snapshot.instances.is_empty());
    }

    #[test]
    fn permission_gate_roundtrip() {
        let mut b = board();
        b.apply(&ev(10, "project/api/card/c1", "permission.requested",
            json!({"instance":"i1","tool":"Bash","input":{"command":"chmod +x x"},"request_seq":10})));
        assert_eq!(b.snapshot.pending_permissions.len(), 1);
        b.apply(&ev(
            11,
            "project/api/card/c1",
            "permission.resolved",
            json!({"request_seq":10,"decision":"allow"}),
        ));
        assert!(b.snapshot.pending_permissions.is_empty());
    }

    #[test]
    fn auto_approved_requests_are_not_pending() {
        let mut b = board();
        b.apply(&ev(
            10,
            "project/api/card/c1",
            "permission.requested",
            json!({"instance":"i1","tool":"Bash","input":{"command":"ls"},"mode":"auto_approve"}),
        ));
        assert!(b.snapshot.pending_permissions.is_empty());
        // 멈춘 봇(`instance.stopped`)은 목록에서 빠진다.
        b.apply(&ev(
            11,
            "instance/i9",
            "instance.started",
            json!({"instance":"i9","bot":"worker","card":"work/api/c1"}),
        ));
        let n = b.snapshot.instances.len();
        b.apply(&ev(
            12,
            "project/api/card/c1",
            "instance.stopped",
            json!({"instance":"i9","reason":"paused"}),
        ));
        assert_eq!(b.snapshot.instances.len(), n.saturating_sub(1));
    }

    #[test]
    fn messages_ignore_auto_reports() {
        let mut b = board();
        b.apply(&ev(
            1,
            "t",
            "msg.report",
            json!({"summary":"x","auto":true}),
        ));
        assert!(b.snapshot.messages.is_empty());
        b.apply(&ev(2, "t", "msg.report", json!({"summary":"real"})));
        b.apply(&ev(
            3,
            "t",
            "msg.report_done",
            json!({"status":"done","summary":"ok"}),
        ));
        assert_eq!(b.snapshot.messages.len(), 2);
    }

    #[test]
    fn caps_messages() {
        let mut b = board();
        for i in 0..600 {
            b.apply(&ev(
                i + 1,
                "t",
                "msg.report",
                json!({"summary": format!("{i}")}),
            ));
        }
        assert_eq!(b.snapshot.messages.len(), 500);
        assert_eq!(b.snapshot.messages.last().unwrap().seq, 600);
    }

    #[test]
    fn topic_to_path() {
        assert_eq!(card_path_from_topic("project/api/card/c1"), "work/api/c1");
        assert_eq!(card_path_from_topic("global"), "global");
    }
}

#[cfg(test)]
mod handle_tests {
    use super::*;

    #[test]
    fn handle_is_cheap_and_shares() {
        let mut s = BoardSnapshot::default();
        for i in 0..1000 {
            s.cards.push(Card {
                path: format!("work/p/c{i}"),
                id: format!("{i:026}"),
                title: format!("카드 {i}"),
                project: "p".into(),
                stage: "구현".into(),
                status: "idle".into(),
                last: None,
            });
        }
        let h = SnapshotHandle::new(s);
        let h2 = h.clone();
        // 참조만 늘어난다(같은 주소).
        assert!(std::ptr::eq(h.get(), h2.get()));
        assert_eq!(h2.get().cards.len(), 1000);
        // 고쳐야 할 때만 값 사본.
        let mut copy = h.clone_inner();
        copy.cards.clear();
        assert_eq!(h.get().cards.len(), 1000);
    }
}
