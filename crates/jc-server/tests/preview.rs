//! 개발 서버 미리보기: 등록 → 입장권 → 쿠키 → 프록시(HTTP·웹소켓) → 해지·삭제.

use futures_util::{SinkExt, StreamExt};
use jc_core::workspace::Workspace;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start(base: u16) -> std::net::SocketAddr {
    let dir = jc_core::short_temp_root("jcp");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let cfg = ServerConfig {
        also_unix: Some(dir.join(".jadecode/s.sock")),
        preview_base: base,
        ..Default::default()
    };
    tokio::spawn(async move {
        let mut tx = Some(tx);
        let _ = serve(dir, Bind::Tcp("127.0.0.1".into(), 0), cfg, move |b| {
            if let (Some(tx), jc_server::server::Bound::Tcp { addr, .. }) = (tx.take(), b) {
                let _ = tx.send(*addr);
            }
        })
        .await;
    });
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap()
}

async fn connect(addr: std::net::SocketAddr) -> Ws {
    let req = format!("ws://{addr}/jadecode")
        .into_client_request()
        .unwrap();
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn call(ws: &mut Ws, method: &str, params: Value) -> Value {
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
            if v.get("id") == Some(&json!(7)) {
                return v;
            }
        }
    }
}

/// 요청 줄과 헤더를 그대로 돌려주는 개발 서버(본문에 Host와 Cookie를 적는다).
async fn echo_dev_server() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut n = 0;
                while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    let k = s.read(&mut buf[n..]).await.unwrap();
                    if k == 0 {
                        return;
                    }
                    n += k;
                }
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let mut body = String::new();
                for line in head.lines() {
                    let l = line.to_ascii_lowercase();
                    if l.starts_with("get ") || l.starts_with("host:") || l.starts_with("cookie:") {
                        body.push_str(line);
                        body.push('\n');
                    }
                }
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    port
}

/// 웹소켓 메아리 서버(HMR 대신).
async fn ws_dev_server() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (s, _) = l.accept().await.unwrap();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else {
                    return;
                };
                while let Some(Ok(m)) = ws.next().await {
                    if m.is_text() && ws.send(m).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

/// HTTP/1.1 요청 하나를 보내고 (상태, 헤더, 본문)을 받는다.
async fn get(port: u16, path: &str, cookie: Option<&str>) -> (u16, String, String) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut req =
        format!("GET {path} HTTP/1.1\r\nHost: phone.example:{port}\r\nConnection: close\r\n");
    if let Some(c) = cookie {
        req.push_str(&format!("Cookie: {c}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

fn set_cookie(head: &str) -> String {
    head.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().split(';').next().unwrap().to_string())
        .unwrap()
}

#[tokio::test]
async fn preview_needs_ticket_then_proxies_http_and_websocket() {
    let addr = start(41800).await;
    let mut ws = connect(addr).await;
    let hello = call(&mut ws, "server.hello", json!({"client":"t","protocol":2})).await;
    assert!(hello["result"]["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("preview")));

    let dev = echo_dev_server().await;
    let r = call(
        &mut ws,
        "preview.register",
        json!({"name":"c1-web","port":dev,"card":"work/p1/c1"}),
    )
    .await;
    let info = &r["result"];
    assert_eq!(info["project"], "p1", "{r}");
    let lp = info["listen_port"].as_u64().unwrap() as u16;
    assert!((41800..41864).contains(&lp));

    // 같은 이름을 다시 등록하면 바깥 포트는 그대로다.
    let again = call(
        &mut ws,
        "preview.register",
        json!({"name":"c1-web","port":dev}),
    )
    .await;
    assert_eq!(again["result"]["listen_port"], json!(lp));

    let list = call(&mut ws, "preview.list", json!({"card":"work/p1/c1"})).await;
    assert_eq!(list["result"]["previews"].as_array().unwrap().len(), 1);

    // 쿠키 없이는 들어가지 못한다.
    let (st, _, _) = get(lp, "/", None).await;
    assert_eq!(st, 401);
    let (st, _, _) = get(lp, "/", Some("jc_pv_1=forged")).await;
    assert_eq!(st, 401);

    // 입장권 → 쿠키 → 원래 경로로.
    let open = call(&mut ws, "preview.open", json!({"name":"c1-web"})).await;
    let path = open["result"]["target"].as_str().unwrap().to_string();
    assert_eq!(open["result"]["port"], json!(lp));
    let (st, head, _) = get(lp, &format!("{path}&to=%2Fapp%3Fx%3D1"), None).await;
    assert_eq!(st, 302, "{head}");
    assert!(
        head.to_ascii_lowercase().contains("location: /app?x=1"),
        "{head}"
    );
    assert!(head.contains("HttpOnly"));
    let cookie = set_cookie(&head);

    // 입장권은 한 번만 쓴다.
    let (st, _, _) = get(lp, &path, None).await;
    assert_eq!(st, 401);

    // 개발 서버는 자기 주소로 온 요청처럼 받고, jadecode 쿠키는 보지 못한다.
    let (st, _, body) = get(lp, "/app?x=1", Some(&format!("theme=dark; {cookie}"))).await;
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("GET /app?x=1 HTTP/1.1"), "{body}");
    assert!(
        body.to_ascii_lowercase()
            .contains(&format!("host: localhost:{dev}")),
        "{body}"
    );
    assert!(body.contains("theme=dark"), "{body}");
    assert!(!body.contains("jc_pv_"), "{body}");

    // 웹소켓(HMR)도 지나간다.
    let wsdev = ws_dev_server().await;
    let r = call(
        &mut ws,
        "preview.register",
        json!({"name":"hmr","port":wsdev}),
    )
    .await;
    let wlp = r["result"]["listen_port"].as_u64().unwrap() as u16;
    assert_ne!(wlp, lp);
    let open = call(&mut ws, "preview.open", json!({"name":"hmr"})).await;
    let (st, head, _) = get(wlp, open["result"]["target"].as_str().unwrap(), None).await;
    assert_eq!(st, 302);
    let wcookie = set_cookie(&head);
    let mut req = format!("ws://127.0.0.1:{wlp}/__hmr")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("cookie", wcookie.parse().unwrap());
    let (mut hmr, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    hmr.send(Message::text("ping")).await.unwrap();
    let m = tokio::time::timeout(Duration::from_secs(5), hmr.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(m.into_text().unwrap().as_str(), "ping");

    // 다른 미리보기의 쿠키로는 들어가지 못한다.
    let (st, _, _) = get(lp, "/", Some(&wcookie)).await;
    assert_eq!(st, 401);

    // 지우면 포트를 닫는다.
    let r = call(&mut ws, "preview.remove", json!({"name":"c1-web"})).await;
    assert_eq!(r["result"]["removed"], true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", lp))
        .await
        .is_err());
    let list = call(&mut ws, "preview.list", json!({})).await;
    assert_eq!(list["result"]["previews"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn bad_preview_params_are_refused() {
    let addr = start(42800).await;
    let mut ws = connect(addr).await;
    for p in [
        json!({"name":"Bad Name","port":3000}),
        json!({"name":"ok","port":0}),
        json!({"name":"ok","port":70000}),
        json!({"port":3000}),
    ] {
        let r = call(&mut ws, "preview.register", p.clone()).await;
        assert!(r.get("error").is_some(), "{p} → {r}");
    }
    let r = call(&mut ws, "preview.open", json!({"name":"missing"})).await;
    assert!(r.get("error").is_some());
}
