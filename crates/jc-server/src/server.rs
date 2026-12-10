//! 서버 본체: 쓰기 스레드, WebSocket JSON-RPC 연결, 일지 구독, `task.md` 감시.

use crate::access;
use crate::rpc::{self, error_codes, Error, Method, Request, Scope};
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use jc_core::index::{self, CardRow};
use jc_core::store::{Fsync, Store};
use jc_core::taskmd::{card_state, Front};
use jc_core::topic::{card_topic, project_topic};
use jc_core::{NewEvent, Workspace};
use notify::{RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

/// 쓰기 스레드에 보내는 명령.
pub enum Cmd {
    Append {
        events: Vec<NewEvent>,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    /// 서버 소유 앞머리 칸 쓰기(`card.set_status`, `card.advance`).
    SetFront {
        card: String,
        front: Box<Front>,
        kind: String,
        body: Value,
        actor: Option<String>,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    CheckCard {
        card: String,
    },
    /// 새로 만든 카드를 색인에 등록한다(사건 없음).
    RegisterCard {
        card: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// 인스턴스 관리자가 카드 상태를 바꾼다(권한 대기 등). `task.md`가 없으면 무시한다.
    SetFrontRaw {
        card: String,
        status: Option<String>,
        stage: Option<String>,
        kind: String,
        body: Value,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    Stats {
        reply: oneshot::Sender<Value>,
    },
}

pub struct Shared {
    pub root: PathBuf,
    pub head: watch::Receiver<u64>,
    pub cmd: mpsc::Sender<Cmd>,
    pub started: Instant,
    pub sent: AtomicU64,
    pub instances: crate::instances::InstanceManager,
    /// 백엔드별 실행 파일 경로(설정에서 온 것).
    pub agent_bins: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    /// `op` 멱등성(다시 보낸 바꾸기 요청에 처음 결과를 준다).
    pub ops: crate::ops::Ops,
    /// `.jadecode/state.sqlite`(기기·짝짓기·op). 열지 못했으면 없다(짝짓기 불가).
    pub state: Option<Arc<crate::state::StateDb>>,
    /// 짝짓기 코드 교환 속도 제한.
    pub pair_limit: crate::auth::RateLimit,
    /// 원격 연결의 tailnet 노드를 묻는다(짝지을 때 묶고, 붙을 때 확인).
    pub tailnet: crate::tailnet::Tailnet,
    /// 해지한 기기 id. 그 기기의 살아 있는 연결이 듣고 닫는다.
    pub revoked: tokio::sync::broadcast::Sender<String>,
    /// TCP로 열었으면 그 주소(짝짓기 URI에 쓴다).
    pub tcp_addr: Mutex<Option<std::net::SocketAddr>>,
    /// 개발 서버 미리보기.
    pub previews: crate::preview::Previews,
    /// 기능 깃발(`.jadecode/features.json`). 기능 코드는 `sh.features.on(ids::X)`로 가른다.
    pub features: crate::features::Features,
}

/// 연결 하나의 신원.
#[derive(Debug, Clone)]
pub struct Conn {
    pub scope: Scope,
    /// 짝지은 기기로 붙었으면 그 id.
    pub device: Option<String>,
    /// 원격 주소(TCP).
    pub peer: String,
}

impl Conn {
    fn admin() -> Self {
        Self {
            scope: Scope::Admin,
            device: None,
            peer: String::new(),
        }
    }
}

impl Shared {
    /// 이벤트를 일지에 넣는다(관리자·RPC 공통 경로).
    pub async fn append(&self, events: Vec<NewEvent>) -> Result<Vec<u64>, Error> {
        let events = access::stamp(events);
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Append { events, reply: tx })
            .await
            .map_err(|_| Error::internal("writer gone"))?;
        rx.await
            .map_err(|_| Error::internal("writer gone"))?
            .map_err(Error::internal)
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub fsync: Fsync,
    pub watch: bool,
    pub debounce: Duration,
    /// 인스턴스가 붙을 MCP 소켓 경로(서버가 여는 소켓과 같아야 한다).
    pub mcp_socket: PathBuf,
    /// `jadecode-mcp` 바이너리 경로(없으면 PATH에서 찾는다).
    pub mcp_bin: Option<PathBuf>,
    /// `claude` 바이너리 경로(없으면 PATH).
    pub claude_bin: Option<String>,
    /// 오케스트레이터 깨우기 모으기 간격.
    pub wake_interval: Duration,
    /// 백엔드별 실행 파일 경로(`jadecode.toml`의 `[agents]`).
    pub bins: std::collections::BTreeMap<String, String>,
    /// TCP 연결이 내야 하는 토큰(`Authorization: Bearer`). 루프백이 아닌 TCP 바인드에는 필수.
    pub tcp_token: Option<String>,
    /// TCP로 열 때 함께 여는 Unix 소켓(관리자·MCP용). 지정이 없으면 MCP 소켓을 따로 줘야 한다.
    pub also_unix: Option<PathBuf>,
    /// 개발 서버 미리보기 포트를 열 주소. 없으면 TCP로 열었을 때 그 주소, 아니면 127.0.0.1.
    pub preview_host: Option<std::net::IpAddr>,
    /// 미리보기 포트 범위의 시작(`base..base+64`).
    pub preview_base: u16,
    /// tailscaled LocalAPI 소켓. 없으면 흔한 자리와 macOS Tailscale 앱에서 찾는다(`tailnet`).
    /// 기기 토큰을 노드에 묶는 데 쓴다.
    pub tailscale_socket: Option<PathBuf>,
    /// tailscale whois를 쓰지 않는다(시험).
    pub no_tailscale: bool,
    /// 미리 만든 LocalAPI 손잡이(시험). 있으면 `tailscale_socket`·`no_tailscale`보다 앞선다.
    pub tailnet: Option<crate::tailnet::Tailnet>,
    /// 자동 실행(`automations`)이 일정·멈춘 카드를 보는 간격.
    pub automation_tick: Duration,
    /// CI·리뷰 되먹임(`ci_feedback`)이 PR을 다시 보는 간격.
    pub ci_tick: Duration,
    /// CI 되먹임을 저절로 보내는 카드마다의 가장 짧은 간격.
    pub ci_min_gap: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            fsync: Fsync::Batch,
            watch: true,
            debounce: Duration::from_millis(30),
            mcp_socket: PathBuf::new(),
            mcp_bin: None,
            claude_bin: None,
            wake_interval: Duration::from_millis(300),
            bins: Default::default(),
            tcp_token: None,
            also_unix: None,
            preview_host: None,
            preview_base: 4800,
            tailscale_socket: None,
            no_tailscale: false,
            tailnet: None,
            automation_tick: Duration::from_secs(20),
            ci_tick: Duration::from_secs(300),
            ci_min_gap: crate::gitwork::CI_MIN_GAP,
        }
    }
}

/// `jadecode-mcp`를 찾는다: 환경변수 → 실행 파일 옆 → PATH.
fn default_mcp_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("JADECODE_MCP") {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sib = exe.with_file_name("jadecode-mcp");
        if sib.exists() {
            return sib;
        }
    }
    PathBuf::from("jadecode-mcp")
}

/// 쓰기 스레드: `Store`를 혼자 소유한다. 여러 명령을 묶어 한 번에 커밋한다(묶음 쓰기).
fn writer_thread(mut st: Store, mut rx: mpsc::Receiver<Cmd>, head: watch::Sender<u64>) {
    let mut batches = 0u64;
    let mut appended = 0u64;
    let mut watch_checks = 0u64;
    while let Some(first) = rx.blocking_recv() {
        let mut cmds = vec![first];
        while cmds.len() < 512 {
            match rx.try_recv() {
                Ok(c) => cmds.push(c),
                Err(_) => break,
            }
        }
        let mut pend: Vec<NewEvent> = vec![];
        // 답할 곳과 그 요청이 넣은 이벤트 수(묶음 안에서 제 몫의 seq만 돌려준다).
        type AppendReply = (oneshot::Sender<Result<Vec<u64>, String>>, usize);
        let mut pend_reply: Vec<AppendReply> = vec![];
        fn flush(
            st: &mut Store,
            ev: &mut Vec<NewEvent>,
            rp: &mut Vec<AppendReply>,
            batches: &mut u64,
            appended: &mut u64,
        ) {
            if ev.is_empty() {
                rp.clear();
                return;
            }
            let n = ev.len();
            match st.append(std::mem::take(ev)) {
                Ok(seqs) => {
                    // 여러 요청이 한 묶음으로 쓰인다. 요청마다 제가 넣은 이벤트의 seq만 넘긴다
                    // (예전에는 묶음 전체를 넘겨 `first()`가 남의 이벤트를 가리킬 수 있었다).
                    let mut at = 0;
                    for (r, k) in rp.drain(..) {
                        let end = (at + k).min(seqs.len());
                        let _ = r.send(Ok(seqs[at.min(end)..end].to_vec()));
                        at = end;
                    }
                }
                Err(e) => {
                    for (r, _) in rp.drain(..) {
                        let _ = r.send(Err(e.to_string()));
                    }
                }
            }
            *batches += 1;
            *appended += n as u64;
        }
        for c in cmds {
            match c {
                Cmd::Append { events, reply } => {
                    let k = events.len();
                    pend.extend(events.into_iter().map(access::default_actor));
                    pend_reply.push((reply, k));
                }
                Cmd::SetFront {
                    card,
                    front,
                    kind,
                    body,
                    actor,
                    reply,
                } => {
                    flush(
                        &mut st,
                        &mut pend,
                        &mut pend_reply,
                        &mut batches,
                        &mut appended,
                    );
                    let r = st
                        .set_front_as(&card, &front, &kind, body, actor)
                        .map_err(|e| e.to_string());
                    let _ = reply.send(r);
                }
                Cmd::RegisterCard { card, reply } => {
                    flush(
                        &mut st,
                        &mut pend,
                        &mut pend_reply,
                        &mut batches,
                        &mut appended,
                    );
                    let _ = reply.send(st.register_card(&card).map_err(|e| e.to_string()));
                }
                Cmd::SetFrontRaw {
                    card,
                    status,
                    stage,
                    kind,
                    body,
                    reply,
                } => {
                    flush(
                        &mut st,
                        &mut pend,
                        &mut pend_reply,
                        &mut batches,
                        &mut appended,
                    );
                    let r = set_front_raw(
                        &mut st,
                        &card,
                        status.as_deref(),
                        stage.as_deref(),
                        &kind,
                        body,
                    )
                    .map_err(|e| e.to_string());
                    let _ = reply.send(r);
                }
                Cmd::CheckCard { card } => {
                    flush(
                        &mut st,
                        &mut pend,
                        &mut pend_reply,
                        &mut batches,
                        &mut appended,
                    );
                    watch_checks += 1;
                    if let Err(e) = st.check_card(&card, "watch") {
                        eprintln!("check_card {card}: {e}");
                    }
                }
                Cmd::Stats { reply } => {
                    flush(
                        &mut st,
                        &mut pend,
                        &mut pend_reply,
                        &mut batches,
                        &mut appended,
                    );
                    let _ = reply.send(json!({
                        "batches": batches,
                        "appended": appended,
                        "last_seq": st.last_seq(),
                        "watch_checks": watch_checks,
                        "self_write_suppressed": st.stats_self_suppressed,
                        "cas_retries": st.cas_retries,
                    }));
                }
            }
        }
        flush(
            &mut st,
            &mut pend,
            &mut pend_reply,
            &mut batches,
            &mut appended,
        );
        let _ = head.send(st.last_seq());
    }
}

/// `task.md` 감시: 프로젝트 폴더(새 카드)와 카드 폴더를 비재귀로 본다(워크트리 안은 안 본다).
fn start_watcher(root: PathBuf, cmd: mpsc::Sender<Cmd>, debounce: Duration) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut w = notify::recommended_watcher(tx)?;
    let layout = index::scan_layout(&root)?;
    let work = root.join("work");
    let mut nwatch = 0;
    if work.exists() {
        for p in std::fs::read_dir(&work)? {
            let p = p?;
            if p.file_type()?.is_dir() {
                w.watch(&p.path(), RecursiveMode::NonRecursive)?;
                nwatch += 1;
            }
        }
    }
    for c in &layout.cards {
        w.watch(&root.join(c), RecursiveMode::NonRecursive)?;
        nwatch += 1;
    }
    eprintln!("watcher: {nwatch} dirs");
    std::thread::spawn(move || {
        let mut w = w;
        let mut due: HashMap<String, Instant> = HashMap::new();
        loop {
            let timeout = due
                .values()
                .min()
                .map(|d| d.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_secs(3600));
            match rx.recv_timeout(timeout) {
                Ok(Ok(ev)) => {
                    // 읽기(open/close-nowrite/access)는 무시: 서버 자신의 읽기가 되먹임을 만든다.
                    if let notify::EventKind::Access(a) = ev.kind {
                        if a != notify::event::AccessKind::Close(notify::event::AccessMode::Write) {
                            continue;
                        }
                    }
                    for p in ev.paths {
                        let Ok(rel) = p.strip_prefix(&root) else {
                            continue;
                        };
                        let parts: Vec<String> = rel
                            .iter()
                            .map(|s| s.to_string_lossy().to_string())
                            .collect();
                        // work/<p>/<c> 새 카드 폴더
                        if parts.len() == 3
                            && parts[0] == "work"
                            && ev.kind.is_create()
                            && p.is_dir()
                        {
                            let _ = w.watch(&p, RecursiveMode::NonRecursive);
                            due.insert(parts.join("/"), Instant::now() + debounce);
                            continue;
                        }
                        if parts.len() == 4 && parts[0] == "work" && parts[3] == "task.md" {
                            due.insert(parts[..3].join("/"), Instant::now() + debounce);
                        }
                    }
                }
                Ok(Err(e)) => eprintln!("watch error: {e}"),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
            let now = Instant::now();
            let ready: Vec<String> = due
                .iter()
                .filter(|(_, d)| **d <= now)
                .map(|(k, _)| k.clone())
                .collect();
            for k in ready {
                due.remove(&k);
                let _ = cmd.blocking_send(Cmd::CheckCard { card: k });
            }
        }
    });
    Ok(())
}

/// 서버를 띄운다. `listener`가 준비되면 `on_ready`를 부른다(테스트·CLI가 포트를 알 수 있게).
pub async fn serve<F>(root: PathBuf, bind: Bind, config: ServerConfig, on_ready: F) -> Result<()>
where
    F: FnOnce(&Bound),
{
    let t0 = Instant::now();
    let root = std::fs::canonicalize(&root)
        .with_context(|| format!("no such workspace: {}", root.display()))?;
    // 워크스페이스인지 확인(정본 파일이 있는 곳에서만 돈다).
    Workspace::open(&root)?;

    let r2 = root.clone();
    let fs = config.fsync;
    let (mut st, stats, reconcile) =
        tokio::task::spawn_blocking(move || Store::open(&r2, fs)).await??;
    eprintln!("recovery: {}", serde_json::to_string(&stats)?);
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>(4096);
    let (head_tx, head_rx) = watch::channel(st.last_seq());
    if !reconcile.is_empty() {
        st.append(reconcile)?;
        let _ = head_tx.send(st.last_seq());
    }
    // 지난 실행에서 답을 못 받은 권한 요청은 기다리던 쪽이 사라졌으므로 닫는다.
    let stale = open_permission_requests(&root);
    if !stale.is_empty() {
        let closes = stale
            .into_iter()
            .map(|(seq, topic, body)| {
                NewEvent::new(
                    topic,
                    "permission.resolved",
                    json!({"instance": body["instance"], "tool": body["tool"], "decision": "deny",
                           "source": "server_restart", "request_seq": seq,
                           "message": "서버가 다시 시작되어 요청이 닫혔습니다"}),
                )
                .with_actor("system:restart")
            })
            .collect();
        st.append(closes)?;
        let _ = head_tx.send(st.last_seq());
    }
    std::thread::spawn(move || writer_thread(st, cmd_rx, head_tx));
    if config.watch {
        start_watcher(root.clone(), cmd_tx.clone(), config.debounce)?;
    }

    // 루프백이 아닌 주소에 토큰이 없으면 인증 없는 연결은 짝짓기만 할 수 있다(`Scope::Pair`).
    let open_without_token = match &bind {
        Bind::Tcp(host, _) => access::is_loopback_host(host) && config.tcp_token.is_none(),
        Bind::Unix(_) => false,
    };
    let bound = bind.listen().await?;
    // TCP와 함께 여는 Unix 소켓(관리자·MCP 연결용).
    let extra_unix = match (&bound, &config.also_unix) {
        (Bound::Tcp { .. }, Some(p)) => Some(Bind::Unix(p.clone()).listen().await?),
        _ => None,
    };
    // 준비를 알리기 전에 적는다. 준비 신호를 받은 쪽(앱 안 백엔드, 시험)이 곧바로 읽는다.
    let _ = std::fs::create_dir_all(root.join(".jadecode"));
    let _ = std::fs::write(
        root.join(".jadecode/server.json"),
        json!({"pid": std::process::id(), "endpoint": bound.endpoint(), "started": jc_core::event::now_ms(),
               "socket": match (&bound, &extra_unix) {
                   (Bound::Unix{path,..}, _) | (_, Some(Bound::Unix{path,..})) => path.display().to_string(),
                   _ => String::new(),
               }})
            .to_string(),
    );
    on_ready(&bound);
    eprintln!(
        "jadecode server listening on {} pid={} ready_ms={}",
        bound.describe(),
        std::process::id(),
        t0.elapsed().as_millis()
    );

    // MCP 소켓은 인스턴스가 붙을 곳이다. 지정이 없으면 연 소켓을 그대로 쓴다(Unix일 때).
    let socket_for_mcp = if config.mcp_socket.as_os_str().is_empty() {
        match (&bound, &extra_unix) {
            (Bound::Unix { path, .. }, _) => path.clone(),
            (Bound::Tcp { .. }, Some(Bound::Unix { path, .. })) => path.clone(),
            (Bound::Tcp { .. }, _) => PathBuf::new(),
        }
    } else {
        config.mcp_socket.clone()
    };
    let claude_bin = config
        .claude_bin
        .clone()
        .or_else(|| std::env::var("JADECODE_CLAUDE").ok())
        .unwrap_or_else(|| "claude".to_string());
    let mcp_bin = config
        .mcp_bin
        .clone()
        .or_else(|| std::env::var("JADECODE_MCP").ok().map(PathBuf::from))
        .unwrap_or_else(default_mcp_bin);
    let instances = crate::instances::InstanceManager::spawn(
        root.clone(),
        cmd_tx.clone(),
        claude_bin,
        mcp_bin,
        socket_for_mcp,
        config.wake_interval,
    );
    let state = match crate::state::StateDb::open(&root) {
        Ok(db) => Some(Arc::new(db)),
        Err(e) => {
            eprintln!("state.sqlite를 열지 못해 op 결과를 메모리에만 두고 짝짓기를 끈다: {e}");
            None
        }
    };
    let preview_host = config.preview_host.unwrap_or(match &bound {
        Bound::Tcp { addr, .. } => addr.ip(),
        _ => std::net::IpAddr::from([127, 0, 0, 1]),
    });
    let previews = crate::preview::Previews::new(
        crate::preview::PreviewConfig {
            host: preview_host,
            base: config.preview_base,
            count: 64,
        },
        state.clone(),
    );
    let shared = Arc::new(Shared {
        root: root.clone(),
        head: head_rx,
        cmd: cmd_tx,
        started: t0,
        sent: AtomicU64::new(0),
        instances,
        agent_bins: std::sync::Mutex::new(config.bins.clone()),
        ops: match &state {
            Some(db) => crate::ops::Ops::with_db(db.clone()),
            None => Default::default(),
        },
        state,
        pair_limit: Default::default(),
        tailnet: match &config.tailnet {
            Some(t) => t.clone(),
            None if config.no_tailscale => crate::tailnet::Tailnet::off(),
            None => crate::tailnet::Tailnet::new(config.tailscale_socket.clone()),
        },
        revoked: tokio::sync::broadcast::channel(16).0,
        tcp_addr: Mutex::new(match &bound {
            Bound::Tcp { addr, .. } => Some(*addr),
            _ => None,
        }),
        previews,
        features: crate::features::Features::for_root(&root),
    });
    shared.previews.restore().await;

    if std::env::var("JADECODE_NO_CONNECTORS").is_err() {
        spawn_connector_loop(shared.clone());
    }
    // 자동 실행·PR 찾기(기능 깃발이 꺼져 있으면 이벤트를 읽지 않는다).
    crate::automations::spawn(
        shared.clone(),
        config.automation_tick,
        (config.ci_tick, config.ci_min_gap),
    );
    // 워크트리 자동 정리(깃발과 날수가 있을 때만 일한다).
    crate::wtclean::spawn(shared.clone());

    if let Some(Bound::Unix { listener, .. }) = extra_unix {
        let sh = shared.clone();
        tokio::spawn(async move {
            if let Err(e) = accept_unix(sh, listener).await {
                eprintln!("unix listener end: {e}");
            }
        });
    }
    match bound {
        Bound::Tcp { listener, .. } => {
            accept_tcp(shared, listener, config.tcp_token, open_without_token).await
        }
        Bound::Unix { listener, .. } => accept_unix(shared, listener).await,
    }
}

/// Unix 소켓(0600, 같은 사용자)은 모든 범위를 갖는다.
async fn accept_unix(shared: Arc<Shared>, listener: tokio::net::UnixListener) -> Result<()> {
    loop {
        let (sock, _) = listener.accept().await?;
        let sh = shared.clone();
        tokio::spawn(async move {
            match tokio_tungstenite::accept_async(sock).await {
                Ok(ws) => {
                    if let Err(e) = handle_ws(sh, ws, Conn::admin()).await {
                        eprintln!("conn end: {e}");
                    }
                }
                Err(e) => eprintln!("handshake: {e}"),
            }
        });
    }
}

/// TCP는 손잡기에서 Origin·토큰을 본다. 통과하면 `Act`까지만 갖는다.
/// 짝지은 기기 토큰이면 그 기기의 범위, 인증이 없으면 짝짓기만(`Pair`).
// 손잡기 콜백의 오류 타입은 tungstenite가 정한다.
#[allow(clippy::result_large_err)]
async fn accept_tcp(
    shared: Arc<Shared>,
    listener: tokio::net::TcpListener,
    token: Option<String>,
    open_without_token: bool,
) -> Result<()> {
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
    loop {
        let (sock, peer) = listener.accept().await?;
        let _ = sock.set_nodelay(true);
        let sh = shared.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let mut conn = Conn {
                scope: Scope::Pair,
                device: None,
                peer: peer.to_string(),
            };
            let state = sh.state.clone();
            let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
                let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok());
                let lookup = |hash: &str| state.as_ref().and_then(|s| s.device_by_token_hash(hash));
                match access::authorize_tcp(
                    h("origin"),
                    h("authorization"),
                    token.as_deref(),
                    open_without_token,
                    lookup,
                ) {
                    access::Auth::Ok { scope, device } => {
                        conn.scope = scope;
                        conn.device = device;
                        Ok(resp)
                    }
                    access::Auth::Reject(code, why) => {
                        let mut r = ErrorResponse::new(Some(why.to_string()));
                        *r.status_mut() =
                            tokio_tungstenite::tungstenite::http::StatusCode::from_u16(code)
                                .unwrap_or(
                                    tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN,
                                );
                        Err(r)
                    }
                }
            };
            match tokio_tungstenite::accept_hdr_async(sock, check).await {
                Ok(mut ws) => {
                    if let (Some(d), Some(st)) = (&conn.device, &sh.state) {
                        // 짝지을 때 묶은 tailnet 노드가 아니면 받지 않는다(토큰이 새도 다른 기계에서 못 쓴다).
                        let bound = st.device_node(d);
                        if !sh.tailnet.allows(&bound, peer).await {
                            use tokio_tungstenite::tungstenite::protocol::{
                                frame::coding::CloseCode, CloseFrame,
                            };
                            let _ = ws
                                .close(Some(CloseFrame {
                                    code: CloseCode::from(4401),
                                    reason: "token is bound to another tailnet node".into(),
                                }))
                                .await;
                            eprintln!("기기 {d}: 묶인 노드가 아닌 곳({peer})에서 붙으려 했다");
                            return;
                        }
                        st.device_touch(d, jc_core::event::now_ms());
                    }
                    if let Err(e) = handle_ws(sh, ws, conn).await {
                        eprintln!("conn end: {e}");
                    }
                }
                Err(e) => eprintln!("handshake: {e}"),
            }
        });
    }
}

/// 답이 없는 `ask_human` 권한 요청(seq, 주제, 본문). 최근 50000개 이벤트 안에서 찾는다.
fn open_permission_requests(root: &std::path::Path) -> Vec<(u64, String, Value)> {
    let Ok(c) = index::open_index_ro(root) else {
        return vec![];
    };
    let sql = "SELECT q.seq, q.topic, q.line FROM events q \
         WHERE q.seq > (SELECT COALESCE(MAX(seq), 0) - 50000 FROM events) \
           AND q.kind = 'permission.requested' \
           AND json_extract(q.line, '$.body.mode') = 'ask_human' \
           AND NOT EXISTS (SELECT 1 FROM events r WHERE r.seq > q.seq \
               AND r.kind = 'permission.resolved' \
               AND json_extract(r.line, '$.body.request_seq') = q.seq) \
         ORDER BY q.seq";
    let Ok(mut st) = c.prepare(sql) else {
        return vec![];
    };
    st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)? as u64,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })
    .map(|rows| {
        rows.filter_map(|r| r.ok())
            .map(|(seq, topic, line)| {
                let body = serde_json::from_str::<Value>(&line)
                    .map(|v| v["body"].clone())
                    .unwrap_or(Value::Null);
                (seq, topic, body)
            })
            .collect()
    })
    .unwrap_or_default()
}

/// 어디에 붙을지.
#[derive(Debug, Clone)]
pub enum Bind {
    Tcp(String, u16),
    Unix(PathBuf),
}

/// 준비된 리스너.
pub enum Bound {
    Tcp {
        listener: tokio::net::TcpListener,
        addr: std::net::SocketAddr,
    },
    Unix {
        listener: tokio::net::UnixListener,
        path: PathBuf,
    },
}

impl Bind {
    async fn listen(self) -> Result<Bound> {
        Ok(match self {
            Bind::Tcp(host, port) => {
                let l = tokio::net::TcpListener::bind((host.as_str(), port))
                    .await
                    .with_context(|| format!("bind {host}:{port}"))?;
                let addr = l.local_addr()?;
                Bound::Tcp { listener: l, addr }
            }
            Bind::Unix(path) => {
                // macOS의 유닉스 소켓 경로 한도(sun_path 104바이트)를 넘으면 bind가
                // 알 수 없는 오류로 실패한다. 원인을 바로 알 수 있게 먼저 검사한다.
                let len = path.as_os_str().len();
                let limit = if cfg!(target_os = "macos") { 103 } else { 107 };
                if len > limit {
                    bail!(
                        "유닉스 소켓 경로가 너무 길다({len}자 > {limit}자): {}. \
                         더 짧은 경로를 --socket 으로 주거나 워크스페이스를 짧은 곳에 두라 \
                         (예: /tmp/jc / ~/jc)",
                        path.display()
                    );
                }
                if let Some(d) = path.parent() {
                    std::fs::create_dir_all(d)?;
                }
                let _ = std::fs::remove_file(&path);
                let l = tokio::net::UnixListener::bind(&path)?;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                Bound::Unix { listener: l, path }
            }
        })
    }
}

impl Bound {
    pub fn describe(&self) -> String {
        match self {
            Bound::Tcp { addr, .. } => addr.to_string(),
            Bound::Unix { path, .. } => path.display().to_string(),
        }
    }
    pub fn endpoint(&self) -> Value {
        match self {
            Bound::Tcp { addr, .. } => json!({"transport":"tcp","addr":addr.to_string()}),
            Bound::Unix { path, .. } => {
                json!({"transport":"unix","path":path.display().to_string()})
            }
        }
    }
}

/// 편의 함수: 유닉스 소켓 하나로 서버를 띄운다(첫 버전 기본).
pub async fn serve_unix(root: PathBuf, socket: PathBuf, config: ServerConfig) -> Result<()> {
    serve(root, Bind::Unix(socket), config, |_| {}).await
}

async fn handle_ws<S>(
    sh: Arc<Shared>,
    ws: tokio_tungstenite::WebSocketStream<S>,
    conn: Conn,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let scope = conn.scope;
    let (mut sink, mut stream) = ws.split();
    // 해지되면 보낼 닫기(4401).
    let (close_tx, mut close_rx) = oneshot::channel::<(u16, String)>();
    let mut close_tx = Some(close_tx);
    let mut revoked_rx = sh.revoked.subscribe();
    // 연결당 보내기 줄 둘: 응답 줄과 이벤트 줄. 응답을 먼저 뺀다(재생 이벤트 수백 개 뒤에
    // "허용" 응답이 줄 서지 않게). 둘 다 작게 묶어 느린 클라이언트가 서버 메모리를 키우지 않게
    // 한다(TCP 역압).
    let (out_tx, mut out_rx) = mpsc::channel::<String>(64);
    let (ev_tx, mut ev_rx) = mpsc::channel::<String>(256);
    // 관리자가 아닌 연결에는 서버 머신의 절대 경로를 가려 보낸다.
    let redact_root = (scope < Scope::Admin).then(|| sh.root.clone());
    // 원격(TCP) 연결은 20초마다 Ping, 60초 동안 아무것도 오지 않으면 닫는다.
    let keepalive = scope < Scope::Admin;
    let sender = tokio::spawn(async move {
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        ping.tick().await;
        loop {
            let s = tokio::select! {
                biased;
                c = &mut close_rx => {
                    if let Ok((code, why)) = c {
                        use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};
                        let _ = sink
                            .send(Message::Close(Some(CloseFrame {
                                code: CloseCode::from(code),
                                reason: why.into(),
                            })))
                            .await;
                    }
                    break;
                }
                m = out_rx.recv() => match m { Some(s) => s, None => break },
                m = ev_rx.recv() => match m { Some(s) => s, None => continue },
                _ = ping.tick(), if keepalive => {
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                    continue;
                }
            };
            let s = match &redact_root {
                Some(root) => access::redact_line(s, root),
                None => s,
            };
            if sink.send(Message::text(s)).await.is_err() {
                break;
            }
        }
    });

    let mut subs: HashMap<u64, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut next_sub = 1u64;
    loop {
        let read = async {
            if keepalive {
                tokio::time::timeout(Duration::from_secs(60), stream.next())
                    .await
                    .map_err(|_| ())
            } else {
                Ok(stream.next().await)
            }
        };
        let next = tokio::select! {
            n = read => match n {
                Ok(n) => n,
                Err(()) => break,
            },
            r = revoked_rx.recv(), if conn.device.is_some() => {
                match r {
                    Ok(id) if Some(&id) == conn.device.as_ref() => {
                        if let Some(tx) = close_tx.take() {
                            let _ = tx.send((4401, "device revoked".into()));
                        }
                        // 닫기 프레임이 나갈 틈을 준다.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        break;
                    }
                    _ => continue,
                }
            }
        };
        let Some(msg) = next else { break };
        let msg = msg?;
        let Message::Text(t) = msg else {
            if let Message::Close(_) = msg {
                break;
            }
            continue;
        };
        let t: String = t.to_string();
        let req: Request = match serde_json::from_str(&t) {
            Ok(r) => r,
            Err(e) => {
                let _ = out_tx
                    .send(rpc::err(
                        &Value::Null,
                        Error::new(error_codes::PARSE, e.to_string()),
                    ))
                    .await;
                continue;
            }
        };
        let Some(method) = Method::parse(&req.method) else {
            let _ = out_tx
                .send(rpc::err(
                    &req.id,
                    Error::new(
                        error_codes::METHOD_NOT_FOUND,
                        format!("no method {}", req.method),
                    ),
                ))
                .await;
            continue;
        };
        if method.scope() > scope {
            let _ = out_tx
                .send(rpc::err(
                    &req.id,
                    Error::new(
                        error_codes::FORBIDDEN,
                        format!(
                            "{} needs scope {}, this connection has {}",
                            req.method,
                            method.scope().name(),
                            scope.name()
                        ),
                    ),
                ))
                .await;
            continue;
        }
        let id = req.id.clone();
        let params = req.params.clone();
        let sh2 = sh.clone();
        // 바꾸는 요청에 `op`가 있으면 처음 결과를 기억하고, 다시 오면 그것을 준다.
        let op_key = params
            .get("op")
            .and_then(|v| v.as_str())
            .filter(|op| !op.is_empty() && method.scope() >= Scope::Act)
            .map(|op| format!("{}:{op}", req.method));
        let out = match &op_key {
            None => out_tx.clone(),
            Some(k) => match sh.ops.begin(k) {
                crate::ops::Begin::Done(v) => {
                    let _ = out_tx.send(rpc::ok(&id, crate::ops::replayed(v))).await;
                    continue;
                }
                crate::ops::Begin::Wait(mut rx) => {
                    let out = out_tx.clone();
                    tokio::spawn(async move {
                        let got = tokio::time::timeout(Duration::from_secs(120), rx.changed())
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .and_then(|_| rx.borrow().clone());
                        let resp = match got {
                            Some(v) => rpc::ok(&id, crate::ops::replayed(v)),
                            None => rpc::err(
                                &id,
                                Error::refused(
                                    "the first request with this op failed",
                                    "op_failed",
                                ),
                            ),
                        };
                        let _ = out.send(resp).await;
                    });
                    continue;
                }
                crate::ops::Begin::New => {
                    let (tx, mut rx) = mpsc::channel::<String>(1);
                    let out = out_tx.clone();
                    let sh3 = sh.clone();
                    let k = k.clone();
                    tokio::spawn(async move {
                        match rx.recv().await {
                            Some(line) => {
                                let result = serde_json::from_str::<Value>(&line)
                                    .ok()
                                    .and_then(|v| v.get("result").cloned());
                                sh3.ops.finish(&k, result);
                                let _ = out.send(line).await;
                            }
                            None => sh3.ops.finish(&k, None),
                        }
                    });
                    tx
                }
            },
        };

        let actor = access::request_actor(scope, conn.device.as_deref(), &params);
        match method {
            Method::ServerHello => {
                let head = *sh.head.borrow();
                let resp = match crate::hello::hello(&sh.root, &params, head, scope) {
                    Ok(mut v) => {
                        if let Some(d) = &conn.device {
                            v["device"] = json!({"id": d});
                        }
                        rpc::ok(&id, v)
                    }
                    Err(e) => rpc::err(&id, e),
                };
                let _ = out.send(resp).await;
            }
            Method::EventsUnsubscribe => {
                let sid = params["subscription"].as_u64().unwrap_or(0);
                let found = subs.remove(&sid).map(|h| h.abort()).is_some();
                let _ = out
                    .send(rpc::ok(&id, json!({"subscription": sid, "found": found})))
                    .await;
            }
            Method::EventsSubscribe => {
                let filter = match event_filter(&params, 3) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = out.send(rpc::err(&id, e)).await;
                        continue;
                    }
                };
                let mut from_seq = params["from_seq"].as_u64().unwrap_or(0);
                let slim = params["slim"].as_bool().unwrap_or(false);
                let sid = next_sub;
                next_sub += 1;
                let head = *sh.head.borrow();
                if from_seq > head {
                    let _ = out
                        .send(rpc::err(
                            &id,
                            Error::invalid_params(format!("from_seq {from_seq} > head {head}")),
                        ))
                        .await;
                    continue;
                }
                // `max_replay`: 다시 보낼 이벤트가 이보다 많으면 재생하지 않고 head부터 잇는다.
                // 클라이언트는 `resync_required`를 보고 스냅숏을 새로 받는다.
                let mut resync = false;
                if let Some(max) = params["max_replay"].as_u64() {
                    if head > from_seq
                        && replay_count(&sh, &filter, from_seq, head, max).await > max
                    {
                        resync = true;
                        from_seq = head;
                    }
                }
                let mut r = json!({"subscription": sid, "head_seq": head, "from_seq": from_seq});
                if resync {
                    r["resync_required"] = json!(true);
                }
                let _ = out.send(rpc::ok(&id, r)).await;
                let ev = ev_tx.clone();
                subs.insert(
                    sid,
                    access::spawn_as(actor.clone(), async move {
                        if let Err(e) = subscription(sh2, sid, filter, from_seq, slim, ev).await {
                            eprintln!("sub {sid} end: {e}");
                        }
                    }),
                );
            }
            Method::EventsAppend => {
                let topic = params["topic"].as_str().unwrap_or("").to_string();
                let kind = params["kind"].as_str().unwrap_or("msg").to_string();
                let body = params.get("body").cloned().unwrap_or(Value::Null);
                if access::server_owned_kind(&kind) {
                    let _ = out
                        .send(rpc::err(
                            &id,
                            Error::invalid_params(format!(
                                "kind {kind} is written by the server only"
                            )),
                        ))
                        .await;
                    continue;
                }
                access::spawn_as(actor.clone(), async move {
                    let review = (kind == "msg.report_done").then(|| (topic.clone(), body.clone()));
                    let resp =
                        match append(sh2.clone(), vec![NewEvent::new(topic, kind, body)]).await {
                            Ok(seqs) => {
                                // 완료 후 검토 대기: 끝났다는 보고 뒤에 사람에게 검토 질문을 올린다.
                                if let Some((t, b)) = review {
                                    crate::projects::on_report_done(&sh2, &t, &b).await;
                                }
                                rpc::ok(&id, json!({"seqs": seqs, "seq": seqs.last()}))
                            }
                            Err(e) => rpc::err(&id, e),
                        };
                    let _ = out.send(resp).await;
                });
            }
            Method::EventsHead => {
                let _ = out
                    .send(rpc::ok(&id, json!({"seq": *sh.head.borrow()})))
                    .await;
            }
            Method::EventsTail => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match events_tail(&sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::ServerInfo => {
                let _ = out
                    .send(rpc::ok(
                        &id,
                        json!({
                            "name": "jadecode",
                            "version": jc_core::version::VERSION,
                            "methods": Method::names(),
                            "workspace": sh.root.display().to_string(),
                            "scope": scope.name(),
                            "transport": "websocket+jsonrpc2",
                        }),
                    ))
                    .await;
            }
            Method::ServerStats => {
                access::spawn_as(actor.clone(), async move {
                    let (tx, rx) = oneshot::channel();
                    let _ = sh2.cmd.send(Cmd::Stats { reply: tx }).await;
                    let mut v = rx.await.unwrap_or(json!({}));
                    v["sent_notifications"] = json!(sh2.sent.load(Ordering::Relaxed));
                    v["uptime_ms"] = json!(sh2.started.elapsed().as_millis() as u64);
                    let _ = out.send(rpc::ok(&id, v)).await;
                });
            }
            Method::CardDiff => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_diff(sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardAdd => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_add(sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::Ext(name) => {
                let sh2 = sh.clone();
                access::spawn_as(
                    actor.clone(),
                    access::with_scope(scope, async move {
                        let resp = match ext_call(sh2, name, &params).await {
                            Ok(v) => rpc::ok(&id, v),
                            Err(e) => rpc::err(&id, e),
                        };
                        let _ = out.send(resp).await;
                    }),
                );
            }
            Method::ProjectAdd => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match project_add(sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::InstancesList => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let head = *sh2.head.borrow();
                    let mut v = json!({"instances": sh2.instances.list().await});
                    v["head_seq"] = json!(head);
                    let _ = out.send(rpc::ok(&id, v)).await;
                });
            }
            Method::InstanceStart => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match instance_start(sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::InstanceSend => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match instance_send(&sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::InstanceStop => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let inst = match require_str(&params, "instance") {
                        Ok(x) => x,
                        Err(e) => {
                            let _ = out.send(rpc::err(&id, e)).await;
                            return;
                        }
                    };
                    let resp = match sh2.instances.stop(&inst).await {
                        Ok(()) => rpc::ok(&id, json!({"instance": inst, "stopped": true})),
                        Err(e) => rpc::err(&id, Error::refused(e.to_string(), "instance")),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::PermissionRequest => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match permission_request(sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::PermissionResolve => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let seq = params["request_seq"].as_u64().unwrap_or(0);
                    let allow = params["allow"].as_bool().unwrap_or(false);
                    let msg = params["message"].as_str().unwrap_or("").to_string();
                    let resp = match sh2
                        .instances
                        .resolve_permission(
                            seq,
                            allow,
                            &msg,
                            &access::current_actor().unwrap_or_else(|| "human".into()),
                        )
                        .await
                    {
                        Ok(()) => rpc::ok(&id, json!({"request_seq": seq, "allow": allow})),
                        Err(e) => match earlier_resolution(&sh2, seq).await {
                            // 먼저 답한 쪽이 이긴다. 같은 답이면 성공으로 본다(다시 보낸 요청).
                            Some(r)
                                if r["decision"].as_str()
                                    == Some(if allow { "allow" } else { "deny" }) =>
                            {
                                rpc::ok(
                                    &id,
                                    json!({"request_seq": seq, "allow": allow, "already": true,
                                                    "source": r["source"], "actor": r["actor"]}),
                                )
                            }
                            Some(r) => {
                                let mut err = Error::refused(
                                    format!(
                                        "permission {seq} was already resolved: {}",
                                        r["decision"]
                                    ),
                                    "already_resolved",
                                );
                                if let Some(d) = err.data.as_mut() {
                                    d["resolution"] = r;
                                }
                                rpc::err(&id, err)
                            }
                            None => rpc::err(&id, Error::refused(e.to_string(), "not_pending")),
                        },
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::BotsList => {
                let sh2 = sh.clone();
                let resp = bots_list(&sh2)
                    .map(|v| rpc::ok(&id, v))
                    .unwrap_or_else(|e| rpc::err(&id, e));
                let _ = out.send(resp).await;
            }
            Method::AgentsList => {
                let sh2 = sh.clone();
                let resp = agents_list(&sh2)
                    .map(|v| rpc::ok(&id, v))
                    .unwrap_or_else(|e| rpc::err(&id, e));
                let _ = out.send(resp).await;
            }
            Method::FeaturesGet => {
                let _ = out.send(rpc::ok(&id, features_get(&sh))).await;
            }
            Method::FeaturesSet => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match features_set(&sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::PolicyGet => {
                let sh2 = sh.clone();
                let resp = match policy_get(&sh2) {
                    Ok(v) => rpc::ok(&id, v),
                    Err(e) => rpc::err(&id, e),
                };
                let _ = out.send(resp).await;
            }
            Method::ProjectsList => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match projects_list(&sh2) {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardsList => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match cards_list(&sh2, &params) {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardGet => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_get(&sh2, &params) {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardAppendEvent => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_append(sh2.clone(), &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardSetStatus => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_set_status(&sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::PairingCreate
            | Method::PairingExchange
            | Method::DevicesList
            | Method::DevicesRename
            | Method::DevicesRevoke => {
                let sh2 = sh.clone();
                let peer = conn.peer.clone();
                access::spawn_as(actor.clone(), async move {
                    let r = match method {
                        Method::PairingCreate => pairing_create(&sh2, &params).await,
                        Method::PairingExchange => pairing_exchange(&sh2, &params, &peer).await,
                        Method::DevicesList => devices_list(&sh2),
                        Method::DevicesRename => devices_rename(&sh2, &params),
                        _ => devices_revoke(&sh2, &params).await,
                    };
                    let resp = match r {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::PreviewList
            | Method::PreviewRegister
            | Method::PreviewRemove
            | Method::PreviewOpen => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let r = match method {
                        Method::PreviewList => preview_list(&sh2, &params),
                        Method::PreviewRegister => preview_register(&sh2, &params).await,
                        Method::PreviewRemove => preview_remove(&sh2, &params).await,
                        _ => preview_open(&sh2, &params),
                    };
                    let resp = match r {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::EventsGet
            | Method::InboxList
            | Method::InboxAnswer
            | Method::InboxDismiss
            | Method::SyncState
            | Method::SyncChanges => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let r = match method {
                        Method::EventsGet => events_get(&sh2, &params).await,
                        Method::InboxList => inbox_list(&sh2, &params).await,
                        Method::InboxAnswer => inbox_answer(sh2.clone(), &params).await,
                        Method::InboxDismiss => inbox_dismiss(&sh2, &params).await,
                        Method::SyncState => sync_state(sh2.clone(), &params).await,
                        _ => sync_changes(&sh2, &params).await,
                    };
                    let resp = match r {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
            Method::CardAdvance => {
                let sh2 = sh.clone();
                access::spawn_as(actor.clone(), async move {
                    let resp = match card_advance(&sh2, &params).await {
                        Ok(v) => rpc::ok(&id, v),
                        Err(e) => rpc::err(&id, e),
                    };
                    let _ = out.send(resp).await;
                });
            }
        }
    }
    for (_, s) in subs {
        s.abort();
    }
    sender.abort();
    Ok(())
}

/// 카드 상태·단계 칸을 바꾸고 사건을 남긴다. 인스턴스 관리자·권한 처리에서 쓴다.
fn set_front_raw(
    st: &mut Store,
    card: &str,
    status: Option<&str>,
    stage: Option<&str>,
    kind: &str,
    body: Value,
) -> Result<Vec<u64>> {
    let p = st.root.join(card).join("task.md");
    let content = std::fs::read_to_string(&p)?;
    let cs = card_state(&content)?;
    let mut front = cs.front.clone();
    if let Some(s) = status {
        front.status = s.to_string();
    }
    if let Some(s) = stage {
        front.stage = s.to_string();
        if let Some(i) = front.path.iter().position(|x| x == s) {
            front.path_index = i;
        }
    }
    // 인스턴스 관리자가 부르는 길이다: 본문의 인스턴스가 주체다.
    let actor = body["instance"]
        .as_str()
        .map(|i| format!("instance:{i}"))
        .or(Some("system".to_string()));
    st.set_front_as(card, &front, kind, body, actor)
}

/// 쓰기 스레드에 이벤트를 넣고 커밋을 기다린다(승인 시점 = 돌려준 seq).
async fn append(sh: Arc<Shared>, events: Vec<NewEvent>) -> Result<Vec<u64>, Error> {
    let events = access::stamp(events);
    let (tx, rx) = oneshot::channel();
    sh.cmd
        .send(Cmd::Append { events, reply: tx })
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    rx.await
        .map_err(|_| Error::internal("writer gone"))?
        .map_err(Error::internal)
}

/// 구독·tail의 거르개: `topics`(문자열 = 앞부분 일치, `{t, mode:"exact"}` = 정확히),
/// `kinds`(정확한 종류나 `card.*`), `profile`(`chat`·`attention`·`board`·`all`).
/// `kinds`와 `profile`을 함께 주면 둘 다 맞아야 한다. `first_index`는 첫 물음표 번호다.
fn event_filter(params: &Value, first_index: usize) -> Result<(String, Vec<String>), Error> {
    let mut sels = vec![];
    for t in params["topics"].as_array().into_iter().flatten() {
        match jc_core::topic::TopicSel::from_json(t) {
            Some(s) => sels.push(s),
            None => return Err(Error::invalid_params(format!("bad topic selector {t}"))),
        }
    }
    let (tc, mut args) = jc_core::topic::topic_sel_sql(&sels, first_index);
    let mut cond = format!("({tc})");
    let kinds: Vec<String> = params["kinds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| k.as_str().map(String::from))
        .collect();
    if !kinds.is_empty() {
        let (kc, ka) = jc_core::topic::kinds_sql(&kinds, first_index + args.len());
        cond = format!("{cond} AND ({kc})");
        args.extend(ka);
    }
    if let Some(p) = params["profile"].as_str() {
        let pk: Vec<String> = jc_proto::profile_kinds(p)
            .ok_or_else(|| Error::invalid_params(format!("unknown profile {p}")))?
            .into_iter()
            .map(String::from)
            .collect();
        if !pk.is_empty() {
            let (kc, ka) = jc_core::topic::kinds_sql(&pk, first_index + args.len());
            cond = format!("{cond} AND ({kc})");
            args.extend(ka);
        }
    }
    Ok((cond, args))
}

async fn events_tail(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let limit = params["limit"].as_u64().unwrap_or(50).min(1000);
    let before = params["before_seq"].as_u64();
    let root = sh.root.clone();
    let (cond, args) = event_filter(params, 2)?;
    let slim = params["slim"].as_bool().unwrap_or(false);
    let rows = tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, u64)> {
        let conn = index::open_index_ro(&root)?;
        // 감시 채널(head)은 묶음 끝에 갱신되므로, 색인이 아는 마지막 seq를 직접 읽는다(승인된 seq).
        let last: u64 = conn
            .query_row(
                "SELECT COALESCE((SELECT v FROM meta WHERE k='last_seq'),0)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as u64;
        let head = match before {
            Some(b) => b.saturating_sub(1),
            None => last,
        };
        let sql = format!(
            "SELECT line FROM events WHERE seq <= ?1 AND ({cond}) ORDER BY seq DESC LIMIT {limit}"
        );
        let mut st = conn.prepare(&sql)?;
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(head as i64)];
        for a in &args {
            p.push(Box::new(a.clone()));
        }
        let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let v: Vec<Value> = st
            .query_map(pr.as_slice(), |r| r.get::<_, String>(0))?
            .filter_map(|x| x.ok())
            .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
            .map(|mut e| {
                if slim {
                    crate::slim::slim_event(&mut e);
                }
                e
            })
            .collect();
        Ok((v.into_iter().rev().collect(), last))
    })
    .await
    .map_err(|e| Error::internal(e.to_string()))?
    .map_err(|e| Error::internal(e.to_string()))?;
    Ok(json!({"events": rows.0, "head_seq": rows.1}))
}

pub(crate) fn require_str(params: &Value, key: &str) -> Result<String, Error> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| Error::invalid_params(format!("params.{key} required")))
}

/// 카드 폴더를 찾는다(상대 경로·폴더 이름·ULID·ULID 앞부분).
pub(crate) fn resolve_card(sh: &Shared, needle: &str) -> Result<String, Error> {
    let needle = needle.trim_end_matches('/');
    if needle.is_empty() {
        return Err(Error::invalid_params("card required"));
    }
    // 빠른 길: 정확한 카드 경로(`work/<p>/<c>`)면 파일만 확인하고 끝낸다.
    let seg: Vec<&str> = needle.split('/').collect();
    if let ["work", p, c] = seg.as_slice() {
        let safe = |x: &str| !x.is_empty() && x != "." && x != ".." && !x.contains('\\');
        if safe(p) && safe(c) && sh.root.join(needle).join("task.md").is_file() {
            return Ok(needle.to_string());
        }
    }
    // 그다음 색인(경로·폴더 이름·ULID 앞부분). 색인이 없으면 파일을 훑는다.
    if let Ok(rows) = card_rows(sh) {
        let mut hits: Vec<String> = rows
            .iter()
            .filter(|r| {
                r.path == needle
                    || r.path.rsplit('/').next() == Some(needle)
                    || (!r.id.is_empty() && r.id.starts_with(needle))
            })
            .map(|r| r.path.clone())
            .collect();
        hits.dedup();
        if hits.len() == 1 {
            return Ok(hits.remove(0));
        }
    }
    let layout = index::scan_layout(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    let mut hits: Vec<String> = vec![];
    for c in layout.cards {
        let dir = c.rsplit('/').next().unwrap_or("").to_string();
        if dir == needle || c == needle {
            hits.push(c);
            continue;
        }
        let p = sh.root.join(&c).join("task.md");
        if let Ok(content) = std::fs::read_to_string(p) {
            if let Ok(cs) = card_state(&content) {
                if cs.front.id == needle || cs.front.id.starts_with(needle) {
                    hits.push(c);
                }
            }
        }
    }
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => Err(Error::invalid_params(format!("no card matches {needle:?}"))),
        n => Err(Error::invalid_params(format!(
            "{n} cards match {needle:?}; be more specific"
        ))),
    }
}

fn card_rows(sh: &Shared) -> Result<Vec<CardRow>, Error> {
    let conn = index::open_index_ro(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    index::card_rows(&conn).map_err(|e| Error::internal(e.to_string()))
}

fn cards_list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    // head를 행보다 먼저 읽는다: 그 사이에 들어온 이벤트는 구독이 다시 주므로(두 번 적용될 수는
    // 있어도) 빠지지 않는다. 클라이언트 리듀서는 seq로 멱등이다.
    let head = *sh.head.borrow();
    let project = params.get("project").and_then(|v| v.as_str());
    let stage = params.get("stage").and_then(|v| v.as_str());
    let conn = index::open_index_ro(&sh.root).ok();
    // `since_seq`: 그 뒤에 카드 주제에 이벤트가 생긴 카드만 준다. 너무 많이 뒤처졌으면 전부 준다.
    let since = params.get("since_seq").and_then(|v| v.as_u64());
    let changed: Option<std::collections::HashSet<String>> = match (since, conn.as_ref()) {
        (Some(s), Some(c)) => changed_card_topics(c, s),
        _ => None,
    };
    let all = card_rows(sh)?;
    let paths: Vec<String> = all
        .iter()
        .filter(|r| {
            project
                .map(|p| r.path.starts_with(&format!("work/{p}/")))
                .unwrap_or(true)
        })
        .map(|r| r.path.clone())
        .collect();
    let rows: Vec<Value> = all
        .into_iter()
        .filter(|r| {
            changed
                .as_ref()
                .map(|t| t.contains(&card_topic(&r.path)))
                .unwrap_or(true)
        })
        .filter(|r| {
            project
                .map(|p| r.path.starts_with(&format!("work/{p}/")))
                .unwrap_or(true)
        })
        .filter(|r| stage.map(|s| r.stage == s).unwrap_or(true))
        .map(|r| {
            let last = conn
                .as_ref()
                .and_then(|c| index::last_chat_line(c, &card_topic(&r.path)).ok().flatten())
                .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                .map(|v| json!({"seq":v["seq"],"ts":v["ts"],"topic":v["topic"],"kind":v["kind"],"body":v["body"]}));
            json!({"path":r.path,"id":r.id,"title":r.title,"project":r.project,
                   "stage":r.stage,"status":r.status,"last":last})
        })
        .collect();
    match (since, changed.is_some()) {
        // 바뀐 카드만 담았다. `paths`로 사라진 카드를 알 수 있다.
        (Some(s), true) => Ok(json!({"cards": rows, "head_seq": head, "since_seq": s,
                                     "partial": true, "paths": paths})),
        (Some(s), false) => Ok(json!({"cards": rows, "head_seq": head, "since_seq": s,
                                      "partial": false})),
        _ => Ok(json!({"cards": rows, "head_seq": head})),
    }
}

/// `since` 뒤에 이벤트가 생긴 카드 주제들. 뒤처진 이벤트가 너무 많으면 `None`(전부 다시 받는다).
fn changed_card_topics(
    c: &rusqlite::Connection,
    since: u64,
) -> Option<std::collections::HashSet<String>> {
    const MAX: i64 = 5000;
    let n: i64 = c
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE seq > ?1 LIMIT {})",
                MAX + 1
            ),
            [since as i64],
            |r| r.get(0),
        )
        .ok()?;
    if n > MAX {
        return None;
    }
    let mut st = c
        .prepare(
            "SELECT DISTINCT topic FROM events WHERE seq > ?1 AND topic LIKE 'project/%/card/%'",
        )
        .ok()?;
    let topics = st
        .query_map([since as i64], |r| r.get::<_, String>(0))
        .ok()?
        .filter_map(|r| r.ok())
        // 하위 주제(`…/card/<id>/…`)는 카드 주제로 줄인다.
        .map(|t| t.split('/').take(4).collect::<Vec<_>>().join("/"))
        .collect();
    Some(topics)
}

fn card_get(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let head = *sh.head.borrow();
    let needle = require_str(params, "card")?;
    let rel = resolve_card(sh, &needle)?;
    let content = std::fs::read_to_string(sh.root.join(&rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    // `if_hash`가 지금 파일 해시와 같으면 본문을 다시 보내지 않는다.
    if params.get("if_hash").and_then(|v| v.as_str()) == Some(cs.file_hash.as_str()) {
        return Ok(json!({
            "path": rel,
            "unchanged": true,
            "file_hash": cs.file_hash,
            "head_seq": head,
        }));
    }
    let row = card_rows(sh)?.into_iter().find(|r| r.path == rel);
    Ok(json!({
        "file_hash": cs.file_hash,
        "path": rel,
        "id": cs.front.id,
        "title": cs.front.title,
        "project": cs.front.project,
        "front": cs.front,
        "stage": cs.front.stage,
        "status": cs.front.status,
        "indexed": row.map(|r| json!({"stage":r.stage,"status":r.status,"file_hash":r.file_hash})),
        "markdown": content,
        "head_seq": head,
    }))
}

/// `card.diff {card, max_lines=4000}` → `{path, text}`. 카드 폴더의 git 변경사항.
async fn card_diff(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let max = params
        .get("max_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(4000)
        .clamp(1, 20_000) as usize;
    let dir = sh.root.join(&rel);
    let text = tokio::task::spawn_blocking(move || crate::diff::collect_diff(&dir, max))
        .await
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok(json!({"path": rel, "text": text}))
}

async fn card_append(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let needle = require_str(params, "card")?;
    let rel = resolve_card(&sh, &needle)?;
    let kind = params
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("card.note")
        .to_string();
    if !kind.starts_with("card.") && !kind.starts_with("msg.") {
        return Err(Error::invalid_params("kind must start with card./msg."));
    }
    if access::server_owned_kind(&kind) {
        return Err(Error::invalid_params(format!(
            "kind {kind} is written by the server only"
        )));
    }
    let body = params.get("body").cloned().unwrap_or(Value::Null);
    let seqs = append(
        sh.clone(),
        vec![NewEvent::new(card_topic(&rel), kind.clone(), body)],
    )
    .await?;
    Ok(json!({"path": rel, "kind": kind, "seqs": seqs}))
}

/// `task.md` 앞머리의 서버 소유 칸을 새로 쓴다.
pub(crate) async fn set_front_cmd(
    sh: &Shared,
    rel: &str,
    front: Front,
    kind: &str,
    body: Value,
) -> Result<Vec<u64>, Error> {
    let (tx, rx) = oneshot::channel();
    sh.cmd
        .send(Cmd::SetFront {
            card: rel.to_string(),
            front: Box::new(front),
            kind: kind.to_string(),
            body,
            actor: access::current_actor(),
            reply: tx,
        })
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    rx.await
        .map_err(|_| Error::internal("writer gone"))?
        .map_err(Error::internal)
}

async fn card_set_status(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let needle = require_str(params, "card")?;
    let status = require_str(params, "status")?;
    const OK: &[&str] = &[
        "idle",
        "working",
        "blocked",
        "waiting_human",
        "done",
        "failed",
    ];
    if !OK.contains(&status.as_str()) {
        return Err(Error::invalid_params(format!(
            "status must be one of {OK:?}"
        )));
    }
    let rel = resolve_card(sh, &needle)?;
    let content = std::fs::read_to_string(sh.root.join(&rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    let from = cs.front.status.clone();
    if let Some(expect) = params.get("expect_status").and_then(|v| v.as_str()) {
        if expect != from {
            return Err(stale(
                format!("status is {from}, not {expect}"),
                json!({"status": from}),
            ));
        }
    }
    let mut front = cs.front.clone();
    front.status = status.clone();
    let seqs = set_front_cmd(
        sh,
        &rel,
        front,
        "card.status_changed",
        json!({"from": from, "to": status, "source": "rpc"}),
    )
    .await?;
    crate::projects::after_status(sh, &rel, &status).await;
    Ok(json!({"path": rel, "status": status, "seqs": seqs}))
}

/// 이미 닫힌 권한 요청의 `permission.resolved` 본문. 닫힘 이벤트는 대기 맵에서 빠진 뒤에
/// 써지므로 잠깐 기다렸다 한 번 더 본다.
async fn earlier_resolution(sh: &Shared, request_seq: u64) -> Option<Value> {
    for attempt in 0..2 {
        let root = sh.root.clone();
        let found = tokio::task::spawn_blocking(move || -> Option<Value> {
            let c = index::open_index_ro(&root).ok()?;
            let line: String = c
                .query_row(
                    "SELECT line FROM events WHERE seq > ?1 AND kind = 'permission.resolved' \
                     AND json_extract(line, '$.body.request_seq') = ?1 ORDER BY seq LIMIT 1",
                    [request_seq as i64],
                    |r| r.get(0),
                )
                .ok()?;
            let v: Value = serde_json::from_str(&line).ok()?;
            Some(v["body"].clone())
        })
        .await
        .ok()
        .flatten();
        if found.is_some() || attempt == 1 {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    None
}

/// 비교 후 바꾸기가 어긋났다: `REFUSED reason:"stale"` + 지금 상태.
pub(crate) fn stale(message: String, now: Value) -> Error {
    let mut e = Error::refused(message, "stale");
    if let Some(d) = e.data.as_mut() {
        d["now"] = now;
    }
    e
}

/// 다음 단계로 옮긴다. 경로 끝이면 거절한다(완료는 별도 사람 절차).
async fn card_advance(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let needle = require_str(params, "card")?;
    let rel = resolve_card(sh, &needle)?;
    let content = std::fs::read_to_string(sh.root.join(&rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    if let Some(expect) = params.get("expect_stage").and_then(|v| v.as_str()) {
        if expect != cs.front.stage {
            return Err(stale(
                format!("stage is {}, not {expect}", cs.front.stage),
                json!({"stage": cs.front.stage}),
            ));
        }
    }
    // `to`가 있으면 경로 안의 그 단계로 바로 옮긴다(칸반 끌어 놓기). 없으면 다음 단계.
    let (index, next) = match params.get("to").and_then(|v| v.as_str()) {
        Some(to) => match cs.front.path.iter().position(|s| s == to) {
            Some(i) => (i, to.to_string()),
            None => {
                return Err(Error::refused(
                    format!("stage {to} is not on this card's path"),
                    "not_on_path",
                ))
            }
        },
        None => match cs.front.next_stage() {
            Some(n) => (cs.front.path_index + 1, n.to_string()),
            None => {
                return Err(Error::refused(
                    format!("card at end of path ({})", cs.front.stage),
                    "path_end",
                ))
            }
        },
    };
    let from = cs.front.stage.clone();
    if from == next {
        return Ok(json!({"path": rel, "stage": next, "seqs": []}));
    }
    // 완료 후 검토 대기: 사람이 받기 전에는 봇이 카드를 옮기지 못한다.
    if sh.features.on(jc_core::features::ids::REVIEW_RETURN)
        && crate::projects::called_by_agent()
        && crate::projects::open_review(sh, &rel).await.is_some()
    {
        return Err(Error::refused(
            "사람 검토를 기다리는 카드다. 사람이 받기 전에는 옮기지 않는다.",
            "review_pending",
        ));
    }
    // 여러 에이전트 비교 중: 사람이 시도를 고르기 전에는 봇이 카드를 옮기지 못한다.
    if sh.features.on(jc_core::features::ids::BEST_OF_N)
        && crate::projects::called_by_agent()
        && crate::bestof::running(&sh.root, &rel)
    {
        return Err(Error::refused(
            "여러 에이전트가 비교 중인 카드다. 사람이 고르기 전에는 옮기지 않는다.",
            "bestof_pending",
        ));
    }
    let mut front = cs.front.clone();
    front.path_index = index;
    front.stage = next.clone();
    front.status = "idle".into();
    let seqs = set_front_cmd(
        sh,
        &rel,
        front,
        "card.stage_changed",
        json!({"from": from, "to": next, "source": "rpc"}),
    )
    .await?;
    Ok(json!({"path": rel, "stage": next, "seqs": seqs}))
}

fn projects_list(sh: &Shared) -> Result<Value, Error> {
    let layout = index::scan_layout(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    let cards = card_rows(sh)?;
    let rows: Vec<Value> = layout
        .projects
        .iter()
        .map(|p| {
            let slug = p.rsplit('/').next().unwrap_or("").to_string();
            let toml = std::fs::read_to_string(sh.root.join(p).join("project.toml")).ok();
            let name = toml
                .as_deref()
                .and_then(|s| s.parse::<toml::Table>().ok())
                .and_then(|t| t.get("name").and_then(|v| v.as_str().map(String::from)))
                .unwrap_or_else(|| slug.clone());
            let n = cards
                .iter()
                .filter(|c| c.path.starts_with(&format!("{p}/")))
                .count();
            json!({"path":p,"slug":slug,"topic":project_topic(p),"name":name,"cards":n})
        })
        .collect();
    Ok(json!({"projects": rows}))
}

/// 구독: `from_seq` 뒤 이벤트를 색인에서 읽어 보낸다. 구독자별 버퍼가 없다.
/// `from_seq`와 `head` 사이에서 구독 조건에 맞는 이벤트 수(많아도 `max + 1`까지만 센다).
async fn replay_count(
    sh: &Shared,
    (cond, args): &(String, Vec<String>),
    from_seq: u64,
    head: u64,
    max: u64,
) -> u64 {
    let root = sh.root.clone();
    let (cond, args) = (cond.clone(), args.clone());
    tokio::task::spawn_blocking(move || -> Option<u64> {
        let c = index::open_index_ro(&root).ok()?;
        let mut p: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(from_seq as i64), Box::new(head as i64)];
        for a in &args {
            p.push(Box::new(a.clone()));
        }
        let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        c.query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE seq > ?1 AND seq <= ?2 \
                 AND ({cond}) LIMIT {})",
                max.saturating_add(1).min(i64::MAX as u64)
            ),
            pr.as_slice(),
            |r| r.get::<_, i64>(0),
        )
        .ok()
        .map(|n| n as u64)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(0)
}

async fn subscription(
    sh: Arc<Shared>,
    sid: u64,
    (cond, args): (String, Vec<String>),
    from_seq: u64,
    slim: bool,
    out: mpsc::Sender<String>,
) -> Result<()> {
    const LIMIT: i64 = 512;
    let root = sh.root.clone();
    let conn = Arc::new(Mutex::new(index::open_index_ro(&root)?));
    let sql = format!(
        "SELECT seq, line FROM events WHERE seq > ?1 AND seq <= ?2 AND ({cond}) ORDER BY seq LIMIT {LIMIT}"
    );
    let mut cursor = from_seq;
    let mut head_rx = sh.head.clone();
    loop {
        let head = *head_rx.borrow_and_update();
        if head > cursor {
            let c = conn.clone();
            let sql2 = sql.clone();
            let args2 = args.clone();
            let rows: Vec<(u64, String)> =
                tokio::task::spawn_blocking(move || -> Result<Vec<(u64, String)>> {
                    let c = c.lock().unwrap();
                    let mut st = c.prepare_cached(&sql2)?;
                    let mut p: Vec<Box<dyn rusqlite::ToSql>> =
                        vec![Box::new(cursor as i64), Box::new(head as i64)];
                    for a in &args2 {
                        p.push(Box::new(a.clone()));
                    }
                    let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
                    let v = st
                        .query_map(pr.as_slice(), |r| {
                            Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(v)
                })
                .await??;
            let n = rows.len();
            let mut last = cursor;
            for (seq, line) in rows {
                let line = if slim {
                    crate::slim::slim_line(line)
                } else {
                    line
                };
                let msg = format!(
                    "{{\"jsonrpc\":\"2.0\",\"method\":\"events.event\",\"params\":{{\"subscription\":{sid},\"event\":{line}}}}}"
                );
                out.send(msg).await.map_err(|_| anyhow::anyhow!("closed"))?;
                sh.sent.fetch_add(1, Ordering::Relaxed);
                last = seq;
            }
            cursor = if (n as i64) < LIMIT { head } else { last };
            continue;
        }
        head_rx.changed().await?;
    }
}

// ---------- 인스턴스·권한·봇·정책 RPC ----------

/// `instance.start {role, project, card?, bot, model?, id?}`
pub(crate) async fn instance_start(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    instance_start_with(sh, params, String::new()).await
}

/// 워커·오케스트레이터를 띄운다. `extra_brief`는 첫 브리프 끝에 붙는다(인수인계 요약 같은 것).
///
/// 깃발이 켜져 있을 때만 더 하는 일: `profile`(실행 프로필)의 에이전트·모델·봇·인자·환경을 쓰고,
/// 일시정지된 카드면 이어서 하는 브리프를 붙이며, 워크트리를 새로 만들었으면 준비 스크립트가 끝날
/// 때까지 첫 브리프를 미룬다.
pub(crate) async fn instance_start_with(
    sh: Arc<Shared>,
    params: &Value,
    extra_brief: String,
) -> Result<Value, Error> {
    use jc_core::features::ids;
    let profile = match params
        .get("profile")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        Some(name) => {
            crate::projects::need(&sh, ids::LAUNCH_PROFILES)?;
            Some(
                crate::agentops::profile(&sh.root, name)
                    .ok_or_else(|| Error::invalid_params(format!("no profile {name}")))?,
            )
        }
        None => None,
    };
    let nonempty = |v: Option<&str>| v.filter(|s| !s.is_empty()).map(String::from);
    let role = crate::instances::Role::parse(
        params
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or("worker"),
    );
    let project = require_str(params, "project")?;
    let card = match role {
        crate::instances::Role::Worker => Some(resolve_card(&sh, &require_str(params, "card")?)?),
        crate::instances::Role::Orchestrator => None,
    };
    // 일시정지된 카드: 기록을 꺼내 봇·에이전트·모델을 채우고 이어서 하는 브리프를 붙인다.
    let resumed = match &card {
        Some(c) if sh.features.on(ids::PAUSE_RESUME) => {
            crate::agentops::resume_on_start(&sh.root, c)
        }
        _ => None,
    };
    let rec = resumed.as_ref().map(|(r, _)| r);
    // 부르는 쪽이 준 값이 먼저다(빈 글이어도 예전처럼 그대로 쓴다). 그다음 프로필, 일시정지 기록.
    let given = |key: &str| params.get(key).and_then(|v| v.as_str()).map(String::from);
    let bot = given("bot")
        .or_else(|| nonempty(profile.as_ref().map(|p| p.bot.as_str())))
        .or_else(|| rec.map(|r| r.bot.clone()).filter(|b| !b.is_empty()))
        .unwrap_or_else(|| "worker".to_string());
    if !access::valid_bot_name(&bot) || !sh.root.join("bots").join(&bot).is_dir() {
        return Err(Error::invalid_params(format!("no such bot: {bot}")));
    }
    let model = given("model").or_else(|| {
        nonempty(profile.as_ref().map(|p| p.model.as_str()))
            .or_else(|| rec.and_then(|r| r.model.clone()))
    });
    let agent_owned = given("agent").or_else(|| {
        nonempty(profile.as_ref().map(|p| p.agent.as_str()))
            .or_else(|| rec.map(|r| r.agent.clone()).filter(|a| !a.is_empty()))
    });
    let agent_override = agent_owned.as_deref();
    // 준비 스크립트: 이번에 새로 만들 워크트리(만들기 전에 본다).
    let fresh = match &card {
        Some(c) if sh.features.on(ids::RUN_SCRIPTS) => {
            crate::agentops::missing_worktrees(&sh.root, c)
        }
        _ => vec![],
    };
    let id = params
        .get("id")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| {
            let tag = match role {
                crate::instances::Role::Worker => "w",
                crate::instances::Role::Orchestrator => "o",
            };
            format!("{tag}-{}", jc_core::ulid::new_id().to_lowercase())
        });
    let mut spec =
        crate::instances::build_spec(&sh.root, id, role, project, card.clone(), &bot, model)
            .map_err(|e| Error::invalid_params(e.to_string()))?;
    if let Some((_, b)) = &resumed {
        spec.extra_brief.push_str(b);
    }
    spec.extra_brief.push_str(&extra_brief);
    if let Some(p) = &profile {
        spec.extra_args = p.args.clone();
        spec.extra_env = p.env.clone();
        spec.profile = Some(p.name.clone());
    }
    if let (Some(c), false) = (&card, fresh.is_empty()) {
        let made: Vec<(String, std::path::PathBuf)> = fresh
            .iter()
            .map(|r| (r.clone(), sh.root.join(c).join(r)))
            .filter(|(_, d)| crate::worktree::is_git_repo(d))
            .collect();
        if let Some(rx) = crate::agentops::spawn_setup(sh.clone(), c, made) {
            spec.setup_gate = Some(Arc::new(Mutex::new(Some(rx))));
        }
    }
    // 조정만 하는 오케스트레이터: 파일 쓰기를 정책에서 뺀다.
    if role == crate::instances::Role::Orchestrator
        && sh.features.on(jc_core::features::ids::STRICT_COORDINATOR)
    {
        spec.policy = crate::projects::coordinator_policy(spec.policy);
    }
    if let Some(a) = agent_override {
        spec.agent =
            jc_driver::AgentKind::parse(a).map_err(|e| Error::invalid_params(e.to_string()))?;
    }
    let info = sh
        .instances
        .start(spec)
        .await
        .map_err(|e| Error::internal(e.to_string()))?;
    let info = serde_json::to_value(&info).unwrap_or(Value::Null);
    if let (Some((rec, _)), Some(c)) = (&resumed, &card) {
        crate::agentops::after_resume(&sh, c, rec, &info).await;
    }
    Ok(json!({"instance": info}))
}

/// `instance.send {instance, text}`
async fn instance_send(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let inst = require_str(params, "instance")?;
    let text = require_str(params, "text")?;
    sh.instances
        .send(&inst, &text)
        .await
        .map_err(|e| Error::refused(e.to_string(), "instance"))?;
    // 사람이 보낸 말도 이력으로 남긴다(늦게 봐도 대화 앞뒤가 이어지도록).
    if let Some(info) = sh.instances.list().await.into_iter().find(|i| i.id == inst) {
        let topic = match &info.card {
            Some(c) => card_topic(c),
            None => format!("project/{}", info.project),
        };
        let from = params
            .get("from")
            .and_then(|v| v.as_str())
            .unwrap_or("human")
            .to_string();
        let _ = sh
            .append(vec![NewEvent::new(
                topic,
                "msg.human",
                json!({"instance": inst, "text": text, "from": from}),
            )])
            .await;
    }
    Ok(json!({"instance": inst, "sent": true}))
}

/// `permission.request {tool_name, input, tool_use_id, instance}`
/// Claude Code의 `--permission-prompt-tool`이 부른다. 응답 계약을 그대로 돌려준다.
async fn permission_request(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let inst = require_str(params, "instance")?;
    let tool = params
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let input = params.get("input").cloned().unwrap_or(json!({}));
    let tuid = params
        .get("tool_use_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // AskUserQuestion은 권한 RPC가 곧 질문 RPC다(S2). 질문 메시지로 바꾼다.
    if tool == "AskUserQuestion" {
        return ask_user_question(sh, &inst, &input).await;
    }
    let d = sh
        .instances
        .permission(&inst, &tool, input.clone(), &tuid)
        .await;
    Ok(if d.allow {
        json!({"behavior": "allow", "updatedInput": input})
    } else {
        json!({"behavior": "deny", "message": d.message})
    })
}

/// AskUserQuestion → `msg.ask` 이벤트 → 사람/오케스트레이터가 `permission.resolve`로 답하면
/// `updatedInput.answers`로 돌려준다. 지금은 답이 오면 allow, 시간 초과면 deny.
async fn ask_user_question(sh: Arc<Shared>, inst: &str, input: &Value) -> Result<Value, Error> {
    let qs = input
        .get("questions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = qs.first().cloned().unwrap_or(json!({}));
    let q = first
        .get("question")
        .and_then(|v| v.as_str())
        .unwrap_or("질문")
        .to_string();
    let options: Vec<String> = first
        .get("options")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|o| o.get("label").and_then(|l| l.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let (topic, card) = {
        let list = sh.instances.list().await;
        match list.into_iter().find(|i| i.id == inst) {
            Some(i) => (
                match &i.card {
                    Some(c) => jc_core::topic::card_topic(c),
                    None => format!("project/{}", i.project),
                },
                i.card,
            ),
            None => ("global".to_string(), None),
        }
    };
    let seqs = sh
        .append(vec![NewEvent::new(
            topic,
            "msg.ask",
            json!({"question": q, "options": options, "via":"AskUserQuestion","instance":inst,
                   "actor":{"role":"worker","instance":inst,"card":card}}),
        )])
        .await?;
    let seq = *seqs.first().unwrap_or(&0);
    // 사람 답은 `permission.resolve`로 온다. 여기서는 구현을 단순하게: 바로 deny하고
    // 질문 이벤트로 남긴다(답은 다음 턴으로 전달 — S3가 시험한 방식).
    let _ = seq;
    Ok(json!({
        "behavior": "deny",
        "message": "이 질문은 jadecode가 이벤트로 남겼다. 답이 오면 새 메시지로 전달된다. 지금은 하던 일을 계속하거나 기다려라.",
    }))
}

/// `bots.list`
fn bots_list(sh: &Shared) -> Result<Value, Error> {
    let dir = sh.root.join("bots");
    let mut out = vec![];
    if dir.is_dir() {
        let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| Error::internal(e.to_string()))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        names.sort();
        for p in names {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            match jc_driver::spec::BotSpec::load(&p) {
                Ok(spec) => out.push(json!({
                    "name": spec.name, "dir": name, "title": spec.title,
                    "agent": spec.agent, "model": spec.model, "policy": spec.policy,
                    "instructions": spec.instructions, "skills": spec.skills,
                })),
                Err(e) => out.push(json!({"name": name, "dir": name, "error": e.to_string()})),
            }
        }
    }
    Ok(json!({"bots": out}))
}

/// `features.get` — 깃발 값 전부(`{id: bool}`)와 정의 목록.
fn features_get(sh: &Shared) -> Value {
    json!({
        "features": sh.features.get().to_json(),
        "registry": jc_core::features::registry_json(),
    })
}

/// `features.set` — `{id, on}` 하나 또는 `{features: {id: bool}}` 여럿을 바꾼다.
/// 파일에 쓰고 `global`에 `features.changed`(바뀐 뒤 값 전부)를 남겨 다른 기기가 따라오게 한다.
async fn features_set(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let mut changes: Vec<(String, bool)> = vec![];
    if let Some(id) = params.get("id").and_then(|v| v.as_str()) {
        let on = params
            .get("on")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| Error::invalid_params("on (bool) is required"))?;
        changes.push((id.to_string(), on));
    }
    if let Some(m) = params.get("features").and_then(|v| v.as_object()) {
        for (k, v) in m {
            let on = v
                .as_bool()
                .ok_or_else(|| Error::invalid_params(format!("features.{k} must be a bool")))?;
            changes.push((k.clone(), on));
        }
    }
    if changes.is_empty() {
        return Err(Error::invalid_params("id+on or features is required"));
    }
    if let Some((bad, _)) = changes
        .iter()
        .find(|(id, _)| !jc_core::features::is_known(id))
    {
        return Err(Error::invalid_params(format!("unknown feature {bad:?}")));
    }
    let before = sh.features.get();
    let after = sh.features.set_many(&changes).map_err(blocking_err)?;
    let changed: serde_json::Map<String, Value> = changes
        .iter()
        .filter(|(id, _)| before.on(id) != after.on(id))
        .map(|(id, _)| (id.clone(), Value::Bool(after.on(id))))
        .collect();
    let mut seqs = vec![];
    if !changed.is_empty() {
        seqs = sh
            .append(vec![NewEvent::new(
                "global",
                "features.changed",
                json!({"features": after.to_json(), "changed": changed}),
            )])
            .await?;
    }
    Ok(json!({"features": after.to_json(), "changed": changed, "seqs": seqs}))
}

/// `policy.get` — 사람이 정한 값(봇 수 상한·예산·사람 절차·권한 시간 상한).
fn policy_get(sh: &Shared) -> Result<Value, Error> {
    let p = sh.root.join("policy/policy.toml");
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let table: toml::Table = text.parse().unwrap_or_default();
    let v = serde_json::to_value(table).map_err(|e| Error::internal(e.to_string()))?;
    let mut out = json!({"policy": v, "path": p.display().to_string()});
    out["defaults"] = json!({
        "permission_timeout_min": 25,
        "human_procedures": ["merge_protected_branch","deploy","external_message","budget_exceeded","project_delete"],
        "bots_max": 10,
    });
    // 조정만 하는 오케스트레이터: 켜져 있을 때만 무엇을 막는지 알린다.
    if sh.features.on(jc_core::features::ids::STRICT_COORDINATOR) {
        out["coordinator"] = json!({
            "strict": true,
            "denied": crate::projects::EDIT_TOOLS,
            "note": crate::projects::COORDINATOR_DENY,
        });
    }
    Ok(out)
}

// ---------- 생성 RPC(서버가 돌 때 CLI가 쓴다) ----------

/// `card.add {project, title, path?, repos?, depends_on?, parent?, body?}`
pub(crate) async fn card_add(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let project = require_str(params, "project")?;
    let title = require_str(params, "title")?;
    let path: Vec<String> = params["path"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_else(|| {
            ["refine", "implement", "verify", "pr", "report"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        });
    let mut repos: Vec<jc_core::taskmd::RepoRef> = params["repos"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| serde_json::from_value(r.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    // 레포를 안 정하면 프로젝트의 레포를 쓴다(브랜치는 워크트리를 열 때 카드 이름으로 정한다).
    if repos.is_empty() {
        repos = crate::worktree::project_repos(&sh.root, &project)
            .into_iter()
            .map(|r| jc_core::taskmd::RepoRef {
                repo: r.name,
                branch: String::new(),
                base: String::new(),
            })
            .collect();
    }
    let depends_on: Vec<String> = params["depends_on"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let parent = if sh.features.on(jc_core::features::ids::FAN_OUT) {
        // 하위 카드: 부모를 카드 경로로 맞춘다(없는 카드면 거절).
        crate::projects::normalize_parent(&sh, params)?
    } else {
        params
            .get("parent")
            .and_then(|v| v.as_str())
            .map(String::from)
    };
    let body = params
        .get("body")
        .and_then(|v| v.as_str())
        .map(String::from);
    let nc = jc_core::NewCard {
        project,
        title,
        path,
        repos,
        depends_on,
        parent,
        body,
    };
    let root = sh.root.clone();
    let (rel, id, front) =
        tokio::task::spawn_blocking(move || jc_core::card::materialize(&root, &nc))
            .await
            .map_err(|e| Error::internal(e.to_string()))?
            .map_err(|e| Error::invalid_params(e.to_string()))?;
    let (rtx, rrx) = oneshot::channel();
    sh.cmd
        .send(Cmd::RegisterCard {
            card: rel.clone(),
            reply: rtx,
        })
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    let _ = rrx.await;
    let seqs = sh
        .append(vec![
            NewEvent::new(
                card_topic(&rel),
                "card.created",
                json!({"id":id,"title":front.title,"project":front.project,"path":front.path,
                       "repos":front.repos,"depends_on":front.depends_on,"parent":front.parent}),
            ),
            NewEvent::new(
                project_topic(&format!("work/{}", front.project)),
                "card.added",
                json!({"card":rel,"id":id,"title":front.title}),
            ),
        ])
        .await?;
    // 담당자(`task_owners`): 넘겨준 이름, 사람이 만들었으면 만든 사람, 봇의 하위 카드면 부모의 담당자.
    crate::cardmeta::on_card_added(&sh, &rel, params, front.parent.as_deref()).await;
    Ok(json!({"path": rel, "id": id, "seqs": seqs}))
}

/// `project.add {name, repo?}`
async fn project_add(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let name = require_str(params, "name")?;
    // `repo_path`: 사람 컴퓨터의 레포 폴더. 카드마다 여기서 워크트리를 연다.
    let repo_path = params
        .get("repo_path")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let s = match (s.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(h)) => std::path::PathBuf::from(h).join(rest),
                _ => std::path::PathBuf::from(s),
            };
            std::fs::canonicalize(&s).unwrap_or(s)
        });
    if let Some(p) = &repo_path {
        if !crate::worktree::is_git_repo(p) {
            return Err(Error::invalid_params(format!(
                "not a git repository: {}",
                p.display()
            )));
        }
    }
    let repo = params
        .get("repo")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            repo_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
        });
    let root = sh.root.clone();
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        return Err(Error::invalid_params(
            "project name needs ascii letters or digits",
        ));
    }
    let rel = format!("work/{slug}");
    let abs = root.join(&rel);
    if abs.exists() {
        return Err(Error::refused(format!("project exists: {slug}"), "exists"));
    }
    tokio::fs::create_dir_all(&abs)
        .await
        .map_err(|e| Error::internal(e.to_string()))?;
    let repos = match (&repo, &repo_path) {
        (Some(r), Some(p)) => format!(
            "[[repos]]\nname = {}\npath = {}\n",
            toml::Value::String(r.clone()),
            toml::Value::String(p.display().to_string())
        ),
        (Some(r), None) => format!("[[repos]]\nname = {}\n", toml::Value::String(r.clone())),
        _ => String::new(),
    };
    tokio::fs::write(
        abs.join("project.toml"),
        format!(
            "# jadecode 프로젝트\nname = \"{}\"\nslug = \"{slug}\"\n{repos}",
            name.replace('"', "'")
        ),
    )
    .await
    .map_err(|e| Error::internal(e.to_string()))?;
    let seqs = sh
        .append(vec![NewEvent::new(
            project_topic(&rel),
            "project.created",
            json!({"name":name,"slug":slug,"repos":repo,
                   "repo_path": repo_path.as_ref().map(|p| p.display().to_string())}),
        )])
        .await?;
    Ok(json!({"path": rel, "slug": slug, "seqs": seqs}))
}

/// 외부 사이클(수집함·커넥터) RPC.
async fn ext_call(sh: Arc<Shared>, name: &str, params: &Value) -> Result<Value, Error> {
    use crate::{connectors, intake};
    let internal = |e: anyhow::Error| Error::internal(format!("{e:#}"));
    match name {
        "intake.add" => intake::add(sh, params).await,
        "intake.list" => intake::list(&sh, params),
        "intake.get" => intake::get(&sh, params),
        "intake.triage" => intake::triage(sh, params).await,
        "intake.close" => intake::close(sh, params).await,
        "intake.reply" => intake::reply(sh, params).await,
        "intake.sync_github" => intake::sync_github(sh, params).await,
        "context.list" => crate::projects::context_list(&sh, params),
        "context.get" => crate::projects::context_get(&sh, params),
        "context.put" => crate::projects::context_put(sh, params).await,
        "cards.links" => crate::projects::cards_links(&sh, params).await,
        "card.split" => crate::projects::card_split(sh, params).await,
        "cards.meta" => crate::cardmeta::cards_meta(&sh, params).await,
        "card.set_owner" => crate::cardmeta::card_set_owner(sh, params).await,
        "card.set_pr" => crate::cardmeta::card_set_pr(sh, params).await,
        "card.pr_refresh" => crate::cardmeta::card_pr_refresh(sh, params).await,
        "automations.list" => crate::automations::list(&sh, params),
        "automations.save" => crate::automations::save_rule(sh, params).await,
        "automations.remove" => crate::automations::remove(sh, params).await,
        "automations.run" => crate::automations::run_now(sh, params).await,
        "mail.send" => crate::mail::send(sh, params).await,
        "mail.list" => crate::mail::list(&sh, params).await,
        "mail.stop" => crate::mail::stop(sh, params).await,
        "mail.archive" => crate::mail::archive(sh, params).await,
        "card.notes_send" => crate::gitwork::rpc_notes_send(sh, params).await,
        "git.status" => crate::gitwork::rpc_git_status(&sh, params).await,
        "git.draft" => crate::gitwork::rpc_git_draft(sh, params).await,
        "git.commit" => crate::gitwork::rpc_git_commit(sh, params).await,
        "git.push" => crate::gitwork::rpc_git_push(sh, params).await,
        "git.pr" => crate::gitwork::rpc_git_pr(sh, params).await,
        "ci.check" => crate::gitwork::rpc_ci_check(sh, params).await,
        "ci.status" => crate::gitwork::rpc_ci_status(&sh, params),
        "checkpoints.list" => crate::gitwork::rpc_checkpoints_list(&sh, params).await,
        "checkpoints.create" => crate::gitwork::rpc_checkpoints_create(&sh, params).await,
        "checkpoints.restore" => crate::gitwork::rpc_checkpoints_restore(&sh, params).await,
        "bestof.start" => crate::bestof::rpc_start(sh, params).await,
        "bestof.get" => crate::bestof::rpc_get(&sh, params).await,
        "bestof.pick" => crate::bestof::rpc_pick(sh, params).await,
        "bestof.cancel" => crate::bestof::rpc_cancel(sh, params).await,
        "card.ops" => crate::agentops::rpc_card_ops(sh, params).await,
        "autoapprove.get" => crate::agentops::rpc_auto_get(&sh),
        "autoapprove.set" => crate::agentops::rpc_auto_set(sh, params).await,
        "autoapprove.deny" => crate::agentops::rpc_auto_deny(sh, params).await,
        "profiles.list" => crate::agentops::rpc_profiles_list(&sh),
        "profiles.save" => crate::agentops::rpc_profiles_save(sh, params).await,
        "profiles.remove" => crate::agentops::rpc_profiles_remove(sh, params).await,
        "card.pause" => crate::agentops::rpc_pause(sh, params).await,
        "card.resume" => crate::agentops::rpc_resume(sh, params).await,
        "card.switch_agent" => crate::agentops::rpc_switch(sh, params).await,
        "scripts.get" => crate::agentops::rpc_scripts_get(&sh, params),
        "scripts.save" => crate::agentops::rpc_scripts_save(sh, params).await,
        "scripts.setup" => crate::agentops::rpc_setup_now(sh, params).await,
        "run.start" => crate::agentops::rpc_run_start(sh, params).await,
        "run.stop" => crate::agentops::rpc_run_stop(sh, params).await,
        "run.log" => crate::agentops::rpc_run_log(&sh, params),
        "worktrees.list" => crate::wtclean::rpc_list(sh).await,
        "worktrees.clean" => crate::wtclean::rpc_clean(sh, params).await,
        "worktrees.auto" => crate::wtclean::rpc_auto(sh, params).await,
        "files.list" => crate::files::rpc_list(sh, params).await,
        "files.read" => crate::files::rpc_read(sh, params).await,
        "attach.put" => crate::files::rpc_attach(sh, params).await,
        "memory.list" => crate::files::rpc_memory_list(sh).await,
        "memory.get" => crate::files::rpc_memory_get(sh, params).await,
        "memory.put" => crate::files::rpc_memory_put(sh, params).await,
        "card.raw" => crate::insight::rpc_card_raw(sh, params).await,
        "usage.get" => crate::insight::rpc_usage(sh, params).await,
        "issues.list" => crate::insight::rpc_issues_list(sh, params).await,
        "issues.start" => crate::insight::rpc_issues_start(sh, params).await,
        "connectors.presets" => Ok(json!({"presets": connectors::presets()})),
        "connectors.list" => {
            let list = connectors::load(&sh.root).map_err(internal)?;
            let rows: Vec<Value> = list
                .iter()
                .map(|c| {
                    let mut v = c.redacted();
                    v["status"] = connectors::status_of(&c.name);
                    v
                })
                .collect();
            Ok(
                json!({"connectors": rows, "path": connectors::config_path(&sh.root).display().to_string()}),
            )
        }
        "connectors.save" => {
            let name = require_str(params, "name")?;
            let project = require_str(params, "project")?;
            let preset = require_str(params, "preset")?;
            if !sh.root.join("work").join(&project).is_dir() {
                return Err(Error::invalid_params(format!("no project {project}")));
            }
            let fields = params["fields"].as_object().cloned().unwrap_or_default();
            let c = connectors::from_preset(&preset, &name, &project, &fields)
                .map_err(|e| Error::invalid_params(format!("{e:#}")))?;
            let mut list = connectors::load(&sh.root).map_err(internal)?;
            list.retain(|x| x.name != name);
            list.push(c);
            connectors::save(&sh.root, &list).map_err(internal)?;
            Ok(json!({"saved": name}))
        }
        "connectors.remove" => {
            let name = require_str(params, "name")?;
            let mut list = connectors::load(&sh.root).map_err(internal)?;
            list.retain(|x| x.name != name);
            connectors::save(&sh.root, &list).map_err(internal)?;
            Ok(json!({"removed": name}))
        }
        "connectors.test" => {
            let name = require_str(params, "name")?;
            let list = connectors::load(&sh.root).map_err(internal)?;
            let c = list
                .iter()
                .find(|c| c.name == name)
                .ok_or_else(|| Error::invalid_params(format!("no connector {name}")))?;
            let tools = connectors::test(c)
                .await
                .map_err(|e| Error::refused(format!("{e:#}"), "test_failed"))?;
            Ok(json!({"ok": true, "tools": tools}))
        }
        "connectors.sync" => {
            let only = params.get("name").and_then(|v| v.as_str());
            let list = connectors::load(&sh.root).map_err(internal)?;
            let mut out = vec![];
            for c in list
                .iter()
                .filter(|c| only.map(|n| n == c.name).unwrap_or(c.is_enabled()))
            {
                let r = intake::sync_connector(sh.clone(), c).await;
                connectors::record(&c.name, &r);
                out.push(match r {
                    Ok(n) => json!({"name": c.name, "added": n}),
                    Err(e) => json!({"name": c.name, "error": e.message}),
                });
            }
            Ok(json!({"results": out}))
        }
        other => Err(Error::new(
            rpc::error_codes::METHOD_NOT_FOUND,
            format!("no method {other}"),
        )),
    }
}

/// 켜진 커넥터를 주기마다 동기화한다(설정 파일은 매번 다시 읽는다).
fn spawn_connector_loop(sh: Arc<Shared>) {
    tokio::spawn(async move {
        let mut last: std::collections::HashMap<String, Instant> = Default::default();
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Ok(list) = crate::connectors::load(&sh.root) else {
                continue;
            };
            for c in list.iter().filter(|c| c.is_enabled()) {
                let due = last
                    .get(&c.name)
                    .map(|t| t.elapsed() >= Duration::from_secs(c.interval_sec.max(15)))
                    .unwrap_or(true);
                if !due {
                    continue;
                }
                last.insert(c.name.clone(), Instant::now());
                let r = crate::intake::sync_connector(sh.clone(), c).await;
                crate::connectors::record(&c.name, &r);
            }
        }
    });
}

/// `agents.list` — 지원 백엔드와 설치 여부.
fn agents_list(sh: &Shared) -> Result<Value, Error> {
    let bins = sh.agent_bins.lock().unwrap().clone();
    let rows: Vec<Value> = jc_driver::AgentKind::all()
        .iter()
        .map(|k| {
            let explicit = bins.get(k.as_str()).map(|s| s.as_str());
            jc_driver::any::probe(*k, explicit)
        })
        .collect();
    Ok(json!({"agents": rows, "default": "claude"}))
}

// ---------- 받은 편지함·동기화 ----------

pub(crate) fn blocking_err(e: impl std::fmt::Display) -> Error {
    Error::internal(e.to_string())
}

/// `events.get {seq}` → 일지 줄 원본(줄인 투영의 "전체 보기").
async fn events_get(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let seq = params["seq"]
        .as_u64()
        .ok_or_else(|| Error::invalid_params("params.seq required"))?;
    let root = sh.root.clone();
    tokio::task::spawn_blocking(move || crate::inbox::event_at(&root, seq))
        .await
        .map_err(blocking_err)?
        .map_err(blocking_err)?
        .map(|e| json!({"event": e}))
        .ok_or_else(|| Error::invalid_params(format!("no event {seq}")))
}

/// `inbox.list {project?}` → `{items[], head_seq}`.
async fn inbox_list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let root = sh.root.clone();
    let project = params["project"].as_str().map(String::from);
    let (items, head) =
        tokio::task::spawn_blocking(move || crate::inbox::list(&root, project.as_deref()))
            .await
            .map_err(blocking_err)?
            .map_err(blocking_err)?;
    Ok(json!({"items": items, "head_seq": head}))
}

/// 질문 이벤트를 읽는다(질문이 아니면 거절).
async fn question_at(sh: &Shared, params: &Value, key: &str) -> Result<Value, Error> {
    let seq = params[key]
        .as_u64()
        .ok_or_else(|| Error::invalid_params(format!("params.{key} required")))?;
    let root = sh.root.clone();
    let ev = tokio::task::spawn_blocking(move || crate::inbox::event_at(&root, seq))
        .await
        .map_err(blocking_err)?
        .map_err(blocking_err)?
        .ok_or_else(|| Error::invalid_params(format!("no event {seq}")))?;
    if !crate::inbox::is_question(ev["kind"].as_str().unwrap_or("")) {
        return Err(Error::invalid_params(format!(
            "event {seq} is {}, not a question (permissions use permission.resolve)",
            ev["kind"]
        )));
    }
    Ok(ev)
}

/// 인스턴스가 처음 떴을 때의 봇 이름(이미 내려간 인스턴스를 다시 부를 때 쓴다).
pub(crate) fn bot_of_instance(root: &std::path::Path, inst: &str) -> Option<String> {
    let c = index::open_index_ro(root).ok()?;
    c.query_row(
        "SELECT json_extract(line, '$.body.bot') FROM events \
         WHERE kind = 'instance.started' AND json_extract(line, '$.body.instance') = ?1 \
         ORDER BY seq DESC LIMIT 1",
        [inst],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// `inbox.answer {reply_to, text?, option?}`: 질문을 한 쪽(카드의 봇이나 프로젝트 오케스트레이터)에
/// 답을 보내고 `msg.human{reply_to}`를 남긴다. 그 봇이 내려가 있으면 다시 띄운다.
async fn inbox_answer(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    let q = question_at(&sh, params, "reply_to").await?;
    let reply_to = q["seq"].as_u64().unwrap_or(0);
    let text = params["text"]
        .as_str()
        .or_else(|| params["option"].as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::invalid_params("params.text or params.option required"))?
        .to_string();
    // 완료 후 검토 질문이면 받기·돌려보내기로 처리한다. 깃발이 꺼져 있으면 여느 질문과 같다.
    if sh.features.on(jc_core::features::ids::REVIEW_RETURN) && crate::projects::is_review(&q) {
        return crate::projects::answer_review(sh, &q, &text).await;
    }
    let topic = q["topic"].as_str().unwrap_or("").to_string();
    let seg: Vec<&str> = topic.split('/').collect();
    let (project, card) = match seg.as_slice() {
        ["project", p, "card", c, ..] => (p.to_string(), Some(format!("work/{p}/{c}"))),
        ["project", p, ..] => (p.to_string(), None),
        _ => return Err(Error::refused("question has no project", "no_target")),
    };
    let speaker = q["body"]["actor"]["instance"]
        .as_str()
        .or_else(|| q["body"]["instance"].as_str())
        .map(String::from);
    let live = sh.instances.list().await;
    let found = match &card {
        Some(c) => live
            .iter()
            .find(|i| Some(&i.id) == speaker.as_ref())
            .or_else(|| live.iter().find(|i| i.card.as_ref() == Some(c)))
            .map(|i| i.id.clone()),
        None => live
            .iter()
            .find(|i| i.role == "orchestrator" && i.project == project)
            .map(|i| i.id.clone()),
    };
    let (inst, started) = match found {
        Some(i) => (i, false),
        None => {
            let p = match &card {
                Some(c) => {
                    let root = sh.root.clone();
                    let sp = speaker.clone();
                    let bot = tokio::task::spawn_blocking(move || {
                        sp.and_then(|s| bot_of_instance(&root, &s))
                    })
                    .await
                    .ok()
                    .flatten()
                    .filter(|b| b != "orchestrator")
                    .unwrap_or_else(|| "worker".to_string());
                    json!({"role": "worker", "project": project, "card": c, "bot": bot})
                }
                None => json!({"role": "orchestrator", "project": project, "bot": "orchestrator"}),
            };
            let v = instance_start(sh.clone(), &p).await?;
            let id = v["instance"]["id"]
                .as_str()
                .ok_or_else(|| Error::internal("instance.start gave no id"))?
                .to_string();
            (id, true)
        }
    };
    sh.instances
        .send(&inst, &text)
        .await
        .map_err(|e| Error::refused(e.to_string(), "instance"))?;
    let seqs = sh
        .append(vec![NewEvent::new(
            topic,
            "msg.human",
            json!({"instance": inst, "text": text, "from": "human", "reply_to": reply_to}),
        )])
        .await?;
    Ok(json!({"reply_to": reply_to, "instance": inst, "started": started, "seq": seqs.last()}))
}

/// `inbox.dismiss {seq}`: 답하지 않고 질문을 닫는다(`msg.dismissed{reply_to}`).
async fn inbox_dismiss(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let q = question_at(sh, params, "seq").await?;
    let seq = q["seq"].as_u64().unwrap_or(0);
    let topic = q["topic"].as_str().unwrap_or("").to_string();
    let seqs = sh
        .append(vec![NewEvent::new(
            topic,
            "msg.dismissed",
            json!({"reply_to": seq}),
        )])
        .await?;
    Ok(json!({"reply_to": seq, "seq": seqs.last()}))
}

/// `sync.state` → 휴대폰이 첫 화면을 그릴 만큼의 압축된 상태와 그 head.
async fn sync_state(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    // head를 먼저 읽는다(그 뒤 이벤트는 구독이 다시 준다).
    let head = *sh.head.borrow();
    let project = params["project"].as_str().map(String::from);
    let instances: Vec<Value> = sh
        .instances
        .list()
        .await
        .into_iter()
        .filter(|i| project.as_ref().map(|p| &i.project == p).unwrap_or(true))
        .map(|i| {
            let last = i
                .last_report
                .as_deref()
                .map(|r| r.chars().take(200).collect::<String>());
            json!({"id": i.id, "role": i.role, "project": i.project, "card": i.card,
                   "bot": i.bot, "agent": i.agent, "state": i.state, "turns": i.turns,
                   "last_report": last})
        })
        .collect();
    let sh2 = sh.clone();
    let p2 = params.clone();
    let (projects, cards, inbox, intake_new) = tokio::task::spawn_blocking(
        move || -> Result<(Value, Vec<Value>, Vec<Value>, usize), Error> {
            let projects = projects_list(&sh2)?;
            let cards = cards_list(&sh2, &p2)?;
            let cards: Vec<Value> = cards["cards"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|mut c| {
                    let last = c["last"].take();
                    let preview = (!last.is_null()).then(|| {
                        let b = &last["body"];
                        let text = b["text"]
                            .as_str()
                            .or_else(|| b["question"].as_str())
                            .or_else(|| b["summary"].as_str())
                            .or_else(|| b["message"].as_str())
                            .unwrap_or("");
                        json!({"seq": last["seq"], "kind": last["kind"],
                               "text": text.chars().take(200).collect::<String>()})
                    });
                    if let Some(o) = c.as_object_mut() {
                        o.remove("last");
                        o.insert("last_preview".into(), preview.unwrap_or(Value::Null));
                    }
                    c
                })
                .collect();
            let (inbox, _) =
                crate::inbox::list(&sh2.root, p2["project"].as_str()).map_err(blocking_err)?;
            let intake =
                crate::intake::list(&sh2, &json!({"project": p2["project"], "state": "new"}))?;
            let n = intake["items"].as_array().map(|a| a.len()).unwrap_or(0);
            Ok((projects, cards, inbox, n))
        },
    )
    .await
    .map_err(blocking_err)??;
    let ident = crate::hello::workspace_identity(&sh.root);
    let attention = inbox.len();
    Ok(json!({
        "workspace_id": ident.0,
        "epoch": ident.1,
        "head_seq": head,
        "projects": projects["projects"],
        "cards": cards,
        "instances": instances,
        "inbox": inbox,
        "intake": {"new": intake_new},
        "attention_count": attention,
    }))
}

/// `sync.changes {since_seq, topics?, kinds?, profile?, limit≤500}` →
/// `{events[], next_seq, more, head_seq, resync_required?}`. 클라이언트가 당겨 받는 따라잡기.
async fn sync_changes(sh: &Shared, params: &Value) -> Result<Value, Error> {
    const RESYNC_AFTER: i64 = 5000;
    let since = params["since_seq"]
        .as_u64()
        .ok_or_else(|| Error::invalid_params("params.since_seq required"))?;
    let limit = params["limit"].as_u64().unwrap_or(200).clamp(1, 500);
    let (cond, args) = event_filter(params, 3)?;
    let slim = params["slim"].as_bool().unwrap_or(false);
    let root = sh.root.clone();
    tokio::task::spawn_blocking(move || -> Result<Value, Error> {
        let conn = index::open_index_ro(&root).map_err(blocking_err)?;
        let head = crate::inbox::indexed_head(&conn);
        if since > head {
            return Err(Error::invalid_params(format!(
                "since_seq {since} > head {head}"
            )));
        }
        let mut p: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(since as i64), Box::new(head as i64)];
        for a in &args {
            p.push(Box::new(a.clone()));
        }
        let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let pending: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE seq > ?1 AND seq <= ?2 \
                     AND ({cond}) LIMIT {})",
                    RESYNC_AFTER + 1
                ),
                pr.as_slice(),
                |r| r.get(0),
            )
            .map_err(blocking_err)?;
        if pending > RESYNC_AFTER {
            return Ok(json!({"events": [], "next_seq": head, "more": false,
                             "head_seq": head, "resync_required": true}));
        }
        let mut st = conn
            .prepare(&format!(
                "SELECT seq, line FROM events WHERE seq > ?1 AND seq <= ?2 AND ({cond}) \
                 ORDER BY seq LIMIT {limit}"
            ))
            .map_err(blocking_err)?;
        let rows: Vec<(u64, Value)> = st
            .query_map(pr.as_slice(), |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
            })
            .map_err(blocking_err)?
            .filter_map(|r| r.ok())
            .filter_map(|(s, l)| serde_json::from_str::<Value>(&l).ok().map(|v| (s, v)))
            .map(|(s, mut v)| {
                if slim {
                    crate::slim::slim_event(&mut v);
                }
                (s, v)
            })
            .collect();
        let more = rows.len() as u64 == limit;
        let next = if more {
            rows.last().map(|r| r.0).unwrap_or(head)
        } else {
            head
        };
        let events: Vec<Value> = rows.into_iter().map(|r| r.1).collect();
        Ok(json!({"events": events, "next_seq": next, "more": more, "head_seq": head}))
    })
    .await
    .map_err(blocking_err)?
}

// ---------- 짝짓기·기기 ----------

fn state_db(sh: &Shared) -> Result<&Arc<crate::state::StateDb>, Error> {
    sh.state
        .as_ref()
        .ok_or_else(|| Error::refused("state.sqlite is not available", "no_state"))
}

/// `pairing.create {label?, scopes?, ttl_s=300, host?}` → `{code, display, uri, expires_ms}`.
async fn pairing_create(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let db = state_db(sh)?;
    let label = params["label"]
        .as_str()
        .unwrap_or("phone")
        .trim()
        .to_string();
    let asked: Vec<String> = params["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let scopes = crate::auth::device_scopes(&asked);
    let ttl = params["ttl_s"].as_u64().unwrap_or(300).clamp(30, 3600);
    let code = crate::auth::new_code();
    let expires = jc_core::event::now_ms() + ttl * 1000;
    db.pairing_put(&crate::auth::hash(&code), &label, &scopes, expires)
        .map_err(blocking_err)?;
    let addr = *sh.tcp_addr.lock().unwrap_or_else(|e| e.into_inner());
    let host = params["host"]
        .as_str()
        .map(String::from)
        .or_else(|| addr.and_then(reachable_host));
    let (ws_id, _) = crate::hello::workspace_identity(&sh.root);
    let uri = crate::auth::pair_uri(host.as_deref(), addr.map(|a| a.port()), &ws_id, &code);
    let _ = sh
        .append(vec![NewEvent::new(
            "global",
            "pairing.created",
            json!({"label": label, "scopes": scopes, "expires_ms": expires}),
        )])
        .await;
    Ok(json!({
        "code": code,
        "display": crate::auth::display_code(&code),
        "uri": uri,
        "scopes": scopes,
        "expires_ms": expires,
        "listening": addr.map(|a| a.to_string()),
    }))
}

/// 짝짓기 주소에 적을 이 기계의 주소. 모든 주소(`0.0.0.0`·`::`)로 열었으면 휴대폰이 닿을
/// 주소를 고른다: tailnet 주소(100.64.0.0/10)가 있으면 그것, 없으면 기본 경로의 LAN 주소.
/// UDP `connect`는 패킷을 보내지 않고 경로만 고른다.
fn reachable_host(addr: std::net::SocketAddr) -> Option<String> {
    if !addr.ip().is_unspecified() {
        return Some(addr.ip().to_string());
    }
    let local_via = |target: &str| -> Option<std::net::IpAddr> {
        let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        sock.connect(target).ok()?;
        let ip = sock.local_addr().ok()?.ip();
        (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
    };
    if let Some(ip) = local_via("100.100.100.100:53").filter(is_tailnet) {
        return Some(ip.to_string());
    }
    local_via("192.0.2.1:9").map(|ip| ip.to_string())
}

/// Tailscale이 기기에 주는 CGNAT 범위(100.64.0.0/10)인가.
fn is_tailnet(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        }
        std::net::IpAddr::V6(_) => false,
    }
}

/// `pairing.exchange {code, device{name, platform, app_version}}` → `{device_id, token, scopes}`.
/// 짝짓기 전 연결에서 부른다. 서버 전체에 속도 제한이 있다.
async fn pairing_exchange(sh: &Shared, params: &Value, peer: &str) -> Result<Value, Error> {
    if !sh.pair_limit.allow() {
        return Err(Error::refused(
            "too many pairing attempts, wait a minute",
            "rate_limited",
        ));
    }
    let db = state_db(sh)?;
    let code = crate::auth::normalize_code(params["code"].as_str().unwrap_or(""));
    if code.len() != crate::auth::CODE_LEN {
        return Err(Error::refused("invalid or expired code", "bad_code"));
    }
    let dev = &params["device"];
    // tailnet에서 온 짝짓기면 그 노드에 토큰을 묶는다.
    let node = match peer.parse::<std::net::SocketAddr>() {
        Ok(addr) => sh.tailnet.whois(addr).await.unwrap_or_default(),
        Err(_) => Default::default(),
    };
    let token = crate::auth::new_token();
    let id = crate::auth::new_device_id();
    let name: String = dev["name"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(64)
        .collect();
    let platform: String = dev["platform"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(32)
        .collect();
    let app_version: String = dev["app_version"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(32)
        .collect();
    let r = db
        .pairing_exchange(
            &crate::auth::hash(&code),
            jc_core::event::now_ms(),
            crate::state::NewDevice {
                id: &id,
                name: &name,
                platform: &platform,
                app_version: &app_version,
                token_hash: &crate::auth::hash(&token),
                peer,
                node_id: &node.id,
                node_name: &node.name,
            },
        )
        .map_err(blocking_err)?;
    match r {
        crate::state::Exchange::Invalid => {
            Err(Error::refused("invalid or expired code", "bad_code"))
        }
        crate::state::Exchange::Paired(scopes) => {
            let _ = sh
                .append(vec![NewEvent::new(
                    "global",
                    "device.paired",
                    json!({"device": id, "name": name, "platform": platform, "scopes": scopes, "node": node.name}),
                )
                .with_actor(format!("human:{id}"))])
                .await;
            Ok(json!({"device_id": id, "token": token, "scopes": scopes, "node": node.name}))
        }
    }
}

fn devices_list(sh: &Shared) -> Result<Value, Error> {
    let db = state_db(sh)?;
    Ok(json!({"devices": db.devices_list().map_err(blocking_err)?}))
}

fn devices_rename(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let db = state_db(sh)?;
    let id = require_str(params, "id")?;
    let name = require_str(params, "name")?;
    if !db.device_rename(&id, name.trim()).map_err(blocking_err)? {
        return Err(Error::invalid_params(format!("no device {id}")));
    }
    Ok(json!({"id": id, "name": name.trim()}))
}

/// `devices.revoke {id}`: 토큰을 못 쓰게 하고 그 기기의 살아 있는 연결을 4401로 닫는다.
async fn devices_revoke(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let db = state_db(sh)?;
    let id = require_str(params, "id")?;
    if !db
        .device_revoke(&id, jc_core::event::now_ms())
        .map_err(blocking_err)?
    {
        return Err(Error::invalid_params(format!("no active device {id}")));
    }
    let _ = sh.revoked.send(id.clone());
    sh.previews.rotate_secrets();
    let _ = sh
        .append(vec![NewEvent::new(
            "global",
            "device.revoked",
            json!({"device": id}),
        )])
        .await;
    Ok(json!({"id": id, "revoked": true}))
}

// --- 개발 서버 미리보기 ---

/// 카드 경로(`work/<p>/<c>`)에서 프로젝트 이름.
fn project_of_card(card: &str) -> Option<&str> {
    let mut it = card.split('/');
    (it.next() == Some("work")).then(|| it.next()).flatten()
}

fn preview_topic(card: &str) -> String {
    if card.is_empty() {
        "global".to_string()
    } else {
        jc_proto::topic::card_topic(card)
    }
}

/// `preview.list {project?, card?}` → `{previews:[...], host, base}`.
fn preview_list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let project = params["project"].as_str().unwrap_or("");
    let card = params["card"].as_str().unwrap_or("");
    let list: Vec<_> = sh
        .previews
        .list()
        .into_iter()
        .filter(|p| project.is_empty() || p.project == project)
        .filter(|p| card.is_empty() || p.card == card)
        .collect();
    Ok(json!({"previews": list}))
}

/// `preview.register {name, port, card?, project?}` → 미리보기 정보.
/// 같은 이름을 다시 등록하면 대상 포트만 바뀌고 바깥 포트는 그대로다.
async fn preview_register(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let name = require_str(params, "name")?;
    let port = params["port"]
        .as_u64()
        .filter(|p| (1..=65535).contains(p))
        .ok_or_else(|| Error::invalid_params("params.port must be 1-65535"))? as u16;
    let card = params["card"].as_str().unwrap_or("").to_string();
    let project = params["project"]
        .as_str()
        .map(String::from)
        .or_else(|| project_of_card(&card).map(String::from))
        .unwrap_or_default();
    let actor = access::current_actor().unwrap_or_default();
    let info = sh
        .previews
        .register(&name, port, &project, &card, &actor)
        .await
        .map_err(|e| Error::invalid_params(e.to_string()))?;
    let _ = sh
        .append(vec![NewEvent::new(
            preview_topic(&info.card),
            "preview.registered",
            json!({"name": info.name, "port": info.target_port, "listen_port": info.listen_port,
                   "project": info.project, "card": info.card}),
        )])
        .await;
    Ok(serde_json::to_value(info).unwrap_or(Value::Null))
}

/// `preview.remove {name}`.
async fn preview_remove(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let name = require_str(params, "name")?;
    let Some(info) = sh.previews.remove(&name) else {
        return Err(Error::invalid_params(format!("no preview {name}")));
    };
    let _ = sh
        .append(vec![NewEvent::new(
            preview_topic(&info.card),
            "preview.removed",
            json!({"name": info.name, "project": info.project, "card": info.card}),
        )])
        .await;
    Ok(json!({"name": name, "removed": true}))
}

/// `preview.open {name}` → `{port, target, url, expires_in_s}`. 주소의 입장권은 한 번만 쓴다.
/// 클라이언트는 자기가 붙은 호스트에 `port`와 `target`을 붙여 시스템 브라우저로 연다.
fn preview_open(sh: &Shared, params: &Value) -> Result<Value, Error> {
    let name = require_str(params, "name")?;
    let opened = sh
        .previews
        .open(&name)
        .ok_or_else(|| Error::invalid_params(format!("no preview {name}")))?;
    Ok(serde_json::to_value(opened).unwrap_or(Value::Null))
}

#[cfg(test)]
mod pair_host_tests {
    use super::{is_tailnet, reachable_host};

    #[test]
    fn a_specific_address_is_kept() {
        let a: std::net::SocketAddr = "100.101.102.103:7810".parse().unwrap();
        assert_eq!(reachable_host(a).as_deref(), Some("100.101.102.103"));
    }

    #[test]
    fn any_address_never_shows_up_in_the_uri() {
        let a: std::net::SocketAddr = "0.0.0.0:7810".parse().unwrap();
        if let Some(h) = reachable_host(a) {
            assert_ne!(h, "0.0.0.0");
            assert!(!h.starts_with("127."));
        }
    }

    #[test]
    fn tailnet_range() {
        for (ip, want) in [
            ("100.64.0.1", true),
            ("100.127.255.254", true),
            ("100.128.0.1", false),
            ("100.63.0.1", false),
            ("192.168.0.2", false),
        ] {
            assert_eq!(is_tailnet(&ip.parse().unwrap()), want, "{ip}");
        }
    }
}
