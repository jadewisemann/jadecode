//! 받은 편지함: 사람의 답을 기다리는 권한 요청과 질문.
//!
//! 클라이언트마다 같은 규칙을 다시 짜지 않도록 서버가 일지에서 계산한다.
//! - 열린 권한: `permission.requested{mode:"ask_human"}` 중 같은 `request_seq`의
//!   `permission.resolved`가 아직 없는 것.
//! - 열린 질문: `msg.ask`·`msg.propose`·`msg.escalation`·`msg.error` 중 닫히지 않은 것.
//!   `msg.human{reply_to}`·`msg.dismissed{reply_to}`는 그 질문 하나를 닫는다.
//!   `reply_to` 없는 사람 말(`msg.human`·`msg.reply`·`msg.instruction`)과 카드 완료는
//!   그 주제의 질문을 모두 닫는다(예전 이벤트와 맞추는 규칙).

use jc_core::index;
use serde_json::{json, Value};
use std::path::Path;

/// 받은 편지함을 계산할 때 거슬러 보는 이벤트 수(관련 종류만 센다).
const WINDOW: i64 = 20_000;

const KINDS: &[&str] = &[
    "permission.requested",
    "permission.resolved",
    "msg.ask",
    "msg.propose",
    "msg.escalation",
    "msg.error",
    "msg.human",
    "msg.reply",
    "msg.instruction",
    "msg.dismissed",
    "card.status_changed",
];

/// 질문으로 보는 종류.
pub fn is_question(kind: &str) -> bool {
    matches!(
        kind,
        "msg.ask" | "msg.propose" | "msg.escalation" | "msg.error"
    )
}

fn cut(s: &str, n: usize) -> (String, bool) {
    if s.chars().count() <= n {
        return (s.to_string(), false);
    }
    (s.chars().take(n).collect::<String>() + "…", true)
}

fn topic_project(topic: &str) -> Option<String> {
    match topic.split('/').collect::<Vec<_>>().as_slice() {
        ["project", p, ..] => Some(p.to_string()),
        _ => None,
    }
}

fn topic_card(topic: &str) -> Option<String> {
    match topic.split('/').collect::<Vec<_>>().as_slice() {
        ["project", p, "card", c, ..] => Some(format!("work/{p}/{c}")),
        _ => None,
    }
}

fn speaker(body: &Value) -> Option<String> {
    body["actor"]["instance"]
        .as_str()
        .or_else(|| body["instance"].as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// 권한 요청 입력의 짧은 보기: 명령이면 명령, 파일이면 경로, 아니면 JSON 앞부분.
pub fn input_preview(tool: &str, input: &Value) -> (String, bool) {
    let s = input["command"]
        .as_str()
        .map(String::from)
        .or_else(|| {
            input["file_path"]
                .as_str()
                .or_else(|| input["path"].as_str())
                .map(|p| format!("{tool} {p}"))
        })
        .unwrap_or_else(|| input.to_string());
    cut(&s, 2000)
}

/// 일지 줄 하나를 받은 편지함 항목으로(질문이나 권한 요청이 아니면 `None`).
pub fn item_of(ev: &Value) -> Option<Value> {
    let kind = ev["kind"].as_str()?;
    let topic = ev["topic"].as_str().unwrap_or("");
    let body = &ev["body"];
    let (class, summary, tool, preview, truncated) = match kind {
        "permission.requested" => {
            let tool = body["tool"].as_str().unwrap_or("").to_string();
            let (p, t) = input_preview(&tool, &body["input"]);
            let (s, _) = cut(&format!("{tool}: {p}"), 200);
            ("permission", s, Some(tool), Some(p), t)
        }
        k if is_question(k) => {
            let text = body["question"]
                .as_str()
                .or_else(|| body["summary"].as_str())
                .or_else(|| body["message"].as_str())
                .or_else(|| body["text"].as_str())
                .unwrap_or("");
            let (s, _) = cut(text, 200);
            ("question", s, None, None, false)
        }
        _ => return None,
    };
    let options: Vec<Value> = body["options"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(String::from)
                        .or_else(|| v["label"].as_str().map(String::from))
                })
                .filter(|s| !s.trim().is_empty())
                .take(4)
                .map(Value::String)
                .collect()
        })
        .unwrap_or_default();
    let mut item = json!({
        "seq": ev["seq"],
        "class": class,
        "kind": kind,
        "topic": topic,
        "project": topic_project(topic),
        "card": topic_card(topic),
        "instance": speaker(body),
        "actor": ev.get("actor").cloned().unwrap_or(Value::Null),
        "created_ts": ev["ts"],
        "deadline_ts": body.get("deadline_ts").cloned().unwrap_or(Value::Null),
        "summary": summary,
        "options": options,
        "tool": tool,
        "input_preview": preview,
        "truncated": truncated,
    });
    // 완료 후 검토 질문(`review_return`)이면 표시를 단다(다른 항목에는 칸을 더하지 않는다).
    if body["review"].as_bool() == Some(true) {
        item["review"] = json!(true);
    }
    Some(item)
}

/// 이벤트들(오래된 것부터)을 거쳐 열린 항목을 돌려준다(오래된 것부터).
pub fn compute<'a>(events: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let mut open: Vec<&'a Value> = vec![];
    for e in events {
        let kind = e["kind"].as_str().unwrap_or("");
        let topic = e["topic"].as_str().unwrap_or("");
        let body = &e["body"];
        match kind {
            "permission.requested" => {
                if body["mode"].as_str() == Some("ask_human") {
                    open.push(e);
                }
            }
            "permission.resolved" => {
                let rs = body["request_seq"].as_u64();
                open.retain(|q| !(q["kind"] == "permission.requested" && q["seq"].as_u64() == rs));
            }
            k if is_question(k) => open.push(e),
            "msg.human" | "msg.reply" | "msg.instruction" | "msg.dismissed" => {
                match body["reply_to"].as_u64() {
                    Some(r) => open.retain(|q| q["seq"].as_u64() != Some(r)),
                    None if kind != "msg.dismissed" => open.retain(|q| {
                        !(q["topic"] == topic && is_question(q["kind"].as_str().unwrap_or("")))
                    }),
                    None => {}
                }
            }
            "card.status_changed" if body["to"].as_str() == Some("done") => {
                open.retain(|q| {
                    !(q["topic"] == topic && is_question(q["kind"].as_str().unwrap_or("")))
                });
            }
            _ => {}
        }
    }
    open.into_iter().filter_map(item_of).collect()
}

/// 색인이 아는 마지막 seq(승인된 것).
pub fn indexed_head(c: &rusqlite::Connection) -> u64 {
    c.query_row(
        "SELECT COALESCE((SELECT v FROM meta WHERE k='last_seq'),0)",
        [],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as u64
}

/// 일지에서 받은 편지함을 읽는다. `(항목들, 계산한 head)`.
pub fn list(root: &Path, project: Option<&str>) -> anyhow::Result<(Vec<Value>, u64)> {
    let c = index::open_index_ro(root)?;
    let head = indexed_head(&c);
    let marks = vec!["?"; KINDS.len()].join(",");
    let sql = format!(
        "SELECT line FROM (SELECT seq, line FROM events WHERE seq <= ?1 AND kind IN ({marks}) \
         ORDER BY seq DESC LIMIT {WINDOW}) ORDER BY seq"
    );
    let mut st = c.prepare(&sql)?;
    let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(head as i64)];
    for k in KINDS {
        p.push(Box::new(k.to_string()));
    }
    let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
    let evs: Vec<Value> = st
        .query_map(pr.as_slice(), |r| r.get::<_, String>(0))?
        .filter_map(|l| l.ok())
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect();
    let mut items = compute(&evs);
    // 검토 표시는 깃발이 켜져 있을 때만 단다(꺼져 있으면 여느 질문과 같다).
    if !crate::features::is_on(root, jc_core::features::ids::REVIEW_RETURN) {
        for i in &mut items {
            if let Some(m) = i.as_object_mut() {
                m.remove("review");
            }
        }
    }
    if let Some(p) = project {
        items.retain(|i| i["project"].as_str() == Some(p));
    }
    Ok((items, head))
}

/// seq 하나의 일지 줄.
pub fn event_at(root: &Path, seq: u64) -> anyhow::Result<Option<Value>> {
    let c = index::open_index_ro(root)?;
    let line: Option<String> = c
        .query_row(
            "SELECT line FROM events WHERE seq = ?1",
            [seq as i64],
            |r| r.get(0),
        )
        .ok();
    Ok(line.and_then(|l| serde_json::from_str(&l).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: u64, topic: &str, kind: &str, body: Value) -> Value {
        json!({"seq": seq, "ts": seq * 10, "topic": topic, "kind": kind, "body": body})
    }

    #[test]
    fn questions_and_permissions_open_and_close() {
        let c = "project/p/card/c1";
        let evs = vec![
            ev(
                1,
                c,
                "msg.ask",
                json!({"question": "A?", "options": ["예", "아니오"]}),
            ),
            ev(2, c, "msg.ask", json!({"question": "B?"})),
            ev(
                3,
                c,
                "permission.requested",
                json!({"mode": "ask_human", "tool": "Bash", "input": {"command": "cargo test"}, "instance": "w-1"}),
            ),
            ev(
                4,
                c,
                "permission.requested",
                json!({"mode": "auto_allow", "tool": "Read"}),
            ),
            ev(5, c, "msg.human", json!({"text": "A", "reply_to": 1})),
            ev(6, "project/p", "msg.escalation", json!({"summary": "help"})),
        ];
        let open = compute(&evs);
        let seqs: Vec<u64> = open.iter().map(|i| i["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![2, 3, 6]);
        assert_eq!(open[1]["class"], "permission");
        assert_eq!(open[1]["summary"], "Bash: cargo test");
        assert_eq!(open[1]["card"], "work/p/c1");
        assert_eq!(open[2]["project"], "p");

        let mut more = evs.clone();
        more.push(ev(7, c, "permission.resolved", json!({"request_seq": 3})));
        more.push(ev(8, "project/p", "msg.dismissed", json!({"reply_to": 6})));
        more.push(ev(9, c, "msg.human", json!({"text": "all"})));
        assert!(compute(&more).is_empty());
    }

    #[test]
    fn done_card_closes_its_questions() {
        let c = "project/p/card/c1";
        let evs = vec![
            ev(1, c, "msg.error", json!({"message": "boom"})),
            ev(2, c, "card.status_changed", json!({"to": "done"})),
        ];
        assert!(compute(&evs).is_empty());
    }
}
