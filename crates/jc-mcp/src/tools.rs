//! MCP 도구 정의와 처리. 전송(stdio)과 분리해 단위 테스트할 수 있게 한다.

use crate::rpc_client;
use anyhow::Result;
use jc_core::proto::body::{
    Actor, EventBody, MsgAck, MsgAsk, MsgDirect, MsgError, MsgEscalation, MsgInstruction,
    MsgPropose, MsgReply, MsgReport, MsgReportDone,
};
use jc_core::proto::{Method, ReportStatus};
use jc_core::topic::instance_topic;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub use jc_core::proto::Role;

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
                        "status": {"type": "string", "enum": ReportStatus::ALL.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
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
    fn rpc(&self, method: Method, params: Value) -> Result<Value> {
        rpc_client::call(&self.handle.socket, method.name(), params)
    }

    /// 정해진 모양의 본문을 한 주제에 남긴다(`events.append`). 종류는 본문 형이 정한다.
    fn append<B: EventBody>(&self, topic: &str, body: &B) -> Result<Value> {
        self.rpc(
            Method::EventsAppend,
            json!({"topic": topic, "kind": B::KIND, "body": serde_json::to_value(body)?}),
        )
    }

    /// 말한 쪽(나).
    fn actor(&self) -> Actor {
        Actor::new(
            self.handle.role,
            self.handle.instance_id.clone(),
            self.handle.card.clone(),
        )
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

    /// 내가 말을 남기는 주제. 서버(`journal_topic`)와 같다: 카드 주제, 카드가 없으면 프로젝트 주제.
    fn topic(&self) -> String {
        instance_topic(self.handle.card.as_deref(), &self.handle.project)
    }

    fn call_inner(&self, name: &str, args: &Value) -> Result<Value> {
        let actor = self.actor();
        let text = |k: &str| args[k].as_str().unwrap_or("").to_string();
        match name {
            "report" => {
                let status = args["status"].as_str().unwrap_or("progress");
                let Some(status) = ReportStatus::parse(status) else {
                    anyhow::bail!("status must be done|progress|blocked");
                };
                let body = MsgReport {
                    status: Some(status),
                    summary: text("summary"),
                    evidence: Some(args.get("evidence").cloned().unwrap_or(json!([]))),
                    auto: None,
                    actor,
                };
                // 보고가 곧 상태 신호다. 카드 상태 칸도 함께 움직인다.
                if let Some(card) = &self.handle.card {
                    let st = status.card_status();
                    let _ = self.rpc(
                        Method::CardSetStatus,
                        json!({"card": card, "status": st.as_str()}),
                    );
                }
                let topic = self.topic();
                match status {
                    ReportStatus::Done => self.append(&topic, &MsgReportDone(body)),
                    _ => self.append(&topic, &body),
                }
            }
            "ask" => {
                let q = text("question");
                if q.is_empty() {
                    anyhow::bail!("question required");
                }
                let body = MsgAsk {
                    question: q,
                    options: Some(args.get("options").cloned().unwrap_or(json!([]))),
                    via: None,
                    instance: None,
                    actor,
                };
                self.append(&self.topic(), &body)
            }
            "propose" => {
                let s = text("summary");
                if s.is_empty() {
                    anyhow::bail!("summary required");
                }
                let body = MsgPropose {
                    summary: s,
                    detail: text("detail"),
                    propose_kind: "human_procedure".into(),
                    actor,
                };
                self.append(&self.topic(), &body)
            }
            "error" => {
                let body = MsgError {
                    message: text("message"),
                    actor,
                };
                self.append(&self.topic(), &body)
            }
            "read_card" => {
                let Some(card) = &self.handle.card else {
                    anyhow::bail!("no card bound");
                };
                let v = self.rpc(Method::CardGet, json!({"card": card}))?;
                Ok(json!({"markdown": v["markdown"], "path": v["path"]}))
            }
            "permission" => {
                // 권한 RPC: 서버가 정책으로 답한다. 서버가 없거나 실패하면 도구 오류로 끝난다(S2 H2).
                self.rpc(
                    Method::PermissionRequest,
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
                let body = MsgAck {
                    upto: args["upto"].as_u64().unwrap_or(0),
                    actor,
                };
                self.append(&self.topic(), &body)
            }
            "send" | "reply" => {
                let inst = text("instance");
                let msg = text("text");
                let body = MsgDirect {
                    to: inst.clone(),
                    text: msg.clone(),
                    reply_to: args.get("reply_to").cloned().unwrap_or(Value::Null),
                    actor,
                };
                // 먼저 전달한다. 실패(없는·끝난 인스턴스)는 도구 오류로 돌려 성공처럼 보이지 않게 한다.
                // `from`을 넘겨 서버가 사람 말(`human`)로 남기지 않게 한다.
                let sent = self.rpc(
                    Method::InstanceSend,
                    json!({"instance": inst, "text": msg, "from": self.handle.role.as_str()}),
                )?;
                // 받는 쪽 주제(카드 대화)에 한 번만 남긴다. 서버가 주제를 모르면 내 주제에.
                let topic = sent["topic"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| self.topic());
                if name == "reply" {
                    self.append(&topic, &MsgReply(body))
                } else {
                    self.append(&topic, &MsgInstruction(body))
                }
            }
            "escalate" => {
                let s = text("summary");
                if s.is_empty() {
                    anyhow::bail!("summary required");
                }
                let body = MsgEscalation {
                    summary: s,
                    detail: text("detail"),
                    escalated_from: args.get("escalated_from").cloned().unwrap_or(Value::Null),
                    actor,
                };
                self.append(&self.topic(), &body)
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
                self.rpc(Method::CardAdd, p)
            }
            "card_advance" => self.rpc(Method::CardAdvance, json!({"card": args["card"]})),
            "instance_start" => {
                let card = args["card"].as_str().unwrap_or("");
                let project = self.handle.project.clone();
                let mut p = json!({
                    "role": Role::Worker.as_str(),
                    "project": project,
                    "card": card,
                    "bot": args.get("bot").and_then(|v| v.as_str()).unwrap_or("worker"),
                });
                if let Some(m) = args.get("model") {
                    p["model"] = m.clone();
                }
                self.rpc(Method::InstanceStart, p)
            }
            "intake_list" => {
                let mut p = json!({"project": self.handle.project});
                if let Some(st) = args.get("state") {
                    p["state"] = st.clone();
                }
                self.rpc(Method::IntakeList, p)
            }
            "intake_get" => self.rpc(Method::IntakeGet, json!({"id": args["id"]})),
            "intake_triage" => self.rpc(Method::IntakeTriage, args.clone()),
            // 주제를 주지 않으면 내 프로젝트(카드 대화 포함)만 본다. 빈 목록은 모든 주제다.
            "read_event" => self.rpc(
                Method::EventsTail,
                json!({
                    "topics": args
                        .get("topics")
                        .cloned()
                        .unwrap_or_else(|| json!([instance_topic(None, &self.handle.project)])),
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
    use jc_core::testkit::TempRoot;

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

    /// 가짜 서버 하나. 폴더(`root`)가 살아 있는 동안 소켓이 남는다.
    struct Fake {
        _root: TempRoot,
        sock: PathBuf,
        log: CallLog,
    }

    /// 가짜 jadecode 서버: 받은 (method, params)를 적는다. `fail_send`면 instance.send에 오류로 답한다.
    fn fake_server(fail_send: bool) -> Fake {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let root = TempRoot::new("jcmcp");
        let sock = root.path().join("s.sock");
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
        Fake {
            _root: root,
            sock,
            log,
        }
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
        let f = fake_server(true);
        let t = orchestrator(f.sock.clone());
        let log = &f.log;
        let r = t.call("send", &json!({"instance": "gone", "text": "do it"}));
        assert_eq!(r["isError"], true, "{r}");
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0].0, "instance.send");
    }

    #[test]
    fn send_is_attributed_to_the_orchestrator() {
        let f = fake_server(false);
        let t = orchestrator(f.sock.clone());
        let log = &f.log;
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
        let f = fake_server(false);
        let t = orchestrator(f.sock.clone());
        let log = &f.log;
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

    fn worker_on(socket: PathBuf, card: Option<&str>) -> Tools {
        Tools::new(Handle {
            role: Role::Worker,
            instance_id: "w1".into(),
            card: card.map(String::from),
            project: "p1".into(),
            socket,
        })
    }

    /// `events.append`로 보낸 인자들.
    fn appends(log: &CallLog) -> Vec<Value> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "events.append")
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// 본문 형으로 바꾼 뒤에도 보고·질문 본문은 예전 `json!` 모양(칸·순서·값) 그대로다.
    #[test]
    fn report_and_ask_bodies_keep_the_old_shape() {
        let f = fake_server(false);
        let t = worker_on(f.sock.clone(), Some("work/p1/c1"));
        let log = &f.log;
        let r = t.call(
            "report",
            &json!({"status": "done", "summary": "s", "evidence": ["a.txt"]}),
        );
        assert_eq!(r["isError"], false, "{r}");
        let r = t.call("ask", &json!({"question": "q?", "options": ["x", "y"]}));
        assert_eq!(r["isError"], false, "{r}");
        let r = t.call("report", &json!({"status": "progress", "summary": "p"}));
        assert_eq!(r["isError"], false, "{r}");
        let actor = json!({"role": "worker", "instance": "w1", "card": "work/p1/c1"});
        let old = [
            (
                "msg.report_done",
                json!({"status": "done", "summary": "s", "evidence": ["a.txt"], "actor": actor}),
            ),
            (
                "msg.ask",
                json!({"question": "q?", "options": ["x", "y"], "actor": actor}),
            ),
            (
                "msg.report",
                json!({"status": "progress", "summary": "p", "evidence": [], "actor": actor}),
            ),
        ];
        let got = appends(log);
        assert_eq!(got.len(), old.len(), "{got:?}");
        for (g, (kind, body)) in got.iter().zip(old) {
            assert_eq!(g["topic"], "project/p1/card/c1");
            assert_eq!(g["kind"], kind);
            assert_eq!(g["body"], body);
            assert_eq!(g["body"].to_string(), body.to_string());
        }
        // 카드 상태 칸도 함께 움직인다(done → waiting_human, progress → working).
        let st: Vec<Value> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "card.set_status")
            .map(|(_, p)| p["status"].clone())
            .collect();
        assert_eq!(st, [json!("waiting_human"), json!("working")]);
    }

    /// 카드 없는 워커의 보고도 프로젝트 주제에 남는다(`global`이면 오케스트레이터를 깨우지 못한다).
    #[test]
    fn cardless_worker_reports_to_the_project_topic() {
        let f = fake_server(false);
        let t = worker_on(f.sock.clone(), None);
        let log = &f.log;
        for (tool, args) in [
            ("report", json!({"status": "done", "summary": "s"})),
            ("ask", json!({"question": "q"})),
            ("error", json!({"message": "m"})),
        ] {
            let r = t.call(tool, &args);
            assert_eq!(r["isError"], false, "{tool}: {r}");
        }
        let got = appends(log);
        assert_eq!(got.len(), 3, "{got:?}");
        for g in &got {
            assert_eq!(g["topic"], "project/p1", "{g}");
            assert_eq!(g["body"]["actor"]["card"], Value::Null);
        }
        // 카드가 없으니 카드 상태 칸은 건드리지 않는다.
        assert!(!log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "card.set_status"));
    }

    /// 빈 요약으로는 사람에게 올리지 않는다(ask·propose와 같다).
    #[test]
    fn escalate_needs_a_summary() {
        let f = fake_server(false);
        let t = orchestrator(f.sock.clone());
        let log = &f.log;
        for args in [json!({}), json!({"summary": ""}), json!({"summary": 3})] {
            let r = t.call("escalate", &args);
            assert_eq!(r["isError"], true, "{args}: {r}");
            assert!(r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("summary required"));
        }
        assert!(log.lock().unwrap().is_empty(), "아무것도 남기지 않는다");
        let r = t.call("escalate", &json!({"summary": "merge?"}));
        assert_eq!(r["isError"], false, "{r}");
        let got = appends(log);
        assert_eq!(got[0]["kind"], "msg.escalation");
        assert_eq!(got[0]["body"]["summary"], "merge?");
    }

    /// 주제 없이 읽으면 내 프로젝트 주제를 묻는다(다른 프로젝트 이벤트까지 읽지 않게).
    #[test]
    fn read_event_defaults_to_the_project_topic() {
        let f = fake_server(false);
        let t = orchestrator(f.sock.clone());
        let log = &f.log;
        let r = t.call("read_event", &json!({}));
        assert_eq!(r["isError"], false, "{r}");
        let r = t.call("read_event", &json!({"topics": ["global"], "limit": 5}));
        assert_eq!(r["isError"], false, "{r}");
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2, "{log:?}");
        assert_eq!(log[0].0, "events.tail");
        assert_eq!(log[0].1["topics"], json!(["project/p1"]));
        assert_eq!(log[0].1["limit"], 30);
        // 준 주제는 그대로 넘긴다.
        assert_eq!(log[1].1["topics"], json!(["global"]));
        assert_eq!(log[1].1["limit"], 5);
    }
}
