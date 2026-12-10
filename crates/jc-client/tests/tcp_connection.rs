//! 코어 클라이언트가 유닉스 소켓 대신 TCP WebSocket으로도 서버에 붙는지 본다(원격·휴대폰 경로).

use jc_client::controller::{Action, Client, NoHost, Outcome};
use jc_client::Connection;
use jc_server::{serve, server::Bind, server::Bound, ServerConfig};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn core_client_works_over_tcp() {
    let ws = jc_core::short_temp_root("jct");
    let (mut w, _) = jc_core::Workspace::init(&ws, "tcp").unwrap();
    w.add_project("p1", None).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let root = ws.clone();
    rt.spawn(async move {
        let cfg = ServerConfig {
            mcp_socket: root.join(".jadecode/t.sock"),
            ..Default::default()
        };
        let _ = serve(root, Bind::Tcp("127.0.0.1".into(), 0), cfg, move |b| {
            if let Bound::Tcp { addr, .. } = b {
                let _ = tx.send(*addr);
            }
        })
        .await;
    });
    let addr = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("TCP 리스너");

    let conn = Connection::tcp(format!("ws://{addr}/jadecode"), None);
    let conn2 = conn.clone();
    assert_eq!(conn.socket(), None);
    let client = Client::connect(conn, Arc::new(NoHost)).expect("TCP로 연결");
    assert!(client.live.is_connected());
    assert!(client
        .live
        .snapshot()
        .projects
        .iter()
        .any(|p| p.slug == "p1"));

    // 동작 하나가 TCP 위에서 왕복한다.
    client.send(Action::LoadAgents);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(o) = client.try_recv() {
            assert!(matches!(o, Outcome::Agents(..)), "{o:?}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "결과가 오지 않았다");
        std::thread::sleep(Duration::from_millis(20));
    }
    // 없는 카드의 변경사항은 서버(card.diff)가 거절한다.
    client.send(Action::LoadDiff("p1/x".into()));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(o) = client.try_recv() {
            assert!(matches!(o, Outcome::Error(_)), "{o:?}");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    // 원격 연결은 인사에서 `act` 범위를 받고, 바꾸는 요청에는 `op`가 붙어 다시 보내도 한 번만 돈다.
    let mut b = rt.block_on(conn2.open_rpc()).expect("RPC 연결");
    assert_eq!(b.scope(), "act");
    assert!(b.has_capability("op"));
    let card = rt
        .block_on(b.call(
            "card.add",
            serde_json::json!({"project": "p1", "title": "t", "op": "fixed-op"}),
        ))
        .unwrap();
    let again = rt
        .block_on(b.call(
            "card.add",
            serde_json::json!({"project": "p1", "title": "t", "op": "fixed-op"}),
        ))
        .unwrap();
    assert_eq!(again["replayed"], true, "{again}");
    assert_eq!(again["path"], card["path"]);
    let fresh = rt
        .block_on(b.call(
            "card.add",
            serde_json::json!({"project": "p1", "title": "u"}),
        ))
        .unwrap();
    assert!(fresh.get("replayed").is_none(), "{fresh}");

    // 원격 연결의 스냅숏은 범위를 들고 있다: 관리자 전용 동작은 서버에 가지 않는다.
    assert_eq!(client.live.snapshot().scope, "act");
    assert!(!client.live.snapshot().is_admin());
    client.send(Action::LoadConnectors);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(o) = client.try_recv() {
            assert!(
                matches!(&o, Outcome::Connectors(v) if v.is_empty()),
                "{o:?}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }

    // 개발 서버 미리보기: 카드 상세가 목록을 들고, 연 주소는 붙은 호스트를 쓴다.
    let dev = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dev_port = dev.local_addr().unwrap().port();
    let card_path = card["path"].as_str().unwrap().to_string();
    let reg = rt
        .block_on(b.call(
            "preview.register",
            serde_json::json!({"name": "t-web", "port": dev_port, "card": card_path}),
        ))
        .unwrap();
    let detail = rt.block_on(b.card_detail(&card_path)).unwrap();
    assert_eq!(detail.previews.len(), 1, "{reg}");
    assert_eq!(detail.previews[0].name, "t-web");
    assert_eq!(detail.previews[0].target_port, dev_port);
    let url = rt.block_on(b.preview_open("t-web")).unwrap();
    assert!(
        url.starts_with(&format!(
            "http://127.0.0.1:{}/__jc/enter?t=",
            detail.previews[0].listen_port
        )),
        "{url}"
    );
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn phone_pairs_with_qr_uri_then_connects_with_its_token() {
    let ws = jc_core::short_temp_root("jcp");
    let (mut w, _) = jc_core::Workspace::init(&ws, "pair").unwrap();
    w.add_project("p1", None).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let root = ws.clone();
    let admin_sock = ws.join(".jadecode/p.sock");
    let a2 = admin_sock.clone();
    rt.spawn(async move {
        let cfg = ServerConfig {
            also_unix: Some(a2),
            ..Default::default()
        };
        // 루프백이 아닌 주소: 인증 없는 연결은 짝짓기만 할 수 있다.
        let _ = serve(root, Bind::Tcp("0.0.0.0".into(), 0), cfg, move |b| {
            if let Bound::Tcp { addr, .. } = b {
                let _ = tx.send(*addr);
            }
        })
        .await;
    });
    let addr = rx.recv_timeout(Duration::from_secs(30)).unwrap();

    // 서버 머신에서 코드를 만든다(관리 소켓).
    let mut admin = rt
        .block_on(Connection::unix(admin_sock).open_rpc())
        .unwrap();
    let created = rt
        .block_on(admin.call(
            "pairing.create",
            serde_json::json!({"host": "127.0.0.1", "label": "phone"}),
        ))
        .unwrap();
    let uri = created["uri"].as_str().unwrap().to_string();
    assert!(uri.contains(&format!("port={}", addr.port())), "{uri}");

    let paired = rt
        .block_on(jc_client_core::pair::pair(
            &uri,
            &jc_client_core::pair::DeviceInfo {
                name: "Pixel".into(),
                platform: "android".into(),
                app_version: "test".into(),
            },
        ))
        .expect("짝짓기");
    assert!(paired.token.starts_with("jcd_"));
    // 같은 QR은 두 번 쓸 수 없다.
    assert!(rt
        .block_on(jc_client_core::pair::pair(&uri, &Default::default()))
        .is_err());

    let client = Client::connect(paired.connection(), Arc::new(NoHost)).expect("토큰으로 연결");
    assert!(client
        .live
        .snapshot()
        .projects
        .iter()
        .any(|p| p.slug == "p1"));
    let _ = std::fs::remove_dir_all(&ws);
}
