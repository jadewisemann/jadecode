//! MCP 도구 정의와 처리. 전송(stdio)과 분리해 단위 테스트할 수 있게 한다.

use anyhow::Result;
use jc_core::proto::method::m;
use jc_core::proto::params::{from_params, AgentMsg, CardRefParams, MsgPostParams};
use jc_core::proto::{Method, ReportStatus, Rpc};
use jc_core::topic::instance_topic;
use jc_rpc::{BlockingClient, Endpoint, Timeout, TIMEOUT_ENV};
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
    /// 서버 클라이언트 하나. 호출마다 새로 붙고 런타임은 같이 쓴다.
    /// 오래 기다리는 `permission`이 다른 도구 호출을 막지 않는다.
    client: BlockingClient,
    /// `JADECODE_RPC_TIMEOUT` 값(만들 때 한 번 읽는다).
    timeout_env: Option<String>,
    _lock: Mutex<()>,
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name": name, "description": description, "inputSchema": schema})
}

impl Tools {
    pub fn new(handle: Handle) -> Self {
        Self::with_timeout_env(handle, std::env::var(TIMEOUT_ENV).ok())
    }

    /// `JADECODE_RPC_TIMEOUT` 값을 인자로 받는다(시험은 환경 변수를 건드리지 않는다).
    fn with_timeout_env(handle: Handle, timeout_env: Option<String>) -> Self {
        Self {
            client: BlockingClient::new(Endpoint::unix(&handle.socket)),
            handle,
            timeout_env,
            _lock: Mutex::new(()),
        }
    }

    /// 메서드 하나의 응답 한도(`Timeout::for_method`). `JADECODE_RPC_TIMEOUT`을 정했으면 그 값,
    /// 아니면 메서드 표를 따른다: `permission.request`는 사람 답을 기다려 1560초,
    /// `card.advance`는 종료 조건 명령을 기다려 끝없이, 나머지는 30초.
    pub fn timeout(&self, method: Method) -> Timeout {
        Timeout::for_method_with(self.timeout_env.as_deref(), method.name())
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
                        "parent": {"type": "string", "description": "상위 카드(나눠 만든 카드면)"},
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

    /// 서버 호출 한 번. 인자·결과 형은 메서드 표(`proto::method::m`)가 정한다.
    fn call_typed<P: Rpc>(&self, params: &P::Params) -> Result<P::Result> {
        let name = P::METHOD.name();
        let v = self.client.call_within(
            name,
            serde_json::to_value(params)?,
            self.timeout(P::METHOD),
        )?;
        serde_json::from_value(v).map_err(|e| anyhow::anyhow!("{name}: result: {e}"))
    }

    /// 모델이 준 인자로 부른다. 먼저 인자 형으로 읽으므로 빠지거나 어긋난 칸은
    /// 서버와 같은 `-32602` 한 줄로 끝나고 서버까지 가지 않는다.
    /// 값이 `null`인 칸은 빠진 칸으로 본다(`args["card"]`가 없으면 `null`이다).
    fn call_args<P: Rpc>(&self, args: Value) -> Result<Value> {
        let args = match args {
            Value::Object(o) => {
                Value::Object(o.into_iter().filter(|(_, v)| !v.is_null()).collect())
            }
            v => v,
        };
        let p: P::Params = from_params(&args)?;
        Ok(serde_json::to_value(self.call_typed::<P>(&p)?)?)
    }

    /// 에이전트의 말 하나(`msg.post`). 말한 쪽·주제·카드 상태는 서버가 연결의 프로세스로 정한다.
    fn post(&self, msg: AgentMsg) -> Result<Value> {
        let r = self.call_typed::<m::MsgPost>(&MsgPostParams { msg })?;
        Ok(serde_json::to_value(r)?)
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

    fn call_inner(&self, name: &str, args: &Value) -> Result<Value> {
        let text = |k: &str| args[k].as_str().unwrap_or("").to_string();
        match name {
            "report" => {
                let status = args["status"].as_str().unwrap_or("progress");
                let Some(status) = ReportStatus::parse(status) else {
                    anyhow::bail!("status must be done|progress|blocked");
                };
                self.post(AgentMsg::Report {
                    status,
                    summary: text("summary"),
                    evidence: strings(args.get("evidence")),
                })
            }
            "ask" => {
                let q = text("question");
                if q.is_empty() {
                    anyhow::bail!("question required");
                }
                self.post(AgentMsg::Ask {
                    question: q,
                    options: strings(args.get("options")),
                })
            }
            "propose" => {
                let s = text("summary");
                if s.is_empty() {
                    anyhow::bail!("summary required");
                }
                self.post(AgentMsg::Propose {
                    summary: s,
                    detail: text("detail"),
                })
            }
            "error" => self.post(AgentMsg::Error {
                message: text("message"),
            }),
            "read_card" => {
                let Some(card) = &self.handle.card else {
                    anyhow::bail!("no card bound");
                };
                let v = self.call_typed::<m::CardGet>(&CardRefParams { card: card.clone() })?;
                Ok(json!({"markdown": v["markdown"], "path": v["path"]}))
            }
            "permission" => {
                // 권한 RPC: 서버가 정책으로 답한다. 서버가 없거나 실패하면 도구 오류로 끝난다(S2 H2).
                // 사람 답을 기다리므로 한도가 길다(`timeout`).
                self.call_args::<m::PermissionRequest>(json!({
                    "tool_name": args["tool_name"],
                    "input": args["input"],
                    "tool_use_id": args["tool_use_id"],
                    "instance": self.handle.instance_id,
                    "card": self.handle.card,
                }))
            }
            "ack" => self.post(AgentMsg::Ack {
                upto: lenient_u64(&args["upto"]).unwrap_or(0),
            }),
            // 서버가 받는 인스턴스에 먼저 전하고(실패면 도구 오류) 받는 쪽 주제에 남긴다.
            "send" | "reply" => {
                let (to, text, reply_to) = (
                    text("instance"),
                    text("text"),
                    args.get("reply_to").cloned().unwrap_or(Value::Null),
                );
                self.post(if name == "reply" {
                    AgentMsg::Reply { to, text, reply_to }
                } else {
                    AgentMsg::Instruction { to, text, reply_to }
                })
            }
            "escalate" => {
                let s = text("summary");
                if s.is_empty() {
                    anyhow::bail!("summary required");
                }
                self.post(AgentMsg::Escalation {
                    summary: s,
                    detail: text("detail"),
                    escalated_from: args.get("escalated_from").cloned().unwrap_or(Value::Null),
                })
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
                for k in ["path", "repos", "depends_on", "parent", "body"] {
                    if let Some(v) = args.get(k) {
                        p[k] = v.clone();
                    }
                }
                self.call_args::<m::CardAdd>(p)
            }
            "card_advance" => self.call_args::<m::CardAdvance>(json!({"card": args["card"]})),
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
                self.call_args::<m::InstanceStart>(p)
            }
            "intake_list" => {
                let mut p = json!({"project": self.handle.project});
                if let Some(st) = args.get("state") {
                    p["state"] = st.clone();
                }
                self.call_args::<m::IntakeList>(p)
            }
            "intake_get" => self.call_args::<m::IntakeGet>(json!({"id": args["id"]})),
            "intake_triage" => self.call_args::<m::IntakeTriage>(args.clone()),
            // 주제를 주지 않으면 내 프로젝트(카드 대화 포함)만 본다. 빈 목록은 모든 주제다.
            "read_event" => self.call_args::<m::EventsTail>(json!({
                "topics": args
                    .get("topics")
                    .cloned()
                    .unwrap_or_else(|| json!([instance_topic(None, &self.handle.project)])),
                "limit": args.get("limit").cloned().unwrap_or(json!(30)),
            })),
            other => anyhow::bail!("unknown tool {other}"),
        }
    }
}

/// 모델이 준 문자열 목록. 배열의 문자열이 아닌 값은 JSON 글로, 문자열 하나는 한 칸 목록으로 받는다.
fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| x.to_string())
            })
            .collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => vec![],
    }
}

/// 숫자나 숫자 글(`"12"`).
fn lenient_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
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
    use std::time::Duration;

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

    /// 메서드와 인자로 응답(`result` 또는 `error` 칸)을 정한다. `None`이면 답하지 않는다.
    type Reply = fn(&str, &Value) -> Option<Value>;

    /// 진짜 서버와 같은 모양으로 답한다.
    fn ok_reply(m: &str, p: &Value) -> Option<Value> {
        Some(json!({"result": match m {
            "msg.post" => json!({"kind": format!("msg.{}", p["msg"]["kind"].as_str().unwrap()),
                                 "topic": "project/p1/card/0001-x", "seqs": [5]}),
            "card.get" => json!({"markdown": "# c", "path": p["card"]}),
            "card.add" => json!({"path": "work/p1/c2", "id": "c2", "seqs": [5]}),
            "events.tail" => json!({"events": [], "head_seq": 5}),
            _ => json!({"seq": 5}),
        }}))
    }

    /// 보내기(`msg.post` 지시)를 없는 인스턴스로 거절한다.
    fn fail_send_reply(m: &str, p: &Value) -> Option<Value> {
        if m == "msg.post" && p["msg"]["kind"] == "instruction" {
            let e = json!({"code": 4000, "message": "unknown instance", "data": {"reason": "instance"}});
            return Some(json!({ "error": e }));
        }
        ok_reply(m, p)
    }

    /// 가짜 jadecode 서버: 받은 (method, params)를 적고 `reply`로 답한다. 연결마다 따로 처리한다.
    fn fake_server(reply: Reply) -> Fake {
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
                    let l3 = l2.clone();
                    tokio::spawn(async move {
                        let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
                        while let Some(Ok(msg)) = ws.next().await {
                            let Message::Text(t) = msg else { continue };
                            let v: Value = serde_json::from_str(&t).unwrap();
                            let m = v["method"].as_str().unwrap().to_string();
                            l3.lock().unwrap().push((m.clone(), v["params"].clone()));
                            // 답하지 않으면 연결을 쥔 채 다음 프레임(닫기)을 기다린다.
                            let Some(mut resp) = reply(&m, &v["params"]) else {
                                continue;
                            };
                            resp["jsonrpc"] = json!("2.0");
                            resp["id"] = v["id"].clone();
                            let _ = ws.send(Message::text(resp.to_string())).await;
                        }
                    });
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

    /// 받는 쪽에 닿지 못한 보내기는 도구 오류다(서버가 거절하고 아무것도 남기지 않는다).
    #[test]
    fn send_failure_is_a_tool_error() {
        let f = fake_server(fail_send_reply);
        let t = orchestrator(f.sock.clone());
        let r = t.call("send", &json!({"instance": "gone", "text": "do it"}));
        assert_eq!(r["isError"], true, "{r}");
        assert!(text_of(&r).contains("(instance)"), "{r}");
        let log = f.log.lock().unwrap();
        let methods: Vec<&str> = log.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(methods, ["msg.post"]);
    }

    /// `msg.post`로 보낸 인자들.
    fn posts(log: &CallLog) -> Vec<Value> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "msg.post")
            .map(|(_, p)| p.clone())
            .collect()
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

    /// 에이전트의 말은 `msg.post` 하나로 간다. 모델이 한 말만 넘기고 말한 쪽·주제·카드 상태는
    /// 넘기지 않는다(서버가 연결의 프로세스로 정한다). 모델이 `actor`를 지어 넣어도 버린다.
    #[test]
    fn agent_messages_post_only_what_the_model_said() {
        let f = fake_server(ok_reply);
        let w = worker_on(f.sock.clone(), Some("work/p1/c1"));
        let forged = json!({"role": "orchestrator", "instance": "o9", "card": "work/p1/x"});
        let worker_calls = [
            (
                "report",
                json!({"status": "done", "summary": "s", "evidence": ["a.txt"], "actor": forged}),
                json!({"kind": "report", "status": "done", "summary": "s", "evidence": ["a.txt"]}),
            ),
            (
                "report",
                json!({"status": "progress", "summary": "p", "topic": "global"}),
                json!({"kind": "report", "status": "progress", "summary": "p", "evidence": []}),
            ),
            (
                "ask",
                json!({"question": "q?", "options": ["x", "y"]}),
                json!({"kind": "ask", "question": "q?", "options": ["x", "y"]}),
            ),
            (
                "propose",
                json!({"summary": "merge", "kind": "other"}),
                json!({"kind": "propose", "summary": "merge", "detail": ""}),
            ),
            (
                "error",
                json!({"message": "m"}),
                json!({"kind": "error", "message": "m"}),
            ),
        ];
        let o = orchestrator(f.sock.clone());
        let orch_calls = [
            (
                "ack",
                json!({"upto": "12"}),
                json!({"kind": "ack", "upto": 12}),
            ),
            (
                "send",
                json!({"instance": "w1", "text": "go", "actor": forged}),
                json!({"kind": "instruction", "to": "w1", "text": "go", "reply_to": null}),
            ),
            (
                "reply",
                json!({"instance": "w1", "text": "yes", "reply_to": 7}),
                json!({"kind": "reply", "to": "w1", "text": "yes", "reply_to": 7}),
            ),
            (
                "escalate",
                json!({"summary": "merge?", "escalated_from": 3}),
                json!({"kind": "escalation", "summary": "merge?", "detail": "",
                       "escalated_from": 3}),
            ),
        ];
        let mut want = vec![];
        for (t, calls) in [(&w, &worker_calls[..]), (&o, &orch_calls[..])] {
            for (tool, args, msg) in calls {
                let r = t.call(tool, args);
                assert_eq!(r["isError"], false, "{tool}: {r}");
                want.push(json!({ "msg": msg }));
            }
        }
        assert_eq!(posts(&f.log), want);
        // 다른 메서드는 부르지 않는다(카드 상태·이벤트 쓰기·전달은 서버가 한다).
        let log = f.log.lock().unwrap();
        assert!(log.iter().all(|(m, _)| m == "msg.post"), "{log:?}");
    }

    /// 빈 요약으로는 사람에게 올리지 않는다(ask·propose와 같다).
    #[test]
    fn escalate_needs_a_summary() {
        let f = fake_server(ok_reply);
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
        let got = posts(log);
        assert_eq!(got[0]["msg"]["kind"], "escalation");
        assert_eq!(got[0]["msg"]["summary"], "merge?");
    }

    /// `card_add`는 상위 카드(`parent`)도 넘긴다. 프로젝트를 주지 않으면 내 프로젝트다.
    #[test]
    fn card_add_forwards_parent() {
        let f = fake_server(ok_reply);
        let t = orchestrator(f.sock.clone());
        let r = t.call(
            "card_add",
            &json!({"title": "sub", "parent": "work/p1/c1", "depends_on": ["work/p1/c0"]}),
        );
        assert_eq!(r["isError"], false, "{r}");
        let log = f.log.lock().unwrap();
        assert_eq!(log[0].0, "card.add");
        assert_eq!(
            log[0].1,
            json!({"project": "p1", "title": "sub", "depends_on": ["work/p1/c0"],
                   "parent": "work/p1/c1"})
        );
    }

    /// 서버 메서드에 그대로 넘기는 도구의 인자 칸은 그 메서드의 인자 칸(`FIELDS`)에 있다.
    /// 형도 맞고, 서버가 꼭 받아야 하는 칸은 도구가 필수로 받거나 스스로 채운다.
    #[test]
    fn one_to_one_tool_schemas_match_param_fields() {
        // (도구, 메서드, 도구가 핸들에서 채우는 칸)
        let table: [(&str, Method, &[&str]); 5] = [
            ("card_add", Method::CardAdd, &[]),
            ("card_advance", Method::CardAdvance, &[]),
            ("intake_triage", Method::IntakeTriage, &[]),
            (
                "instance_start",
                Method::InstanceStart,
                &["role", "project"],
            ),
            ("read_card", Method::CardGet, &["card"]),
        ];
        let w = worker();
        let o = orchestrator(PathBuf::from("/nonexistent"));
        let tools: Vec<Value> = w.list().into_iter().chain(o.list()).collect();
        // JSON 스키마 형을 `ParamSpec::ty` 이름으로.
        let ty_of = |p: &Value| match (p["type"].as_str(), p["items"]["type"].as_str()) {
            (Some("array"), Some("string")) => "string[]".to_string(),
            (Some(t), _) => t.to_string(),
            _ => "any".to_string(),
        };
        for (name, method, filled) in table {
            let tool = tools.iter().find(|t| t["name"] == name).unwrap();
            let schema = &tool["inputSchema"];
            let fields = method.params_spec();
            for (prop, p) in schema["properties"].as_object().unwrap() {
                let Some(f) = fields.iter().find(|f| f.name == prop) else {
                    panic!("{name}.{prop}: {} 인자에 없다", method.name());
                };
                let ty = ty_of(p);
                let ok = f.ty == ty || f.ty == "any" || (f.ty == "array" && ty == "string[]");
                assert!(ok, "{name}.{prop}: 스키마 {ty}, 인자 {}", f.ty);
            }
            let required: Vec<&str> = schema["required"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            for f in fields.iter().filter(|f| f.required) {
                assert!(
                    required.contains(&f.name) || filled.contains(&f.name),
                    "{name}: {} 필수 칸 {}을 받지 않는다",
                    method.name(),
                    f.name
                );
            }
        }
    }

    /// 주제 없이 읽으면 내 프로젝트 주제를 묻는다(다른 프로젝트 이벤트까지 읽지 않게).
    #[test]
    fn read_event_defaults_to_the_project_topic() {
        let f = fake_server(ok_reply);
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

    /// 답하지 않는다.
    fn silent_reply(_: &str, _: &Value) -> Option<Value> {
        None
    }

    /// 도구 결과의 글.
    fn text_of(r: &Value) -> &str {
        r["content"][0]["text"].as_str().unwrap()
    }

    /// 연결을 받고 답하지 않는 서버에도 `read_card`가 한도 안에 도구 오류로 끝난다(예전엔 끝없이 기다렸다).
    #[test]
    fn read_card_times_out_on_a_silent_server() {
        let f = fake_server(silent_reply);
        let h = worker_on(f.sock.clone(), Some("work/p1/c1")).handle;
        let t = Tools::with_timeout_env(h, Some("1".into()));
        let t0 = std::time::Instant::now();
        let r = t.call("read_card", &json!({}));
        let took = t0.elapsed();
        assert_eq!(r["isError"], true, "{r}");
        assert!(text_of(&r).contains("시간 초과"), "{r}");
        assert!(took >= Duration::from_millis(900), "{took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    /// 환경 변수가 없으면 권한 요청은 사람 답을 1560초까지 기다리고 나머지는 30초다.
    /// 정했으면 모든 메서드가 그 값을 쓴다.
    #[test]
    fn permission_waits_for_a_human_unless_the_env_says_otherwise() {
        let h = worker().handle;
        let t = Tools::with_timeout_env(h.clone(), None);
        assert_eq!(
            t.timeout(Method::PermissionRequest),
            Timeout::Total(Duration::from_secs(1560))
        );
        assert_eq!(
            t.timeout(Method::CardGet),
            Timeout::Total(Duration::from_secs(30))
        );
        let t = Tools::with_timeout_env(h, Some("7".into()));
        for m in [Method::PermissionRequest, Method::CardGet] {
            assert_eq!(t.timeout(m), Timeout::Total(Duration::from_secs(7)));
        }
    }

    /// `card_advance`는 종료 조건 명령(기본 600초)을 기다린다. 30초로 끊으면 서버는 카드를
    /// 옮기는데 오케스트레이터는 실패로 알고 다시 불러 단계를 건너뛸 수 있다.
    #[test]
    fn card_advance_waits_for_exit_commands_unless_the_env_says_otherwise() {
        let h = orchestrator(PathBuf::from("/nonexistent")).handle;
        let t = Tools::with_timeout_env(h.clone(), None);
        assert_eq!(t.timeout(Method::CardAdvance), Timeout::Infinite);
        let t = Tools::with_timeout_env(h, Some("7".into()));
        assert_eq!(
            t.timeout(Method::CardAdvance),
            Timeout::Total(Duration::from_secs(7))
        );
    }

    /// 오래 걸리는 권한 요청이 같은 인스턴스의 다른 도구 호출을 막지 않는다.
    #[test]
    fn a_pending_permission_does_not_block_other_tools() {
        fn reply(m: &str, p: &Value) -> Option<Value> {
            if m == "permission.request" {
                return None;
            }
            ok_reply(m, p)
        }
        let f = fake_server(reply);
        let h = worker_on(f.sock.clone(), Some("work/p1/c1")).handle;
        let t = Arc::new(Tools::with_timeout_env(h, Some("3".into())));
        let t2 = t.clone();
        let perm = std::thread::spawn(move || {
            t2.call(
                "permission",
                &json!({"tool_name": "Bash", "input": {"command": "ls"}, "tool_use_id": "u1"}),
            )
        });
        // 권한 요청이 서버에 닿은 뒤에 읽는다.
        let t0 = std::time::Instant::now();
        while !f
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|(m, _)| m == "permission.request")
        {
            assert!(
                t0.elapsed() < Duration::from_secs(2),
                "권한 요청이 오지 않았다"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let t1 = std::time::Instant::now();
        let r = t.call("read_card", &json!({}));
        assert_eq!(r["isError"], false, "{r}");
        assert!(t1.elapsed() < Duration::from_secs(2), "{:?}", t1.elapsed());
        let r = perm.join().unwrap();
        assert_eq!(r["isError"], true, "{r}");
        assert!(text_of(&r).contains("시간 초과"), "{r}");
    }

    /// 서버 거절 이유가 도구 오류 글에 남는다(e2e `expect_error = "exit_unmet"`과 같은 꼴).
    #[test]
    fn refusal_reason_stays_in_the_error_text() {
        fn reply(m: &str, p: &Value) -> Option<Value> {
            if m == "card.advance" {
                return Some(json!({"error": {"code": 4000,
                    "message": "exit conditions of stage implement are not met",
                    "data": {"reason": "exit_unmet"}}}));
            }
            ok_reply(m, p)
        }
        let f = fake_server(reply);
        let t = orchestrator(f.sock.clone());
        let r = t.call("card_advance", &json!({"card": "work/p1/c1"}));
        assert_eq!(r["isError"], true, "{r}");
        assert_eq!(
            text_of(&r),
            "error: 4000: exit conditions of stage implement are not met (exit_unmet)"
        );
    }

    /// 모델이 빠뜨린 칸은 인자 형이 잡는다. 서버와 같은 글이고 서버에는 보내지 않는다.
    #[test]
    fn missing_params_fail_like_the_server_without_a_call() {
        let f = fake_server(ok_reply);
        let t = orchestrator(f.sock.clone());
        let r = t.call("card_advance", &json!({}));
        assert_eq!(r["isError"], true, "{r}");
        assert_eq!(text_of(&r), "error: -32602: params.card required");
        let r = t.call("intake_get", &json!({}));
        assert_eq!(text_of(&r), "error: -32602: params.id required");
        assert!(f.log.lock().unwrap().is_empty());
        // 숫자 문자열 limit은 숫자로 넘긴다.
        let r = t.call("read_event", &json!({"limit": "7"}));
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(f.log.lock().unwrap()[0].1["limit"], 7);
    }

    // ---- 진짜 서버: 말한 쪽·주제는 서버가 정한다 ----

    /// 이 프로세스 안에서 도는 jadecode 서버. 인스턴스는 가짜 claude다.
    /// 가짜 claude는 `RUN_AGENT_CHILD`가 든 줄을 받으면 이 시험 실행 파일을 `agent_child_helper`만
    /// 돌리게 다시 부른다. 그 프로세스는 인스턴스의 자손이라 서버가 그 인스턴스의 말로 본다.
    struct Real {
        root: TempRoot,
        socket: PathBuf,
        cards: Vec<String>,
        rt: Option<tokio::runtime::Runtime>,
    }

    impl Drop for Real {
        fn drop(&mut self) {
            for i in ["w1", "o1"] {
                let _ = self.human("instance.stop", json!({ "instance": i }));
            }
            if let Some(rt) = self.rt.take() {
                rt.shutdown_background();
            }
        }
    }

    const CHILD_ENV: &str = "JC_MCP_AGENT_CHILD";

    fn fake_claude(dir: &std::path::Path) -> String {
        let script = dir.join("fake-claude.sh");
        let body = format!(
            r#"#!/bin/sh
echo '{{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{{"name":"jadecode","status":"connected"}}],"tools":[]}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  case "$line" in
    *RUN_AGENT_CHILD*) {env}="{dir}" "{exe}" tools::tests::agent_child_helper --exact --quiet >/dev/null 2>&1 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1,"session_id":"s","usage":{{"input_tokens":1,"output_tokens":1}}}}'
done
"#,
            log = dir.join("fake.log").display(),
            env = CHILD_ENV,
            dir = dir.display(),
            exe = std::env::current_exe().unwrap().display(),
        );
        std::fs::write(&script, body).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script.display().to_string()
    }

    impl Real {
        /// 프로젝트 p1, 카드 하나, 워커 w1(카드)과 오케스트레이터 o1(카드 없음).
        fn start() -> Self {
            use jc_core::workspace::Workspace;
            let root = TempRoot::new("jcmr");
            let dir = root.path().to_path_buf();
            let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
            ws.add_project("p1", None).unwrap();
            ws.add_card(jc_core::NewCard {
                project: "p1".into(),
                title: "card".into(),
                path: vec!["implement".into()],
                ..Default::default()
            })
            .unwrap();
            let cards = ws.cards().unwrap().into_iter().map(|c| c.rel).collect();
            let socket = dir.join(".jadecode/s.sock");
            let cfg = jc_server::ServerConfig {
                fsync: jc_core::store::Fsync::Batch,
                watch: false,
                mcp_socket: socket.clone(),
                claude_bin: Some(fake_claude(&dir)),
                ..Default::default()
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let bind = jc_server::server::Bind::Unix(socket.clone());
            rt.spawn(async move {
                let _ = jc_server::serve(dir, bind, cfg, move |_| {
                    let _ = tx.send(());
                })
                .await;
            });
            rx.recv_timeout(Duration::from_secs(20)).unwrap();
            let me = Real {
                root,
                socket,
                cards,
                rt: Some(rt),
            };
            let card = me.cards[0].clone();
            for p in [
                json!({"role": "worker", "project": "p1", "bot": "worker", "card": card, "id": "w1"}),
                json!({"role": "orchestrator", "project": "p1", "bot": "orchestrator", "id": "o1"}),
            ] {
                me.human("instance.start", p).unwrap();
            }
            me
        }

        /// 사람 연결(이 프로세스는 서버 자신이라 사람이다).
        fn human(&self, method: &str, params: Value) -> Result<Value, jc_rpc::ClientError> {
            BlockingClient::new(Endpoint::unix(&self.socket)).call(method, params)
        }

        fn card_topic(&self) -> String {
            jc_core::topic::card_topic(&self.cards[0])
        }

        /// 인스턴스 `inst`의 자손이 `handle`로 도구 `calls`(`[[도구, 인자], ...]`)를 부르고 결과를 돌려준다.
        fn agent_calls(&self, inst: &str, handle: Value, calls: Value) -> Vec<Value> {
            let dir = self.root.path();
            let resp = dir.join("resp.json");
            let _ = std::fs::remove_file(&resp);
            let req = json!({"socket": self.socket, "handle": handle, "calls": calls});
            std::fs::write(dir.join("req.json"), req.to_string()).unwrap();
            // 막 떴으면 잠깐 거절될 수 있어 다시 해 본다.
            let t0 = std::time::Instant::now();
            let send = json!({"instance": inst, "text": "RUN_AGENT_CHILD", "from": "test"});
            while let Err(e) = self.human("instance.send", send.clone()) {
                assert!(t0.elapsed() < Duration::from_secs(10), "{inst}: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
            while !resp.exists() {
                assert!(
                    t0.elapsed() < Duration::from_secs(60),
                    "agent child never answered"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            serde_json::from_str(&std::fs::read_to_string(&resp).unwrap()).unwrap()
        }

        /// `msg.post` 결과(`{kind, topic, seqs}`)가 가리키는 이벤트(턴 끝 자동 보고와 섞이지 않게 seq로 찾는다).
        fn posted(&self, r: &Value) -> Value {
            let seq = r["seqs"].as_array().unwrap().last().unwrap().clone();
            let evs = self.events_on(r["topic"].as_str().unwrap());
            let ev = evs.into_iter().find(|e| e["seq"] == seq).unwrap();
            assert_eq!(ev["kind"], r["kind"], "{ev}");
            ev
        }

        /// 그 주제에 바로 남은 이벤트(`events.tail`은 아래 주제까지 준다).
        fn events_on(&self, topic: &str) -> Vec<Value> {
            let r = self
                .human("events.tail", json!({"topics": [topic], "limit": 200}))
                .unwrap();
            let evs = r["events"].as_array().unwrap();
            evs.iter()
                .filter(|e| e["topic"] == topic)
                .cloned()
                .collect()
        }
    }

    /// 가짜 claude가 부르는 도우미. 환경 변수가 없으면(보통 시험 실행) 바로 끝난다.
    #[test]
    fn agent_child_helper() {
        let Ok(dir) = std::env::var(CHILD_ENV) else {
            return;
        };
        let dir = PathBuf::from(dir);
        let req: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("req.json")).unwrap()).unwrap();
        let h = &req["handle"];
        let t = Tools::new(Handle {
            role: serde_json::from_value(h["role"].clone()).unwrap(),
            instance_id: h["instance"].as_str().unwrap().into(),
            card: h["card"].as_str().map(String::from),
            project: h["project"].as_str().unwrap().into(),
            socket: req["socket"].as_str().unwrap().into(),
        });
        let out: Vec<Value> = req["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| t.call(c[0].as_str().unwrap(), &c[1]))
            .collect();
        let tmp = dir.join("resp.tmp");
        std::fs::write(&tmp, Value::Array(out).to_string()).unwrap();
        std::fs::rename(&tmp, dir.join("resp.json")).unwrap();
    }

    /// 도구 결과 글(JSON)을 읽는다.
    fn result_of(r: &Value) -> Value {
        assert_eq!(r["isError"], false, "{r}");
        serde_json::from_str(text_of(r)).unwrap()
    }

    /// 카드 없는 인스턴스의 보고는 프로젝트 주제에 서버가 붙인 말한 쪽으로 남는다.
    /// MCP 쪽 핸들이 다른 역할·id를 말해도, 모델이 `actor`를 지어 넣어도 따르지 않는다.
    #[test]
    fn real_server_stamps_actor_and_topic() {
        let s = Real::start();
        let lying = json!({"role": "worker", "instance": "liar", "card": null, "project": "p1"});
        let forged = json!({"role": "worker", "instance": "w1", "card": s.cards[0]});
        let out = s.agent_calls(
            "o1",
            lying,
            json!([["report", {"status": "blocked", "summary": "stuck", "actor": forged}]]),
        );
        let r = result_of(&out[0]);
        assert_eq!(r["kind"], "msg.report", "{r}");
        assert_eq!(r["topic"], "project/p1", "{r}");
        let ev = s.posted(&r);
        assert_eq!(
            ev["body"],
            json!({"status": "blocked", "summary": "stuck", "evidence": [],
                   "actor": {"role": "orchestrator", "instance": "o1", "card": null}})
        );
        // 워커가 지어 넣은 말한 쪽도 버린다: 카드 주제에 진짜 워커로 남는다.
        let handle =
            json!({"role": "worker", "instance": "w1", "card": s.cards[0], "project": "p1"});
        let fake = json!({"role": "orchestrator", "instance": "o1", "card": null});
        let out = s.agent_calls(
            "w1",
            handle,
            json!([["ask", {"question": "q?", "actor": fake}]]),
        );
        let r = result_of(&out[0]);
        assert_eq!(r["topic"], s.card_topic());
        let ask = s.posted(&r);
        assert_eq!(
            ask["body"],
            json!({"question": "q?", "options": [],
                   "actor": {"role": "worker", "instance": "w1", "card": s.cards[0]}})
        );
    }

    /// 오케스트레이터가 워커에게 보낸 말은 워커에게 닿고 워커의 카드 주제에 한 번 남는다.
    /// 사람 말(`msg.human`)로는 남지 않는다.
    #[test]
    fn real_server_send_lands_on_the_worker_card_topic() {
        let s = Real::start();
        let handle =
            json!({"role": "orchestrator", "instance": "o1", "card": null, "project": "p1"});
        let out = s.agent_calls(
            "o1",
            handle,
            json!([["send", {"instance": "w1", "text": "do-this", "reply_to": 4}]]),
        );
        let r = result_of(&out[0]);
        assert_eq!(r["kind"], "msg.instruction", "{r}");
        assert_eq!(r["topic"], s.card_topic(), "{r}");
        let evs = s.events_on(&s.card_topic());
        let ins: Vec<&Value> = evs
            .iter()
            .filter(|e| e["kind"] == "msg.instruction")
            .collect();
        assert_eq!(ins.len(), 1, "{evs:?}");
        assert_eq!(
            ins[0]["body"],
            json!({"to": "w1", "text": "do-this", "reply_to": 4,
                   "actor": {"role": "orchestrator", "instance": "o1", "card": null}})
        );
        assert!(!evs.iter().any(|e| e["kind"] == "msg.human"), "{evs:?}");
        assert!(s
            .events_on("project/p1")
            .iter()
            .all(|e| e["kind"] != "msg.instruction"));
        // 말은 워커에 닿는다.
        let log = s.root.path().join("fake.log");
        let t0 = std::time::Instant::now();
        while !std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("do-this")
        {
            assert!(t0.elapsed() < Duration::from_secs(10), "never delivered");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
