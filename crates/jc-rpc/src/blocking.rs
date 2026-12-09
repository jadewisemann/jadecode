//! 동기 클라이언트. 런타임 밖(MCP 도구 스레드, CLI 동기 코드)에서 쓴다.
//!
//! 호출마다 연결을 하나 열고 닫는다(유닉스 소켓이라 값싸다). 오래 걸리는 호출
//! (`permission.request`)이 다른 호출을 막지 않는다. 런타임은 처음 부를 때 한 번 만든다.
//! 이미 tokio 런타임 안이면 비동기 `Client`나 `crate::call`을 쓴다(여기서 막으면 패닉).

use crate::client;
use crate::endpoint::Endpoint;
use crate::error::ClientError;
use crate::timeout::Timeout;
use jc_core::proto::Rpc;
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

/// 동기 호출용 클라이언트.
#[derive(Debug)]
pub struct BlockingClient {
    endpoint: Endpoint,
    rt: OnceLock<tokio::runtime::Runtime>,
}

impl BlockingClient {
    pub fn new(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            rt: OnceLock::new(),
        }
    }

    /// 워크스페이스의 서버(`Endpoint::discover`).
    pub fn discover(root: &Path) -> Self {
        Self::new(Endpoint::discover(root))
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// 호출 하나. 한도는 `Timeout::for_method`(붙기 포함).
    pub fn call(&self, method: &str, params: Value) -> Result<Value, ClientError> {
        let f = self.call_frame(method, params)?;
        client::result_of(&f)
    }

    /// 한도를 정해 부른다.
    pub fn call_within(
        &self,
        method: &str,
        params: Value,
        t: Timeout,
    ) -> Result<Value, ClientError> {
        let f = self.call_frame_within(method, params, t)?;
        client::result_of(&f)
    }

    /// 형이 정해진 호출.
    pub fn call_typed<P: Rpc>(&self, params: &P::Params) -> Result<P::Result, ClientError> {
        self.block_on(client::call_typed::<P>(&self.endpoint, params))
    }

    /// 응답 프레임 글자 그대로.
    pub fn call_frame(&self, method: &str, params: Value) -> Result<String, ClientError> {
        self.call_frame_within(method, params, Timeout::for_method(method))
    }

    pub fn call_frame_within(
        &self,
        method: &str,
        params: Value,
        t: Timeout,
    ) -> Result<String, ClientError> {
        self.block_on(client::call_frame_within(&self.endpoint, method, params, t))
    }

    fn block_on<T>(
        &self,
        fut: impl std::future::Future<Output = Result<T, ClientError>>,
    ) -> Result<T, ClientError> {
        let rt = match self.rt.get() {
            Some(rt) => rt,
            None => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| ClientError::Connect {
                        endpoint: self.endpoint.to_string(),
                        source: e,
                    })?;
                // 다른 스레드가 먼저 넣었으면 그것을 쓴다.
                let _ = self.rt.set(rt);
                self.rt.get().expect("runtime set")
            }
        };
        rt.block_on(fut)
    }
}
