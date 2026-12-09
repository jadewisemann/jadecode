//! 상주 실행(C3)에 기대는 서버 동작: 같은 워크스페이스의 두 번째 서버는 깨끗이 물러나고,
//! 서비스로 뜬 서버는 `server.json`에 이름을 남긴다.

mod common;

use common::{Client, Opts, TestServer};
use jc_server::server::Bind;
use serde_json::{json, Value};

/// 서버는 받을 준비를 알린 뒤 `server.json`을 쓴다. 생길 때까지 기다려 읽는다.
fn server_json(h: &TestServer) -> Value {
    let p = h.root.join(jc_rpc::SERVER_JSON);
    let t0 = std::time::Instant::now();
    loop {
        if let Ok(t) = std::fs::read_to_string(&p) {
            return serde_json::from_str(&t).expect("server.json is json");
        }
        assert!(
            t0.elapsed() < common::START_WAIT,
            "server.json이 생기지 않았다"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn second_server_refuses_without_touching_the_first() {
    let mut first = Opts::new(&["implement"]);
    first.watch = false;
    let h = TestServer::start(first).await;
    let before = server_json(&h);
    assert!(before.get("service").is_none(), "{before}");

    // 같은 루트, 다른 소켓으로 두 번째 서버를 띄운다.
    let other = h.dir.join(".jadecode/second.sock");
    let r = jc_server::serve_until(
        h.dir.clone(),
        Bind::Unix(other.clone()),
        h.config.clone(),
        |_| panic!("두 번째 서버가 받을 준비를 했다"),
        std::future::pending::<()>(),
    )
    .await;
    let e = r.expect_err("두 번째 서버는 뜨지 않는다");
    assert!(
        e.downcast_ref::<jc_core::store::WriterLocked>().is_some(),
        "쓰기 잠금 오류로 가릴 수 있어야 한다: {e:#}"
    );
    // 첫 서버의 소켓·server.json은 그대로이고 계속 답한다.
    assert!(!other.exists());
    assert!(h.socket.exists());
    assert_eq!(server_json(&h), before);
    let mut c = h.client().await;
    let v = c.call("events.head", json!({})).await;
    assert!(v.get("result").is_some(), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn service_name_is_written_to_server_json() {
    let mut h = TestServer::init(Opts::new(&["implement"]));
    h.config.service = Some("jadecode-test-0123456789ab".into());
    h.launch().await;
    let v = server_json(&h);
    assert_eq!(v["service"], "jadecode-test-0123456789ab");
    assert_eq!(v["pid"], std::process::id());
    // 앱은 이 파일로 서버를 찾고 서비스인지 가린다.
    assert_eq!(
        jc_rpc::Endpoint::from_server_info(&v),
        Some(jc_rpc::Endpoint::Unix(h.socket.clone()))
    );
    let _ = Client::connect(h.endpoint()).await;
    h.stop().await;
    // 정상 종료하면 자기 server.json을 지운다.
    assert!(!h.root.join(jc_rpc::SERVER_JSON).exists());
}
