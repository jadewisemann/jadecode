//! 일지 한 줄과 새 이벤트.

use serde::{Deserialize, Serialize};

/// 일지에 쓰는 한 줄(`events.jsonl`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub ts: u64,
    pub topic: String,
    pub kind: String,
    pub body: serde_json::Value,
}

#[derive(Clone, Debug)]
pub struct NewEvent {
    pub topic: String,
    pub kind: String,
    pub body: serde_json::Value,
}

impl NewEvent {
    pub fn new(topic: impl Into<String>, kind: impl Into<String>, body: serde_json::Value) -> Self {
        Self {
            topic: topic.into(),
            kind: kind.into(),
            body,
        }
    }
}

#[derive(Deserialize)]
struct LineHead<'a> {
    seq: u64,
    #[serde(default)]
    ts: u64,
    #[serde(borrow)]
    topic: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    kind: std::borrow::Cow<'a, str>,
}

/// 줄 머리(seq·ts·topic·kind).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMeta {
    pub seq: u64,
    pub ts: u64,
    pub topic: String,
    pub kind: String,
}

/// 줄 머리만 빠르게 읽는다(색인 채우기·복구에서 본문 파싱을 미룬다).
pub fn parse_line_head(line: &str) -> anyhow::Result<(u64, String, String)> {
    let m = parse_line_meta(line)?;
    Ok((m.seq, m.topic, m.kind))
}

/// `parse_line_head`에 ts까지. 복구가 줄을 두 번 파싱하지 않게 한다.
pub fn parse_line_meta(line: &str) -> anyhow::Result<LineMeta> {
    let h: LineHead = serde_json::from_str(line)
        .map_err(|e| anyhow::anyhow!("bad journal line ({}): {e}", clip(line, 120)))?;
    Ok(LineMeta {
        seq: h.seq,
        ts: h.ts,
        topic: h.topic.into_owned(),
        kind: h.kind.into_owned(),
    })
}

/// 글자 경계에서 자른다(한글 본문을 바이트로 자르면 패닉한다).
fn clip(s: &str, max: usize) -> &str {
    let mut cut = s.len().min(max);
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_non_ascii_line_is_error_not_panic() {
        // 120바이트째가 '가' 가운데에 떨어진다.
        let line = format!("{{{}", "가".repeat(50));
        let e = parse_line_head(&line).unwrap_err().to_string();
        assert!(e.contains("bad journal line"), "{e}");
    }

    #[test]
    fn meta_reads_ts() {
        let m =
            parse_line_meta(r#"{"seq":3,"ts":42,"topic":"global","kind":"x","body":{}}"#).unwrap();
        assert_eq!((m.seq, m.ts), (3, 42));
        let m = parse_line_meta(r#"{"seq":4,"topic":"global","kind":"x"}"#).unwrap();
        assert_eq!(m.ts, 0);
    }
}
