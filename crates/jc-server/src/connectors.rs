//! 커넥터: 외부 출처(메신저·메일·이슈 트래커 등)를 **MCP 서버**로 붙인다.
//!
//! 출처마다 코드를 짜지 않는다. 커넥터 하나는 "MCP 서버 하나 + 가져오기 도구 + 답장 도구 + 필드 대응"이다.
//! 서버가 MCP 클라이언트가 되어 주기적으로 가져오기 도구를 부르고, 결과를 수집 항목(`intake.add`)으로 넣는다.
//! 카드가 끝난 뒤 사람이 승인한 답장은 답장 도구로 원래 자리(메시지 스레드 등)에 보낸다.
//!
//! 설정은 워크스페이스의 `.jadecode/connectors.toml`(권한 0600)에 둔다. 토큰 같은 비밀이 들어가므로
//! 저장소에 올리지 않는 `.jadecode/` 아래에 둔다.
//!
//! ```toml
//! [[connector]]
//! name = "slack"
//! project = "webapp"            # 수집 항목이 들어갈 프로젝트
//! command = "npx"
//! args = ["-y", "@modelcontextprotocol/server-slack"]
//! env = { SLACK_BOT_TOKEN = "xoxb-…", SLACK_TEAM_ID = "T…" }
//! interval_sec = 60
//! [connector.fetch]
//! tool = "slack_get_channel_history"
//! args = { channel_id = "C…", limit = 30 }
//! items = "messages"            # 결과 JSON에서 목록이 있는 경로(점으로 구분)
//! id = "ts"                     # 항목의 고유 키
//! title = "text"
//! body = "text"
//! from = "user"
//! url = "https://slack.com/archives/C…/p{id_nodot}"   # 템플릿 가능
//! skip_if = "bot_id"            # 이 키가 있는 항목은 건너뛴다(봇 메시지 등)
//! [connector.reply]
//! tool = "slack_reply_to_thread"
//! args = { channel_id = "C…", thread_ts = "{id}", text = "{text}" }
//! ```
//!
//! 프리셋(`preset = "slack"`)을 쓰면 위 내용을 몇 칸(토큰·팀·채널·프로젝트)으로 만들 수 있다.

use anyhow::{anyhow, bail, Context, Result};
use jc_core::proto::Reason;
use jc_driver::sys;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FetchSpec {
    pub tool: String,
    #[serde(default)]
    pub args: Map<String, Value>,
    #[serde(default)]
    pub items: String,
    #[serde(default = "default_id")]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub skip_if: String,
}

fn default_id() -> String {
    "id".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ReplySpec {
    pub tool: String,
    #[serde(default)]
    pub args: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Connector {
    pub name: String,
    pub project: String,
    #[serde(default)]
    pub preset: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_interval")]
    pub interval_sec: u64,
    #[serde(default)]
    pub enabled: Option<bool>,
    pub fetch: FetchSpec,
    #[serde(default)]
    pub reply: Option<ReplySpec>,
}

fn default_interval() -> u64 {
    60
}

impl Connector {
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// 화면·RPC로 내보낼 때 비밀을 가린다: env 값 전부, 비밀처럼 보이는 인자·도구 인자.
    pub fn redacted(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(env) = v.get_mut("env").and_then(|e| e.as_object_mut()) {
            for (_, val) in env.iter_mut() {
                *val = json!(mask(val.as_str().unwrap_or("")));
            }
        }
        if let Some(args) = v.get_mut("args").and_then(|a| a.as_array_mut()) {
            let mut prev_secret = false;
            for a in args.iter_mut() {
                let s = a.as_str().unwrap_or("").to_string();
                if prev_secret && !s.starts_with('-') {
                    *a = json!(mask(&s));
                    prev_secret = false;
                    continue;
                }
                prev_secret = false;
                if s.starts_with('-') {
                    match s.split_once('=') {
                        Some((k, val)) if is_secret_key(k) => {
                            *a = json!(format!("{k}={}", mask(val)))
                        }
                        Some(_) => {}
                        None => prev_secret = is_secret_key(&s),
                    }
                }
            }
        }
        for spec in ["fetch", "reply"] {
            if let Some(args) = v
                .get_mut(spec)
                .and_then(|s| s.get_mut("args"))
                .and_then(|a| a.as_object_mut())
            {
                for (k, val) in args.iter_mut() {
                    if is_secret_key(k) {
                        if let Some(s) = val.as_str() {
                            *val = json!(mask(s));
                        }
                    }
                }
            }
        }
        v
    }
}

/// 비밀 값을 가린다. 글자 단위로 자른다(여러 바이트 글자에서 터지지 않게).
/// 공백을 뗀 길이로 센다(`ellipsize`는 공백을 뗀 뒤 자르므로, 짧은 값이 그대로 보이지 않게).
fn mask(s: &str) -> String {
    let t = s.trim();
    match t.chars().count() {
        0 if s.is_empty() => String::new(),
        0..=8 => "…".to_string(),
        _ => jc_core::text::ellipsize(t, 4),
    }
}

/// 이름이 비밀을 담는 칸처럼 보이는가(`--api-key`, `token`, `SLACK_SECRET` 등).
fn is_secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "authorization",
    ]
    .iter()
    .any(|w| k.contains(w))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnectorsFile {
    #[serde(default)]
    pub connector: Vec<Connector>,
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join(".jadecode/connectors.toml")
}

pub fn load(root: &Path) -> Result<Vec<Connector>> {
    let p = config_path(root);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| p.display().to_string()),
    };
    let f: ConnectorsFile = toml::from_str(&text).with_context(|| p.display().to_string())?;
    Ok(f.connector)
}

pub fn save(root: &Path, list: &[Connector]) -> Result<()> {
    let p = config_path(root);
    std::fs::create_dir_all(p.parent().unwrap())?;
    let text = toml::to_string(&ConnectorsFile {
        connector: list.to_vec(),
    })?;
    // 처음부터 0600으로 만든다(잠깐이라도 남이 읽을 수 있는 틈을 두지 않는다).
    let tmp = p.with_extension(format!(
        "toml.{}.tmp",
        jc_core::ulid::new_id().to_lowercase()
    ));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    {
        use std::io::Write;
        let mut f = o.open(&tmp)?;
        f.write_all(
            format!("# jadecode 커넥터 (비밀 포함, 저장소에 올리지 말 것)\n{text}").as_bytes(),
        )?;
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

/// 프리셋 목록(화면이 입력 칸을 그릴 때 쓴다).
pub fn presets() -> Value {
    json!([
        {
            "preset": "slack",
            "label": "Slack",
            "description": "채널 메시지를 수집하고, 끝난 일의 답장을 그 메시지 스레드에 보낸다.",
            "fields": [
                {"key": "token", "label": "봇 토큰 (xoxb-…)", "secret": true},
                {"key": "team_id", "label": "워크스페이스 ID (T…)"},
                {"key": "channel_id", "label": "채널 ID (C…)"}
            ],
            "requires": "Node.js(npx). 봇 권한: channels:history, chat:write, users:read"
        },
        {
            "preset": "custom",
            "label": "MCP 서버 직접 설정",
            "description": "아무 MCP 서버나 붙인다. 가져오기 도구와 필드 대응을 connectors.toml에 적는다.",
            "fields": [
                {"key": "command", "label": "실행 명령 (예: npx)"},
                {"key": "args", "label": "인자 (공백으로 구분)"},
                {"key": "fetch_tool", "label": "가져오기 도구 이름"}
            ]
        }
    ])
}

/// 프리셋 + 입력값 → 커넥터.
pub fn from_preset(
    preset: &str,
    name: &str,
    project: &str,
    f: &Map<String, Value>,
) -> Result<Connector> {
    let get = |k: &str| {
        f.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    match preset {
        "slack" => {
            let (token, team, channel) = (get("token"), get("team_id"), get("channel_id"));
            if token.is_empty() || channel.is_empty() {
                bail!("Slack 커넥터에는 봇 토큰과 채널 ID가 필요하다");
            }
            let mut env = BTreeMap::new();
            env.insert("SLACK_BOT_TOKEN".into(), token);
            env.insert("SLACK_TEAM_ID".into(), team);
            Ok(Connector {
                name: name.into(),
                project: project.into(),
                preset: "slack".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-slack".into()],
                env,
                interval_sec: 60,
                enabled: Some(true),
                fetch: FetchSpec {
                    tool: "slack_get_channel_history".into(),
                    args: json!({"channel_id": channel, "limit": 30})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                    items: "messages".into(),
                    id: "ts".into(),
                    title: "text".into(),
                    body: "text".into(),
                    from: "user".into(),
                    url: format!("https://slack.com/archives/{channel}/p{{id_nodot}}"),
                    skip_if: "bot_id".into(),
                },
                reply: Some(ReplySpec {
                    tool: "slack_reply_to_thread".into(),
                    args: json!({"channel_id": channel, "thread_ts": "{id}", "text": "{text}"})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                }),
            })
        }
        "custom" => {
            let command = get("command");
            let tool = get("fetch_tool");
            if command.is_empty() || tool.is_empty() {
                bail!("실행 명령과 가져오기 도구 이름이 필요하다");
            }
            Ok(Connector {
                name: name.into(),
                project: project.into(),
                preset: "custom".into(),
                command,
                args: get("args").split_whitespace().map(String::from).collect(),
                env: BTreeMap::new(),
                interval_sec: 120,
                enabled: Some(true),
                fetch: FetchSpec {
                    tool,
                    id: "id".into(),
                    title: "title".into(),
                    body: "body".into(),
                    ..Default::default()
                },
                reply: None,
            })
        }
        other => bail!("모르는 프리셋 {other}"),
    }
}

// ---------- 동기화 상태(메모리) ----------

fn status_map() -> &'static std::sync::Mutex<BTreeMap<String, Value>> {
    static M: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, Value>>> =
        std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// 마지막 동기화 결과를 남긴다.
pub fn record(name: &str, r: &std::result::Result<usize, crate::rpc::Error>) {
    let v = match r {
        Ok(n) => json!({"ok": true, "added": n, "at": jc_core::event::now_ms()}),
        Err(e) => {
            let d = e.data.as_ref();
            json!({"ok": false, "error": e.message, "at": jc_core::event::now_ms(),
                "kind": d.and_then(|d| d.get("kind")), "command": d.and_then(|d| d.get("command"))})
        }
    };
    if let Ok(mut m) = status_map().lock() {
        m.insert(name.to_string(), v);
    }
}

pub fn status_of(name: &str) -> Value {
    status_map()
        .lock()
        .ok()
        .and_then(|m| m.get(name).cloned())
        .unwrap_or(Value::Null)
}

// ---------- 결과 → 항목 ----------

/// 점으로 구분한 경로로 JSON을 따라간다. 빈 경로는 자기 자신.
pub fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(v);
    }
    let mut cur = v;
    for seg in path.split('.') {
        cur = match cur {
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            Value::Object(o) => o.get(seg)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn as_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// `{key}` 자리를 채운다. `vars`에 없는 키는 그대로 둔다.
pub fn fill(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

fn fill_value(v: &Value, vars: &BTreeMap<String, String>) -> Value {
    match v {
        Value::String(s) => json!(fill(s, vars)),
        Value::Array(a) => Value::Array(a.iter().map(|x| fill_value(x, vars)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), fill_value(x, vars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// MCP 도구 결과에서 본문 JSON을 꺼낸다(`structuredContent` 우선, 없으면 첫 텍스트를 JSON으로).
pub fn result_json(result: &Value) -> Value {
    if let Some(s) = result.get("structuredContent") {
        if !s.is_null() {
            return s.clone();
        }
    }
    if let Some(arr) = result["content"].as_array() {
        for c in arr {
            if let Some(t) = c["text"].as_str() {
                if let Ok(v) = serde_json::from_str::<Value>(t) {
                    return v;
                }
                return json!(t);
            }
        }
    }
    result.clone()
}

/// 수집 항목 하나(서버의 `intake.add` 인자 모양).
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub raw_id: String,
    pub title: String,
    pub body: String,
    pub from: String,
    pub url: String,
}

pub fn map_items(c: &Connector, data: &Value) -> Vec<Fetched> {
    let list = match at(data, &c.fetch.items) {
        Some(Value::Array(a)) => a.clone(),
        Some(v @ Value::Object(_)) => vec![v.clone()],
        _ => vec![],
    };
    let mut out = vec![];
    for it in &list {
        if !c.fetch.skip_if.is_empty()
            && at(it, &c.fetch.skip_if)
                .map(|v| !v.is_null())
                .unwrap_or(false)
        {
            continue;
        }
        let raw_id = as_text(at(it, &c.fetch.id));
        if raw_id.is_empty() {
            continue;
        }
        let body = as_text(at(it, &c.fetch.body));
        let mut title = as_text(at(it, &c.fetch.title));
        if title.is_empty() {
            title = body.clone();
        }
        let title = jc_core::text::ellipsize(title.lines().next().unwrap_or(""), 80);
        if title.is_empty() {
            continue;
        }
        let mut vars = BTreeMap::new();
        vars.insert("id".to_string(), raw_id.clone());
        vars.insert("id_nodot".to_string(), raw_id.replace('.', ""));
        let url = if c.fetch.url.contains('{') {
            fill(&c.fetch.url, &vars)
        } else {
            as_text(at(it, &c.fetch.url))
        };
        out.push(Fetched {
            raw_id,
            title,
            body,
            from: as_text(at(it, &c.fetch.from)),
            url,
        });
    }
    out
}

/// 답장 도구 인자.
pub fn reply_args(spec: &ReplySpec, raw_id: &str, text: &str) -> Value {
    let mut vars = BTreeMap::new();
    vars.insert("id".to_string(), raw_id.to_string());
    vars.insert("text".to_string(), text.to_string());
    fill_value(&Value::Object(spec.args.clone()), &vars)
}

// ---------- MCP 클라이언트(stdio) ----------

/// 커넥터 MCP 서버의 환경: 도구 환경 + 커넥터의 `env`. 서버의 API 키·부모 세션 변수는 넘기지 않는다.
pub fn connector_env<I, K, V>(parent: I, c: &Connector) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    sys::tool_env(parent, &c.env)
}

/// MCP 서버 하나와의 세션. 요청마다 프로세스를 띄우고 닫는다(가끔 부르므로 단순한 쪽을 택했다).
/// 서버는 자기 프로세스 그룹에서 돌고, 세션이 끝나면(버려져도) 그룹째 죽는다(`npx`의 자식까지).
pub struct McpSession {
    // 그룹을 먼저 죽이도록 `child`보다 앞에 둔다(필드는 선언 순서로 버려진다).
    group: sys::PgGuard,
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next: u64,
}

/// MCP 서버와 주고받다 난 실패. `kind`는 앱이 글을 고르는 이름이다.
#[derive(Debug)]
pub struct McpFailure {
    pub kind: &'static str,
    msg: String,
}

impl std::fmt::Display for McpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for McpFailure {}

fn mcp_fail(kind: &'static str, msg: String) -> anyhow::Error {
    McpFailure { kind, msg }.into()
}

/// 커넥터 오류의 종류(거절 `data.kind`, 상태의 `kind`). `not_found`(명령 없음)·`permission_denied`·
/// `spawn_failed`·`timeout`·`closed`(답 없이 끝남)·`mcp_error`(서버가 오류로 답함)·
/// `tool_failed`(도구가 실패)·`other`.
pub fn error_kind(e: &anyhow::Error) -> &'static str {
    if let Some(f) = e.chain().find_map(|c| c.downcast_ref::<McpFailure>()) {
        return f.kind;
    }
    match e.chain().find_map(|c| c.downcast_ref::<std::io::Error>()) {
        Some(io) => match io.kind() {
            std::io::ErrorKind::NotFound => "not_found",
            std::io::ErrorKind::PermissionDenied => "permission_denied",
            std::io::ErrorKind::BrokenPipe => "closed",
            _ => "spawn_failed",
        },
        None => "other",
    }
}

/// 커넥터 실패 거절. 메시지는 원인까지, `data`에 종류와 명령(인자는 토큰이 있을 수 있어 뺀다).
pub fn refusal(e: &anyhow::Error, reason: Reason, c: &Connector) -> crate::rpc::Error {
    let mut data = serde_json::Map::new();
    data.insert("kind".into(), json!(error_kind(e)));
    data.insert("command".into(), json!(c.command));
    crate::rpc::Error::refused_with(format!("{e:#}"), reason, data)
}

impl McpSession {
    pub async fn start(c: &Connector) -> Result<Self> {
        Self::start_with(c, &connector_env(sys::parent_env(), c)).await
    }

    /// `env`만 둔 환경에서 띄운다.
    async fn start_with(c: &Connector, env: &BTreeMap<String, String>) -> Result<Self> {
        let mut cmd = tokio::process::Command::from(sys::isolated_command(
            &c.command,
            &c.args,
            None,
            env,
            Stdio::piped(),
        ));
        // stderr는 읽지 않으므로 버린다(파이프가 차서 서버가 멈추지 않게).
        cmd.stderr(Stdio::null()).kill_on_drop(true);
        // 인자에 토큰이 있을 수 있어 오류에는 명령만 남긴다(상태 화면에 보인다).
        let mut child = cmd
            .spawn()
            .with_context(|| format!("MCP 서버를 띄우지 못했다: {}", c.command))?;
        let group = sys::PgGuard::new(child.id().unwrap_or(0));
        let stdin = child.stdin.take().context("stdin")?;
        let stdout = child.stdout.take().context("stdout")?;
        let mut s = Self {
            group,
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            next: 1,
        };
        s.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "jadecode", "version": jc_core::version::VERSION}}),
        )
        .await
        .context("MCP initialize")?;
        s.notify("notifications/initialized", json!({})).await?;
        Ok(s)
    }

    async fn send(&mut self, v: Value) -> Result<()> {
        let mut line = v.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
            .await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        let wait = async {
            loop {
                let line = self
                    .lines
                    .next_line()
                    .await?
                    .ok_or_else(|| mcp_fail("closed", "MCP 서버가 응답 없이 끝났다".into()))?;
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if v.get("id").and_then(|x| x.as_u64()) != Some(id) {
                    continue;
                }
                if let Some(e) = v.get("error") {
                    return Err(mcp_fail(
                        "mcp_error",
                        format!("MCP 오류: {}", e["message"].as_str().unwrap_or("?")),
                    ));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        };
        // npx가 처음 패키지를 받는 시간을 감안해 넉넉히 둔다.
        tokio::time::timeout(Duration::from_secs(90), wait)
            .await
            .map_err(|_| mcp_fail("timeout", format!("MCP 응답 시간 초과({method})")))?
    }

    pub async fn call_tool(&mut self, name: &str, args: Value) -> Result<Value> {
        let r = self
            .request("tools/call", json!({"name": name, "arguments": args}))
            .await?;
        if r["isError"].as_bool() == Some(true) {
            return Err(mcp_fail(
                "tool_failed",
                format!("{name} 실패: {}", as_text(r["content"][0].get("text"))),
            ));
        }
        Ok(r)
    }

    pub async fn tools(&mut self) -> Result<Vec<String>> {
        let r = self.request("tools/list", json!({})).await?;
        Ok(r["tools"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| t["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// 그룹째 죽이고 리더를 거둔다.
    pub async fn close(mut self) {
        sys::kill_group_now(&mut self.child, &mut self.group).await;
    }
}

/// 가져오기 한 번.
pub async fn fetch(c: &Connector) -> Result<Vec<Fetched>> {
    let mut s = McpSession::start(c).await?;
    let r = s
        .call_tool(&c.fetch.tool, Value::Object(c.fetch.args.clone()))
        .await;
    s.close().await;
    Ok(map_items(c, &result_json(&r?)))
}

/// 답장 한 번.
pub async fn reply(c: &Connector, raw_id: &str, text: &str) -> Result<()> {
    let spec = c
        .reply
        .as_ref()
        .ok_or_else(|| anyhow!("{} 커넥터에는 답장 도구가 없다", c.name))?;
    let mut s = McpSession::start(c).await?;
    let r = s
        .call_tool(&spec.tool, reply_args(spec, raw_id, text))
        .await;
    s.close().await;
    r.map(|_| ())
}

/// 연결 시험: 서버가 뜨고 가져오기 도구가 있는지.
pub async fn test(c: &Connector) -> Result<Vec<String>> {
    let mut s = McpSession::start(c).await?;
    let tools = s.tools().await;
    s.close().await;
    let tools = tools?;
    if !tools.iter().any(|t| t == &c.fetch.tool) {
        bail!(
            "가져오기 도구 {}가 없다. 이 서버의 도구: {}",
            c.fetch.tool,
            tools.join(", ")
        );
    }
    Ok(tools)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::testkit::TempRoot;

    fn slack() -> Connector {
        let f = json!({"token":"xoxb-123456789","team_id":"T1","channel_id":"C9"});
        from_preset("slack", "slack", "web", f.as_object().unwrap()).unwrap()
    }

    #[test]
    fn slack_preset_maps_messages() {
        let c = slack();
        let data = json!({"ok": true, "messages": [
            {"ts": "1700000000.000100", "user": "U1", "text": "결제 페이지가 500을 냅니다\n자세한 내용…"},
            {"ts": "1700000001.000200", "user": "U2", "text": "봇 알림", "bot_id": "B1"},
            {"ts": "1700000002.000300", "user": "U3", "text": ""}
        ]});
        let items = map_items(&c, &data);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].raw_id, "1700000000.000100");
        assert_eq!(items[0].title, "결제 페이지가 500을 냅니다");
        // 제목은 첫 줄을 80글자에서 자른다
        let long = json!({"messages": [{"ts": "1", "user": "U", "text": "가".repeat(100)}]});
        assert_eq!(map_items(&c, &long)[0].title, "가".repeat(80) + "…");
        assert_eq!(items[0].from, "U1");
        assert_eq!(
            items[0].url,
            "https://slack.com/archives/C9/p1700000000000100"
        );
        let args = reply_args(c.reply.as_ref().unwrap(), "1700000000.000100", "고쳤습니다");
        assert_eq!(
            args,
            json!({"channel_id":"C9","thread_ts":"1700000000.000100","text":"고쳤습니다"})
        );
    }

    #[test]
    fn result_json_reads_text_content() {
        let r = json!({"content":[{"type":"text","text":"{\"messages\":[]}"}]});
        assert_eq!(result_json(&r), json!({"messages":[]}));
        let r = json!({"structuredContent":{"a":1},"content":[]});
        assert_eq!(result_json(&r), json!({"a":1}));
    }

    #[test]
    fn redaction_handles_multibyte_and_secret_args() {
        let mut c = slack();
        // 여러 바이트 글자: 바이트 4가 글자 경계가 아니어도 터지지 않는다
        c.env.insert("X".into(), "토큰을여기에넣어".repeat(2));
        c.args = vec![
            "-y".into(),
            "server".into(),
            "--api-key".into(),
            "sk-live-abcdefghij".into(),
            "--token=xoxb-123456789".into(),
            "--channel".into(),
            "C1".into(),
        ];
        c.fetch
            .args
            .insert("access_token".into(), json!("secret-value-123"));
        let red = c.redacted();
        assert_eq!(red["env"]["X"], "토큰을여…");
        // 공백으로 길이를 채운 짧은 값도 드러나지 않는다
        assert_eq!(mask("      abc"), "…");
        assert_eq!(mask(""), "");
        let args: Vec<&str> = red["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        assert_eq!(
            args,
            vec![
                "-y",
                "server",
                "--api-key",
                "sk-l…",
                "--token=xoxb…",
                "--channel",
                "C1"
            ]
        );
        assert_eq!(red["fetch"]["args"]["access_token"], "secr…");
        assert_eq!(
            red["fetch"]["args"]["channel_id"],
            c.fetch.args["channel_id"]
        );
        let s = red.to_string();
        assert!(!s.contains("sk-live-abcdefghij") && !s.contains("secret-value-123"));
    }

    #[test]
    fn redacts_secrets_and_roundtrips() {
        let c = slack();
        let red = c.redacted();
        assert_eq!(red["env"]["SLACK_BOT_TOKEN"], "xoxb…");
        let tmp = TempRoot::new("jcconn");
        let dir = tmp.path();
        save(dir, std::slice::from_ref(&c)).unwrap();
        assert_eq!(load(dir).unwrap(), vec![c]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(config_path(dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o600);
        }
    }

    #[test]
    fn path_lookup() {
        let v = json!({"a":{"b":[{"c":1}]}});
        assert_eq!(at(&v, "a.b.0.c"), Some(&json!(1)));
        assert_eq!(at(&v, "a.x"), None);
    }

    /// 실제 MCP 서버처럼 도는 작은 파이썬 스크립트. `env` 도구는 받은 환경을 돌려준다.
    /// python3이 없으면 `None`.
    fn fake_server(tmp: &TempRoot) -> Option<Connector> {
        let script = tmp.path().join("fake.py");
        std::fs::write(
            &script,
            r#"import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    meth = m["method"]
    if meth == "initialize":
        r = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "fake"}}
    elif meth == "tools/list":
        r = {"tools": [{"name": "list_items"}, {"name": "reply"}]}
    elif meth == "tools/call" and m["params"]["name"] == "list_items":
        r = {"content": [{"type": "text", "text": json.dumps({"items": [{"id": "7", "title": "hello", "body": "b"}]})}]}
    elif meth == "tools/call" and m["params"]["name"] == "env":
        import os
        r = {"content": [{"type": "text", "text": json.dumps(dict(os.environ))}]}
    else:
        r = {"content": [{"type": "text", "text": "ok " + m["params"]["arguments"]["text"]}]}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#,
        )
        .unwrap();
        if std::process::Command::new("python3")
            .arg("-V")
            .output()
            .is_err()
        {
            return None;
        }
        Some(Connector {
            name: "fake".into(),
            project: "p".into(),
            command: "python3".into(),
            args: vec![script.display().to_string()],
            fetch: FetchSpec {
                tool: "list_items".into(),
                items: "items".into(),
                id: "id".into(),
                title: "title".into(),
                body: "body".into(),
                ..Default::default()
            },
            reply: Some(ReplySpec {
                tool: "reply".into(),
                args: json!({"text": "{text}"}).as_object().cloned().unwrap(),
            }),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn talks_to_stdio_mcp_server() {
        let tmp = TempRoot::new("jcmcp");
        let Some(c) = fake_server(&tmp) else {
            return;
        };
        assert_eq!(test(&c).await.unwrap(), vec!["list_items", "reply"]);
        let items = fetch(&c).await.unwrap();
        assert_eq!(items[0].raw_id, "7");
        assert_eq!(items[0].title, "hello");
        reply(&c, "7", "done").await.unwrap();
    }

    /// 커넥터 서버는 화이트리스트 변수와 커넥터의 `env`만 본다(서버의 API 키·세션 변수는 없다).
    #[tokio::test]
    async fn mcp_server_sees_only_whitelisted_env() {
        let tmp = TempRoot::new("jcmcp");
        let Some(mut c) = fake_server(&tmp) else {
            return;
        };
        c.env.insert("CONN_TOKEN".into(), "c-1".into());
        let seen = |env: &BTreeMap<String, String>| {
            let c = c.clone();
            let env = env.clone();
            async move {
                let mut s = McpSession::start_with(&c, &env).await.unwrap();
                let r = s.call_tool("env", json!({})).await.unwrap();
                s.close().await;
                result_json(&r)
            }
        };
        let allowed = |k: &str| {
            sys::ENV_WHITELIST.contains(&k)
                || sys::TOOLCHAIN_ENV.contains(&k)
                || sys::NETWORK_ENV.contains(&k)
                || k.starts_with("LC_")
                || k == "CONN_TOKEN"
        };
        // 부모에 키·세션 변수가 있어도 넘어가지 않는다.
        let parent = vec![
            (
                "PATH".to_string(),
                std::env::var("PATH").unwrap_or_default(),
            ),
            ("ANTHROPIC_API_KEY".to_string(), "sk-secret".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
            ("FOO".to_string(), "bar".to_string()),
        ];
        let got = seen(&connector_env(parent, &c)).await;
        assert_eq!(got["CONN_TOKEN"], "c-1", "{got}");
        for k in ["ANTHROPIC_API_KEY", "CLAUDECODE", "FOO"] {
            assert!(got.get(k).is_none(), "{k}: {got}");
        }
        // 실제 서버 환경(`cargo test`가 CARGO_PKG_* 등을 넣는다)도 걸러진다.
        let got = seen(&connector_env(sys::parent_env(), &c)).await;
        for k in got.as_object().unwrap().keys() {
            assert!(allowed(k), "{k} leaked: {got}");
        }
        assert_eq!(got["CONN_TOKEN"], "c-1");
    }

    /// 세션을 닫으면 서버가 띄운 자손까지 죽는다(그룹째).
    #[tokio::test]
    async fn close_kills_the_server_group() {
        let tmp = TempRoot::new("jcmcp");
        let pidfile = tmp.path().join("bg.pid");
        // 자손 하나를 남기고, 초기화에 답한 뒤 멈춰 있는 서버.
        let c = Connector {
            name: "g".into(),
            command: "sh".into(),
            args: vec![
                "-c".into(),
                format!(
                    "sleep 300 & echo $! > {}; read l; \
                     echo '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{}}}}'; sleep 300",
                    pidfile.display()
                ),
            ],
            ..Default::default()
        };
        let s = McpSession::start(&c).await.unwrap();
        let bg: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(sys::pid_alive(bg));
        s.close().await;
        let t0 = std::time::Instant::now();
        while sys::pid_alive(bg) && t0.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!sys::pid_alive(bg), "grandchild {bg} survived close");
    }

    /// 실패에는 앱이 글을 고를 종류가 붙는다(명령 없음·답 없이 끝남).
    #[tokio::test]
    async fn failures_carry_a_kind() {
        let missing = Connector {
            name: "m".into(),
            command: "jc-no-such-mcp-server".into(),
            ..Default::default()
        };
        let e = test(&missing).await.unwrap_err();
        assert_eq!(error_kind(&e), "not_found", "{e:#}");
        let r = refusal(&e, Reason::TestFailed, &missing);
        let d = r.data.unwrap();
        assert_eq!(d["kind"], "not_found");
        assert_eq!(d["command"], "jc-no-such-mcp-server");

        let quiet = Connector {
            name: "q".into(),
            command: "sh".into(),
            args: vec!["-c".into(), "read l; exit 0".into()],
            ..Default::default()
        };
        let e = test(&quiet).await.unwrap_err();
        assert_eq!(error_kind(&e), "closed", "{e:#}");
        assert_eq!(error_kind(&anyhow!("x")), "other");
    }
}
