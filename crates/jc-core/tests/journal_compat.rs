//! 일지 바이트 고정(골든) 시험.
//!
//! 생산자마다 지금 코드의 `json!` 글자를 그대로 붙이고, 같은 값을 정해진 모양(typed)으로 만들어 비교한다.
//! - `to_value(&typed) == json!(old)`
//! - `to_string(&to_value(&typed)) == json!(old).to_string()`(키 순서까지)
//!
//! 두 모드에서 돈다: 기본(`Map`이 이름순)과 `--features test-preserve-order`(넣은 순서).
//! 소스 글자와 비교하지 않는다. 일지는 언제나 `Value`를 거쳐 쓰이므로 `Value` 끼리 비교한다.

use jc_core::proto::body::*;
use jc_core::proto::status::{CardStatus, Decision, ReportStatus, Role, Source};
use jc_core::proto::Reason;
use jc_core::taskmd::RepoRef;
use jc_core::NewEvent;
use serde_json::{json, Value};

/// 정해진 모양과 예전 글자가 같은 줄을 만드는지.
fn same<B: EventBody>(typed: &B, old: Value) {
    let v = serde_json::to_value(typed).unwrap();
    assert_eq!(v, old, "{}", B::KIND);
    assert_eq!(
        serde_json::to_string(&v).unwrap(),
        old.to_string(),
        "{} 키 순서",
        B::KIND
    );
    // 예전 줄을 읽어 다시 쓰면 같은 바이트다.
    let back: B = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&back).unwrap().to_string(),
        old.to_string()
    );
    // NewEvent::typed 도 같은 본문을 만든다.
    let ne = NewEvent::typed("project/p1", typed);
    assert_eq!(ne.kind, B::KIND);
    assert_eq!(ne.body.to_string(), old.to_string());
    // 종류로 읽으면 정해진 모양이다.
    assert!(
        matches!(decode(B::KIND, &old), Decoded::Typed(_)),
        "{}",
        B::KIND
    );
}

fn mcp_actor(role: &str, instance: &str, card: Option<&str>) -> Value {
    // jc-mcp tools.rs call_inner
    json!({
        "role": role,
        "instance": instance,
        "card": card,
    })
}

// ---------- jc-core ----------

#[test]
fn core_store_producers() {
    // store.rs 복구 card.reconciled
    let (old_hash, old_stage, old_status) = ("h0", "refine", "idle");
    let (new_hash, new_stage, new_status) = ("h1", "implement", "working");
    same(
        &CardReconciled {
            source: "recovery".into(),
            prev_hash: old_hash.into(),
            hash: new_hash.into(),
            prev: StageStatus {
                stage: old_stage.into(),
                status: old_status.into(),
            },
            now: StageStatus {
                stage: new_stage.into(),
                status: new_status.into(),
            },
        },
        serde_json::json!({
            "source":"recovery",
            "prev_hash":old_hash,
            "hash":new_hash,
            "prev":{"stage":old_stage,"status":old_status},
            "now":{"stage":new_stage,"status":new_status},
        }),
    );
    // store.rs check_card card.file_invalid
    let (h, e, source) = ("abc", "frontmatter not closed", "watch");
    same(
        &CardFileInvalid {
            hash: h.into(),
            error: e.into(),
            source: source.into(),
            ..Default::default()
        },
        serde_json::json!({"hash":h,"error":e.to_string(),"source":source}),
    );
    // 새 칸은 있을 때만 끝에 붙는다.
    same(
        &CardFileInvalid {
            hash: h.into(),
            error: "x at line 3 column 7".into(),
            source: source.into(),
            code: Some("yaml".into()),
            line: Some(4),
            column: Some(7),
        },
        serde_json::json!({"hash":h,"error":"x at line 3 column 7","source":source,
            "code":"yaml","line":4,"column":7}),
    );
    // store.rs check_card card.file_changed (이전 해시 있음·없음)
    for prev in [Some("p0"), None] {
        same(
            &CardFileChanged {
                prev_hash: prev.map(String::from),
                hash: h.into(),
                source: source.into(),
            },
            serde_json::json!({"prev_hash":prev.map(|p| p.to_string()),"hash":h,"source":source}),
        );
    }
    // store.rs check_card card.state_change_rejected
    same(
        &CardStateChangeRejected {
            attempted: StageStatus {
                stage: "pr".into(),
                status: "done".into(),
            },
            kept: StageStatus {
                stage: "refine".into(),
                status: "idle".into(),
            },
            source: "watch".into(),
        },
        serde_json::json!({
            "attempted":{"stage":"pr","status":"done"},
            "kept":{"stage":"refine","status":"idle"},
            "source":"watch"
        }),
    );
}

#[test]
fn card_created_and_added_core_and_server() {
    let id = "01CARD";
    let title = "로그인 rate limit";
    let project = "p1";
    let path = vec!["refine".to_string(), "implement".to_string()];
    let repos = vec![RepoRef {
        repo: "api".into(),
        branch: "feat/x".into(),
        base: "main".into(),
    }];
    let depends_on = vec!["01DEP".to_string()];
    for parent in [None, Some("01PARENT".to_string())] {
        let typed = CardCreated {
            id: id.into(),
            title: title.into(),
            project: project.into(),
            path: path.clone(),
            repos: repos.clone(),
            depends_on: depends_on.clone(),
            parent: parent.clone(),
        };
        // jc-core card.rs add_card
        same(
            &typed,
            serde_json::json!({"id":id,"title":title,"project":project,"path":path,
                "repos":repos,"depends_on":depends_on,"parent":parent}),
        );
        // jc-server server.rs card_add
        same(
            &typed,
            json!({"id":id,"title":title,"project":project,"path":path,
                       "repos":repos,"depends_on":depends_on,"parent":parent}),
        );
    }
    let rel = "work/p1/login-01card";
    same(
        &CardAdded {
            card: rel.into(),
            id: id.into(),
            title: title.into(),
            remote: None,
        },
        serde_json::json!({"card":rel,"id":id,"title":title}),
    );
}

#[test]
fn project_created_core_and_server() {
    let (name, slug) = ("Rate Limit", "rate-limit");
    // jc-core workspace.rs add_project: repo_path 칸이 없다.
    for repo in [Some("api"), None] {
        same(
            &ProjectCreated {
                name: name.into(),
                slug: slug.into(),
                repos: repo.map(String::from),
                repo_path: None,
            },
            serde_json::json!({"name":name,"slug":slug,"repos":repo}),
        );
    }
    // jc-server server.rs project_add: repo_path 는 늘 쓴다(없으면 null).
    for (repo, repo_path) in [
        (
            Some("api".to_string()),
            Some(std::path::PathBuf::from("/src/api")),
        ),
        (None, None),
        (Some("api".to_string()), None),
    ] {
        same(
            &ProjectCreated {
                name: name.into(),
                slug: slug.into(),
                repos: repo.clone(),
                repo_path: Some(repo_path.as_ref().map(|p| p.display().to_string())),
            },
            json!({"name":name,"slug":slug,"repos":repo,
                   "repo_path": repo_path.as_ref().map(|p| p.display().to_string())}),
        );
    }
}

// ---------- jc-server server.rs ----------

#[test]
fn server_card_producers() {
    // set_status(edit_front 안) card.status_changed
    let (from, status, source) = ("idle", "working", "rpc");
    same(
        &CardStatusChanged {
            from: from.into(),
            to: status.into(),
            source: Some(Source::Rpc),
        },
        json!({"from": from, "to": status, "source": source}),
    );
    // advance(edit_front 안) card.stage_changed
    let (from, next) = ("refine", "implement".to_string());
    same(
        &CardStageChanged {
            from: from.into(),
            to: next.clone(),
            source: Source::Rpc,
        },
        json!({"from": from, "to": next, "source": "rpc"}),
    );
    // exit_gate card.exit_checked
    let results: Vec<Value> = vec![
        json!({"kind": "skip", "stage": "verify", "ok": false,
            "detail": format!("stage {} has exit conditions; advance one stage at a time", "verify")}),
        json!({"kind": "command", "ok": true, "detail": "exit 0", "command": "true"}),
    ];
    let ok = results.iter().all(|r| r["ok"] == true);
    let (stage, to) = ("implement", "pr");
    same(
        &CardExitChecked {
            stage: stage.into(),
            to: to.into(),
            ok,
            results: results.clone(),
        },
        json!({"stage": stage, "to": to, "ok": ok, "results": results}),
    );
    // card_approve card.approved
    let note = String::new();
    same(
        &CardApproved {
            stage: stage.into(),
            note: note.clone(),
            source: Source::Human,
            remote: None,
        },
        json!({"stage": stage, "note": note, "source": "human"}),
    );
}

#[test]
fn server_pr_producers() {
    // pr.rs card.pr_opened(v1 뒤에 더한 종류: 이 모양이 이제 고정이다)
    same(
        &CardPrOpened {
            number: 12,
            url: "https://github.com/o/r/pull/12".into(),
            branch: "jc/c1".into(),
            base: "main".into(),
            repo: "app".into(),
            draft: false,
        },
        json!({"number": 12, "url": "https://github.com/o/r/pull/12", "branch": "jc/c1",
               "base": "main", "repo": "app", "draft": false}),
    );
    // pr.rs card.pr_status
    same(
        &CardPrStatus {
            number: 12,
            url: "https://github.com/o/r/pull/12".into(),
            state: jc_core::proto::PrState::Open,
            draft: false,
            checks: PrChecks {
                passing: 3,
                failing: 0,
                pending: 1,
            },
            review: "REVIEW_REQUIRED".into(),
            mergeable: "MERGEABLE".into(),
        },
        json!({"number": 12, "url": "https://github.com/o/r/pull/12", "state": "open",
               "draft": false, "checks": {"passing": 3, "failing": 0, "pending": 1},
               "review": "REVIEW_REQUIRED", "mergeable": "MERGEABLE"}),
    );
}

#[test]
fn server_security_refused() {
    for pid in [Some(4242), None] {
        let method = "permission.resolve";
        same(
            &SecurityRefused {
                method: method.into(),
                pid,
                reason: Reason::HumanOnly,
            },
            json!({"method": method, "pid": pid, "reason": "human_only"}),
        );
    }
}

#[test]
fn server_messages() {
    // instance_send msg.human
    let (inst, text) = ("w-1", "계속해");
    same(
        &MsgHuman {
            instance: inst.into(),
            text: text.into(),
            from: "human".into(),
            remote: None,
        },
        json!({"instance": inst, "text": text, "from": "human"}),
    );
    // ask_user_question msg.ask
    let q = "어느 쪽?".to_string();
    let options: Vec<String> = vec!["A".into(), "B".into()];
    for card in [Some("work/p1/c1".to_string()), None] {
        same(
            &MsgAsk {
                question: q.clone(),
                options: Some(json!(options)),
                via: Some("AskUserQuestion".into()),
                instance: Some(inst.into()),
                actor: Actor::new(Role::Worker, inst, card.clone()),
            },
            json!({"question": q, "options": options, "via":"AskUserQuestion","instance":inst,
                   "actor":{"role":"worker","instance":inst,"card":card}}),
        );
    }
}

// ---------- jc-server instances.rs ----------

#[test]
fn instance_lifecycle() {
    let id = "w-01abc".to_string();
    // wake 결과 instance.wake_digest
    let (events, last) = (3u64, 41u64);
    same(
        &InstanceWakeDigest { events, upto: last },
        json!({"events": events, "upto": last}),
    );
    // on_file instance.file_written
    let (path, ok) = ("src/lib.rs", true);
    same(
        &InstanceFileWritten {
            instance: id.clone(),
            path: path.into(),
            ok,
        },
        serde_json::json!({"instance": id, "path": path, "ok": ok}),
    );
    // spawn_driver instance.started
    let pid: u32 = 4242;
    for (card, model, policy) in [
        (
            Some("work/p1/c1".to_string()),
            Some("model-a".to_string()),
            Some("acceptEdits".to_string()),
        ),
        (None, None, None),
    ] {
        same(
            &InstanceStarted {
                instance: id.clone(),
                role: Role::Worker,
                bot: "worker".into(),
                bot_model: model.clone(),
                session_id: "sess".into(),
                pid,
                agent: "claude".into(),
                protocol: "stream-json".into(),
                cwd: "/ws/work/p1/c1".into(),
                card: card.clone(),
                policy: policy.clone(),
                project: None,
            },
            json!({
                "instance": id,
                "role": Role::Worker.as_str(),
                "bot": "worker",
                "bot_model": model,
                "session_id": "sess",
                "pid": pid,
                "agent": "claude",
                "protocol": "stream-json",
                "cwd": "/ws/work/p1/c1",
                "card": card,
                "policy": policy,
            }),
        );
    }
    // run_instance instance.briefed
    let brief = "브리프";
    same(
        &InstanceBriefed {
            instance: id.clone(),
            chars: brief.len() as u64,
        },
        json!({"instance":id,"chars":brief.len()}),
    );
    // instance.failed (세 곳 같은 글자)
    let e = anyhow::anyhow!("spawn failed");
    same(
        &InstanceFailed {
            instance: id.clone(),
            error: e.to_string(),
            ..Default::default()
        },
        json!({"instance":id,"error":e.to_string()}),
    );
    // 새 칸은 있을 때만 끝에 붙는다.
    same(
        &InstanceFailed {
            instance: id.clone(),
            error: "spawn claude: No such file or directory (os error 2)".into(),
            phase: Some("respawn".into()),
            code: Some("not_found".into()),
            agent: Some("claude".into()),
        },
        json!({"instance":id,"error":"spawn claude: No such file or directory (os error 2)",
            "phase":"respawn","code":"not_found","agent":"claude"}),
    );
    // instance.exited process_end·stopped·ended
    let (turns, restarts): (u64, u32) = (3, 1);
    for reason in ["process_end", "stopped", "ended"] {
        same(
            &InstanceExited {
                instance: id.clone(),
                turns: Some(turns),
                restarts: Some(restarts as u64),
                reason: reason.into(),
            },
            json!({"instance":id,"turns":turns,"restarts":restarts,"reason":reason}),
        );
    }
    // instance.restarted (프로세스 끝) · (MCP 빠짐)
    same(
        &InstanceRestarted {
            instance: id.clone(),
            resume: true,
            attempt: restarts as u64,
            pid,
            reason: None,
        },
        json!({"instance":id,"resume":true,"attempt":restarts,"pid":pid}),
    );
    same(
        &InstanceRestarted {
            instance: id.clone(),
            resume: true,
            attempt: restarts as u64,
            pid,
            reason: Some("mcp_missing".into()),
        },
        json!({"instance":id,"resume":true,"attempt":restarts,"pid":pid,"reason":"mcp_missing"}),
    );
}

#[test]
fn instance_turns() {
    let id = "w-01abc".to_string();
    let bot = "worker".to_string();
    // instance.init
    for jc in [Some("connected".to_string()), None] {
        let connected = jc.is_some();
        same(
            &InstanceInit {
                instance: id.clone(),
                session_id: "sess".into(),
                model: "m".into(),
                mcp_jadecode: jc.clone(),
                mcp_connected: connected,
            },
            json!({"instance":id,"session_id":"sess","model":"m",
                    "mcp_jadecode": jc,
                    "mcp_connected": connected}),
        );
    }
    // instance.mcp_missing (servers 는 에이전트가 알린 목록 그대로)
    let servers = json!([{"name": "jadecode", "status": "failed"}]);
    same(
        &InstanceMcpMissing {
            instance: id.clone(),
            servers: servers.clone(),
        },
        json!({"instance":id,"servers":servers}),
    );
    // instance.output
    let text = "작업을 시작한다".to_string();
    same(
        &InstanceOutput {
            instance: id.clone(),
            bot: bot.clone(),
            output_kind: "text".into(),
            text: text.clone(),
        },
        json!({"instance":id,"bot":bot,"kind":"text","text":text}),
    );
    // instance.tool_use
    let (name, input) = ("Bash", json!({"command": "ls"}));
    same(
        &InstanceToolUse {
            instance: id.clone(),
            bot: bot.clone(),
            tool: name.into(),
            input: input.clone(),
        },
        json!({"instance":id,"bot":bot,"tool":name,"input":input}),
    );
    // instance.turn_end
    let (turns, num_turns, is_error) = (2u64, 5u64, false);
    for (summary, cost, model) in [
        (Some("끝".to_string()), 0.0123f64, Some("m".to_string())),
        (None, 0.0, None),
    ] {
        same(
            &InstanceTurnEnd {
                instance: id.clone(),
                turn: turns,
                num_turns,
                is_error,
                usage: TurnUsage {
                    input: 10,
                    output: 20,
                    cache_create: 30,
                    cache_read: 40,
                    cost_usd: cost,
                    model: model.clone(),
                },
                text: summary.clone(),
            },
            json!({"instance":id,"turn":turns,"num_turns":num_turns,
                    "is_error":is_error,"usage":{"input":10u64,"output":20u64,
                        "cache_create":30u64,"cache_read":40u64,
                        "cost_usd":cost,"model":model},
                    "text":summary}),
        );
    }
    // 자동 msg.report
    let card = Some("work/p1/c1".to_string());
    let t = "진행 중".to_string();
    same(
        &MsgReport {
            status: Some(ReportStatus::Progress),
            summary: t.clone(),
            evidence: None,
            auto: Some(true),
            actor: Actor::new(Role::Worker, id.clone(), card.clone()),
        },
        json!({"status":"progress","summary":t,"auto":true,
               "actor":{"role":"worker","instance":id,"card":card}}),
    );
    // instance.turn_error
    for summary in [Some("오류".to_string()), None] {
        same(
            &InstanceTurnError {
                instance: id.clone(),
                turn: turns,
                text: summary.clone(),
                subtype: None,
            },
            json!({"instance":id,"turn":turns,"text":summary}),
        );
    }
    same(
        &InstanceTurnError {
            instance: id.clone(),
            turn: turns,
            text: None,
            subtype: Some("error_max_turns".into()),
        },
        json!({"instance":id,"turn":turns,"text":null,"subtype":"error_max_turns"}),
    );
}

#[test]
fn permission_producers() {
    let instance = "w-1".to_string();
    let tool = "Bash".to_string();
    let tool_use_id = "tu-1".to_string();
    let input = json!({"command": "cargo test"});
    for mode in ["auto_allow", "ask_human"] {
        let typed = PermissionRequested {
            instance: instance.clone(),
            tool: tool.clone(),
            tool_use_id: tool_use_id.clone(),
            input: input.clone(),
            mode: mode.into(),
        };
        assert_eq!(typed.needs_human(), mode == "ask_human");
        same(
            &typed,
            json!({"instance":instance,"tool":tool,"tool_use_id":tool_use_id,"input":input,
                   "mode": mode}),
        );
    }
    // 정책 허용(message 없음)
    let seq = 17u64;
    same(
        &PermissionResolved {
            instance: instance.clone(),
            tool: tool.clone(),
            decision: Decision::Allow,
            source: Source::Policy,
            request_seq: seq,
            message: None,
            remote: None,
        },
        json!({"instance":instance,"tool":tool,"decision":"allow","source":"policy","request_seq":seq}),
    );
    // 사람·시간 초과·인스턴스
    for (allow, stopped, restarted, timed_out) in [
        (true, false, false, false),
        (false, false, false, true),
        (false, true, false, false),
        (false, false, true, false),
    ] {
        let message = "msg".to_string();
        let source = if stopped || restarted {
            Source::Instance
        } else if timed_out {
            Source::Timeout
        } else {
            Source::Human
        };
        same(
            &PermissionResolved {
                instance: instance.clone(),
                tool: tool.clone(),
                decision: Decision::from_allow(allow),
                source,
                request_seq: seq,
                message: Some(message.clone()),
                remote: None,
            },
            json!({"instance":instance,"tool":tool,"decision": if allow {"allow"} else {"deny"},
                    "source": if stopped || restarted {"instance"} else if timed_out {"timeout"} else {"human"},
                    "request_seq":seq,"message":message}),
        );
    }
    // 재시작 정리: 남은 요청 줄에서 칸을 옮긴다.
    let p = json!({"seq": seq, "topic": "project/p1/card/c1",
                   "body": {"instance": instance, "tool": tool}});
    let b = &p["body"];
    same(
        &PermissionResolved {
            instance: instance.clone(),
            tool: tool.clone(),
            decision: Decision::Deny,
            source: Source::Restart,
            request_seq: seq,
            message: Some("서버가 다시 시작되어 요청한 인스턴스가 없다".into()),
            remote: None,
        },
        json!({"instance": b["instance"], "tool": b["tool"], "decision": "deny",
               "source": "restart", "request_seq": p["seq"],
               "message": "서버가 다시 시작되어 요청한 인스턴스가 없다"}),
    );
    let i = json!({"body": {"instance": instance}});
    let b = &i["body"];
    same(
        &InstanceExited {
            instance: instance.clone(),
            turns: None,
            restarts: None,
            reason: "server_restart".into(),
        },
        json!({"instance": b["instance"], "reason": "server_restart"}),
    );
}

#[test]
fn card_permission_status_bodies() {
    let instance = "w-1".to_string();
    let tool = "Bash".to_string();
    let seq = 17u64;
    // set_status(SetFrontRaw) card.blocked_on_permission
    same(
        &CardBlockedOnPermission {
            instance: instance.clone(),
            tool: tool.clone(),
            request_seq: seq,
        },
        json!({"instance":instance,"tool":tool,"request_seq":seq}),
    );
    // set_status(SetFrontRaw) card.permission_resolved
    for (allow, restarted) in [(true, false), (false, false), (false, true)] {
        let typed = CardPermissionResolved {
            instance: Some(instance.clone()),
            allow,
            request_seq: Some(seq),
            restarted: Some(restarted),
            source: None,
            to: None,
        };
        // 서버가 task.md에 쓰는 값과 같다.
        let server_wrote = if allow || restarted {
            CardStatus::Working
        } else {
            CardStatus::Blocked
        };
        assert_eq!(
            Body::CardPermissionResolved(typed.clone()).card_status_effect(),
            Some(server_wrote)
        );
        same(
            &typed,
            json!({"instance":instance,"allow":allow,"request_seq":seq,
                       "restarted":restarted}),
        );
    }
    // sweep_orphans SetFrontRaw
    let typed = CardPermissionResolved {
        allow: false,
        source: Some(Source::Restart),
        ..Default::default()
    };
    assert_eq!(
        Body::CardPermissionResolved(typed.clone()).card_status_effect(),
        Some(CardStatus::Blocked)
    );
    same(&typed, json!({"allow": false, "source": "restart"}));
    // 새 칸 `to`가 있으면 그것을 따른다.
    let with_to = CardPermissionResolved {
        to: Some(CardStatus::Working),
        ..typed
    };
    assert_eq!(with_to.status(), CardStatus::Working);
}

// ---------- jc-server intake.rs ----------

#[test]
fn intake_producers() {
    let id = "in-01abc".to_string();
    let (source, external_id) = ("github".to_string(), "gh-1".to_string());
    let s = |x: &str| x.to_string();
    let p = json!({"title": "버그", "body": "본문", "url": "https://x", "from": "kim",
                   "connector": "gh", "raw_id": "42"});
    same(
        &IntakeReceived {
            id: id.clone(),
            source: source.clone(),
            title: s("버그"),
            body: s("본문"),
            url: s("https://x"),
            from: s("kim"),
            external_id: external_id.clone(),
            connector: s("gh"),
            raw_id: s("42"),
        },
        json!({"id": id, "source": source, "title": s("버그"), "body": p["body"].as_str().unwrap_or(""),
               "url": s("https://x"), "from": s("kim"), "external_id": external_id,
               "connector": s("gh"), "raw_id": s("42")}),
    );
    let params = json!({"note": "중복"});
    same(
        &IntakeTriaged {
            id: id.clone(),
            decision: "archive".into(),
            note: Some("중복".into()),
            card: None,
            brief: None,
        },
        json!({"id": id, "decision": "archive", "note": params["note"].as_str().unwrap_or("")}),
    );
    let (card, brief) = ("work/p1/c1".to_string(), "요약".to_string());
    same(
        &IntakeTriaged {
            id: id.clone(),
            decision: "card".into(),
            note: None,
            card: Some(card.clone()),
            brief: Some(brief.clone()),
        },
        json!({"id": id, "decision": "card", "card": card, "brief": brief}),
    );
    let (url, from) = ("https://x".to_string(), "kim".to_string());
    same(
        &CardFromIntake {
            intake: id.clone(),
            source: source.clone(),
            url: url.clone(),
            from: from.clone(),
        },
        json!({"intake": id, "source": source, "url": url, "from": from}),
    );
    let params = json!({});
    same(
        &IntakeClosed {
            id: id.clone(),
            note: String::new(),
            reply: None,
            via: None,
        },
        json!({"id": id, "note": params["note"].as_str().unwrap_or("")}),
    );
    let (text, connector) = ("고쳤습니다".to_string(), "gh".to_string());
    same(
        &IntakeClosed {
            id: id.clone(),
            note: "replied".into(),
            reply: Some(text.clone()),
            via: Some(connector.clone()),
        },
        json!({"id": id, "note": "replied", "reply": text, "via": connector}),
    );
}

// ---------- jadecode-cli (오프라인 Store::set_front) ----------

#[test]
fn cli_offline_producers() {
    // main.rs card status
    let (cur, status) = ("idle".to_string(), "blocked".to_string());
    same(
        &CardStatusChanged {
            from: cur.clone(),
            to: status.clone(),
            source: Some(Source::Cli),
        },
        json!({"from": cur, "to": status, "source": "cli"}),
    );
    // main.rs card next
    let (from, next) = ("refine".to_string(), "implement");
    same(
        &CardStageChanged {
            from: from.clone(),
            to: next.into(),
            source: Source::Cli,
        },
        json!({"from": from, "to": next, "source": "cli"}),
    );
}

// ---------- jc-bench ----------

#[test]
fn bench_rows() {
    // main.rs 스냅숏 메시지(EventRow)
    let filler = "가".repeat(10);
    same(
        &MsgReport {
            status: None,
            summary: filler.repeat(2),
            evidence: None,
            auto: None,
            actor: Actor {
                role: None,
                instance: "w-1".into(),
                card: None,
            },
        },
        json!({"summary": filler.repeat(2), "actor": {"instance": "w-1"}}),
    );
    // main.rs 반영 비용 card.status_changed(source 없음)
    same(
        &CardStatusChanged {
            from: "idle".into(),
            to: "working".into(),
            source: None,
        },
        json!({"from": "idle", "to": "working"}),
    );
    // main.rs 쓰기 부하 줄은 모양이 자유롭다(`text`·`n`). 정해진 모양으로 읽히지 않는다.
    let body = "x".repeat(8);
    let load = json!({"text": body, "n": 3});
    assert!(matches!(
        decode("msg.report", &load),
        Decoded::Malformed { .. }
    ));
}

// ---------- 에이전트(jc-mcp tools.rs, pi 확장) ----------

#[test]
fn mcp_tool_bodies() {
    let card = Some("work/p1/c1");
    let actor = mcp_actor("worker", "w-1", card);
    let typed_actor = Actor::new(Role::Worker, "w-1", card.map(String::from));
    let args = json!({"status": "done", "summary": "끝", "evidence": ["cargo test"],
                      "question": "어느 쪽?", "options": ["A", "B"], "detail": "자세히",
                      "message": "안 된다", "upto": 41, "instance": "w-2", "text": "해라",
                      "reply_to": 40, "escalated_from": 39});
    // report / report_done
    for status in ["done", "progress", "blocked"] {
        let body = json!({
            "status": status,
            "summary": args["summary"].as_str().unwrap_or(""),
            "evidence": args.get("evidence").cloned().unwrap_or(json!([])),
            "actor": actor,
        });
        let typed = MsgReport {
            status: ReportStatus::parse(status),
            summary: "끝".into(),
            evidence: Some(json!(["cargo test"])),
            auto: None,
            actor: typed_actor.clone(),
        };
        if status == "done" {
            same(&MsgReportDone(typed), body);
        } else {
            same(&typed, body);
        }
    }
    // ask
    same(
        &MsgAsk {
            question: "어느 쪽?".into(),
            options: Some(json!(["A", "B"])),
            via: None,
            instance: None,
            actor: typed_actor.clone(),
        },
        json!({
            "question": args["question"].as_str().unwrap_or(""),
            "options": args.get("options").cloned().unwrap_or(json!([])),
            "actor": actor,
        }),
    );
    // propose
    same(
        &MsgPropose {
            summary: "끝".into(),
            detail: "자세히".into(),
            propose_kind: "human_procedure".into(),
            actor: typed_actor.clone(),
        },
        json!({
            "summary": args["summary"].as_str().unwrap_or(""),
            "detail": args["detail"].as_str().unwrap_or(""),
            "kind": "human_procedure",
            "actor": actor,
        }),
    );
    // error
    let m = args["message"].as_str().unwrap_or("");
    same(
        &MsgError {
            message: m.into(),
            actor: typed_actor.clone(),
        },
        json!({"message": m, "actor": actor}),
    );
    // ack
    let upto = args["upto"].as_u64().unwrap_or(0);
    same(
        &MsgAck {
            upto,
            actor: typed_actor.clone(),
        },
        json!({"upto": upto, "actor": actor}),
    );
    // send / reply
    let orch = mcp_actor("orchestrator", "o-1", None);
    let orch_typed = Actor::new(Role::Orchestrator, "o-1", None);
    let direct = MsgDirect {
        to: "w-2".into(),
        text: "해라".into(),
        reply_to: json!(40),
        actor: orch_typed.clone(),
    };
    let body = json!({
        "to": args["instance"].as_str().unwrap_or(""),
        "text": args["text"].as_str().unwrap_or(""),
        "reply_to": args.get("reply_to").cloned().unwrap_or(Value::Null),
        "actor": orch,
    });
    same(&MsgReply(direct.clone()), body.clone());
    same(&MsgInstruction(direct), body);
    // reply_to 가 없으면 null
    same(
        &MsgInstruction(MsgDirect {
            to: "w-2".into(),
            text: "해라".into(),
            reply_to: Value::Null,
            actor: orch_typed.clone(),
        }),
        json!({"to": "w-2", "text": "해라", "reply_to": Value::Null, "actor": orch}),
    );
    // escalate
    same(
        &MsgEscalation {
            summary: "끝".into(),
            detail: "자세히".into(),
            escalated_from: json!(39),
            actor: orch_typed.clone(),
        },
        json!({
            "summary": args["summary"],
            "detail": args.get("detail").cloned().unwrap_or(json!("")),
            "escalated_from": args.get("escalated_from").cloned().unwrap_or(Value::Null),
            "actor": orch,
        }),
    );
}

#[test]
fn pi_tool_bodies() {
    // pi 확장(TS)이 보내는 본문. JS 객체의 키 순서 그대로 적는다.
    for card in [Some("work/p1/c1"), None] {
        let actor = json!({ "role": "worker", "instance": "w-1", "card": card });
        let typed_actor = Actor::new(Role::Worker, "w-1", card.map(String::from));
        same(
            &MsgReport {
                status: Some(ReportStatus::Blocked),
                summary: "막힘".into(),
                evidence: None,
                auto: None,
                actor: typed_actor.clone(),
            },
            json!({ "status": "blocked", "summary": "막힘", "actor": actor }),
        );
        same(
            &MsgAsk {
                question: "왜?".into(),
                options: None,
                via: None,
                instance: None,
                actor: typed_actor.clone(),
            },
            json!({ "question": "왜?", "actor": actor }),
        );
        same(
            &MsgPropose {
                summary: "배포".into(),
                detail: String::new(),
                propose_kind: "human_procedure".into(),
                actor: typed_actor,
            },
            json!({ "summary": "배포", "detail": "", "kind": "human_procedure", "actor": actor }),
        );
    }
}

/// 원격 접속에서 한 일의 표시(`remote`)는 새로 더한 칸이다. 없으면 예전 줄과 바이트가 같고(위의 시험들),
/// 있으면 본문 끝 칸 하나로 붙는다. 예전 읽는 쪽은 모르는 칸을 무시한다.
#[test]
fn remote_marker_is_additive() {
    let dev = || {
        Some(RemoteFrom {
            device: "d-1".into(),
            name: "폰".into(),
        })
    };
    let r = json!({"device": "d-1", "name": "폰"});
    same(
        &PermissionResolved {
            instance: "w1".into(),
            tool: "Bash".into(),
            decision: Decision::Allow,
            source: Source::Human,
            request_seq: 7,
            message: Some("ok".into()),
            remote: dev(),
        },
        json!({"instance":"w1","tool":"Bash","decision":"allow","source":"human",
               "request_seq":7,"message":"ok","remote":r}),
    );
    same(
        &CardApproved {
            stage: "verify".into(),
            note: String::new(),
            source: Source::Human,
            remote: dev(),
        },
        json!({"stage":"verify","note":"","source":"human","remote":r}),
    );
    same(
        &MsgHuman {
            instance: "w1".into(),
            text: "네".into(),
            from: "human".into(),
            remote: dev(),
        },
        json!({"instance":"w1","text":"네","from":"human","remote":r}),
    );
    same(
        &CardAdded {
            card: "work/p/c".into(),
            id: "01X".into(),
            title: "t".into(),
            remote: dev(),
        },
        json!({"card":"work/p/c","id":"01X","title":"t","remote":r}),
    );
    same(
        &WorkspaceCreated {
            name: "api".into(),
            path: "/home/me/jadecode/api".into(),
            clone: Some("https://example.com/a.git".into()),
            git_init: None,
            remote: dev(),
        },
        json!({"name":"api","path":"/home/me/jadecode/api",
               "clone":"https://example.com/a.git","remote":r}),
    );
    // 예전 줄(칸 없음)을 읽으면 `remote`는 없다.
    let old: MsgHuman =
        serde_json::from_value(json!({"instance":"w1","text":"x","from":"human"})).unwrap();
    assert_eq!(old.remote, None);
}

#[test]
fn typed_events_round_trip_through_journal_line() {
    // NewEvent::typed → 일지 줄 → Event → body_as / decode
    let typed = MsgHuman {
        instance: "w-1".into(),
        text: "안녕".into(),
        from: "human".into(),
        remote: None,
    };
    let ne = NewEvent::typed("project/p1/card/c1", &typed);
    let line = json!({"seq": 1, "ts": 2, "topic": ne.topic, "kind": ne.kind, "body": ne.body});
    let ev: jc_core::event::Event = serde_json::from_value(line).unwrap();
    assert_eq!(ev.body_as::<MsgHuman>(), Some(typed.clone()));
    assert_eq!(ev.body_as::<MsgAsk>(), None, "종류가 다르면 None");
    match ev.decode() {
        Decoded::Typed(Body::MsgHuman(b)) => assert_eq!(b, typed),
        other => panic!("{other:?}"),
    }
}

/// 줄마다 기대하는 결과: T 정해진 모양, U 모양 없는 종류, M 모양 어긋남.
/// `tests/fixtures/journal_v1.jsonl`의 줄 순서와 같다.
const CORPUS_EXPECT: &str =
    "TTTTTTTUTUTTTTTTTTTTTTTTTTTTTTTTTTTTTUTTTTUTTTUTUUUUUUUUUUUUMMMMMMMTTUTMMMUTT";

#[test]
fn decode_corpus_v1() {
    let text = include_str!("fixtures/journal_v1.jsonl");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        CORPUS_EXPECT.len(),
        "기대 목록과 줄 수가 다르다"
    );
    for (line, want) in lines.iter().zip(CORPUS_EXPECT.chars()) {
        let ev: jc_core::event::Event = serde_json::from_str(line).unwrap();
        let got = ev.decode();
        let ok = match (&got, want) {
            (Decoded::Typed(b), 'T') => {
                // 정해진 모양으로 읽은 줄은 다시 써도 같은 본문이다.
                assert_eq!(b.kind(), ev.kind, "{line}");
                assert_eq!(b.to_value(), ev.body, "{line}");
                true
            }
            (Decoded::Unknown { kind, body }, 'U') => kind == &ev.kind && body == &ev.body,
            (Decoded::Malformed { kind, .. }, 'M') => kind == &ev.kind,
            _ => false,
        };
        assert!(ok, "seq {}: 기대 {want}, 결과 {got:?}", ev.seq);
    }
    // 등록된 종류(점 있는 것, 시험용, 기본 `msg`)가 모두 한 줄 이상 있다.
    let kinds: std::collections::BTreeSet<String> = lines
        .iter()
        .map(|l| {
            serde_json::from_str::<jc_core::event::Event>(l)
                .unwrap()
                .kind
        })
        .collect();
    // v1 뒤에 더한 종류는 이 모음에 없다(`server_worktree_lifecycle`이 모양을 고정한다).
    let added = [
        jc_core::proto::kind::CARD_WORKTREE_SETUP,
        jc_core::proto::kind::CARD_WORKTREE_REMOVED,
        jc_core::proto::kind::CARD_WORKTREE_PRESERVED,
        // 원격 접속(`remote_marker_is_additive`가 모양을 고정한다).
        jc_core::proto::kind::WORKSPACE_CREATED,
    ];
    for k in jc_core::proto::kind::ALL {
        if added.contains(&k.name) {
            assert!(!kinds.contains(k.name), "{}는 v1 뒤에 더했다", k.name);
            continue;
        }
        assert!(kinds.contains(k.name), "{} 줄이 없다", k.name);
    }
    for k in jc_core::proto::kind::TEST_ONLY {
        assert!(kinds.contains(*k), "{k} 줄이 없다");
    }
    assert!(kinds.contains(jc_core::proto::kind::DEFAULT_APPEND));
}

/// 워크트리 수명(C10) 종류. 새 종류라 예전 줄은 없다. 칸 이름과 순서를 여기서 고정한다.
#[test]
fn server_worktree_lifecycle() {
    use jc_core::proto::{CleanupTrigger, KeepReason};
    same(
        &CardWorktreeSetup {
            repo: "app".into(),
            ok: false,
            required: true,
            steps: vec![
                SetupStep {
                    cmd: "pnpm install".into(),
                    exit_code: Some(0),
                    ms: 1200,
                    detail: "exit 0".into(),
                    error_kind: None,
                },
                SetupStep {
                    cmd: "sleep 9".into(),
                    exit_code: None,
                    ms: 600_000,
                    detail: "timed out after 600s".into(),
                    error_kind: None,
                },
            ],
            shared: vec![SharedLink {
                path: "node_modules".into(),
                ok: true,
                detail: "linked".into(),
                code: None,
            }],
            log: ".jadecode/logs/worktree/p1/c1/app.log".into(),
        },
        json!({
            "repo": "app", "ok": false, "required": true,
            "steps": [
                {"cmd": "pnpm install", "exit_code": 0, "ms": 1200, "detail": "exit 0"},
                {"cmd": "sleep 9", "exit_code": null, "ms": 600000, "detail": "timed out after 600s"},
            ],
            "shared": [{"path": "node_modules", "ok": true, "detail": "linked"}],
            "log": ".jadecode/logs/worktree/p1/c1/app.log",
        }),
    );
    // 새 칸(`error_kind`·`code`)은 있을 때만 끝에 붙는다.
    same(
        &CardWorktreeSetup {
            repo: "app".into(),
            ok: false,
            required: false,
            steps: vec![SetupStep {
                cmd: "nope".into(),
                exit_code: None,
                ms: 1,
                detail: "failed to start: No such file or directory (os error 2)".into(),
                error_kind: Some("not_found".into()),
            }],
            shared: vec![SharedLink {
                path: "dist".into(),
                ok: false,
                detail: "tracked by git (only untracked paths are shared)".into(),
                code: Some("tracked".into()),
            }],
            log: "l".into(),
        },
        json!({
            "repo": "app", "ok": false, "required": false,
            "steps": [{"cmd": "nope", "exit_code": null, "ms": 1,
                "detail": "failed to start: No such file or directory (os error 2)",
                "error_kind": "not_found"}],
            "shared": [{"path": "dist", "ok": false,
                "detail": "tracked by git (only untracked paths are shared)", "code": "tracked"}],
            "log": "l",
        }),
    );
    same(
        &CardWorktreeRemoved {
            repo: "app".into(),
            path: "work/p1/c1/app".into(),
            forced: false,
            trigger: CleanupTrigger::Done,
        },
        json!({"repo": "app", "path": "work/p1/c1/app", "forced": false, "trigger": "done"}),
    );
    for (reason, s) in [
        (KeepReason::Dirty, "dirty"),
        (KeepReason::Unpushed, "unpushed"),
        (KeepReason::Running, "running"),
        (KeepReason::Error, "error"),
    ] {
        same(
            &CardWorktreePreserved {
                repo: "app".into(),
                path: "work/p1/c1/app".into(),
                reason,
                detail: "1 changed file: a.txt".into(),
                trigger: CleanupTrigger::Manual,
                facts: KeepFacts::default(),
            },
            json!({"repo": "app", "path": "work/p1/c1/app", "reason": s,
                "detail": "1 changed file: a.txt", "trigger": "manual"}),
        );
    }
    // 새 칸은 있을 때만 뒤에 붙는다.
    same(
        &CardWorktreePreserved {
            repo: "app".into(),
            path: "work/p1/c1/app".into(),
            reason: KeepReason::Unpushed,
            detail: "2 commits on jc/c not pushed or merged".into(),
            trigger: CleanupTrigger::Done,
            facts: KeepFacts {
                branch: Some("jc/c".into()),
                commits: 2,
                ..Default::default()
            },
        },
        json!({"repo": "app", "path": "work/p1/c1/app", "reason": "unpushed",
            "detail": "2 commits on jc/c not pushed or merged", "trigger": "done",
            "branch": "jc/c", "commits": 2}),
    );
    same(
        &CardWorktreePreserved {
            repo: "app".into(),
            path: "work/p1/c1/app".into(),
            reason: KeepReason::Dirty,
            detail: "1 uncommitted or untracked file: a.txt".into(),
            trigger: CleanupTrigger::Manual,
            facts: KeepFacts {
                files: vec!["a.txt".into()],
                count: 1,
                shared_not_link: vec![],
                ..Default::default()
            },
        },
        json!({"repo": "app", "path": "work/p1/c1/app", "reason": "dirty",
            "detail": "1 uncommitted or untracked file: a.txt", "trigger": "manual",
            "files": ["a.txt"], "count": 1}),
    );
}
