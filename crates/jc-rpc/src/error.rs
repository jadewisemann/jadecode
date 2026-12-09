//! 클라이언트 오류. 서버 거절(`Rpc`)과 연결 문제를 나눠 둔다.

use jc_core::proto::{Reason, RpcError};
use std::time::Duration;

/// RPC 호출이 실패한 까닭.
#[derive(Debug)]
pub enum ClientError {
    /// 서버에 붙지 못했다(소켓 없음, 거절, WebSocket 인사 실패).
    Connect {
        endpoint: String,
        source: std::io::Error,
    },
    /// 한도 안에 답이 없었다. `after`는 한도 값이다.
    Timeout { method: String, after: Duration },
    /// 답을 받기 전에 연결이 끊겼다.
    Closed,
    /// 서버 프레임이 JSON-RPC 모양이 아니다(또는 결과 형이 맞지 않는다).
    Protocol(String),
    /// 서버가 오류로 답했다.
    Rpc(RpcError),
}

impl ClientError {
    /// 연결 자체가 문제인가(다시 붙어 볼 만한가). 시간 초과는 넣지 않는다.
    pub fn is_connection_lost(&self) -> bool {
        matches!(self, ClientError::Connect { .. } | ClientError::Closed)
    }

    /// 서버 거절의 `data.reason`.
    pub fn reason(&self) -> Option<Reason> {
        match self {
            ClientError::Rpc(e) => e.reason(),
            _ => None,
        }
    }

    /// 서버 오류 객체.
    pub fn rpc(&self) -> Option<&RpcError> {
        match self {
            ClientError::Rpc(e) => Some(e),
            _ => None,
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Connect { endpoint, source } => {
                write!(f, "서버에 붙을 수 없다({endpoint}): {source}")
            }
            ClientError::Timeout { method, after } => write!(
                f,
                "RPC 응답 시간 초과({}초, {method}). JADECODE_RPC_TIMEOUT 으로 늘릴 수 있다",
                after.as_secs()
            ),
            ClientError::Closed => f.write_str("connection closed before response"),
            ClientError::Protocol(s) => f.write_str(s),
            // `error_text`와 같은 한 줄.
            ClientError::Rpc(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ClientError::Connect { source, .. } => Some(source),
            ClientError::Rpc(e) => Some(e),
            _ => None,
        }
    }
}

impl From<RpcError> for ClientError {
    fn from(e: RpcError) -> Self {
        ClientError::Rpc(e)
    }
}
