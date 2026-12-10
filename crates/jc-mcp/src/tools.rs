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
    /// 서버가 `--features`로 알려 준 켜진 기능 깃발. 도구 목록이 이것을 따라 늘어난다.
    pub features: Vec<String>,
    _lock: Mutex<()>,
}

/// 카드 경로 `work/<p>/<c>`에서 미리보기 기본 이름 `<c>-web`(소문자·숫자·`-`만).
pub fn default_preview_name(card: &str) -> Option<String> {
    let leaf = card.rsplit('/').next().filter(|s| !s.is_empty())?;
    let mut n: String = leaf
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    n = n.trim_matches('-').to_string();
    n.truncate(40);
    let n = n.trim_end_matches('-');
    (!n.is_empty()).then(|| format!("{n}-web"))
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name": name, "description": description, "inputSchema": schema})
}

impl Tools {
    pub fn new(handle: Handle) -> Self {
        Self::with_features(handle, vec![])
    }

    /// 켜진 기능 깃발과 함께 만든다(`--features a,b`).
    pub fn with_features(handle: Handle, features: Vec<String>) -> Self {
        Self {
            handle,
            features,
            _lock: Mutex::new(()),
        }
    }

    fn feature(&self, id: &str) -> bool {
        self.features.iter().any(|f| f == id)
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
            if self.feature(jc_core::features::ids::FAN_OUT) {
                if let Some(props) = out
                    .last_mut()
                    .and_then(|t| t["inputSchema"]["properties"].as_object_mut())
                {
                    props.insert(
                        "parent".into(),
                        json!({"type": "string", "description": "부모 카드(하위 카드로 만들 때)"}),
                    );
                }
                out.push(tool(
                    "card_split",
                    "카드 하나를 하위 카드 여럿으로 쪼갠다. 하위 카드는 부모와 같은 단계 경로로 시작하고, 모두 끝나면 card.children_done이 온다.",
                    json!({
                        "type": "object",
                        "properties": {
                            "card": {"type": "string", "description": "부모 카드"},
                            "children": {"type": "array", "items": {"type": "object", "properties": {
                                "title": {"type": "string"},
                                "body": {"type": "string", "description": "task.md 본문(markdown)"}
                            }, "required": ["title"]}}
                        },
                        "required": ["card", "children"]
                    }),
                ));
            }
            out.push(tool(
                "card_advance",
                "카드를 경로의 다음 단계로 옮긴다. 단계 종료 조건 검사는 아직 서버가 하지 않는다.",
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
        if self.feature(jc_core::features::ids::COORDINATOR_MAIL)
            && self.handle.role == Role::Orchestrator
        {
            out.push(tool(
                "mail_send",
                "다른 프로젝트의 오케스트레이터에게 짧은 메시지를 보낸다. 받는 쪽에는 믿지 않는 에이전트 입력으로 보인다. 비밀(토큰·키·비밀번호)은 보내지 않는다.",
                json!({
                    "type": "object",
                    "properties": {
                        "to_project": {"type": "string", "description": "받는 프로젝트 이름"},
                        "text": {"type": "string"}
                    },
                    "required": ["to_project", "text"]
                }),
            ));
        }
        if self.feature(jc_core::features::ids::PR_LINKS) {
            out.push(tool(
                "pr_link",
                "카드에 PR 주소를 붙인다(GitHub `/pull/<n>`, GitLab `/-/merge_requests/<n>`). 오케스트레이터는 card를 준다.",
                json!({
                    "type": "object",
                    "properties": {
                        "url": {"type": "string"},
                        "card": {"type": "string", "description": "카드(워커는 생략하면 자기 카드)"}
                    },
                    "required": ["url"]
                }),
            ));
        }
        if self.feature(jc_core::features::ids::PROJECT_CONTEXT) {
            out.push(tool(
                "context_list",
                "이 프로젝트의 공유 맥락 파일(명세·조사·규칙) 목록을 본다.",
                json!({"type": "object", "properties": {}}),
            ));
            out.push(tool(
                "context_read",
                "프로젝트 맥락 파일 하나를 읽는다.",
                json!({
                    "type": "object",
                    "properties": {"name": {"type": "string", "description": "파일 이름(예: conventions.md)"}},
                    "required": ["name"]
                }),
            ));
            out.push(tool(
                "context_write",
                "프로젝트 맥락 파일에 쓴다. 새로 알게 된 규칙·조사 결과는 append=true로 짧게 덧붙인다.",
                json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string"},
                        "text": {"type": "string", "description": "markdown"},
                        "append": {"type": "boolean", "description": "true면 끝에 덧붙인다(기본 true)"}
                    },
                    "required": ["name", "text"]
                }),
            ));
        }
        out.push(tool(
            "preview",
            "이 머신에서 띄운 개발 서버(127.0.0.1:<port>)를 이름 붙여 사람이 휴대폰·브라우저로 열 수 있게 신고한다. 서버를 띄운 뒤 한 번 부른다. 같은 이름을 다시 부르면 포트만 바뀐다. remove=true면 내린다.",
            json!({
                "type": "object",
                "properties": {
                    "port": {"type": "integer", "description": "개발 서버 포트(127.0.0.1)"},
                    "name": {"type": "string", "description": "소문자·숫자·'-'. 없으면 <카드>-web"},
                    "card": {"type": "string", "description": "카드 경로(없으면 이 인스턴스의 카드)"},
                    "remove": {"type": "boolean"}
                }
            }),
        ));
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
    fn rpc(&self, method: &str, mut params: Value) -> Result<Value> {
        // 서버가 일지에 "이 인스턴스가 했다"고 찍게 한다(유닉스 소켓에서만 받아들인다).
        if let Some(o) = params.as_object_mut() {
            o.insert(
                "_actor".into(),
                Value::String(format!("instance:{}", self.handle.instance_id)),
            );
        }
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
            "preview" => {
                let card = args["card"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| self.handle.card.clone())
                    .unwrap_or_default();
                let name = match args["name"].as_str() {
                    Some(n) => n.to_string(),
                    None => default_preview_name(&card)
                        .ok_or_else(|| anyhow::anyhow!("name required (no card bound)"))?,
                };
                if args["remove"].as_bool() == Some(true) {
                    return self.rpc("preview.remove", json!({"name": name}));
                }
                let Some(port) = args["port"].as_u64() else {
                    anyhow::bail!("port required");
                };
                let mut p = json!({"name": name, "port": port});
                if !card.is_empty() {
                    p["card"] = json!(card);
                }
                self.rpc("preview.register", p)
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
                let seq = self.rpc(
                    "events.append",
                    json!({"topic": self.topic(), "kind": kind, "body": body}),
                )?;
                let _ = self.rpc("instance.send", json!({"instance": inst, "text": text}));
                Ok(seq)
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
                for k in ["path", "repos", "depends_on", "body", "parent"] {
                    if let Some(v) = args.get(k) {
                        p[k] = v.clone();
                    }
                }
                self.rpc("card.add", p)
            }
            "card_advance" => self.rpc("card.advance", json!({"card": args["card"]})),
            "card_split" => self.rpc(
                "card.split",
                json!({"card": args["card"], "children": args["children"]}),
            ),
            "mail_send" => self.rpc(
                "mail.send",
                json!({"from_project": self.handle.project, "to_project": args["to_project"],
                       "text": args["text"]}),
            ),
            "pr_link" => {
                let card = args["card"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| self.handle.card.clone())
                    .unwrap_or_default();
                self.rpc("card.set_pr", json!({"card": card, "url": args["url"]}))
            }
            "context_list" => self.rpc("context.list", json!({"project": self.handle.project})),
            "context_read" => self.rpc(
                "context.get",
                json!({"project": self.handle.project, "name": args["name"]}),
            ),
            "context_write" => self.rpc(
                "context.put",
                json!({"project": self.handle.project, "name": args["name"], "text": args["text"],
                       "append": args.get("append").and_then(|v| v.as_bool()).unwrap_or(true)}),
            ),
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
            "preview",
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
    fn preview_names() {
        assert_eq!(
            default_preview_name("work/p1/c12").as_deref(),
            Some("c12-web")
        );
        assert_eq!(
            default_preview_name("work/p1/Fix_Login!").as_deref(),
            Some("fix-login-web")
        );
        assert_eq!(default_preview_name(""), None);
        let t = worker();
        // 서버가 없으면 도구 오류로 끝난다(포트가 없으면 서버까지 가지 않는다).
        assert_eq!(t.call("preview", &json!({}))["isError"], true);
    }

    #[test]
    fn unknown_tool_is_error() {
        let t = worker();
        let r = t.call("nope", &json!({}));
        assert_eq!(r["isError"], true);
    }

    #[test]
    fn feature_tools_only_when_on() {
        let h = |role| Handle {
            role,
            instance_id: "o1".into(),
            card: None,
            project: "p1".into(),
            socket: PathBuf::from("/nonexistent"),
        };
        let names = |t: &Tools| -> Vec<String> {
            t.list()
                .iter()
                .map(|x| x["name"].as_str().unwrap().to_string())
                .collect()
        };
        let off = Tools::new(h(Role::Orchestrator));
        let n = names(&off);
        assert!(!n
            .iter()
            .any(|x| x.starts_with("context_") || x == "card_split"));
        let add = off
            .list()
            .into_iter()
            .find(|x| x["name"] == "card_add")
            .unwrap();
        assert!(add["inputSchema"]["properties"].get("parent").is_none());

        let on = Tools::with_features(
            h(Role::Orchestrator),
            vec!["project_context".into(), "fan_out".into()],
        );
        let n = names(&on);
        for t in [
            "context_list",
            "context_read",
            "context_write",
            "card_split",
        ] {
            assert!(n.contains(&t.to_string()), "{n:?}");
        }
        let add = on
            .list()
            .into_iter()
            .find(|x| x["name"] == "card_add")
            .unwrap();
        assert!(add["inputSchema"]["properties"].get("parent").is_some());
        // 워커는 맥락 도구만 받는다(쪼개기는 오케스트레이터 일).
        let w = Tools::with_features(
            h(Role::Worker),
            vec!["project_context".into(), "fan_out".into()],
        );
        let n = names(&w);
        assert!(n.contains(&"context_write".to_string()));
        assert!(!n.contains(&"card_split".to_string()));
    }

    #[test]
    fn mail_and_pr_tools_only_when_on() {
        let h = |role| Handle {
            role,
            instance_id: "o1".into(),
            card: None,
            project: "p1".into(),
            socket: PathBuf::from("/nonexistent"),
        };
        let names = |t: &Tools| -> Vec<String> {
            t.list()
                .iter()
                .map(|x| x["name"].as_str().unwrap().to_string())
                .collect()
        };
        let off = names(&Tools::new(h(Role::Orchestrator)));
        assert!(!off.iter().any(|x| x == "mail_send" || x == "pr_link"));
        let on = vec!["coordinator_mail".to_string(), "pr_links".to_string()];
        let o = names(&Tools::with_features(h(Role::Orchestrator), on.clone()));
        assert!(o.contains(&"mail_send".to_string()), "{o:?}");
        assert!(o.contains(&"pr_link".to_string()), "{o:?}");
        // 워커는 PR만 붙이고 다른 프로젝트에 메시지를 보내지 않는다.
        let w = names(&Tools::with_features(h(Role::Worker), on));
        assert!(w.contains(&"pr_link".to_string()));
        assert!(!w.contains(&"mail_send".to_string()));
    }
}
