//! 자식 프로세스 공통: 격리 환경·프로세스 그룹·종료·실행 파일 찾기.
//!
//! 에이전트·`--version` 확인·단계 명령·커넥터 MCP가 모두 여기 하나로 띄운다.
//! - 환경은 비우고 고른 것만 넘긴다(S1·S4). 에이전트는 [`child_env`], 도구는 [`tool_env`].
//! - 프로세스 그룹을 따로 둬 자손까지 한 번에 치운다(S1 7).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::process::Child;

/// 부모 세션의 환경을 물려주지 않는다(S1·S4). 이 목록만 넘긴다.
pub const ENV_WHITELIST: &[&str] = &["HOME", "PATH", "LANG", "USER", "SHELL", "TERM", "TMPDIR"];

/// 백엔드가 인증에 쓰는 환경변수. 이 목록에 있는 것만 자식에게 넘긴다
/// (부모의 Claude Code 세션 변수는 계속 끊는다 — 그건 `CLAUDECODE*`라 여기 없다).
pub const AUTH_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "GOOGLE_API_KEY",
    "GEMINI_API_KEY",
    "OPENROUTER_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "CEREBRAS_API_KEY",
    "MOONSHOT_API_KEY",
    "ZAI_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "CLOUD_ML_REGION",
    "GOOGLE_APPLICATION_CREDENTIALS",
    // 인증·백엔드 선택 변수만 고른다(세션 변수 `CLAUDE_CODE_SESSION_ID` 등은 계속 끊는다).
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    // 사내 프록시·CA 뒤에서도 API에 닿게 한다.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// 빌드 도구가 기본이 아닌 설치 위치를 찾는 데 쓰는 변수(도구 환경에만).
pub const TOOLCHAIN_ENV: &[&str] = &[
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GOPATH",
    "GOROOT",
    "GOCACHE",
    "GOMODCACHE",
    "JAVA_HOME",
    "NVM_DIR",
    "NODE_PATH",
    "PYTHONPATH",
    "VIRTUAL_ENV",
    "PKG_CONFIG_PATH",
    "CC",
    "CXX",
];

/// 프록시·CA. 도구가 사내망 뒤에서도 받아 오게 한다(도구 환경에만).
pub const NETWORK_ENV: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
];

/// git·gh가 원격에 붙는 데 쓰는 변수(서버가 부르는 `git push`·`gh pr`에만). 에이전트에는 넘기지 않는다.
/// `HOME`(`~/.gitconfig`, `~/.config/gh`)은 화이트리스트에 이미 있다.
pub const GIT_AUTH_ENV: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_CONFIG_GLOBAL",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
];

/// 부모 Claude Code 세션 변수. 환경을 물려받는 자식에게서도 늘 지운다.
pub const SESSION_ENV: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
];

/// 부모 Claude Code 세션 변수인가: [`SESSION_ENV`]와, `CLAUDECODE`·`CLAUDE_CODE_`로 시작하되
/// 인증 변수([`AUTH_ENV`])가 아닌 것. 사람이 적는 통과 목록(단계 `env`)이 이것을 넘기지 않게 한다.
pub fn is_session_var(name: &str) -> bool {
    SESSION_ENV.contains(&name)
        || ((name.starts_with("CLAUDECODE") || name.starts_with("CLAUDE_CODE_"))
            && !AUTH_ENV.contains(&name))
}

/// 이 프로세스의 환경. 빌더에 넘기는 기본 입력이다.
pub fn parent_env() -> std::env::VarsOs {
    std::env::vars_os()
}

/// 부모 변수 중 `keep`이 받는 것만 고른다. UTF-8이 아닌 값은 버린다(예전 `env::var`와 같다).
fn pick<I, K, V>(parent: I, keep: impl Fn(&str) -> bool) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    parent
        .into_iter()
        .filter_map(|(k, v)| {
            let k = k.as_ref().to_str()?;
            if !keep(k) {
                return None;
            }
            Some((k.to_string(), v.as_ref().to_str()?.to_string()))
        })
        .collect()
}

/// 기본값을 채우고 `extra`를 덮어쓴다.
fn finish(
    mut env: BTreeMap<String, String>,
    extra: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    env.entry("LANG".into()).or_insert_with(|| "C.UTF-8".into());
    env.entry("TERM".into()).or_insert_with(|| "dumb".into());
    env.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    env
}

/// 에이전트 환경: 화이트리스트 + 인증 변수 + `extra`.
pub fn child_env<I, K, V>(parent: I, extra: &BTreeMap<String, String>) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    agent_env(parent, true, &[], extra)
}

/// 에이전트 환경의 본체: 화이트리스트 + (`auth`면 인증 변수, 아니면 프록시·CA만) + 적은 이름(`pass`) + `extra`.
/// `pass`는 봇 정의의 `env`와 프리셋 목록이다. 부모 세션 변수는 적어도 넘기지 않는다.
pub fn agent_env<I, K, V>(
    parent: I,
    auth: bool,
    pass: &[String],
    extra: &BTreeMap<String, String>,
) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let env = pick(parent, |k| {
        ENV_WHITELIST.contains(&k)
            || if auth {
                AUTH_ENV.contains(&k)
            } else {
                NETWORK_ENV.contains(&k)
            }
            || (pass.iter().any(|p| p == k) && !is_session_var(k))
    });
    finish(env, extra)
}

/// 도구 환경(단계 명령·커넥터 MCP·`--version`): 화이트리스트 + 빌드 도구 + 네트워크 + `LC_*` + `extra`.
/// 인증 변수는 넘기지 않는다.
pub fn tool_env<I, K, V>(parent: I, extra: &BTreeMap<String, String>) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let env = pick(parent, |k| {
        ENV_WHITELIST.contains(&k)
            || TOOLCHAIN_ENV.contains(&k)
            || NETWORK_ENV.contains(&k)
            || k.starts_with("LC_")
    });
    finish(env, extra)
}

/// git·gh 환경(서버의 PR 열기): 도구 환경 + [`GIT_AUTH_ENV`] + 묻지 않게 하는 값 + `extra`.
/// 에이전트 API 키는 넘기지 않는다. 사람에게 묻는 프롬프트는 끈다(stdin이 없어 멈춘다).
pub fn git_env<I, K, V>(parent: I, extra: &BTreeMap<String, String>) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let parent: Vec<(K, V)> = parent.into_iter().collect();
    let mut more = pick(parent.iter().map(|(k, v)| (k, v)), |k| {
        GIT_AUTH_ENV.contains(&k)
    });
    for (k, v) in [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("NO_COLOR", "1"),
    ] {
        more.insert(k.to_string(), v.to_string());
    }
    more.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    tool_env(parent, &more)
}

/// 환경을 비우고 `env`만 넣은 명령. 새 프로세스 그룹에서 돌고 stdout·stderr는 파이프다.
/// stdin은 부르는 쪽이 고른다(읽을 것이 없는 명령은 `Stdio::null()`로 둬야 멈추지 않는다).
/// 비동기로 쓰려면 `tokio::process::Command::from`으로 감싼다.
pub fn isolated_command<I, S>(
    bin: impl AsRef<OsStr>,
    args: I,
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
    stdin: Stdio,
) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env_clear()
        .envs(env)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // 그룹을 따로 둬 자손(도구 자식)까지 치울 수 있게 한다(S1 7).
        .process_group(0);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    cmd
}

/// 환경을 물려받는 자식에게서 부모 세션 변수만 지운다(서버 띄우기 등).
pub fn scrub_session_env(cmd: &mut Command) -> &mut Command {
    for k in SESSION_ENV {
        cmd.env_remove(k);
    }
    cmd
}

/// 그룹 전체에 신호를 보낸다. 보냈으면 `true`. 이미 없음(ESRCH)은 `false`.
/// 1 이하는 거절한다(`kill(0)`은 우리 그룹, `kill(-1)`은 모든 프로세스다).
pub fn kill_group(pgid: i32, sig: i32) -> bool {
    if pgid <= 1 {
        return false;
    }
    unsafe { libc::kill(-pgid, sig) == 0 }
}

/// 살아 있는가(좀비는 죽은 것으로 본다).
pub fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => !s
            .rsplit(')')
            .next()
            .unwrap_or("")
            .trim_start()
            .starts_with('Z'),
        Err(_) => unsafe { libc::kill(pid, 0) == 0 },
    }
}

/// SIGTERM 뒤 리더를 기다리는 시간. 넘으면 그룹에 SIGKILL.
pub const TERMINATE_GRACE: Duration = Duration::from_secs(5);

/// 프로세스 그룹 지킴이. 드라이버가 terminate 없이 버려져도 그룹 전체를 죽인다.
#[derive(Debug)]
pub struct PgGuard {
    pgid: i32,
    armed: bool,
}

impl PgGuard {
    pub fn new(pid: u32) -> Self {
        Self {
            pgid: pid as i32,
            armed: pid > 0,
        }
    }

    /// 아직 맡고 있으면 그룹에 신호를 보낸다.
    pub fn kill(&self, sig: i32) {
        if self.armed {
            // ESRCH(이미 없음)는 무시한다.
            kill_group(self.pgid, sig);
        }
    }

    /// 리더를 거둔 뒤 부른다(그룹 id가 다른 프로세스로 넘어갈 수 있다).
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }
}

impl Drop for PgGuard {
    fn drop(&mut self) {
        self.kill(libc::SIGKILL);
    }
}

/// SIGTERM → 리더를 [`TERMINATE_GRACE`]만큼 기다림 → 그룹에 SIGKILL. 리더가 먼저 끝났어도 자손까지 치운다.
pub async fn terminate_group(child: &mut Child, guard: &mut PgGuard) {
    guard.kill(libc::SIGTERM);
    let _ = tokio::time::timeout(TERMINATE_GRACE, child.wait()).await;
    guard.kill(libc::SIGKILL);
    let _ = child.wait().await;
    guard.disarm();
}

/// 띄운 직후 초기화가 실패했을 때: 그룹을 바로 죽이고 리더를 거둔다(좀비·고아를 남기지 않는다).
pub async fn kill_group_now(child: &mut Child, guard: &mut PgGuard) {
    guard.kill(libc::SIGKILL);
    let _ = child.wait().await;
    guard.disarm();
}

/// 테스트용 "아무것도 안 하는" 명령. macOS에는 `/bin/false`가 없다.
pub fn dud_cmd() -> String {
    if cfg!(target_os = "macos") {
        "/usr/bin/true".to_string()
    } else {
        "/bin/true".to_string()
    }
}

/// 함께 깔린 실행 파일을 찾는다: 환경변수 → 이 실행 파일 옆 → PATH. 못 찾으면 이름 그대로.
pub fn sibling_bin(env_var: &str, name: &str) -> String {
    find_bin(
        std::env::var_os(env_var),
        std::env::current_exe().ok().as_deref(),
        std::env::var_os("PATH"),
        name,
    )
}

/// [`sibling_bin`]의 본체. 입력을 모두 받아 프로세스 환경을 건드리지 않고 시험한다.
fn find_bin(
    explicit: Option<OsString>,
    exe: Option<&Path>,
    path: Option<OsString>,
    name: &str,
) -> String {
    if let Some(v) = explicit.filter(|v| !v.is_empty()) {
        return v.to_string_lossy().into_owned();
    }
    if let Some(sib) = exe.map(|e| e.with_file_name(name)) {
        if sib.exists() {
            return sib.to_string_lossy().into_owned();
        }
    }
    let dirs: Vec<PathBuf> = path
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for d in dirs {
        let c = d.join(name);
        if is_executable(&c) {
            return c.to_string_lossy().into_owned();
        }
    }
    name.to_string()
}

/// 실행할 수 있는 파일인가(폴더·권한 없는 파일은 아니다).
pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::testkit::TempRoot;
    use tokio::io::{AsyncBufReadExt, BufReader};

    fn parent() -> Vec<(&'static str, &'static str)> {
        vec![
            ("HOME", "/home/u"),
            ("PATH", "/usr/bin"),
            ("ANTHROPIC_API_KEY", "sk-a"),
            ("FOO_API_KEY", "sk-foo"),
            ("CARGO_HOME", "/opt/cargo"),
            ("LC_ALL", "C.UTF-8"),
            ("HTTPS_PROXY", "http://proxy:3128"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_SESSION_ID", "s"),
        ]
    }

    #[test]
    fn session_var_covers_the_prefixes_but_not_auth() {
        for n in [
            "CLAUDECODE",
            "CLAUDECODE_X",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_ENTRYPOINT",
        ] {
            assert!(is_session_var(n), "{n}");
        }
        for n in [
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "ANTHROPIC_API_KEY",
            "CLAUDE",
            "MY_TOKEN",
        ] {
            assert!(!is_session_var(n), "{n}");
        }
    }

    #[test]
    fn child_env_keeps_auth_and_drops_others() {
        let extra: BTreeMap<String, String> = [("JADECODE_X".to_string(), "1".to_string())].into();
        let e = child_env(parent(), &extra);
        assert_eq!(e.get("ANTHROPIC_API_KEY").map(String::as_str), Some("sk-a"));
        assert!(!e.contains_key("FOO_API_KEY"));
        assert!(!e.contains_key("CARGO_HOME"));
        assert!(!e.contains_key("CLAUDECODE"));
        assert!(!e.contains_key("CLAUDE_CODE_SESSION_ID"));
        assert!(e.contains_key("HTTPS_PROXY"));
        assert_eq!(e.get("JADECODE_X").map(String::as_str), Some("1"));
        // 없던 기본값을 채운다.
        assert_eq!(e.get("LANG").map(String::as_str), Some("C.UTF-8"));
        assert_eq!(e.get("TERM").map(String::as_str), Some("dumb"));
    }

    #[test]
    fn acp_env_passes_only_listed_keys() {
        // 일반 ACP·Codex: 인증 변수는 적은 것만, 프록시·CA는 넘긴다.
        let pass = vec![
            "FOO_API_KEY".to_string(),
            "CLAUDECODE".to_string(),
            "MISSING".to_string(),
        ];
        let e = agent_env(parent(), false, &pass, &BTreeMap::new());
        assert_eq!(e.get("FOO_API_KEY").map(String::as_str), Some("sk-foo"));
        assert!(!e.contains_key("ANTHROPIC_API_KEY"));
        assert!(
            !e.contains_key("CLAUDECODE"),
            "세션 변수는 적어도 넘기지 않는다"
        );
        assert!(!e.contains_key("MISSING"));
        assert!(!e.contains_key("CARGO_HOME"));
        assert!(e.contains_key("HTTPS_PROXY"));
        assert!(e.contains_key("PATH"));
        // 인증 변수를 넘기는 종류도 적은 것을 더 받는다.
        let e = agent_env(parent(), true, &pass, &BTreeMap::new());
        assert_eq!(e.get("ANTHROPIC_API_KEY").map(String::as_str), Some("sk-a"));
        assert_eq!(e.get("FOO_API_KEY").map(String::as_str), Some("sk-foo"));
    }

    #[test]
    fn tool_env_keeps_toolchain_and_drops_keys() {
        let e = tool_env(parent(), &BTreeMap::new());
        assert_eq!(e.get("CARGO_HOME").map(String::as_str), Some("/opt/cargo"));
        assert_eq!(e.get("LC_ALL").map(String::as_str), Some("C.UTF-8"));
        assert!(e.contains_key("HTTPS_PROXY"));
        assert!(e.contains_key("PATH"));
        assert!(!e.contains_key("ANTHROPIC_API_KEY"));
        assert!(!e.contains_key("FOO_API_KEY"));
        assert!(!e.contains_key("CLAUDECODE"));
        // 부르는 쪽이 넘긴 것은 그대로 들어간다.
        let extra: BTreeMap<String, String> = [("STAGE".to_string(), "x".to_string())].into();
        assert_eq!(tool_env(parent(), &extra)["STAGE"], "x");
    }

    #[test]
    fn git_env_keeps_git_auth_and_drops_agent_keys() {
        let mut p = parent();
        p.extend([
            ("GH_TOKEN", "ghp_x"),
            ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
            ("GIT_TERMINAL_PROMPT", "1"),
        ]);
        let e = git_env(p, &BTreeMap::new());
        assert_eq!(e.get("GH_TOKEN").map(String::as_str), Some("ghp_x"));
        assert_eq!(
            e.get("SSH_AUTH_SOCK").map(String::as_str),
            Some("/tmp/agent.sock")
        );
        assert_eq!(e["GIT_TERMINAL_PROMPT"], "0", "묻지 않는다");
        assert_eq!(e["GH_PROMPT_DISABLED"], "1");
        assert!(e.contains_key("HOME") && e.contains_key("HTTPS_PROXY"));
        assert!(!e.contains_key("ANTHROPIC_API_KEY"));
        assert!(!e.contains_key("CLAUDECODE"));
        assert!(!e.contains_key("CLAUDE_CODE_SESSION_ID"));
        // 도구·에이전트 환경에는 git 인증이 없다.
        let t = tool_env([("GH_TOKEN", "ghp_x")], &BTreeMap::new());
        assert!(!t.contains_key("GH_TOKEN"));
        let c = child_env([("GH_TOKEN", "ghp_x")], &BTreeMap::new());
        assert!(!c.contains_key("GH_TOKEN"));
    }

    #[test]
    fn isolated_child_sees_only_given_env() {
        let env: BTreeMap<String, String> = [
            (
                "PATH".to_string(),
                std::env::var("PATH").unwrap_or_default(),
            ),
            ("ONLY_ME".to_string(), "yes".to_string()),
        ]
        .into();
        // 부모에 있는 것이 새지 않는지 본다.
        std::env::set_var("JC_SYS_LEAK_API_KEY", "leak");
        let out = isolated_command("env", Vec::<&str>::new(), None, &env, Stdio::null())
            .output()
            .unwrap();
        let got: BTreeMap<String, String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(got, env);
    }

    #[test]
    fn isolated_command_runs_in_cwd_and_own_group() {
        let d = TempRoot::new("jc-sys-cwd");
        let env: BTreeMap<String, String> = [(
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        )]
        .into();
        let child = isolated_command(
            "sh",
            ["-c", "pwd; ps -o pgid= -p $$"],
            Some(d.path()),
            &env,
            Stdio::null(),
        )
        .spawn()
        .unwrap();
        let pid = child.id();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let cwd = std::fs::canonicalize(lines.next().unwrap()).unwrap();
        assert_eq!(cwd, std::fs::canonicalize(d.path()).unwrap());
        if let Some(pgid) = lines.next() {
            assert_eq!(pgid.trim(), pid.to_string());
        }
    }

    #[test]
    fn scrub_removes_session_vars() {
        let mut cmd = Command::new("env");
        cmd.env("CLAUDECODE", "1").env("KEEP", "1");
        scrub_session_env(&mut cmd);
        let envs: BTreeMap<_, _> = cmd.get_envs().collect();
        for k in SESSION_ENV {
            assert_eq!(envs.get(OsStr::new(k)), Some(&None), "{k}");
        }
        assert_eq!(envs.get(OsStr::new("KEEP")), Some(&Some(OsStr::new("1"))));
    }

    /// 그룹 리더로 `sh`를 띄워 첫 줄(백그라운드 자손 pid)을 받는다.
    async fn spawn_group(script: &str) -> (Child, i32) {
        let env: BTreeMap<String, String> = [(
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        )]
        .into();
        let mut cmd = tokio::process::Command::from(isolated_command(
            "sh",
            ["-c", script],
            None,
            &env,
            Stdio::null(),
        ));
        cmd.kill_on_drop(false);
        let mut child = cmd.spawn().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let pid: i32 = out
            .next_line()
            .await
            .unwrap()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        (child, pid)
    }

    async fn wait_dead(pid: i32) -> bool {
        for _ in 0..100 {
            if !pid_alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn kill_group_kills_grandchild() {
        // sh → sh → sleep: 손자까지 같은 그룹이다.
        let (mut child, gc) = spawn_group("sh -c 'sleep 30 & echo $!; wait' & wait").await;
        assert!(pid_alive(gc));
        assert!(kill_group(child.id().unwrap() as i32, libc::SIGKILL));
        let _ = child.wait().await;
        assert!(wait_dead(gc).await, "손자 {gc}이 남았다");
    }

    #[test]
    fn kill_group_refuses_own_and_all() {
        assert!(!kill_group(0, 0));
        assert!(!kill_group(1, 0));
        assert!(!kill_group(-5, 0));
    }

    #[test]
    fn pid_alive_sees_zombie_as_dead() {
        let mut child = Command::new("true").spawn().unwrap();
        let pid = child.id() as i32;
        // 거두기 전(좀비)에도 죽은 것으로 본다.
        for _ in 0..100 {
            if !pid_alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!pid_alive(pid));
        child.wait().unwrap();
        assert!(!pid_alive(pid));
        assert!(pid_alive(std::process::id() as i32));
        assert!(!pid_alive(0));
    }

    #[tokio::test]
    async fn terminate_kills_descendants_after_leader_exit() {
        // 리더(sh)는 바로 끝나고 자손 sleep만 그룹에 남는다.
        let (mut child, bg) = spawn_group("sleep 30 & echo $!").await;
        let mut guard = PgGuard::new(child.id().unwrap());
        let _ = child.wait().await;
        assert!(pid_alive(bg));
        terminate_group(&mut child, &mut guard).await;
        assert!(wait_dead(bg).await, "자손 {bg}이 남았다");
        assert!(!guard.is_armed());
    }

    #[tokio::test]
    async fn kill_group_now_reaps_leader_and_descendants() {
        let (mut child, bg) = spawn_group("sleep 30 & echo $!; exec sleep 30").await;
        let pid = child.id().unwrap();
        let mut guard = PgGuard::new(pid);
        let t = std::time::Instant::now();
        kill_group_now(&mut child, &mut guard).await;
        // SIGTERM 유예 없이 바로 끝난다.
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "리더가 거둬지지 않았다"
        );
        assert!(wait_dead(bg).await, "자손 {bg}이 남았다");
        assert!(!guard.is_armed());
    }

    #[tokio::test]
    async fn dropping_guard_kills_group() {
        let (child, bg) = spawn_group("sleep 30 & echo $!; exec sleep 30").await;
        let pid = child.id().unwrap();
        {
            let _g = PgGuard::new(pid);
        }
        assert!(wait_dead(bg).await, "자손 {bg}이 남았다");
        assert!(wait_dead(pid as i32).await || !pid_alive(pid as i32));
        drop(child);
    }

    fn exe_file(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn find_bin_order_env_then_exe_dir_then_path() {
        let exe_dir = TempRoot::new("jc-sys-exe");
        let path_dir = TempRoot::new("jc-sys-path");
        let exe = exe_dir.path().join("jadecode");
        let sib = exe_file(exe_dir.path(), "tool-x");
        let on_path = exe_file(path_dir.path(), "tool-x");
        let path = Some(std::env::join_paths([path_dir.path()]).unwrap());
        let s = |p: &Path| p.to_string_lossy().into_owned();
        // 1) 환경변수가 이긴다.
        assert_eq!(
            find_bin(Some("/opt/x".into()), Some(&exe), path.clone(), "tool-x"),
            "/opt/x"
        );
        // 빈 값은 없는 것으로 본다.
        assert_eq!(
            find_bin(Some("".into()), Some(&exe), path.clone(), "tool-x"),
            s(&sib)
        );
        // 2) 실행 파일 옆.
        assert_eq!(find_bin(None, Some(&exe), path.clone(), "tool-x"), s(&sib));
        // 3) PATH.
        std::fs::remove_file(&sib).unwrap();
        assert_eq!(
            find_bin(None, Some(&exe), path.clone(), "tool-x"),
            s(&on_path)
        );
        // 실행 권한이 없으면 PATH에서 건너뛴다.
        std::fs::write(&on_path, "").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&on_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        // 4) 못 찾으면 이름 그대로.
        assert_eq!(find_bin(None, Some(&exe), path, "tool-x"), "tool-x");
        assert_eq!(find_bin(None, None, None, "tool-x"), "tool-x");
    }

    #[test]
    fn sibling_bin_reads_env_var_and_exe_dir() {
        std::env::set_var("JC_SYS_TEST_SIBLING_BIN", "/custom/bin");
        assert_eq!(
            sibling_bin("JC_SYS_TEST_SIBLING_BIN", "whatever"),
            "/custom/bin"
        );
        // 실행 파일 옆(시험 바이너리 폴더)에 둔 것을 찾는다.
        let exe = std::env::current_exe().unwrap();
        let name = format!("jc-sys-sib-{}", jc_core::ulid::new_id());
        let p = exe_file(exe.parent().unwrap(), &name);
        let got = sibling_bin("JC_SYS_TEST_SIBLING_UNSET", &name);
        std::fs::remove_file(&p).unwrap();
        assert_eq!(got, p.to_string_lossy());
    }
}
