//! 대본대로 움직이는 가짜 ACP 에이전트. 일반 ACP 봇(`agent = "acp"`, `command = [...]`)의 자리에 앉는다.
//!
//! 서버(클라이언트)와 stdin·stdout으로 ACP JSON-RPC를 주고받는다. 판단은 `jc-fake-agent`와 같은 대본이 한다.
//!
//! - `initialize` → `session/new`(받은 `mcpServers`의 jadecode-mcp를 직접 띄운다) → `session/prompt`마다 한 턴.
//! - 봇 이름은 `--bot <이름>`, 없으면 MCP 인자의 `--role`.
//! - 동작: `say`(agent_message_chunk), `mcp`(도구 호출), `write`(클라이언트 `fs/write_text_file`),
//!   `bash`(`session/request_permission`으로 묻고 허락되면 돌린다), `sleep_ms`, `fail_turn`, `set`, `exit`.
//! - 발화 기록은 프로세스 안에만 둔다(ACP는 다시 띄우면 새 세션이다).
//!
//! 사용: `jc-fake-acp --script <대본.json> [--bot <이름>]`

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use jc_core::cli_args::flag;

#[path = "../fake_mcp.rs"]
mod fake_mcp;
use fake_mcp::Mcp;

/// stdout 한 줄. 서버가 줄 단위로 읽으므로 바로 비운다.
fn emit(v: Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

/// `session/new`로 받은 jadecode MCP 서버(명령, 인자, 환경).
type McpServer = (String, Vec<String>, Vec<(String, String)>);

struct Agent {
    script: Value,
    bot_flag: Option<String>,
    bot: String,
    session_id: String,
    cwd: PathBuf,
    rules: Vec<Value>,
    fired: BTreeMap<usize, u64>,
    vars: BTreeMap<String, String>,
    builtins: BTreeMap<String, String>,
    mcp_server: Option<McpServer>,
    mcp: Option<Mcp>,
    inbox: Receiver<Value>,
    /// 턴 도중 받은 요청(다음 차례에 처리한다).
    queued: Vec<Value>,
    next_id: u64,
    tool_seq: u64,
    cancelled: bool,
}

impl Agent {
    fn update(&self, update: Value) {
        emit(json!({"jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":self.session_id,"update":update}}));
    }

    fn say(&self, text: &str) {
        self.update(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}),
        );
    }

    fn tool_start(&mut self, title: &str, kind: &str, input: &Value) -> String {
        self.tool_seq += 1;
        let id = format!("call_fake_{}", self.tool_seq);
        self.update(
            json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,
            "kind":kind,"status":"pending","rawInput":input}),
        );
        id
    }

    fn tool_end(&self, id: &str, text: &str, failed: bool) {
        self.update(json!({"sessionUpdate":"tool_call_update","toolCallId":id,
            "status": if failed {"failed"} else {"completed"},
            "content":[{"type":"content","content":{"type":"text","text":text}}]}));
    }

    /// 클라이언트에 요청을 보내고 답을 기다린다. 그 사이에 온 다른 줄은 쌓아 둔다.
    fn ask_client(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        emit(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let v = self
                .inbox
                .recv_timeout(Duration::from_secs(60))
                .context("클라이언트가 답하지 않는다")?;
            if v.get("method").is_none() && v["id"].as_u64() == Some(id) {
                return Ok(v);
            }
            self.note(v);
        }
    }

    /// 턴 도중 받은 줄: 취소 알림은 표시만, 나머지는 쌓는다.
    fn note(&mut self, v: Value) {
        if v["method"] == "session/cancel" {
            self.cancelled = true;
        } else {
            self.queued.push(v);
        }
    }

    fn mcp(&mut self) -> Result<&mut Mcp> {
        if self.mcp.is_none() {
            let (cmd, args, env) = self.mcp_server.clone().context("mcpServers가 없다")?;
            self.mcp = Some(Mcp::spawn_cmd(&cmd, &args, &env)?);
        }
        Ok(self.mcp.as_mut().unwrap())
    }

    /// `${이름}`을 저장 변수와 기본 변수로 바꾼다.
    fn expand(&self, v: &Value, msg: &str) -> Value {
        match v {
            Value::String(s) => {
                let mut out = s.clone();
                for (k, val) in self.vars.iter().chain(self.builtins.iter()) {
                    out = out.replace(&format!("${{{k}}}"), val);
                }
                Value::String(out.replace("${msg}", msg))
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| self.expand(x, msg)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), self.expand(x, msg)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// 동작 하나. 턴을 오류로 끝내야 하면 `Some(까닭)`.
    fn act(&mut self, a: &Value, msg: &str) -> Result<Option<String>> {
        let a = self.expand(a, msg);
        if let Some(t) = a["say"].as_str() {
            self.say(t);
        } else if let Some(tool) = a["mcp"].as_str() {
            let args = a.get("args").cloned().unwrap_or(json!({}));
            let id = self.tool_start(&format!("mcp__jadecode__{tool}"), "other", &args);
            let (err, body) = self.mcp()?.call(tool, args)?;
            self.tool_end(&id, &body.to_string(), err);
            if err && a.get("expect_error").is_none() {
                bail!("mcp {tool} failed: {body}");
            }
            if let Some(name) = a["save"].as_str() {
                let picked = body
                    .pointer(a["pick"].as_str().unwrap_or(""))
                    .cloned()
                    .unwrap_or(Value::Null);
                let s = match picked {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                self.vars.insert(name.to_string(), s);
            }
        } else if let Some(path) = a["write"].as_str() {
            // ACP는 클라이언트가 쓴다. 범위 밖이면 클라이언트가 거절한다.
            let p = self.cwd.join(path);
            let content = a["content"].as_str().unwrap_or("");
            let input = json!({"path": p.display().to_string(), "content": content});
            let id = self.tool_start(&format!("Write {path}"), "edit", &input);
            let r = self.ask_client(
                "fs/write_text_file",
                json!({"sessionId":self.session_id,"path":p.display().to_string(),"content":content}),
            )?;
            match r.get("error") {
                Some(e) => self.tool_end(&id, &e.to_string(), true),
                None => self.tool_end(&id, "ok", false),
            }
        } else if let Some(cmd) = a["bash"].as_str() {
            let input = json!({"command": cmd});
            let id = self.tool_start(cmd, "execute", &input);
            let r = self.ask_client(
                "session/request_permission",
                json!({"sessionId":self.session_id,
                    "toolCall":{"toolCallId":id,"title":cmd,"kind":"execute","rawInput":input},
                    "options":[
                        {"optionId":"allow","name":"허용","kind":"allow_once"},
                        {"optionId":"reject","name":"거절","kind":"reject_once"}]}),
            )?;
            if r["result"]["outcome"]["optionId"] == "allow" {
                let out = Command::new("sh")
                    .arg("-c")
                    .arg(cmd)
                    .current_dir(&self.cwd)
                    .output()?;
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                self.tool_end(&id, &text, !out.status.success());
            } else {
                self.tool_end(&id, "permission denied", true);
            }
        } else if let Some(ms) = a["sleep_ms"].as_u64() {
            let deadline = std::time::Instant::now() + Duration::from_millis(ms);
            while std::time::Instant::now() < deadline {
                if let Ok(v) = self.inbox.recv_timeout(Duration::from_millis(20)) {
                    self.note(v);
                }
                if self.cancelled {
                    return Ok(None);
                }
            }
        } else if let Some(m) = a["fail_turn"].as_str() {
            return Ok(Some(m.to_string()));
        } else if let Some(k) = a["set"].as_object() {
            for (name, v) in k {
                self.vars
                    .insert(name.clone(), v.as_str().unwrap_or("").to_string());
            }
        } else if let Some(code) = a["exit"].as_i64() {
            self.mcp.take();
            std::process::exit(code as i32);
        } else {
            bail!("unknown action {a}");
        }
        Ok(None)
    }

    fn pick_rule(&self, msg: &str) -> Option<(usize, Value)> {
        self.rules.iter().enumerate().find_map(|(i, r)| {
            if r["once"].as_bool() == Some(true) && self.fired.get(&i).copied().unwrap_or(0) > 0 {
                return None;
            }
            let on = r["on"].as_str().unwrap_or("");
            let hit = on.is_empty() || msg.contains(on);
            let not = r["unless"].as_str().is_some_and(|u| msg.contains(u));
            (hit && !not).then(|| (i, r.clone()))
        })
    }

    /// `session/prompt` 한 번. 답은 `stopReason`(또는 오류).
    fn turn(&mut self, id: Value, params: &Value) {
        self.cancelled = false;
        let msg = params["prompt"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let mut failed: Option<String> = None;
        match self.pick_rule(&msg) {
            Some((i, rule)) => {
                *self.fired.entry(i).or_insert(0) += 1;
                for a in rule["do"].as_array().cloned().unwrap_or_default() {
                    match self.act(&a, &msg) {
                        Ok(None) if self.cancelled => break,
                        Ok(None) => {}
                        Ok(Some(why)) => {
                            failed = Some(why);
                            break;
                        }
                        Err(e) => {
                            failed = Some(e.to_string());
                            break;
                        }
                    }
                }
            }
            None => self.say("(대본에 맞는 규칙이 없다)"),
        }
        let reply = match failed {
            Some(why) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":why}}),
            None => json!({"jsonrpc":"2.0","id":id,"result":{
                "stopReason": if self.cancelled {"cancelled"} else {"end_turn"},
                "usage":{"inputTokens":120,"outputTokens":30}}}),
        };
        emit(reply);
    }

    /// `session/new`: 작업 폴더와 jadecode MCP 서버를 받는다.
    fn new_session(&mut self, params: &Value) -> Value {
        self.cwd = params["cwd"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let servers = params["mcpServers"].as_array().cloned().unwrap_or_default();
        if let Some(s) = servers.iter().find(|s| s["name"] == "jadecode") {
            let strs = |v: &Value| -> Vec<String> {
                v.as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let args = strs(&s["args"]);
            let env: Vec<(String, String)> = s["env"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|e| {
                            Some((
                                e["name"].as_str()?.to_string(),
                                e["value"].as_str()?.to_string(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            for (k, name) in [
                ("card", "--card"),
                ("project", "--project"),
                ("instance", "--instance"),
            ] {
                self.builtins
                    .insert(k.into(), flag(&args, name).unwrap_or_default());
            }
            let role = flag(&args, "--role").unwrap_or_else(|| "worker".into());
            self.bot = self.bot_flag.clone().unwrap_or_else(|| role.clone());
            self.rules = self.script["bots"][&self.bot]
                .as_array()
                .or_else(|| self.script["bots"][&role].as_array())
                .cloned()
                .unwrap_or_default();
            let cmd = s["command"].as_str().unwrap_or("").to_string();
            self.mcp_server = Some((cmd, args, env));
        }
        self.builtins
            .insert("cwd".into(), self.cwd.display().to_string());
        self.builtins.insert("bot".into(), self.bot.clone());
        self.session_id = format!("fake-acp-{}", std::process::id());
        json!({"sessionId": self.session_id})
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("0.0.0 (jc-fake-acp)");
        return Ok(());
    }
    let script_path = flag(&args, "--script").context("--script")?;
    let script: Value = serde_json::from_str(&std::fs::read_to_string(&script_path)?)?;

    // stdin은 따로 읽는다. 턴 도중에도 취소·응답을 받아야 한다.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });

    let mut agent = Agent {
        script,
        bot_flag: flag(&args, "--bot"),
        bot: String::new(),
        session_id: String::new(),
        cwd: std::env::current_dir()?,
        rules: vec![],
        fired: BTreeMap::new(),
        vars: BTreeMap::new(),
        builtins: BTreeMap::new(),
        mcp_server: None,
        mcp: None,
        inbox: rx,
        queued: vec![],
        next_id: 1000,
        tool_seq: 0,
        cancelled: false,
    };
    loop {
        let v = if agent.queued.is_empty() {
            match agent.inbox.recv() {
                Ok(v) => v,
                Err(_) => break, // stdin 닫힘 = 종료
            }
        } else {
            agent.queued.remove(0)
        };
        let id = v.get("id").cloned().unwrap_or(Value::Null);
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        match v["method"].as_str() {
            Some("initialize") => emit(json!({"jsonrpc":"2.0","id":id,"result":{
                "protocolVersion":1,
                "agentCapabilities":{"loadSession":false},
                "agentInfo":{"name":"jc-fake-acp","version":"0.0.0"}}})),
            Some("session/new") => {
                let r = agent.new_session(&params);
                emit(json!({"jsonrpc":"2.0","id":id,"result":r}));
            }
            Some("session/prompt") => agent.turn(id, &params),
            Some("session/cancel") => agent.cancelled = true,
            Some(m) if !id.is_null() => emit(json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32601,"message":format!("unsupported {m}")}})),
            _ => {}
        }
    }
    Ok(())
}
