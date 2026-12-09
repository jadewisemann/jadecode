//! 비동기 클라이언트. 연결 하나에 요청을 여럿 보낼 수 있다.
//!
//! - 요청 id는 연결마다 1부터 늘어난다. 응답은 id로 맞춘다(다른 id는 건너뛴다).
//! - 호출 중에 온 알림(`id` 없는 프레임)은 줄에 쌓아 두고 `next_notification`이 돌려준다. 버리지 않는다.

use crate::endpoint::Endpoint;
use crate::error::ClientError;
use crate::timeout::{within, Timeout};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use jc_core::proto::method::m;
use jc_core::proto::params::{EventsSubscribeParams, EventsSubscribeResult};
use jc_core::proto::{error_text, Rpc, RpcError};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// 유닉스·TCP 스트림을 한 형으로 다룬다.
trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

type Ws = WebSocketStream<Box<dyn Io>>;

/// 서버 연결 하나.
pub struct Client {
    ws: Ws,
    endpoint: Endpoint,
    next_id: AtomicU64,
    notes: VecDeque<Value>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.endpoint)
            .field("buffered", &self.notes.len())
            .finish()
    }
}

impl Client {
    /// 붙는다. 한도는 `JADECODE_RPC_TIMEOUT`(붙기 + WebSocket 인사).
    pub async fn connect(ep: &Endpoint) -> Result<Self, ClientError> {
        Self::connect_within(ep, Timeout::from_env()).await
    }

    /// 한도를 정해 붙는다.
    pub async fn connect_within(ep: &Endpoint, t: Timeout) -> Result<Self, ClientError> {
        within(t, "connect", open(ep)).await
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// 호출 하나. 한도는 `Timeout::for_method`.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        self.call_within(method, params, Timeout::for_method(method))
            .await
    }

    /// 한도를 정해 부른다.
    pub async fn call_within(
        &mut self,
        method: &str,
        params: Value,
        t: Timeout,
    ) -> Result<Value, ClientError> {
        let frame = self.call_frame_within(method, params, t).await?;
        result_of(&frame)
    }

    /// 형이 정해진 호출. 인자·결과 형은 메서드 표(`proto::method::m`)에서 온다.
    pub async fn call_typed<P: Rpc>(
        &mut self,
        params: &P::Params,
    ) -> Result<P::Result, ClientError> {
        let name = P::METHOD.name();
        let p = serde_json::to_value(params)
            .map_err(|e| ClientError::Protocol(format!("{name}: params: {e}")))?;
        let v = self.call(name, p).await?;
        serde_json::from_value(v).map_err(|e| ClientError::Protocol(format!("{name}: result: {e}")))
    }

    /// 응답 프레임 글자 그대로(오류 응답도 `Ok`). 한도는 `Timeout::for_method`.
    pub async fn call_frame(&mut self, method: &str, params: Value) -> Result<String, ClientError> {
        self.call_frame_within(method, params, Timeout::for_method(method))
            .await
    }

    /// 한도를 정해 응답 프레임을 받는다.
    pub async fn call_frame_within(
        &mut self,
        method: &str,
        params: Value,
        t: Timeout,
    ) -> Result<String, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();
        within(t, method, self.exchange(id, req)).await
    }

    /// 이벤트 구독. 이후 알림은 `next_notification`으로 받는다.
    pub async fn subscribe(
        &mut self,
        params: &EventsSubscribeParams,
    ) -> Result<EventsSubscribeResult, ClientError> {
        self.call_typed::<m::EventsSubscribe>(params).await
    }

    /// 다음 알림. 쌓아 둔 것이 먼저이고, 없으면 올 때까지 기다린다(한도 없음).
    /// 짝 없는 응답(늦게 온 응답 등)은 건너뛴다.
    pub async fn next_notification(&mut self) -> Result<Value, ClientError> {
        if let Some(n) = self.notes.pop_front() {
            return Ok(n);
        }
        loop {
            match self.read_frame().await? {
                Frame::Note(v) => return Ok(v),
                Frame::Reply(..) | Frame::Other => continue,
            }
        }
    }

    /// 쌓아 둔 알림 하나(기다리지 않는다).
    pub fn buffered_notification(&mut self) -> Option<Value> {
        self.notes.pop_front()
    }

    /// 쌓아 둔 알림 수.
    pub fn buffered(&self) -> usize {
        self.notes.len()
    }

    /// 닫기 프레임을 보낸다(실패해도 그만).
    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }

    /// 보내기와 받기를 나눈다. 답을 기다리지 않고 요청을 잇달아 보내고(파이프라인) 답은 따로 읽을 때 쓴다
    /// (`rpc-stream`의 부하·크래시 시험). 프레임은 글자 그대로 오가고 id 맞추기·알림 쌓기는 하지 않는다.
    /// 이미 쌓아 둔 알림은 받는 쪽이 먼저 돌려준다.
    pub fn into_split(self) -> (FrameSink, FrameStream) {
        let (w, r) = self.ws.split();
        let pending = self.notes.into_iter().map(|v| v.to_string()).collect();
        (FrameSink { ws: w }, FrameStream { ws: r, pending })
    }

    /// 요청을 보내고 같은 id의 응답 프레임을 기다린다. 사이에 온 알림은 쌓는다.
    async fn exchange(&mut self, id: u64, req: String) -> Result<String, ClientError> {
        self.ws
            .send(Message::text(req))
            .await
            .map_err(|_| ClientError::Closed)?;
        loop {
            match self.read_frame().await? {
                Frame::Reply(got, text) if got == Some(id) => return Ok(text),
                Frame::Reply(..) | Frame::Other => continue,
                Frame::Note(v) => self.notes.push_back(v),
            }
        }
    }

    /// 프레임 하나를 읽어 나눈다.
    async fn read_frame(&mut self) -> Result<Frame, ClientError> {
        loop {
            let msg = match self.ws.next().await {
                None | Some(Err(_)) => return Err(ClientError::Closed),
                Some(Ok(m)) => m,
            };
            let text = match msg {
                Message::Text(t) => t.to_string(),
                Message::Close(_) => return Err(ClientError::Closed),
                _ => continue,
            };
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| ClientError::Protocol(format!("bad frame: {e}")))?;
            return Ok(match v.get("id") {
                Some(i) if !i.is_null() => Frame::Reply(i.as_u64(), text),
                _ if v.get("method").is_some() => Frame::Note(v),
                _ => Frame::Other,
            });
        }
    }
}

/// 나눈 연결의 보내는 쪽. 프레임 글자를 그대로 보낸다(id는 부르는 쪽이 정한다).
pub struct FrameSink {
    ws: SplitSink<Ws, Message>,
}

impl FrameSink {
    /// 프레임 하나를 보낸다. 끊겼으면 `Closed`.
    pub async fn send(&mut self, frame: String) -> Result<(), ClientError> {
        self.ws
            .send(Message::text(frame))
            .await
            .map_err(|_| ClientError::Closed)
    }

    /// 닫기 프레임을 보낸다(실패해도 그만).
    pub async fn close(mut self) {
        let _ = self.ws.close().await;
    }
}

/// 나눈 연결의 받는 쪽. 응답·알림·id가 null인 오류를 가리지 않고 글자 그대로 돌려준다.
pub struct FrameStream {
    ws: SplitStream<Ws>,
    pending: VecDeque<String>,
}

impl FrameStream {
    /// 다음 글자 프레임(한도 없음, 부르는 쪽이 `within` 등으로 감싼다). 끊기면 `Closed`.
    pub async fn next(&mut self) -> Result<String, ClientError> {
        if let Some(t) = self.pending.pop_front() {
            return Ok(t);
        }
        loop {
            match self.ws.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => {
                    return Err(ClientError::Closed)
                }
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(_)) => continue,
            }
        }
    }
}

enum Frame {
    /// 응답(`id`가 있다). 숫자가 아닌 id는 `None`.
    Reply(Option<u64>, String),
    /// 알림(`method`가 있고 `id`가 없다).
    Note(Value),
    /// 그 밖(id가 null인 오류 등). 건너뛴다.
    Other,
}

/// 응답 프레임에서 결과를 꺼낸다. 오류 응답은 `ClientError::Rpc`.
pub fn result_of(frame: &str) -> Result<Value, ClientError> {
    let v: Value = serde_json::from_str(frame)
        .map_err(|e| ClientError::Protocol(format!("bad frame: {e}")))?;
    if let Some(e) = v.get("error") {
        return Err(match serde_json::from_value::<RpcError>(e.clone()) {
            Ok(r) => ClientError::Rpc(r),
            // 모양이 어긋난 오류도 같은 한 줄로 알린다.
            Err(_) => ClientError::Protocol(error_text(e)),
        });
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

/// 스트림을 열고 WebSocket 인사를 한다.
async fn open(ep: &Endpoint) -> Result<Client, ClientError> {
    let fail = |e: std::io::Error| ClientError::Connect {
        endpoint: ep.to_string(),
        source: e,
    };
    let mut req = ep
        .ws_url()
        .into_client_request()
        .map_err(|e| fail(std::io::Error::other(e)))?;
    let stream: Box<dyn Io> = match ep {
        Endpoint::Unix(p) => Box::new(tokio::net::UnixStream::connect(p).await.map_err(fail)?),
        Endpoint::Tcp { addr, token } => {
            let v = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|e| fail(std::io::Error::other(e)))?;
            req.headers_mut().insert("Authorization", v);
            Box::new(
                tokio::net::TcpStream::connect(addr.as_str())
                    .await
                    .map_err(fail)?,
            )
        }
    };
    let (ws, _) = tokio_tungstenite::client_async(req, stream)
        .await
        .map_err(|e| fail(std::io::Error::other(e)))?;
    Ok(Client {
        ws,
        endpoint: ep.clone(),
        next_id: AtomicU64::new(1),
        notes: VecDeque::new(),
    })
}

/// 한 번 붙어 한 번 부르고 닫는다. 한도(`Timeout::for_method`)에 붙기·인사가 든다.
pub async fn call(ep: &Endpoint, method: &str, params: Value) -> Result<Value, ClientError> {
    let frame = call_frame(ep, method, params).await?;
    result_of(&frame)
}

/// `call`과 같고 응답 프레임 글자 그대로 돌려준다.
pub async fn call_frame(ep: &Endpoint, method: &str, params: Value) -> Result<String, ClientError> {
    call_frame_within(ep, method, params, Timeout::for_method(method)).await
}

/// 한도를 정해 한 번 부른다.
pub async fn call_frame_within(
    ep: &Endpoint,
    method: &str,
    params: Value,
    t: Timeout,
) -> Result<String, ClientError> {
    let (c, f) = within(t, method, async {
        let mut c = open(ep).await?;
        let f = c
            .call_frame_within(method, params, Timeout::Infinite)
            .await?;
        Ok((c, f))
    })
    .await?;
    // 답은 이미 받았다. 닫기가 늦어도 호출을 실패로 만들지 않는다.
    let _ = tokio::time::timeout(CLOSE_GRACE, c.close()).await;
    Ok(f)
}

/// 한 번 호출 뒤 닫기 프레임을 보내는 데 쓰는 시간.
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// 형이 정해진 한 번 호출.
pub async fn call_typed<P: Rpc>(
    ep: &Endpoint,
    params: &P::Params,
) -> Result<P::Result, ClientError> {
    let name = P::METHOD.name();
    let p = serde_json::to_value(params)
        .map_err(|e| ClientError::Protocol(format!("{name}: params: {e}")))?;
    let v = call(ep, name, p).await?;
    serde_json::from_value(v).map_err(|e| ClientError::Protocol(format!("{name}: result: {e}")))
}
