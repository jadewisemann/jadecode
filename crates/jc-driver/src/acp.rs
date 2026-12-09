//! ACP(Agent Client Protocol) 클라이언트. OpenCode·omp가 이 프로토콜을 쓴다.
//!
//! 흐름: `initialize` → `session/new` → `session/prompt`.
//! 클라이언트(우리)가 해야 하는 일:
//! - `session/request_permission`에 답한다(권한 게이트 → 여기서 사람/정책).
//! - `fs/read_text_file`·`fs/write_text_file`을 처리한다(ACP 에이전트는 파일을 직접 만지지 않는다).
//! - `session/update`를 `DriverEvent`로 옮긴다.
//!
//! 쓰기는 쓰기 태스크 하나가 소유하고, 요청은 채널로 보낸다.

use crate::proc::{spawn_stderr_drain, terminate_group, DriverState, PgGuard};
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
        // 아래 초기화가 `?`로 실패해도 그룹이 남지 않게 바로 쥔다.
        let guard = PgGuard::new(pid);
        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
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
                    "fs/read_text_file" => {
                        let p = params["path"].as_str().unwrap_or("").to_string();
                        let content =
                            read_allowed(&host_r.root, &host_r.add_dirs, &p).unwrap_or_default();
                        let resp = json!({"jsonrpc":"2.0","id":rid,"result":{"content":content}});
                        let _ = req_tx2.send(resp.to_string()).await;
                    }
                    "fs/write_text_file" => {
                        let p = params["path"].as_str().unwrap_or("").to_string();
                        let content = params["content"].as_str().unwrap_or("");
                        let ok = write_allowed(&host_r.root, &host_r.add_dirs, &p, content);
                        (host_r.on_file)(&p, ok);
                        let resp = json!({"jsonrpc":"2.0","id":rid,"result":null});
                        let _ = req_tx2.send(resp.to_string()).await;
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

        let init = d
            .rpc(
                "initialize",
                json!({"protocolVersion":1,
                       "clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true}}}),
            )
            .await?;
        d.agent_info = init.get("agentInfo").cloned().unwrap_or(Value::Null);
        let name = d
            .agent_info
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("agent")
            .to_string();
        let version = d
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
        let new = d
            .rpc(
                "session/new",
                json!({"cwd": cwd.display().to_string(), "mcpServers": mcp_servers}),
            )
            .await?;
        d.session_id = new
            .get("sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if d.session_id.is_empty() {
            bail!("acp: session/new gave no sessionId: {new}");
        }
        // ACP는 MCP 연결 상태를 알려 주지 않는다. session/new가 받아들였으면 붙은 것으로 본다.
        let _ = ev_tx
            .send(DriverEvent::Init {
                session_id: d.session_id.clone(),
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
        Ok(d)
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

fn in_scope(root: &Path, add: &[PathBuf], p: &Path) -> bool {
    let cand = if p.exists() {
        std::fs::canonicalize(p).ok()
    } else {
        p.parent()
            .and_then(|d| std::fs::canonicalize(d).ok())
            .map(|d| d.join(p.file_name().unwrap_or_default()))
    };
    let Some(pc) = cand else { return false };
    if let Ok(r) = std::fs::canonicalize(root) {
        if pc.starts_with(&r) {
            return true;
        }
    }
    add.iter().any(|a| {
        std::fs::canonicalize(a)
            .map(|ac| pc.starts_with(&ac))
            .unwrap_or(false)
    })
}

fn read_allowed(root: &Path, add: &[PathBuf], p: &str) -> Option<String> {
    let path = Path::new(p);
    if !in_scope(root, add, path) {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn write_allowed(root: &Path, add: &[PathBuf], p: &str, content: &str) -> bool {
    let path = Path::new(p);
    if !in_scope(root, add, path) {
        return false;
    }
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(path, content).is_ok()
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
        assert!(write_allowed(&root, &[], inside.to_str().unwrap(), "x"));
        assert_eq!(std::fs::read_to_string(&inside).unwrap(), "x");
        let outside = std::path::Path::new("/tmp/jc-should-not-write.txt");
        let _ = std::fs::remove_file(outside);
        assert!(!write_allowed(&root, &[], outside.to_str().unwrap(), "x"));
        assert!(!outside.exists());
        assert!(read_allowed(&root, &[], "/etc/passwd").is_none());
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
