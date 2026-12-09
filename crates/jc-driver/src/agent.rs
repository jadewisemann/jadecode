//! 에이전트 백엔드 선택과 공통 인터페이스.
//!
//! 실측(2026-11-11)으로 확인한 실제 지원 범위:
//!
//! | 에이전트 | 구동 방식 | 구조화 실행 | MCP 도구 | 파일 쓰기 |
//! |---|---|---|---|---|
//! | Claude Code | `claude -p --input-format stream-json` | 있음(자체) | 있음 | 자기 도구 |
//! | OpenCode | `opencode acp` (ACP) | 있음(ACP) | ACP `mcpServers` | 클라이언트 fs |
//! | omp | `omp acp` (ACP) | 있음(ACP) | ACP `mcpServers` | 클라이언트 fs |
//! | pi | `pi --mode rpc` (JSONL RPC) | 있음(자체 RPC) | **없음** → 확장으로 도구 주입 | 자기 도구 |
//! | Codex | `codex-acp` (ACP 어댑터, 실기 미확인) | 있음(ACP) | ACP `mcpServers` | 자기 도구 |
//! | 일반 ACP | 봇 정의의 `command` | 있음(ACP) | ACP `mcpServers` | 에이전트에 따라 |
//!
//! 모두 "한 프로세스에 여러 턴"이 된다. Claude만 프로토콜이 다르고, OpenCode·omp·Codex·일반 ACP는
//! ACP로 같으며, pi는 자체 RPC라 별도 구현이 필요하다. ACP 쪽은 모두 명령(argv) 하나로 띄운다.
//! OpenCode·omp·Codex는 그 명령의 기본값(프리셋)이고, 봇 정의의 `command`로 바꿀 수 있다.

use crate::spec::BotSpec;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentKind {
    /// Claude Code `claude -p` stream-json (S1~S4 실측)
    Claude,
    /// OpenCode ACP (`opencode acp`)
    OpenCode,
    /// omp ACP (`omp acp`)
    Omp,
    /// pi RPC (`pi --mode rpc`)
    Pi,
    /// Codex ACP 어댑터(`codex-acp`). 일반 ACP의 프리셋이다.
    Codex,
    /// 일반 ACP 에이전트. 봇 정의의 `command`로 띄운다.
    Acp,
}

/// Codex ACP 어댑터의 npm 패키지. 설치 안내에 쓴다.
pub const CODEX_ACP_PACKAGE: &str = "@agentclientprotocol/codex-acp";

impl AgentKind {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claude_code" => AgentKind::Claude,
            "opencode" | "open-code" | "oc" => AgentKind::OpenCode,
            "omp" => AgentKind::Omp,
            "pi" => AgentKind::Pi,
            "codex" | "codex-acp" => AgentKind::Codex,
            "acp" => AgentKind::Acp,
            other => bail!("unknown agent {other:?} (claude|opencode|omp|pi|codex|acp)"),
        })
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::OpenCode => "opencode",
            AgentKind::Omp => "omp",
            AgentKind::Pi => "pi",
            AgentKind::Codex => "codex",
            AgentKind::Acp => "acp",
        }
    }

    /// 기본 실행 파일 이름. 일반 ACP는 봇 정의가 정하므로 없다.
    pub fn default_bin(&self) -> Option<&'static str> {
        match self {
            AgentKind::Claude => Some("claude"),
            AgentKind::OpenCode => Some("opencode"),
            AgentKind::Omp => Some("omp"),
            AgentKind::Pi => Some("pi"),
            AgentKind::Codex => Some("codex-acp"),
            AgentKind::Acp => None,
        }
    }

    /// ACP 프리셋 명령(argv). 봇 정의의 `command`가 있으면 그것을 쓴다.
    pub fn preset_command(&self) -> Option<&'static [&'static str]> {
        match self {
            AgentKind::OpenCode => Some(&["opencode", "acp"]),
            AgentKind::Omp => Some(&["omp", "acp"]),
            AgentKind::Codex => Some(&["codex-acp"]),
            _ => None,
        }
    }

    /// 프리셋이 서버 환경에서 넘기는 변수 이름(인증 포함). 일반 ACP는 없다.
    pub fn preset_env(&self) -> &'static [&'static str] {
        match self {
            // codex-acp 안내: CODEX_API_KEY가 OPENAI_API_KEY보다 먼저다. 로그인 정보는 CODEX_HOME(기본 ~/.codex).
            AgentKind::Codex => &["CODEX_API_KEY", "OPENAI_API_KEY", "CODEX_HOME"],
            _ => &[],
        }
    }

    /// 자식 환경에 인증 변수 목록(`sys::AUTH_ENV`)을 통째로 넘기는가.
    /// Codex·일반 ACP는 넘기지 않는다(프리셋과 봇 정의의 `env`에 적은 것만).
    pub fn passes_auth_env(&self) -> bool {
        !matches!(self, AgentKind::Codex | AgentKind::Acp)
    }

    /// 전송 방식.
    pub fn protocol(&self) -> Protocol {
        match self {
            AgentKind::Claude => Protocol::ClaudeStreamJson,
            AgentKind::OpenCode | AgentKind::Omp | AgentKind::Codex | AgentKind::Acp => {
                Protocol::Acp
            }
            AgentKind::Pi => Protocol::PiRpc,
        }
    }

    /// 구조화된 MCP 도구를 줄 수 있는가(pi는 확장으로 대신한다).
    pub fn supports_mcp(&self) -> bool {
        !matches!(self, AgentKind::Pi)
    }

    /// 파일 쓰기를 클라이언트가 대신 하는가(OpenCode·omp는 클라이언트 fs).
    /// Codex는 자기 도구로 쓴다. 일반 ACP는 에이전트에 따라 다르므로 장담하지 않는다.
    pub fn client_writes_files(&self) -> bool {
        matches!(self, AgentKind::OpenCode | AgentKind::Omp)
    }

    /// 실행 파일이 정해진 종류(`agents.list`가 하나씩 본다). 일반 ACP는 봇마다 따로 본다.
    pub fn all() -> &'static [AgentKind] {
        &[
            AgentKind::Claude,
            AgentKind::OpenCode,
            AgentKind::Omp,
            AgentKind::Pi,
            AgentKind::Codex,
        ]
    }
}

/// ACP 에이전트를 띄울 명령과 넘길 환경 이름.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpLaunch {
    pub program: String,
    pub args: Vec<String>,
    /// 서버 환경에서 넘길 변수 이름(값은 서버 환경에서 읽는다).
    pub env: Vec<String>,
    /// 화면에 보일 이름(봇 정의의 `agent_name`).
    pub name: Option<String>,
}

impl AcpLaunch {
    /// 봇 정의와 실제로 띄울 종류로 명령을 정한다. 봇의 `command`·`env`·`agent_name`은
    /// 봇이 적은 종류로 띄울 때만 쓴다(`--agent codex`로 바꾸면 프리셋). `bin`은 프로그램만 바꾼다.
    pub fn resolve(kind: AgentKind, bot: &BotSpec, bin: Option<&str>) -> Result<Self> {
        let own = bot_kind(bot) == Some(kind);
        let mut argv: Vec<String> = if own && !bot.command.is_empty() {
            bot.command.clone()
        } else if let Some(p) = kind.preset_command() {
            p.iter().map(|s| s.to_string()).collect()
        } else if kind == AgentKind::Acp {
            bail!(
                "agent = \"acp\"에는 봇 정의(bot.toml)의 command = [\"실행 파일\", \"인자\", ...]가 필요하다"
            );
        } else {
            bail!("{}는 ACP 에이전트가 아니다", kind.as_str());
        };
        if let Some(b) = bin.filter(|b| !b.is_empty()) {
            argv[0] = b.to_string();
        }
        let program = argv.remove(0);
        Ok(Self {
            program,
            args: argv,
            env: pass_env(kind, bot),
            name: if own { bot.agent_name.clone() } else { None },
        })
    }
}

/// 봇 정의가 적은 종류(알 수 없는 이름이면 `None`).
fn bot_kind(bot: &BotSpec) -> Option<AgentKind> {
    AgentKind::parse(&bot.agent).ok()
}

/// 서버 환경에서 넘길 변수 이름: 프리셋 목록 + 봇 정의의 `env`(봇이 적은 종류로 띄울 때만).
pub fn pass_env(kind: AgentKind, bot: &BotSpec) -> Vec<String> {
    let mut env: Vec<String> = kind.preset_env().iter().map(|s| s.to_string()).collect();
    if bot_kind(bot) == Some(kind) {
        for n in &bot.env {
            if !env.contains(n) {
                env.push(n.clone());
            }
        }
    }
    env
}

/// 프로그램을 찾는다: 절대 경로는 그대로, 이름은 `path`(PATH 값)에서.
/// 상대 경로(`./x`, `bin/x`)는 작업 폴더에 따라 뜻이 달라지므로 받지 않는다.
pub fn find_program(program: &str, path: Option<OsString>) -> Result<PathBuf> {
    let p = Path::new(program);
    if p.is_absolute() {
        if !crate::sys::is_executable(p) {
            bail!("{program} 실행 파일을 찾을 수 없다(없거나 실행 권한이 없다)");
        }
        return Ok(p.to_path_buf());
    }
    if program.contains('/') {
        bail!("command의 실행 파일은 절대 경로나 PATH에 있는 이름이어야 한다: {program}");
    }
    let dirs: Vec<PathBuf> = path
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    dirs.iter()
        .map(|d| d.join(program))
        .find(|c| crate::sys::is_executable(c))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{program} 실행 파일을 찾을 수 없다. PATH에 있는지 확인하라(agents.list로 상태를 볼 수 있다)."
            )
        })
}

/// 환경 변수 이름으로 쓸 수 있는가: `[A-Za-z_][A-Za-z0-9_]*`.
fn env_name_ok(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// 봇 정의의 에이전트 칸(`agent`·`command`·`env`·`agent_name`)을 확인한다.
/// `kind`는 실제로 띄울 종류(`--agent`로 바꿨으면 그것), `path`는 서버의 PATH 값.
pub fn check_bot(kind: AgentKind, bot: &BotSpec, path: Option<OsString>) -> Result<()> {
    let own = bot_kind(bot);
    if !bot.command.is_empty() && own.map(|k| k.protocol()) != Some(Protocol::Acp) {
        bail!(
            "command는 ACP 에이전트(acp·codex·opencode·omp)에만 쓴다: agent = {:?}",
            bot.agent
        );
    }
    if bot.command.iter().any(|a| a.contains('\0')) {
        bail!("command에 NUL 문자가 있다");
    }
    if bot.command.first().is_some_and(|p| p.trim().is_empty()) {
        bail!("command의 첫 칸(실행 파일)이 비었다");
    }
    for n in &bot.env {
        if !env_name_ok(n) {
            bail!("env 항목은 변수 이름이어야 한다(값은 서버 환경에서 읽는다): {n:?}");
        }
        if crate::sys::is_session_var(n) {
            bail!("env: 세션 변수 {n}는 넘길 수 없다");
        }
    }
    if let Some(name) = &bot.agent_name {
        if name.trim().is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control)
        {
            bail!("agent_name은 64자 이내의 한 줄 이름이어야 한다: {name:?}");
        }
    }
    if kind.protocol() == Protocol::Acp {
        let launch = AcpLaunch::resolve(kind, bot, bot.bin.as_deref())?;
        // 사람이 적은 명령은 여기서 찾는다. 프리셋이 없으면 띄울 때 not_found로 알린다.
        if own == Some(kind) && !bot.command.is_empty() && bot.bin.is_none() {
            find_program(&launch.program, path)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    ClaudeStreamJson,
    Acp,
    PiRpc,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::ClaudeStreamJson => "claude-stream-json",
            Protocol::Acp => "acp",
            Protocol::PiRpc => "pi-rpc",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::testkit::TempRoot;

    #[test]
    fn parses_aliases() {
        assert_eq!(AgentKind::parse("claude").unwrap(), AgentKind::Claude);
        assert_eq!(AgentKind::parse("OpenCode").unwrap(), AgentKind::OpenCode);
        assert_eq!(AgentKind::parse("omp").unwrap(), AgentKind::Omp);
        assert_eq!(AgentKind::parse("pi").unwrap(), AgentKind::Pi);
        assert_eq!(AgentKind::parse("codex").unwrap(), AgentKind::Codex);
        assert_eq!(AgentKind::parse("codex-acp").unwrap(), AgentKind::Codex);
        assert_eq!(AgentKind::parse("ACP").unwrap(), AgentKind::Acp);
        assert!(AgentKind::parse("gemini").is_err());
        for k in AgentKind::all().iter().chain([&AgentKind::Acp]) {
            assert_eq!(AgentKind::parse(k.as_str()).unwrap(), *k);
        }
    }

    #[test]
    fn protocols_and_capabilities() {
        assert_eq!(AgentKind::Claude.protocol(), Protocol::ClaudeStreamJson);
        assert_eq!(AgentKind::OpenCode.protocol(), Protocol::Acp);
        assert_eq!(AgentKind::Omp.protocol(), Protocol::Acp);
        assert_eq!(AgentKind::Codex.protocol(), Protocol::Acp);
        assert_eq!(AgentKind::Acp.protocol(), Protocol::Acp);
        assert_eq!(AgentKind::Pi.protocol(), Protocol::PiRpc);
        assert!(!AgentKind::Pi.supports_mcp());
        assert!(AgentKind::Omp.supports_mcp());
        assert!(AgentKind::Codex.supports_mcp());
        assert!(AgentKind::Acp.supports_mcp());
        assert!(AgentKind::OpenCode.client_writes_files());
        assert!(!AgentKind::Claude.client_writes_files());
        assert!(!AgentKind::Codex.client_writes_files());
        assert!(!AgentKind::Acp.client_writes_files());
        // 일반 ACP는 실행 파일이 봇마다 달라 목록에 없다.
        assert!(!AgentKind::all().contains(&AgentKind::Acp));
        assert!(AgentKind::all().contains(&AgentKind::Codex));
        assert_eq!(AgentKind::Acp.default_bin(), None);
        // 인증 변수를 통째로 넘기지 않는 종류.
        assert!(AgentKind::OpenCode.passes_auth_env());
        assert!(!AgentKind::Codex.passes_auth_env());
        assert!(!AgentKind::Acp.passes_auth_env());
    }

    fn bot(toml_text: &str) -> BotSpec {
        toml::from_str(toml_text).unwrap()
    }

    #[test]
    fn bot_toml_reads_acp_fields() {
        let b = bot(r#"name = "gem"
agent = "acp"
agent_name = "Gemini CLI"
command = ["gemini", "--experimental-acp"]
env = ["GEMINI_API_KEY"]
"#);
        assert_eq!(b.command, ["gemini", "--experimental-acp"]);
        assert_eq!(b.env, ["GEMINI_API_KEY"]);
        assert_eq!(b.agent_name.as_deref(), Some("Gemini CLI"));
        // 새 칸이 없는 옛 봇 정의도 그대로 읽힌다.
        let old = bot("name = \"w\"\nagent = \"omp\"\n");
        assert!(old.command.is_empty() && old.env.is_empty() && old.agent_name.is_none());
    }

    #[test]
    fn generic_acp_uses_bot_command() {
        let b = bot(r#"name = "gem"
agent = "acp"
agent_name = "Gemini CLI"
command = ["gemini", "--experimental-acp", "--yolo"]
env = ["GEMINI_API_KEY"]
"#);
        let l = AcpLaunch::resolve(AgentKind::Acp, &b, None).unwrap();
        assert_eq!(l.program, "gemini");
        assert_eq!(l.args, ["--experimental-acp", "--yolo"]);
        assert_eq!(l.env, ["GEMINI_API_KEY"]);
        assert_eq!(l.name.as_deref(), Some("Gemini CLI"));
        // bin은 프로그램만 바꾼다.
        let l = AcpLaunch::resolve(AgentKind::Acp, &b, Some("/opt/gemini")).unwrap();
        assert_eq!(l.program, "/opt/gemini");
        assert_eq!(l.args.len(), 2);
    }

    #[test]
    fn generic_acp_without_command_is_an_error() {
        let b = bot("name = \"x\"\nagent = \"acp\"\n");
        let e = AcpLaunch::resolve(AgentKind::Acp, &b, None).unwrap_err();
        assert!(e.to_string().contains("command"), "{e}");
        // 다른 봇을 `--agent acp`로 바꿔도 명령이 없다.
        let c = bot("name = \"x\"\nagent = \"claude\"\n");
        assert!(AcpLaunch::resolve(AgentKind::Acp, &c, None).is_err());
        assert!(check_bot(AgentKind::Acp, &c, None).is_err());
    }

    #[test]
    fn codex_preset_expands_and_can_be_overridden() {
        let b = bot("name = \"cx\"\nagent = \"codex\"\n");
        let l = AcpLaunch::resolve(AgentKind::Codex, &b, None).unwrap();
        assert_eq!(l.program, "codex-acp");
        assert!(l.args.is_empty());
        assert_eq!(l.env, ["CODEX_API_KEY", "OPENAI_API_KEY", "CODEX_HOME"]);
        // npx로 바꾸고 변수를 더 넘긴다.
        let b = bot(r#"name = "cx"
agent = "codex"
command = ["npx", "-y", "@agentclientprotocol/codex-acp"]
env = ["NO_BROWSER", "OPENAI_API_KEY"]
"#);
        let l = AcpLaunch::resolve(AgentKind::Codex, &b, None).unwrap();
        assert_eq!(l.program, "npx");
        assert_eq!(l.args, ["-y", CODEX_ACP_PACKAGE]);
        assert_eq!(
            l.env,
            [
                "CODEX_API_KEY",
                "OPENAI_API_KEY",
                "CODEX_HOME",
                "NO_BROWSER"
            ]
        );
        // 다른 종류의 봇을 `--agent codex`로 띄우면 봇의 명령·변수는 쓰지 않는다.
        let g = bot(r#"name = "gem"
agent = "acp"
command = ["gemini", "--experimental-acp"]
env = ["GEMINI_API_KEY"]
"#);
        let l = AcpLaunch::resolve(AgentKind::Codex, &g, None).unwrap();
        assert_eq!(l.program, "codex-acp");
        assert!(!l.env.contains(&"GEMINI_API_KEY".to_string()));
        // 옛 프리셋도 같은 길이다.
        let o = bot("name = \"o\"\nagent = \"omp\"\n");
        let l = AcpLaunch::resolve(AgentKind::Omp, &o, Some("/x/omp")).unwrap();
        assert_eq!(
            (l.program.as_str(), l.args.as_slice()),
            ("/x/omp", &["acp".to_string()][..])
        );
    }

    /// 실행 파일 하나를 둔 PATH.
    fn path_with(name: &str) -> (TempRoot, OsString) {
        let t = TempRoot::new("jc-acp-path");
        let d = t.to_path_buf();
        let p = d.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        (t, d.into_os_string())
    }

    #[test]
    fn check_finds_program_on_path() {
        let (_t, path) = path_with("my-acp");
        let ok = bot("name = \"a\"\nagent = \"acp\"\ncommand = [\"my-acp\", \"--stdio\"]\n");
        check_bot(AgentKind::Acp, &ok, Some(path.clone())).unwrap();
        let missing = bot("name = \"a\"\nagent = \"acp\"\ncommand = [\"nope-acp\"]\n");
        let e = check_bot(AgentKind::Acp, &missing, Some(path.clone())).unwrap_err();
        // 서버가 not_found로 가르는 글.
        assert!(e.to_string().contains("실행 파일을 찾을 수 없다"), "{e}");
        let rel = bot("name = \"a\"\nagent = \"acp\"\ncommand = [\"./my-acp\"]\n");
        let e = check_bot(AgentKind::Acp, &rel, Some(path.clone())).unwrap_err();
        assert!(e.to_string().contains("절대 경로"), "{e}");
        let abs = bot("name = \"a\"\nagent = \"acp\"\ncommand = [\"/definitely/missing/acp\"]\n");
        assert!(check_bot(AgentKind::Acp, &abs, Some(path.clone())).is_err());
        // 프리셋은 설치 여부를 여기서 보지 않는다(띄울 때 not_found).
        let cx = bot("name = \"c\"\nagent = \"codex\"\n");
        check_bot(AgentKind::Codex, &cx, Some(path)).unwrap();
    }

    #[test]
    fn check_rejects_bad_fields() {
        let cases = [
            ("agent = \"acp\"\ncommand = []\n", "command"),
            ("agent = \"acp\"\ncommand = [\"\"]\n", "비었다"),
            ("agent = \"acp\"\ncommand = [\" \", \"x\"]\n", "비었다"),
            (
                "agent = \"claude\"\ncommand = [\"claude\"]\n",
                "ACP 에이전트",
            ),
            ("agent = \"pi\"\ncommand = [\"pi\"]\n", "ACP 에이전트"),
            ("agent = \"codex\"\nenv = [\"A=B\"]\n", "변수 이름"),
            ("agent = \"codex\"\nenv = [\"\"]\n", "변수 이름"),
            ("agent = \"codex\"\nenv = [\"CLAUDECODE\"]\n", "세션 변수"),
            (
                "agent = \"codex\"\nenv = [\"CLAUDE_CODE_SESSION_ID\"]\n",
                "세션 변수",
            ),
            ("agent = \"codex\"\nagent_name = \"\"\n", "agent_name"),
            ("agent = \"codex\"\nagent_name = \"a\\nb\"\n", "agent_name"),
        ];
        for (body, want) in cases {
            let b = bot(&format!("name = \"x\"\n{body}"));
            let kind = AgentKind::parse(&b.agent).unwrap();
            let e = check_bot(kind, &b, None).unwrap_err().to_string();
            assert!(e.contains(want), "{body:?}: {e}");
        }
        // 인증 변수는 적으면 넘긴다(적은 것만).
        let b = bot("name = \"x\"\nagent = \"codex\"\nenv = [\"ANTHROPIC_API_KEY\", \"_X1\"]\n");
        check_bot(AgentKind::Codex, &b, None).unwrap();
    }
}
