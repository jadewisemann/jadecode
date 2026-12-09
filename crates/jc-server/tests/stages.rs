//! 단계 종료 조건(C1)과 사람만 하는 일(C2) 통합 테스트: 실제 유닉스 소켓 위의 JSON-RPC.

mod common;

use common::{Client, Opts, TestServer};
use jc_core::topic::card_topic;
use jc_server::Caller;
use serde_json::{json, Value};
use std::path::Path;

struct H {
    srv: TestServer,
    card: String,
    ws: Client,
}

/// 워크스페이스 하나, 프로젝트 p1, 카드 하나(`path`), 그리고 `stages.toml`.
async fn setup(path: &[&str], stages: Option<&str>) -> H {
    setup_as(path, stages, None).await
}

/// `peer`가 있으면 서버가 모든 연결을 그 분류로 본다(`ServerConfig::peer_override`).
async fn setup_as(path: &[&str], stages: Option<&str>, peer: Option<Caller>) -> H {
    let srv = TestServer::start(
        Opts::new(path)
            .stages(stages)
            .watch(false)
            .peer_override(peer),
    )
    .await;
    let ws = srv.client().await;
    H {
        card: srv.cards[0].rel.clone(),
        srv,
        ws,
    }
}

impl H {
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.ws.call(method, params).await
    }

    async fn advance(&mut self) -> Value {
        let c = self.card.clone();
        self.call("card.advance", json!({"card": c})).await
    }

    async fn events(&mut self, topic: &str, kind: &str) -> Vec<Value> {
        self.ws.tail(topic, kind).await
    }

    async fn card_events(&mut self, kind: &str) -> Vec<Value> {
        let t = card_topic(&self.card);
        self.events(&t, kind).await
    }

    async fn append_card(&mut self, kind: &str, body: Value) -> Value {
        let t = card_topic(&self.card);
        self.call(
            "events.append",
            json!({"topic": t, "kind": kind, "body": body}),
        )
        .await
    }
}

fn reason(v: &Value) -> &str {
    v["error"]["data"]["reason"].as_str().unwrap_or("")
}

#[tokio::test(flavor = "multi_thread")]
async fn command_condition_blocks_until_it_passes() {
    let mut h = setup(
        &["implement", "verify"],
        Some("[stage.implement]\nexit = [ { command = \"test -f done.txt && echo found\" } ]\n"),
    )
    .await;
    // 돌리기 전 상태: 명령은 "not run"
    let c = h.card.clone();
    let st = h.call("card.exit_status", json!({"card": c})).await;
    assert_eq!(st["result"]["stage"], "implement", "{st}");
    assert_eq!(st["result"]["conditions"][0]["kind"], "command");
    assert_eq!(st["result"]["conditions"][0]["ok"], Value::Null);
    assert_eq!(st["result"]["conditions"][0]["detail"], "not run");

    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("command `test -f done.txt"));
    assert_eq!(r["error"]["data"]["results"][0]["exit_code"], 1);
    let checked = h.card_events("card.exit_checked").await;
    assert_eq!(checked.len(), 1);
    assert_eq!(checked[0]["body"]["ok"], false);
    assert_eq!(checked[0]["body"]["stage"], "implement");
    // 거절된 뒤에도 단계는 그대로
    let g = h.call("card.get", json!({"card": c})).await;
    assert_eq!(g["result"]["stage"], "implement");
    // exit_status는 마지막 결과를 보여 준다(명령을 다시 돌리지 않는다)
    let st = h.call("card.exit_status", json!({"card": c})).await;
    assert_eq!(st["result"]["conditions"][0]["ok"], false, "{st}");
    assert_eq!(st["result"]["ok"], false);

    // 명령은 카드 폴더에서 돈다
    std::fs::write(h.srv.dir.join(&h.card).join("done.txt"), "x").unwrap();
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
    let checked = h.card_events("card.exit_checked").await;
    assert_eq!(checked.len(), 2);
    assert_eq!(checked[1]["body"]["ok"], true);
    assert!(checked[1]["body"]["results"][0]["output"]
        .as_str()
        .unwrap()
        .contains("found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn report_condition_counts_only_reports_since_stage_entry() {
    let mut h = setup(
        &["refine", "implement", "verify"],
        Some("[stage.implement]\nexit = [ { report = \"done\" } ]\n"),
    )
    .await;
    // refine에서 보고 → implement로(refine에는 조건이 없으니 exit_checked가 없다)
    h.append_card("msg.report_done", json!({"status":"done"}))
        .await;
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "implement", "{r}");
    assert!(h.card_events("card.exit_checked").await.is_empty());
    // 앞 단계의 보고는 세지 않는다
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    // progress 보고도 done이 아니다
    h.append_card("msg.report", json!({"status":"progress"}))
        .await;
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    h.append_card("msg.report_done", json!({"status":"done"}))
        .await;
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn review_condition_needs_report_from_that_bot() {
    let mut h = setup(
        &["implement", "verify"],
        Some("[project.p1.stage.implement]\nexit = [ { review = \"reviewer\" } ]\n"),
    )
    .await;
    let c = h.card.clone();
    // 이 연결은 사람이다(서버와 같은 프로세스). 사람 연결은 서버 등급 종류(`instance.started`)도
    // 넣을 수 있다(시험·복구 도구용). 에이전트 연결은 거절된다(`agent_cannot_forge_server_events`).
    let r = h
        .append_card(
            "instance.started",
            json!({"instance":"w-1","bot":"worker","role":"worker","card":c}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h
        .append_card(
            "instance.started",
            json!({"instance":"r-1","bot":"reviewer","role":"worker","card":c}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    // 워커의 done은 리뷰가 아니다
    h.append_card(
        "msg.report_done",
        json!({"status":"done","actor":{"role":"worker","instance":"w-1","card":c}}),
    )
    .await;
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("review by reviewer"));
    h.append_card(
        "msg.report_done",
        json!({"status":"done","actor":{"role":"worker","instance":"r-1","card":c}}),
    )
    .await;
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

/// 리뷰 관문은 이 카드에서, 지금 단계에 들어온 뒤 띄운 리뷰 봇의 보고만 센다.
/// 다른 카드의 리뷰 봇이나 앞 단계에서 띄운 리뷰 봇의 id를 단 보고로는 넘지 못한다.
#[tokio::test(flavor = "multi_thread")]
async fn review_counts_only_reviewers_started_on_this_card_in_this_stage() {
    let srv = TestServer::start(
        Opts::new(&["refine", "implement", "verify"])
            .cards(2)
            .stages(Some(
                "[project.p1.stage.implement]\nexit = [ { review = \"reviewer\" } ]\n",
            ))
            .watch(false),
    )
    .await;
    let other = srv.cards[1].rel.clone();
    let ws = srv.client().await;
    let mut h = H {
        card: srv.cards[0].rel.clone(),
        srv,
        ws,
    };
    let c = h.card.clone();
    let started = |id: &str, card: &str| json!({"instance": id, "bot": "reviewer", "role": "worker", "card": card});
    let done = |id: &str| json!({"status":"done","summary":"끝","actor":{"role":"worker","instance":id,"card":c}});
    // 다른 카드에서 띄운 리뷰 봇(사람 연결이라 서버 등급 종류를 넣을 수 있다)
    let r = h
        .call(
            "events.append",
            json!({"topic": card_topic(&other), "kind": "instance.started",
                   "body": started("r-other", &other)}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    // 이 카드에서 앞 단계(refine)에 띄운 리뷰 봇
    let r = h
        .append_card("instance.started", started("r-early", &c))
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "implement", "{r}");

    for id in ["r-other", "r-early"] {
        let r = h.append_card("msg.report_done", done(id)).await;
        assert!(r["result"]["seq"].is_u64(), "{r}");
        let r = h.advance().await;
        assert_eq!(reason(&r), "exit_unmet", "{id}: {r}");
    }
    // 이 단계에 들어온 뒤 이 카드에서 띄운 리뷰 봇의 보고는 센다
    let r = h.append_card("instance.started", started("r-1", &c)).await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.append_card("msg.report_done", done("r-1")).await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

/// 같은 id를 다시 띄워도 리뷰 관문은 보고 바로 앞의 마지막 `instance.started`로 봇을 정한다.
/// 리뷰 봇이 아닌 인스턴스가 보고한 뒤 같은 id로 리뷰 봇을 띄우거나,
/// 리뷰 봇이 끝난 뒤 같은 id로 다른 봇을 띄워 보고해도 넘지 못한다.
#[tokio::test(flavor = "multi_thread")]
async fn review_uses_the_start_in_effect_when_the_report_was_written() {
    let mut h = setup(
        &["implement", "verify"],
        Some("[project.p1.stage.implement]\nexit = [ { review = \"reviewer\" } ]\n"),
    )
    .await;
    let c = h.card.clone();
    let started =
        |id: &str, bot: &str| json!({"instance": id, "bot": bot, "role": "worker", "card": c});
    let done = |id: &str| json!({"status":"done","summary":"끝","actor":{"role":"worker","instance":id,"card":c}});

    // 워커가 띄운 도우미 x가 보고하고, 그 뒤 같은 id로 리뷰 봇을 띄운다
    for (kind, body) in [
        ("instance.started", started("x", "worker")),
        ("msg.report_done", done("x")),
        ("instance.started", started("x", "reviewer")),
    ] {
        let r = h.append_card(kind, body).await;
        assert!(r["result"]["seq"].is_u64(), "{r}");
    }
    let r = h.advance().await;
    assert_eq!(
        reason(&r),
        "exit_unmet",
        "report before reviewer start: {r}"
    );

    // 리뷰 봇 y가 끝난 뒤 같은 id로 다른 봇을 띄워 보고한다
    for (kind, body) in [
        ("instance.started", started("y", "reviewer")),
        ("instance.started", started("y", "worker")),
        ("msg.report_done", done("y")),
    ] {
        let r = h.append_card(kind, body).await;
        assert!(r["result"]["seq"].is_u64(), "{r}");
    }
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "report after id reuse: {r}");

    // 다시 띄운 것이 리뷰 봇이고 그 뒤에 보고했으면 센다
    for (kind, body) in [
        ("instance.started", started("z", "worker")),
        ("instance.started", started("z", "reviewer")),
        ("msg.report_done", done("z")),
    ] {
        let r = h.append_card(kind, body).await;
        assert!(r["result"]["seq"].is_u64(), "{r}");
    }
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn human_condition_needs_card_approve() {
    let mut h = setup(
        &["verify", "pr"],
        Some("[stage.verify]\nexit = [ { human = true } ]\n"),
    )
    .await;
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("human approval"));
    // 승인 이벤트는 events.append·card.append_event로 흉내 낼 수 없다
    let f = h
        .append_card("card.approved", json!({"stage":"verify"}))
        .await;
    assert_eq!(reason(&f), "reserved", "{f}");
    let c = h.card.clone();
    let f = h
        .call(
            "card.append_event",
            json!({"card": c, "kind": "card.approved", "body": {"stage":"verify"}}),
        )
        .await;
    assert_eq!(reason(&f), "reserved", "{f}");
    let f = h
        .call(
            "events.append",
            json!({"topic":"global","kind":"security.refused","body":{}}),
        )
        .await;
    assert_eq!(reason(&f), "reserved", "{f}");
    // 이 연결은 서버와 같은 프로세스(앱에 묻힌 서버와 같다) → 사람
    let a = h
        .call("card.approve", json!({"card": c, "note": "좋다"}))
        .await;
    assert_eq!(a["result"]["stage"], "verify", "{a}");
    let approved = h.card_events("card.approved").await;
    assert_eq!(approved[0]["body"]["stage"], "verify");
    assert_eq!(approved[0]["body"]["note"], "좋다");
    let st = h.call("card.exit_status", json!({"card": c})).await;
    assert_eq!(st["result"]["ok"], true, "{st}");
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "pr", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_of_an_earlier_visit_does_not_count() {
    let mut h = setup(
        &["implement", "verify"],
        Some("[stage.implement]\nexit = [ { human = true } ]\n"),
    )
    .await;
    let c = h.card.clone();
    h.call("card.approve", json!({"card": c})).await;
    assert_eq!(h.advance().await["result"]["stage"], "verify");
    // 뒤로 옮기는 것은 막지 않는다. 다시 들어오면 예전 승인은 지나간 것이다.
    let b = h
        .call("card.advance", json!({"card": c, "to": "implement"}))
        .await;
    assert_eq!(b["result"]["stage"], "implement", "{b}");
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cannot_jump_over_a_gated_stage() {
    let mut h = setup(
        &["implement", "verify", "pr"],
        Some("[stage.verify]\nexit = [ { human = true } ]\n"),
    )
    .await;
    let c = h.card.clone();
    let r = h.call("card.advance", json!({"card": c, "to": "pr"})).await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("one stage at a time"));
    // 한 칸씩은 된다(implement에는 조건이 없다)
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn project_override_and_bad_config() {
    let mut h = setup(
        &["implement", "verify"],
        Some(
            "[stage.implement]\nexit = [ { human = true } ]\n\
             [project.p1.stage.implement]\nexit = []\n",
        ),
    )
    .await;
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
    // 조건이 없던 단계면 exit_checked를 남기지 않는다(예전과 같다)
    assert!(h.card_events("card.exit_checked").await.is_empty());
    // 고장 난 설정은 관문을 여는 대신 이동을 막는다
    std::fs::write(h.srv.dir.join("policy/stages.toml"), "[stage.verify\n").unwrap();
    let c = h.card.clone();
    let r = h
        .call("card.advance", json!({"card": c, "to": "implement"}))
        .await;
    assert_eq!(
        r["result"]["stage"], "implement",
        "뒤로는 설정과 상관없다: {r}"
    );
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_config", "{r}");
    let st = h.call("card.exit_status", json!({"card": c})).await;
    assert!(st["result"]["error"].is_string(), "{st}");
}

// ---------- 사람만 하는 일(C2): 서버의 자식 프로세스는 에이전트다 ----------

/// 자식으로 다시 띄운 이 시험 바이너리가 연결해서 부르는 쪽. 환경변수가 없으면 아무것도 안 한다.
#[test]
fn child_client_helper() {
    let (Ok(sock), Ok(method), Ok(params)) = (
        std::env::var("JC_CHILD_SOCKET"),
        std::env::var("JC_CHILD_METHOD"),
        std::env::var("JC_CHILD_PARAMS"),
    ) else {
        return;
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let v = rt.block_on(async move {
        let mut ws = Client::connect(Path::new(&sock)).await;
        let p: Value = serde_json::from_str(&params).unwrap();
        ws.call(&method, p).await
    });
    println!("CHILD:{v}");
}

/// 이 시험 프로세스(= 서버 프로세스)의 자식으로 RPC 하나를 부른다.
fn call_as_child(socket: &Path, method: &str, params: Value) -> Value {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_client_helper",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("JC_CHILD_SOCKET", socket)
        .env("JC_CHILD_METHOD", method)
        .env("JC_CHILD_PARAMS", params.to_string())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find_map(|l| l.split_once("CHILD:").map(|x| x.1))
        .unwrap_or_else(|| panic!("no child output: {text}"));
    serde_json::from_str(line).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_child_cannot_call_human_only_methods() {
    let mut h = setup(
        &["verify", "pr"],
        Some("[stage.verify]\nexit = [ { human = true } ]\n"),
    )
    .await;
    let sock = h.srv.socket.clone();
    let c = h.card.clone();
    for (method, params) in [
        ("card.approve", json!({"card": c})),
        (
            "permission.resolve",
            json!({"request_seq": 1, "allow": true}),
        ),
        ("intake.reply", json!({"id": "x", "text": "x"})),
        ("connectors.save", json!({"name": "x"})),
        ("connectors.remove", json!({"name": "x"})),
    ] {
        let s = sock.clone();
        let v = tokio::task::spawn_blocking(move || call_as_child(&s, method, params))
            .await
            .unwrap();
        assert_eq!(reason(&v), "human_only", "{method}: {v}");
    }
    // 사람만 하는 일이 아니면 자식도 부를 수 있다
    let s = sock.clone();
    let c2 = c.clone();
    let v = tokio::task::spawn_blocking(move || {
        call_as_child(&s, "card.exit_status", json!({"card": c2}))
    })
    .await
    .unwrap();
    assert_eq!(v["result"]["stage"], "verify", "{v}");
    // 거절은 global 주제에 남는다
    let refused = h.events("global", "security.refused").await;
    let methods: Vec<&str> = refused
        .iter()
        .map(|e| e["body"]["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "card.approve",
            "permission.resolve",
            "intake.reply",
            "connectors.save",
            "connectors.remove"
        ]
    );
    assert!(refused[0]["body"]["pid"].as_u64().unwrap() > 0);
    assert!(h.card_events("card.approved").await.is_empty());
    // 같은 프로세스의 연결(사람)은 된다
    let a = h.call("card.approve", json!({"card": c})).await;
    assert_eq!(a["result"]["stage"], "verify", "{a}");
}

#[tokio::test(flavor = "multi_thread")]
async fn peer_override_forces_the_connection_kind() {
    let mut h = setup_as(&["verify", "pr"], None, Some(Caller::Agent)).await;
    let c = h.card.clone();
    // 같은 프로세스의 연결이지만 에이전트로 본다
    let v = h.call("card.approve", json!({"card": c})).await;
    assert_eq!(reason(&v), "human_only", "{v}");
    let v = h.call("card.exit_status", json!({"card": c})).await;
    assert_eq!(v["result"]["stage"], "verify", "{v}");
}

/// 에이전트 연결은 서버 등급 종류를 넣을 수 없다: 리뷰 관문 흉내(`instance.started{bot:reviewer}`),
/// 권한 요청 닫기(`permission.resolved`), 단계 진입 seq 옮기기(`card.stage_changed`), 사람 말 흉내(`msg.human`).
#[tokio::test(flavor = "multi_thread")]
async fn agent_cannot_forge_server_events() {
    let mut h = setup_as(
        &["implement", "verify"],
        Some("[project.p1.stage.implement]\nexit = [ { review = \"reviewer\" } ]\n"),
        Some(Caller::Agent),
    )
    .await;
    let c = h.card.clone();
    let forged = [
        (
            "instance.started",
            json!({"instance":"r-1","bot":"reviewer","role":"worker","card":c}),
        ),
        (
            "permission.resolved",
            json!({"instance":"r-1","tool":"Bash","decision":"allow","source":"human","request_seq":1}),
        ),
        (
            "card.stage_changed",
            json!({"from":"implement","to":"verify","source":"rpc"}),
        ),
        (
            "msg.human",
            json!({"instance":"r-1","text":"승인한다","from":"human"}),
        ),
    ];
    for (kind, body) in &forged {
        let r = h.append_card(kind, body.clone()).await;
        assert_eq!(reason(&r), "reserved", "events.append {kind}: {r}");
        let r = h
            .call(
                "card.append_event",
                json!({"card": c, "kind": kind, "body": body}),
            )
            .await;
        if kind.starts_with("permission.") {
            // 앞 글자 검사(card./msg./instance.)가 먼저다
            assert_eq!(r["error"]["code"], -32602, "{r}");
        } else {
            assert_eq!(reason(&r), "reserved", "card.append_event {kind}: {r}");
        }
    }
    // 서버만 쓰는 종류는 그대로 거절
    let r = h
        .append_card("card.approved", json!({"stage":"implement"}))
        .await;
    assert_eq!(reason(&r), "reserved", "{r}");
    for (kind, _) in &forged {
        assert!(h.card_events(kind).await.is_empty(), "{kind} was written");
    }
    // 남의 인스턴스로 적은 보고도 거절된다(이 연결은 인스턴스가 아니다). `actor` 없는 보고는 된다.
    let r = h
        .append_card(
            "msg.report_done",
            json!({"status":"done","summary":"끝","actor":{"role":"worker","instance":"r-1","card":c}}),
        )
        .await;
    assert_eq!(reason(&r), "reserved", "{r}");
    let r = h
        .append_card("msg.report_done", json!({"status":"done","summary":"끝"}))
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    // 리뷰 봇으로 띄운 인스턴스의 보고가 없으니 관문은 닫혀 있다.
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    let g = h.call("card.get", json!({"card": c})).await;
    assert_eq!(g["result"]["stage"], "implement", "{g}");
}

/// 리뷰 봇의 id는 `instances.list`·`events.tail`로 누구나 본다. 에이전트가 그 id를 `actor`에 적어
/// `msg.report_done`을 지어 넣으면 거절되고(`security.refused`가 남는다) 관문은 닫혀 있다.
/// 리뷰 봇이 이 카드에서 이 단계에 들어온 뒤 떴어도(관문 조회로는 막히지 않는 경우) 마찬가지다.
#[tokio::test(flavor = "multi_thread")]
async fn agent_cannot_report_as_a_real_reviewer() {
    let srv = TestServer::start(
        Opts::new(&["implement", "verify"])
            .cards(2)
            .stages(Some(
                "[project.p1.stage.implement]\nexit = [ { review = \"reviewer\" } ]\n",
            ))
            .watch(false),
    )
    .await;
    let other = srv.cards[1].rel.clone();
    let ws = srv.client().await;
    let mut h = H {
        card: srv.cards[0].rel.clone(),
        srv,
        ws,
    };
    let c = h.card.clone();
    // 서버가 남기는 것과 같은 instance.started(이 연결은 사람이라 넣을 수 있다):
    // 이 카드의 리뷰 봇 r-1, 다른 카드의 리뷰 봇 r-other.
    for (id, card) in [("r-1", c.as_str()), ("r-other", other.as_str())] {
        let r = h
            .call(
                "events.append",
                json!({"topic": card_topic(card), "kind": "instance.started",
                       "body": {"instance": id, "bot": "reviewer", "role": "worker", "card": card}}),
            )
            .await;
        assert!(r["result"]["seq"].is_u64(), "{r}");
    }
    let sock = h.srv.socket.clone();
    let topic = card_topic(&c);
    let mut expected = Vec::new();
    for id in ["r-1", "r-other"] {
        let body = json!({"status":"done","summary":"리뷰 끝",
                          "actor":{"role":"worker","instance":id,"card":c}});
        for (method, params) in [
            (
                "events.append",
                json!({"topic": topic, "kind": "msg.report_done", "body": body}),
            ),
            (
                "card.append_event",
                json!({"card": c, "kind": "msg.report_done", "body": body}),
            ),
        ] {
            let s = sock.clone();
            let v = tokio::task::spawn_blocking(move || call_as_child(&s, method, params))
                .await
                .unwrap();
            assert_eq!(reason(&v), "reserved", "{method} as {id}: {v}");
            expected.push(method);
        }
    }
    assert!(h.card_events("msg.report_done").await.is_empty());
    let refused = h.events("global", "security.refused").await;
    let methods: Vec<&str> = refused
        .iter()
        .map(|e| e["body"]["method"].as_str().unwrap())
        .collect();
    assert_eq!(methods, expected);
    assert!(refused.iter().all(|e| e["body"]["reason"] == "reserved"));
    let r = h.advance().await;
    assert_eq!(reason(&r), "exit_unmet", "{r}");
    // 사람 연결은 그대로 넣을 수 있다(손으로 고치는 길)
    let r = h
        .append_card(
            "msg.report_done",
            json!({"status":"done","summary":"끝","actor":{"role":"worker","instance":"r-1","card":c}}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.advance().await;
    assert_eq!(r["result"]["stage"], "verify", "{r}");
}

/// 자동 보고(`auto: true`)는 서버가 턴마다 남긴다. 에이전트가 흉내 낼 수 없다.
#[tokio::test(flavor = "multi_thread")]
async fn agent_cannot_append_automatic_reports() {
    let mut h = setup_as(&["implement"], None, Some(Caller::Agent)).await;
    let c = h.card.clone();
    let actor = json!({"role":"worker","instance":"w-1","card":c});
    let r = h
        .append_card(
            "msg.report",
            json!({"status":"progress","summary":"x","auto":true,"actor":actor}),
        )
        .await;
    assert_eq!(reason(&r), "reserved", "{r}");
    let r = h
        .call(
            "card.append_event",
            json!({"card": c, "kind": "msg.report",
                   "body": {"status":"progress","summary":"x","auto":true,"actor":actor}}),
        )
        .await;
    assert_eq!(reason(&r), "reserved", "{r}");
    // 보통 보고와 자유 메모는 된다(`actor`는 서버가 연결로 정하므로 날것으로는 적지 않는다)
    let r = h
        .append_card("msg.report", json!({"status":"progress","summary":"x"}))
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.append_card("card.note", json!({"t":"x"})).await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let reports = h.card_events("msg.report").await;
    assert_eq!(reports.len(), 1);
    assert!(reports[0]["body"]["auto"].is_null());
}

/// 사람 연결은 서버 등급 종류를 넣을 수 있다(서버만 쓰는 종류는 사람도 안 된다).
#[tokio::test(flavor = "multi_thread")]
async fn human_may_append_server_tier_kinds() {
    let mut h = setup_as(&["implement"], None, Some(Caller::Human)).await;
    let c = h.card.clone();
    let r = h
        .append_card(
            "instance.started",
            json!({"instance":"r-1","bot":"reviewer","role":"worker","card":c}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h
        .append_card(
            "msg.report",
            json!({"status":"progress","summary":"x","auto":true}),
        )
        .await;
    assert!(r["result"]["seq"].is_u64(), "{r}");
    let r = h.append_card("card.exit_checked", json!({})).await;
    assert_eq!(reason(&r), "reserved", "{r}");
}
