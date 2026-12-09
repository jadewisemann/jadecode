//! 응답 대기 한도. 붙기·WebSocket 인사도 이 한도 안에 든다.

use jc_core::proto::{method, Wait};
use std::time::Duration;

/// 한도를 정하는 환경 변수(초). 0이면 끝없이 기다린다.
pub const TIMEOUT_ENV: &str = "JADECODE_RPC_TIMEOUT";

/// 응답을 얼마나 기다리나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timeout {
    /// 이만큼 지나면 그만둔다.
    Total(Duration),
    /// 끝없이 기다린다.
    Infinite,
}

impl Timeout {
    /// 보통 한도.
    pub const DEFAULT: Duration = Duration::from_secs(30);
    /// 바깥 서비스를 부르는 메서드는 보통 한도의 몇 배를 기다리나.
    pub const LONG_FACTOR: u32 = 10;

    /// `JADECODE_RPC_TIMEOUT`(초). 0이면 끝없이, 없거나 못 읽으면 30초.
    pub fn from_env() -> Self {
        Self::parse(std::env::var(TIMEOUT_ENV).ok().as_deref())
            .unwrap_or(Self::Total(Self::DEFAULT))
    }

    /// 환경 변수 값을 읽는다. 없거나 숫자가 아니면 `None`.
    pub fn parse(v: Option<&str>) -> Option<Self> {
        match v.and_then(|s| s.trim().parse::<u64>().ok()) {
            Some(0) => Some(Self::Infinite),
            Some(n) => Some(Self::Total(Duration::from_secs(n))),
            None => None,
        }
    }

    /// 메서드 하나의 한도. 환경 변수를 분명히 정했으면 모든 메서드에 그 값을 쓴다.
    /// 정하지 않았을 때만 메서드 표의 기다림을 따른다(사람 1560초, 바깥 서비스 300초,
    /// 종료 조건 확인은 끝없이).
    pub fn for_method(method: &str) -> Self {
        Self::for_method_with(std::env::var(TIMEOUT_ENV).ok().as_deref(), method)
    }

    /// `for_method`에서 환경 변수 값을 인자로 받는다(시험용).
    pub fn for_method_with(env: Option<&str>, method: &str) -> Self {
        if let Some(t) = Self::parse(env) {
            return t;
        }
        Self::for_wait(
            method::spec(method)
                .map(|s| s.wait)
                .unwrap_or(Wait::Default),
        )
    }

    /// 환경 변수가 없을 때 기다림 종류의 한도.
    pub fn for_wait(w: Wait) -> Self {
        match w {
            Wait::Default => Self::Total(Self::DEFAULT),
            Wait::Long => Self::Total(Self::DEFAULT * Self::LONG_FACTOR),
            Wait::Human => Self::Total(Duration::from_secs(Wait::HUMAN_SECS)),
            // 종료 조건 명령은 서버가 명령마다 끊는다.
            Wait::Gate => Self::Infinite,
        }
    }

    /// 한도 시간(`Infinite`면 `None`).
    pub fn duration(&self) -> Option<Duration> {
        match self {
            Self::Total(d) => Some(*d),
            Self::Infinite => None,
        }
    }
}

/// 한도 안에 끝나게 한다. 넘으면 `ClientError::Timeout`.
pub(crate) async fn within<T>(
    t: Timeout,
    method: &str,
    fut: impl std::future::Future<Output = Result<T, crate::ClientError>>,
) -> Result<T, crate::ClientError> {
    match t {
        Timeout::Infinite => fut.await,
        Timeout::Total(d) => match tokio::time::timeout(d, fut).await {
            Ok(r) => r,
            Err(_) => Err(crate::ClientError::Timeout {
                method: method.to_string(),
                after: d,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_env_values() {
        assert_eq!(Timeout::parse(None), None);
        assert_eq!(Timeout::parse(Some("x")), None);
        assert_eq!(Timeout::parse(Some("0")), Some(Timeout::Infinite));
        assert_eq!(
            Timeout::parse(Some(" 7 ")),
            Some(Timeout::Total(Duration::from_secs(7)))
        );
    }

    #[test]
    fn method_waits_without_env() {
        assert_eq!(
            Timeout::for_method_with(None, "events.head"),
            Timeout::Total(Duration::from_secs(30))
        );
        assert_eq!(
            Timeout::for_method_with(None, "connectors.sync"),
            Timeout::Total(Duration::from_secs(300))
        );
        assert_eq!(
            Timeout::for_method_with(None, "permission.request"),
            Timeout::Total(Duration::from_secs(1560))
        );
        assert_eq!(
            Timeout::for_method_with(None, "card.advance"),
            Timeout::Infinite
        );
        assert_eq!(
            Timeout::for_method_with(None, "no.such"),
            Timeout::Total(Duration::from_secs(30))
        );
    }

    #[test]
    fn explicit_env_wins_for_every_method() {
        for m in [
            "events.head",
            "connectors.sync",
            "permission.request",
            "card.advance",
        ] {
            assert_eq!(
                Timeout::for_method_with(Some("5"), m),
                Timeout::Total(Duration::from_secs(5))
            );
            assert_eq!(Timeout::for_method_with(Some("0"), m), Timeout::Infinite);
        }
        // 못 읽는 값은 정하지 않은 것으로 본다.
        assert_eq!(
            Timeout::for_method_with(Some("soon"), "permission.request"),
            Timeout::Total(Duration::from_secs(1560))
        );
    }
}
