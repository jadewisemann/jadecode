//! 서버가 없을 때 클라이언트가 같은 프로세스 안에 로컬 백엔드를 띄우는지 본다.

use jc_client::{ensure_backend, BackendKind};

#[test]
fn starts_embedded_backend_when_no_server_then_reuses_it() {
    // 버려질 때 자기 폴더만 지운다.
    let tmp = jc_core::testkit::TempRoot::new("jcl");
    let ws = tmp.to_path_buf();
    jc_core::Workspace::init(&ws, "local").unwrap();

    let b = ensure_backend(Some(&ws)).expect("로컬 백엔드");
    assert_eq!(b.kind, BackendKind::Embedded);
    let jc_client::board::Endpoint::Unix(sock) = &b.conn.endpoint else {
        panic!("로컬 백엔드는 유닉스 소켓: {}", b.conn.endpoint);
    };
    assert!(sock.exists());

    // 보드 스냅숏을 실제로 받아 온다(백엔드 + 프론트엔드 연결 확인).
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut board = rt.block_on(b.conn.open()).expect("연결");
    rt.block_on(board.refresh()).unwrap();
    assert_eq!(board.snapshot().head_seq, 0);
    // 설정 화면의 Slack 칸 이름은 서버 프리셋에서 온다.
    let presets = rt.block_on(board.connector_presets()).unwrap();
    let slack = presets.iter().find(|p| p.preset == "slack").expect("slack");
    let keys: Vec<&str> = slack.fields.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["token", "team_id", "channel_id"]);

    // 이미 떠 있으면 새로 띄우지 않고 그 백엔드에 붙는다.
    let again = ensure_backend(Some(&ws)).unwrap();
    assert_eq!(again.kind, BackendKind::External);
    assert_eq!(again.conn, b.conn);

    // 살아 있는 백엔드는 다시 띄우지 않고, 외부 서버는 되살릴 대상이 아니다.
    assert!(b.alive.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(b.current(), BackendKind::Embedded);
    assert!(!b.revive(0).unwrap());
    assert!(!again.revive(0).unwrap());
    // 바깥 서버가 살아 있으면 몇 번을 못 붙었다 해도 로컬 백엔드를 또 띄우지 않는다.
    assert!(!again.revive(jc_client::local::TAKEOVER_MISSES).unwrap());
    // 앱을 닫을 때: 로컬 백엔드의 인스턴스를 멈춘다(지금은 없다). 외부 서버는 건드리지 않는다.
    let t = std::time::Duration::from_secs(5);
    assert_eq!(b.stop_instances(t).unwrap(), 0);
    assert_eq!(again.stop_instances(t).unwrap(), 0);
    // 폴더를 지우기 전에 로컬 백엔드를 닫는다.
    jc_client::local::stop_embedded(t);
}

#[test]
fn rejects_non_workspace_path() {
    let d = jc_core::testkit::TempRoot::new("jcn");
    assert!(ensure_backend(Some(d.path())).is_err());
}

/// TCP + 토큰으로 뜬 서버도 `server.json`으로 찾아 붙는다(예전엔 유닉스 소켓만 찾았다).
#[test]
fn attaches_to_tcp_server_from_server_json() {
    if std::env::var_os(jc_rpc::SOCKET_ENV).is_some_and(|v| !v.is_empty()) {
        return;
    }
    // 버려질 때 자기 폴더만 지운다.
    let tmp = jc_core::testkit::TempRoot::new("jct");
    let ws = tmp.to_path_buf();
    jc_core::Workspace::init(&ws, "tcp").unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let root = ws.clone();
    let server = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(jc_server::serve_until(
            root,
            jc_server::server::Bind::Tcp("127.0.0.1".into(), 0),
            jc_server::ServerConfig::default(),
            |_| {},
            async move {
                let _ = stop_rx.await;
            },
        ))
    });
    // 서버는 준비된 뒤 server.json을 쓴다.
    let sj = ws.join(jc_rpc::SERVER_JSON);
    let t0 = std::time::Instant::now();
    while !matches!(
        jc_rpc::Endpoint::from_server_json(&sj),
        Ok(Some(jc_rpc::Endpoint::Tcp { .. }))
    ) {
        assert!(t0.elapsed().as_secs() < 30, "TCP 서버가 준비되지 않았다");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let b = ensure_backend(Some(&ws)).expect("TCP 서버");
    assert_eq!(b.kind, BackendKind::External);
    assert!(matches!(b.conn.endpoint, jc_rpc::Endpoint::Tcp { .. }));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let board = rt.block_on(b.conn.open()).expect("토큰을 내고 붙는다");
    assert_eq!(board.snapshot().head_seq, 0);
    drop(board);
    let _ = stop_tx.send(());
    server.join().unwrap().unwrap();
}
