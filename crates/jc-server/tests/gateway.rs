//! 원격 접속 게이트웨이(C4): 휴대폰이 보는 HTTP 쪽 계약.
//! 사용자 설정 폴더는 늘 임시 폴더다(실제 사용자 설정은 건드리지 않는다).

mod common;

use common::Client;
use jc_core::testkit::TempRoot;
use jc_server::gateway::{self, store, Config, Launch, Options, Paths};
use jc_server::ServerConfig;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 시험용 게이트웨이 하나.
struct Gw {
    addr: SocketAddr,
    paths: Paths,
    roots: PathBuf,
    tmp: TempRoot,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Gw {
    async fn start() -> Self {
        let tmp = TempRoot::new("jcg");
        let paths = Paths::at(tmp.path().join("cfg"));
        let roots = tmp.path().join("roots");
        std::fs::create_dir_all(&roots).unwrap();
        Config {
            enabled: true,
            roots: vec![roots.display().to_string()],
            ..Default::default()
        }
        .save(&paths)
        .unwrap();
        let claude = fake_claude(tmp.path());
        let server = ServerConfig {
            watch: false,
            debounce: Duration::from_millis(20),
            claude_bin: Some(claude),
            ..Default::default()
        };
        let opts = Options {
            paths: paths.clone(),
            launch: Launch::InProcess(server),
            discover_services: false,
            addr: Some("127.0.0.1:0".into()),
        };
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            gateway::serve(
                opts,
                move |a| {
                    let _ = ready_tx.send(a);
                },
                async {
                    let _ = stop_rx.await;
                },
            )
            .await
            .unwrap();
        });
        let addr = ready_rx.await.unwrap();
        Self {
            addr,
            paths,
            roots,
            tmp,
            stop: Some(stop_tx),
            task: Some(task),
        }
    }

    fn phone(&self) -> Phone {
        Phone {
            addr: self.addr,
            jar: BTreeMap::new(),
            csrf: String::new(),
        }
    }

    /// 휴대폰 하나를 연결해 세션까지 연다.
    async fn paired(&self) -> Phone {
        let (code, _) = store::new_pairing(&self.paths).unwrap();
        let mut p = self.phone();
        let (st, b) = p.pair(&code, "시험 폰").await;
        assert_eq!(st, 200, "{b}");
        p
    }

    async fn shutdown(mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(30), t).await;
        }
    }
}

/// 가짜 claude: init을 내고 받은 줄을 `claude.log`에 적고 턴마다 result를 낸다.
fn fake_claude(dir: &Path) -> String {
    let log = dir.join("claude.log");
    let script = dir.join("claude.sh");
    let body = format!(
        r#"#!/bin/sh
echo '{{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{{"name":"jadecode","status":"connected"}}],"tools":[]}}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1,"session_id":"s","usage":{{"input_tokens":1,"output_tokens":1}}}}'
done
"#,
        log = log.display()
    );
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

/// 브라우저 흉내: 쿠키를 들고 정해 둔 머리를 붙인다.
struct Phone {
    addr: SocketAddr,
    jar: BTreeMap<String, String>,
    csrf: String,
}

impl Phone {
    async fn send(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> (u16, Value) {
        let mut head = format!("{method} {path} HTTP/1.1\r\n");
        let mut skip: Vec<String> = vec![];
        for (k, v) in extra {
            skip.push(k.to_ascii_lowercase());
            if !v.is_empty() {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
        }
        let mut put = |k: &str, v: &str| {
            if !skip.contains(&k.to_ascii_lowercase()) {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
        };
        put("Host", &self.addr.to_string());
        put("X-Jadecode", "1");
        put("X-CSRF", &self.csrf.clone());
        if !self.jar.is_empty() {
            let c = self
                .jar
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            put("Cookie", &c);
        }
        let data = body.map(|b| b.to_string()).unwrap_or_default();
        if body.is_some() {
            put("Content-Type", "application/json");
        }
        head.push_str(&format!("Content-Length: {}\r\n\r\n{data}", data.len()));
        let (status, headers, text) = raw(self.addr, &head).await;
        for (k, v) in &headers {
            if k == "set-cookie" {
                let kv = v.split(';').next().unwrap_or("");
                if let Some((n, val)) = kv.split_once('=') {
                    if val.is_empty() {
                        self.jar.remove(n);
                    } else {
                        self.jar.insert(n.to_string(), val.to_string());
                    }
                }
            }
        }
        let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if let Some(c) = v["csrf"].as_str() {
            self.csrf = c.to_string();
        }
        (status, v)
    }

    async fn pair(&mut self, code: &str, name: &str) -> (u16, Value) {
        self.send(
            "POST",
            "/api/pair",
            Some(&json!({"code": code, "name": name})),
            &[],
        )
        .await
    }

    async fn login(&mut self) -> (u16, Value) {
        self.send("POST", "/api/login", Some(&json!({})), &[]).await
    }

    async fn get(&mut self, path: &str) -> (u16, Value) {
        self.send("GET", path, None, &[]).await
    }

    async fn post(&mut self, path: &str, body: Value) -> (u16, Value) {
        self.send("POST", path, Some(&body), &[]).await
    }
}

/// 요청 하나를 그대로 보내고 (상태, 머리, 본문)을 받는다.
async fn raw(addr: SocketAddr, req: &str) -> (u16, Vec<(String, String)>, String) {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = vec![];
    tokio::time::timeout(Duration::from_secs(60), s.read_to_end(&mut buf))
        .await
        .expect("응답이 늦다")
        .unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    (status, headers, body.to_string())
}

/// 폴더 아래 모든 파일에 `needle`이 들어 있는가(바이트로).
fn found_in(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                if let Ok(b) = std::fs::read(&p) {
                    if b.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

/// 20초 안에 조건이 서야 한다.
fn deadline(t0: Instant, what: &str) {
    assert!(
        t0.elapsed() < Duration::from_secs(20),
        "기다림이 끝나지 않았다: {what}"
    );
}

/// 연결 코드는 한 번만 쓰이고, 기기 비밀과 코드는 설정 폴더에도 워크스페이스에도 그대로 남지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_is_single_use_and_secrets_are_stored_as_hashes() {
    let gw = Gw::start().await;
    let (code, _) = store::new_pairing(&gw.paths).unwrap();
    let mut p = gw.phone();
    let (st, b) = p.pair(&code, "내 폰").await;
    assert_eq!(st, 200, "{b}");
    assert_eq!(b["device"]["name"], "내 폰");
    let device_cookie = p.jar.get("jc_d").cloned().expect("기기 쿠키");
    let secret = device_cookie.split_once('.').unwrap().1.to_string();
    assert!(p.jar.contains_key("jc_s"));
    // 같은 코드는 다시 쓸 수 없다.
    let mut other = gw.phone();
    let (st, _) = other.pair(&code, "다른 폰").await;
    assert_eq!(st, 401);
    // 세션으로 첫 화면을 읽고, 워크스페이스 하나를 만든다.
    let (st, home) = p.get("/api/home").await;
    assert_eq!(st, 200, "{home}");
    let (st, w) = p
        .post(
            "/api/workspaces",
            json!({"name": "결제", "folder": "pay", "root": gw.roots.display().to_string(), "git_init": false}),
        )
        .await;
    assert_eq!(st, 200, "{w}");
    // 새 세션도 기기 쿠키로 열린다.
    p.jar.remove("jc_s");
    let (st, b) = p.login().await;
    assert_eq!(st, 200, "{b}");
    for dir in [gw.paths.dir.clone(), gw.roots.clone()] {
        for needle in [secret.as_str(), code.as_str()] {
            let hits = found_in(&dir, needle);
            assert!(hits.is_empty(), "{needle} 이 그대로 남았다: {hits:?}");
        }
    }
    let devices = std::fs::read_to_string(gw.paths.devices()).unwrap();
    assert!(devices.contains("\"hash\""), "{devices}");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(gw.paths.devices())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "기기 파일은 주인만 읽는다");
    gw.shutdown().await;
}

/// 틀린 시도는 주소마다 다섯 번까지. 그 뒤로는 맞는 코드도 막힌다(429).
#[tokio::test(flavor = "multi_thread")]
async fn auth_failures_are_rate_limited() {
    let gw = Gw::start().await;
    let mut p = gw.phone();
    for _ in 0..5 {
        let (st, _) = p.pair("WRONGWRONGWRONG2", "x").await;
        assert_eq!(st, 401);
    }
    let (code, _) = store::new_pairing(&gw.paths).unwrap();
    let (st, b) = p.pair(&code, "x").await;
    assert_eq!(st, 429, "{b}");
    // 모르는 기기 쿠키로 로그인해도 막힌다.
    p.jar.insert("jc_d".into(), "dzzz.0000".into());
    let (st, _) = p.login().await;
    assert_eq!(st, 429);
    gw.shutdown().await;
}

/// 세션, CSRF 머리, 같은 출처, Host 검사.
#[tokio::test(flavor = "multi_thread")]
async fn requests_need_session_csrf_and_a_known_host() {
    let gw = Gw::start().await;
    let mut anon = gw.phone();
    let (st, _) = anon.get("/api/home").await;
    assert_eq!(st, 401);
    let mut p = gw.paired().await;
    let (st, _) = p.send("GET", "/api/home", None, &[("X-CSRF", "")]).await;
    assert_eq!(st, 403, "CSRF 머리가 없으면 거절");
    let (st, _) = p
        .send("GET", "/api/home", None, &[("Host", "evil.example.com")])
        .await;
    assert_eq!(st, 421, "모르는 Host는 거절(DNS 재바인딩)");
    let body = json!({"name": "x", "root": gw.roots.display().to_string()});
    let (st, _) = p
        .send(
            "POST",
            "/api/workspaces",
            Some(&body),
            &[("Origin", "https://evil.example.com")],
        )
        .await;
    assert_eq!(st, 403, "다른 출처");
    let (st, _) = p
        .send(
            "POST",
            "/api/workspaces",
            Some(&body),
            &[("X-Jadecode", "")],
        )
        .await;
    assert_eq!(st, 403, "정해 둔 머리가 없으면 거절");
    // 페이지는 엄격한 CSP와 함께 나간다.
    let (st, headers, html) = raw(
        gw.addr,
        &format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", gw.addr),
    )
    .await;
    assert_eq!(st, 200);
    assert!(html.contains("jadecode 원격"));
    let csp = headers
        .iter()
        .find(|(k, _)| k == "content-security-policy")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert!(
        csp.contains("script-src 'sha256-") && csp.contains("frame-ancestors 'none'"),
        "{csp}"
    );
    gw.shutdown().await;
}

/// 허용한 폴더 바로 아래에만 만든다: 목록 밖, `..`, 이미 있는 링크는 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn create_workspace_stays_inside_allowed_roots() {
    let gw = Gw::start().await;
    let mut p = gw.paired().await;
    let root = gw.roots.display().to_string();
    let outside = gw.tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    for (body, why) in [
        (
            json!({"name": "a", "root": outside.display().to_string()}),
            "목록 밖",
        ),
        (
            json!({"name": "a", "root": format!("{root}/../outside")}),
            "..로 빠져나감",
        ),
        (
            json!({"name": "a", "folder": "../outside", "root": root}),
            "폴더에 ..",
        ),
        (
            json!({"name": "a", "folder": "a/b", "root": root}),
            "폴더에 /",
        ),
        (
            json!({"name": "a", "clone": "file:///etc", "root": root}),
            "file 주소",
        ),
        (
            json!({"name": "a", "clone": "https://u:tok@example.com/r.git", "root": root}),
            "자격 증명",
        ),
    ] {
        let (st, b) = p.post("/api/workspaces", body).await;
        assert_eq!(st, 400, "{why}: {b}");
    }
    // 미리 놓인 심볼릭 링크로 밖을 가리키게 할 수 없다.
    std::os::unix::fs::symlink(&outside, gw.roots.join("evil")).unwrap();
    let (st, b) = p
        .post("/api/workspaces", json!({"name": "evil", "root": root}))
        .await;
    assert_eq!(st, 400, "{b}");
    assert!(!outside.join("jadecode.toml").exists());
    // 제대로 된 요청은 만들고, 목록에 넣고, 서버를 띄우고, 일지에 기기를 남긴다.
    let (st, w) = p
        .post(
            "/api/workspaces",
            json!({"name": "모바일 앱", "folder": "mobile", "root": root, "git_init": true}),
        )
        .await;
    assert_eq!(st, 200, "{w}");
    assert_eq!(w["running"], true, "{w}");
    let ws = std::fs::canonicalize(gw.roots.join("mobile")).unwrap();
    assert!(ws.join("jadecode.toml").is_file());
    assert!(ws.join(".git").is_dir());
    assert!(
        ws.join("policy/stages.toml").is_file(),
        "jadecode init과 같은 뼈대"
    );
    let reg = std::fs::read_to_string(gw.paths.registry()).unwrap();
    assert!(reg.contains(&ws.display().to_string()), "{reg}");
    let journal = std::fs::read_to_string(ws.join("events/global.jsonl")).unwrap();
    let line = journal
        .lines()
        .find(|l| l.contains("\"workspace.created\""))
        .expect("workspace.created");
    let ev: Value = serde_json::from_str(line).unwrap();
    assert_eq!(ev["body"]["name"], "모바일 앱");
    assert_eq!(ev["body"]["git_init"], true);
    assert_eq!(ev["body"]["remote"]["name"], "시험 폰", "{ev}");
    let (_, home) = p.get("/api/home").await;
    let listed = home["workspaces"].as_array().unwrap();
    assert!(
        listed
            .iter()
            .any(|x| x["path"] == ws.display().to_string() && x["running"] == true),
        "{home}"
    );
    gw.shutdown().await;
}

/// 휴대폰으로 만든 워크스페이스에서 권한 요청이 오면 휴대폰에서 허용한다(끝에서 끝까지).
#[tokio::test(flavor = "multi_thread")]
async fn phone_resolves_a_permission_in_a_fresh_workspace() {
    let gw = Gw::start().await;
    let mut p = gw.paired().await;
    let (st, w) = p
        .post(
            "/api/workspaces",
            json!({"name": "shop", "root": gw.roots.display().to_string()}),
        )
        .await;
    assert_eq!(st, 200, "{w}");
    let id = w["id"].as_str().unwrap().to_string();
    let root = PathBuf::from(w["path"].as_str().unwrap());
    // 이 컴퓨터의 사람(시험)이 서버에 바로 붙어 프로젝트·카드·워커를 둔다.
    let ep = gateway::endpoint_of(&root).unwrap();
    let mut c = Client::connect(ep.clone()).await;
    let r = c.call("project.add", json!({"name": "web"})).await;
    assert!(r.get("result").is_some(), "{r}");
    // 카드는 휴대폰에서 만든다.
    let (st, added) = p
        .post(
            &format!("/api/ws/{id}/cards"),
            json!({"project": "web", "title": "로그인 고치기"}),
        )
        .await;
    assert_eq!(st, 200, "{added}");
    let card = added["path"].as_str().unwrap().to_string();
    let (st, board) = p.get(&format!("/api/ws/{id}/board?project=web")).await;
    assert_eq!(st, 200);
    assert!(board.to_string().contains("로그인 고치기"), "{board}");
    let r = c
        .call(
            "instance.start",
            json!({"role": "worker", "project": "web", "bot": "worker", "card": card, "id": "w1"}),
        )
        .await;
    assert!(r.get("result").is_some(), "{r}");
    let log = gw.tmp.path().join("claude.log");
    let t0 = Instant::now();
    while !std::fs::read_to_string(&log).is_ok_and(|t| t.contains("[jadecode]")) {
        deadline(t0, "브리핑");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let asked = tokio::spawn(async move {
        let mut c = Client::connect(ep).await;
        c.call(
            "permission.request",
            json!({"instance": "w1", "tool_name": "Bash", "input": {"command": "npm test"}, "tool_use_id": "t1"}),
        )
        .await
    });
    let inbox = format!("/api/ws/{id}/inbox");
    let t0 = Instant::now();
    let item = loop {
        let (_, v) = p.get(&inbox).await;
        if let Some(i) = v["items"].as_array().and_then(|a| a.first()) {
            break i.clone();
        }
        deadline(t0, "확인 요청");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(item["kind"], "permission", "{item}");
    assert_eq!(item["detail"], "npm test");
    let (_, home) = p.get("/api/home").await;
    let me = home["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(me["waiting"]["permission"], 1, "{home}");
    let (st, r) = p
        .post(
            &format!("/api/ws/{id}/resolve"),
            json!({"seq": item["seq"], "allow": true}),
        )
        .await;
    assert_eq!(st, 200, "{r}");
    let d = tokio::time::timeout(Duration::from_secs(10), asked)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d["result"]["behavior"], "allow", "{d}");
    // 카드 대화로 워커에게 말한다.
    let (st, r) = p
        .post(
            &format!("/api/ws/{id}/card/send"),
            json!({"card": card, "text": "테스트도 돌려 주세요"}),
        )
        .await;
    assert_eq!(st, 200, "{r}");
    // 일지에 휴대폰에서 한 일이라고 남는다.
    let t0 = Instant::now();
    loop {
        let t = c
            .call(
                "events.tail",
                json!({"topics": ["project/web"], "limit": 200}),
            )
            .await;
        let evs = t["result"]["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let marked: Vec<&str> = evs
            .iter()
            .filter(|e| e["body"]["remote"]["name"] == "시험 폰")
            .filter_map(|e| e["kind"].as_str())
            .collect();
        if ["permission.resolved", "card.added", "msg.human"]
            .iter()
            .all(|k| marked.contains(k))
        {
            break;
        }
        deadline(t0, "휴대폰 표시가 든 기록");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    gw.shutdown().await;
}

/// 게이트웨이의 자손 프로세스(에이전트 자리)는 페이지조차 받지 못한다.
#[test]
fn child_calls_gateway() {
    let Ok(addr) = std::env::var("JC_CHILD_GW") else {
        return;
    };
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    use std::io::{Read, Write};
    write!(s, "GET / HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out.split_whitespace().nth(1).unwrap_or("").to_string();
    println!("CHILD:{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_cannot_use_the_gateway() {
    let gw = Gw::start().await;
    let addr = gw.addr.to_string();
    let out = tokio::task::spawn_blocking(move || {
        common::run_child("child_calls_gateway", &[("JC_CHILD_GW", &addr)])
    })
    .await
    .unwrap();
    assert_eq!(out.trim(), "403", "{out}");
    // 사람(이 프로세스)은 페이지를 받는다.
    let (st, _, _) = raw(
        gw.addr,
        &format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", gw.addr),
    )
    .await;
    assert_eq!(st, 200);
    gw.shutdown().await;
}

/// 기기를 지우면 그 세션도 바로 끝나고 다시 로그인할 수 없다.
#[tokio::test(flavor = "multi_thread")]
async fn revoked_device_loses_its_session() {
    let gw = Gw::start().await;
    let mut p = gw.paired().await;
    let (st, _) = p.get("/api/home").await;
    assert_eq!(st, 200);
    let id = gateway::api::manage::devices(&gw.paths).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(gateway::api::manage::revoke(&gw.paths, &id).unwrap());
    let (st, _) = p.get("/api/home").await;
    assert_eq!(st, 401);
    let (st, _) = p.login().await;
    assert_eq!(st, 401);
    gw.shutdown().await;
}

/// 정해 둔 경로만 있다. 아무 RPC나 넘기는 길은 없다.
#[tokio::test(flavor = "multi_thread")]
async fn only_fixed_routes_reach_the_workspace() {
    let gw = Gw::start().await;
    let mut p = gw.paired().await;
    let (st, w) = p
        .post(
            "/api/workspaces",
            json!({"name": "ops", "root": gw.roots.display().to_string()}),
        )
        .await;
    assert_eq!(st, 200, "{w}");
    let id = w["id"].as_str().unwrap();
    for (m, path, body) in [
        (
            "POST",
            format!("/api/ws/{id}/rpc"),
            json!({"method": "events.append"}),
        ),
        (
            "POST",
            format!("/api/ws/{id}/events.append"),
            json!({"topic": "global"}),
        ),
        (
            "POST",
            format!("/api/ws/{id}/card.advance"),
            json!({"card": "work/a/b"}),
        ),
        ("GET", format!("/api/ws/{id}/resolve"), json!(null)),
        ("POST", "/api/ws/nope/inbox".to_string(), json!({})),
    ] {
        let b = (m == "POST").then_some(&body);
        let (st, v) = p.send(m, &path, b, &[]).await;
        assert_eq!(st, 404, "{m} {path}: {v}");
    }
    // 카드 경로도 검사한다.
    let (st, _) = p
        .post(
            &format!("/api/ws/{id}/approve"),
            json!({"card": "../../etc"}),
        )
        .await;
    assert_eq!(st, 400);
    gw.shutdown().await;
}
