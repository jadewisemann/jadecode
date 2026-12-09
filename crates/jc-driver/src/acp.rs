//! ACP(Agent Client Protocol) 클라이언트. OpenCode·omp가 이 프로토콜을 쓴다.
//!
//! 흐름: `initialize` → `session/new` → `session/prompt`.
//! 클라이언트(우리)가 해야 하는 일:
//! - `session/request_permission`에 답한다(권한 게이트 → 여기서 사람/정책).
//! - `fs/read_text_file`·`fs/write_text_file`을 처리한다(ACP 에이전트는 파일을 직접 만지지 않는다).
//! - `session/update`를 `DriverEvent`로 옮긴다.
//!
//! 쓰기는 쓰기 태스크 하나가 소유하고, 요청은 채널로 보낸다.

use crate::proc::{kill_group_now, spawn_stderr_drain, terminate_group, DriverState, PgGuard};
use crate::stream::{AssistantBlock, DriverEvent, Usage};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone)]
pub struct AcpPermission {
    pub title: String,
    pub tool_kind: String,
    pub tool_call: Value,
    pub options: Vec<Value>,
}

pub type PermissionFn =
    Arc<dyn Fn(AcpPermission) -> oneshot::Receiver<(bool, String)> + Send + Sync>;
pub type FileEventFn = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// ACP 클라이언트 쪽 콜백 묶음.
#[derive(Clone)]
pub struct AcpHost {
    pub root: PathBuf,
    pub add_dirs: Vec<PathBuf>,
    pub permission: PermissionFn,
    /// 파일 쓰기 결과(`path`, 성공 여부).
    pub on_file: FileEventFn,
}

/// 요청 id → 응답 대기자. 읽기 태스크가 끝나면 닫고 남은 대기자를 모두 깨운다.
#[derive(Default)]
struct PendingMap {
    closed: bool,
    map: HashMap<u64, oneshot::Sender<Value>>,
}

type Pending = Arc<tokio::sync::Mutex<PendingMap>>;

pub struct AcpDriver {
    child: Child,
    pub pid: u32,
    pub session_id: String,
    pub agent_info: Value,
    req_tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<DriverEvent>,
    reader: Option<tokio::task::JoinHandle<()>>,
    writer: Option<tokio::task::JoinHandle<()>>,
    stderr: Option<tokio::task::JoinHandle<()>>,
    pub stderr_path: PathBuf,
    guard: PgGuard,
    next_id: u64,
    /// 요청 id → 응답 대기자. 읽기 태스크가 응답을 받아 여기로 보낸다.
    pending: Pending,
    /// 턴 끝(Result)을 넣는 통로. 약한 참조라 프로세스가 끝나면 `next_event`가 `None`을 낸다.
    ev_weak: mpsc::WeakSender<DriverEvent>,
}

impl AcpDriver {
    /// 띄우고 `initialize` + `session/new`까지 끝낸다.
    pub async fn spawn(
        bin: &str,
        args: &[String],
        cwd: &Path,
        env: &BTreeMap<String, String>,
        host: AcpHost,
        mcp_servers: Value,
        stderr_path: PathBuf,
    ) -> Result<Self> {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        unsafe {
            cmd.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn {bin} {args:?}"))?;
        let pid = child.id().unwrap_or(0);
        // 아래 초기화가 실패하면 그룹을 죽이고 거둔다(실패마다 프로세스가 남지 않게).
        let mut guard = PgGuard::new(pid);
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            kill_group_now(&mut child, &mut guard).await;
            bail!("acp: {bin}의 stdin/stdout을 열 수 없다");
        };
        let stderr = child.stderr.take();

        let (ev_tx, ev_rx) = mpsc::channel::<DriverEvent>(1024);
        let (req_tx, mut req_rx) = mpsc::channel::<String>(128);
        let pending: Pending = Arc::default();

        // 쓰기 태스크
        let writer = tokio::spawn(async move {
            while let Some(line) = req_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        // 읽기 태스크: 응답은 대기자에게 바로 넘기고, 에이전트 요청은 여기서 답한다.
        let host_r = host.clone();
        let ev_tx2 = ev_tx.clone();
        let pend_r = pending.clone();
        let req_tx2 = req_tx.clone();
        let reader = tokio::spawn(async move {
            let mut chunks = ChunkBuf::default();
            let mut rd = BufReader::new(stdout);
            let mut raw = Vec::new();
            loop {
                raw.clear();
                match rd.read_until(b'\n', &mut raw).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&raw);
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let idv = v.get("id").and_then(|x| x.as_u64());
                let has_result = v.get("result").is_some() || v.get("error").is_some();
                if let (Some(id), true) = (idv, has_result) {
                    if v.get("method").is_none() {
                        // 턴 끝 응답(Result)보다 모은 글이 먼저 나가야 한다.
                        if let Some(ev) = chunks.flush() {
                            let _ = ev_tx2.send(ev).await;
                        }
                        if let Some(tx) = pend_r.lock().await.map.remove(&id) {
                            let _ = tx.send(v);
                        }
                        continue;
                    }
                }
                let Some(method) = v.get("method").and_then(|m| m.as_str()) else {
                    continue;
                };
                let params = v.get("params").cloned().unwrap_or(Value::Null);
                let rid = v.get("id").cloned().unwrap_or(Value::Null);
                match method {
                    "session/update" => {
                        for ev in chunks.update(&params) {
                            let _ = ev_tx2.send(ev).await;
                        }
                    }
                    "fs/read_text_file" | "fs/write_text_file" => {
                        // 파일 IO는 블로킹 스레드에서 한다(FIFO·큰 파일이 읽기 태스크를 막지 않게).
                        let h = host_r.clone();
                        let rq = req_tx2.clone();
                        let m = method.to_string();
                        tokio::spawn(async move {
                            let resp =
                                tokio::task::spawn_blocking(move || fs_reply(&h, &m, &params, rid))
                                    .await
                                    .unwrap_or_else(|e| {
                                        json!({"jsonrpc":"2.0","id":Value::Null,
                                               "error":{"code":-32603,"message":e.to_string()}})
                                    });
                            let _ = rq.send(resp.to_string()).await;
                        });
                    }
                    "session/request_permission" => {
                        let opts = params["options"].as_array().cloned().unwrap_or_default();
                        let tc = params.get("toolCall").cloned().unwrap_or(Value::Null);
                        let req = AcpPermission {
                            title: tc
                                .get("title")
                                .and_then(|x| x.as_str())
                                .unwrap_or("permission")
                                .to_string(),
                            tool_kind: tc
                                .get("kind")
                                .and_then(|x| x.as_str())
                                .unwrap_or("other")
                                .to_string(),
                            tool_call: tc,
                            options: opts.clone(),
                        };
                        let dec = (host_r.permission)(req);
                        let rq = req_tx2.clone();
                        tokio::spawn(async move {
                            let (allow, _msg) = dec.await.unwrap_or((false, "no answer".into()));
                            let want: [&str; 2] = if allow {
                                ["allow_once", "allow_always"]
                            } else {
                                ["reject_once", "reject_always"]
                            };
                            let pick = opts
                                .iter()
                                .find(|o| {
                                    o.get("kind")
                                        .and_then(|k| k.as_str())
                                        .map(|k| want.contains(&k))
                                        .unwrap_or(false)
                                })
                                .or_else(|| if allow { opts.first() } else { None });
                            let result = match pick {
                                Some(o) => json!({"outcome":{"outcome":"selected",
                                    "optionId": o["optionId"]}}),
                                None => json!({"outcome":{"outcome":"cancelled"}}),
                            };
                            let resp = json!({"jsonrpc":"2.0","id":rid,"result":result});
                            let _ = rq.send(resp.to_string()).await;
                        });
                    }
                    _ => {
                        if !rid.is_null() {
                            let resp = json!({"jsonrpc":"2.0","id":rid,
                                "error":{"code":-32601,"message":format!("unsupported {method}")}});
                            let _ = req_tx2.send(resp.to_string()).await;
                        }
                    }
                }
            }
            if let Some(ev) = chunks.flush() {
                let _ = ev_tx2.send(ev).await;
            }
            // 프로세스가 끝났다: 대기자를 모두 깨워 턴 대기·rpc가 바로 끝나게 한다.
            let mut p = pend_r.lock().await;
            p.closed = true;
            p.map.clear();
        });

        let stderr_task = stderr.map(|s| spawn_stderr_drain(s, stderr_path.clone()));

        let mut d = Self {
            child,
            pid,
            session_id: String::new(),
            agent_info: Value::Null,
            req_tx,
            rx: ev_rx,
            reader: Some(reader),
            writer: Some(writer),
            stderr: stderr_task,
            stderr_path,
            guard,
            next_id: 1,
            pending,
            ev_weak: ev_tx.downgrade(),
        };

        // 핸드셰이크가 실패하면(오류 응답·시간 초과·도중 종료) 자식을 그룹째 치운다.
        match d.handshake(cwd, mcp_servers, &ev_tx).await {
            Ok(()) => Ok(d),
            Err(e) => {
                d.abort_spawn().await;
                Err(e)
            }
        }
    }

    /// `initialize` + `session/new`. 끝나면 `Init`을 이벤트 흐름에 넣는다.
    async fn handshake(
        &mut self,
        cwd: &Path,
        mcp_servers: Value,
        ev_tx: &mpsc::Sender<DriverEvent>,
    ) -> Result<()> {
        let init = self
            .rpc(
                "initialize",
                json!({"protocolVersion":1,
                       "clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true}}}),
            )
            .await?;
        self.agent_info = init.get("agentInfo").cloned().unwrap_or(Value::Null);
        let name = self
            .agent_info
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("agent")
            .to_string();
        let version = self
            .agent_info
            .get("version")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();

        let names: Vec<String> = mcp_servers
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m.get("name").and_then(|x| x.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let new = self
            .rpc(
                "session/new",
                json!({"cwd": cwd.display().to_string(), "mcpServers": mcp_servers}),
            )
            .await?;
        self.session_id = new
            .get("sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if self.session_id.is_empty() {
            bail!("acp: session/new gave no sessionId: {new}");
        }
        // ACP는 MCP 연결 상태를 알려 주지 않는다. session/new가 받아들였으면 붙은 것으로 본다.
        let _ = ev_tx
            .send(DriverEvent::Init {
                session_id: self.session_id.clone(),
                model: format!("{name} {version}").trim().to_string(),
                mcp_servers: names
                    .into_iter()
                    .map(|name| crate::stream::McpServerState {
                        name,
                        status: "connected".into(),
                    })
                    .collect(),
                tools: vec![],
            })
            .await;
        Ok(())
    }

    /// 띄우다 실패했을 때 정리: 그룹을 바로 죽이고 리더를 거둔 뒤 태스크를 멈춘다.
    async fn abort_spawn(&mut self) {
        kill_group_now(&mut self.child, &mut self.guard).await;
        for t in [self.reader.take(), self.writer.take(), self.stderr.take()]
            .into_iter()
            .flatten()
        {
            t.abort();
        }
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let v = self.call(method, params).await?;
        if let Some(e) = v.get("error") {
            bail!("acp {method}: {}", e["message"].as_str().unwrap_or("error"));
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    /// 대기자를 등록한다. 읽기 태스크가 이미 끝났으면 실패한다.
    async fn register(&mut self) -> Result<(u64, oneshot::Receiver<Value>)> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = oneshot::channel();
        let mut p = self.pending.lock().await;
        if p.closed {
            bail!("acp 프로세스가 끝났다");
        }
        p.map.insert(id, tx);
        Ok((id, rx))
    }

    /// 응답 원문을 그대로 받는다(오류도 값으로).
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let (id, rx) = self.register().await?;
        let line = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();
        self.req_tx.send(line).await.context("acp writer gone")?;
        let v = tokio::time::timeout(std::time::Duration::from_secs(180), rx)
            .await
            .context("acp response timeout")?
            .context("acp connection closed")?;
        Ok(v)
    }

    /// 한 턴. 끝(`session/prompt` 응답)은 `DriverEvent::Result`로 이벤트 흐름에 들어온다.
    pub async fn prompt(&mut self, text: &str) -> Result<()> {
        let sid = self.session_id.clone();
        let ev_tx = self.ev_weak.upgrade().context("acp 프로세스가 끝났다")?;
        let (id, rx) = self.register().await?;
        let line = json!({"jsonrpc":"2.0","id":id,"method":"session/prompt",
            "params":{"sessionId":sid,"prompt":[{"type":"text","text":text}]}})
        .to_string();
        self.req_tx.send(line).await.context("acp writer gone")?;
        // 턴 끝 응답을 기다리는 태스크: Result 이벤트로 이벤트 흐름에 넣는다.
        // 프로세스가 끝나면 대기자가 깨져 바로 "exited"로 끝나고 송신자를 놓는다.
        let pend = self.pending.clone();
        tokio::spawn(async move {
            let (subtype, text) =
                match tokio::time::timeout(std::time::Duration::from_secs(3600), rx).await {
                    Ok(Ok(v)) => {
                        let ev = prompt_response_to_result(v.get("result").unwrap_or(&v));
                        let _ = ev_tx.send(ev).await;
                        return;
                    }
                    Ok(Err(_)) => ("exited", "에이전트 프로세스가 턴 도중 끝났다"),
                    Err(_) => {
                        pend.lock().await.map.remove(&id);
                        ("timeout", "턴 응답 시간 초과")
                    }
                };
            let _ = ev_tx
                .send(DriverEvent::Result {
                    subtype: subtype.into(),
                    is_error: true,
                    text: Some(text.into()),
                    usage: Default::default(),
                    num_turns: 1,
                    session_id: None,
                    permission_denials: vec![],
                })
                .await;
        });
        Ok(())
    }

    /// 다음 이벤트. 프로세스가 끝나고 남은 이벤트를 다 내면 `None`.
    pub async fn next_event(&mut self) -> Option<DriverEvent> {
        self.rx.recv().await
    }

    pub fn try_state(&mut self) -> DriverState {
        match self.child.try_wait() {
            Ok(Some(_)) => DriverState::Exited,
            _ => DriverState::Busy,
        }
    }

    /// 현재 턴을 끊는다. ACP에서 `session/cancel`은 알림이다(id 없음, 응답 없음).
    /// 턴은 `session/prompt` 응답(stopReason=cancelled)으로 끝난다.
    pub async fn cancel(&mut self) -> Result<()> {
        self.req_tx
            .send(cancel_notification(&self.session_id))
            .await
            .context("acp writer gone")
    }

    pub async fn terminate(mut self) -> Result<()> {
        terminate_group(&mut self.child, &mut self.guard).await;
        for t in [self.reader.take(), self.writer.take(), self.stderr.take()]
            .into_iter()
            .flatten()
        {
            t.abort();
        }
        Ok(())
    }
}

fn cancel_notification(sid: &str) -> String {
    json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}).to_string()
}

/// `session/prompt` 응답 → `DriverEvent::Result`.
pub fn prompt_response_to_result(v: &Value) -> DriverEvent {
    let usage = v.get("usage").cloned().unwrap_or(Value::Null);
    DriverEvent::Result {
        subtype: v
            .get("stopReason")
            .and_then(|x| x.as_str())
            .unwrap_or("end_turn")
            .to_string(),
        is_error: v.get("stopReason").and_then(|x| x.as_str()) == Some("cancelled"),
        text: None,
        usage: Usage {
            input_tokens: usage
                .get("inputTokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            output_tokens: usage
                .get("outputTokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            cache_read_input_tokens: usage
                .get("cachedReadTokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            cache_creation_input_tokens: 0,
            cost_usd: 0.0,
            model: None,
        },
        num_turns: 1,
        session_id: None,
        permission_denials: vec![],
    }
}

/// `agent_message_chunk` 조각을 모아 메시지 하나로 낸다(토큰마다 이벤트·저널 줄을 만들지 않는다).
/// 도구 호출·턴 끝·프로세스 끝에서 내보낸다.
#[derive(Default)]
pub struct ChunkBuf {
    text: String,
}

impl ChunkBuf {
    pub fn update(&mut self, params: &Value) -> Vec<DriverEvent> {
        let u = &params["update"];
        if u.get("sessionUpdate").and_then(|x| x.as_str()) == Some("agent_message_chunk") {
            if let Some(t) = u["content"].get("text").and_then(|x| x.as_str()) {
                self.text.push_str(t);
            }
            return vec![];
        }
        let evs = map_update(params);
        if evs.is_empty() {
            return evs;
        }
        let mut out: Vec<DriverEvent> = self.flush().into_iter().collect();
        out.extend(evs);
        out
    }

    pub fn flush(&mut self) -> Option<DriverEvent> {
        if self.text.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.text);
        Some(DriverEvent::Assistant {
            raw: json!({"sessionUpdate":"agent_message","content":{"type":"text","text":text}}),
            blocks: vec![AssistantBlock::Text { text }],
        })
    }
}

/// `session/update` → 이벤트(조각 하나씩). 묶음은 [`ChunkBuf`]가 한다.
pub fn map_update(params: &Value) -> Vec<DriverEvent> {
    let u = &params["update"];
    let kind = u
        .get("sessionUpdate")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let mut out = vec![];
    match kind {
        "agent_message_chunk" => {
            if let Some(t) = u["content"].get("text").and_then(|x| x.as_str()) {
                if !t.is_empty() {
                    out.push(DriverEvent::Assistant {
                        blocks: vec![AssistantBlock::Text {
                            text: t.to_string(),
                        }],
                        raw: u.clone(),
                    });
                }
            }
        }
        "tool_call" => {
            let title = u.get("title").and_then(|x| x.as_str()).unwrap_or("");
            let tool_kind = u.get("kind").and_then(|x| x.as_str()).unwrap_or("other");
            out.push(DriverEvent::Assistant {
                blocks: vec![AssistantBlock::ToolUse {
                    id: u
                        .get("toolCallId")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: format!("{tool_kind}:{title}"),
                    input: u.get("rawInput").cloned().unwrap_or(Value::Null),
                }],
                raw: u.clone(),
            });
        }
        "tool_call_update" => {
            if let Some(st) = u.get("status").and_then(|x| x.as_str()) {
                if st == "failed" || st == "completed" {
                    out.push(DriverEvent::ToolResults {
                        blocks: vec![AssistantBlock::ToolResult {
                            tool_use_id: u
                                .get("toolCallId")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string(),
                            content: u.get("content").cloned().unwrap_or(Value::Null),
                            is_error: st == "failed",
                        }],
                    });
                }
            }
        }
        _ => {}
    }
    out
}

/// `fs/*` 요청 하나를 처리해 응답을 만든다. 실패는 성공으로 감추지 않고 오류로 돌려준다.
fn fs_reply(host: &AcpHost, method: &str, params: &Value, rid: Value) -> Value {
    let p = params["path"].as_str().unwrap_or("");
    let r = if method == "fs/read_text_file" {
        let line = params.get("line").and_then(|x| x.as_u64());
        let limit = params.get("limit").and_then(|x| x.as_u64());
        read_allowed(&host.root, &host.add_dirs, p, line, limit).map(|c| json!({"content": c}))
    } else {
        let content = params["content"].as_str().unwrap_or("");
        let r = write_allowed(&host.root, &host.add_dirs, p, content);
        (host.on_file)(p, r.is_ok());
        r.map(|_| Value::Null)
    };
    match r {
        Ok(v) => json!({"jsonrpc":"2.0","id":rid,"result":v}),
        Err(e) => json!({"jsonrpc":"2.0","id":rid,"error":{"code":-32603,"message":e}}),
    }
}

/// 읽기 상한. 이보다 큰 파일은 거절한다.
const READ_CAP: u64 = 10 * 1024 * 1024;

/// 허용 범위(카드 폴더·add_dirs)의 실제 경로.
fn scope_roots(root: &Path, add: &[PathBuf]) -> Vec<PathBuf> {
    std::iter::once(root)
        .chain(add.iter().map(|a| a.as_path()))
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect()
}

fn within(roots: &[PathBuf], p: &Path) -> bool {
    roots.iter().any(|r| p.starts_with(r))
}

/// 절대 경로이고 `..`가 없어야 한다(ACP는 절대 경로만 쓴다).
fn plain_abs(p: &str) -> Result<&Path, String> {
    let path = Path::new(p);
    if !path.is_absolute() {
        return Err(format!("절대 경로가 아니다: {p}"));
    }
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("`..`가 든 경로는 받지 않는다: {p}"));
    }
    Ok(path)
}

/// 가장 가까운 있는 조상을 실제 경로로 풀어 범위 안인지 본다.
fn ancestor_in_scope(roots: &[PathBuf], p: &Path) -> Result<(), String> {
    let mut a = p.parent();
    while let Some(d) = a {
        if let Ok(c) = std::fs::canonicalize(d) {
            return if within(roots, &c) {
                Ok(())
            } else {
                Err(format!("범위 밖 경로: {}", p.display()))
            };
        }
        a = d.parent();
    }
    Err(format!("범위 밖 경로: {}", p.display()))
}

/// 읽기: 실제 경로가 범위 안의 보통 파일이어야 한다. `line`(1부터)·`limit`(줄 수)를 따른다.
fn read_allowed(
    root: &Path,
    add: &[PathBuf],
    p: &str,
    line: Option<u64>,
    limit: Option<u64>,
) -> Result<String, String> {
    let path = plain_abs(p)?;
    let roots = scope_roots(root, add);
    let real = std::fs::canonicalize(path).map_err(|e| format!("{p}: {e}"))?;
    if !within(&roots, &real) {
        return Err(format!("범위 밖 경로: {p}"));
    }
    let meta = std::fs::metadata(&real).map_err(|e| format!("{p}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("보통 파일이 아니다: {p}"));
    }
    if meta.len() > READ_CAP {
        return Err(format!("파일이 너무 크다({} bytes): {p}", meta.len()));
    }
    let text = std::fs::read_to_string(&real).map_err(|e| format!("{p}: {e}"))?;
    if line.is_none() && limit.is_none() {
        return Ok(text);
    }
    let skip = line.unwrap_or(1).saturating_sub(1) as usize;
    let take = limit.map(|n| n as usize).unwrap_or(usize::MAX);
    Ok(text.split_inclusive('\n').skip(skip).take(take).collect())
}

/// 쓰기: 조상은 실제 경로로 범위를 확인하고, 마지막 이름은 심볼릭 링크를 따라가지 않는다.
fn write_allowed(root: &Path, add: &[PathBuf], p: &str, content: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = plain_abs(p)?;
    let name = path
        .file_name()
        .ok_or_else(|| format!("파일 이름이 없다: {p}"))?;
    let parent = path.parent().ok_or_else(|| format!("부모가 없다: {p}"))?;
    let roots = scope_roots(root, add);
    ancestor_in_scope(&roots, path)?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    // 만든 뒤 다시 푼다(중간 링크로 밖에 나가지 않았는지).
    let real_parent =
        std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if !within(&roots, &real_parent) {
        return Err(format!("범위 밖 경로: {p}"));
    }
    let target = real_parent.join(name);
    if let Ok(m) = std::fs::symlink_metadata(&target) {
        if !m.file_type().is_file() {
            return Err(format!("보통 파일이 아니다(링크·폴더·FIFO 등): {p}"));
        }
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&target)
        .map_err(|e| format!("{p}: {e}"))?;
    f.write_all(content.as_bytes())
        .map_err(|e| format!("{p}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("jc-acp-{}", jc_core::ulid::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn host(root: &Path) -> AcpHost {
        AcpHost {
            root: root.to_path_buf(),
            add_dirs: vec![],
            permission: Arc::new(|_p| oneshot::channel().1),
            on_file: Arc::new(|_p: &str, _ok: bool| {}),
        }
    }

    /// 셸 스크립트로 만든 가짜 ACP 에이전트를 띄운다(initialize·session/new에 답한다).
    async fn fake_agent(root: &Path, after_session: &str) -> AcpDriver {
        let script = format!(
            r#"read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{"agentInfo":{{"name":"fake","version":"1"}}}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1"}}}}'
{after_session}"#
        );
        let env: BTreeMap<String, String> = [(
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        )]
        .into();
        AcpDriver::spawn(
            "sh",
            &["-c".to_string(), script],
            root,
            &env,
            host(root),
            json!([{"name":"jadecode","command":"x","args":[],"env":[]}]),
            root.join("stderr.log"),
        )
        .await
        .unwrap()
    }

    /// 가짜 에이전트를 띄우되 핸드셰이크가 실패해야 한다. 스크립트가 `pids`에 남긴 pid를 돌려준다.
    async fn spawn_must_fail(root: &Path, body: &str) -> (String, Vec<i32>) {
        let pids = root.join("pids");
        let script = format!("echo $$ > {}\n{body}", pids.display());
        let env: BTreeMap<String, String> = [(
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        )]
        .into();
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            AcpDriver::spawn(
                "sh",
                &["-c".to_string(), script],
                root,
                &env,
                host(root),
                json!([]),
                root.join("stderr.log"),
            ),
        )
        .await
        .expect("핸드셰이크 실패가 늦다");
        let err = match r {
            Ok(_) => panic!("핸드셰이크가 성공하면 안 된다"),
            Err(e) => format!("{e:#}"),
        };
        let ids = std::fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .map(|l| l.trim().parse().unwrap())
            .collect();
        (err, ids)
    }

    /// 살아 있는가(좀비는 죽은 것으로 본다).
    fn alive(pid: i32) -> bool {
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

    async fn assert_cleaned(ids: &[i32]) {
        // 리더는 우리 자식이다: 죽었을 뿐 아니라 거둬져야 한다.
        assert!(
            !Path::new(&format!("/proc/{}", ids[0])).exists(),
            "리더 {}가 남았다(좀비 포함)",
            ids[0]
        );
        for &pid in &ids[1..] {
            let mut gone = false;
            for _ in 0..100 {
                if !alive(pid) {
                    gone = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(gone, "자손 {pid}이 남았다");
        }
    }

    #[tokio::test]
    async fn failed_session_new_kills_hanging_agent() {
        let root = tmp_root();
        let (err, ids) = spawn_must_fail(
            &root,
            &format!(
                r#"sleep 30 & echo $! >> {}
read l; echo '{{"jsonrpc":"2.0","id":1,"result":{{}}}}'
read l; echo '{{"jsonrpc":"2.0","id":2,"result":{{}}}}'
exec sleep 30"#,
                root.join("pids").display()
            ),
        )
        .await;
        assert!(err.contains("sessionId"), "{err}");
        assert_eq!(ids.len(), 2);
        assert_cleaned(&ids).await;
    }

    #[tokio::test]
    async fn initialize_error_kills_agent() {
        let root = tmp_root();
        let (err, ids) = spawn_must_fail(
            &root,
            r#"read l; echo '{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"boom"}}'
exec sleep 30"#,
        )
        .await;
        assert!(err.contains("boom"), "{err}");
        assert_cleaned(&ids).await;
    }

    #[tokio::test]
    async fn agent_exiting_during_handshake_is_reaped() {
        let root = tmp_root();
        let (_err, ids) = spawn_must_fail(&root, "read l; exit 3").await;
        assert_cleaned(&ids).await;
    }

    async fn next(d: &mut AcpDriver) -> Option<DriverEvent> {
        tokio::time::timeout(std::time::Duration::from_secs(10), d.next_event())
            .await
            .expect("이벤트가 오지 않는다(멈춤)")
    }

    #[tokio::test]
    async fn init_reaches_event_stream_with_mcp_connected() {
        let root = tmp_root();
        let mut d = fake_agent(&root, "read l").await;
        match next(&mut d).await {
            Some(DriverEvent::Init {
                session_id,
                mcp_servers,
                ..
            }) => {
                assert_eq!(session_id, "s1");
                assert!(mcp_servers
                    .iter()
                    .any(|m| m.name == "jadecode" && m.status == "connected"));
            }
            other => panic!("{other:?}"),
        }
        d.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn crash_mid_turn_ends_turn_and_stream() {
        let root = tmp_root();
        let mut d = fake_agent(&root, "read l; exit 3").await;
        assert!(matches!(next(&mut d).await, Some(DriverEvent::Init { .. })));
        d.prompt("hi").await.unwrap();
        match next(&mut d).await {
            Some(DriverEvent::Result {
                subtype, is_error, ..
            }) => {
                assert_eq!(subtype, "exited");
                assert!(is_error);
            }
            other => panic!("{other:?}"),
        }
        // 프로세스가 끝났으면 이벤트 흐름도 끝나야 재시작된다.
        assert!(next(&mut d).await.is_none());
        // stdout이 닫힌 뒤 좀비가 되기까지 잠깐 걸릴 수 있다.
        let mut st = d.try_state();
        for _ in 0..100 {
            if st == DriverState::Exited {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            st = d.try_state();
        }
        assert_eq!(st, DriverState::Exited);
        assert!(d.prompt("again").await.is_err());
    }

    #[test]
    fn cancel_is_a_notification() {
        let v: Value = serde_json::from_str(&cancel_notification("s1")).unwrap();
        assert_eq!(v["method"], "session/cancel");
        assert_eq!(v["params"]["sessionId"], "s1");
        assert!(v.get("id").is_none(), "알림에는 id가 없어야 한다");
    }

    #[tokio::test]
    async fn cancel_returns_without_waiting_for_reply() {
        let root = tmp_root();
        // 가짜 에이전트는 cancel에 답하지 않는다.
        let mut d = fake_agent(&root, "read l; read l").await;
        assert!(matches!(next(&mut d).await, Some(DriverEvent::Init { .. })));
        tokio::time::timeout(std::time::Duration::from_secs(2), d.cancel())
            .await
            .expect("cancel이 응답을 기다린다")
            .unwrap();
        d.terminate().await.unwrap();
    }

    #[tokio::test]
    async fn idle_exit_ends_stream() {
        let root = tmp_root();
        let mut d = fake_agent(&root, "exit 0").await;
        assert!(matches!(next(&mut d).await, Some(DriverEvent::Init { .. })));
        assert!(next(&mut d).await.is_none());
    }

    #[test]
    fn scope_limits_writes() {
        let root = std::env::temp_dir().join(format!("jc-acp-{}", jc_core::ulid::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let inside = root.join("a.txt");
        assert!(write_allowed(&root, &[], inside.to_str().unwrap(), "x").is_ok());
        assert_eq!(std::fs::read_to_string(&inside).unwrap(), "x");
        let outside = std::path::Path::new("/tmp/jc-should-not-write.txt");
        let _ = std::fs::remove_file(outside);
        assert!(write_allowed(&root, &[], outside.to_str().unwrap(), "x").is_err());
        assert!(!outside.exists());
        assert!(read_allowed(&root, &[], "/etc/passwd", None, None).is_err());
    }

    #[test]
    fn dangling_symlink_cannot_escape() {
        let base = tmp_root();
        let root = base.join("card");
        let out = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        // 아직 없는 밖 파일을 가리키는 링크
        std::os::unix::fs::symlink(out.join("pwned.txt"), root.join("link")).unwrap();
        let r = write_allowed(&root, &[], root.join("link").to_str().unwrap(), "x");
        assert!(r.is_err(), "{r:?}");
        assert!(!out.join("pwned.txt").exists());
        // 아직 없는 밖 폴더를 가리키는 링크 아래
        std::os::unix::fs::symlink(out.join("newdir"), root.join("dl")).unwrap();
        let r = write_allowed(&root, &[], root.join("dl/f.txt").to_str().unwrap(), "x");
        assert!(r.is_err(), "{r:?}");
        assert!(!out.join("newdir").exists());
        // 있는 밖 폴더를 가리키는 링크 아래 새 폴더
        std::os::unix::fs::symlink(&out, root.join("ol")).unwrap();
        let r = write_allowed(&root, &[], root.join("ol/sub/f.txt").to_str().unwrap(), "x");
        assert!(r.is_err(), "{r:?}");
        assert!(!out.join("sub").exists());
        // 상대 경로·`..`
        assert!(write_allowed(&root, &[], "rel.txt", "x").is_err());
        let dotdot = format!("{}/../outside/x.txt", root.display());
        assert!(write_allowed(&root, &[], &dotdot, "x").is_err());
        assert!(!out.join("x.txt").exists());
    }

    #[test]
    fn fs_failures_are_reported_as_errors() {
        let root = tmp_root();
        let h = host(&root);
        let out = fs_reply(
            &h,
            "fs/write_text_file",
            &json!({"path":"/tmp/jc-never-here/x.txt","content":"x"}),
            json!(7),
        );
        assert_eq!(out["id"], 7);
        assert!(
            out.get("result").is_none() && out["error"]["code"] == -32603,
            "{out}"
        );
        let out = fs_reply(
            &h,
            "fs/read_text_file",
            &json!({"path": root.join("missing").to_str().unwrap()}),
            json!(8),
        );
        assert!(out.get("error").is_some(), "{out}");
        let f = root.join("ok.txt");
        let out = fs_reply(
            &h,
            "fs/write_text_file",
            &json!({"path": f.to_str().unwrap(), "content":"a\nb\n"}),
            json!(9),
        );
        assert!(
            out.get("error").is_none() && out["result"].is_null(),
            "{out}"
        );
        let out = fs_reply(
            &h,
            "fs/read_text_file",
            &json!({"path": f.to_str().unwrap(), "line": 2, "limit": 1}),
            json!(10),
        );
        assert_eq!(out["result"]["content"], "b\n");
    }

    #[tokio::test]
    async fn fifo_read_does_not_block_the_stream() {
        let root = tmp_root();
        let fifo = root.join("p");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // 에이전트가 FIFO를 읽으라 하고, 답을 받은 뒤 턴을 끝낸다.
        let mut d = fake_agent(
            &root,
            &format!(
                r#"read l
echo '{{"jsonrpc":"2.0","id":99,"method":"fs/read_text_file","params":{{"sessionId":"s1","path":"{}"}}}}'
read reply
case "$reply" in *error*) r=end_turn;; *) r=refusal;; esac
echo '{{"jsonrpc":"2.0","id":3,"result":{{"stopReason":"'$r'"}}}}'
read l"#,
                fifo.display()
            ),
        )
        .await;
        assert!(matches!(next(&mut d).await, Some(DriverEvent::Init { .. })));
        d.prompt("hi").await.unwrap();
        match next(&mut d).await {
            Some(DriverEvent::Result { subtype, .. }) => assert_eq!(subtype, "end_turn"),
            other => panic!("{other:?}"),
        }
        d.terminate().await.unwrap();
    }

    #[test]
    fn writes_into_new_nested_folders() {
        let root = tmp_root();
        let p = root.join("src/new/mod.rs");
        write_allowed(&root, &[], p.to_str().unwrap(), "pub fn a() {}").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "pub fn a() {}");
    }

    #[test]
    fn read_applies_line_and_limit_and_rejects_fifo() {
        let root = tmp_root();
        let p = root.join("a.txt");
        std::fs::write(&p, "1\n2\n3\n4\n").unwrap();
        let ps = p.to_str().unwrap();
        assert_eq!(
            read_allowed(&root, &[], ps, None, None).unwrap(),
            "1\n2\n3\n4\n"
        );
        assert_eq!(
            read_allowed(&root, &[], ps, Some(2), Some(2)).unwrap(),
            "2\n3\n"
        );
        assert_eq!(read_allowed(&root, &[], ps, Some(4), None).unwrap(), "4\n");
        assert!(read_allowed(
            &root,
            &[],
            root.join("missing").to_str().unwrap(),
            None,
            None
        )
        .is_err());
        let fifo = root.join("p");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(read_allowed(&root, &[], fifo.to_str().unwrap(), None, None).is_err());
        assert!(write_allowed(&root, &[], fifo.to_str().unwrap(), "x").is_err());
    }

    #[test]
    fn maps_updates() {
        let evs = map_update(
            &serde_json::json!({"update":{"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":"hi"}}}),
        );
        match &evs[0] {
            DriverEvent::Assistant { blocks, .. } => {
                assert!(matches!(&blocks[0], AssistantBlock::Text { text } if text == "hi"))
            }
            _ => panic!(),
        }
        let evs = map_update(&serde_json::json!({"update":{"sessionUpdate":"tool_call",
            "title":"write","kind":"edit","toolCallId":"t1"}}));
        match &evs[0] {
            DriverEvent::Assistant { blocks, .. } => assert!(blocks[0].is_tool_use("edit:write")),
            _ => panic!(),
        }
    }

    #[test]
    fn chunks_are_joined_until_tool_call() {
        let mut b = ChunkBuf::default();
        let chunk = |t: &str| json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":t}}});
        for t in ["Hel", "lo ", "world"] {
            assert!(
                b.update(&chunk(t)).is_empty(),
                "조각마다 이벤트를 내면 안 된다"
            );
        }
        // 무시하는 갱신은 묶음을 끊지 않는다.
        assert!(b
            .update(&json!({"update":{"sessionUpdate":"available_commands_update"}}))
            .is_empty());
        let evs = b.update(
            &json!({"update":{"sessionUpdate":"tool_call","title":"w","kind":"edit","toolCallId":"t1"}}),
        );
        assert_eq!(evs.len(), 2);
        assert!(matches!(&evs[0], DriverEvent::Assistant { blocks, .. }
            if matches!(&blocks[0], AssistantBlock::Text { text } if text == "Hello world")));
        assert!(
            matches!(&evs[1], DriverEvent::Assistant { blocks, .. } if blocks[0].is_tool_use("edit:w"))
        );
        assert!(b.flush().is_none());
        b.update(&chunk("done"));
        assert!(
            matches!(b.flush(), Some(DriverEvent::Assistant { blocks, .. })
            if matches!(&blocks[0], AssistantBlock::Text { text } if text == "done"))
        );
    }

    #[tokio::test]
    async fn streamed_text_arrives_once_before_result() {
        let root = tmp_root();
        let mut d = fake_agent(
            &root,
            r#"read l
for t in a b c; do echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'$t'"}}}}'; done
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
read l"#,
        )
        .await;
        assert!(matches!(next(&mut d).await, Some(DriverEvent::Init { .. })));
        d.prompt("hi").await.unwrap();
        assert!(
            matches!(next(&mut d).await, Some(DriverEvent::Assistant { blocks, .. })
            if matches!(&blocks[0], AssistantBlock::Text { text } if text == "abc"))
        );
        assert!(matches!(
            next(&mut d).await,
            Some(DriverEvent::Result {
                is_error: false,
                ..
            })
        ));
        d.terminate().await.unwrap();
    }

    #[test]
    fn prompt_result_has_usage() {
        let ev = prompt_response_to_result(&serde_json::json!({"stopReason":"end_turn",
            "usage":{"inputTokens":10,"outputTokens":2,"cachedReadTokens":5}}));
        match ev {
            DriverEvent::Result {
                usage, is_error, ..
            } => {
                assert_eq!(usage.input_tokens, 10);
                assert_eq!(usage.cache_read_input_tokens, 5);
                assert!(!is_error);
            }
            _ => panic!(),
        }
    }
}
