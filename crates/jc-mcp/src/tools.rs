//! MCP 도구 정의와 처리. 전송(stdio)과 분리해 단위 테스트할 수 있게 한다.

use crate::rpc_client;
use anyhow::Result;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Worker,
    Orchestrator,
}

impl Role {
    pub fn parse(s: &str) -> Self {
        match s {
            "orchestrator" => Role::Orchestrator,
            _ => Role::Worker,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Worker => "worker",
            Role::Orchestrator => "orchestrator",
        }
    }
}

/// 한 인스턴스의 문맥: 누구인지, 어느 카드인지, 어디로 말하는지.
#[derive(Debug, Clone)]
pub struct Handle {
    pub role: Role,
    pub instance_id: String,
    pub card: Option<String>,
    pub project: String,
    pub socket: PathBuf,
}

pub struct Tools {
    pub handle: Handle,
    _lock: Mutex<()>,
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name": name, "description": description, "inputSchema": schema})
}

impl Tools {
    pub fn new(handle: Handle) -> Self {
        Self {
            handle,
            _lock: Mutex::new(()),
        }
    }

    /// 역할별 도구 목록. 권한 도구는 두 역할 모두에게 준다(권한 RPC가 여기로 온다).
    pub fn list(&self) -> Vec<Value> {
        let mut out = vec![];
        if self.handle.role == Role::Worker {
            out.push(tool(
                "report",
                "카드 작업 상황을 오케스트레이터에게 보고한다. 단계를 끝냈으면 status=done, 계속 일하는 중이면 progress, 막혔으면 blocked.",
                json!({
                    "type": "object",
                    "properties": {
                        "status": {"type": "string", "enum": ["done", "progress", "blocked"],
                                   "description": "done=단계 완료, progress=진행 중, blocked=막힘"},
                        "summary": {"type": "string", "description": "한두 문장 요약"},
                        "evidence": {"type": "array", "items": {"type": "string"},
                                     "description": "근거 파일·명령·링크"}
                    },
                    "required": ["status", "summary"]
                }),
            ));
            out.push(tool(
                "ask",
                "사람이나 오케스트레이터에게 질문한다. 답은 나중에 새 메시지로 온다. 묻고 나면 할 수 있는 일을 계속하거나 멈춘다.",
                json!({
                    "type": "object",
                    "properties": {
                        "question": {"type": "string"},
                        "options": {"type": "array", "items": {"type": "string"},
                                    "description": "고를 수 있는 답(선택)"}
                    },
                    "required": ["question"]
                }),
            ));
            out.push(tool(
                "propose",
                "사람 절차가 필요한 일을 제안한다(보호 브랜치 병합, 배포, 외부로 나가는 메시지, 예산 초과, 프로젝트 삭제). 직접 하지 말고 제안만 한다.",
                json!({
                    "type": "object",
                    "properties": {
                        "summary": {"type": "string", "description": "무엇을 승인받으려는가"},
                        "detail": {"type": "string", "description": "근거·명령·링크"}
                    },
                    "required": ["summary"]
                }),
            ));
            out.push(tool(
                "error",
                "진행할 수 없는 오류를 보고한다(도구 실패, 환경 문제).",
                json!({
                    "type": "object",
                    "properties": {"message": {"type": "string"}},
                    "required": ["message"]
                }),
            ));
            out.push(tool(
                "read_card",
                "이 카드의 task.md 전문을 읽는다.",
                json!({"type": "object", "properties": {}}),
            ));
        } else {
            out.push(tool(
                "ack",
                "받은 이벤트를 여기까지 처리했다고 기록한다. 다이제스트의 마지막 seq를 넣는다.",
                json!({
                    "type": "object",
                    "properties": {"upto": {"type": "integer", "description": "마지막으로 처리한 seq"}},
                    "required": ["upto"]
                }),
            ));
            out.push(tool(
                "send",
                "워커 인스턴스에게 메시지를 보낸다(다음 사용자 턴으로 들어간다).",
                json!({
                    "type": "object",
                    "properties": {
                        "instance": {"type": "string", "description": "인스턴스 id"},
                        "text": {"type": "string"},
                        "reply_to": {"type": "integer", "description": "응답하는 원래 메시지 seq(선택)"}
                    },
                    "required": ["instance", "text"]
                }),
            ));
            out.push(tool(
                "reply",
                "워커의 질문·보고에 답한다.",
                json!({
                    "type": "object",
                    "properties": {
                        "instance": {"type": "string"},
                        "text": {"type": "string"},
                        "reply_to": {"type": "integer"}
                    },
                    "required": ["instance", "text"]
                }),
            ));
            out.push(tool(
                "escalate",
                "사람 결정이 필요한 일을 올린다.",
                json!({
                    "type": "object",
                    "properties": {
                        "summary": {"type": "string"},
                        "detail": {"type": "string"},
                        "escalated_from": {"type": "integer"}
                    },
                    "required": ["summary"]
                }),
            ));
            out.push(tool(
                "card_add",
                "카드를 만든다. project·title 필수. path를 주면 그 단계 경로로 시작한다(기본 refine→implement→verify→pr→report).",
                json!({
                    "type": "object",
                    "properties": {
                        "project": {"type": "string"},
                        "title": {"type": "string"},
                        "path": {"type": "array", "items": {"type": "string"}},
                        "repos": {"type": "array", "items": {"type": "object"}},
                        "depends_on": {"type": "array", "items": {"type": "string"}},
                        "body": {"type": "string", "description": "task.md 본문(markdown)"}
                    },
                    "required": ["project", "title"]
                }),
            ));
            out.push(tool(
                "card_advance",
                "카드를 경로의 다음 단계로 옮긴다. 서버가 지금 단계의 종료 조건(사람이 정한 policy/stages.toml: 명령 성공·보고·리뷰 봇 판정·사람 승인)을 먼저 확인하고, 못 채우면 옮기지 않고 exit_unmet으로 거절한다(무엇이 모자란지 함께 온다). 사람 승인은 사람만 할 수 있다. 모자란 것을 채우거나 escalate로 사람에게 올려라.",
                json!({
                    "type": "object",
                    "properties": {"card": {"type": "string"}},
                    "required": ["card"]
                }),
            ));
            out.push(tool(
                "instance_start",
                "워커 인스턴스를 카드에 띄운다.",
                json!({
                    "type": "object",
                    "properties": {
                        "card": {"type": "string"},
                        "bot": {"type": "string", "description": "기본 worker"},
                        "model": {"type": "string"}
                    },
                    "required": ["card"]
                }),
            ));
            out.push(tool(
                "intake_list",
                "수집함(외부 사이클: 메신저·메일·이슈에서 들어온 일)을 본다. state: new|carded|reply_pending|archived|closed",
                json!({
                    "type": "object",
                    "properties": {"state": {"type": "string"}}
                }),
            ));
            out.push(tool(
                "intake_get",
                "수집 항목 하나의 원문을 읽는다.",
                json!({
                    "type": "object",
                    "properties": {"id": {"type": "string"}},
                    "required": ["id"]
                }),
            ));
            out.push(tool(
                "intake_triage",
                "수집 항목을 분류한다. decision=card면 카드를 만든다(원문 대신 title·brief·done_when만 카드에 들어간다). decision=archive면 보관한다.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "decision": {"type": "string", "enum": ["card", "archive"]},
                        "title": {"type": "string"},
                        "brief": {"type": "string", "description": "워커가 원문 없이 일할 수 있는 2~5문장 요약"},
                        "done_when": {"type": "string", "description": "완료 조건"},
                        "note": {"type": "string"}
                    },
                    "required": ["id", "decision"]
                }),
            ));
            out.push(tool(
                "read_event",
                "이벤트 이력을 읽는다.",
                json!({
                    "type": "object",
                    "properties": {
                        "topics": {"type": "array", "items": {"type": "string"}},
                        "limit": {"type": "integer"}
                    }
                }),
            ));
        }
        out.push(tool(
            "permission",
            "권한 요청 처리기(Claude Code가 부른다). jadecode 서버가 정책으로 답한다.",
            json!({
                "type": "object",
                "properties": {
                    "tool_name": {"type": "string"},
                    "input": {"type": "object"},
                    "tool_use_id": {"type": "string"}
                },
                "required": ["tool_name", "input"]
            }),
        ));
        out
    }

    /// 서버 호출 한 번. 연결은 호출마다 새로 연다.
    fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        rpc_client::call(&self.handle.socket, method, params)
    }

    /// 호출 하나를 처리하고 MCP `content` 응답을 만든다.
    pub fn call(&self, name: &str, args: &Value) -> Value {
        match self.call_inner(name, args) {
            Ok(v) => {
                json!({"content": [{"type": "text", "text": serde_json::to_string(&v).unwrap_or_default()}],
                            "isError": false})
            }
            Err(e) => {
                json!({"content": [{"type": "text", "text": format!("error: {e}")}], "isError": true})
            }
        }
    }

    fn topic(&self) -> String {
        match (&self.handle.card, self.handle.role) {
            (Some(c), _) => jc_core::topic::card_topic(c),
            (None, Role::Orchestrator) => format!("project/{}", self.handle.project),
            (None, Role::Worker) => "global".to_string(),
        }
    }

    fn call_inner(&self, name: &str, args: &Value) -> Result<Value> {
        let actor = json!({
            "role": self.handle.role.as_str(),
            "instance": self.handle.instance_id,
            "card": self.handle.card,
        });
        match name {
            "report" => {
                let status = args["status"].as_str().unwrap_or("progress");
                if !["done", "progress", "blocked"].contains(&status) {
                    anyhow::bail!("status must be done|progress|blocked");
                }
                let body = json!({
                    "status": status,
                    "summary": args["summary"].as_str().unwrap_or(""),
                    "evidence": args.get("evidence").cloned().unwrap_or(json!([])),
                    "actor": actor,
                });
                let kind = if status == "done" {
                    "msg.report_done"
                } else {
                    "msg.report"
                };
                // 보고가 곧 상태 신호다. 카드 상태 칸도 함께 움직인다.
                if let Some(card) = &self.handle.card {
                    let st = match status {
                        "done" => "waiting_human",
                        "blocked" => "blocked",
                        _ => "working",
                    };
                    let _ = self.rpc("card.set_status", json!({"card": card, "status": st}));
                }
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": kind, "body": body}),
                )
            }
            "ask" => {
                let q = args["question"].as_str().unwrap_or("");
                if q.is_empty() {
                    anyhow::bail!("question required");
                }
                let body = json!({
                    "question": q,
                    "options": args.get("options").cloned().unwrap_or(json!([])),
                    "actor": actor,
                });
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": "msg.ask", "body": body}),
                )
            }
            "propose" => {
                let s = args["summary"].as_str().unwrap_or("");
                if s.is_empty() {
                    anyhow::bail!("summary required");
                }
                let body = json!({
                    "summary": s,
                    "detail": args["detail"].as_str().unwrap_or(""),
                    "kind": "human_procedure",
                    "actor": actor,
                });
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": "msg.propose", "body": body}),
                )
            }
            "error" => {
                let m = args["message"].as_str().unwrap_or("");
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": "msg.error", "body": {"message": m, "actor": actor}}),
                )
            }
            "read_card" => {
                let Some(card) = &self.handle.card else {
                    anyhow::bail!("no card bound");
                };
                let v = self.rpc("card.get", json!({"card": card}))?;
                Ok(json!({"markdown": v["markdown"], "path": v["path"]}))
            }
            "permission" => {
                // 권한 RPC: 서버가 정책으로 답한다. 서버가 없거나 실패하면 도구 오류로 끝난다(S2 H2).
                self.rpc(
                    "permission.request",
                    json!({
                        "tool_name": args["tool_name"],
                        "input": args["input"],
                        "tool_use_id": args["tool_use_id"],
                        "instance": self.handle.instance_id,
                        "card": self.handle.card,
                    }),
                )
            }
            "ack" => {
                let upto = args["upto"].as_u64().unwrap_or(0);
                let body = json!({"upto": upto, "actor": actor});
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": "msg.ack", "body": body}),
                )
            }
            "send" | "reply" => {
                let inst = args["instance"].as_str().unwrap_or("");
                let text = args["text"].as_str().unwrap_or("");
                let kind = if name == "reply" {
                    "msg.reply"
                } else {
                    "msg.instruction"
                };
                let body = json!({
                    "to": inst,
                    "text": text,
                    "reply_to": args.get("reply_to").cloned().unwrap_or(Value::Null),
                    "actor": actor,
                });
                // 먼저 전달한다. 실패(없는·끝난 인스턴스)는 도구 오류로 돌려 성공처럼 보이지 않게 한다.
                // `from`을 넘겨 서버가 사람 말(`human`)로 남기지 않게 한다.
                let sent = self.rpc(
                    "instance.send",
                    json!({"instance": inst, "text": text, "from": self.handle.role.as_str()}),
                )?;
                // 받는 쪽 주제(카드 대화)에 한 번만 남긴다. 서버가 주제를 모르면 내 주제에.
                let topic = sent["topic"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| self.topic());
                self.rpc(
                    "events.append",
                    json!({"topic": topic, "kind": kind, "body": body}),
                )
            }
            "escalate" => {
                let body = json!({
                    "summary": args["summary"],
                    "detail": args.get("detail").cloned().unwrap_or(json!("")),
                    "escalated_from": args.get("escalated_from").cloned().unwrap_or(Value::Null),
                    "actor": actor,
                });
                self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": "msg.escalation", "body": body}),
                )
            }
            "card_add" => {
                let project = self.handle.project.clone();
                let project = args
                    .get("project")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&project)
                    .to_string();
                let mut p = json!({
                    "project": project,
                    "title": args["title"],
                });
                for k in ["path", "repos", "depends_on", "body"] {
                    if let Some(v) = args.get(k) {
                        p[k] = v.clone();
                    }
                }
                self.rpc("card.add", p)
            }
            "card_advance" => self.rpc("card.advance", json!({"card": args["card"]})),
            "instance_start" => {
                let card = args["card"].as_str().unwrap_or("");
                let project = self.handle.project.clone();
                let mut p = json!({
                    "role": "worker",
                    "project": project,
                    "card": card,
                    "bot": args.get("bot").and_then(|v| v.as_str()).unwrap_or("worker"),
                });
                if let Some(m) = args.get("model") {
                    p["model"] = m.clone();
                }
                self.rpc("instance.start", p)
            }
            "intake_list" => {
                let mut p = json!({"project": self.handle.project});
                if let Some(st) = args.get("state") {
                    p["state"] = st.clone();
                }
                self.rpc("intake.list", p)
            }
            "intake_get" => self.rpc("intake.get", json!({"id": args["id"]})),
            "intake_triage" => self.rpc("intake.triage", args.clone()),
            "read_event" => self.rpc(
                "events.tail",
                json!({
                    "topics": args.get("topics").cloned().unwrap_or(json!([])),
                    "limit": args.get("limit").cloned().unwrap_or(json!(30)),
                }),
            ),
            other => anyhow::bail!("unknown tool {other}"),
        }
    }
}

/// 권한 응답 형태(Claude Code `--permission-prompt-tool` 계약).
pub fn allow_response(input: &Value, extra: Option<Value>) -> Value {
    let mut updated = input.clone();
    if let (Some(e), Some(o)) = (extra, updated.as_object_mut()) {
        if let Some(m) = e.as_object() {
            for (k, v) in m {
                o.insert(k.clone(), v.clone());
            }
        }
    }
    json!({"behavior": "allow", "updatedInput": updated})
}

pub fn deny_response(message: &str) -> Value {
    json!({"behavior": "deny", "message": message})
}

pub fn arc_tools(handle: Handle) -> Arc<Tools> {
    Arc::new(Tools::new(handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> Tools {
        Tools::new(Handle {
            role: Role::Worker,
            instance_id: "i1".into(),
            card: Some("work/p1/c1".into()),
            project: "p1".into(),
            socket: PathBuf::from("/nonexistent"),
        })
    }

    #[test]
    fn worker_tools_include_messaging_and_permission() {
        let t = worker();
        let names: Vec<String> = t
            .list()
            .iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect();
        for n in [
            "report",
            "ask",
            "propose",
            "error",
            "read_card",
            "permission",
        ] {
            assert!(names.contains(&n.to_string()), "{names:?}");
        }
    }

    #[test]
    fn orchestrator_tools_differ() {
        let t = Tools::new(Handle {
            role: Role::Orchestrator,
            instance_id: "o1".into(),
            card: None,
            project: "p1".into(),
            socket: PathBuf::from("/nonexistent"),
        });
        let names: Vec<String> = t
            .list()
            .iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect();
        for n in [
            "ack",
            "send",
            "reply",
            "escalate",
            "read_event",
            "card_add",
            "card_advance",
            "instance_start",
            "intake_list",
            "intake_get",
            "intake_triage",
            "permission",
        ] {
            assert!(names.contains(&n.to_string()), "{names:?}");
        }
        assert!(!names.contains(&"report".to_string()));
    }

    #[test]
    fn permission_responses_follow_contract() {
        let a = allow_response(&json!({"command":"ls"}), Some(json!({"answers":{"q":"a"}})));
        assert_eq!(a["behavior"], "allow");
        assert_eq!(a["updatedInput"]["command"], "ls");
        assert_eq!(a["updatedInput"]["answers"]["q"], "a");
        let d = deny_response("not allowed");
        assert_eq!(d["behavior"], "deny");
        assert_eq!(d["message"], "not allowed");
    }

    #[test]
    fn bad_report_status_is_error() {
        let t = worker();
        let r = t.call("report", &json!({"status": "nope", "summary": "x"}));
        assert_eq!(r["isError"], true);
    }

    #[test]
    fn unknown_tool_is_error() {
        let t = worker();
        let r = t.call("nope", &json!({}));
        assert_eq!(r["isError"], true);
    }

    type CallLog = Arc<Mutex<Vec<(String, Value)>>>;

    /// 가짜 jadecode 서버: 받은 (method, params)를 적는다. `fail_send`면 instance.send에 오류로 답한다.
    fn fake_server(fail_send: bool) -> (PathBuf, CallLog) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let dir = std::env::temp_dir().join(format!("jc-mcp-{}", jc_core::ulid::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s.sock");
        let log: CallLog = Arc::default();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (l2, s2) = (log.clone(), sock.clone());
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let lis = tokio::net::UnixListener::bind(&s2).unwrap();
                ready_tx.send(()).unwrap();
                loop {
                    let (st, _) = lis.accept().await.unwrap();
                    let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
                    if let Some(Ok(Message::Text(t))) = ws.next().await {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        let m = v["method"].as_str().unwrap().to_string();
                        l2.lock().unwrap().push((m.clone(), v["params"].clone()));
                        let resp = if m == "instance.send" && fail_send {
                            json!({"jsonrpc":"2.0","id":1,
                                   "error":{"code":-32001,"message":"unknown instance"}})
                        } else if m == "instance.send" {
                            json!({"jsonrpc":"2.0","id":1,"result":{"sent":true,
                                   "topic":"project/p1/card/0001-x"}})
                        } else {
                            json!({"jsonrpc":"2.0","id":1,"result":{"seq":5}})
                        };
                        let _ = ws.send(Message::text(resp.to_string())).await;
                    }
                }
            });
        });
        ready_rx.recv().unwrap();
        (sock, log)
    }

    fn orchestrator(socket: PathBuf) -> Tools {
        Tools::new(Handle {
            role: Role::Orchestrator,
            instance_id: "o1".into(),
            card: None,
            project: "p1".into(),
            socket,
        })
    }

    #[test]
    fn send_failure_is_reported_and_not_journaled() {
        let (sock, log) = fake_server(true);
        let t = orchestrator(sock);
        let r = t.call("send", &json!({"instance": "gone", "text": "do it"}));
        assert_eq!(r["isError"], true, "{r}");
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0].0, "instance.send");
    }

    #[test]
    fn send_is_attributed_to_the_orchestrator() {
        let (sock, log) = fake_server(false);
        let t = orchestrator(sock);
        let r = t.call("reply", &json!({"instance": "w1", "text": "yes"}));
        assert_eq!(r["isError"], false, "{r}");
        let log = log.lock().unwrap();
        let methods: Vec<&str> = log.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(methods, ["instance.send", "events.append"]);
        assert_eq!(log[0].1["from"], "orchestrator");
        assert_eq!(log[1].1["kind"], "msg.reply");
    }

    /// 보낸 말은 받는 쪽 주제(서버가 알려 준 카드 주제)에 남는다. 내 프로젝트 주제가 아니다.
    #[test]
    fn send_is_journaled_on_the_recipient_topic() {
        let (sock, log) = fake_server(false);
        let t = orchestrator(sock);
        let r = t.call("send", &json!({"instance": "w1", "text": "go"}));
        assert_eq!(r["isError"], false, "{r}");
        let log = log.lock().unwrap();
        let appends: Vec<&Value> = log
            .iter()
            .filter(|(m, _)| m == "events.append")
            .map(|(_, p)| p)
            .collect();
        assert_eq!(appends.len(), 1, "{log:?}");
        assert_eq!(appends[0]["kind"], "msg.instruction");
        assert_eq!(appends[0]["topic"], "project/p1/card/0001-x");
        assert_eq!(appends[0]["body"]["to"], "w1");
    }
}
