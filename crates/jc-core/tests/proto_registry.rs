//! 프로토콜 등록부 고정 시험.
//!
//! 예전에 여러 파일에 흩어져 있던 목록을 그대로 붙여 두고, 등록부에서 뽑은 목록과 비교한다.
//! 일부러 바꾼 곳은 하나씩 따로 확인한다.

use jc_core::proto::error::codes;
use jc_core::proto::kind::{self, Group, Wake, Writer};
use jc_core::proto::method::{self, Method, Wait};
use jc_core::proto::{error_text, CardStatus, Reason, ReportStatus, Role, RpcError};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// v1 뒤에 더한 종류(서버가 쓴다). 이름은 이제 고정이다.
const ADDED_AFTER_V1: &[&str] = &["card.pr_opened", "card.pr_status"];

/// 일지에 나온 적 있는 종류 전부(점 있는 50개 + 기본 `msg`). 이 목록은 줄기만 한다.
const KNOWN_V1: &[&str] = &[
    "card.added",
    "card.approved",
    "card.blocked_on_permission",
    "card.created",
    "card.exit_checked",
    "card.file_changed",
    "card.file_invalid",
    "card.file_missing",
    "card.from_intake",
    "card.note",
    "card.permission_resolved",
    "card.reconciled",
    "card.stage_changed",
    "card.state_change_rejected",
    "card.status_changed",
    "instance.briefed",
    "instance.exited",
    "instance.failed",
    "instance.file_written",
    "instance.init",
    "instance.mcp_missing",
    "instance.output",
    "instance.restarted",
    "instance.started",
    "instance.tool_use",
    "instance.turn_end",
    "instance.turn_error",
    "instance.wake_digest",
    "intake.closed",
    "intake.received",
    "intake.triaged",
    "msg.ack",
    "msg.ask",
    "msg.error",
    "msg.escalation",
    "msg.human",
    "msg.instruction",
    "msg.note",
    "msg.propose",
    "msg.reply",
    "msg.report",
    "msg.report_done",
    "msg.t",
    "permission.requested",
    "permission.resolved",
    "project.created",
    "project.note",
    "security.refused",
    "bot.created",
    "test.crash",
    "msg",
];

/// v1 뒤에 새로 더한 종류(워크트리 수명, 기준 C10). 서버가 쓰고 스레드에 보인다.
const ADDED_KINDS: &[&str] = &[
    "card.worktree_setup",
    "card.worktree_removed",
    "card.worktree_preserved",
];

/// 예전 jc-server instances.rs `WAKE_KINDS`.
const OLD_WAKE: &[&str] = &[
    "msg.report_done",
    "msg.ask",
    "msg.propose",
    "msg.error",
    "msg.escalation",
    "instance.exited",
    "card.blocked_on_permission",
    "card.stage_changed",
    "card.file_missing",
    "card.state_change_rejected",
    "card.approved",
    "intake.received",
];

/// 예전 jc-core index.rs `CHAT_KINDS`.
const OLD_CHAT: &[&str] = &[
    "msg.human",
    "msg.instruction",
    "msg.reply",
    "instance.output",
    "msg.ask",
    "msg.report",
    "msg.report_done",
    "msg.propose",
    "msg.escalation",
    "msg.error",
    "permission.requested",
];

/// 예전 jc-client view_model.rs `is_thread_event`.
fn old_is_thread(kind: &str) -> bool {
    kind.starts_with("msg.")
        || matches!(
            kind,
            "instance.output"
                | "instance.tool_use"
                | "instance.turn_end"
                | "instance.turn_error"
                | "instance.started"
                | "instance.exited"
                | "instance.failed"
                | "instance.restarted"
                | "card.created"
                | "card.stage_changed"
                | "card.status_changed"
                | "permission.requested"
                | "permission.resolved"
                | "instance.file_written"
                | "card.from_intake"
                | "card.added"
                | "intake.received"
                | "intake.triaged"
        )
}

/// 예전 jc-client format.rs `event_line` 이름표.
fn old_label(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "msg.report_done" => "보고(완료)",
        "msg.report" => "보고",
        "msg.ask" => "질문",
        "msg.propose" => "제안",
        "msg.error" => "오류",
        "msg.escalation" => "사람에게 올림",
        "msg.reply" => "답",
        "msg.instruction" => "지시",
        "msg.ack" => "확인",
        "instance.output" => "출력",
        "instance.wake_digest" => "깨우기",
        _ => return None,
    })
}

/// 예전 jc-server stages.rs `RESERVED_KINDS`.
const OLD_RESERVED: &[&str] = &["card.approved", "card.exit_checked", "security.refused"];

/// 원격 접속(C4)에서 더한 종류. 게이트웨이가 워크스페이스를 만들 때 첫 줄로 쓴다. RPC로는 누구도 못 넣는다.
const REMOTE_KINDS: &[&str] = &["workspace.created"];

/// 예전 jc-server caller.rs `HUMAN_ONLY`.
const OLD_HUMAN_ONLY: &[&str] = &[
    "permission.resolve",
    "intake.reply",
    "connectors.save",
    "connectors.remove",
    "card.approve",
];

/// 예전 jc-server rpc.rs `Method::names()`(핵심 26개 + `EXT_METHODS` 13개), 순서 그대로.
const OLD_METHOD_NAMES: &[&str] = &[
    "server.info",
    "server.stats",
    "events.append",
    "events.subscribe",
    "events.head",
    "events.tail",
    "cards.list",
    "card.get",
    "card.set_status",
    "card.advance",
    "card.approve",
    "card.exit_status",
    "card.append_event",
    "card.add",
    "project.add",
    "projects.list",
    "instances.list",
    "instance.start",
    "instance.send",
    "instance.stop",
    "permission.request",
    "permission.resolve",
    "permissions.pending",
    "bots.list",
    "agents.list",
    "policy.get",
    "intake.add",
    "intake.list",
    "intake.get",
    "intake.triage",
    "intake.close",
    "intake.reply",
    "intake.sync_github",
    "connectors.list",
    "connectors.presets",
    "connectors.save",
    "connectors.remove",
    "connectors.sync",
    "connectors.test",
];

/// 예전 jc-server server.rs `card_set_status`의 `OK`와 jadecode-cli `VALID_STATUSES`(둘이 같았다).
const OLD_STATUSES: &[&str] = &[
    "idle",
    "working",
    "blocked",
    "waiting_human",
    "done",
    "failed",
];

/// 예전 거절 이유(`Error::refused` 19곳 + `Advanced::Refused` 3곳 + exit_unmet).
const OLD_REASONS: &[&str] = &[
    "stale",
    "not_on_path",
    "path_end",
    "reserved",
    "human_only",
    "limit",
    "instance",
    "permission",
    "exit_config",
    "exit_unmet",
    "exists",
    "test_failed",
    "state",
    "no_connector",
    "reply_failed",
    "fetch_failed",
    "gh_missing",
    "gh_failed",
];

fn set<'a>(it: impl IntoIterator<Item = &'a str>) -> BTreeSet<&'a str> {
    it.into_iter().collect()
}

fn names(specs: &[kind::KindSpec]) -> Vec<&'static str> {
    specs.iter().map(|k| k.name).collect()
}

// ---------- 종류 ----------

#[test]
fn known_kinds_are_frozen() {
    assert_eq!(KNOWN_V1.len(), 51);
    assert_eq!(
        kind::ALL.len(),
        51,
        "실행 중에 쓰는 종류는 51개(v1 45개 + PR 2개 + 워크트리 3개 + 원격 1개)"
    );
    let all = names(kind::ALL);
    assert_eq!(set(all.iter().copied()).len(), all.len(), "이름이 겹친다");
    let mut union = set(all.iter().copied());
    union.extend(kind::TEST_ONLY.iter().copied());
    union.insert(kind::DEFAULT_APPEND);
    let mut want = set(KNOWN_V1.iter().copied());
    want.extend(ADDED_AFTER_V1.iter().copied());
    want.extend(ADDED_KINDS.iter().copied());
    want.extend(REMOTE_KINDS.iter().copied());
    assert_eq!(union, want);
    for k in ADDED_KINDS {
        let s = kind::spec(k).unwrap();
        assert_eq!(s.writer, Writer::Server, "{k}");
        assert!(s.thread, "{k}");
        assert!(matches!(s.wake, Wake::Never), "{k}");
        assert!(!KNOWN_V1.contains(k), "{k}");
    }
    for t in kind::TEST_ONLY {
        assert!(kind::spec(t).is_none(), "{t}는 등록하지 않는다");
    }
}

#[test]
fn wake_is_old_list_minus_file_missing_plus_blocked_report() {
    let mut want = set(OLD_WAKE.iter().copied());
    // 만드는 곳이 없는 종류는 뺀다.
    assert!(want.remove("card.file_missing"));
    // 막힌 보고는 깨운다(본문 규칙).
    want.insert("msg.report");
    assert_eq!(set(kind::wake_prefilter().iter().copied()), want);
    for k in OLD_WAKE.iter().filter(|k| **k != "card.file_missing") {
        assert!(kind::wakes(k, &json!({})), "{k}");
    }
    assert!(!kind::wakes("card.file_missing", &json!({})));
    // 반쯤 쓴 파일에서도 나오므로 깨우지 않는다.
    assert!(!kind::wakes("card.file_invalid", &json!({})));
    assert!(kind::wakes("msg.report", &json!({"status": "blocked"})));
    assert!(!kind::wakes(
        "msg.report",
        &json!({"status": "blocked", "auto": true})
    ));
    assert!(!kind::wakes("msg.report", &json!({"status": "progress"})));
    assert!(!kind::wakes("msg.report", &json!({"status": "done"})));
    assert!(!kind::wakes("msg.note", &json!({})));
}

#[test]
fn chat_preview_is_old_list_without_auto_reports() {
    assert_eq!(
        set(kind::chat_kinds().iter().copied()),
        set(OLD_CHAT.iter().copied())
    );
    assert_eq!(kind::chat_kinds().len(), 11);
    for k in OLD_CHAT {
        assert!(kind::chat_preview(k, &json!({})), "{k}");
    }
    assert!(!kind::chat_preview("msg.report", &json!({"auto": true})));
    assert!(kind::chat_preview(
        "msg.report",
        &json!({"auto": false, "status": "progress"})
    ));
    assert!(!kind::chat_preview("msg.ack", &json!({})));
}

#[test]
fn thread_is_old_rule_plus_file_invalid() {
    let probes = KNOWN_V1
        .iter()
        .copied()
        .chain(ADDED_AFTER_V1.iter().copied())
        .chain(["msg.future", "other.kind", "card.future"]);
    for k in probes {
        let want = old_is_thread(k) || k == "card.file_invalid" || k == "card.pr_opened";
        assert_eq!(kind::is_thread(k), want, "{k}");
    }
    assert!(kind::is_thread("card.file_invalid"));
    assert!(!old_is_thread("card.file_invalid"));
}

#[test]
fn labels_are_old_labels_plus_file_invalid() {
    for k in KNOWN_V1 {
        let want = match *k {
            "card.file_invalid" => Some("task.md 오류"),
            // 이름표만 바꿨다(예전 `보고(완료)`). 일지 바이트와는 상관없다.
            "msg.report_done" => Some("완료 보고"),
            _ => old_label(k),
        };
        assert_eq!(kind::label(k), want, "{k}");
    }
    assert_eq!(old_label("card.file_invalid"), None);
    for k in ADDED_AFTER_V1 {
        assert_eq!(kind::label(k), None, "{k}");
    }
}

#[test]
fn pr_kinds_are_server_written_and_quiet() {
    for k in ADDED_AFTER_V1 {
        let s = kind::spec(k).unwrap();
        assert_eq!(s.writer, Writer::Server, "{k}");
        assert!(
            matches!(s.wake, Wake::Never),
            "{k}: 오케스트레이터를 깨우지 않는다"
        );
        assert!(!s.chat_preview && !s.conversation, "{k}");
    }
    assert!(
        !kind::is_thread("card.pr_status"),
        "상태 기록은 스레드에 보이지 않는다"
    );
}

#[test]
fn audit_only_kinds_are_hidden_and_quiet() {
    for k in ["instance.briefed", "instance.mcp_missing"] {
        let s = kind::spec(k).unwrap();
        assert!(!s.thread, "{k}");
        assert_eq!(s.label, None, "{k}");
        assert!(matches!(s.wake, Wake::Never), "{k}");
        assert!(!kind::wakes(k, &json!({})), "{k}");
        assert!(!kind::is_thread(k), "{k}");
    }
}

#[test]
fn conversation_covers_messages_output_and_digest() {
    for s in kind::ALL {
        let want = s.name.starts_with("msg.")
            || s.name == "instance.output"
            || s.name == "instance.wake_digest";
        assert_eq!(s.conversation, want, "{}", s.name);
    }
    assert!(kind::is_conversation(
        "msg.report",
        &json!({"status": "done"})
    ));
    assert!(!kind::is_conversation("msg.report", &json!({"auto": true})));
    // 등록하지 않은 msg.* 는 예전처럼 넣는다.
    assert!(kind::is_conversation("msg.note", &json!({})));
    assert!(!kind::is_conversation("card.created", &json!({})));
    assert!(!kind::is_conversation("msg", &json!({})));
}

#[test]
fn writer_tiers() {
    let agent = [
        "msg.report",
        "msg.report_done",
        "msg.ask",
        "msg.propose",
        "msg.error",
        "msg.escalation",
        "msg.ack",
        "msg.reply",
        "msg.instruction",
    ];
    for s in kind::ALL {
        let want = if agent.contains(&s.name) {
            Writer::Agent
        } else if s.name == "card.note" {
            Writer::Free
        } else if OLD_RESERVED.contains(&s.name) || REMOTE_KINDS.contains(&s.name) {
            Writer::ServerOnly
        } else {
            Writer::Server
        };
        assert_eq!(s.writer, want, "{}", s.name);
        assert_eq!(kind::writer(s.name), want, "{}", s.name);
    }
    assert_eq!(kind::writer("msg"), Writer::Free);
    assert_eq!(kind::writer("msg.note"), Writer::Agent, "모르는 종류");
    assert_eq!(kind::writer("anything.else"), Writer::Agent);
    assert_eq!(kind::writer("msg.human"), Writer::Server);
    let mut reserved = set(OLD_RESERVED.iter().copied());
    reserved.extend(REMOTE_KINDS.iter().copied());
    assert_eq!(set(kind::server_only().iter().copied()), reserved);
}

#[test]
fn groups() {
    for k in ["msg.ask", "msg.propose", "msg.error", "msg.escalation"] {
        assert_eq!(kind::group(k), Group::Question, "{k}");
    }
    for k in ["msg.human", "msg.reply", "msg.instruction"] {
        assert_eq!(kind::group(k), Group::HumanReply, "{k}");
    }
    assert_eq!(kind::group("msg.report"), Group::None);
    assert_eq!(kind::group("nope"), Group::None);
}

#[test]
fn every_registered_kind_has_a_body_except_free_ones() {
    assert_eq!(
        jc_core::proto::body::untyped_registered_kinds(),
        vec!["card.file_missing", "card.note"]
    );
}

// ---------- 메서드 ----------

#[test]
fn method_names_are_frozen_in_order() {
    // 예전 39개는 그대로, 새 메서드는 끝에만 붙는다.
    assert_eq!(Method::ALL.len(), 44);
    let names = method::names();
    assert_eq!(&names[..OLD_METHOD_NAMES.len()], OLD_METHOD_NAMES);
    assert_eq!(
        &names[OLD_METHOD_NAMES.len()..],
        &[
            "msg.post",
            "card.pr_open",
            "card.pr_status",
            "card.worktree_cleanup",
            "inbox.list"
        ]
    );
    for m in Method::ALL {
        assert_eq!(Method::parse(m.name()), Some(*m));
        assert_eq!(m.spec().name, m.name());
    }
    assert_eq!(Method::parse("nope"), None);
    assert_eq!(Method::parse("msg.post"), Some(Method::MsgPost));
    assert!(!Method::MsgPost.spec().human_only);
}

#[test]
fn for_each_method_visits_every_method() {
    macro_rules! collect {
        ($( ($v:ident, $n:literal, $p:ty, $r:ty) ),* $(,)?) => {
            vec![$( (Method::$v, $n, std::any::type_name::<$p>(), std::any::type_name::<$r>()) ),*]
        };
    }
    let rows: Vec<(Method, &str, &str, &str)> = jc_core::for_each_method!(collect);
    assert_eq!(rows.len(), 44);
    for (i, (m, n, p, _r)) in rows.iter().enumerate() {
        assert_eq!(Method::ALL[i], *m);
        assert_eq!(m.name(), *n);
        assert!(p.contains("Params"), "{n}: {p}");
    }
}

#[test]
fn method_flags() {
    assert_eq!(
        set(method::human_only()),
        set(OLD_HUMAN_ONLY.iter().copied())
    );
    for m in Method::ALL {
        let want = match m.name() {
            "permission.request" => Wait::Human,
            "connectors.sync" | "connectors.test" | "intake.sync_github" | "card.pr_open"
            | "card.pr_status" => Wait::Long,
            // 새 워크트리의 셋업 명령을 돌리고 답한다(명령마다 서버가 한도를 둔다).
            "card.advance" | "instance.start" => Wait::Gate,
            _ => Wait::Default,
        };
        assert_eq!(m.spec().wait, want, "{}", m.name());
    }
    assert_eq!(Wait::HUMAN_SECS, 1560);
    assert!(method::spec("card.approve").unwrap().human_only);
    // PR 단계의 에이전트도 PR을 연다(사람만 하는 일이 아니다). 범위·초안은 서버가 정한다.
    assert!(!method::spec("card.pr_open").unwrap().human_only);
    assert!(!method::spec("card.pr_status").unwrap().human_only);
    assert!(method::spec("nope").is_none());
}

#[test]
fn params_specs_list_required_fields() {
    let p = Method::CardAdd.params_spec();
    let req: Vec<&str> = p.iter().filter(|f| f.required).map(|f| f.name).collect();
    assert_eq!(req, vec!["project", "title"]);
    assert!(Method::ServerInfo.params_spec().is_empty());
}

// ---------- 오류 ----------

/// jc-mcp rpc_client.rs·jadecode-cli main.rs에 있던 `error_text` 사본.
fn old_error_text(e: &Value) -> String {
    let mut s = format!(
        "{}: {}",
        e["code"],
        e["message"].as_str().unwrap_or("error")
    );
    if let Some(r) = e["data"]["reason"].as_str() {
        s.push_str(&format!(" ({r})"));
    }
    s
}

#[test]
fn reasons_round_trip() {
    let mut all: Vec<&str> = OLD_REASONS.to_vec();
    all.extend([
        "not_found",
        "ambiguous",
        "no_repo",
        "no_commits",
        "push_failed",
        "setup_failed",
        "timeout",
    ]);
    assert_eq!(all.len(), 25);
    assert_eq!(Reason::KNOWN.len(), 25);
    for s in &all {
        let r = Reason::from(*s);
        assert!(!matches!(r, Reason::Other(_)), "{s}");
        assert_eq!(r.as_str(), *s);
        assert_eq!(serde_json::to_value(&r).unwrap(), json!(s));
        assert_eq!(serde_json::from_value::<Reason>(json!(s)).unwrap(), r);
    }
    let o = Reason::from("zzz");
    assert_eq!(o, Reason::Other("zzz".into()));
    assert_eq!(o.as_str(), "zzz");
}

#[test]
fn rpc_error_display_matches_error_text() {
    let refused = RpcError::refused("no", "limit");
    let mut extra = serde_json::Map::new();
    extra.insert("stage".into(), json!("verify"));
    extra.insert("results".into(), json!([{"kind": "human", "ok": false}]));
    let unmet = RpcError::refused_with("exit conditions not met", Reason::ExitUnmet, extra);
    let plain = RpcError::invalid_params("params.card required");
    for e in [&refused, &unmet, &plain] {
        let v = serde_json::to_value(e).unwrap();
        assert_eq!(e.to_string(), error_text(&v));
        assert_eq!(error_text(&v), old_error_text(&v));
    }
    assert_eq!(refused.to_string(), "4000: no (limit)");
    assert_eq!(
        unmet.to_string(),
        "4000: exit conditions not met (exit_unmet)"
    );
    assert_eq!(plain.to_string(), "-32602: params.card required");
    assert_eq!(unmet.reason(), Some(Reason::ExitUnmet));
    assert_eq!(plain.reason(), None);
    assert_eq!(
        plain.clone().with_reason(Reason::NotFound).reason(),
        Some(Reason::NotFound)
    );
    // 예전 rpc::Error 와 같은 모양.
    assert_eq!(
        serde_json::to_value(&refused).unwrap(),
        json!({"code": 4000, "message": "no", "data": {"reason": "limit"}})
    );
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({"code": codes::INVALID_PARAMS, "message": "params.card required"})
    );
    let v = serde_json::to_value(&unmet).unwrap();
    assert_eq!(v["data"]["stage"], "verify");
    assert_eq!(v["data"]["reason"], "exit_unmet");
}

#[test]
fn error_text_of_odd_frames() {
    for f in [
        json!({"message": "x"}),
        json!({"code": 1}),
        json!({}),
        json!({"code": -32601, "message": "no method", "data": {"reason": 5}}),
        json!(null),
    ] {
        assert_eq!(error_text(&f), old_error_text(&f), "{f}");
    }
    assert_eq!(error_text(&json!({"message": "x"})), "null: x");
    assert_eq!(error_text(&json!({"code": 1})), "1: error");
}

// ---------- 상태 ----------

#[test]
fn statuses() {
    let got: Vec<&str> = CardStatus::ALL.iter().map(|s| s.as_str()).collect();
    assert_eq!(got, OLD_STATUSES);
    assert_eq!(ReportStatus::Done.card_status(), CardStatus::WaitingHuman);
    assert_eq!(ReportStatus::Blocked.card_status(), CardStatus::Blocked);
    assert_eq!(ReportStatus::Progress.card_status(), CardStatus::Working);
    assert_eq!(ReportStatus::Done.kind(), "msg.report_done");
    assert_eq!(ReportStatus::Progress.kind(), "msg.report");
    assert_eq!(ReportStatus::Blocked.kind(), "msg.report");
    assert_eq!(Role::parse("x"), Role::Worker);
    assert_eq!(Role::parse("orchestrator"), Role::Orchestrator);
    assert_eq!(
        jc_core::proto::DEFAULT_PATH,
        &["refine", "implement", "verify", "pr", "report"]
    );
}

// ---------- 인자 ----------

#[test]
fn lenient_integers() {
    use jc_core::proto::params::{from_params, IntakeSyncGithubParams};
    let p: IntakeSyncGithubParams =
        from_params(&json!({"project": "p", "repo": "a/b", "limit": "30"})).unwrap();
    assert_eq!(p.limit(), 30);
    let p: IntakeSyncGithubParams =
        from_params(&json!({"project": "p", "repo": "a/b", "limit": 30})).unwrap();
    assert_eq!(p.limit(), 30);
    let p: IntakeSyncGithubParams =
        from_params(&json!({"project": "p", "repo": "a/b", "limit": 7})).unwrap();
    assert_eq!(p.limit(), 7);
    assert!(from_params::<IntakeSyncGithubParams>(
        &json!({"project": "p", "repo": "a/b", "limit": "abc"})
    )
    .is_err());
    let p: IntakeSyncGithubParams = from_params(&json!({"project": "p", "repo": "a/b"})).unwrap();
    assert_eq!(p.limit(), 30, "없으면 기본값");
    let p: jc_core::proto::params::EventsTailParams = from_params(&json!({"limit": "30"})).unwrap();
    assert_eq!(p.limit(), 30);
}

#[test]
fn msg_post_params_are_tagged_by_kind() {
    use jc_core::proto::params::{from_params, AgentMsg, MsgPostParams};
    let p: MsgPostParams = from_params(
        &json!({"msg": {"kind": "report", "status": "done", "summary": "s", "evidence": ["a"]}}),
    )
    .unwrap();
    assert_eq!(
        p.msg,
        AgentMsg::Report {
            status: ReportStatus::Done,
            summary: "s".into(),
            evidence: vec!["a".into()],
        }
    );
    let p: MsgPostParams = from_params(&json!({"msg": {"kind": "ack", "upto": "12"}})).unwrap();
    assert_eq!(p.msg, AgentMsg::Ack { upto: 12 });
    let p: MsgPostParams =
        from_params(&json!({"msg": {"kind": "instruction", "to": "w1", "text": "go"}})).unwrap();
    assert_eq!(p.msg.kind(), "instruction");
    // 필수 칸이 빠지면 모두 거절한다.
    for k in [
        "report",
        "ask",
        "propose",
        "error",
        "escalation",
        "ack",
        "reply",
        "instruction",
    ] {
        assert!(
            from_params::<MsgPostParams>(&json!({"msg": {"kind": k}})).is_err(),
            "{k}"
        );
    }
    let e = from_params::<MsgPostParams>(&json!({})).unwrap_err();
    assert_eq!(e.message, "params.msg required");
    let e = from_params::<MsgPostParams>(&json!({"msg": {"kind": "shout"}})).unwrap_err();
    assert!(e.message.starts_with("params.msg: "), "{}", e.message);
}
