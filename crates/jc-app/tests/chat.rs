//! 대화(chat.rs)와 오케스트레이터 화면: 대화 칸, 도구 묶음 접기, 답하기, 행동 카드,
//! 컴포저(Enter·Shift+Enter·보내기 단추·입력기 조합), 예시 칩, 프로젝트 전환, 멈추기.
mod common;
use common::*;
use jc_client_core::board::{BoardSnapshot, Instance, Project};
use jc_client_core::controller::Action;
use serde_json::json;

const ORCH: &str = "o-1";
const SEC: std::time::Duration = std::time::Duration::from_secs(5);

fn by_orch(v: serde_json::Value) -> serde_json::Value {
    let mut v = v;
    v["actor"] = json!({"bot": "orchestrator", "instance": ORCH});
    v
}

/// 기본 시험 데이터 + 오케스트레이터(o-1)가 말하고, 도구를 쓰고, 권한을 묻고, 질문하고, 카드를 만든 대화.
fn chat_fixture() -> BoardSnapshot {
    let mut s = fixture();
    s.instances.push(Instance {
        id: ORCH.into(),
        role: "orchestrator".into(),
        agent: "claude".into(),
        state: "idle".into(),
        bot: "orchestrator".into(),
        card: None,
        project: "p1".into(),
        turns: 2,
    });
    let perm = ev(
        13,
        "project/p1",
        "permission.requested",
        by_orch(json!({"tool": "Bash", "input": {"command": "rm -rf target"}})),
    );
    s.recent.extend([
        ev(
            10,
            "project/p1",
            "instance.output",
            by_orch(json!({"text": "보드를 살펴보겠습니다.\n\n- 쿠폰 버그는 **진행 중**"})),
        ),
        ev(
            11,
            "project/p1",
            "instance.tool_use",
            by_orch(json!({"tool": "Bash", "input": {"command": "ls work"}})),
        ),
        ev(
            12,
            "project/p1",
            "instance.tool_use",
            by_orch(json!({"tool": "Read", "input": {"file_path": "work/p1/c1.md"}})),
        ),
        perm.clone(),
        ev(
            14,
            "project/p1",
            "msg.ask",
            by_orch(
                json!({"question": "어느 카드부터 할까요?", "options": ["쿠폰 먼저", "환불 먼저"]}),
            ),
        ),
        ev(
            15,
            "project/p1",
            "card.added",
            by_orch(json!({"title": "쿠폰 중복 적용 버그", "card": "work/p1/c1"})),
        ),
    ]);
    s.pending_permissions.push(perm);
    s.head_seq = 15;
    s
}

/// 오케스트레이터 대화가 하나도 없는 프로젝트(첫 화면).
fn quiet_fixture() -> BoardSnapshot {
    let mut s = fixture();
    s.recent.retain(|e| e.topic != "project/p1");
    s
}

/// 앱을 띄우고 오케스트레이터 화면으로 간다(기다리는 일이 있으면 확인 요청부터 열리므로).
fn orch(snap: BoardSnapshot) -> App {
    let mut app = start(snap);
    app.ui.press("label:오케스트레이터").unwrap();
    app.ui.settle();
    app.sent();
    app
}

fn orchestrator_texts(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter_map(|a| match a {
            Action::SendOrchestrator { project, text } if project == "p1" => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn thread_shows_human_bot_and_system_rows() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("결제 버그 고쳐 줘").unwrap();
    let screen = app.ui.screen();
    // 오케스트레이터 응답(인스턴스 없음)은 시스템 줄로.
    assert!(screen.shows("카드를 만들고 워커를 붙였습니다."));
    // 봇 묶음: 이름 · 인스턴스 앞 글자 · markdown 본문.
    assert!(screen.shows("오케스트레이터"));
    assert!(screen.shows("보드를 살펴보겠습니다."));
    assert!(screen.shows("쿠폰 버그는 진행 중"));
    // 머리: 프로젝트 이름과 상태.
    assert!(screen.shows("결제 · 기다리는 중 · 말을 보내면 바로 답합니다"));
    // 대화가 있으면 첫 화면은 없다.
    assert!(!screen.shows("무엇을 맡길까요?"));
}

#[test]
fn tool_group_folds_and_unfolds() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("label:도구 2개 사용").unwrap();
    // 접힌 칩은 마지막 줄만 미리 보인다.
    assert!(app.ui.screen().shows("Read · work/p1/c1.md"));
    assert!(!app.ui.screen().shows("› Bash · ls work"));
    app.ui.press("label:도구 2개 사용").unwrap();
    app.ui.wait_for("› Bash · ls work").unwrap();
    assert!(app.ui.screen().shows("› Read · work/p1/c1.md"));
    // 다시 누르면 접힌다(펼침 표시는 글자 대신 도는 › 그림이다).
    app.ui.press("label:도구 2개 사용").unwrap();
    app.ui.wait_for_gone("› Bash · ls work", SEC).unwrap();
    assert!(app.ui.screen().shows("Read · work/p1/c1.md"));
}

#[test]
fn permission_in_thread_resolves() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("권한 요청").unwrap();
    app.ui.press("label:승인").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 13,
                allow: true
            }
        )),
        "{sent:?}"
    );
    // 한 번 답하면 서버가 닫을 때까지 단추가 잠긴다(두 번 눌리지 않게). 거절은 새로 띄워 본다.
    let mut app = orch(chat_fixture());
    app.ui.wait_for("권한 요청").unwrap();
    app.ui.press("label:거절").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 13,
                allow: false
            }
        )),
        "{sent:?}"
    );
}

#[test]
fn resolved_permission_shows_handled() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("label:승인").unwrap();
    let mut s = chat_fixture();
    s.pending_permissions.clear();
    app.live.replace(s);
    app.ui.wait_for_gone("label:승인", SEC).unwrap();
    assert!(app.ui.screen().shows("· 처리됨"));
}

#[test]
fn question_options_answer_the_orchestrator() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("label:쿠폰 먼저").unwrap();
    assert!(app.ui.screen().shows("아래 칸에 적어 답할 수도 있습니다"));
    app.ui.press("label:쿠폰 먼저").unwrap();
    // 서버(`inbox.answer`)가 물은 오케스트레이터에게 전하고 질문을 닫는다.
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::AnswerInbox { reply_to: 14, text } if text == "쿠폰 먼저"
        )),
        "{sent:?}"
    );
}

#[test]
fn action_card_opens_the_card() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("카드를 만들었습니다 · 작업 중").unwrap();
    app.ui.press("text:쿠폰 중복 적용 버그").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(c) if c == "work/p1/c1")),
        "{sent:?}"
    );
}

#[test]
fn enter_sends_and_clears() {
    let mut app = orch(chat_fixture());
    app.ui.type_text("id:composer", "안녕 오케").unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    assert_eq!(
        orchestrator_texts(&app.sent()),
        vec!["안녕 오케".to_string()]
    );
    assert_eq!(app.ui.screen().input_text("id:composer").unwrap(), Some(""));
    // 보낸 뒤에도 초점이 남아 이어서 적는다(서버 결과 토스트가 떠도).
    app.outcomes
        .send(jc_client_core::controller::Outcome::Info(
            "오케스트레이터에게 보냈습니다".into(),
        ))
        .unwrap();
    app.ui.wait_for("오케스트레이터에게 보냈습니다").unwrap();
    app.ui.press_key("z").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("z")
    );
}

#[test]
fn shift_enter_is_a_newline() {
    let mut app = orch(chat_fixture());
    app.ui.type_text("id:composer", "첫 줄").unwrap();
    app.ui.press_key("shift+enter").unwrap();
    app.ui.type_text("id:composer", "둘째 줄").unwrap();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("첫 줄\n둘째 줄")
    );
    assert!(orchestrator_texts(&app.sent()).is_empty());
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    assert_eq!(
        orchestrator_texts(&app.sent()),
        vec!["첫 줄\n둘째 줄".to_string()]
    );
}

#[test]
fn send_button_sends_and_ignores_blank() {
    let mut app = orch(chat_fixture());
    app.ui.press("label:보내기").unwrap();
    app.ui.settle();
    assert!(orchestrator_texts(&app.sent()).is_empty());
    app.ui.type_text("id:composer", "   ").unwrap();
    app.ui.press("label:보내기").unwrap();
    app.ui.settle();
    assert!(orchestrator_texts(&app.sent()).is_empty());
    app.ui.clear("id:composer").unwrap();
    app.ui.type_text("id:composer", "정리해 줘").unwrap();
    app.ui.press("label:보내기").unwrap();
    app.ui.settle();
    assert_eq!(
        orchestrator_texts(&app.sent()),
        vec!["정리해 줘".to_string()]
    );
    assert_eq!(app.ui.screen().input_text("id:composer").unwrap(), Some(""));
}

#[test]
fn send_button_mid_composition_keeps_the_syllable() {
    let mut app = orch(chat_fixture());
    app.ui.type_text("id:composer", "보내").unwrap();
    app.ui.compose("id:composer", "기").unwrap();
    app.ui.press("label:보내기").unwrap();
    app.ui.settle();
    // 조합하던 '기'까지 한 번에 보내고, 다음 말에 섞이지 않는다.
    assert_eq!(orchestrator_texts(&app.sent()), vec!["보내기".to_string()]);
    assert_eq!(app.ui.screen().input_text("id:composer").unwrap(), Some(""));
    app.ui.type_text("id:composer", "다음").unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    assert_eq!(orchestrator_texts(&app.sent()), vec!["다음".to_string()]);
}

#[test]
fn empty_thread_shows_hero_and_examples_fill_the_composer() {
    let mut app = orch(quiet_fixture());
    app.ui.wait_for("무엇을 맡길까요?").unwrap();
    let screen = app.ui.screen();
    assert!(screen.shows("이 프로젝트의 카드 3장 · 기다리는 확인 요청 2건"));
    assert!(screen.shows("결제 · 쉬는 중 · 말을 보내면 깨어납니다"));
    assert_eq!(
        screen
            .input_text("text:결제 오케스트레이터에게 할 일을 말하세요")
            .unwrap(),
        Some("")
    );
    assert!(screen.shows("Enter 보내기 · ⇧Enter 줄바꿈 · Ctrl+J 어디서든 부르기"));
    app.ui.press("label:오늘 들어온 일 분류해줘").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("오늘 들어온 일 분류해줘")
    );
    // 칩이 컴포저에 초점을 주었으니 그대로 Enter로 보낸다.
    app.ui.press_key("enter").unwrap();
    app.ui.settle();
    assert_eq!(
        orchestrator_texts(&app.sent()),
        vec!["오늘 들어온 일 분류해줘".to_string()]
    );
}

#[test]
fn escape_blurs_and_focus_request_refocuses() {
    let mut app = orch(quiet_fixture());
    // Esc가 입력칸을 떠나는 것은 데스크톱의 일이다.
    app.ui
        .set_environment("linux desktop", |e| {
            e.os = nsh_core::platform::Os::Linux;
            e.idiom = nsh_core::platform::Idiom::Desktop;
        })
        .unwrap();
    app.ui.type_text("id:composer", "가").unwrap();
    app.ui.press_key("escape").unwrap();
    app.ui.settle();
    // 초점이 없으니 Enter는 아무것도 보내지 않는다.
    app.ui.press_key("enter").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(orchestrator_texts(&sent).is_empty(), "{sent:?}");
    // 다른 화면에 갔다 오면(초점 요청) 다시 컴포저가 초점을 잡는다. 쓰다 만 글도 남아 있다.
    app.ui.press("label:보드").unwrap();
    app.ui.settle();
    app.ui.press("label:오케스트레이터").unwrap();
    app.ui.settle();
    app.ui.press_key("x").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("가x")
    );
    app.ui.press_key("enter").unwrap();
    app.ui.settle();
    assert_eq!(orchestrator_texts(&app.sent()), vec!["가x".to_string()]);
    // 보낸 글은 보관함에서도 지워져 다시 오면 비어 있다.
    app.ui.press("label:보드").unwrap();
    app.ui.settle();
    app.ui.press("label:오케스트레이터").unwrap();
    app.ui.settle();
    assert_eq!(app.ui.screen().input_text("id:composer").unwrap(), Some(""));
}

#[test]
fn project_switch_and_stop() {
    let mut s = chat_fixture();
    s.projects.push(Project {
        slug: "p2".into(),
        name: "환불".into(),
        cards: 0,
    });
    let mut app = orch(s);
    app.ui.wait_for("label:환불").unwrap();
    // 멈추기: 오케스트레이터를 쉬게 한다.
    app.ui.press("label:멈추기").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::StopInstance(id) if id == ORCH)),
        "{sent:?}"
    );
    app.ui.wait_for("오케스트레이터를 쉬게 했습니다").unwrap();
    // 프로젝트 전환: 그 프로젝트의 대화를 읽고 첫 화면을 보인다.
    app.ui.press("id:orch-projects >> label:환불").unwrap();
    app.ui.wait_for("무엇을 맡길까요?").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadHistory { key, .. } if key == "orch/p2")),
        "{sent:?}"
    );
    assert!(
        app.ui
            .screen()
            .shows("환불 · 쉬는 중 · 말을 보내면 깨어납니다")
    );
    assert!(!app.ui.screen().shows("label:멈추기"));
    // 전환한 프로젝트의 컴포저가 초점을 받았다.
    app.ui.press_key("k").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("k")
    );
    app.ui.clear("id:composer").unwrap();
    app.ui.type_text("id:composer", "환불 API 봐 줘").unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SendOrchestrator { project, text } if project == "p2" && text == "환불 API 봐 줘")),
        "{sent:?}"
    );
}

#[test]
fn busy_orchestrator_shows_typing_row() {
    let mut s = chat_fixture();
    s.instances.iter_mut().find(|i| i.id == ORCH).unwrap().state = "busy".into();
    let mut app = orch(s);
    app.ui.wait_for("오케스트레이터가 일하는 중입니다").unwrap();
    assert!(app.ui.screen().shows("결제 · 일하는 중"));
    // 일하는 중이고 대화가 있으면 예시 칩은 숨긴다.
    assert!(!app.ui.screen().shows("label:지금 막힌 카드 정리해줘"));
}

#[test]
fn new_message_reaches_the_thread() {
    let mut app = orch(chat_fixture());
    app.ui.wait_for("보드를 살펴보겠습니다.").unwrap();
    let mut s = chat_fixture();
    s.recent.push(ev(
        16,
        "project/p1",
        "instance.output",
        by_orch(json!({"text": "c1에 워커를 붙였습니다."})),
    ));
    app.live.replace(s);
    app.ui.wait_for("c1에 워커를 붙였습니다.").unwrap();
}
