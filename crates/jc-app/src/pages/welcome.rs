//! 첫 화면: 프로젝트가 하나도 없을 때. GPUI `board_view.rs` `welcome`.
//! 에이전트가 깔려 있는지 보이고, 앱을 열면 먼저 볼 화면을 고르게 한다.

use crate::parts::*;
use crate::state::{Modal, st};
use jc_client_core::board::AgentInfo;
use jc_client_core::prefs::StartScreen;
use nsh_core::prelude::*;

/// 에이전트 줄: (확인됨, 문구).
pub fn agent_line(agents: &[AgentInfo]) -> (bool, String) {
    let claude = agents.iter().find(|a| a.name == "claude" && a.installed);
    match claude {
        Some(c) if c.version.is_empty() => (true, "Claude Code 확인됨".into()),
        Some(c) => (true, format!("Claude Code {} 확인됨", c.version)),
        None if agents.iter().any(|a| a.installed) => (true, "에이전트 확인됨".into()),
        None if agents.is_empty() => (false, "에이전트를 확인하는 중입니다".into()),
        None => (
            false,
            "설치된 에이전트가 없습니다 · npm i -g @anthropic-ai/claude-code".into(),
        ),
    }
}

pub fn page() -> impl IntoElement {
    let s = st();
    let line = computed(move || s.agents.with(|a| agent_line(a)));
    let ok = move || line.with(|l| l.0);
    let agent = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(move || rgba_of(if ok() { GREEN } else { AMBER }, 0.45))
        .bg(move || rgba_of(if ok() { GREEN } else { AMBER }, 0.07))
        .test_id("welcome-agent")
        .child(rtxt(FS_BODY, TEXT, move || {
            if ok() { "✓" } else { "!" }.to_string()
        }))
        .child(rtxt(FS_SM, BODY, move || line.with(|l| l.1.clone())).flex_1());

    let mut start = seg();
    for (screen, label) in [
        (StartScreen::Orchestrator, "오케스트레이터"),
        (StartScreen::Inbox, "확인 요청"),
        (StartScreen::Board, "보드"),
        (StartScreen::Last, "마지막 화면"),
    ] {
        start = start.child(
            seg_item(label, move || s.start_screen.get() == screen)
                .test_id(&format!("w-start-{}", screen.key()))
                .on_press(move || s.set_start_screen(screen, label)),
        );
    }

    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            view()
                .flex_col()
                .w(px(440.))
                .max_w(relative(0.92))
                .gap(px(14.))
                .child(txt(FS_TITLE, TEXT, "jadecode에 오신 것을 환영합니다").font_weight(W_SEMI))
                .child(txt(
                    FS_SM,
                    MUTED,
                    "말 한마디로 일을 맡기면 봇이 카드와 워크트리를 만들어 일하고, 막히면 묻습니다.",
                ))
                .child(agent)
                .child(txt(FS_BODY, TEXT, "앱을 열면 먼저 볼 화면").font_weight(W_SEMI))
                .child(view().flex_row().child(start))
                .child(
                    view().flex_row().pt(px(6.)).child(
                        btn("새 프로젝트", Btn::Primary)
                            .test_id("welcome-new-project")
                            .on_press(move || s.open_modal(Modal::NewProject)),
                    ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: &str, installed: bool, version: &str) -> AgentInfo {
        AgentInfo {
            name: name.into(),
            installed,
            version: version.into(),
            detail: String::new(),
        }
    }

    #[test]
    fn agent_line_says_what_is_installed() {
        assert_eq!(
            agent_line(&[a("claude", true, "2.1.0")]),
            (true, "Claude Code 2.1.0 확인됨".into())
        );
        assert_eq!(
            agent_line(&[a("claude", false, ""), a("codex", true, "1")]),
            (true, "에이전트 확인됨".into())
        );
        assert!(!agent_line(&[]).0);
        let (ok, text) = agent_line(&[a("claude", false, "")]);
        assert!(!ok && text.contains("npm i -g"));
    }
}
