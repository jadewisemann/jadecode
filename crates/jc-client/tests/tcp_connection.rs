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
    let _ = std::fs::remove_dir_all(&ws);
}
