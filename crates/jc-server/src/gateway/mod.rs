//! 원격 접속 게이트웨이(기준 C4): 사용자마다, 컴퓨터마다 하나.
//!
//! 휴대폰 브라우저가 이 컴퓨터의 모든 워크스페이스를 본다. 게이트웨이는 기기를 확인한 뒤
//! 각 워크스페이스 서버에 유닉스 소켓으로 붙어 정해 둔 RPC만 대신 부른다(`api::ALLOWED_RPC`).
//! 서버는 게이트웨이를 사람으로 본다(게이트웨이는 서버의 자손이 아니다).
//!
//! 지키는 것
//! - 기기 비밀과 연결 코드는 소금 친 해시로만 저장한다(`store`). 코드는 한 번 쓰면 지운다.
//! - 세션 쿠키는 짧고(12시간) HttpOnly·SameSite=Strict다. 요청마다 CSRF 머리를 본다.
//! - 틀린 시도는 주소마다·모두 합쳐 횟수를 제한한다(`auth::Limiter`).
//! - 이 컴퓨터 안에서 온 연결은 상대 프로세스를 찾는다. 게이트웨이나 워크스페이스 서버의 자손
//!   (에이전트)이면 거절한다.
//! - 기본은 `127.0.0.1`에서만 받는다. 휴대폰은 Tailscale Serve나 ssh 터널로 붙는다.

pub mod api;
pub mod auth;
pub mod create;
pub mod http;
pub mod store;

use anyhow::{Context, Result};
use auth::{Limiter, SecLog, Sessions};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
pub use store::{Config, Paths};

/// 워크스페이스 서버를 어떻게 띄우나.
#[derive(Clone)]
pub enum Launch {
    /// `<jadecode> server --root <ws>`를 자식 프로세스로 띄운다.
    Process(PathBuf),
    /// 시험용: 이 프로세스 안에서 띄운다.
    InProcess(crate::ServerConfig),
    /// 띄우지 않는다.
    Off,
}

/// 게이트웨이 설정.
pub struct Options {
    pub paths: Paths,
    pub launch: Launch,
    /// 설치된 워크스페이스 서비스도 목록에 넣는다(시험은 끈다).
    pub discover_services: bool,
    /// 설정의 주소 대신 여기에 붙는다(시험은 `127.0.0.1:0`).
    pub addr: Option<String>,
}

/// 게이트웨이가 띄운 서버.
enum Hosted {
    Child(tokio::process::Child),
    Task(
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ),
}

pub struct Gateway {
    pub paths: Paths,
    launch: Launch,
    discover_services: bool,
    pub(crate) sessions: Sessions,
    pub(crate) limiter: Limiter,
    pub(crate) seclog: SecLog,
    hosted: Mutex<HashMap<PathBuf, Hosted>>,
    pub(crate) page: api::Page,
}

impl Gateway {
    pub fn config(&self) -> Config {
        Config::load(&self.paths).unwrap_or_default()
    }

    /// 이 컴퓨터의 워크스페이스(목록 + 설치된 서비스 + 게이트웨이가 띄운 것). 정규화한 경로, 겹침 없음.
    pub fn workspaces(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = store::Registry::load(&self.paths)
            .unwrap_or_default()
            .workspaces
            .into_iter()
            .map(|k| PathBuf::from(k.path))
            .collect();
        if self.discover_services {
            v.extend(service_workspaces());
        }
        v.extend(self.hosted.lock().unwrap().keys().cloned());
        let mut out: Vec<PathBuf> = vec![];
        for p in v {
            let Ok(c) = std::fs::canonicalize(&p) else {
                continue;
            };
            if c.join("jadecode.toml").is_file() && !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    /// id로 워크스페이스를 찾는다.
    pub fn find(&self, id: &str) -> Option<PathBuf> {
        self.workspaces()
            .into_iter()
            .find(|p| store::workspace_id(p) == id)
    }

    /// 알려진 워크스페이스 서버들의 pid(`server.json`).
    fn server_pids(&self) -> Vec<u32> {
        self.workspaces()
            .iter()
            .filter_map(|w| crate_server_json(w))
            .filter_map(|v| v["pid"].as_u64().map(|p| p as u32))
            .collect()
    }

    /// 이 컴퓨터 안의 상대가 에이전트인가: 게이트웨이나 워크스페이스 서버의 자손(또는 서버 자체).
    /// 상대 프로세스를 찾지 못하면(다른 사용자의 프록시 등) 거절하지 않는다. 기기 확인은 그대로 받는다.
    pub fn is_agent_peer(&self, local: SocketAddr, peer: SocketAddr) -> bool {
        if !peer.ip().is_loopback() {
            return false;
        }
        let me = std::process::id();
        let pids = crate::caller::tcp_peer_pids(local, peer);
        if pids.iter().all(|p| *p == me) {
            return false;
        }
        let servers = self.server_pids();
        pids.iter().filter(|p| **p != me).any(|&p| {
            servers.contains(&p)
                || crate::caller::is_descendant(p, me, crate::caller::parent_pid) != Some(false)
                || servers.iter().any(|&s| {
                    crate::caller::is_descendant(p, s, crate::caller::parent_pid) != Some(false)
                })
        })
    }

    /// 워크스페이스 서버를 띄운다(이미 떠 있으면 그대로). 뜰 때까지 기다린다.
    pub async fn start_server(&self, root: &Path) -> Result<()> {
        if endpoint_of(root).is_some_and(|ep| jc_rpc::probe_alive(&ep)) {
            return Ok(());
        }
        if self.config().workspace_services {
            if let Launch::Process(exe) = &self.launch {
                let spec = crate::service::Spec::from_env(root, exe)?;
                let mut runner = crate::service::runner_from_env();
                crate::service::install(&spec, runner.as_mut())?;
                return wait_up(root).await;
            }
        }
        self.spawn_server(root)?;
        wait_up(root).await
    }

    /// 서버를 띄우기만 한다(앞서 띄운 것이 아직 돌면 그대로 둔다).
    fn spawn_server(&self, root: &Path) -> Result<()> {
        {
            let mut hosted = self.hosted.lock().unwrap();
            // 앞서 띄운 것이 아직 돌면 뜨기를 기다리기만 한다. 끝났으면 치운다.
            if let Some(Hosted::Child(c)) = hosted.get_mut(root) {
                if c.try_wait().ok().flatten().is_none() {
                    return Ok(());
                }
            }
            hosted.remove(root);
            match &self.launch {
                Launch::Off => anyhow::bail!("이 게이트웨이는 서버를 띄우지 않는다"),
                Launch::Process(exe) => {
                    let log = root.join(crate::service::LOG_FILE);
                    if let Some(d) = log.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    let out = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log)?;
                    let child = tokio::process::Command::new(exe)
                        .arg("server")
                        .arg("--root")
                        .arg(root)
                        .current_dir(root)
                        .env_remove(crate::service::SERVICE_ENV)
                        .stdin(std::process::Stdio::null())
                        .stdout(out.try_clone()?)
                        .stderr(out)
                        // 터미널의 Ctrl-C가 바로 가지 않게 따로 묶는다. 끝낼 때는 게이트웨이가 알린다.
                        .process_group(0)
                        .spawn()
                        .with_context(|| format!("서버를 띄울 수 없다: {}", exe.display()))?;
                    hosted.insert(root.to_path_buf(), Hosted::Child(child));
                }
                Launch::InProcess(cfg) => {
                    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                    let sock = jc_core::workspace::default_socket(root);
                    let r = root.to_path_buf();
                    let cfg = cfg.clone();
                    let h = tokio::spawn(async move {
                        let stop = async {
                            let _ = rx.await;
                        };
                        if let Err(e) = crate::serve_until(
                            r,
                            crate::server::Bind::Unix(sock),
                            cfg,
                            |_| {},
                            stop,
                        )
                        .await
                        {
                            eprintln!("[remote] 서버 끝남: {e:#}");
                        }
                    });
                    hosted.insert(root.to_path_buf(), Hosted::Task(tx, h));
                }
            }
        }
        Ok(())
    }

    /// 게이트웨이가 띄운 서버를 모두 끝낸다(SIGTERM 뒤 기다린다).
    pub async fn stop_hosted(&self) {
        let all: Vec<(PathBuf, Hosted)> = self.hosted.lock().unwrap().drain().collect();
        for (_, h) in all {
            match h {
                Hosted::Child(mut c) => {
                    if let Some(pid) = c.id() {
                        unsafe {
                            libc::kill(pid as i32, libc::SIGTERM);
                        }
                    }
                    if tokio::time::timeout(Duration::from_secs(25), c.wait())
                        .await
                        .is_err()
                    {
                        let _ = c.kill().await;
                    }
                }
                Hosted::Task(tx, h) => {
                    let _ = tx.send(());
                    let _ = tokio::time::timeout(Duration::from_secs(25), h).await;
                }
            }
        }
    }
}

/// `server.json` 내용.
fn crate_server_json(root: &Path) -> Option<serde_json::Value> {
    let t = std::fs::read_to_string(root.join(jc_rpc::SERVER_JSON)).ok()?;
    serde_json::from_str(&t).ok()
}

/// 워크스페이스 서버의 유닉스 소켓. TCP로만 떠 있으면 `None`(게이트웨이는 소켓으로만 붙는다).
pub fn endpoint_of(root: &Path) -> Option<jc_rpc::Endpoint> {
    match crate_server_json(root) {
        Some(v) => match jc_rpc::Endpoint::from_server_info(&v)? {
            ep @ jc_rpc::Endpoint::Unix(_) => Some(ep),
            jc_rpc::Endpoint::Tcp { .. } => None,
        },
        None => Some(jc_rpc::Endpoint::Unix(jc_core::workspace::default_socket(
            root,
        ))),
    }
}

async fn wait_up(root: &Path) -> Result<()> {
    for _ in 0..100 {
        if endpoint_of(root).is_some_and(|ep| jc_rpc::probe_alive(&ep)) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("서버가 10초 안에 뜨지 않았다: {}", root.display())
}

/// 설치된 워크스페이스 서비스의 워크스페이스들(게이트웨이 서비스는 뺀다).
pub fn service_workspaces() -> Vec<PathBuf> {
    let Ok(spec) = crate::service::Spec::from_env(Path::new("/"), Path::new("/")) else {
        return vec![];
    };
    crate::service::list(spec.platform, &spec.unit_dir)
        .into_iter()
        .filter(|l| l.id != crate::service::GATEWAY_ID && l.root_exists())
        .filter_map(|l| l.root)
        .collect()
}

/// 게이트웨이를 띄운다. `on_ready`는 받을 주소가 정해지면 부른다. `shutdown`이 끝나면 정리하고 돌아온다.
pub async fn serve(
    opts: Options,
    on_ready: impl FnOnce(SocketAddr),
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<()> {
    let cfg = Config::load(&opts.paths)?;
    let addr = opts.addr.clone().unwrap_or_else(|| cfg.addr.clone());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    let local = listener.local_addr()?;
    if !store::is_loopback_addr(&local.to_string()) {
        eprintln!(
            "[remote] 경고: {local}에서 받는다. 같은 망의 누구나 이 페이지에 닿는다(암호화 없음). \
             Tailscale Serve나 ssh 터널을 권한다"
        );
    }
    let gw = Arc::new(Gateway {
        paths: opts.paths.clone(),
        launch: opts.launch,
        discover_services: opts.discover_services,
        sessions: Sessions::default(),
        limiter: Limiter::default(),
        seclog: SecLog::default(),
        hosted: Mutex::new(HashMap::new()),
        page: api::Page::new(),
    });
    let state = serde_json::json!({
        "pid": std::process::id(),
        "addr": local.to_string(),
        "started": jc_core::event::now_ms(),
    });
    opts.paths.ensure()?;
    store::write_private(&opts.paths.state(), &state.to_string())?;
    eprintln!(
        "[remote] jadecode remote listening on {local} pid={}",
        std::process::id()
    );
    on_ready(local);
    let accept = {
        let gw = gw.clone();
        async move {
            loop {
                let (sock, peer) = match listener.accept().await {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("[remote] accept: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let gw = gw.clone();
                tokio::spawn(async move {
                    let local = sock.local_addr().unwrap_or(local);
                    api::handle_conn(gw, sock, local, peer).await;
                });
            }
        }
    };
    tokio::select! {
        _ = accept => {}
        _ = shutdown => {}
    }
    eprintln!("[remote] 끝낸다");
    gw.stop_hosted().await;
    let ours = std::fs::read_to_string(opts.paths.state())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["pid"].as_u64() == Some(std::process::id() as u64));
    if ours {
        let _ = std::fs::remove_file(opts.paths.state());
    }
    Ok(())
}

/// 연결 QR 모듈(참이 검은 칸). 앱과 CLI가 그린다.
pub fn qr_modules(text: &str) -> Option<Vec<Vec<bool>>> {
    let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = q.size();
    Some(
        (0..n)
            .map(|y| (0..n).map(|x| q.get_module(x, y)).collect())
            .collect(),
    )
}

/// 터미널용 QR(반 칸 문자로 두 줄을 한 줄에). 둘레에 흰 여백을 둔다.
pub fn qr_text(text: &str) -> Option<String> {
    let m = qr_modules(text)?;
    let n = m.len() as i32;
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < n && y < n && m[y as usize][x as usize];
    let mut o = String::new();
    let mut y = -2;
    while y < n + 2 {
        for x in -2..n + 2 {
            // 어두운 바탕 터미널에서도 읽히게 검은 칸을 빈칸으로, 흰 칸을 채운다.
            let top = !at(x, y);
            let bottom = !at(x, y + 1);
            o.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        o.push('\n');
        y += 2;
    }
    Some(o)
}

/// 연결 주소(QR에 넣는다). 코드는 `#` 뒤라 서버 기록에 남지 않는다.
pub fn pair_url(cfg: &Config, code: &str) -> String {
    format!("{}/#pair={code}", cfg.base_url())
}

/// 지금 떠 있는 게이트웨이(`remote-state.json`의 pid가 살아 있으면).
pub fn running(paths: &Paths) -> Option<serde_json::Value> {
    let t = std::fs::read_to_string(paths.state()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    let pid = v["pid"].as_u64()? as i32;
    (unsafe { libc::kill(pid, 0) } == 0).then_some(v)
}

/// 지금 프로세스가 에이전트 안에서 돌고 있는가: 조상 중에 워크스페이스 서버·게이트웨이·앱이 있다.
/// `jadecode remote pair` 같은 관리 명령은 이때 거절한다(에이전트가 기기를 더하지 못하게).
pub fn inside_agent(paths: &Paths) -> Option<String> {
    let me = std::process::id();
    let anc = crate::caller::ancestors(me, crate::caller::parent_pid);
    let mut servers: Vec<u32> = store::Registry::load(paths)
        .unwrap_or_default()
        .workspaces
        .iter()
        .filter_map(|k| crate_server_json(Path::new(&k.path)))
        .filter_map(|v| v["pid"].as_u64().map(|p| p as u32))
        .collect();
    servers.extend(
        service_workspaces()
            .iter()
            .filter_map(|w| crate_server_json(w))
            .filter_map(|v| v["pid"].as_u64().map(|p| p as u32)),
    );
    if let Some(v) = running(paths) {
        servers.extend(v["pid"].as_u64().map(|p| p as u32));
    }
    // 첫째는 자기 자신이다.
    for p in anc.iter().skip(1) {
        if servers.contains(p) {
            return Some(format!("워크스페이스 서버(pid {p}) 아래에서 돌고 있다"));
        }
        let cmd = cmdline(*p);
        let exe = cmd
            .first()
            .and_then(|a| Path::new(a).file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let sub = cmd.get(1).map(String::as_str).unwrap_or("");
        if (exe == "jadecode" && (sub == "server" || sub == "remote"))
            || exe.starts_with("jadecode-client")
            || exe == "jadecode-mcp"
        {
            return Some(format!("{exe} {sub}(pid {p}) 아래에서 돌고 있다"));
        }
    }
    None
}

/// 프로세스의 명령 줄(읽지 못하면 빈 목록).
fn cmdline(pid: u32) -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|b| {
                b.split(|c| *c == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// 원격 접속을 켠다: 설정에 적고, `service`면 게이트웨이를 상주 서비스로 설치해 띄운다.
pub fn enable(
    paths: &Paths,
    exe: &Path,
    service: bool,
    runner: &mut dyn crate::service::Runner,
) -> Result<Option<crate::service::Installed>> {
    let mut cfg = Config::load(paths)?;
    cfg.enabled = true;
    cfg.save(paths)?;
    if !service {
        return Ok(None);
    }
    let spec = crate::service::Spec::gateway(&paths.dir, exe)?;
    Ok(Some(crate::service::install(&spec, runner)?))
}

/// 원격 접속을 끈다: 설정에 적고 게이트웨이 서비스를 내린다(있었으면 true).
pub fn disable(paths: &Paths, runner: &mut dyn crate::service::Runner) -> Result<bool> {
    let mut cfg = Config::load(paths)?;
    cfg.enabled = false;
    cfg.save(paths)?;
    // 내리기에는 실행 파일 경로가 필요 없다.
    let spec = crate::service::Spec::gateway(&paths.dir, Path::new("/"))?;
    crate::service::uninstall(&spec, runner)
}

/// 게이트웨이 서비스 상태.
pub fn service_status(
    paths: &Paths,
    runner: &mut dyn crate::service::Runner,
) -> Option<crate::service::Status> {
    let spec = crate::service::Spec::gateway(&paths.dir, Path::new("/")).ok()?;
    Some(crate::service::status(&spec, runner))
}
