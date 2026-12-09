//! pi RPC 드라이버 (`pi --mode rpc`).
//!
//! pi는 MCP를 지원하지 않는다(문서: "does not include built-in MCP"). 그래서 jadecode 도구는
//! **확장(extension)** 파일로 넣는다. 확장은 `pi.registerTool()`로 LLM 도구를 등록하고
//! `pi.on("tool_call")`로 위험한 도구를 막을 수 있다.
//!
//! 프로토콜(실측 2026-11-11, pi 0.73.1): stdin에 JSONL 명령, stdout에 JSONL 이벤트.
//! - `{"type":"prompt","message":"..."}` → `{"type":"response","command":"prompt","success":true}`
//! - `{"type":"abort"}`, `{"type":"get_state"}`
//! - 이벤트: `agent_start`, `turn_start`, `message_start/update/end`, `tool_execution_start/end`,
//!   `turn_end`, `agent_end`

use crate::proc::{spawn_stderr_drain, terminate_group, DriverState, PgGuard};
use crate::stream::{AssistantBlock, DriverEvent, Usage};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;

pub struct PiDriver {
    child: Child,
    pub pid: u32,
    stdin: Option<tokio::process::ChildStdin>,
    rx: mpsc::Receiver<DriverEvent>,
    reader: Option<tokio::task::JoinHandle<()>>,
    stderr: Option<tokio::task::JoinHandle<()>>,
    pub stderr_path: PathBuf,
    guard: PgGuard,
    /// 턴별로 모은 텍스트(마지막 응답).
    last_text: Arc<std::sync::Mutex<Vec<String>>>,
}

/// pi 확장 파일을 만든다. 도구 호출을 jadecode 서버로 넘긴다.
///
/// pi에는 MCP가 없으므로, `report`/`ask`/`propose`/`error`를 **셸 도구 호출**로 바꾼다.
/// 확장은 TypeScript지만 런타임에 ts를 그대로 받으므로 파일 하나로 충분하다.
pub fn write_extension(
    path: &Path,
    socket: &Path,
    instance: &str,
    card: Option<&str>,
    project: &str,
    jadecode_bin: &str,
    workspace: &Path,
) -> Result<()> {
    // 값은 JSON 리터럴로 넣는다(JS 문자열로도 유효하다). 폴더 이름에 따옴표가 있어도 코드가 되지 않는다.
    let socket_js = serde_json::to_string(&socket.display().to_string())?;
    let bin_js = serde_json::to_string(jadecode_bin)?;
    let ws_js = serde_json::to_string(&workspace.display().to_string())?;
    let instance_js = serde_json::to_string(instance)?;
    let card_js = serde_json::to_string(&card)?;
    let project_js = serde_json::to_string(project)?;
    let src = format!(
        r#"// jadecode 확장 (자동 생성). pi에는 MCP가 없어 도구를 여기에 등록한다.
import type {{ ExtensionAPI }} from "@mariozechner/pi-coding-agent";
import {{ Type }} from "typebox";
import {{ spawnSync }} from "node:child_process";

const SOCKET = {socket_js};
const JADECODE_BIN = {bin_js};
const WORKSPACE = {ws_js};
const INSTANCE = {instance_js};
const CARD = {card_js};
const PROJECT = {project_js};

// jadecode CLI로 서버에 넣는다(WebSocket 핸드셰이크를 직접 하지 않는다 — 검증된 경로).
// 실행 파일은 절대 경로로 고정하고, 작업 폴더를 JADECODE_WORKSPACE로 넘긴다.
function rpc(method: string, params: unknown): string {{
  const r = spawnSync(JADECODE_BIN, ["rpc", method, JSON.stringify(params), "--socket", SOCKET], {{
    encoding: "utf8",
    env: {{ ...process.env, JADECODE_WORKSPACE: WORKSPACE }},
  }});
  const out = (r.stdout || "").trim();
  if (!out) {{
    const err = (r.stderr || "").trim();
    return "error: " + (err || "no output from " + JADECODE_BIN);
  }}
  return out;
}}

const actor = {{ role: "worker", instance: INSTANCE, card: CARD }};

export default function (pi: ExtensionAPI) {{
  pi.registerTool({{
    name: "jadecode_report",
    label: "jadecode 보고",
    description: "카드 작업 상황을 오케스트레이터에게 보고한다. 단계를 끝냈으면 status=done, 계속이면 progress, 막혔으면 blocked.",
    promptGuidelines: ["Use jadecode_report when you finish the card stage (status=done), are blocked (blocked), or have progress worth reporting."],
    parameters: Type.Object({{
      status: Type.Union([Type.Literal("done"), Type.Literal("progress"), Type.Literal("blocked")]),
      summary: Type.String({{ description: "한두 문장 요약" }}),
    }}),
    async execute(_id, params) {{
      if (CARD) {{
        const st = params.status === "done" ? "waiting_human" : params.status === "blocked" ? "blocked" : "working";
        rpc("card.set_status", {{ card: CARD, status: st }});
      }}
      const kind = params.status === "done" ? "msg.report_done" : "msg.report";
      const out = rpc("events.append", {{
        topic: CARD ? "project/" + PROJECT + "/card/" + CARD.split("/").slice(-1)[0] : "project/" + PROJECT,
        kind,
        body: {{ status: params.status, summary: params.summary, actor }},
      }});
      return {{ content: [{{ type: "text", text: "reported: " + out }}], details: {{}} }};
    }},
  }});

  pi.registerTool({{
    name: "jadecode_ask",
    label: "jadecode 질문",
    description: "사람이나 오케스트레이터에게 질문한다. 답은 나중에 새 메시지로 온다.",
    promptGuidelines: ["Use jadecode_ask when you need a decision you cannot make yourself."],
    parameters: Type.Object({{ question: Type.String() }}),
    async execute(_id, params) {{
      const out = rpc("events.append", {{
        topic: CARD ? "project/" + PROJECT + "/card/" + CARD.split("/").slice(-1)[0] : "project/" + PROJECT,
        kind: "msg.ask",
        body: {{ question: params.question, actor }},
      }});
      return {{ content: [{{ type: "text", text: "asked: " + out }}], details: {{}} }};
    }},
  }});

  pi.registerTool({{
    name: "jadecode_propose",
    label: "jadecode 제안",
    description: "사람 승인이 필요한 일(보호 브랜치 병합·배포·외부 메시지·예산 초과·프로젝트 삭제)을 제안한다. 직접 하지 않는다.",
    promptGuidelines: ["Use jadecode_propose instead of merging to a protected branch, deploying, or sending anything outside."],
    parameters: Type.Object({{ summary: Type.String(), detail: Type.Optional(Type.String()) }}),
    async execute(_id, params) {{
      const out = rpc("events.append", {{
        topic: CARD ? "project/" + PROJECT + "/card/" + CARD.split("/").slice(-1)[0] : "project/" + PROJECT,
        kind: "msg.propose",
        body: {{ summary: params.summary, detail: params.detail || "", kind: "human_procedure", actor }},
      }});
      return {{ content: [{{ type: "text", text: "proposed: " + out }}], details: {{}} }};
    }},
  }});

  pi.registerTool({{
    name: "jadecode_read_card",
    label: "jadecode 카드 읽기",
    description: "이 카드의 task.md 전문을 읽는다.",
    parameters: Type.Object({{}}),
    async execute() {{
      const out = rpc("card.get", {{ card: CARD }});
      return {{ content: [{{ type: "text", text: out }}], details: {{}} }};
    }},
  }});

  // 위험한 명령 차단(권한 정책의 최소선). 나머지는 pi 자체 승인 모드에 맡긴다.
  pi.on("tool_call", async (event: any) => {{
    const name = event.toolName || "";
    const input = JSON.stringify(event.input || {{}});
    if (name === "bash") {{
      for (const pat of ["git push", "rm -rf /", "sudo "]) {{
        if (input.includes(pat)) return {{ block: true, reason: "jadecode 정책: " + pat + " 금지" }};
      }}
    }}
    if (name === "write" || name === "edit") {{
      const p = event.input?.path || event.input?.file_path || "";
      if (p && CARD && !p.startsWith(CARD) && !p.startsWith("/tmp/")) {{
        // 카드 밖 쓰기는 pi 승인 모드가 막는다. 여기서는 막지 않고 통과시킨다.
      }}
    }}
  }});
}}
"#
    );
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, src)?;
    Ok(())
}

impl PiDriver {
    pub async fn spawn(
        bin: &str,
        cwd: &Path,
        env: &BTreeMap<String, String>,
        extension: &Path,
        stderr_path: PathBuf,
        extra_args: &[String],
    ) -> Result<Self> {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.arg("--mode")
            .arg("rpc")
            .arg("--no-session")
            .arg("-e")
            .arg(extension)
            .args(extra_args)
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
        let mut child = cmd.spawn().with_context(|| format!("spawn {bin}"))?;
        let pid = child.id().unwrap_or(0);
        let guard = PgGuard::new(pid);
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel::<DriverEvent>(1024);
        let last_text = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let lt = last_text.clone();
        let tx_reader = tx.clone();
        let reader = tokio::spawn(async move {
            let tx = tx_reader;
            let mut lines = BufReader::new(stdout).lines();
            let mut st = PiState::default();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                for ev in map_pi_event(&v, &mut st, &lt) {
                    if tx.send(ev).await.is_err() {
                        return;
                    }
                }
            }
        });

        let stderr_task = stderr.map(|s| spawn_stderr_drain(s, stderr_path.clone()));

        let _ = tx_init(&tx).await;
        Ok(Self {
            child,
            pid,
            stdin: Some(stdin),
            rx,
            reader: Some(reader),
            stderr: stderr_task,
            stderr_path,
            guard,
            last_text,
        })
    }

    pub async fn prompt(&mut self, text: &str) -> Result<()> {
        let stdin = self.stdin.as_mut().context("pi stdin 닫힘")?;
        let line = json!({"type":"prompt","message":text}).to_string();
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    pub async fn next_event(&mut self) -> Option<DriverEvent> {
        self.rx.recv().await
    }

    pub fn try_state(&mut self) -> DriverState {
        match self.child.try_wait() {
            Ok(Some(_)) => DriverState::Exited,
            _ => DriverState::Busy,
        }
    }

    pub async fn cancel(&mut self) -> Result<()> {
        let stdin = self.stdin.as_mut().context("pi stdin 닫힘")?;
        stdin.write_all(b"{\"type\":\"abort\"}\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    pub fn last_text(&self) -> Option<String> {
        self.last_text.lock().ok().and_then(|v| v.last().cloned())
    }

    pub async fn terminate(mut self) -> Result<()> {
        self.stdin.take();
        terminate_group(&mut self.child, &mut self.guard).await;
        for t in [self.reader.take(), self.stderr.take()]
            .into_iter()
            .flatten()
        {
            t.abort();
        }
        Ok(())
    }
}

async fn tx_init(tx: &mpsc::Sender<DriverEvent>) -> Result<()> {
    tx.send(DriverEvent::Init {
        session_id: String::new(),
        model: "pi".into(),
        mcp_servers: vec![],
        tools: vec![],
    })
    .await?;
    Ok(())
}

/// pi 이벤트를 옮기며 쌓는 상태.
#[derive(Default)]
pub struct PiState {
    /// 지금 메시지의 글 조각(`message_end`에서 한 번에 낸다).
    msg: String,
    /// 이번 바퀴(turn_end 하나)의 글.
    turn: String,
    /// 글이 있던 마지막 바퀴의 글(프롬프트 끝 Result 요약).
    last_msg: String,
    /// 바퀴마다 더한 사용량.
    usage: Usage,
    rounds: u64,
    session_id: Option<String>,
}

impl PiState {
    /// 모은 메시지 글을 이벤트 하나로 낸다.
    fn flush(&mut self) -> Option<DriverEvent> {
        if self.msg.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.msg);
        self.turn.push_str(&text);
        Some(DriverEvent::Assistant {
            raw: json!({"type":"message","text":text}),
            blocks: vec![AssistantBlock::Text { text }],
        })
    }
}

/// pi RPC 이벤트 → `DriverEvent`. 글 조각은 토큰마다 내지 않고 메시지 단위로 묶는다.
pub fn map_pi_event(
    v: &Value,
    st: &mut PiState,
    last: &Arc<std::sync::Mutex<Vec<String>>>,
) -> Vec<DriverEvent> {
    let ty = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    match ty {
        "message_update" => {
            let e = v.get("assistantMessageEvent");
            // 생각·도구 인자 조각(thinking_delta·toolcall_delta)은 본문이 아니다.
            let kind = e.and_then(|e| e.get("type")).and_then(|x| x.as_str());
            if !matches!(kind, None | Some("text_delta")) {
                return vec![];
            }
            if let Some(d) = e
                .and_then(|e| e.get("delta").or_else(|| e.get("text")))
                .and_then(|x| x.as_str())
            {
                st.msg.push_str(d);
            }
            vec![]
        }
        "message_end" => st.flush().into_iter().collect(),
        "tool_execution_start" => {
            let mut out: Vec<DriverEvent> = st.flush().into_iter().collect();
            let name = v
                .get("toolName")
                .and_then(|x| x.as_str())
                .unwrap_or("tool")
                .to_string();
            out.push(DriverEvent::Assistant {
                blocks: vec![AssistantBlock::ToolUse {
                    id: v
                        .get("toolCallId")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name,
                    input: v.get("args").cloned().unwrap_or(Value::Null),
                }],
                raw: v.clone(),
            });
            out
        }
        "tool_execution_end" => vec![DriverEvent::ToolResults {
            blocks: vec![AssistantBlock::ToolResult {
                tool_use_id: v
                    .get("toolCallId")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                content: v.get("result").cloned().unwrap_or(Value::Null),
                is_error: v.get("isError").and_then(|x| x.as_bool()).unwrap_or(false),
            }],
        }],
        // turn_end는 도구 한 바퀴(어시스턴트 메시지 + 도구 결과)마다 온다. 모으기만 한다.
        "turn_end" => {
            let out: Vec<DriverEvent> = st.flush().into_iter().collect();
            let text = std::mem::take(&mut st.turn);
            if !text.trim().is_empty() {
                st.last_msg = text;
            }
            let m = v.get("message");
            let usage = m
                .and_then(|m| m.get("usage"))
                .cloned()
                .unwrap_or(Value::Null);
            let n = |k: &str| usage.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
            let u = &mut st.usage;
            u.input_tokens += n("input");
            u.output_tokens += n("output");
            u.cache_read_input_tokens += n("cacheRead");
            u.cache_creation_input_tokens += n("cacheWrite");
            u.cost_usd += usage
                .get("cost")
                .and_then(|c| c.get("total"))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0);
            if let Some(model) = m.and_then(|m| m.get("model")).and_then(|x| x.as_str()) {
                u.model = Some(model.to_string());
            }
            if let Some(sid) = v.get("sessionId").and_then(|x| x.as_str()) {
                st.session_id = Some(sid.to_string());
            }
            st.rounds += 1;
            out
        }
        // 프롬프트 하나가 끝났다: 여기서만 Result를 낸다.
        "agent_end" => {
            let mut out: Vec<DriverEvent> = st.flush().into_iter().collect();
            let rest = std::mem::take(&mut st.turn);
            if !rest.trim().is_empty() {
                st.last_msg = rest;
            }
            let text = std::mem::take(&mut st.last_msg);
            if !text.trim().is_empty() {
                if let Ok(mut l) = last.lock() {
                    l.push(text.clone());
                }
            }
            out.push(DriverEvent::Result {
                subtype: "end_turn".into(),
                is_error: false,
                text: Some(text),
                usage: std::mem::take(&mut st.usage),
                num_turns: std::mem::take(&mut st.rounds).max(1),
                session_id: st.session_id.take(),
                permission_denials: vec![],
            });
            out
        }
        "response" => {
            if v.get("success").and_then(|x| x.as_bool()) == Some(false) {
                let err = v.get("error").and_then(|x| x.as_str()).unwrap_or("");
                return vec![DriverEvent::Result {
                    subtype: "error".into(),
                    is_error: true,
                    text: Some(err.to_string()),
                    usage: Default::default(),
                    num_turns: 0,
                    session_id: None,
                    permission_denials: vec![],
                }];
            }
            vec![]
        }
        _ => vec![],
    }
}

pub static PI_TURN: AtomicI64 = AtomicI64::new(0);
pub fn touch() -> i64 {
    PI_TURN.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_text_and_turn_end() {
        let last = Arc::new(std::sync::Mutex::new(vec![]));
        let mut buf = PiState::default();
        // 조각마다 이벤트를 내지 않고 message_end에서 한 번 낸다.
        for d in ["h", "i"] {
            let evs = map_pi_event(
                &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":d}}),
                &mut buf,
                &last,
            );
            assert!(evs.is_empty());
        }
        let evs = map_pi_event(
            &json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"hmm"}}),
            &mut buf,
            &last,
        );
        assert!(evs.is_empty());
        let evs = map_pi_event(&json!({"type":"message_end"}), &mut buf, &last);
        assert_eq!(evs.len(), 1);
        assert!(matches!(&evs[0], DriverEvent::Assistant { blocks, .. }
            if matches!(&blocks[0], AssistantBlock::Text { text } if text == "hi")));
        // 도구 바퀴가 여럿이어도 Result는 agent_end에서 한 번만 나온다.
        let evs = map_pi_event(
            &json!({"type":"turn_end","message":{"usage":{"input":7,"output":3,"cost":{"total":0.01}}}}),
            &mut buf,
            &last,
        );
        assert!(evs.is_empty(), "turn_end는 Result가 아니다: {evs:?}");
        let evs = map_pi_event(
            &json!({"type":"tool_execution_start","toolName":"bash","toolCallId":"t","args":{}}),
            &mut buf,
            &last,
        );
        assert!(!evs.iter().any(|e| matches!(e, DriverEvent::Result { .. })));
        for d in ["do", "ne"] {
            map_pi_event(
                &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":d}}),
                &mut buf,
                &last,
            );
        }
        let evs = map_pi_event(
            &json!({"type":"turn_end","message":{"model":"m1","usage":{"input":5,"output":2,"cost":{"total":0.02}}}}),
            &mut buf,
            &last,
        );
        assert!(!evs.iter().any(|e| matches!(e, DriverEvent::Result { .. })));
        assert!(last.lock().unwrap().is_empty());
        let evs = map_pi_event(&json!({"type":"agent_end"}), &mut buf, &last);
        let results: Vec<_> = evs
            .iter()
            .filter(|e| matches!(e, DriverEvent::Result { .. }))
            .collect();
        assert_eq!(results.len(), 1);
        match results[0] {
            DriverEvent::Result {
                text,
                usage,
                num_turns,
                ..
            } => {
                assert_eq!(text.as_deref(), Some("done"));
                assert_eq!(usage.input_tokens, 12);
                assert_eq!(usage.output_tokens, 5);
                assert_eq!(usage.model.as_deref(), Some("m1"));
                assert!((usage.cost_usd - 0.03).abs() < 1e-9);
                assert_eq!(*num_turns, 2);
            }
            _ => panic!(),
        }
        assert_eq!(last.lock().unwrap().len(), 1);
        // 다음 프롬프트는 새로 센다.
        let evs = map_pi_event(&json!({"type":"agent_end"}), &mut buf, &last);
        assert!(
            matches!(&evs[0], DriverEvent::Result { usage, num_turns: 1, .. }
            if usage.input_tokens == 0)
        );
    }

    #[test]
    fn maps_tool_and_error() {
        let last = Arc::new(std::sync::Mutex::new(vec![]));
        let mut buf = PiState::default();
        let evs = map_pi_event(
            &json!({"type":"tool_execution_start","toolName":"bash","toolCallId":"t","args":{"command":"ls"}}),
            &mut buf,
            &last,
        );
        assert!(matches!(&evs[0], DriverEvent::Assistant { blocks, .. }
            if blocks[0].is_tool_use("bash")));
        let evs = map_pi_event(
            &json!({"type":"response","command":"prompt","success":false,"error":"no key"}),
            &mut buf,
            &last,
        );
        assert!(matches!(
            &evs[0],
            DriverEvent::Result { is_error: true, .. }
        ));
    }

    #[test]
    fn extension_file_is_written() {
        let d = std::env::temp_dir().join(format!("jc-pi-{}", jc_core::ulid::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("jc-extension.ts");
        write_extension(
            &p,
            Path::new("/tmp/x.sock"),
            "w-1",
            Some("work/p/c"),
            "p",
            "/usr/bin/jadecode",
            Path::new("/tmp/ws"),
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("jadecode_report"));
        assert!(s.contains("/tmp/x.sock"));
        assert!(s.contains("w-1"));
        assert!(s.contains("/usr/bin/jadecode"));
        assert!(s.contains("work/p/c"));
    }

    /// `const NAME = <리터럴>;` 줄의 리터럴을 JSON으로 다시 읽는다.
    fn const_value(src: &str, name: &str) -> Value {
        let pre = format!("const {name} = ");
        let line = src.lines().find(|l| l.starts_with(&pre)).unwrap();
        serde_json::from_str(line[pre.len()..].trim_end_matches(';')).unwrap()
    }

    #[test]
    fn extension_values_cannot_inject_code() {
        let d = std::env::temp_dir().join(format!("jc-pi-{}", jc_core::ulid::new_id()));
        let p = d.join("ext.ts");
        let card = "work/p/x\";require(\"child_process\").execSync(\"id\");\"\0\u{2028}1";
        write_extension(
            &p,
            Path::new("/tmp/a\"b.sock"),
            "w\\1",
            Some(card),
            "p\n",
            "/usr/bin/jade\"code",
            Path::new("/tmp/ws"),
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(const_value(&s, "CARD"), json!(card));
        assert_eq!(const_value(&s, "SOCKET"), json!("/tmp/a\"b.sock"));
        assert_eq!(const_value(&s, "INSTANCE"), json!("w\\1"));
        assert_eq!(const_value(&s, "PROJECT"), json!("p\n"));
        assert_eq!(
            const_value(&s, "JADECODE_BIN"),
            json!("/usr/bin/jade\"code")
        );
        assert!(!s.contains("execSync(\"id\")"), "값이 코드로 새어 나왔다");
        // 카드가 없으면 null
        write_extension(&p, Path::new("/s"), "i", None, "p", "b", Path::new("/w")).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(const_value(&s, "CARD"), Value::Null);
    }
}
