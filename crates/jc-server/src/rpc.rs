//! JSON-RPC 2.0 요청/응답 형태. 메서드 표와 오류 모양은 `jc_core::proto`에 있다.

use serde::Deserialize;
use serde_json::{json, Value};

pub use jc_core::proto::error::{codes as error_codes, RpcError as Error};
pub use jc_core::proto::method::Method;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

pub fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
}

pub fn err(id: &Value, e: Error) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":e}).to_string()
}

pub fn notify(method: &str, params: Value) -> String {
    json!({"jsonrpc":"2.0","method":method,"params":params}).to_string()
}

/// 외부 사이클(수집함·커넥터) 메서드인가. `ext_call`이 이름으로 처리한다.
pub fn is_ext(m: Method) -> bool {
    let n = m.name();
    n.starts_with("intake.") || n.starts_with("connectors.")
}

/// 외부 사이클 메서드 이름(표 순서).
pub fn ext_methods() -> Vec<&'static str> {
    Method::ALL
        .iter()
        .filter(|m| is_ext(**m))
        .map(|m| m.name())
        .collect()
}

/// 지원 메서드 이름(자기 서술·계약 테스트용). 표 순서 그대로다(`server.info`의 `methods`).
pub fn names() -> Vec<&'static str> {
    jc_core::proto::method::names()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_and_parse_are_a_bijection() {
        let names = names();
        // 이름마다 변형 하나, 변형마다 이름 하나(표에 넣고 이름 목록에서 빠지는 일이 없다).
        assert_eq!(names.len(), Method::ALL.len());
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
        for m in Method::ALL {
            assert_eq!(Method::parse(m.name()), Some(*m), "{m:?}");
            assert!(names.contains(&m.name()), "{m:?}");
        }
        for n in &names {
            assert_eq!(Method::parse(n).map(|m| m.name()), Some(*n));
        }
        assert!(Method::parse("nope").is_none());
    }

    #[test]
    fn ext_methods_are_the_last_thirteen() {
        let ext = ext_methods();
        assert_eq!(ext.len(), 13);
        assert_eq!(&names()[26..], ext.as_slice());
    }
}
