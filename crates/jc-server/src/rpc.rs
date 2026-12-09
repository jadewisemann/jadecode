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

/// 받은 줄 하나를 요청으로 읽는다. 안 되면 돌려줄 id와 오류를 준다.
/// - JSON이 아니다: `PARSE`(-32700), id는 null(읽지 못했으므로).
/// - JSON이지만 요청 모양이 아니다(객체가 아님, `jsonrpc`가 "2.0"이 아님, `method` 문자열이 없음):
///   `INVALID_REQUEST`(-32600), id는 보낸 그대로.
///
/// 오류 쪽은 상자에 담는다(`Value`가 큰 빌드에서도 `Result`가 커지지 않게).
pub fn parse_request(text: &str) -> Result<Request, Box<(Value, Error)>> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| Box::new((Value::Null, Error::new(error_codes::PARSE, e.to_string()))))?;
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    let bad = |m: &str| Box::new((id.clone(), Error::new(error_codes::INVALID_REQUEST, m)));
    let Value::Object(mut o) = v else {
        return Err(bad("request must be a JSON object"));
    };
    if o.get("jsonrpc").and_then(|j| j.as_str()) != Some("2.0") {
        return Err(bad("jsonrpc must be \"2.0\""));
    }
    let Some(Value::String(method)) = o.remove("method") else {
        return Err(bad("method required"));
    };
    Ok(Request {
        jsonrpc: "2.0".into(),
        id,
        method,
        params: o.remove("params").unwrap_or(Value::Null),
    })
}

pub fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
}

pub fn err(id: &Value, e: Error) -> String {
    json!({"jsonrpc":"2.0","id":id,"error":e}).to_string()
}

/// 알림 틀. `params`는 이미 JSON인 글이다: 일지 줄을 다시 쓰지 않고 그대로 붙여
/// 구독자가 일지와 같은 바이트를 받는다.
pub fn notify(method: &str, params: &str) -> String {
    let method = Value::from(method);
    format!(r#"{{"jsonrpc":"2.0","method":{method},"params":{params}}}"#)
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
    fn event_notification_bytes_are_unchanged() {
        let line = r#"{"seq":7,"ts":1,"topic":"global","kind":"msg","body":{"z":1,"a":[2]}}"#;
        let sid = 3u64;
        // 예전 `subscription`이 손으로 짜던 모양 그대로.
        let old = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"events.event\",\"params\":{{\"subscription\":{sid},\"event\":{line}}}}}"
        );
        let params = format!(r#"{{"subscription":{sid},"event":{line}}}"#);
        assert_eq!(notify(jc_core::proto::method::EVENTS_EVENT, &params), old);
        let v: Value = serde_json::from_str(&old).unwrap();
        assert_eq!(v["params"]["event"]["body"]["z"], 1);
    }

    #[test]
    fn request_shape_is_checked() {
        let r = parse_request(r#"{"jsonrpc":"2.0","id":3,"method":"events.head"}"#).unwrap();
        assert_eq!(
            (r.id, r.method.as_str(), r.params),
            (json!(3), "events.head", Value::Null)
        );
        let (id, e) = *parse_request("{nope").unwrap_err();
        assert_eq!((id, e.code), (Value::Null, error_codes::PARSE));
        for (text, want) in [
            (r#"{"jsonrpc":"2.0","id":7}"#, json!(7)),
            (r#"{"jsonrpc":"2.0","id":"a","method":5}"#, json!("a")),
            (r#"{"id":8,"method":"events.head"}"#, json!(8)),
            (
                r#"{"jsonrpc":"1.0","id":9,"method":"events.head"}"#,
                json!(9),
            ),
            (
                r#"[{"jsonrpc":"2.0","id":1,"method":"events.head"}]"#,
                Value::Null,
            ),
            ("3", Value::Null),
        ] {
            let (id, e) = *parse_request(text).unwrap_err();
            assert_eq!(e.code, error_codes::INVALID_REQUEST, "{text}");
            assert_eq!(id, want, "{text}");
        }
    }
}
