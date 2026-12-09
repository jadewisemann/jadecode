//! 백엔드 고르기: 떠 있는 서버가 있으면 붙고, 없으면 **앱 안에서 로컬 백엔드를 띄운다**.
//!
//! 사용자가 앱을 열기 전에 터미널에서 `jadecode server`를 따로 띄울 필요가 없게 하는 것이
//! 목적이다. 구조는 그대로 백엔드(`jc-server`) + 프론트엔드(GPUI)이고, 둘이 같은 프로세스에
//! 있을 뿐이다. 로컬 백엔드도 같은 유닉스 소켓을 열기 때문에 CLI·MCP·에이전트 인스턴스가
//! 평소처럼 붙는다.
//!
//! 순서:
//! 1. `JADECODE_SOCKET`이 있고 붙으면 그 서버를 쓴다.
//! 2. 워크스페이스를 정한다: 인자 → `JADECODE_WORKSPACE` → 현재 폴더에서 위로 → `~/jc/work`.
//!    `~/jc/work`가 없으면 만든다.
//! 3. 워크스페이스의 서버(`Endpoint::discover`: `server.json`의 소켓 또는 TCP + 토큰, 없으면
//!    기본 소켓)에 붙으면 그 서버를 쓴다.
//! 4. 안 붙는데 이 워크스페이스의 서비스가 돌거나 재시작 간격에 있으면 잠시(최대 15초) 기다려 붙는다
//!    (그 사이 로컬 백엔드가 쓰기 잠금을 잡아 서비스를 막지 않게).
//! 5. 그래도 없으면 백그라운드 스레드에서 `jc_server::serve`를 돌리고(기본 소켓), 준비되면 그 소켓을 돌려준다.
//!
//! `JADECODE_NO_EMBED=1`이면 5번을 하지 않고 연결 오류를 낸다(외부 서버만 쓰고 싶을 때).
//!
//! 3·4번에서 붙은 서버(서비스든 직접 띄운 서버든)는 앱을 닫아도 멈추지 않는다. 앱이 정상 종료·인스턴스
//! 멈춤을 하는 것은 5번의 로컬 백엔드뿐이다. 붙어 있던 서버가 사라지고 다시 뜰 기미가 없으면
//! (서비스를 지웠거나 직접 띄운 서버가 끝났다) 로컬 백엔드로 이어 간다(`Backend::revive`).
//! 설정 화면의 서비스 설치·제거는 `jc_server::service`를 부른다.

use crate::board::{Connection, Endpoint};
use anyhow::{anyhow, Context, Result};
use jc_rpc::probe_alive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 어떤 백엔드에 붙었는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// launchd·systemd 서비스로 상주하는 서버(`server.json`에 `service`가 있다).
    Service,
    /// 이미 떠 있던 서버(`jadecode server` 등).
    External,
    /// 이 프로세스 안에서 띄운 로컬 백엔드.
    Embedded,
}

impl BackendKind {
    /// 사이드바에 보일 짧은 이름.
    pub fn short(self) -> &'static str {
        match self {
            BackendKind::Service => "서비스",
            BackendKind::External => "서버",
            BackendKind::Embedded => "로컬 백엔드",
        }
    }
}

/// 백엔드를 어떻게 정할지. 떠 있는 서버가 있으면 늘 그 서버에 붙고(앱을 닫아도 멈추지 않는다),
/// 없을 때만 로컬 백엔드를 띄운다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Attach(BackendKind),
    /// 서비스가 곧 뜬다: 잠시 기다렸다가 다시 본다.
    Wait,
    Embed,
    /// `JADECODE_NO_EMBED=1`이라 띄우지 않는다.
    Refuse,
}

/// `alive`: 찾은 서버에 실제로 붙는가. `server_json`: 그 워크스페이스의 `server.json`.
/// `service_coming`: 이 워크스페이스의 서비스가 돌거나 재시작 간격에 있다(`Status::up_or_coming`).
pub fn pick(
    alive: bool,
    server_json: Option<&serde_json::Value>,
    no_embed: bool,
    service_coming: bool,
) -> Pick {
    if alive {
        return Pick::Attach(kind_of(server_json));
    }
    if service_coming {
        return Pick::Wait;
    }
    if no_embed {
        Pick::Refuse
    } else {
        Pick::Embed
    }
}

/// 떠 있는 서버의 종류: 서비스 유닛이 띄웠으면 `server.json`에 그 이름이 있다.
pub fn kind_of(server_json: Option<&serde_json::Value>) -> BackendKind {
    let service = server_json
        .and_then(|v| v["service"].as_str())
        .is_some_and(|s| !s.is_empty());
    if service {
        BackendKind::Service
    } else {
        BackendKind::External
    }
}

/// 워크스페이스의 `server.json`(없거나 깨졌으면 None).
pub fn read_server_json(ws: &Path) -> Option<serde_json::Value> {
    let t = std::fs::read_to_string(ws.join(jc_rpc::SERVER_JSON)).ok()?;
    serde_json::from_str(&t).ok()
}

fn no_embed() -> bool {
    std::env::var("JADECODE_NO_EMBED").ok().as_deref() == Some("1")
}

/// 서비스가 다시 띄우기를 기다리는 최대 시간(재시작 간격 10초 + 뜨는 시간).
const SERVICE_WAIT: Duration = Duration::from_secs(15);
/// 붙어 있던 서버가 사라진 뒤 로컬 백엔드로 이어 가기 전에 다시 붙어 보는 횟수(2초 간격).
pub const TAKEOVER_MISSES: u32 = 3;

/// 이 워크스페이스의 서비스가 돌거나 곧 뜨는가. 유닛 파일이 없으면 서비스 관리자를 부르지 않는다.
pub fn service_coming(ws: &Path, runner: &mut dyn jc_server::service::Runner) -> bool {
    // 상태만 보므로 실행 파일 경로는 쓰지 않는다.
    let Ok(spec) = jc_server::service::Spec::from_env(ws, Path::new("/")) else {
        return false;
    };
    if !spec.unit_path().exists() {
        return false;
    }
    jc_server::service::status(&spec, runner).up_or_coming()
}

/// 붙어 있던 서버(서비스·바깥 서버)가 끊긴 뒤 로컬 백엔드로 이어 갈까.
/// 잠깐 끊긴 것일 수 있어 `TAKEOVER_MISSES`번은 다시 붙어 보고, 서비스가 곧 다시 뜨면 기다린다.
/// `coming`은 앞 조건을 넘었을 때만 부른다(서비스 관리자를 자주 부르지 않게).
pub fn take_over(misses: u32, no_embed: bool, coming: impl FnOnce() -> bool) -> bool {
    misses >= TAKEOVER_MISSES && !no_embed && !coming()
}

#[derive(Debug, Clone)]
pub struct Backend {
    /// 앱을 열 때 붙은 백엔드. 지금 무엇에 붙어 있는지는 `current`.
    pub kind: BackendKind,
    pub workspace: Option<PathBuf>,
    pub conn: Connection,
    /// 이 프로세스의 로컬 백엔드가 지금 도는가.
    pub alive: Arc<AtomicBool>,
    /// 끊겼을 때 로컬 백엔드를 (다시) 띄워도 되는가. 처음 로컬 백엔드로 시작했으면 켜져 있다.
    /// 서비스로 넘기면 끄고(서비스와 쓰기 잠금을 다투지 않게), 서비스를 내리면 켠다.
    pub embed: Arc<AtomicBool>,
}

impl Backend {
    /// 화면에 보일 짧은 설명.
    pub fn label(&self) -> String {
        match self.kind {
            BackendKind::Service => "백그라운드 서비스에 연결".to_string(),
            BackendKind::External => "따로 띄운 서버에 연결".to_string(),
            BackendKind::Embedded => "앱 안에서 로컬 백엔드 실행".to_string(),
        }
    }

    /// 지금 무엇에 붙어 있나: 이 프로세스의 로컬 백엔드가 돌면 그것, 아니면 `server.json`으로 가린다.
    pub fn current(&self) -> BackendKind {
        if self.alive.load(Ordering::SeqCst) {
            return BackendKind::Embedded;
        }
        match &self.workspace {
            Some(ws) => kind_of(read_server_json(ws).as_ref()),
            None => BackendKind::External,
        }
    }

    /// 끊겼을 때 부른다(`misses`: 연달아 붙지 못한 횟수). 로컬 백엔드를 띄워도 되는데 끝나 있으면
    /// 같은 소켓으로 다시 띄운다. 다시 띄웠으면 true.
    /// 서비스·바깥 서버에 붙어 있었으면 그 서버가 정말 사라졌을 때만 이어 간다(`take_over`):
    /// 서비스가 재시작하는 동안 쓰기 잠금을 가로채지 않게.
    pub fn revive(&self, misses: u32) -> Result<bool> {
        let Some(ws) = &self.workspace else {
            return Ok(false);
        };
        if self.alive.load(Ordering::SeqCst) {
            return Ok(false);
        }
        // 로컬 백엔드는 늘 유닉스 소켓이다.
        let Endpoint::Unix(socket) = &self.conn.endpoint else {
            return Ok(false);
        };
        if !self.embed.load(Ordering::SeqCst) {
            let coming = || {
                service_coming(ws, jc_server::service::runner_from_env().as_mut())
                    || probe_alive(&self.conn.endpoint)
            };
            if !take_over(misses, no_embed(), coming) {
                return Ok(false);
            }
            eprintln!("붙어 있던 서버가 사라져 로컬 백엔드로 이어 간다");
            self.embed.store(true, Ordering::SeqCst);
        }
        spawn_embedded(ws, socket.clone(), self.alive.clone())?;
        Ok(true)
    }

    /// 로컬 백엔드면 떠 있는 인스턴스를 모두 멈춘다(앱을 닫을 때).
    /// 앱과 함께 백엔드가 사라지면 에이전트 프로세스를 거둘 쪽이 없다.
    /// 서비스·바깥 서버는 건드리지 않는다(앱을 닫아도 워커가 계속 돈다).
    pub fn stop_instances(&self, within: Duration) -> Result<usize> {
        if !self.alive.load(Ordering::SeqCst) {
            return Ok(0);
        }
        stop_all_instances(&self.conn, within)
    }
}

/// 서버의 인스턴스를 모두 멈춘다. 전체를 `within` 안에 끝낸다.
pub fn stop_all_instances(conn: &Connection, within: Duration) -> Result<usize> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        tokio::time::timeout(within, async {
            let mut b = conn.open_rpc().await?;
            let ids: Vec<String> = b.instances().await?.into_iter().map(|i| i.id).collect();
            let mut n = 0;
            for id in ids {
                if b.stop_instance(&id).await.is_ok() {
                    n += 1;
                }
            }
            anyhow::Ok(n)
        })
        .await
        .map_err(|_| anyhow!("인스턴스를 멈추는 데 시간이 너무 걸렸다"))?
    })
}

/// 기본 워크스페이스 위치: `~/jc/work`.
pub fn default_workspace_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("jc/work")
}

/// 워크스페이스를 정한다. 아무것도 못 찾으면 `~/jc/work`를 만들어 쓴다.
pub fn resolve_workspace(arg: Option<&Path>) -> Result<PathBuf> {
    if let Some(w) = arg {
        if !w.join("jadecode.toml").exists() {
            anyhow::bail!(
                "jadecode 워크스페이스가 아니다(jadecode.toml 없음): {}",
                w.display()
            );
        }
        return Ok(w.to_path_buf());
    }
    if let Some(w) = std::env::var_os("JADECODE_WORKSPACE").map(PathBuf::from) {
        if w.join("jadecode.toml").exists() {
            return Ok(w);
        }
    }
    // Finder에서 연 앱은 현재 폴더가 `/`라 여기서는 보통 못 찾는다.
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(w) = jc_core::workspace::find_root(&cwd) {
            return Ok(w);
        }
    }
    let w = default_workspace_dir();
    if !w.join("jadecode.toml").exists() {
        std::fs::create_dir_all(&w).with_context(|| format!("만들 수 없다: {}", w.display()))?;
        let name = w
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        jc_core::Workspace::init(&w, &name)?;
        eprintln!("워크스페이스 생성: {}", w.display());
    }
    Ok(w)
}

/// 떠 있는 서버에 붙거나, 없으면 로컬 백엔드를 띄운다.
pub fn ensure_backend(workspace: Option<&Path>) -> Result<Backend> {
    ensure_backend_with(workspace, jc_server::service::runner_from_env().as_mut())
}

/// `ensure_backend`와 같고, 서비스 상태를 `runner`로 묻는다(시험은 가짜 관리자를 넣는다).
pub fn ensure_backend_with(
    workspace: Option<&Path>,
    runner: &mut dyn jc_server::service::Runner,
) -> Result<Backend> {
    let off = || Arc::new(AtomicBool::new(false));
    // 소켓을 바로 정했고 붙으면 워크스페이스를 찾지도 만들지도 않는다.
    if let Some(p) = std::env::var_os(jc_rpc::SOCKET_ENV).filter(|p| !p.is_empty()) {
        let ep = Endpoint::Unix(PathBuf::from(p));
        if probe_alive(&ep) {
            return Ok(Backend {
                kind: BackendKind::External,
                workspace: None,
                conn: Connection { endpoint: ep },
                alive: off(),
                embed: off(),
            });
        }
    }
    let ws = resolve_workspace(workspace)?;
    let mut found = Connection::discover(Some(&ws))?;
    let alive = probe_alive(&found.endpoint);
    let coming = !alive && service_coming(&ws, runner);
    let mut picked = pick(alive, read_server_json(&ws).as_ref(), no_embed(), coming);
    if picked == Pick::Wait {
        eprintln!("서비스가 뜨기를 기다린다: {}", ws.display());
        let t0 = std::time::Instant::now();
        while picked == Pick::Wait {
            std::thread::sleep(Duration::from_millis(250));
            found = Connection::discover(Some(&ws))?;
            let alive = probe_alive(&found.endpoint);
            let still = t0.elapsed() < SERVICE_WAIT;
            picked = pick(alive, read_server_json(&ws).as_ref(), no_embed(), still);
        }
    }
    match picked {
        Pick::Wait => unreachable!("기다림은 위에서 끝난다"),
        Pick::Attach(kind) => Ok(Backend {
            kind,
            workspace: Some(ws),
            conn: found,
            alive: off(),
            embed: off(),
        }),
        Pick::Refuse => anyhow::bail!(
            "서버에 붙을 수 없다: {} (JADECODE_NO_EMBED=1 이라 로컬 백엔드를 띄우지 않았다)",
            found.endpoint
        ),
        Pick::Embed => {
            let alive = off();
            let socket =
                spawn_embedded(&ws, jc_core::workspace::default_socket(&ws), alive.clone())?;
            Ok(Backend {
                kind: BackendKind::Embedded,
                workspace: Some(ws),
                conn: Connection {
                    endpoint: Endpoint::Unix(socket),
                },
                alive,
                embed: Arc::new(AtomicBool::new(true)),
            })
        }
    }
}

// ---------- 상주 서비스(설정 화면) ----------

/// 설정 화면에 보일 백엔드·서비스 상태.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceView {
    /// 지금 붙어 있는 백엔드.
    pub current: BackendKind,
    /// `launchd`·`systemd`.
    pub platform: &'static str,
    pub id: String,
    pub unit: PathBuf,
    pub log: PathBuf,
    pub status: jc_server::service::Status,
}

/// 서비스 유닛이 돌릴 `jadecode` CLI(절대 경로). 앱 번들·설치 폴더에서 함께 깔린 것을 찾는다.
pub fn service_exe() -> Result<PathBuf> {
    let p = PathBuf::from(jadecode_cli());
    if !p.is_absolute() || !p.is_file() {
        anyhow::bail!(
            "jadecode CLI를 찾지 못했다({}). 앱과 함께 설치됐는지 확인하라",
            p.display()
        );
    }
    Ok(std::fs::canonicalize(&p).unwrap_or(p))
}

fn service_spec(b: &Backend) -> Result<jc_server::service::Spec> {
    let ws = b
        .workspace
        .as_ref()
        .context("워크스페이스를 몰라 서비스를 정할 수 없다(JADECODE_SOCKET으로 붙었다)")?;
    // 유닛에 넣을 PATH: 로그인 셸 PATH와 흔한 설치 위치(서비스 관리자의 PATH는 짧다).
    augment_path();
    jc_server::service::Spec::from_env(ws, &service_exe()?)
}

/// 지금 상태를 읽는다(읽기만 한다).
pub fn service_view(
    b: &Backend,
    runner: &mut dyn jc_server::service::Runner,
) -> Result<ServiceView> {
    let current = b.current();
    let spec = service_spec(b)?;
    Ok(ServiceView {
        current,
        platform: spec.platform.as_str(),
        id: spec.id.clone(),
        unit: spec.unit_path(),
        log: spec.log_path(),
        status: jc_server::service::status(&spec, runner),
    })
}

/// 서비스로 설치한다(`jadecode service install`과 같은 코드). 로컬 백엔드로 돌던 중이면
/// 먼저 정상 종료해 쓰기 잠금을 넘긴다. 같은 소켓이라 구독은 서비스에 다시 붙는다.
/// 설치에 실패하면 로컬 백엔드를 다시 띄울 수 있게 둔다.
pub fn install_service(
    b: &Backend,
    runner: &mut dyn jc_server::service::Runner,
) -> Result<jc_server::service::Installed> {
    let spec = service_spec(b)?;
    jc_server::service::check(&spec)?;
    let was_embedded = b.alive.load(Ordering::SeqCst);
    if was_embedded {
        b.embed.store(false, Ordering::SeqCst);
        stop_embedded(Duration::from_secs(25));
    }
    match jc_server::service::install(&spec, runner) {
        Ok(r) => Ok(r),
        Err(e) => {
            if was_embedded {
                b.embed.store(true, Ordering::SeqCst);
            }
            Err(e)
        }
    }
}

/// 서비스를 내린다. 서비스가 이 앱의 백엔드였으면 다시 붙을 때 로컬 백엔드를 띄운다.
pub fn uninstall_service(b: &Backend, runner: &mut dyn jc_server::service::Runner) -> Result<bool> {
    let spec = service_spec(b)?;
    let was_service = b.current() == BackendKind::Service;
    let had = jc_server::service::uninstall(&spec, runner)?;
    if (was_service || b.kind == BackendKind::Embedded) && !no_embed() {
        b.embed.store(true, Ordering::SeqCst);
    }
    Ok(had)
}

/// 로컬 백엔드 정상 종료 신호와, 끝났음을 알리는 받는 쪽.
type StopHandle = (
    std::sync::Arc<tokio::sync::Notify>,
    std::sync::mpsc::Receiver<()>,
);
static STOP: std::sync::Mutex<Option<StopHandle>> = std::sync::Mutex::new(None);

/// 로컬 백엔드를 정상 종료한다(남은 줄 확정, 색인 clean=1). 앱 종료 직전에 부른다.
/// 로컬 백엔드가 없으면 아무것도 안 한다. 최대 `timeout`까지 기다린다.
pub fn stop_embedded(timeout: Duration) {
    let h = STOP.lock().ok().and_then(|mut g| g.take());
    if let Some((notify, done)) = h {
        notify.notify_one();
        let _ = done.recv_timeout(timeout);
    }
}

/// 로컬 백엔드를 백그라운드 스레드에서 띄우고, 소켓이 준비될 때까지 기다린다.
/// `stop_embedded`로 정상 종료하지 않으면 프로세스가 끝날 때 함께 끝난다.
pub fn start_embedded(ws: &Path, socket: PathBuf) -> Result<PathBuf> {
    spawn_embedded(ws, socket, Arc::new(AtomicBool::new(false)))
}

/// `start_embedded`와 같고, 백엔드가 도는 동안 `alive`를 켜 둔다(끝나면 끈다).
fn spawn_embedded(ws: &Path, socket: PathBuf, alive: Arc<AtomicBool>) -> Result<PathBuf> {
    augment_path();
    let (tx, rx) = std::sync::mpsc::channel::<Result<PathBuf, String>>();
    let root = ws.to_path_buf();
    let sock = socket.clone();
    let notify = std::sync::Arc::new(tokio::sync::Notify::new());
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    if let Ok(mut g) = STOP.lock() {
        *g = Some((notify.clone(), done_rx));
    }
    std::thread::Builder::new()
        .name("jadecode-local-backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("jadecode-backend")
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Err(format!("런타임 오류: {e}")));
                    return;
                }
            };
            let ready = tx.clone();
            let up = alive.clone();
            let r = rt.block_on(jc_server::serve_until(
                root,
                jc_server::server::Bind::Unix(sock),
                jc_server::ServerConfig::default(),
                move |b| {
                    let p = match b {
                        jc_server::server::Bound::Unix { path, .. } => path.clone(),
                        _ => PathBuf::new(),
                    };
                    up.store(true, Ordering::SeqCst);
                    let _ = ready.send(Ok(p));
                },
                async move { notify.notified().await },
            ));
            alive.store(false, Ordering::SeqCst);
            let _ = done_tx.send(());
            // 준비 전에 끝났으면 오류를 알린다(준비 뒤라면 받는 쪽이 이미 없다).
            let msg = match r {
                Ok(()) => "로컬 백엔드가 끝났다".to_string(),
                Err(e) => format!("{e:#}"),
            };
            eprintln!("jadecode 로컬 백엔드 종료: {msg}");
            let _ = tx.send(Err(msg));
        })?;
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(p)) => {
            let p = if p.as_os_str().is_empty() { socket } else { p };
            eprintln!("jadecode 로컬 백엔드 시작: {}", p.display());
            Ok(p)
        }
        Ok(Err(e)) => Err(anyhow!("로컬 백엔드를 띄우지 못했다: {e}")),
        Err(_) => Err(anyhow!("로컬 백엔드가 30초 안에 준비되지 않았다")),
    }
}

/// Finder·Dock에서 연 macOS 앱은 PATH가 `/usr/bin:/bin:/usr/sbin:/sbin`뿐이라
/// `claude`·`opencode` 같은 에이전트를 못 찾는다. 로그인 셸의 PATH와 흔한 설치 위치를 붙인다.
/// 스레드를 띄우기 전에 부른다.
pub(crate) fn augment_path() {
    // 로그인 셸을 부르므로(최대 3초) 한 번만 한다.
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(augment_path_once);
}

fn augment_path_once() {
    let cur = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = cur
        .split(':')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let mut extra: Vec<String> = vec![];
    if cfg!(target_os = "macos") {
        if let Some(p) = login_shell_path() {
            extra.extend(p.split(':').filter(|s| !s.is_empty()).map(String::from));
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    for d in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        &format!("{home}/.local/bin"),
        &format!("{home}/.bun/bin"),
        &format!("{home}/.npm-global/bin"),
        &format!("{home}/.cargo/bin"),
    ] {
        extra.push(d.to_string());
    }
    // 앱 번들 안의 jadecode·jadecode-mcp도 PATH로 찾을 수 있게 한다.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            extra.push(d.display().to_string());
        }
    }
    let mut changed = false;
    for e in extra {
        if !parts.contains(&e) && Path::new(&e).is_dir() {
            parts.push(e);
            changed = true;
        }
    }
    if changed {
        std::env::set_var("PATH", parts.join(":"));
    }
}

fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut child = std::process::Command::new(shell)
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // 셸 설정이 멈추는 경우를 막는다(최대 3초).
    for _ in 0..60 {
        if let Ok(Some(_)) = child.try_wait() {
            let out = child.wait_with_output().ok()?;
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return (!s.is_empty()).then_some(s);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// 함께 깔린 `jadecode` CLI. 드라이버와 같은 차례로 찾는다:
/// `JADECODE_BIN` → 이 실행 파일 옆 → PATH(못 찾으면 이름 그대로).
pub fn jadecode_cli() -> String {
    jc_driver::sys::sibling_bin(JADECODE_BIN_ENV, "jadecode")
}

/// `jadecode` CLI 경로를 바로 정하는 환경 변수(드라이버도 이것을 본다).
pub const JADECODE_BIN_ENV: &str = "JADECODE_BIN";

/// 자식을 띄우고 끝나면 거둔다(`open`·`xdg-open`이 좀비로 남지 않게). 돌려주는 값은 pid.
pub fn spawn_detached(mut cmd: std::process::Command) -> std::io::Result<u32> {
    let mut child = cmd.spawn()?;
    let pid = child.id();
    std::thread::Builder::new()
        .name("jadecode-reap".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(pid)
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    /// 떠 있는 서버가 있으면 늘 붙는다(서비스인지는 server.json으로 가린다). 없을 때만 띄운다.
    #[test]
    fn pick_attaches_before_embedding() {
        let svc = serde_json::json!({"pid": 7, "socket": "/s", "service": "jadecode-a-0123"});
        let manual = serde_json::json!({"pid": 7, "socket": "/s"});
        let blank = serde_json::json!({"pid": 7, "service": ""});
        assert_eq!(
            pick(true, Some(&svc), false, false),
            Pick::Attach(BackendKind::Service)
        );
        assert_eq!(
            pick(true, Some(&manual), true, false),
            Pick::Attach(BackendKind::External)
        );
        assert_eq!(
            pick(true, Some(&blank), false, true),
            Pick::Attach(BackendKind::External)
        );
        // JADECODE_SOCKET 등으로 server.json 없이 붙은 서버.
        assert_eq!(
            pick(true, None, false, false),
            Pick::Attach(BackendKind::External)
        );
        // 죽은 서버가 남긴 server.json은 보지 않는다.
        assert_eq!(pick(false, Some(&svc), false, false), Pick::Embed);
        assert_eq!(pick(false, None, true, false), Pick::Refuse);
        // 서비스가 재시작 간격에 있으면 로컬 백엔드로 잠금을 잡지 않고 기다린다.
        assert_eq!(pick(false, None, false, true), Pick::Wait);
        assert_eq!(pick(false, None, true, true), Pick::Wait);
    }

    /// 붙어 있던 서버가 사라지면: 몇 번 다시 붙어 보고, 서비스가 곧 뜨지 않을 때만 이어 간다.
    #[test]
    fn take_over_waits_for_service_and_retries() {
        let never = || -> bool { panic!("앞 조건에서 끝나야 한다") };
        assert!(!take_over(0, false, never));
        assert!(!take_over(TAKEOVER_MISSES - 1, false, never));
        assert!(!take_over(TAKEOVER_MISSES, true, never));
        assert!(!take_over(TAKEOVER_MISSES, false, || true));
        assert!(take_over(TAKEOVER_MISSES, false, || false));
        assert!(take_over(TAKEOVER_MISSES + 5, false, || false));
    }

    /// 업데이트는 드라이버처럼 `JADECODE_BIN`을 따른다(예전엔 실행 파일 옆만 봤다).
    #[test]
    fn jadecode_cli_honours_env() {
        let want = "/opt/jc-test/bin/jadecode";
        std::env::set_var(JADECODE_BIN_ENV, want);
        let got = jadecode_cli();
        std::env::remove_var(JADECODE_BIN_ENV);
        assert_eq!(got, want);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn detached_child_is_reaped() {
        let pid = spawn_detached(std::process::Command::new("true")).unwrap();
        let stat = format!("/proc/{pid}/stat");
        // 거두면 /proc 항목이 사라진다(좀비면 상태가 Z로 남는다).
        for _ in 0..200 {
            if !Path::new(&stat).exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "자식이 거둬지지 않았다: {}",
            std::fs::read_to_string(&stat).unwrap_or_default()
        );
    }
}
