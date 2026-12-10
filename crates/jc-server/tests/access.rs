//! 연결 범위: TCP는 Act까지, 관리자 메서드는 거절, Origin·토큰 검사, 경로 가리기, 위조 막기.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// 워크스페이스를 만들고 TCP(+ 관리용 Unix 소켓)로 띄운다. 주소를 돌려준다.
async fn start(token: Option<&str>) -> (std::net::SocketAddr, std::path::PathBuf) {
    start_on("127.0.0.1", token).await
}

/// 워크스페이스를 만들고 주어진 주소에 TCP(+ 관리용 Unix 소켓)로 띄운다.
async fn start_on(host: &str, token: Option<&str>) -> (std::net::SocketAddr, std::path::PathBuf) {
    let dir = jc_core::short_temp_root("jca");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let cfg = ServerConfig {
        tcp_token: token.map(String::from),
        also_unix: Some(dir.join(".jadecode/s.sock")),
        ..Default::default()
    };
    let root = dir.clone();
    let host = host.to_string();
    tokio::spawn(async move {
        let mut tx = Some(tx);
        let _ = serve(root, Bind::Tcp(host, 0), cfg, move |b| {
            if let (Some(tx), jc_server::server::Bound::Tcp { addr, .. }) = (tx.take(), b) {
                let _ = tx.send(*addr);
            }
        })
        .await;
    });
    let addr = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    (addr, dir)
}

async fn connect(addr: std::net::SocketAddr, headers: &[(&str, &str)]) -> Result<Ws, String> {
    let mut req = format!("ws://{addr}/jadecode")
        .into_client_request()
        .unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            v.parse().unwrap(),
        );
    }
    tokio_tungstenite::connect_async(req)
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| e.to_string())
}

async fn call(ws: &mut Ws, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v.get("id").is_some() {
                return v;
            }
        }
    }
}

#[tokio::test]
async fn tcp_gets_act_not_admin() {
    let (addr, _dir) = start(None).await;
    let mut ws = connect(addr, &[]).await.unwrap();
    let info = call(&mut ws, "server.info", json!({})).await;
    assert_eq!(info["result"]["scope"], "act");
    // 워크스페이스 절대 경로는 가려진다.
    assert_eq!(info["result"]["workspace"], ".");
    let r = call(&mut ws, "projects.list", json!({})).await;
    assert!(r["result"].is_object(), "{r}");
    for (m, p) in [
        ("connectors.list", json!({})),
        ("connectors.save", json!({"name":"x","preset":"custom"})),
        (
            "events.append",
            json!({"topic":"project/p1","kind":"msg.human","body":{}}),
        ),
        ("project.add", json!({"name":"p2","repo_path":"/etc"})),
        ("card.append_event", json!({"card":"x","kind":"msg.note"})),
    ] {
        let r = call(&mut ws, m, p).await;
        assert_eq!(r["error"]["code"], 4003, "{m}: {r}");
    }
}

#[tokio::test]
async fn origin_is_refused() {
    let (addr, _dir) = start(None).await;
    let e = connect(addr, &[("origin", "http://evil.example")])
        .await
        .unwrap_err();
    assert!(e.contains("403"), "{e}");
}

#[tokio::test]
async fn token_is_checked() {
    let (addr, _dir) = start(Some("s3cret")).await;
    // 인증 없이는 짝짓기만 할 수 있다.
    let mut ws = connect(addr, &[]).await.unwrap();
    let r = call(&mut ws, "server.info", json!({})).await;
    assert_eq!(r["error"]["code"], 4003, "{r}");
    let h = call(&mut ws, "server.hello", json!({"protocol": 2})).await;
    assert_eq!(h["result"]["scope"], "pair", "{h}");
    let e = connect(addr, &[("authorization", "Bearer nope")])
        .await
        .unwrap_err();
    assert!(e.contains("401"), "{e}");
    let mut ws = connect(addr, &[("authorization", "Bearer s3cret")])
        .await
        .unwrap();
    let info = call(&mut ws, "server.info", json!({})).await;
    assert_eq!(info["result"]["scope"], "act");
}

#[tokio::test]
async fn non_loopback_without_token_only_pairs() {
    let (addr, _dir) = start_on("0.0.0.0", None).await;
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", addr.port()).parse().unwrap();
    let mut ws = connect(addr, &[]).await.unwrap();
    let h = call(&mut ws, "server.hello", json!({"protocol": 2})).await;
    assert_eq!(h["result"]["scope"], "pair");
    let r = call(&mut ws, "projects.list", json!({})).await;
    assert_eq!(r["error"]["code"], 4003, "{r}");
}

type UnixWs = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

async fn admin(dir: &std::path::Path) -> UnixWs {
    let s = tokio::net::UnixStream::connect(dir.join(".jadecode/s.sock"))
        .await
        .unwrap();
    tokio_tungstenite::client_async("ws://localhost/jadecode", s)
        .await
        .unwrap()
        .0
}

async fn ucall(ws: &mut UnixWs, method: &str, params: Value) -> Value {
    ws.send(Message::text(
        json!({"jsonrpc":"2.0","id":7,"method":method,"params":params}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["id"] == 7 {
                return v;
            }
        }
    }
}

#[tokio::test]
async fn pairing_issues_device_tokens_and_revoke_closes() {
    let (addr, dir) = start_on("0.0.0.0", None).await;
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", addr.port()).parse().unwrap();
    let mut adm = admin(&dir).await;
    let p = ucall(&mut adm, "pairing.create", json!({"label": "내 폰"})).await;
    let code = p["result"]["code"].as_str().unwrap().to_string();
    let uri = p["result"]["uri"].as_str().unwrap();
    assert!(
        uri.starts_with("jadecode://pair?") && uri.ends_with(&format!("#code={code}")),
        "{uri}"
    );
    assert!(uri.contains(&format!("port={}", addr.port())), "{uri}");

    // 원격에서는 만들 수 없다.
    let mut anon = connect(addr, &[]).await.unwrap();
    let r = call(&mut anon, "pairing.create", json!({})).await;
    assert_eq!(r["error"]["code"], 4003);
    // 사람이 친 모양(소문자·끊는 글자)도 받는다.
    let shown = p["result"]["display"].as_str().unwrap().to_lowercase();
    let x = call(
        &mut anon,
        "pairing.exchange",
        json!({"code": shown, "device": {"name": "Pixel", "platform": "android"}}),
    )
    .await;
    let token = x["result"]["token"].as_str().expect("token").to_string();
    let dev = x["result"]["device_id"].as_str().unwrap().to_string();
    assert_eq!(x["result"]["scopes"], json!(["read", "act"]));
    // 같은 코드는 한 번만.
    let again = call(&mut anon, "pairing.exchange", json!({"code": code})).await;
    assert_eq!(again["error"]["data"]["reason"], "bad_code", "{again}");

    // 토큰으로 붙으면 기기다. 남는 사건의 주체도 그 기기다.
    let bearer = format!("Bearer {token}");
    let mut phone = connect(addr, &[("authorization", &bearer)]).await.unwrap();
    let h = call(&mut phone, "server.hello", json!({"protocol": 2})).await;
    assert_eq!(h["result"]["scope"], "act");
    assert_eq!(h["result"]["device"]["id"], json!(dev));
    let c = call(
        &mut phone,
        "card.add",
        json!({"project": "p1", "title": "폰에서"}),
    )
    .await;
    assert!(c["result"].is_object(), "{c}");
    let t = ucall(
        &mut adm,
        "events.tail",
        json!({"kinds": ["card.created"], "limit": 5}),
    )
    .await;
    let last = t["result"]["events"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["actor"], format!("human:{dev}"), "{last}");

    let l = ucall(&mut adm, "devices.list", json!({})).await;
    assert_eq!(l["result"]["devices"][0]["name"], "Pixel");
    assert_eq!(
        l["result"]["devices"][0]["peer"]
            .as_str()
            .unwrap()
            .split(':')
            .next(),
        Some("127.0.0.1")
    );

    // 해지하면 살아 있던 연결이 4401로 닫히고, 다시 붙을 수 없다.
    let r = ucall(&mut adm, "devices.revoke", json!({"id": dev})).await;
    assert_eq!(r["result"]["revoked"], true, "{r}");
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), phone.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Close(f))) => break f,
            Some(Ok(_)) => continue,
            other => panic!("close frame expected: {other:?}"),
        }
    };
    assert_eq!(u16::from(closed.unwrap().code), 4401);
    let e = connect(addr, &[("authorization", &bearer)])
        .await
        .unwrap_err();
    assert!(e.contains("401"), "{e}");
}

#[tokio::test]
async fn bot_name_cannot_escape() {
    let (addr, _dir) = start(None).await;
    let mut ws = connect(addr, &[]).await.unwrap();
    let r = call(
        &mut ws,
        "instance.start",
        json!({"role":"orchestrator","project":"p1","bot":"../../tmp"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no such bot"));
}

#[tokio::test]
async fn admin_unix_cannot_forge_server_kinds() {
    let (_addr, dir) = start(None).await;
    let sock = dir.join(".jadecode/s.sock");
    let stream = tokio::net::UnixStream::connect(&sock).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async("ws://localhost/jadecode", stream)
        .await
        .unwrap();
    let send = |m: &str, p: Value| {
        Message::text(json!({"jsonrpc":"2.0","id":1,"method":m,"params":p}).to_string())
    };
    ws.send(send(
        "events.append",
        json!({"topic":"project/p1","kind":"permission.resolved","body":{}}),
    ))
    .await
    .unwrap();
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!()
    };
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["error"]["code"], -32602, "{v}");
    ws.send(send("server.info", json!({}))).await.unwrap();
    let Some(Ok(Message::Text(t))) = ws.next().await else {
        panic!()
    };
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["result"]["scope"], "admin");
    assert!(v["result"]["workspace"].as_str().unwrap().starts_with('/'));
}

#[tokio::test]
async fn card_diff_over_tcp() {
    let (addr, dir) = start(None).await;
    // 카드 하나(RPC로) + 그 폴더의 git 저장소에 바뀐 파일.
    let mut ws = connect(addr, &[]).await.unwrap();
    let r = call(
        &mut ws,
        "card.add",
        json!({"project": "p1", "title": "diff"}),
    )
    .await;
    let rel = r["result"]["path"].as_str().expect("card path").to_string();
    let repo = dir.join(&rel).join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();

    let r = call(&mut ws, "card.diff", json!({"card": rel})).await;
    let text = r["result"]["text"].as_str().unwrap_or_default();
    assert!(text.contains("-one") && text.contains("+two"), "{r}");
    let r = call(&mut ws, "card.diff", json!({"card": "nope/x"})).await;
    assert!(r["error"].is_object(), "{r}");
}

/// 관리자만 하는 것: 자동 승인 켜기, 커밋하지 않은 변경까지 워크트리 지우기, 이슈 목록에서 커넥터
/// 프로세스 띄우기. 휴대폰(Act) 연결은 거절되거나 건너뛴다.
#[tokio::test]
async fn act_cannot_auto_approve_force_clean_or_run_connectors() {
    let (addr, dir) = start(None).await;
    let mut adm = admin(&dir).await;
    for f in ["auto_approve", "worktree_cleanup", "issue_import"] {
        let r = ucall(&mut adm, "features.set", json!({"id": f, "on": true})).await;
        assert_eq!(r["result"]["features"][f], true, "{r}");
    }
    std::fs::write(
        dir.join(".jadecode/connectors.toml"),
        "[[connector]]\nname = \"issues\"\nproject = \"p1\"\npreset = \"custom\"\n\
         command = \"true\"\nenabled = true\ninterval_sec = 3600\n\
         [connector.fetch]\ntool = \"list_issues\"\n",
    )
    .unwrap();
    let mut ws = connect(addr, &[]).await.unwrap();
    let r = call(
        &mut ws,
        "autoapprove.set",
        json!({"project": "p1", "on": true}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4003, "{r}");
    let r = call(
        &mut ws,
        "worktrees.clean",
        json!({"paths": [], "force": true}),
    )
    .await;
    assert_eq!(r["error"]["data"]["reason"], "admin_only", "{r}");
    let r = call(&mut ws, "worktrees.clean", json!({"paths": []})).await;
    assert!(r.get("error").is_none(), "{r}");
    let r = call(&mut ws, "issues.list", json!({"project": "p1"})).await;
    let src = r["result"]["sources"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .find(|s| s["where"] == "issues")
        .cloned()
        .unwrap_or_else(|| panic!("{r}"));
    assert_eq!(src["ok"], false, "{r}");
    assert!(src["error"].as_str().unwrap().contains("서버 머신"), "{r}");
    // 관리자는 그대로 한다.
    let r = ucall(
        &mut adm,
        "autoapprove.set",
        json!({"project": "p1", "on": true}),
    )
    .await;
    assert_eq!(r["result"]["projects"]["p1"], true, "{r}");
    let r = ucall(
        &mut adm,
        "worktrees.clean",
        json!({"paths": [], "force": true}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
}
