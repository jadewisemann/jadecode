//! 첫 화면: 프로젝트가 하나도 없을 때. GPUI `board_view.rs` `welcome`.
//! 에이전트가 깔려 있는지 보이고, 앱을 열면 먼저 볼 화면을 고르게 한다.
//!
//! 차례: 큰 머리(봇 얼굴 · 환영 · 한 줄 설명) → 에이전트 상태 → 새 프로젝트(가장 중요한 단추) →
//! 가는 선 → 시작 화면 고르기(선택 사항). 화면은 한 번(겹치지 않게 묶음마다 같은 때) 떠오르며 보인다.

use crate::parts::rgb;
use crate::parts::*;
use crate::state::{Modal, st};
use jc_client_core::board::AgentInfo;
use jc_client_core::prefs::{self, StartScreen};
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;

/// 에이전트가 없을 때 설치하라고 보여 줄 명령.
pub const INSTALL_CMD: &str = "npm i -g @anthropic-ai/claude-code";

/// 에이전트 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentState {
    /// 아직 확인하는 중(서버가 에이전트 목록을 주기 전).
    Checking,
    /// 쓸 수 있는 에이전트가 있다.
    Ok,
    /// 설치된 에이전트가 없다.
    Missing,
}

/// 에이전트 줄: (상태, 문구).
pub fn agent_line(agents: &[AgentInfo]) -> (AgentState, String) {
    let claude = agents.iter().find(|a| a.name == "claude" && a.installed);
    match claude {
        Some(c) if c.version.is_empty() => (AgentState::Ok, "Claude Code 확인됨".into()),
        Some(c) => (AgentState::Ok, format!("Claude Code {} 확인됨", c.version)),
        None if agents.iter().any(|a| a.installed) => (AgentState::Ok, "에이전트 확인됨".into()),
        None if agents.is_empty() => (AgentState::Checking, "에이전트를 확인하는 중입니다".into()),
        None => (
            AgentState::Missing,
            "설치된 에이전트가 없습니다. 아래 명령으로 Claude Code를 설치하세요.".into(),
        ),
    }
}

/// 상태 상자의 (테두리, 바탕) 색.
fn agent_colors(state: AgentState) -> (Rgba, Rgba) {
    match state {
        AgentState::Checking => (rgb(LINE2), rgb(SURF)),
        AgentState::Ok => (rgba_of(GREEN, 0.45), rgba_of(GREEN, 0.07)),
        AgentState::Missing => (rgba_of(AMBER, 0.45), rgba_of(AMBER, 0.07)),
    }
}

/// 상태 표시(18px 자리): 확인하는 중이면 도는 고리, 확인되면 초록 ✓, 없으면 호박색 !.
fn agent_mark(state: AgentState) -> View {
    let mark = match state {
        AgentState::Checking => spinner(14., FAINT),
        AgentState::Ok => icon(Icon::Check, 16., GREEN),
        AgentState::Missing => icon(Icon::Warning, 16., AMBER),
    };
    view().flex_1().items_center().justify_center().child(mark)
}

/// 설치 명령 줄: 고정폭 글(골라 복사할 수 있다)과 복사 단추.
fn install_row() -> View {
    let s = st();
    view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .pl(sp(SP_3))
        .pr(sp(SP_1))
        .py(sp(SP_1))
        .rounded(rad(R_MD))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(LINE))
        .test_id("welcome-install")
        .child(
            txt(FS_SM, TEXT, INSTALL_CMD)
                .font_family(MONO_FAMILY)
                .selectable(true)
                .flex_1()
                .min_w(px(0.))
                .truncate(),
        )
        .child(btn_sm("복사", Btn::Ghost).on_press(move || {
            let w = set_clipboard_text(INSTALL_CMD);
            spawn(async move {
                match w.await {
                    ClipboardWrite::Failed => s.toast("복사하지 못했습니다", true),
                    _ => s.toast("설치 명령을 복사했습니다", false),
                }
            });
        }))
}

pub fn page() -> impl IntoElement {
    let s = st();
    let line = computed(move || s.agents.with(|a| agent_line(a)));
    let state = computed(move || line.with(|l| l.0));
    let agent = view()
        .flex_col()
        .gap(sp(SP_2))
        .px(px(14.))
        .py(px(10.))
        .rounded(rad(R_INPUT))
        .border_1()
        .border_color(move || agent_colors(state.get()).0)
        .bg(move || agent_colors(state.get()).1)
        .eased_colors(MS_ENTER)
        .test_id("welcome-agent")
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(view().flex_none().w(px(18.)).h(px(18.)).child(keyed(
                    move || state.get(),
                    move || agent_mark(state.get_untracked()),
                )))
                .child(rtxt(FS_SM, BODY, move || line.with(|l| l.1.clone())).flex_1()),
        )
        .child(when(
            move || state.get() == AgentState::Missing,
            || install_row().bind_motion(&rising()),
        ));

    // 시작 화면: 고르기만 해도 보이므로 알림은 띄우지 않는다.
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
                .on_press(move || {
                    s.start_screen.set(screen);
                    prefs::save_start_screen(screen);
                }),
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
                .gap(sp(SP_5))
                .child(
                    hero_head(
                        avatar_mood(&vm::bot_look("orchestrator"), vm::Mood::Talk, 48.),
                        "jadecode에 오신 것을 환영합니다",
                        "말 한마디로 일을 맡기면 봇이 카드와 워크트리를 만들어 일하고, 막히면 묻습니다.",
                    )
                    .pb(sp(SP_1)),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(sp(SP_3))
                        .bind_motion(&rising())
                        .child(agent)
                        .child(
                            view().flex_row().justify_center().pt(sp(SP_1)).child(
                                btn("새 프로젝트", Btn::Primary)
                                    .test_id("welcome-new-project")
                                    .on_press(move || s.open_modal(Modal::NewProject)),
                            ),
                        ),
                )
                .child(view().h(px(1.)).bg(rgb(LINE)).bind_motion(&rising()))
                .child(
                    view()
                        .flex_col()
                        .items_center()
                        .bind_motion(&rising())
                        .gap(sp(SP_2))
                        .child(section("앱을 열면 먼저 볼 화면"))
                        .child(start),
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
            (AgentState::Ok, "Claude Code 2.1.0 확인됨".into())
        );
        assert_eq!(
            agent_line(&[a("claude", false, ""), a("codex", true, "1")]),
            (AgentState::Ok, "에이전트 확인됨".into())
        );
        // 목록이 오기 전은 경고가 아니라 확인하는 중이다.
        assert_eq!(agent_line(&[]).0, AgentState::Checking);
        let (state, text) = agent_line(&[a("claude", false, "")]);
        assert_eq!(state, AgentState::Missing);
        assert!(text.contains("설치"));
        assert!(INSTALL_CMD.contains("npm i -g"));
    }
}
