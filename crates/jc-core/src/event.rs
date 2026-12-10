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
    /// 이 사건을 일으킨 주체(`human:local`, `instance:w-1`, `system:timeout` …).
    /// 서버가 연결 정보로 찍는다. 본문의 `from` 같은 칸은 보내는 쪽 주장일 뿐이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NewEvent {
    pub topic: String,
    pub kind: String,
    pub body: serde_json::Value,
    pub actor: Option<String>,
}

impl NewEvent {
    pub fn new(topic: impl Into<String>, kind: impl Into<String>, body: serde_json::Value) -> Self {
        Self {
            topic: topic.into(),
            kind: kind.into(),
            body,
            actor: None,
        }
    }

    /// 주체를 붙인다(이미 있으면 그대로 둔다: 먼저 찍은 쪽이 더 구체적이다).
    pub fn with_actor(mut self, actor: impl Into<String>) -> Self {
        if self.actor.is_none() {
            self.actor = Some(actor.into());
        }
        self
    }
}

#[derive(Deserialize)]
struct LineHead<'a> {
    seq: u64,
    #[serde(borrow)]
    topic: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    kind: std::borrow::Cow<'a, str>,
}

/// 줄 머리만 빠르게 읽는다(색인 채우기·복구에서 본문 파싱을 미룬다).
pub fn parse_line_head(line: &str) -> anyhow::Result<(u64, String, String)> {
    let h: LineHead = serde_json::from_str(line)
        .map_err(|e| anyhow::anyhow!("bad journal line ({}): {e}", &line[..line.len().min(120)]))?;
    Ok((h.seq, h.topic.into_owned(), h.kind.into_owned()))
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
