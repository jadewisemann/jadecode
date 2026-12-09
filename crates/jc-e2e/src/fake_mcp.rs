//! 가짜 에이전트들이 함께 쓰는 jadecode-mcp 클라이언트(stdio JSON-RPC).
//! `jc-fake-agent`(claude 자리)와 `jc-fake-acp`(ACP 자리)가 `#[path]`로 넣는다.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

/// jadecode-mcp에 `initialize`로 알리는 MCP 판. 실제 claude가 보내는 값과 같게 둔다.
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// jadecode-mcp와 stdio JSON-RPC로 대화한다.
pub struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    /// claude의 `--mcp-config` 파일(`mcpServers.jadecode`)로 띄운다.
    #[allow(dead_code)]
    pub fn spawn(config: &Path) -> Result<Self> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(config)?)?;
        let s = &v["mcpServers"]["jadecode"];
        let cmd = s["command"].as_str().context("mcp command")?;
        let args: Vec<String> = s["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let env: Vec<(String, String)> = s["env"]
            .as_object()
            .map(|e| {
                e.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        Self::spawn_cmd(cmd, &args, &env)
    }

    /// 명령·인자·환경으로 띄운다(ACP `mcpServers` 항목이 이 꼴이다).
    pub fn spawn_cmd(cmd: &str, args: &[String], env: &[(String, String)]) -> Result<Self> {
        let mut c = Command::new(cmd);
        c.args(args);
        for (k, v) in env {
            c.env(k, v);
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
            json!({"protocolVersion":MCP_PROTOCOL_VERSION,"capabilities":{},"clientInfo":{"name":"jc-fake-agent","version":"0"}}),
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
    pub fn call(&mut self, name: &str, args: Value) -> Result<(bool, Value)> {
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
