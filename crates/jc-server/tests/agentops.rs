//! 자동 승인·실행 프로필·일시정지/재개·에이전트 바꿔 넘기기·준비/실행 스크립트의 서버 쪽 계약.
//! 깃발이 꺼져 있으면 아무것도 바뀌지 않는 것도 본다.
//!
//! 실제 Claude Code 대신 작은 셸 스크립트를 띄운다: 받은 인자·환경 변수를 `args.log`·`env.log`에,
//! 받은 줄(브리프·지시)을 `prompts.log`에 쓰고, 턴마다 `agent-<n>.txt`를 쓴 뒤 결과 줄을 낸다.

use futures_util::{SinkExt, StreamExt};
use jc_core::taskmd::RepoRef;
use jc_core::workspace::Workspace;
use jc_core::NewCard;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

const IDS: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@example.com"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@example.com"),
];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(IDS)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn fake_claude() -> &'static str {
    static F: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let d = jc_core::short_temp_root("jcops");
        let claude = d.join("claude");
        write_exec(
            &claude,
            "#!/bin/sh\n\
             echo \"$@\" >> args.log\n\
             echo \"${JC_PROFILE_ENV:-none}\" >> env.log\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"model\":\"m\",\"mcp_servers\":[{\"name\":\"jadecode\",\"status\":\"connected\"}],\"tools\":[]}'\n\
             n=0\n\
             while IFS= read -r line; do\n\
               n=$((n+1))\n\
               printf '%s\\n' \"$line\" >> prompts.log\n\
               echo \"turn $n\" > \"agent-$n.txt\"\n\
               echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"num_turns\":1,\"session_id\":\"s\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}'\n\
             done\n",
        );
        claude.display().to_string()
    })
}

struct Setup {
    dir: PathBuf,
    socket: PathBuf,
    card: String,
    _t: tokio::task::JoinHandle<()>,
}

impl Setup {
    fn wt(&self) -> PathBuf {
        self.dir.join(&self.card).join("api")
    }
}

/// 프로젝트 p1(레포 api), 카드 하나(레포 api).
async fn setup() -> Setup {
    let claude = fake_claude();
    let dir = jc_core::short_temp_root("jco");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", Some("api")).unwrap();
    let src = dir.join("repository/api");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README.md"), "api\n").unwrap();
    std::fs::write(src.join(".gitignore"), "args.log\nenv.log\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "init"]);
    let card = ws
        .add_card(NewCard {
            project: "p1".into(),
            title: "probe".into(),
            path: vec!["implement".into(), "verify".into()],
            repos: vec![RepoRef {
                repo: "api".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let card = format!("work/p1/{}", card.file_name().unwrap().to_string_lossy());
    let socket = dir.join(".jadecode/s.sock");
    let (root, sock) = (dir.clone(), socket.clone());
    let cfg = ServerConfig {
        watch: true,
        debounce: Duration::from_millis(20),
        mcp_socket: socket.clone(),
        claude_bin: Some(claude.to_string()),
        ..Default::default()
    };
    let t = tokio::spawn(async move {
        let _ = serve(root, Bind::Unix(sock), cfg, |_| {}).await;
    });
    for _ in 0..300 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Setup {
        dir,
        socket,
        card,
        _t: t,
    }
}

async fn connect(socket: &Path) -> Ws {
    for _ in 0..300 {
        if let Ok(s) = tokio::net::UnixStream::connect(socket).await {
            if let Ok((ws, _)) = tokio_tungstenite::client_async("ws://localhost/", s).await {
                return ws;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("connect");
}

async fn call(ws: &mut Ws, id: u64, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(60), ws.next())
            .await
            .expect("timeout")
            .expect("closed")
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                return v;
            }
        }
    }
}

async fn flag(ws: &mut Ws, id: u64, name: &str, on: bool) {
    let r = call(ws, id, "features.set", json!({"id": name, "on": on})).await;
    assert_eq!(r["result"]["features"][name], on, "{r}");
}

fn refused(r: &Value, reason: &str) {
    assert_eq!(r["error"]["data"]["reason"], reason, "{r}");
}

async fn events(ws: &mut Ws, id: u64, topic: &str) -> Vec<Value> {
    let t = call(
        ws,
        id,
        "events.tail",
        json!({"topics": [topic], "limit": 300}),
    )
    .await;
    t["result"]["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn events_until(
    ws: &mut Ws,
    id: u64,
    topic: &str,
    want: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let mut ev = vec![];
    for i in 0..200 {
        ev = events(ws, id * 1000 + i, topic).await;
        if want(&ev) {
            return ev;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ev
}

fn kinds<'a>(ev: &'a [Value], kind: &str) -> Vec<&'a Value> {
    ev.iter().filter(|e| e["kind"] == kind).collect()
}

fn topic(card: &str) -> String {
    jc_core::topic::card_topic(card)
}

async fn start(ws: &mut Ws, id: u64, card: &str, more: Value) -> Value {
    let mut p = json!({"role": "worker", "project": "p1", "card": card, "bot": "worker"});
    if let Value::Object(m) = more {
        for (k, v) in m {
            p[k] = v;
        }
    }
    call(ws, id, "instance.start", p).await
}

async fn start_worker(ws: &mut Ws, id: u64, card: &str) -> String {
    let r = start(ws, id, card, json!({})).await;
    r["result"]["instance"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string()
}

/// 파일에 글이 생길 때까지 기다린다.
async fn file_until(p: &Path, want: impl Fn(&str) -> bool) -> String {
    let mut s = String::new();
    for _ in 0..200 {
        s = std::fs::read_to_string(p).unwrap_or_default();
        if want(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s
}

/// 따로 연결해 권한 요청을 보낸다(사람에게 가면 답이 올 때까지 기다리므로).
fn ask_permission(socket: PathBuf, inst: String, cmd: &str) -> tokio::task::JoinHandle<Value> {
    let cmd = cmd.to_string();
    tokio::spawn(async move {
        let mut ws = connect(&socket).await;
        call(
            &mut ws,
            1,
            "permission.request",
            json!({"instance": inst, "tool_name": "Bash", "input": {"command": cmd},
                   "tool_use_id": "tu"}),
        )
        .await
    })
}

/// 열린 권한 요청 `(seq, 본문)`이 나올 때까지 기다린다(이미 본 seq는 뺀다).
async fn pending_request(ws: &mut Ws, id: u64, card: &str, after: u64) -> (u64, Value) {
    let ev = events_until(ws, id, &topic(card), |e| {
        kinds(e, "permission.requested")
            .iter()
            .any(|x| x["seq"].as_u64().unwrap_or(0) > after)
    })
    .await;
    let e = kinds(&ev, "permission.requested")
        .into_iter()
        .rev()
        .find(|x| x["seq"].as_u64().unwrap_or(0) > after)
        .unwrap_or_else(|| panic!("no request: {ev:?}"))
        .clone();
    (e["seq"].as_u64().unwrap(), e["body"].clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn agentops_flags_off_nothing_changes() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    // 설정 파일이 있어도 깃발이 꺼져 있으면 쓰지 않는다.
    std::fs::create_dir_all(s.dir.join(".jadecode/scripts")).unwrap();
    std::fs::write(
        s.dir.join(".jadecode/scripts/p1.json"),
        r#"{"setup": "echo x > setup-ran.txt", "run": "sleep 30"}"#,
    )
    .unwrap();
    std::fs::write(
        s.dir.join(".jadecode/auto_approve.json"),
        r#"{"projects": {"p1": true}}"#,
    )
    .unwrap();
    let calls: Vec<(&str, Value)> = vec![
        ("card.ops", json!({"card": c})),
        ("autoapprove.get", json!({})),
        ("autoapprove.set", json!({"project": "p1", "on": true})),
        ("autoapprove.deny", json!({"deny": ["x"]})),
        ("profiles.list", json!({})),
        ("profiles.save", json!({"profile": {"name": "a"}})),
        ("profiles.remove", json!({"name": "a"})),
        ("card.pause", json!({"card": c})),
        ("card.resume", json!({"card": c})),
        ("card.switch_agent", json!({"card": c, "agent": "claude"})),
        ("scripts.get", json!({"project": "p1"})),
        ("scripts.save", json!({"project": "p1", "setup": "x"})),
        ("scripts.setup", json!({"card": c})),
        ("run.start", json!({"card": c})),
        ("run.stop", json!({"card": c})),
        ("run.log", json!({"card": c})),
    ];
    for (i, (m, p)) in calls.into_iter().enumerate() {
        let r = call(&mut ws, 10 + i as u64, m, p).await;
        refused(&r, "feature_off");
    }
    // 프로필로 띄우는 것도 거절한다.
    let r = start(&mut ws, 30, c, json!({"profile": "a"})).await;
    refused(&r, "feature_off");
    // 워커를 띄워도 준비 스크립트를 돌리지 않고, 프로필 인자·환경도 없다.
    let inst = start_worker(&mut ws, 31, c).await;
    let ev = events_until(&mut ws, 32, &topic(c), |e| {
        !kinds(e, "instance.turn_end").is_empty()
    })
    .await;
    let started = kinds(&ev, "instance.started")[0];
    assert!(started["body"].get("profile").is_none(), "{started}");
    assert!(started["body"].get("preparing").is_none(), "{started}");
    for k in ["card.setup_started", "card.setup_ran", "card.run_started"] {
        assert!(kinds(&ev, k).is_empty(), "{k}: {ev:?}");
    }
    assert!(!s.wt().join("setup-ran.txt").exists());
    assert_eq!(
        file_until(&s.wt().join("env.log"), |x| !x.is_empty()).await,
        "none\n"
    );
    // 자동 승인 파일이 있어도 사람에게 묻는다.
    let h = ask_permission(s.socket.clone(), inst, "cargo test");
    let (seq, body) = pending_request(&mut ws, 33, c, 0).await;
    assert_eq!(body["mode"], "ask_human", "{body}");
    let r = call(
        &mut ws,
        34,
        "permission.resolve",
        json!({"request_seq": seq, "allow": true}),
    )
    .await;
    assert_eq!(r["result"]["allow"], true, "{r}");
    let answer = h.await.unwrap();
    assert_eq!(answer["result"]["behavior"], "allow", "{answer}");
    let ev = events(&mut ws, 35, &topic(c)).await;
    let res = kinds(&ev, "permission.resolved");
    assert_eq!(res[0]["body"]["source"], "human", "{res:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_approve_project_card_and_deny_list() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "auto_approve", true).await;
    let g = call(&mut ws, 2, "autoapprove.get", json!({})).await;
    assert!(g["result"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d == "rm -rf"));
    assert_eq!(g["result"]["custom"], false);
    let inst = start_worker(&mut ws, 3, c).await;
    // 꺼져 있으면(프로젝트 값 없음) 사람에게 묻는다.
    let h = ask_permission(s.socket.clone(), inst.clone(), "cargo test");
    let (seq, body) = pending_request(&mut ws, 4, c, 0).await;
    assert_eq!(body["mode"], "ask_human");
    call(
        &mut ws,
        5,
        "permission.resolve",
        json!({"request_seq": seq, "allow": false}),
    )
    .await;
    h.await.unwrap();
    // 프로젝트를 켜면 묻지 않고 허용하고, 기록이 남는다.
    let r = call(
        &mut ws,
        6,
        "autoapprove.set",
        json!({"project": "p1", "on": true}),
    )
    .await;
    assert_eq!(r["result"]["projects"]["p1"], true, "{r}");
    let a = ask_permission(s.socket.clone(), inst.clone(), "cargo test")
        .await
        .unwrap();
    assert_eq!(a["result"]["behavior"], "allow", "{a}");
    let ev = events(&mut ws, 7, &topic(c)).await;
    let req = kinds(&ev, "permission.requested");
    let last = req.last().unwrap();
    assert_eq!(last["body"]["mode"], "auto_approve", "{last}");
    let res = kinds(&ev, "permission.resolved");
    let lr = res.last().unwrap();
    assert_eq!(lr["body"]["source"], "auto_approve");
    assert_eq!(lr["body"]["request_seq"], last["seq"]);
    assert_eq!(lr["actor"], "system:auto_approve");
    let ops = call(&mut ws, 8, "card.ops", json!({"card": c})).await;
    assert_eq!(ops["result"]["auto_approve"]["on"], true, "{ops}");
    assert!(ops["result"].get("run").is_none(), "{ops}");
    // 막을 목록에 걸리면 사람에게 묻는다.
    let before = last["seq"].as_u64().unwrap();
    let h = ask_permission(s.socket.clone(), inst.clone(), "rm  -rf target");
    let (seq, body) = pending_request(&mut ws, 9, c, before).await;
    assert_eq!(body["mode"], "ask_human", "{body}");
    assert_eq!(body["deny_match"], "rm -rf");
    call(
        &mut ws,
        10,
        "permission.resolve",
        json!({"request_seq": seq, "allow": false}),
    )
    .await;
    let a = h.await.unwrap();
    assert_eq!(a["result"]["behavior"], "deny");
    // 카드에서 끄면 프로젝트 값을 이긴다.
    let r = call(
        &mut ws,
        11,
        "autoapprove.set",
        json!({"card": c, "on": false}),
    )
    .await;
    assert_eq!(r["result"]["cards"][c], false, "{r}");
    let ops = call(&mut ws, 12, "card.ops", json!({"card": c})).await;
    assert_eq!(ops["result"]["auto_approve"]["on"], false);
    assert_eq!(ops["result"]["auto_approve"]["project"], true);
    let h = ask_permission(s.socket.clone(), inst.clone(), "cargo test");
    let (seq, body) = pending_request(&mut ws, 13, c, seq).await;
    assert_eq!(body["mode"], "ask_human");
    call(
        &mut ws,
        14,
        "permission.resolve",
        json!({"request_seq": seq, "allow": true}),
    )
    .await;
    h.await.unwrap();
    // 카드 값을 비우면 다시 프로젝트를 따른다. 막을 목록을 바꾸면 그것을 쓴다.
    call(
        &mut ws,
        15,
        "autoapprove.set",
        json!({"card": c, "on": null}),
    )
    .await;
    let r = call(
        &mut ws,
        16,
        "autoapprove.deny",
        json!({"deny": ["cargo publish"]}),
    )
    .await;
    assert_eq!(r["result"]["custom"], true);
    let a = ask_permission(s.socket.clone(), inst.clone(), "rm -rf target")
        .await
        .unwrap();
    assert_eq!(a["result"]["behavior"], "allow", "{a}");
    let ev = events(&mut ws, 30, &topic(c)).await;
    let seq = kinds(&ev, "permission.requested").last().unwrap()["seq"]
        .as_u64()
        .unwrap();
    let h = ask_permission(s.socket.clone(), inst.clone(), "cargo publish");
    let (seq, body) = pending_request(&mut ws, 17, c, seq).await;
    assert_eq!(body["deny_match"], "cargo publish", "{body}");
    call(
        &mut ws,
        18,
        "permission.resolve",
        json!({"request_seq": seq, "allow": false}),
    )
    .await;
    h.await.unwrap();
    let r = call(&mut ws, 19, "autoapprove.deny", json!({"deny": null})).await;
    assert_eq!(r["result"]["custom"], false);
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(s.dir.join(".jadecode/auto_approve.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["projects"]["p1"], true);
    assert!(saved.get("deny").is_none(), "{saved}");
    let ev = events(&mut ws, 20, "project/p1").await;
    assert!(!kinds(&ev, "autoapprove.changed").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn launch_profiles_start_with_agent_model_args_env() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "launch_profiles", true).await;
    let r = call(
        &mut ws,
        2,
        "profiles.save",
        json!({"profile": {"name": "빠른 시험", "agent": "claude", "model": "m-fast",
                           "args": ["--verbose-x", "--flag-y"], "env": {"JC_PROFILE_ENV": "hello"}}}),
    )
    .await;
    assert_eq!(r["result"]["saved"], "빠른 시험", "{r}");
    // 목록은 환경 변수 값을 주지 않는다.
    let l = call(&mut ws, 3, "profiles.list", json!({})).await;
    let p = &l["result"]["profiles"][0];
    assert_eq!(p["env_keys"], json!(["JC_PROFILE_ENV"]), "{l}");
    assert!(p.get("env").is_none() && !l.to_string().contains("hello"));
    // 잘못된 값은 거절한다.
    for (i, bad) in [
        json!({"name": ""}),
        json!({"name": "x", "agent": "nope"}),
        json!({"name": "x", "bot": "nobody"}),
        json!({"name": "x", "env": {"bad-key": "1"}}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            &mut ws,
            10 + i as u64,
            "profiles.save",
            json!({"profile": bad}),
        )
        .await;
        assert!(r.get("error").is_some(), "{r}");
    }
    // 빈 값은 원래 값을 그대로 둔다.
    call(
        &mut ws,
        20,
        "profiles.save",
        json!({"profile": {"name": "빠른 시험", "agent": "claude", "model": "m-fast",
                           "args": ["--verbose-x", "--flag-y"], "env": {"JC_PROFILE_ENV": ""}}}),
    )
    .await;
    let file = std::fs::read_to_string(s.dir.join(".jadecode/launch_profiles.json")).unwrap();
    assert!(file.contains("hello"), "{file}");
    // 프로필로 띄운다.
    let r = start(&mut ws, 21, c, json!({"bot": null, "profile": "빠른 시험"})).await;
    let info = &r["result"]["instance"];
    assert_eq!(info["model"], "m-fast", "{r}");
    assert_eq!(info["bot"], "worker");
    let ev = events_until(&mut ws, 22, &topic(c), |e| {
        !kinds(e, "instance.started").is_empty()
    })
    .await;
    assert_eq!(
        kinds(&ev, "instance.started")[0]["body"]["profile"],
        "빠른 시험"
    );
    let args = file_until(&s.wt().join("args.log"), |x| !x.is_empty()).await;
    assert!(args.contains("--verbose-x --flag-y"), "{args}");
    assert!(args.contains("m-fast"), "{args}");
    let env = file_until(&s.wt().join("env.log"), |x| !x.is_empty()).await;
    assert_eq!(env, "hello\n");
    // 없는 프로필은 거절한다. 지우면 목록에서 빠진다.
    let r = start(&mut ws, 23, c, json!({"profile": "없음"})).await;
    assert!(r.get("error").is_some(), "{r}");
    let r = call(&mut ws, 24, "profiles.remove", json!({"name": "빠른 시험"})).await;
    assert_eq!(r["result"]["profiles"], json!([]), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_commits_wip_and_resume_with_summary() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "pause_resume", true).await;
    // 떠 있는 봇이 없고 일시정지도 아니면 재개할 것이 없다.
    let r = call(&mut ws, 2, "card.resume", json!({"card": c})).await;
    refused(&r, "not_paused");
    let inst = start_worker(&mut ws, 3, c).await;
    events_until(&mut ws, 4, &topic(c), |e| {
        !kinds(e, "instance.turn_end").is_empty()
    })
    .await;
    call(
        &mut ws,
        5,
        "instance.send",
        json!({"instance": inst, "text": "로그인 화면을 고쳐 줘"}),
    )
    .await;
    events_until(&mut ws, 6, &topic(c), |e| {
        kinds(e, "instance.turn_end").len() >= 2
    })
    .await;
    let r = call(
        &mut ws,
        7,
        "card.pause",
        json!({"card": c, "note": "점심 먹고 이어서"}),
    )
    .await;
    let commits = r["result"]["commits"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(commits.len(), 1, "{r}");
    assert_eq!(commits[0]["repo"], "api");
    let subject = git(&s.wt(), &["log", "-1", "--format=%s"]);
    assert!(subject.starts_with("wip(jadecode): 일시정지"), "{subject}");
    assert_eq!(git(&s.wt(), &["status", "--porcelain"]), "");
    // 봇은 멈췄고 카드는 대기다.
    let l = call(&mut ws, 8, "instances.list", json!({})).await;
    assert!(!l.to_string().contains(&inst), "{l}");
    let ev = events(&mut ws, 9, &topic(c)).await;
    assert_eq!(
        kinds(&ev, "instance.stopped")[0]["body"]["reason"],
        "paused"
    );
    assert_eq!(kinds(&ev, "card.paused").len(), 1);
    assert!(kinds(&ev, "instance.exited").is_empty(), "{ev:?}");
    let ops = call(&mut ws, 10, "card.ops", json!({"card": c})).await;
    assert_eq!(ops["result"]["paused"]["note"], "점심 먹고 이어서", "{ops}");
    assert!(ops["result"]["live"].is_null());
    let r = call(&mut ws, 11, "card.pause", json!({"card": c})).await;
    refused(&r, "paused");
    // 재개: 같은 봇으로 띄우고 지난 대화 요약과 커밋을 브리프에 붙인다.
    let before = std::fs::read_to_string(s.wt().join("prompts.log")).unwrap();
    let r = call(&mut ws, 12, "card.resume", json!({"card": c})).await;
    let inst2 = r["result"]["instance"]["id"].as_str().unwrap().to_string();
    assert_ne!(inst2, inst);
    let log = file_until(&s.wt().join("prompts.log"), |x| x.len() > before.len()).await;
    let brief = &log[before.len()..];
    assert!(brief.contains("이어서 하기"), "{brief}");
    assert!(brief.contains("일시정지됐다가 다시 시작한다"), "{brief}");
    assert!(brief.contains("사람: 로그인 화면을 고쳐 줘"), "{brief}");
    assert!(brief.contains("점심 먹고 이어서"), "{brief}");
    let sha = commits[0]["sha"].as_str().unwrap();
    assert!(brief.contains(&sha[..10]), "{brief}");
    let ops = call(&mut ws, 13, "card.ops", json!({"card": c})).await;
    assert!(ops["result"]["paused"].is_null(), "{ops}");
    let ev = events(&mut ws, 14, &topic(c)).await;
    assert_eq!(kinds(&ev, "card.resumed").len(), 1);
    let last_status = kinds(&ev, "card.status_changed")
        .last()
        .map(|e| e["body"]["to"].clone());
    assert_eq!(last_status, Some(json!("working")));
    // 일시정지한 뒤 그냥 워커를 띄워도 이어서 한다.
    call(&mut ws, 15, "card.pause", json!({"card": c})).await;
    let before = std::fs::read_to_string(s.wt().join("prompts.log")).unwrap();
    start_worker(&mut ws, 16, c).await;
    let log = file_until(&s.wt().join("prompts.log"), |x| x.len() > before.len()).await;
    assert!(log[before.len()..].contains("이어서 하기"));
    let ops = call(&mut ws, 17, "card.ops", json!({"card": c})).await;
    assert!(ops["result"]["paused"].is_null(), "{ops}");
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_agent_hands_off_with_summary() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "agent_switch", true).await;
    let inst = start_worker(&mut ws, 2, c).await;
    events_until(&mut ws, 3, &topic(c), |e| {
        !kinds(e, "instance.turn_end").is_empty()
    })
    .await;
    call(
        &mut ws,
        4,
        "instance.send",
        json!({"instance": inst, "text": "결제 모듈부터 보자"}),
    )
    .await;
    events_until(&mut ws, 5, &topic(c), |e| {
        kinds(e, "instance.turn_end").len() >= 2
    })
    .await;
    // 무엇으로 바꿀지 없으면 거절, 프로필은 그 깃발이 꺼져 있으면 거절.
    let r = call(&mut ws, 6, "card.switch_agent", json!({"card": c})).await;
    assert!(r.get("error").is_some(), "{r}");
    let r = call(
        &mut ws,
        7,
        "card.switch_agent",
        json!({"card": c, "profile": "x"}),
    )
    .await;
    refused(&r, "feature_off");
    let r = call(
        &mut ws,
        8,
        "card.switch_agent",
        json!({"card": c, "agent": "nope"}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    let before = std::fs::read_to_string(s.wt().join("prompts.log")).unwrap();
    let r = call(
        &mut ws,
        9,
        "card.switch_agent",
        json!({"card": c, "agent": "claude", "model": "m2", "note": "테스트부터 고쳐"}),
    )
    .await;
    let to = r["result"]["instance"].clone();
    assert_eq!(to["model"], "m2", "{r}");
    assert_ne!(to["id"], json!(inst));
    let l = call(&mut ws, 10, "instances.list", json!({})).await;
    assert!(!l.to_string().contains(&inst), "{l}");
    let ev = events(&mut ws, 11, &topic(c)).await;
    let sw = kinds(&ev, "card.agent_switched");
    assert_eq!(sw.len(), 1);
    assert_eq!(sw[0]["body"]["from"]["instance"], json!(inst));
    assert_eq!(sw[0]["body"]["to"]["instance"], to["id"]);
    assert_eq!(
        kinds(&ev, "instance.stopped")[0]["body"]["reason"],
        "switched"
    );
    let log = file_until(&s.wt().join("prompts.log"), |x| x.len() > before.len()).await;
    let brief = &log[before.len()..];
    assert!(brief.contains("에이전트를 바꿔 넘겨받았다"), "{brief}");
    assert!(brief.contains("사람: 결제 모듈부터 보자"), "{brief}");
    assert!(brief.contains("테스트부터 고쳐"), "{brief}");
    let ops = call(&mut ws, 12, "card.ops", json!({"card": c})).await;
    assert_eq!(ops["result"]["live"]["instance"], to["id"], "{ops}");
    // 프로필로 바꾸기(두 깃발이 모두 켜져 있을 때).
    flag(&mut ws, 13, "launch_profiles", true).await;
    call(
        &mut ws,
        14,
        "profiles.save",
        json!({"profile": {"name": "다른 모델", "model": "m3"}}),
    )
    .await;
    let r = call(
        &mut ws,
        15,
        "card.switch_agent",
        json!({"card": c, "profile": "다른 모델"}),
    )
    .await;
    assert_eq!(r["result"]["instance"]["model"], "m3", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn run_scripts_setup_gate_and_run_button() {
    let s = setup().await;
    let mut ws = connect(&s.socket).await;
    let c = s.card.as_str();
    flag(&mut ws, 1, "run_scripts", true).await;
    let r = call(
        &mut ws,
        2,
        "scripts.save",
        json!({"project": "p1",
               "setup": "sleep 0.3; echo prepared > setup-ran.txt; echo \"setup in $JADECODE_CARD\"",
               "run": "echo \"listening on $PORT\"; exec sleep 30"}),
    )
    .await;
    assert!(r["result"]["setup"].as_str().unwrap().contains("prepared"));
    let g = call(&mut ws, 3, "scripts.get", json!({"project": "p1"})).await;
    assert!(g["result"]["run"].as_str().unwrap().contains("listening"));
    // 워크트리를 새로 만들면 준비 스크립트가 먼저 돌고, 끝난 뒤에 브리프가 간다.
    start_worker(&mut ws, 4, c).await;
    let ev = events_until(&mut ws, 5, &topic(c), |e| {
        !kinds(e, "instance.briefed").is_empty()
    })
    .await;
    let ran = kinds(&ev, "card.setup_ran");
    assert_eq!(ran.len(), 1, "{ev:?}");
    assert_eq!(ran[0]["body"]["ok"], true, "{ran:?}");
    assert!(ran[0]["body"]["tail"]
        .to_string()
        .contains(&format!("setup in {c}")));
    let briefed = kinds(&ev, "instance.briefed")[0]["seq"].as_u64().unwrap();
    assert!(ran[0]["seq"].as_u64().unwrap() < briefed);
    assert_eq!(kinds(&ev, "instance.started")[0]["body"]["preparing"], true);
    assert!(s.wt().join("setup-ran.txt").exists());
    let log = file_until(&s.wt().join("prompts.log"), |x| !x.is_empty()).await;
    assert!(log.contains("준비 스크립트"), "{log}");
    let ops = call(&mut ws, 6, "card.ops", json!({"card": c})).await;
    assert_eq!(ops["result"]["setup"]["ok"], true, "{ops}");
    assert_eq!(ops["result"]["scripts"]["run"], true);
    assert_eq!(ops["result"]["run"]["running"], false);
    // 실행: 포트를 주고 미리보기로 내놓는다.
    let r = call(&mut ws, 7, "run.start", json!({"card": c})).await;
    let port = r["result"]["run"]["port"]
        .as_u64()
        .unwrap_or_else(|| panic!("{r}"));
    assert_eq!(r["result"]["run"]["running"], true);
    let r2 = call(&mut ws, 8, "run.start", json!({"card": c})).await;
    refused(&r2, "running");
    let mut lines = Value::Null;
    for i in 0..100 {
        let l = call(&mut ws, 100 + i, "run.log", json!({"card": c})).await;
        if l["result"]["lines"]
            .to_string()
            .contains(&format!("listening on {port}"))
        {
            lines = l;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(lines["result"]["next"], 1, "{lines}");
    let l = call(&mut ws, 9, "run.log", json!({"card": c, "after": 1})).await;
    assert_eq!(l["result"]["lines"], json!([]));
    let pv = call(&mut ws, 10, "preview.list", json!({"card": c})).await;
    let name = pv["result"]["previews"][0]["name"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(name.starts_with("run-"), "{pv}");
    assert_eq!(pv["result"]["previews"][0]["target_port"], port);
    // 멈춤.
    let r = call(&mut ws, 11, "run.stop", json!({"card": c})).await;
    assert_eq!(r["result"]["run"]["running"], false, "{r}");
    let ev = events_until(&mut ws, 12, &topic(c), |e| {
        !kinds(e, "card.run_stopped").is_empty()
    })
    .await;
    assert_eq!(kinds(&ev, "card.run_stopped")[0]["body"]["by"], "stop");
    assert_eq!(kinds(&ev, "card.run_started").len(), 1);
    assert!(!kinds(&ev, "preview.removed").is_empty());
    let pv = call(&mut ws, 13, "preview.list", json!({"card": c})).await;
    assert_eq!(pv["result"]["previews"], json!([]), "{pv}");
    let r = call(&mut ws, 14, "run.stop", json!({"card": c})).await;
    refused(&r, "not_running");
    // 준비를 다시 돌린다: 실패도 기록한다.
    call(
        &mut ws,
        15,
        "scripts.save",
        json!({"project": "p1", "setup": "echo broken; exit 3"}),
    )
    .await;
    let r = call(&mut ws, 16, "scripts.setup", json!({"card": c})).await;
    assert_eq!(r["result"]["started"], true, "{r}");
    let ev = events_until(&mut ws, 17, &topic(c), |e| {
        kinds(e, "card.setup_ran").len() >= 2
    })
    .await;
    let last = *kinds(&ev, "card.setup_ran").last().unwrap();
    assert_eq!(last["body"]["ok"], false);
    assert_eq!(last["body"]["results"][0]["code"], 3);
    // 스크립트가 없으면 실행을 거절한다.
    call(
        &mut ws,
        18,
        "scripts.save",
        json!({"project": "p1", "run": ""}),
    )
    .await;
    let r = call(&mut ws, 19, "run.start", json!({"card": c})).await;
    refused(&r, "no_script");
}
