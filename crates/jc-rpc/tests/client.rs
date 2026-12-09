//! jc-rpc 클라이언트 시험. 시험 안의 가짜 WebSocket 서버에 붙는다.
//!
//! 환경 변수(`JADECODE_RPC_TIMEOUT`·`JADECODE_SOCKET`)를 읽거나 바꾸는 시험이 서로 엇갈리지 않게
//! 모든 시험이 `env_lock`을 잡는다. 잠금을 쥔 채 await하지 않도록 런타임은 시험 안에서 만든다.

use futures_util::{SinkExt, StreamExt};
use jc_core::proto::method::m;
use jc_core::proto::params::EventsSubscribeParams;
use jc_core::proto::Reason;
use jc_core::testkit::TempRoot;
use jc_rpc::{
    error_text, probe_alive, BlockingClient, Client, ClientError, Endpoint, Timeout, SOCKET_ENV,
    TIMEOUT_ENV,
};
use serde_json::{json, Value};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

type ServerWs = WebSocketStream<UnixStream>;

fn env_lock() -> MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// 유닉스 소켓 하나를 열고 첫 연결을 `f`에 넘긴다. 폴더는 돌려준 값이 버려질 때 지운다.
fn serve_unix<F, Fut>(f: F) -> (Endpoint, TempRoot)
where
    F: FnOnce(ServerWs) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let dir = TempRoot::new("jcr");
    let sock = dir.path().join("s.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        let (st, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(st).await.unwrap();
        f(ws).await;
    });
    (Endpoint::Unix(sock), dir)
}

/// 다음 요청 프레임.
async fn next_req<S>(ws: &mut WebSocketStream<S>) -> Option<Value>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    while let Some(Ok(m)) = ws.next().await {
        if let Message::Text(t) = m {
            return serde_json::from_str(&t).ok();
        }
    }
    None
}

async fn send<S>(ws: &mut WebSocketStream<S>, v: Value)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    ws.send(Message::text(v.to_string())).await.unwrap();
}

/// 답하지 않고 연결만 붙들고 있다.
async fn silent(mut ws: ServerWs) {
    while ws.next().await.is_some() {}
}

fn note(n: u64) -> Value {
    json!({"jsonrpc":"2.0","method":jc_core::proto::method::EVENTS_EVENT,"params":{"event":{"seq":n}}})
}

#[test]
fn id_matching_skips_foreign_ids() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(|mut ws| async move {
            while let Some(req) = next_req(&mut ws).await {
                let id = req["id"].clone();
                let n = id.as_u64().unwrap();
                // 남의 id 둘(숫자·문자열) 뒤에 진짜 답.
                send(
                    &mut ws,
                    json!({"jsonrpc":"2.0","id":n + 100,"result":"wrong"}),
                )
                .await;
                send(&mut ws, json!({"jsonrpc":"2.0","id":"x","result":"wrong"})).await;
                send(
                    &mut ws,
                    json!({"jsonrpc":"2.0","id":id,"result":{"echo":req["method"],"id":n}}),
                )
                .await;
            }
        });
        let mut c = Client::connect(&ep).await.unwrap();
        let a = c.call("events.head", json!({})).await.unwrap();
        let b = c.call("server.info", json!({})).await.unwrap();
        assert_eq!(a, json!({"echo":"events.head","id":1}));
        assert_eq!(b, json!({"echo":"server.info","id":2}), "id는 늘어난다");
        assert_eq!(c.buffered(), 0, "남의 응답은 알림으로 쌓지 않는다");
    });
}

#[test]
fn notification_during_call_is_buffered() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(|mut ws| async move {
            let req = next_req(&mut ws).await.unwrap();
            send(&mut ws, note(1)).await;
            send(&mut ws, note(2)).await;
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":req["id"],"result":{"seq":2}}),
            )
            .await;
            send(&mut ws, note(3)).await;
            silent(ws).await;
        });
        let mut c = Client::connect(&ep).await.unwrap();
        let r = c.call("events.head", json!({})).await.unwrap();
        assert_eq!(r, json!({"seq":2}));
        assert_eq!(c.buffered(), 2);
        assert_eq!(c.next_notification().await.unwrap(), note(1));
        assert_eq!(c.next_notification().await.unwrap(), note(2));
        // 쌓인 것이 떨어지면 선에서 읽는다.
        assert_eq!(c.next_notification().await.unwrap(), note(3));
    });
}

#[test]
fn subscribe_is_typed_and_keeps_notifications() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(|mut ws| async move {
            let req = next_req(&mut ws).await.unwrap();
            assert_eq!(req["method"], "events.subscribe");
            assert_eq!(req["params"], json!({"topics":["global"],"from_seq":4}));
            send(&mut ws, note(5)).await;
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":req["id"],"result":{"subscription":7,"head_seq":5,"from_seq":4}}),
            )
            .await;
            silent(ws).await;
        });
        let mut c = Client::connect(&ep).await.unwrap();
        let r = c
            .subscribe(&EventsSubscribeParams {
                topics: Some(vec!["global".into()]),
                from_seq: Some(4),
            })
            .await
            .unwrap();
        assert_eq!((r.subscription, r.head_seq, r.from_seq), (7, 5, 4));
        assert_eq!(c.next_notification().await.unwrap(), note(5));
    });
}

#[test]
fn total_timeout_fires_on_silent_server() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(silent);
        let mut c = Client::connect(&ep).await.unwrap();
        let t0 = std::time::Instant::now();
        let e = c
            .call_within(
                "events.head",
                json!({}),
                Timeout::Total(Duration::from_millis(200)),
            )
            .await
            .unwrap_err();
        assert!(!e.is_connection_lost(), "시간 초과는 연결 끊김이 아니다");
        match e {
            ClientError::Timeout { method, after } => {
                assert_eq!(method, "events.head");
                assert_eq!(after, Duration::from_millis(200));
            }
            other => panic!("expected timeout, got {other:?}"),
        }
        assert!(t0.elapsed() < Duration::from_secs(5));
    });
}

/// 사람 대기: 환경 변수가 없으면 `permission.request`는 1560초를 기다린다.
/// 분명히 정한 `JADECODE_RPC_TIMEOUT`은 모든 메서드에서 이긴다.
#[test]
fn human_wait_uses_method_table_unless_env_set() {
    let _g = env_lock();
    let prev = std::env::var_os(TIMEOUT_ENV);
    std::env::remove_var(TIMEOUT_ENV);
    rt().block_on(async {
        let (ep, _dir) = serve_unix(silent);
        tokio::time::pause();
        let e = jc_rpc::call(&ep, "permission.request", json!({"tool_name":"Bash"}))
            .await
            .unwrap_err();
        match e {
            ClientError::Timeout { method, after } => {
                assert_eq!(method, "permission.request");
                assert!(after >= Duration::from_secs(1560), "{after:?}");
            }
            other => panic!("expected timeout, got {other:?}"),
        }
    });
    std::env::set_var(TIMEOUT_ENV, "1");
    rt().block_on(async {
        let (ep, _dir) = serve_unix(silent);
        tokio::time::pause();
        let e = jc_rpc::call(&ep, "permission.request", json!({}))
            .await
            .unwrap_err();
        match e {
            ClientError::Timeout { after, .. } => assert_eq!(after, Duration::from_secs(1)),
            other => panic!("expected timeout, got {other:?}"),
        }
    });
    match prev {
        Some(v) => std::env::set_var(TIMEOUT_ENV, v),
        None => std::env::remove_var(TIMEOUT_ENV),
    }
}

#[test]
fn rpc_error_display_equals_error_text() {
    let _g = env_lock();
    let err =
        json!({"code":4000,"message":"stage moved","data":{"reason":"stale","stage":"verify"}});
    let sent = err.clone();
    rt().block_on(async move {
        let (ep, _dir) = serve_unix(move |mut ws| async move {
            let req = next_req(&mut ws).await.unwrap();
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":req["id"],"error":sent}),
            )
            .await;
            silent(ws).await;
        });
        let e = jc_rpc::call(&ep, "card.advance", json!({"card":"c1"}))
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), error_text(&err));
        assert_eq!(e.to_string(), "4000: stage moved (stale)");
        assert_eq!(e.reason(), Some(Reason::Stale));
        assert!(!e.is_connection_lost());
        assert!(matches!(e, ClientError::Rpc(_)));
    });
}

#[test]
fn call_frame_returns_raw_text() {
    let _g = env_lock();
    rt().block_on(async {
        let raw = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"nope"}}"#;
        let (ep, _dir) = serve_unix(move |mut ws| async move {
            next_req(&mut ws).await.unwrap();
            ws.send(Message::text(raw)).await.unwrap();
            silent(ws).await;
        });
        let f = jc_rpc::call_frame(&ep, "no.such", json!({})).await.unwrap();
        assert_eq!(f, raw, "오류 응답도 글자 그대로");
    });
}

/// 나눈 연결: 답을 기다리지 않고 셋을 먼저 다 보낸다. 서버는 셋을 다 받은 뒤에야 답하므로,
/// 하나씩 주고받으면 여기서 멈춘다. 받는 쪽은 쌓인 알림·알림·id null 오류를 글자 그대로 준다.
#[test]
fn split_pipelines_raw_frames() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(|mut ws| async move {
            // 첫 요청(쌓일 알림을 만드는 호출)에는 알림 뒤에 답한다.
            let first = next_req(&mut ws).await.unwrap();
            send(&mut ws, note(1)).await;
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":first["id"],"result":{}}),
            )
            .await;
            let mut reqs = vec![];
            for _ in 0..3 {
                reqs.push(next_req(&mut ws).await.unwrap());
            }
            send(&mut ws, note(2)).await;
            for r in &reqs {
                send(
                    &mut ws,
                    json!({"jsonrpc":"2.0","id":r["id"],"result":r["params"]}),
                )
                .await;
            }
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse"}}),
            )
            .await;
            let _ = ws.close(None).await;
        });
        let mut c = Client::connect(&ep).await.unwrap();
        c.call("events.subscribe", json!({})).await.unwrap();
        assert_eq!(c.buffered(), 1);
        let (mut w, mut r) = c.into_split();
        for i in 0..3 {
            w.send(json!({"jsonrpc":"2.0","id":10 + i,"method":"m","params":{"i":i}}).to_string())
                .await
                .unwrap();
        }
        let mut got: Vec<Value> = vec![];
        loop {
            match tokio::time::timeout(Duration::from_secs(5), r.next()).await {
                Ok(Ok(t)) => got.push(serde_json::from_str(&t).unwrap()),
                Ok(Err(e)) => {
                    assert!(matches!(e, ClientError::Closed), "{e:?}");
                    break;
                }
                Err(_) => panic!("멈췄다: {got:?}"),
            }
        }
        assert_eq!(got.len(), 6, "{got:?}");
        assert_eq!(got[0], note(1), "쌓아 둔 알림이 먼저");
        assert_eq!(got[1], note(2));
        for i in 0..3 {
            assert_eq!(got[2 + i]["id"], json!(10 + i as u64));
            assert_eq!(got[2 + i]["result"]["i"], json!(i));
        }
        assert!(got[5]["id"].is_null());
    });
}

#[test]
fn closed_and_connect_errors_are_connection_lost() {
    let _g = env_lock();
    rt().block_on(async {
        let (ep, _dir) = serve_unix(|mut ws| async move {
            next_req(&mut ws).await.unwrap();
            let _ = ws.close(None).await;
        });
        let e = jc_rpc::call(&ep, "events.head", json!({}))
            .await
            .unwrap_err();
        assert!(matches!(e, ClientError::Closed), "{e:?}");
        assert!(e.is_connection_lost());

        let dir = TempRoot::new("jcr");
        let gone = Endpoint::Unix(dir.path().join("none.sock"));
        let e = jc_rpc::call(&gone, "events.head", json!({}))
            .await
            .unwrap_err();
        assert!(matches!(e, ClientError::Connect { .. }), "{e:?}");
        assert!(e.is_connection_lost());
        assert!(e.to_string().contains("none.sock"), "{e}");
    });
}

#[test]
fn tcp_endpoint_sends_bearer_token() {
    let _g = env_lock();
    rt().block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let (st, _) = listener.accept().await.unwrap();
            // 응답 형은 tungstenite가 정한다.
            #[allow(clippy::result_large_err)]
            let cb = move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                           resp| {
                *seen2.lock().unwrap() = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                Ok(resp)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(st, cb).await.unwrap();
            let req = next_req(&mut ws).await.unwrap();
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":req["id"],"result":"ok"}),
            )
            .await;
            while ws.next().await.is_some() {}
        });
        let ep = Endpoint::Tcp {
            addr: addr.clone(),
            token: "tok123".into(),
        };
        assert!(
            !ep.to_string().contains("tok123"),
            "주소 글에 토큰을 내보이지 않는다"
        );
        let r = jc_rpc::call(&ep, "events.head", json!({})).await.unwrap();
        assert_eq!(r, json!("ok"));
        assert_eq!(seen.lock().unwrap().as_deref(), Some("Bearer tok123"));
    });
}

#[test]
fn discover_order() {
    let _g = env_lock();
    let prev = std::env::var_os(SOCKET_ENV);
    let dir = TempRoot::new("jcr");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".jadecode")).unwrap();
    let sj = root.join(".jadecode/server.json");
    std::fs::write(
        &sj,
        json!({"pid":1,"socket":"/x/server.sock","endpoint":{"transport":"unix","path":"/x/server.sock"}})
            .to_string(),
    )
    .unwrap();

    // 1. 환경 변수가 먼저.
    std::env::set_var(SOCKET_ENV, "/x/env.sock");
    assert_eq!(Endpoint::discover(root), Endpoint::unix("/x/env.sock"));
    std::env::remove_var(SOCKET_ENV);

    // 2. server.json의 소켓.
    assert_eq!(Endpoint::discover(root), Endpoint::unix("/x/server.sock"));

    // 3. server.json의 TCP 주소 + 토큰(소켓 칸은 비어 있다).
    std::fs::write(
        &sj,
        json!({"pid":1,"socket":"","endpoint":{"transport":"tcp","addr":"127.0.0.1:4555","token":"t0k"}})
            .to_string(),
    )
    .unwrap();
    assert_eq!(
        Endpoint::discover(root),
        Endpoint::Tcp {
            addr: "127.0.0.1:4555".into(),
            token: "t0k".into()
        }
    );

    // 4. 아무것도 없으면 기본 소켓.
    std::fs::remove_file(&sj).unwrap();
    assert_eq!(
        Endpoint::discover(root),
        Endpoint::unix(root.join(".jadecode/jadecode.sock"))
    );

    // 긴 경로(100자 넘음)는 해시한 짧은 소켓.
    let long = root.join("a".repeat(60)).join("b".repeat(60));
    std::fs::create_dir_all(&long).unwrap();
    assert!(long.as_os_str().len() > 100);
    let got = Endpoint::discover(&long);
    assert_eq!(
        got,
        Endpoint::unix(jc_core::workspace::default_socket(&long))
    );
    match &got {
        Endpoint::Unix(p) => {
            assert!(
                !p.starts_with(&long),
                "워크스페이스 안 긴 경로를 쓰면 안 된다"
            );
            assert!(p.as_os_str().len() <= 100);
        }
        other => panic!("{other:?}"),
    }

    match prev {
        Some(v) => std::env::set_var(SOCKET_ENV, v),
        None => std::env::remove_var(SOCKET_ENV),
    }
}

#[test]
fn probe_alive_sees_live_socket_only() {
    let _g = env_lock();
    let dir = TempRoot::new("jcr");
    let sock = dir.path().join("p.sock");
    assert!(!probe_alive(&Endpoint::unix(&sock)));
    let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    assert!(probe_alive(&Endpoint::unix(&sock)));
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ep = Endpoint::Tcp {
        addr: tcp.local_addr().unwrap().to_string(),
        token: String::new(),
    };
    assert!(probe_alive(&ep));
}

#[test]
fn blocking_client_calls_without_runtime() {
    let _g = env_lock();
    // 서버는 다른 스레드의 런타임에서 돈다.
    let srv = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (ep, _dir) = srv.block_on(async {
        serve_unix(|mut ws| async move {
            let req = next_req(&mut ws).await.unwrap();
            send(
                &mut ws,
                json!({"jsonrpc":"2.0","id":req["id"],"result":{"seq":9}}),
            )
            .await;
            silent(ws).await;
        })
    });
    let c = BlockingClient::new(ep);
    let r = c.call_typed::<m::EventsHead>(&Default::default()).unwrap();
    assert_eq!(r.seq, 9);
    drop(srv);
}
