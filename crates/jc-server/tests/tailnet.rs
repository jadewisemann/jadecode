//! 기기 토큰을 tailnet 노드에 묶는다: 짝지을 때 whois로 노드를 적고, 다른 노드에서 오면 4401로 닫는다.
//! tailscaled 대신 같은 LocalAPI(`/localapi/v0/whois`)를 흉내 내는 Unix 소켓 서버를 띄운다.

use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use jc_core::workspace::Workspace;
use jc_server::{serve, server::Bind, ServerConfig};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type UnixWs = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

/// 가짜 tailscaled: `node`가 `Some(id)`면 누구를 물어도 그 노드라고, `None`이면 404로 답한다.
fn fake_tailscaled(sock: std::path::PathBuf, node: Arc<Mutex<Option<String>>>) {
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                break;
            };
            let node = node.clone();
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req: hyper::Request<_>| {
                    let node = node.lock().unwrap().clone();
                    async move {
                        assert!(req.uri().path().ends_with("/localapi/v0/whois"));
                        let resp = match node {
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
            });
        }
    });
}

async fn start(tailscaled: std::path::PathBuf) -> (std::net::SocketAddr, std::path::PathBuf) {
    let dir = jc_core::short_temp_root("jctn");
    let (mut ws, _) = Workspace::init(&dir, "test").unwrap();
    ws.add_project("p1", None).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let cfg = ServerConfig {
        also_unix: Some(dir.join(".jadecode/s.sock")),
        tailscale_socket: Some(tailscaled),
        ..Default::default()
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
    let (addr, dir) = start(sock).await;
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
    let (addr, dir) = start(sock).await;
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
