//! 기기 토큰을 tailnet 노드에 묶는다: 짝지을 때 whois로 노드를 적고, 다른 노드에서 오면 4401로 닫는다.
//! tailscaled 대신 같은 LocalAPI(`/localapi/v0/whois`)를 흉내 내는 서버를 띄운다:
//! Unix 소켓(tailscaled)과 기본 인증을 요구하는 `127.0.0.1` TCP(macOS Tailscale 앱).

use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use jc_core::workspace::Workspace;
use jc_server::{serve, server::Bind, tailnet::Tailnet, ServerConfig};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type UnixWs = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

/// 가짜 LocalAPI 한 연결: `node`가 `Some(id)`면 누구를 물어도 그 노드라고, `None`이면 404로 답한다.
/// `auth`가 있으면 그 `Authorization` 머리글이 없는 요청에 401로 답한다(macOS 앱).
async fn serve_fake<S>(
    s: S,
    node: Arc<Mutex<Option<String>>>,
    auth: Option<String>,
    rejected: Arc<std::sync::atomic::AtomicUsize>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let svc = hyper::service::service_fn(move |req: hyper::Request<_>| {
        let node = node.lock().unwrap().clone();
        let authorized = auth.is_none()
            || req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                == auth.as_deref();
        if !authorized {
            rejected.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        async move {
            assert!(req.uri().path().ends_with("/localapi/v0/whois"));
            assert_eq!(req.headers()["host"], "local-tailscaled.sock");
            let resp = match node {
                _ if !authorized => hyper::Response::builder()
                    .status(401)
                    .body(Full::new(Bytes::from("unauthorized")))
                    .unwrap(),
                Some(id) => hyper::Response::new(Full::new(Bytes::from(
                    json!({
                        "Node": {"StableID": id, "ComputedName": format!("{id}-phone")},
                        "UserProfile": {"LoginName": "me@example.com"}
                    })
                    .to_string(),
                ))),
                None => hyper::Response::builder()
                    .status(404)
                    .body(Full::new(Bytes::from("no match")))
                    .unwrap(),
            };
            Ok::<_, std::convert::Infallible>(resp)
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(s), svc)
        .await;
}

/// 가짜 tailscaled: Unix 소켓 위 LocalAPI.
fn fake_tailscaled(sock: std::path::PathBuf, node: Arc<Mutex<Option<String>>>) {
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve_fake(s, node.clone(), None, Default::default()));
        }
    });
}

/// 가짜 macOS Tailscale 앱: `127.0.0.1`의 TCP 위 LocalAPI, 기본 인증(빈 사용자, 비밀번호 `token`).
/// 포트와, 인증이 틀려 거절한 요청 수를 돌려준다.
async fn fake_mac_app(
    token: &str,
    node: Arc<Mutex<Option<String>>>,
) -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // base64(":" + token)은 시험 쪽에서 따로 만든다(서버 구현을 빌리지 않는다).
    let auth = format!("Basic {}", b64(format!(":{token}").as_bytes()));
    let rejected: Arc<std::sync::atomic::AtomicUsize> = Default::default();
    let r = rejected.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve_fake(s, node.clone(), Some(auth.clone()), r.clone()));
        }
    });
    (port, rejected)
}

/// 느리지만 뻔한 base64: 비트 문자열을 6자리씩 끊는다.
fn b64(bytes: &[u8]) -> String {
    let abc = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits: String = bytes.iter().map(|b| format!("{b:08b}")).collect();
    while !bits.len().is_multiple_of(6) {
        bits.push('0');
    }
    let mut out: String = bits
        .as_bytes()
        .chunks(6)
        .map(|c| abc[usize::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap()] as char)
        .collect();
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

/// 서버를 띄운다. `base`의 tailscale 설정(`tailscale_socket`·`tailnet`)을 그대로 쓴다.
async fn start(base: ServerConfig) -> (std::net::SocketAddr, std::path::PathBuf) {
    let dir = jc_core::short_temp_root("jctn");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let cfg = ServerConfig {
        also_unix: Some(dir.join(".jadecode/s.sock")),
        ..base
    };
    let root = dir.clone();
    tokio::spawn(async move {
        let mut tx = Some(tx);
        let _ = serve(root, Bind::Tcp("0.0.0.0".into(), 0), cfg, move |b| {
            if let (Some(tx), jc_server::server::Bound::Tcp { addr, .. }) = (tx.take(), b) {
                let _ = tx.send(*addr);
            }
        })
        .await;
    });
    let addr: std::net::SocketAddr = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    (format!("127.0.0.1:{}", addr.port()).parse().unwrap(), dir)
}

async fn connect(addr: std::net::SocketAddr, bearer: Option<&str>) -> Ws {
    let mut req = format!("ws://{addr}/jadecode")
        .into_client_request()
        .unwrap();
    if let Some(t) = bearer {
        req.headers_mut()
            .insert("authorization", format!("Bearer {t}").parse().unwrap());
    }
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

/// 요청 하나를 보내고 답을 받는다. 서버가 닫으면 닫기 코드를 `Err`로 준다.
async fn call(ws: &mut Ws, method: &str, params: Value) -> Result<Value, u16> {
    if ws
        .send(Message::text(
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
        ))
        .await
        .is_err()
    {
        return Err(0);
    }
    loop {
        match tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v.get("id").is_some() {
                    return Ok(v);
                }
            }
            Some(Ok(Message::Close(f))) => return Err(f.map(|f| u16::from(f.code)).unwrap_or(0)),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return Err(0),
        }
    }
}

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

async fn pair(addr: std::net::SocketAddr, adm: &mut UnixWs) -> Value {
    let p = ucall(adm, "pairing.create", json!({"label": "폰"})).await;
    let code = p["result"]["code"].as_str().unwrap().to_string();
    let mut anon = connect(addr, None).await;
    call(
        &mut anon,
        "pairing.exchange",
        json!({"code": code, "device": {"name": "Pixel", "platform": "android"}}),
    )
    .await
    .unwrap()["result"]
        .clone()
}

#[tokio::test]
async fn device_token_is_bound_to_the_pairing_node() {
    let tmp = jc_core::short_temp_root("jcts");
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("tailscaled.sock");
    let node = Arc::new(Mutex::new(Some("nPHONE".to_string())));
    fake_tailscaled(sock.clone(), node.clone());
    let (addr, dir) = start(ServerConfig {
        tailscale_socket: Some(sock),
        ..Default::default()
    })
    .await;
    let mut adm = admin(&dir).await;

    // 짝지을 때 whois가 알려 준 노드를 적는다.
    let r = pair(addr, &mut adm).await;
    assert_eq!(r["node"], "nPHONE-phone", "{r}");
    let token = r["token"].as_str().unwrap().to_string();
    let l = ucall(&mut adm, "devices.list", json!({})).await;
    assert_eq!(l["result"]["devices"][0]["node"], "nPHONE-phone");

    // 같은 노드에서는 붙는다.
    let mut ok = connect(addr, Some(&token)).await;
    let h = call(&mut ok, "server.hello", json!({"protocol": 2}))
        .await
        .unwrap();
    assert_eq!(h["result"]["scope"], "act", "{h}");

    // 다른 노드에서 같은 토큰을 쓰면 4401로 닫는다.
    *node.lock().unwrap() = Some("nLAPTOP".into());
    let mut other = connect(addr, Some(&token)).await;
    assert_eq!(
        call(&mut other, "server.hello", json!({"protocol": 2})).await,
        Err(4401)
    );

    // tailnet 밖(whois가 모름)이지만 같은 기계(루프백)면 받는다(`tailscale serve` 같은 프록시).
    *node.lock().unwrap() = None;
    let mut local = connect(addr, Some(&token)).await;
    assert!(call(&mut local, "server.hello", json!({"protocol": 2}))
        .await
        .is_ok());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn pairing_without_tailscale_does_not_bind() {
    let tmp = jc_core::short_temp_root("jcts");
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("tailscaled.sock");
    let node = Arc::new(Mutex::new(None));
    fake_tailscaled(sock.clone(), node.clone());
    let (addr, dir) = start(ServerConfig {
        tailscale_socket: Some(sock),
        ..Default::default()
    })
    .await;
    let mut adm = admin(&dir).await;
    let r = pair(addr, &mut adm).await;
    assert_eq!(r["node"], "", "{r}");
    let token = r["token"].as_str().unwrap().to_string();
    // 묶이지 않았으니 나중에 어느 노드에서 와도 받는다.
    *node.lock().unwrap() = Some("nANY".into());
    let mut ws = connect(addr, Some(&token)).await;
    assert!(call(&mut ws, "server.hello", json!({"protocol": 2}))
        .await
        .is_ok());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// macOS Tailscale 앱처럼 LocalAPI가 TCP와 기본 인증 뒤에 있어도 짝지은 노드에 묶는다.
#[tokio::test]
async fn device_token_is_bound_to_the_pairing_node_over_tcp() {
    let node = Arc::new(Mutex::new(Some("nPHONE".to_string())));
    let (port, _) = fake_mac_app("abcdef0123", node.clone()).await;
    let (addr, dir) = start(ServerConfig {
        tailnet: Some(Tailnet::tcp(port, "abcdef0123")),
        ..Default::default()
    })
    .await;
    let mut adm = admin(&dir).await;

    // 짝지을 때 whois가 알려 준 노드를 적는다.
    let r = pair(addr, &mut adm).await;
    assert_eq!(r["node"], "nPHONE-phone", "{r}");
    let token = r["token"].as_str().unwrap().to_string();
    let l = ucall(&mut adm, "devices.list", json!({})).await;
    assert_eq!(l["result"]["devices"][0]["node"], "nPHONE-phone");

    // 같은 노드에서는 붙는다.
    let mut ok = connect(addr, Some(&token)).await;
    let h = call(&mut ok, "server.hello", json!({"protocol": 2}))
        .await
        .unwrap();
    assert_eq!(h["result"]["scope"], "act", "{h}");

    // 다른 노드에서 같은 토큰을 쓰면 4401로 닫는다.
    *node.lock().unwrap() = Some("nLAPTOP".into());
    let mut other = connect(addr, Some(&token)).await;
    assert_eq!(
        call(&mut other, "server.hello", json!({"protocol": 2})).await,
        Err(4401)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 앱의 토큰이 틀리면(401) 앱이 답하지 않은 것과 같다: 묶지 않는다.
#[tokio::test]
async fn wrong_mac_app_token_does_not_bind() {
    let node = Arc::new(Mutex::new(Some("nPHONE".to_string())));
    let (port, rejected) = fake_mac_app("abcdef0123", node).await;
    let (addr, dir) = start(ServerConfig {
        tailnet: Some(Tailnet::tcp(port, "stale")),
        ..Default::default()
    })
    .await;
    let mut adm = admin(&dir).await;
    let r = pair(addr, &mut adm).await;
    assert_eq!(r["node"], "", "{r}");
    // 서버가 앱에 물었고, 앱이 틀린 토큰을 거절했다(묻지 않아서 빈 것이 아니다).
    assert!(rejected.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    let _ = std::fs::remove_dir_all(&dir);
}
