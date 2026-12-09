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
        other => other.to_string(),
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

/// 권한 요청 한 줄(무엇을 승인하는지).
pub fn permission_line(e: &EventRow) -> String {
    let tool = e.body["tool"].as_str().unwrap_or("");
    let input = &e.body["input"];
    let detail = input["command"]
        .as_str()
        .or_else(|| input["title"].as_str())
        .or_else(|| input["file_path"].as_str())
        .unwrap_or("");
    if detail.is_empty() {
        format!("#{} {tool}", e.seq)
    } else {
        format!("#{} {tool}: {detail}", e.seq)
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
        assert_eq!(head, "보고(완료) · w-1");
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
        assert_eq!(permission_line(&e), "#42 Bash: chmod +x du.sh");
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
