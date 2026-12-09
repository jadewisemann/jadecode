//! 예전 호출 모양(`call`·`call_async`·`error_text`)을 `jc_rpc` 위에 남겨 둔 얇은 층.
//!
//! 호출마다 연결을 하나 열고 닫는다. 응답 한도는 `Timeout::for_method`다
//! (`JADECODE_RPC_TIMEOUT`, 없으면 보통 30초, `permission.request`는 1560초).
//! 붙기·WebSocket 인사도 한도 안에 든다. 답하지 않는 서버에 끝없이 매달리지 않는다.

use anyhow::Result;
use jc_rpc::{BlockingClient, Endpoint, Timeout};
use serde_json::Value;
use std::path::Path;

pub use jc_rpc::error_text;

/// 한 번의 호출. 런타임 밖에서 쓴다.
pub fn call(socket: &Path, method: &str, params: Value) -> Result<Value> {
    call_within(socket, method, params, Timeout::for_method(method))
}

/// 이미 런타임 안이면 이걸 쓴다.
pub async fn call_async(socket: &Path, method: &str, params: Value) -> Result<Value> {
    call_async_within(socket, method, params, Timeout::for_method(method)).await
}

/// 한도를 정해 부른다.
fn call_within(socket: &Path, method: &str, params: Value, t: Timeout) -> Result<Value> {
    Ok(BlockingClient::new(Endpoint::unix(socket)).call_within(method, params, t)?)
}

async fn call_async_within(
    socket: &Path,
    method: &str,
    params: Value,
    t: Timeout,
) -> Result<Value> {
    let f = jc_rpc::call_frame_within(&Endpoint::unix(socket), method, params, t).await?;
    Ok(jc_rpc::result_of(&f)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use jc_core::testkit::TempRoot;
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use tokio_tungstenite::tungstenite::Message;

    /// 서버가 어떻게 굴까.
    #[derive(Clone, Copy)]
    enum Mode {
        /// 연결만 받고 아무것도 하지 않는다(WebSocket 인사도 없다).
        Mute,
        /// 인사하고 요청을 읽지만 답하지 않는다.
        Silent,
        /// `card.advance`를 단계 조건 미충족으로 거절한다.
        RefuseExit,
    }

    fn server(mode: Mode) -> (TempRoot, PathBuf) {
        let root = TempRoot::new("jcrpcc");
        let sock = root.path().join("s.sock");
        let (tx, rx) = std::sync::mpsc::channel();
        let s2 = sock.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let lis = tokio::net::UnixListener::bind(&s2).unwrap();
                tx.send(()).unwrap();
                // 닫지 않고 쥐고 있는다(닫으면 클라이언트가 바로 끊김을 본다).
                let (mut socks, mut wss) = (vec![], vec![]);
                loop {
                    let (st, _) = lis.accept().await.unwrap();
                    if let Mode::Mute = mode {
                        socks.push(st);
                        continue;
                    }
                    let mut ws = tokio_tungstenite::accept_async(st).await.unwrap();
                    let Some(Ok(Message::Text(t))) = ws.next().await else {
                        continue;
                    };
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if let Mode::Silent = mode {
                        wss.push(ws);
                        continue;
                    }
                    let resp = json!({"jsonrpc":"2.0","id":v["id"],"error":{
                        "code":4000,
                        "message":"exit conditions of stage implement are not met",
                        "data":{"reason":"exit_unmet"}}});
                    let _ = ws.send(Message::text(resp.to_string())).await;
                }
            });
        });
        rx.recv().unwrap();
        (root, sock)
    }

    const BUDGET: Duration = Duration::from_secs(1);

    /// 연결을 받고 답하지 않는 서버에도 한도 안에 시간 초과로 끝난다(예전엔 끝없이 기다렸다).
    #[test]
    fn silent_server_times_out() {
        for mode in [Mode::Mute, Mode::Silent] {
            let (_root, sock) = server(mode);
            let t0 = Instant::now();
            let e = call_within(
                &sock,
                "card.get",
                json!({"card": "c"}),
                Timeout::Total(BUDGET),
            )
            .unwrap_err();
            assert!(t0.elapsed() < BUDGET * 5, "{:?}", t0.elapsed());
            assert!(e.to_string().contains("시간 초과"), "{e}");
        }
    }

    #[test]
    fn silent_server_times_out_async() {
        let (_root, sock) = server(Mode::Silent);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let t0 = Instant::now();
        let e = rt
            .block_on(call_async_within(
                &sock,
                "card.get",
                json!({"card": "c"}),
                Timeout::Total(BUDGET),
            ))
            .unwrap_err();
        assert!(t0.elapsed() < BUDGET * 5, "{:?}", t0.elapsed());
        assert!(e.to_string().contains("시간 초과"), "{e}");
    }

    /// 거절 이유가 오류 글에 남는다(e2e `expect_error = "exit_unmet"`이 이것을 본다).
    #[test]
    fn refusal_keeps_the_reason_suffix() {
        let (_root, sock) = server(Mode::RefuseExit);
        let e = call(&sock, "card.advance", json!({"card": "c"})).unwrap_err();
        assert_eq!(
            e.to_string(),
            "4000: exit conditions of stage implement are not met (exit_unmet)"
        );
    }

    /// 서버가 없으면 바로 붙기 오류다.
    #[test]
    fn missing_server_is_a_connect_error() {
        let root = TempRoot::new("jcrpcc");
        let e = call(&root.path().join("none.sock"), "card.get", json!({})).unwrap_err();
        assert!(e.to_string().contains("서버에 붙을 수 없다"), "{e}");
    }
}
