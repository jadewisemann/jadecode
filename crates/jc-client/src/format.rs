//! 화면에 쓰는 작은 서식 도구. UI와 분리해 테스트한다.

use crate::board::{EventRow, Instance};
use jc_core::proto::{kind, CardStatus};

/// 단계 이름을 화면용으로(영문 키 → 한국어 라벨, 모르면 그대로).
pub fn stage_label(s: &str) -> String {
    match s {
        "refine" | "구체화" => "구체화".into(),
        "implement" | "구현" => "구현".into(),
        "verify" | "검증" => "검증".into(),
        "pr" | "PR" => "PR".into(),
        "report" | "보고" => "보고".into(),
        "done" | "완료" => "완료".into(),
        other => other.to_string(),
    }
}

/// 상태 배지(아이콘 + 색 키). 색은 UI가 정한다.
pub fn status_badge(s: &str) -> (&'static str, &'static str) {
    match CardStatus::parse(s) {
        Some(CardStatus::Working) => ("●", "working"),
        Some(CardStatus::Blocked) => ("■", "blocked"),
        Some(CardStatus::WaitingHuman) => ("◐", "waiting"),
        Some(CardStatus::Done) => ("✓", "done"),
        Some(CardStatus::Failed) => ("✕", "failed"),
        Some(CardStatus::Idle) | None => ("○", "idle"),
    }
}

/// 인스턴스(봇 프로세스) 상태 이름. 모르는 값은 그대로 쓴다.
pub fn instance_state_label(s: &str) -> String {
    use jc_core::proto::InstanceState as S;
    match S::parse(s) {
        Some(S::Starting) => "띄우는 중".into(),
        Some(S::Idle) => "쉬는 중".into(),
        Some(S::Busy) => "일하는 중".into(),
        Some(S::Exited) => "끝남".into(),
        None => s.to_string(),
    }
}

/// 상태 이름. 카드 상태가 아니면(인스턴스 상태 `busy` 등) 그대로 쓴다.
/// 인스턴스 상태는 [`instance_state_label`]을 쓴다.
/// 목록 알약(`ui::status_pill`)은 사람 대기를 "확인 필요"로 쓴다. 두 문구는 일부러 그대로 둔다.
pub fn status_label(s: &str) -> String {
    match CardStatus::parse(s) {
        Some(CardStatus::Working) => "작업 중".into(),
        Some(CardStatus::Blocked) => "막힘".into(),
        Some(CardStatus::WaitingHuman) => "사람 대기".into(),
        Some(CardStatus::Done) => "끝남".into(),
        Some(CardStatus::Failed) => "실패".into(),
        Some(CardStatus::Idle) => "대기".into(),
        None => s.to_string(),
    }
}

pub fn agent_label(a: &str) -> String {
    match a {
        "claude" => "Claude Code".into(),
        "opencode" => "OpenCode".into(),
        "omp" => "omp".into(),
        "pi" => "pi".into(),
        "codex" => "Codex".into(),
        "acp" => "ACP 에이전트".into(),
        other => other.to_string(),
    }
}

/// 설치되지 않은 에이전트의 안내 한 줄.
pub fn agent_install_hint(a: &str) -> String {
    match a {
        "claude" => "npm i -g @anthropic-ai/claude-code 로 설치합니다".into(),
        "opencode" => "npm i -g opencode-ai 로 설치합니다".into(),
        "codex" => "npm i -g @agentclientprotocol/codex-acp 로 설치합니다".into(),
        _ => "PATH에서 실행 파일을 찾지 못했습니다".into(),
    }
}

/// 봇이 쓰는 에이전트 이름. 봇 정의에 화면 이름(`agent_name`)이 있으면 그것을 쓴다.
pub fn bot_agent_label(agent: &str, agent_name: &str) -> String {
    if agent_name.trim().is_empty() {
        agent_label(agent)
    } else {
        agent_name.trim().to_string()
    }
}

/// 일반 ACP 봇 줄의 아랫줄: 어느 봇이 어떤 명령으로 띄우는지. 없으면 그 까닭을 앞에 둔다.
pub fn acp_row_detail(bot: &str, command: &str, installed: bool) -> String {
    let cmd = if command.is_empty() {
        "명령 없음".to_string()
    } else {
        command.to_string()
    };
    if installed {
        format!("봇 {bot} · {cmd}")
    } else {
        format!("실행 파일을 찾지 못했습니다 · 봇 {bot} · {cmd}")
    }
}

/// `--version` 출력에서 버전 번호만(`2.0.5 (Claude Code)` → `2.0.5`, `opencode v0.3.1` → `0.3.1`).
/// 숫자로 시작하는 낱말이 없으면 첫 줄 그대로.
pub fn agent_version(raw: &str) -> String {
    let line = raw.lines().next().unwrap_or("").trim();
    line.split_whitespace()
        .map(|w| w.trim_start_matches('v'))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(line)
        .to_string()
}

/// 봇 모델 이름. 소문자 별칭은 첫 글자를 대문자로, 전체 모델 ID는 그대로.
pub fn model_label(m: &str) -> String {
    let m = m.trim();
    let mut cs = m.chars();
    match cs.next() {
        Some(c) if m.bytes().all(|b| b.is_ascii_lowercase()) => {
            c.to_ascii_uppercase().to_string() + cs.as_str()
        }
        _ => m.to_string(),
    }
}

/// 들어온 일의 출처 이름(`memo` → 메모). 사람이 붙인 커넥터 이름은 그대로 쓴다.
pub fn source_label(s: &str) -> String {
    match s {
        "memo" => "메모".into(),
        "github" => "GitHub".into(),
        "email" => "메일".into(),
        "slack" => "Slack".into(),
        other => other.to_string(),
    }
}

/// 들어온 일의 출처 한 줄(`메모`, `Slack · 김하늘`). 커넥터가 있으면 커넥터 이름을 쓰고,
/// 보낸 이가 비었거나 `나`면 출처만 쓴다.
pub fn intake_source_line(source: &str, connector: &str, from: &str) -> String {
    let src = source_label(if connector.is_empty() {
        source
    } else {
        connector
    });
    if from.is_empty() || from == "나" {
        src
    } else {
        format!("{src} · {from}")
    }
}

/// 커넥터 프리셋 이름(`custom` → 서버가 준 이름표). 목록에 없으면 코드 그대로.
pub fn preset_label(preset: &str, presets: &[crate::board::PresetInfo]) -> String {
    presets
        .iter()
        .find(|p| p.preset == preset && !p.label.is_empty())
        .map(|p| p.label.clone())
        .unwrap_or_else(|| source_label(preset))
}

/// 인스턴스 한 줄(상태·에이전트·턴).
pub fn instance_line(i: &Instance) -> String {
    format!(
        "{} {} · {}턴",
        agent_label(&i.agent),
        instance_state_label(&i.state),
        i.turns
    )
}

/// 이벤트 한 줄(대화 목록).
pub fn event_line(e: &EventRow) -> (String, String) {
    let who = e.body["actor"]["instance"].as_str().unwrap_or("");
    // 이름표는 등록부에서. 이름표가 없는 종류는 종류 이름 그대로.
    let kind = kind::label(&e.kind).unwrap_or(&e.kind).to_string();
    let text = e.body["summary"]
        .as_str()
        .or_else(|| e.body["question"].as_str())
        .or_else(|| e.body["text"].as_str())
        .or_else(|| e.body["message"].as_str())
        .unwrap_or("")
        .to_string();
    let head = if who.is_empty() {
        kind
    } else {
        format!("{kind} · {who}")
    };
    (head, text)
}

/// 초 → 사람이 읽는 시간.
pub fn ago(now_ms: u64, ts_ms: u64) -> String {
    if ts_ms == 0 || now_ms <= ts_ms {
        return "방금".into();
    }
    let s = (now_ms - ts_ms) / 1000;
    match s {
        0..=9 => "방금".into(),
        10..=59 => format!("{s}초 전"),
        60..=3599 => format!("{}분 전", s / 60),
        3600..=86399 => format!("{}시간 전", s / 3600),
        _ => format!("{}일 전", s / 86400),
    }
}

/// jadecode MCP 도구 이름에서 앞머리(`mcp__jadecode__`, pi의 `jadecode_`)를 뗀다.
pub fn tool_name(tool: &str) -> &str {
    tool.strip_prefix("mcp__jadecode__")
        .or_else(|| tool.strip_prefix("jadecode_"))
        .unwrap_or(tool)
}

/// 도구 이름을 한국어 동작으로. 에이전트마다 이름 꼴이 달라 대소문자를 가리지 않는다.
/// 다른 MCP 서버의 도구는 `서버/도구`, 모르는 이름은 그대로.
pub fn tool_label(tool: &str) -> String {
    let name = tool_name(tool);
    let label = match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" | "local_shell" | "exec_command" => "명령 실행",
        "read" | "read_file" | "view" => "파일 읽기",
        "write" | "write_file" => "파일 쓰기",
        "edit" | "multiedit" | "str_replace" | "apply_patch" | "patch" => "파일 고치기",
        "glob" | "find" => "파일 찾기",
        "ls" | "list" => "폴더 보기",
        "grep" | "search" => "내용 찾기",
        "webfetch" | "fetch" => "웹 페이지 읽기",
        "websearch" => "웹 검색",
        "todowrite" | "todoread" | "update_plan" => "할 일 정리",
        "task" | "agent" => "하위 작업",
        "notebookedit" => "노트북 고치기",
        // jadecode 도구(`jc-mcp/src/tools.rs`).
        "report" => "보고",
        "ask" => "질문",
        "propose" => "제안",
        "error" => "오류 알림",
        "read_card" => "카드 읽기",
        "permission" => "권한 묻기",
        "ack" => "받음 알림",
        "send" => "메시지 보내기",
        "reply" => "답하기",
        "escalate" => "사람에게 넘기기",
        "card_add" => "카드 만들기",
        "card_advance" => "다음 단계로",
        "instance_start" => "봇 붙이기",
        "intake_list" => "수집함 보기",
        "intake_get" => "수집 항목 읽기",
        "intake_triage" => "수집 항목 분류",
        "read_event" => "일지 읽기",
        _ => {
            return match name.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
                Some((server, t)) => format!("{server}/{t}"),
                None => name.to_string(),
            }
        }
    };
    label.to_string()
}

/// 권한 요청 한 줄(무엇을 승인하는지): `명령 실행 · npm test`.
pub fn permission_line(e: &EventRow) -> String {
    let tool = tool_label(e.body["tool"].as_str().unwrap_or(""));
    let input = &e.body["input"];
    let detail = input["command"]
        .as_str()
        .or_else(|| input["title"].as_str())
        .or_else(|| input["file_path"].as_str())
        .unwrap_or("")
        .trim();
    match (tool.is_empty(), detail.is_empty()) {
        (true, true) => "권한 요청".into(),
        (true, false) => detail.to_string(),
        (false, true) => tool,
        (false, false) => format!("{tool} · {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels() {
        assert_eq!(stage_label("implement"), "구현");
        assert_eq!(stage_label("custom"), "custom");
        assert_eq!(status_label("waiting_human"), "사람 대기");
        assert_eq!(agent_label("opencode"), "OpenCode");
        assert_eq!(agent_label("codex"), "Codex");
        assert_eq!(agent_label("acp"), "ACP 에이전트");
        assert_eq!(
            agent_install_hint("codex"),
            "npm i -g @agentclientprotocol/codex-acp 로 설치합니다"
        );
        assert_eq!(
            agent_install_hint("omp"),
            "PATH에서 실행 파일을 찾지 못했습니다"
        );
        assert_eq!(bot_agent_label("acp", "Gemini CLI"), "Gemini CLI");
        assert_eq!(bot_agent_label("acp", " "), "ACP 에이전트");
        assert_eq!(bot_agent_label("codex", ""), "Codex");
        assert_eq!(
            acp_row_detail("gem", "gemini --experimental-acp", true),
            "봇 gem · gemini --experimental-acp"
        );
        assert_eq!(
            acp_row_detail("x", "", false),
            "실행 파일을 찾지 못했습니다 · 봇 x · 명령 없음"
        );
        assert_eq!(status_badge("blocked").0, "■");
        assert_eq!(status_badge("unknown").1, "idle");
        // 카드 상태가 아닌 값(인스턴스 상태)은 그대로.
        assert_eq!(status_label("busy"), "busy");
        assert_eq!(status_label("idle"), "대기");
        // 인스턴스 상태는 따로.
        assert_eq!(instance_state_label("starting"), "띄우는 중");
        assert_eq!(instance_state_label("idle"), "쉬는 중");
        assert_eq!(instance_state_label("busy"), "일하는 중");
        assert_eq!(instance_state_label("exited"), "끝남");
        assert_eq!(instance_state_label("zombie"), "zombie");
    }

    #[test]
    fn sources_read_in_korean() {
        assert_eq!(source_label("memo"), "메모");
        assert_eq!(source_label("github"), "GitHub");
        assert_eq!(source_label("email"), "메일");
        assert_eq!(source_label("slack"), "Slack");
        assert_eq!(source_label("team-ops"), "team-ops");
        assert_eq!(intake_source_line("memo", "", "나"), "메모");
        assert_eq!(intake_source_line("memo", "", ""), "메모");
        assert_eq!(intake_source_line("slack", "", "김하늘"), "Slack · 김하늘");
        assert_eq!(
            intake_source_line("mcp", "team-ops", "octocat"),
            "team-ops · octocat"
        );
        assert_eq!(
            intake_source_line("github", "", "octocat"),
            "GitHub · octocat"
        );
        let presets = vec![
            crate::board::PresetInfo {
                preset: "custom".into(),
                label: "MCP 서버 직접 설정".into(),
                fields: vec![],
            },
            crate::board::PresetInfo {
                preset: "odd".into(),
                label: String::new(),
                fields: vec![],
            },
        ];
        assert_eq!(preset_label("custom", &presets), "MCP 서버 직접 설정");
        assert_eq!(preset_label("slack", &presets), "Slack");
        assert_eq!(preset_label("odd", &presets), "odd");
        assert_eq!(preset_label("custom", &[]), "custom");
    }

    #[test]
    fn instance_line_shape() {
        let i = Instance {
            id: "i1".into(),
            role: "worker".into(),
            agent: "omp".into(),
            state: "busy".into(),
            bot: "worker".into(),
            card: Some("work/p/c".into()),
            project: "p".into(),
            turns: 2,
        };
        assert_eq!(instance_line(&i), "omp 일하는 중 · 2턴");
    }

    #[test]
    fn event_lines() {
        let e = EventRow {
            seq: 5,
            ts: 0,
            topic: "t".into(),
            kind: "msg.report_done".into(),
            body: json!({"summary":"끝났다","actor":{"instance":"w-1"}}),
        };
        let (head, text) = event_line(&e);
        assert_eq!(head, "완료 보고 · w-1");
        assert_eq!(text, "끝났다");
    }

    #[test]
    fn permission_text() {
        let e = EventRow {
            seq: 42,
            ts: 0,
            topic: "t".into(),
            kind: "permission.requested".into(),
            body: json!({"tool":"Bash","input":{"command":"chmod +x du.sh"}}),
        };
        assert_eq!(permission_line(&e), "명령 실행 · chmod +x du.sh");
        let row = |body: serde_json::Value| EventRow { body, ..e.clone() };
        assert_eq!(
            permission_line(&row(
                json!({"tool":"mcp__jadecode__card_add","input":{"title":"쿠폰"}})
            )),
            "카드 만들기 · 쿠폰"
        );
        assert_eq!(
            permission_line(&row(json!({"tool":"Write","input":{}}))),
            "파일 쓰기"
        );
        assert_eq!(permission_line(&row(json!({}))), "권한 요청");
    }

    #[test]
    fn agent_versions_drop_the_tool_name() {
        for (raw, want) in [
            ("2.0.5 (Claude Code)", "2.0.5"),
            ("opencode v0.3.1\n", "0.3.1"),
            ("  1.2.3", "1.2.3"),
            ("dev build", "dev build"),
            ("", ""),
        ] {
            assert_eq!(agent_version(raw), want, "{raw}");
        }
    }

    #[test]
    fn model_labels_capitalize_aliases_only() {
        for (raw, want) in [
            ("fast", "Fast"),
            ("big", "Big"),
            ("vendor-model-4-5", "vendor-model-4-5"),
            ("gpt5", "gpt5"),
            ("Already", "Already"),
            ("", ""),
        ] {
            assert_eq!(model_label(raw), want, "{raw}");
        }
    }

    #[test]
    fn tool_labels() {
        for (tool, want) in [
            ("Bash", "명령 실행"),
            ("bash", "명령 실행"),
            ("exec_command", "명령 실행"),
            ("Read", "파일 읽기"),
            ("Write", "파일 쓰기"),
            ("Edit", "파일 고치기"),
            ("MultiEdit", "파일 고치기"),
            ("apply_patch", "파일 고치기"),
            ("Glob", "파일 찾기"),
            ("LS", "폴더 보기"),
            ("Grep", "내용 찾기"),
            ("WebFetch", "웹 페이지 읽기"),
            ("WebSearch", "웹 검색"),
            ("TodoWrite", "할 일 정리"),
            ("update_plan", "할 일 정리"),
            ("Task", "하위 작업"),
            ("NotebookEdit", "노트북 고치기"),
            ("mcp__jadecode__report", "보고"),
            ("jadecode_ask", "질문"),
            ("mcp__jadecode__propose", "제안"),
            ("mcp__jadecode__error", "오류 알림"),
            ("mcp__jadecode__read_card", "카드 읽기"),
            ("mcp__jadecode__permission", "권한 묻기"),
            ("mcp__jadecode__ack", "받음 알림"),
            ("mcp__jadecode__escalate", "사람에게 넘기기"),
            ("mcp__jadecode__card_add", "카드 만들기"),
            ("mcp__jadecode__card_advance", "다음 단계로"),
            ("mcp__jadecode__instance_start", "봇 붙이기"),
            ("mcp__jadecode__intake_list", "수집함 보기"),
            ("mcp__jadecode__intake_get", "수집 항목 읽기"),
            ("mcp__jadecode__intake_triage", "수집 항목 분류"),
            ("mcp__jadecode__read_event", "일지 읽기"),
            ("mcp__jadecode__send", "메시지 보내기"),
            ("mcp__jadecode__reply", "답하기"),
            ("mcp__slack__post_message", "slack/post_message"),
            ("SomethingNew", "SomethingNew"),
            ("", ""),
        ] {
            assert_eq!(tool_label(tool), want, "{tool}");
        }
    }

    /// jc-mcp가 내놓는 도구는 모두 한국어 이름표가 있어야 한다(새 도구가 영어로 새지 않게).
    #[test]
    fn every_jadecode_tool_has_a_label() {
        use jc_core::proto::Role;
        use jc_mcp::tools::{Handle, Tools};
        let mut seen = 0;
        for role in Role::ALL {
            let t = Tools::new(Handle {
                role: *role,
                instance_id: "i".into(),
                card: None,
                project: "p".into(),
                socket: "/nonexistent".into(),
            });
            for tool in t.list() {
                let name = tool["name"].as_str().unwrap();
                let label = tool_label(&format!("mcp__jadecode__{name}"));
                assert_ne!(label, name, "이름표 없음: {name}");
                assert!(!label.is_ascii(), "{name} → {label}");
                seen += 1;
            }
        }
        assert!(seen > 10);
    }

    #[test]
    fn times() {
        assert_eq!(ago(1000, 1000), "방금");
        assert_eq!(ago(30_000, 1000), "29초 전");
        assert_eq!(ago(120_000, 1000), "1분 전");
        assert_eq!(ago(7_200_000, 1000), "1시간 전");
        assert_eq!(ago(200_000_000, 1000), "2일 전");
    }
}
