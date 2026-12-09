//! 백엔드 공통 드라이버. Claude·OpenCode·omp·pi를 같은 인터페이스로 다룬다.

use crate::acp::{AcpDriver, AcpHost, AcpPermission};
use crate::agent::AgentKind;
use crate::pi::PiDriver;
use crate::proc::{Driver, DriverConfig, DriverState};
use crate::spec::isolation_mcp_servers;
use crate::stream::DriverEvent;
use crate::sys;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::oneshot;

/// 권한 콜백: 요청을 받아 (허용 여부, 메시지)를 돌려준다.
pub type PermissionHook =
    Arc<dyn Fn(AcpPermission) -> oneshot::Receiver<(bool, String)> + Send + Sync>;
/// 파일 쓰기 콜백: (경로, 성공 여부).
pub type FileHook = Arc<dyn Fn(&str, bool) + Send + Sync>;

impl std::fmt::Debug for SpawnHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpawnHooks")
            .field("permission", &self.permission.is_some())
            .field("on_file", &self.on_file.is_some())
            .finish()
    }
}

/// ACP/Pi 쪽에 넘길 콜백. Claude는 자체 권한 RPC를 쓰므로 쓰지 않는다.
#[derive(Clone, Default)]
pub struct SpawnHooks {
    pub permission: Option<PermissionHook>,
    pub on_file: Option<FileHook>,
}

/// 실행 중인 에이전트 하나.
pub enum AgentDriver {
    Claude(Box<Driver>),
    Acp(Box<AcpDriver>),
    Pi(Box<PiDriver>),
}

impl AgentDriver {
    /// `DriverConfig.agent`에 맞는 백엔드를 띄운다.
    pub async fn spawn(mut config: DriverConfig, hooks: SpawnHooks) -> Result<Self> {
        match config.agent {
            AgentKind::Claude => Ok(AgentDriver::Claude(Box::new(Driver::spawn(config).await?))),
            AgentKind::OpenCode | AgentKind::Omp => {
                let files = config.prepare()?;
                let bin = config.bin().to_string();
                let args = vec!["acp".to_string()];
                let env = config.env();
                let cwd = config.cwd.clone();
                let socket = config.socket.clone();
                let instance = config.instance_id.clone();
                let card = config.card.clone();
                let project = config.project.clone();
                let add_dirs = config.add_dirs.clone();
                let stderr = files.dir.join("stderr.log");
                let perm: crate::acp::PermissionFn = hooks.permission.unwrap_or_else(|| {
                    Arc::new(|_p| {
                        let (_tx, rx) = oneshot::channel();
                        // 기본: 허용하지 않는다(사람이 답하지 않은 것과 같다).
                        rx
                    })
                });
                let on_file: crate::acp::FileEventFn = hooks
                    .on_file
                    .unwrap_or_else(|| Arc::new(|_p: &str, _ok: bool| {}));
                let host = AcpHost {
                    root: cwd.clone(),
                    add_dirs,
                    permission: perm,
                    on_file,
                };
                let mcp = isolation_mcp_servers(&socket, &instance, &card, &project);
                let d = AcpDriver::spawn(&bin, &args, &cwd, &env, host, mcp, stderr).await?;
                config.bin = Some(bin);
                Ok(AgentDriver::Acp(Box::new(d)))
            }
            AgentKind::Pi => {
                let files = config.prepare()?;
                let bin = config.bin().to_string();
                let ext = files.dir.join("jadecode-extension.ts");
                // jadecode CLI 경로: 환경변수 → 실행 파일 옆 → PATH.
                let jc_bin = std::env::var("JADECODE_BIN").unwrap_or_else(|_| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|e| {
                            let s = e.with_file_name("jadecode");
                            if s.exists() {
                                Some(s)
                            } else {
                                None
                            }
                        })
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "jadecode".to_string())
                });
                crate::pi::write_extension(
                    &ext,
                    &config.socket,
                    &config.instance_id,
                    config.card.as_deref(),
                    &config.project,
                    &jc_bin,
                    &config.workspace,
                    &crate::pi::PiGate {
                        policy: config.policy.clone(),
                        roots: std::iter::once(config.cwd.clone())
                            .chain(config.add_dirs.iter().cloned())
                            .collect(),
                    },
                )?;
                let env = config.env();
                let stderr = files.dir.join("stderr.log");
                let extra = config.extra_args.clone();
                let d = PiDriver::spawn(&bin, &config.cwd, &env, &ext, stderr, &extra).await?;
                config.bin = Some(bin);
                Ok(AgentDriver::Pi(Box::new(d)))
            }
        }
    }

    pub fn agent(&self) -> AgentKind {
        match self {
            AgentDriver::Claude(_) => AgentKind::Claude,
            AgentDriver::Acp(_) => AgentKind::OpenCode,
            AgentDriver::Pi(_) => AgentKind::Pi,
        }
    }

    pub fn pid(&self) -> u32 {
        match self {
            AgentDriver::Claude(d) => d.pid,
            AgentDriver::Acp(d) => d.pid,
            AgentDriver::Pi(d) => d.pid,
        }
    }

    pub async fn prompt(&mut self, text: &str) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.prompt(text).await,
            AgentDriver::Acp(d) => d.prompt(text).await,
            AgentDriver::Pi(d) => d.prompt(text).await,
        }
    }

    pub async fn next_event(&mut self) -> Option<DriverEvent> {
        match self {
            AgentDriver::Claude(d) => d.next_event().await,
            AgentDriver::Acp(d) => d.next_event().await,
            AgentDriver::Pi(d) => d.next_event().await,
        }
    }

    pub async fn cancel(&mut self) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.cancel().await,
            AgentDriver::Acp(d) => d.cancel().await,
            AgentDriver::Pi(d) => d.cancel().await,
        }
    }

    pub async fn terminate(self) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.terminate().await,
            AgentDriver::Acp(d) => d.terminate().await,
            AgentDriver::Pi(d) => d.terminate().await,
        }
    }

    /// 상태(프로세스가 살아 있는지).
    pub fn state(&mut self) -> DriverState {
        match self {
            AgentDriver::Claude(d) => d.try_state(),
            AgentDriver::Acp(d) => d.try_state(),
            AgentDriver::Pi(d) => d.try_state(),
        }
    }

    pub fn stderr_path(&self) -> Option<PathBuf> {
        match self {
            AgentDriver::Claude(d) => d.stderr_path.clone(),
            AgentDriver::Acp(d) => Some(d.stderr_path.clone()),
            AgentDriver::Pi(d) => Some(d.stderr_path.clone()),
        }
    }

    /// ACP의 세션 id(재시작 때 이어 붙이기).
    pub fn session_id(&self) -> Option<&str> {
        match self {
            AgentDriver::Acp(d) => Some(&d.session_id),
            _ => None,
        }
    }

    /// 마지막 턴 요약 텍스트(있으면).
    pub fn last_text(&self) -> Option<String> {
        match self {
            AgentDriver::Pi(d) => d.last_text(),
            _ => None,
        }
    }
}

/// ACP `mcpServers` 항목 형태인지 확인(테스트·문서용).
pub fn acp_mcp_entry(name: &str, command: &str, args: &[String]) -> Value {
    serde_json::json!({
        "name": name,
        "command": command,
        "args": args,
        "env": [],
    })
}

/// 실행 파일을 찾는다: 명시 경로 → PATH.
pub fn resolve_bin(kind: AgentKind, explicit: Option<&str>) -> Result<String> {
    if let Some(p) = explicit {
        return Ok(p.to_string());
    }
    let name = kind.default_bin();
    match std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
    {
        Ok(o) if o.status.success() => {
            let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if p.is_empty() {
                anyhow::bail!("{name} not found in PATH");
            }
            Ok(p)
        }
        _ => anyhow::bail!(
            "{} 실행 파일을 찾을 수 없다. 설치했는지 확인하라(agents.list로 상태를 볼 수 있다).",
            name
        ),
    }
}

/// `--version` 대기 한도. 멈추는 실행 파일이 서버의 블로킹 스레드를 붙잡지 않게 한다.
const PROBE_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// 짧게 돌려 출력(stdout, 비면 stderr)을 받는다. 한도를 넘기면 그룹째 죽이고 거둔 뒤 `None`.
/// 환경은 `env`만 넘긴다(서버의 인증·세션 변수를 물려주지 않는다).
fn run_version(
    bin: &str,
    args: &[&str],
    env: &BTreeMap<String, String>,
    limit: std::time::Duration,
) -> Option<String> {
    let mut child = sys::isolated_command(bin, args, None, env, Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < limit => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => {
                // 리더를 아직 거두지 않았으니 그룹 id가 다른 프로세스로 넘어가지 않았다.
                sys::kill_group(child.id() as i32, libc::SIGKILL);
                let _ = child.wait();
                return None;
            }
        }
    }
    // 끝난 뒤에도 자손이 파이프를 쥐고 있을 수 있다: 막히지 않게 지금 있는 만큼만 읽는다.
    let out = child.stdout.take().map(read_ready).unwrap_or_default();
    let err = child.stderr.take().map(read_ready).unwrap_or_default();
    let out = out.trim();
    Some(if out.is_empty() { err.trim() } else { out }.to_string())
}

/// 논블로킹으로 바꿔 쌓인 만큼만 읽는다.
fn read_ready<R: std::io::Read + std::os::fd::AsRawFd>(mut r: R) -> String {
    unsafe {
        let fd = r.as_raw_fd();
        let fl = libc::fcntl(fd, libc::F_GETFL);
        if fl >= 0 {
            libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while buf.len() < 64 * 1024 {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// 설치 여부·버전을 본다(`agents.list` RPC).
pub fn probe(kind: AgentKind, explicit: Option<&str>) -> Value {
    let bin = explicit.map(String::from).or_else(|| {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("command -v {}", kind.default_bin()))
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    });
    let (available, version) = match &bin {
        Some(b) => {
            let env = sys::tool_env(sys::parent_env(), &BTreeMap::new());
            let v = run_version(b, &["--version"], &env, PROBE_LIMIT).unwrap_or_default();
            (true, v.lines().next().unwrap_or("").to_string())
        }
        None => (false, String::new()),
    };
    serde_json::json!({
        "agent": kind.as_str(),
        "protocol": kind.protocol().as_str(),
        "binary": bin,
        "available": available,
        "version": version,
        "supports_mcp": kind.supports_mcp(),
        "client_writes_files": kind.client_writes_files(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_self_binary() {
        let v = probe(AgentKind::Claude, Some("sh"));
        assert_eq!(v["available"], true);
        assert_eq!(v["supports_mcp"], true);
        let v = probe(AgentKind::Pi, Some("/nonexistent/xyz"));
        assert_eq!(v["available"], true); // 경로를 줬으면 있다고 본다(실행 실패는 spawn에서)
        assert_eq!(v["supports_mcp"], false);
    }

    fn env() -> BTreeMap<String, String> {
        sys::tool_env(sys::parent_env(), &BTreeMap::new())
    }

    fn tmp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("jc-probe-{}", jc_core::ulid::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn hanging_version_is_killed_with_descendants() {
        let d = tmp_dir();
        let pids = d.join("pids");
        let script = format!(
            "echo $$ > {p}; sleep 30 & echo $! >> {p}; echo partial; sleep 30",
            p = pids.display()
        );
        let t = std::time::Instant::now();
        let out = run_version(
            "sh",
            &["-c", &script],
            &env(),
            std::time::Duration::from_millis(300),
        );
        assert!(out.is_none(), "{out:?}");
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
        let ids: Vec<i32> = std::fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .map(|l| l.trim().parse().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        // 리더는 거뒀다(좀비도 남지 않는다).
        assert!(!std::path::Path::new(&format!("/proc/{}", ids[0])).exists());
        // 자손 sleep도 죽었다.
        let mut gone = false;
        for _ in 0..100 {
            if !sys::pid_alive(ids[1]) {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(gone, "자손 {}이 남았다", ids[1]);
    }

    #[test]
    fn probe_gives_empty_version_for_sleeping_script() {
        let d = tmp_dir();
        let bin = d.join("slow-agent");
        std::fs::write(&bin, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let t = std::time::Instant::now();
        let v = probe(AgentKind::Pi, Some(bin.to_str().unwrap()));
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(v["available"], true);
        assert_eq!(v["version"], "");
    }

    #[test]
    fn probe_does_not_pass_server_secrets() {
        // 예전엔 서버 환경을 통째로 물려줘 API 키·세션 변수가 `--version`에 넘어갔다.
        std::env::set_var("CLAUDECODE", "1");
        std::env::set_var("AWS_SESSION_TOKEN", "tok");
        std::env::set_var("JC_PROBE_LEAK_API_KEY", "leak");
        let d = tmp_dir();
        let bin = d.join("env-agent");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho \"v ${CLAUDECODE:-_}${AWS_SESSION_TOKEN:-_}${JC_PROBE_LEAK_API_KEY:-_}${PATH:+p}\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let v = probe(AgentKind::Pi, Some(bin.to_str().unwrap()));
        assert_eq!(v["version"], "v ___p");
    }

    #[test]
    fn version_read_does_not_wait_for_pipe_holders() {
        // 리더는 끝났지만 자손이 stdout을 쥐고 있다.
        let t = std::time::Instant::now();
        let out = run_version(
            "sh",
            &["-c", "echo tool 1.2.3; sleep 3 &"],
            &env(),
            std::time::Duration::from_secs(2),
        );
        assert_eq!(out.as_deref(), Some("tool 1.2.3"));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        // stdout이 비면 stderr를 본다.
        let out = run_version(
            "sh",
            &["-c", "echo v9 >&2"],
            &env(),
            std::time::Duration::from_secs(2),
        );
        assert_eq!(out.as_deref(), Some("v9"));
    }

    #[test]
    fn acp_entry_shape() {
        let e = acp_mcp_entry("jadecode", "jadecode-mcp", &["--socket".into()]);
        assert_eq!(e["name"], "jadecode");
        assert_eq!(e["args"][0], "--socket");
    }

    #[test]
    fn resolve_fails_for_missing() {
        let r = resolve_bin(AgentKind::Pi, Some("/definitely/missing"));
        assert!(r.is_ok(), "명시 경로는 그대로 쓴다(존재 확인은 spawn)");
    }
}
