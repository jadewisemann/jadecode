//! 줄인 투영(slim): 휴대폰처럼 좁은 연결에 보낼 때만 큰 본문을 줄인다. 일지는 그대로다.
//!
//! 줄인 본문에는 `_slim: true`가 붙고, 원본은 `events.get {seq}`로 받는다.
//! 안전한 승인에 필요한 칸(명령, 경로, 편집 미리보기)은 늘 남긴다.

use serde_json::{json, Value};

const OUTPUT_MAX: usize = 4096;
const CMD_MAX: usize = 2048;
const CMD_HEAD: usize = 300;
const EDIT_MAX: usize = 4096;

fn cut(s: &str, n: usize) -> (String, bool) {
    if s.len() <= n {
        return (s.to_string(), false);
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

fn path_of(input: &Value) -> Option<&str> {
    input["file_path"]
        .as_str()
        .or_else(|| input["path"].as_str())
        .or_else(|| input["notebook_path"].as_str())
}

/// 권한 결정에 필요한 입력만 남긴다.
fn slim_input(input: &Value) -> (Value, bool) {
    let mut out = json!({});
    let mut truncated = false;
    if let Some(c) = input["command"].as_str() {
        let (c, t) = cut(c, CMD_MAX);
        out["command"] = json!(c);
        truncated |= t;
    }
    if let Some(p) = path_of(input) {
        out["file_path"] = json!(p);
    }
    for k in [
        "old_string",
        "new_string",
        "content",
        "pattern",
        "url",
        "description",
    ] {
        if let Some(s) = input[k].as_str() {
            let (s, t) = cut(s, EDIT_MAX);
            out[k] = json!(s);
            truncated |= t;
        }
    }
    if out.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        let (s, t) = cut(&input.to_string(), CMD_MAX);
        out["raw"] = json!(s);
        truncated |= t;
    }
    (out, truncated)
}

/// 일지 이벤트(값) 하나를 줄인다. 바뀌었으면 `true`.
pub fn slim_event(ev: &mut Value) -> bool {
    let kind = ev["kind"].as_str().unwrap_or("").to_string();
    let seq = ev["seq"].clone();
    let body = &mut ev["body"];
    match kind.as_str() {
        "instance.tool_use" => {
            let input = body["input"].take();
            let bytes = input.to_string().len();
            let cmd = input["command"].as_str().map(|c| cut(c, CMD_HEAD).0);
            let mut slim = json!({"bytes": bytes, "full_seq": seq, "_slim": true});
            if let Some(c) = cmd {
                slim["cmd_head"] = json!(c);
            }
            if let Some(p) = path_of(&input) {
                slim["path"] = json!(p);
            }
            if let Some(d) = input["description"].as_str() {
                slim["description"] = json!(cut(d, CMD_HEAD).0);
            }
            if let Some(o) = body.as_object_mut() {
                o.remove("input");
                for (k, v) in slim.as_object().unwrap() {
                    o.insert(k.clone(), v.clone());
                }
            }
            true
        }
        "permission.requested" => {
            let (input, truncated) = slim_input(&body["input"]);
            body["input"] = input;
            body["truncated"] = json!(truncated);
            body["_slim"] = json!(true);
            true
        }
        "instance.output" => match body["text"].as_str() {
            Some(t) if t.len() > OUTPUT_MAX => {
                let (t, _) = cut(t, OUTPUT_MAX);
                body["text"] = json!(t);
                body["truncated"] = json!(true);
                body["_slim"] = json!(true);
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// 직렬화된 일지 줄을 줄인다(바뀔 것이 없으면 그대로 돌려준다).
pub fn slim_line(line: String) -> String {
    if !(line.contains("\"instance.tool_use\"")
        || line.contains("\"permission.requested\"")
        || line.contains("\"instance.output\""))
    {
        return line;
    }
    let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
        return line;
    };
    if slim_event(&mut v) {
        v.to_string()
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_use_keeps_only_a_summary() {
        let big = "x".repeat(100_000);
        let mut e = json!({"seq": 9, "kind": "instance.tool_use",
                           "body": {"instance": "w", "tool": "Write",
                                    "input": {"file_path": "src/a.rs", "content": big}}});
        assert!(slim_event(&mut e));
        let b = &e["body"];
        assert!(b.get("input").is_none());
        assert_eq!(b["path"], "src/a.rs");
        assert_eq!(b["full_seq"], 9);
        assert!(b["bytes"].as_u64().unwrap() > 100_000);
        assert_eq!(b["tool"], "Write");
    }

    #[test]
    fn permission_keeps_what_a_decision_needs() {
        let long = "가".repeat(3000);
        let mut e = json!({"seq": 1, "kind": "permission.requested",
                           "body": {"tool": "Bash", "mode": "ask_human",
                                    "input": {"command": long, "junk": [1, 2, 3]}}});
        slim_event(&mut e);
        let b = &e["body"];
        assert_eq!(b["truncated"], true);
        assert!(b["input"]["command"].as_str().unwrap().len() <= CMD_MAX);
        assert!(b["input"].get("junk").is_none());
        assert_eq!(b["mode"], "ask_human");
    }

    #[test]
    fn small_lines_pass_through() {
        let l = r#"{"seq":1,"kind":"msg.ask","body":{"question":"q"}}"#.to_string();
        assert_eq!(slim_line(l.clone()), l);
        let o = r#"{"seq":2,"kind":"instance.output","body":{"text":"hi"}}"#.to_string();
        assert_eq!(slim_line(o.clone()), o);
    }
}
