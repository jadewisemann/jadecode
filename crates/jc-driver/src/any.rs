//! 백엔드 공통 드라이버. Claude·ACP(OpenCode·omp·Codex·일반 ACP)·pi를 같은 인터페이스로 다룬다.

use crate::acp::{AcpDriver, AcpHost, AcpPermission};
use crate::agent::{find_program, AcpLaunch, AgentKind};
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
    /// ACP 드라이버와 어느 종류로 띄웠는지.
    Acp(Box<AcpDriver>, AgentKind),
    Pi(Box<PiDriver>),
}

impl AgentDriver {
    /// `DriverConfig.agent`에 맞는 백엔드를 띄운다.
    pub async fn spawn(mut config: DriverConfig, hooks: SpawnHooks) -> Result<Self> {
        match config.agent {
            AgentKind::Claude => Ok(AgentDriver::Claude(Box::new(Driver::spawn(config).await?))),
            AgentKind::OpenCode | AgentKind::Omp | AgentKind::Codex | AgentKind::Acp => {
                let kind = config.agent;
                // 명령은 봇 정의의 `command` → 프리셋. `bin`은 프로그램만 바꾼다.
                let launch = AcpLaunch::resolve(kind, &config.bot, config.bin.as_deref())?;
                let files = config.prepare()?;
                let env = config.env();
                // 이름은 자식이 받을 PATH에서 찾는다(못 찾으면 not_found로 알린다). 경로는 그대로.
                let bin = if launch.program.contains('/') {
                    launch.program.clone()
                } else {
                    find_program(
                        &launch.program,
                        env.get("PATH").map(std::ffi::OsString::from),
                    )?
                    .display()
                    .to_string()
                };
                let args = launch.args;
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
                Ok(AgentDriver::Acp(Box::new(d), kind))
            }
            AgentKind::Pi => {
                let files = config.prepare()?;
                let bin = config.bin().to_string();
                let ext = files.dir.join("jadecode-extension.ts");
                // jadecode CLI 경로: 환경변수 → 실행 파일 옆 → PATH.
                let jc_bin = sys::sibling_bin("JADECODE_BIN", "jadecode");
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
            AgentDriver::Acp(_, k) => *k,
            AgentDriver::Pi(_) => AgentKind::Pi,
        }
    }

    pub fn pid(&self) -> u32 {
        match self {
            AgentDriver::Claude(d) => d.pid,
            AgentDriver::Acp(d, _) => d.pid,
            AgentDriver::Pi(d) => d.pid,
        }
    }

    pub async fn prompt(&mut self, text: &str) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.prompt(text).await,
            AgentDriver::Acp(d, _) => d.prompt(text).await,
            AgentDriver::Pi(d) => d.prompt(text).await,
        }
    }

    pub async fn next_event(&mut self) -> Option<DriverEvent> {
        match self {
            AgentDriver::Claude(d) => d.next_event().await,
            AgentDriver::Acp(d, _) => d.next_event().await,
            AgentDriver::Pi(d) => d.next_event().await,
        }
    }

    pub async fn cancel(&mut self) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.cancel().await,
            AgentDriver::Acp(d, _) => d.cancel().await,
            AgentDriver::Pi(d) => d.cancel().await,
        }
    }

    pub async fn terminate(self) -> Result<()> {
        match self {
            AgentDriver::Claude(d) => d.terminate().await,
            AgentDriver::Acp(d, _) => d.terminate().await,
            AgentDriver::Pi(d) => d.terminate().await,
        }
    }

    /// 상태(프로세스가 살아 있는지).
    pub fn state(&mut self) -> DriverState {
        match self {
            AgentDriver::Claude(d) => d.try_state(),
            AgentDriver::Acp(d, _) => d.try_state(),
            AgentDriver::Pi(d) => d.try_state(),
        }
    }

    pub fn stderr_path(&self) -> Option<PathBuf> {
        match self {
            AgentDriver::Claude(d) => d.stderr_path.clone(),
            AgentDriver::Acp(d, _) => Some(d.stderr_path.clone()),
            AgentDriver::Pi(d) => Some(d.stderr_path.clone()),
        }
    }

    /// ACP의 세션 id(재시작 때 이어 붙이기).
    pub fn session_id(&self) -> Option<&str> {
        match self {
            AgentDriver::Acp(d, _) => Some(&d.session_id),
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
    let Some(name) = kind.default_bin() else {
        anyhow::bail!(
            "{}에는 기본 실행 파일이 없다(봇 정의의 command를 쓴다)",
            kind.as_str()
        );
    };
    Ok(find_program(name, std::env::var_os("PATH"))?
        .display()
        .to_string())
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
    let bin = explicit
        .map(String::from)
        .or_else(|| resolve_bin(kind, None).ok());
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

/// 일반 ACP 봇 하나의 상태(`agents.list`). 실행 파일이 있는지만 본다.
/// 명령의 뜻을 모르므로 `--version`처럼 다른 인자로 돌려 보지 않는다.
pub fn probe_bot(bot: &crate::spec::BotSpec) -> Value {
    let kind = AgentKind::Acp;
    let (command, binary, error) = match AcpLaunch::resolve(kind, bot, bot.bin.as_deref()) {
        Ok(l) => {
            let found = find_program(&l.program, std::env::var_os("PATH"));
            let mut argv = vec![l.program.clone()];
            argv.extend(l.args);
            match found {
                Ok(p) => (argv, Some(p.display().to_string()), None),
                Err(e) => (argv, None, Some(e.to_string())),
            }
        }
        Err(e) => (vec![], None, Some(e.to_string())),
    };
    serde_json::json!({
        "agent": kind.as_str(),
        "protocol": kind.protocol().as_str(),
        "bot": bot.name,
        "name": bot.agent_name,
        "command": command,
        "binary": binary,
        "available": binary.is_some(),
        "version": "",
        "error": error,
        "supports_mcp": kind.supports_mcp(),
        "client_writes_files": kind.client_writes_files(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::testkit::TempRoot;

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

    /// 시험 폴더. 첫 값이 버려질 때 지운다.
    fn tmp_dir() -> (TempRoot, PathBuf) {
        let t = TempRoot::new("jc-probe");
        let d = t.to_path_buf();
        (t, d)
    }

    #[test]
    fn hanging_version_is_killed_with_descendants() {
        let (_t, d) = tmp_dir();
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
        let (_t, d) = tmp_dir();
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
        let (_t, d) = tmp_dir();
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
        assert!(resolve_bin(AgentKind::Acp, None).is_err());
    }

    fn bot(text: &str) -> crate::spec::BotSpec {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn probe_bot_reports_command_and_presence() {
        let v = probe_bot(&bot(
            "name = \"gem\"\nagent = \"acp\"\nagent_name = \"Gemini\"\ncommand = [\"sh\", \"-c\", \"x\"]\n",
        ));
        assert_eq!(v["agent"], "acp");
        assert_eq!(v["bot"], "gem");
        assert_eq!(v["name"], "Gemini");
        assert_eq!(v["command"], serde_json::json!(["sh", "-c", "x"]));
        assert_eq!(v["available"], true);
        assert!(v["binary"].as_str().unwrap().ends_with("/sh"));
        let v = probe_bot(&bot(
            "name = \"x\"\nagent = \"acp\"\ncommand = [\"jc-no-such-acp-agent\"]\n",
        ));
        assert_eq!(v["available"], false);
        assert!(v["error"].as_str().unwrap().contains("찾을 수 없다"));
        let v = probe_bot(&bot("name = \"x\"\nagent = \"acp\"\n"));
        assert_eq!(v["available"], false);
        assert!(v["error"].as_str().unwrap().contains("command"));
    }

    /// 셸로 만든 가짜 ACP 에이전트를 `kind`로 띄워 한 턴을 돌린다. 에이전트가 받은 환경 두 값을
    /// 답 글(`<통과 변수>-<적지 않은 인증 변수>`)로 돌려준다. (글, session/new 줄, 종류)
    async fn run_fake_acp(
        kind: AgentKind,
        bot_toml: &str,
        bin: Option<String>,
    ) -> (String, Value, AgentKind) {
        let (_t, d) = tmp_dir();
        let new_line = d.join("new.json");
        let script = format!(
            r#"read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{"agentInfo":{{"name":"fake-acp","version":"1"}}}}}}'
read l; printf '%s\n' "$l" > '{new}'; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1"}}}}'
read l; echo '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"'"${{JC_ACP_T_PASS:-none}}-${{XAI_API_KEY:-none}}"'"}}}}}}}}'
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"end_turn"}}}}'
read l"#,
            new = new_line.display()
        );
        // 봇 정의의 command(또는 bin으로 바꾼 프리셋)에 스크립트를 넣는다.
        let spec_text = bot_toml.replace(
            "SCRIPT",
            &script
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n"),
        );
        let bot_dir = d.join("bot");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::write(bot_dir.join("bot.toml"), &spec_text).unwrap();
        std::fs::write(bot_dir.join("instructions.md"), "worker").unwrap();
        let spec = crate::spec::BotSpec::load(&bot_dir).unwrap();
        if bin.is_none() {
            crate::agent::check_bot(kind, &spec, std::env::var_os("PATH")).unwrap();
        }
        let config = DriverConfig {
            cwd: d.clone(),
            session_id: "s".into(),
            bot_dir,
            bot: spec,
            policy: crate::spec::PermissionPolicy::default_policy(),
            mcp_command: sys::dud_cmd(),
            mcp_args: vec![],
            mcp_env: BTreeMap::new(),
            add_dirs: vec![],
            resume: false,
            bin,
            agent: kind,
            socket: d.join("x.sock"),
            instance_id: "w1".into(),
            project: "p1".into(),
            card: Some("work/p1/c1".into()),
            workspace: d.clone(),
            state_dir: Some(d.join("state")),
            max_turns: None,
            extra_args: vec![],
        };
        let mut drv = AgentDriver::spawn(config, SpawnHooks::default())
            .await
            .unwrap();
        async fn next(drv: &mut AgentDriver) -> Option<DriverEvent> {
            tokio::time::timeout(std::time::Duration::from_secs(10), drv.next_event())
                .await
                .expect("이벤트가 오지 않는다")
        }
        assert!(matches!(
            next(&mut drv).await,
            Some(DriverEvent::Init { .. })
        ));
        drv.prompt("hi").await.unwrap();
        let text = match next(&mut drv).await {
            Some(DriverEvent::Assistant { blocks, .. }) => match &blocks[0] {
                crate::stream::AssistantBlock::Text { text } => text.clone(),
                b => panic!("{b:?}"),
            },
            other => panic!("{other:?}"),
        };
        assert!(matches!(
            next(&mut drv).await,
            Some(DriverEvent::Result {
                is_error: false,
                ..
            })
        ));
        let got = drv.agent();
        drv.terminate().await.unwrap();
        let new: Value =
            serde_json::from_str(&std::fs::read_to_string(&new_line).unwrap()).unwrap();
        (text, new, got)
    }

    #[tokio::test]
    async fn generic_acp_runs_bot_command_with_listed_env_only() {
        std::env::set_var("JC_ACP_T_PASS", "ok");
        std::env::set_var("XAI_API_KEY", "leak");
        let (text, new, kind) = run_fake_acp(
            AgentKind::Acp,
            "name = \"gen\"\nagent = \"acp\"\nagent_name = \"가짜\"\ncommand = [\"sh\", \"-c\", \"SCRIPT\"]\nenv = [\"JC_ACP_T_PASS\"]\n",
            None,
        )
        .await;
        // 적은 변수는 넘어가고, 적지 않은 인증 변수는 넘어가지 않는다.
        assert_eq!(text, "ok-none");
        assert_eq!(kind, AgentKind::Acp);
        // 같은 ACP 호스트: jadecode MCP 서버를 mcpServers로 건넨다.
        assert_eq!(new["method"], "session/new");
        assert_eq!(new["params"]["mcpServers"][0]["name"], "jadecode");
    }

    #[tokio::test]
    async fn codex_preset_runs_through_the_same_host() {
        // 실제 codex-acp 대신 bin으로 프로그램만 바꾼다. 봇의 env가 없으면 통과 변수도 없다.
        std::env::set_var("JC_ACP_T_PASS", "ok");
        std::env::set_var("XAI_API_KEY", "leak");
        // 프리셋 명령은 인자가 없으므로 스크립트를 봇의 command로 주고 프로그램은 bin이 바꾼다.
        let (text, _new, kind) = run_fake_acp(
            AgentKind::Codex,
            "name = \"cx\"\nagent = \"codex\"\ncommand = [\"codex-acp\", \"-c\", \"SCRIPT\"]\n",
            Some("/bin/sh".into()),
        )
        .await;
        assert_eq!(text, "none-none");
        assert_eq!(kind, AgentKind::Codex);
    }
}
