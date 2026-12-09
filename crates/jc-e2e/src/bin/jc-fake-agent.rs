//! 대본대로 움직이는 가짜 `claude`.
//!
//! 서버는 `claude -p --input-format stream-json --output-format stream-json ...`을 띄운다.
//! 이 바이너리는 그 자리에 앉아 같은 줄을 주고받는다. 판단은 대본(JSON)이 한다.
//!
//! - 봇 이름은 `--model fake:<봇>`에서 읽는다. 없으면 MCP 인자의 `--role`을 쓴다.
//! - 들어온 사용자 메시지에 `on` 문자열이 들어 있는 첫 규칙을 고르고 `do`의 동작을 차례로 한다.
//! - MCP 도구는 `--mcp-config`에 적힌 jadecode-mcp를 직접 띄워 부른다(실제 claude와 같은 경로).
//! - Bash는 `settings.json`의 allow/deny를 먼저 보고, 어느 쪽도 아니면 권한 도구에 묻는다.
//! - 규칙 발화 기록과 저장 변수는 인스턴스 폴더의 `fake-state.json`에 남겨 `--resume` 뒤에도 이어진다.
//!
//! 사용: `jc-fake-agent --script <대본.json> <claude 인자...>`

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// stdout 한 줄(stream-json). 서버가 줄 단위로 읽으므로 바로 비운다.
fn emit(v: Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

/// jadecode-mcp와 stdio JSON-RPC로 대화한다.
struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn spawn(config: &Path) -> Result<Self> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(config)?)?;
        let s = &v["mcpServers"]["jadecode"];
        let cmd = s["command"].as_str().context("mcp command")?;
        let mut c = Command::new(cmd);
        if let Some(a) = s["args"].as_array() {
            c.args(a.iter().filter_map(|x| x.as_str()));
        }
        if let Some(e) = s["env"].as_object() {
            for (k, v) in e {
                if let Some(v) = v.as_str() {
                    c.env(k, v);
                }
            }
        }
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("spawn {cmd}"))?;
        let stdin = child.stdin.take().context("mcp stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("mcp stdout")?);
        let mut m = Mcp {
            child,
            stdin: Some(stdin),
            stdout,
            next_id: 1,
        };
        m.request(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"jc-fake-agent","version":"0"}}),
        )?;
        m.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(m)
    }

    fn write(&mut self, v: Value) -> Result<()> {
        let w = self.stdin.as_mut().context("mcp stdin closed")?;
        writeln!(w, "{v}")?;
        w.flush()?;
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.stdout.read_line(&mut line)? == 0 {
                bail!("mcp closed");
            }
            let v: Value = match serde_json::from_str(line.trim()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v["id"].as_u64() == Some(id) {
                if let Some(e) = v.get("error") {
                    bail!("mcp error: {e}");
                }
                return Ok(v["result"].clone());
            }
        }
    }

    /// 도구 하나를 부르고 (오류 여부, 결과 본문)을 돌려준다. 본문이 JSON이면 해석한다.
    fn call(&mut self, name: &str, args: Value) -> Result<(bool, Value)> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}))?;
        let is_error = r["isError"].as_bool().unwrap_or(false);
        let text = r["content"][0]["text"].as_str().unwrap_or("").to_string();
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok((is_error, body))
    }
}

impl Drop for Mcp {
    /// stdin을 닫아 스스로 끝나게 한다(SIGKILL이면 커버리지 기록이 남지 않는다). 1초 뒤에도 살아 있으면 죽인다.
    fn drop(&mut self) {
        self.stdin.take();
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 규칙 발화 기록과 저장 변수. `--resume` 뒤에도 이어진다.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct State {
    fired: BTreeMap<String, u64>,
    vars: BTreeMap<String, String>,
    turns: u64,
}

struct Agent {
    bot: String,
    session_id: String,
    model: String,
    cwd: PathBuf,
    rules: Vec<Value>,
    state: State,
    state_file: PathBuf,
    builtins: BTreeMap<String, String>,
    settings: Value,
    mcp_config: PathBuf,
    mcp: Option<Mcp>,
    inbox: Receiver<Value>,
    queued: Vec<Value>,
    tool_seq: u64,
}

/// `Bash(git push:*)` 같은 규칙이 명령에 맞는가.
fn rule_matches(rule: &str, tool: &str, command: &str) -> bool {
    let Some(rest) = rule.strip_prefix(tool) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    match inner.strip_suffix(":*").or_else(|| inner.strip_suffix('*')) {
        Some(prefix) => command.starts_with(prefix.trim_end()),
        None => command == inner,
    }
}

impl Agent {
    fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(&self.state) {
            let _ = std::fs::write(&self.state_file, s);
        }
    }

    fn mcp(&mut self) -> Result<&mut Mcp> {
        if self.mcp.is_none() {
            self.mcp = Some(Mcp::spawn(&self.mcp_config)?);
        }
        Ok(self.mcp.as_mut().unwrap())
    }

    /// `${이름}`을 저장 변수와 기본 변수로 바꾼다. 문자열 안쪽까지 재귀로 돈다.
    fn expand(&self, v: &Value, msg: &str) -> Value {
        match v {
            Value::String(s) => {
                let mut out = s.clone();
                for (k, val) in self.state.vars.iter().chain(self.builtins.iter()) {
                    out = out.replace(&format!("${{{k}}}"), val);
                }
                out = out.replace("${msg}", msg);
                // 값 하나만 넣은 자리(`"${upto}"`)가 정수면 정수로 넘긴다(도구 인자가 숫자일 때).
                if s.starts_with("${") && s.ends_with('}') && !s[2..].contains("${") {
                    if let Ok(n) = out.parse::<u64>() {
                        return json!(n);
                    }
                }
                Value::String(out)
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

    fn next_tool_id(&mut self) -> String {
        self.tool_seq += 1;
        format!("toolu_fake_{}_{}", self.state.turns, self.tool_seq)
    }

    fn tool_use(&mut self, name: &str, input: &Value) -> String {
        let id = self.next_tool_id();
        emit(
            json!({"type":"assistant","session_id":self.session_id,"message":{
            "role":"assistant","model":self.model,
            "content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}),
        );
        id
    }

    fn tool_result(&self, id: &str, content: &str, is_error: bool) {
        emit(
            json!({"type":"user","session_id":self.session_id,"message":{
            "role":"user",
            "content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}}),
        );
    }

    fn say(&self, text: &str) {
        emit(
            json!({"type":"assistant","session_id":self.session_id,"message":{
            "role":"assistant","model":self.model,"content":[{"type":"text","text":text}]}}),
        );
    }

    /// settings.json의 deny → allow 순으로 보고, 둘 다 아니면 권한 도구에 묻는다.
    /// (허용 여부, 거절 이유)
    fn permit(
        &mut self,
        tool: &str,
        input: &Value,
        subject: &str,
        id: &str,
    ) -> Result<(bool, String)> {
        let list = |k: &str| -> Vec<String> {
            self.settings["permissions"][k]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        if list("deny").iter().any(|r| rule_matches(r, tool, subject)) {
            return Ok((false, "denied by settings".into()));
        }
        if list("allow").iter().any(|r| rule_matches(r, tool, subject)) {
            return Ok((true, String::new()));
        }
        let (err, body) = self.mcp()?.call(
            "permission",
            json!({"tool_name": tool, "input": input, "tool_use_id": id}),
        )?;
        if err {
            return Ok((false, body.to_string()));
        }
        let allow = body["behavior"].as_str() == Some("allow");
        Ok((allow, body["message"].as_str().unwrap_or("").to_string()))
    }

    /// 턴 사이에 들어온 제어 요청을 처리한다. 중단이 오면 true.
    fn poll_interrupt(&mut self) -> bool {
        loop {
            match self.inbox.try_recv() {
                Ok(v) if v["type"] == "control_request" => {
                    emit(json!({"type":"control_response","response":{
                        "subtype":"success","request_id":v["request_id"]}}));
                    if v["request"]["subtype"] == "interrupt" {
                        return true;
                    }
                }
                Ok(v) => self.queued.push(v),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    /// 동작 하나. 턴을 끝내야 하면 `Some(결과)`를 돌려준다.
    fn act(&mut self, a: &Value, msg: &str) -> Result<Option<(bool, String)>> {
        let a = self.expand(a, msg);
        if let Some(t) = a.get("say").and_then(|x| x.as_str()) {
            self.say(t);
        } else if let Some(tool) = a.get("mcp").and_then(|x| x.as_str()) {
            let args = a.get("args").cloned().unwrap_or(json!({}));
            let id = self.tool_use(&format!("mcp__jadecode__{tool}"), &args);
            let (err, body) = self.mcp()?.call(tool, args)?;
            self.tool_result(&id, &body.to_string(), err);
            if err && a.get("expect_error").is_none() {
                bail!("mcp {tool} failed: {body}");
            }
            if let Some(name) = a.get("save").and_then(|x| x.as_str()) {
                let ptr = a.get("pick").and_then(|x| x.as_str()).unwrap_or("");
                let picked = body.pointer(ptr).cloned().unwrap_or(Value::Null);
                let s = match picked {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                self.state.vars.insert(name.to_string(), s);
                self.save();
            }
        } else if let Some(cmd) = a.get("bash").and_then(|x| x.as_str()) {
            let input = json!({"command": cmd});
            let id = self.tool_use("Bash", &input);
            let (ok, why) = self.permit("Bash", &input, cmd, &id)?;
            if !ok {
                self.tool_result(&id, &format!("permission denied: {why}"), true);
            } else {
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
                self.tool_result(&id, &text, !out.status.success());
            }
        } else if let Some(path) = a.get("write").and_then(|x| x.as_str()) {
            let content = a.get("content").and_then(|x| x.as_str()).unwrap_or("");
            let p = self.cwd.join(path);
            let input = json!({"file_path": p.display().to_string(), "content": content});
            let id = self.tool_use("Write", &input);
            // acceptEdits: 작업 폴더 안 쓰기는 묻지 않는다. 밖이면 권한 도구에 묻는다.
            let inside = p.starts_with(&self.cwd) && !path.contains("..");
            let (ok, why) = if inside {
                (true, String::new())
            } else {
                self.permit("Write", &input, &p.display().to_string(), &id)?
            };
            if ok {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(&p, content)?;
                #[cfg(unix)]
                if let Some(m) = a.get("mode").and_then(|x| x.as_u64()) {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m as u32))?;
                }
                self.tool_result(&id, "ok", false);
            } else {
                self.tool_result(&id, &format!("permission denied: {why}"), true);
            }
        } else if let Some(ms) = a.get("sleep_ms").and_then(|x| x.as_u64()) {
            let mut left = ms;
            while left > 0 {
                let step = left.min(20);
                std::thread::sleep(Duration::from_millis(step));
                left -= step;
                if self.poll_interrupt() {
                    return Ok(Some((false, "interrupted".into())));
                }
            }
        } else if let Some(code) = a.get("exit").and_then(|x| x.as_i64()) {
            // 비정상 종료 흉내. 서버는 같은 세션으로 --resume 해야 한다.
            self.save();
            self.mcp.take();
            std::process::exit(code as i32);
        } else if let Some(m) = a.get("fail_turn").and_then(|x| x.as_str()) {
            return Ok(Some((true, m.to_string())));
        } else if let Some(k) = a.get("set").and_then(|x| x.as_object()) {
            for (name, v) in k {
                self.state
                    .vars
                    .insert(name.clone(), v.as_str().unwrap_or("").to_string());
            }
            self.save();
        } else {
            bail!("unknown action {a}");
        }
        Ok(None)
    }

    fn pick_rule(&self, msg: &str) -> Option<(usize, Value)> {
        self.rules.iter().enumerate().find_map(|(i, r)| {
            let key = format!("{}#{i}", self.bot);
            let fired = self.state.fired.get(&key).copied().unwrap_or(0);
            if r["once"].as_bool() == Some(true) && fired > 0 {
                return None;
            }
            let on = r["on"].as_str().unwrap_or("");
            let hit = on.is_empty() || msg.contains(on);
            let not = r["unless"]
                .as_str()
                .map(|u| msg.contains(u))
                .unwrap_or(false);
            (hit && !not).then(|| (i, r.clone()))
        })
    }

    fn turn(&mut self, msg: &str) {
        self.state.turns += 1;
        self.tool_seq = 0;
        let tools: Vec<String> = ["Bash", "Write", "Read"]
            .iter()
            .map(|s| s.to_string())
            .chain(
                [
                    "report",
                    "ask",
                    "card_add",
                    "card_advance",
                    "instance_start",
                    "send",
                    "reply",
                    "permission",
                ]
                .iter()
                .map(|t| format!("mcp__jadecode__{t}")),
            )
            .collect();
        emit(
            json!({"type":"system","subtype":"init","session_id":self.session_id,"model":self.model,
            "cwd":self.cwd.display().to_string(),
            "mcp_servers":[{"name":"jadecode","status":"connected"}],"tools":tools}),
        );
        let mut outcome = (false, String::from("ok"));
        if let Some((i, rule)) = self.pick_rule(msg) {
            *self
                .state
                .fired
                .entry(format!("{}#{i}", self.bot))
                .or_insert(0) += 1;
            // `capture = { 이름 = "앞말" }`: 메시지에서 앞말 바로 뒤의 낱말(공백·괄호 전까지)을 변수로 둔다.
            if let Some(c) = rule["capture"].as_object() {
                for (name, prefix) in c {
                    let prefix = prefix.as_str().unwrap_or("");
                    if let Some(pos) = msg.rfind(prefix) {
                        let word: String = msg[pos + prefix.len()..]
                            .chars()
                            .take_while(|ch| !ch.is_whitespace() && !"()`,.:".contains(*ch))
                            .collect();
                        self.state.vars.insert(name.clone(), word);
                    }
                }
            }
            self.save();
            for a in rule["do"].as_array().cloned().unwrap_or_default() {
                match self.act(&a, msg) {
                    Ok(None) => {}
                    Ok(Some(r)) => {
                        outcome = r;
                        break;
                    }
                    Err(e) => {
                        outcome = (true, e.to_string());
                        break;
                    }
                }
            }
        } else {
            self.say("(대본에 맞는 규칙이 없다)");
        }
        let (is_error, text) = outcome;
        emit(
            json!({"type":"result","subtype": if is_error {"error_during_execution"} else {"success"},
            "is_error":is_error,"result":text,"num_turns":1,"session_id":self.session_id,
            "usage":{"input_tokens":120,"output_tokens":30},"total_cost_usd":0.0005,
            "permission_denials":[]}),
        );
    }
}

fn user_text(v: &Value) -> String {
    let c = &v["message"]["content"];
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("0.0.0 (jc-fake-agent)");
        return Ok(());
    }
    let script_path = arg(&args, "--script").context("--script")?;
    let script: Value = serde_json::from_str(&std::fs::read_to_string(&script_path)?)?;
    let mcp_config = PathBuf::from(arg(&args, "--mcp-config").context("--mcp-config")?);
    let state_dir = mcp_config.parent().unwrap_or(Path::new(".")).to_path_buf();
    let settings = arg(&args, "--settings")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}));
    let model = arg(&args, "--model").unwrap_or_else(|| "fake".into());
    let mcp_v: Value = serde_json::from_str(&std::fs::read_to_string(&mcp_config)?)?;
    let mcp_args: Vec<String> = mcp_v["mcpServers"]["jadecode"]["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let role = arg(&mcp_args, "--role").unwrap_or_else(|| "worker".into());
    let bot = model
        .strip_prefix("fake:")
        .map(String::from)
        .unwrap_or_else(|| role.clone());
    let session_id = arg(&args, "--resume")
        .or_else(|| arg(&args, "--session-id"))
        .unwrap_or_default();
    let cwd = std::env::current_dir()?;
    let rules = script["bots"][&bot]
        .as_array()
        .or_else(|| script["bots"][&role].as_array())
        .cloned()
        .unwrap_or_default();
    let state_file = state_dir.join("fake-state.json");
    let state: State = std::fs::read_to_string(&state_file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut builtins = BTreeMap::new();
    for (k, flag) in [
        ("card", "--card"),
        ("project", "--project"),
        ("instance", "--instance"),
    ] {
        builtins.insert(k.to_string(), arg(&mcp_args, flag).unwrap_or_default());
    }
    builtins.insert("cwd".into(), cwd.display().to_string());
    builtins.insert("bot".into(), bot.clone());

    // stdin은 따로 읽는다. 긴 동작 중에도 interrupt를 받을 수 있어야 한다.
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
        bot,
        session_id,
        model,
        cwd,
        rules,
        state,
        state_file,
        builtins,
        settings,
        mcp_config,
        mcp: None,
        inbox: rx,
        queued: vec![],
        tool_seq: 0,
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
        match v["type"].as_str() {
            Some("user") => {
                let text = user_text(&v);
                agent.turn(&text);
            }
            Some("control_request") => {
                emit(json!({"type":"control_response","response":{
                    "subtype":"success","request_id":v["request_id"]}}));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::rule_matches;

    #[test]
    fn settings_rules() {
        assert!(rule_matches(
            "Bash(git push:*)",
            "Bash",
            "git push origin x"
        ));
        assert!(!rule_matches("Bash(git push:*)", "Bash", "git status"));
        assert!(rule_matches("Bash(ls)", "Bash", "ls"));
        assert!(rule_matches("Bash", "Bash", "anything"));
        assert!(!rule_matches("Write", "Bash", "ls"));
    }
}
