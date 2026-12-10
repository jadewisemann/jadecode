//! 확인 요청 화면(pages/inbox.rs): 목록(오래 기다린 순) · 고르기 · 승인/거절 · 질문 답하기 ·
//! 오른쪽 맥락(카드 제목 · 단계 · 최근 대화 · 카드 열기) · 답 칸(Enter · Shift+Enter · Esc) ·
//! 질문에서 A · 빈 화면 · 스냅숏 변화.
mod common;
use common::*;
use jc_client_core::board::BoardSnapshot;
use jc_client_core::controller::Action;
use serde_json::json;

/// 기본 시험 데이터 + 고를 답이 있는 질문(c3)과 오케스트레이터의 질문.
/// 목록 순서: 4(c2 질문) · 5(c1 권한) · 6(c3 질문, 선택지) · 7(오케스트레이터 질문).
fn inbox_fixture() -> BoardSnapshot {
    let mut s = fixture();
    s.recent.extend([
        ev(
            6,
            "project/p1/card/c3",
            "msg.ask",
            json!({"question": "환불 API 버전을 올릴까요?", "options": ["v2로", "그대로"], "actor": {"bot": "worker", "instance": "w-1"}}),
        ),
        ev(
            7,
            "project/p1",
            "msg.ask",
            json!({"question": "새 프로젝트를 나눌까요?", "actor": {"bot": "orchestrator", "instance": "o-1"}}),
        ),
    ]);
    s.head_seq = 7;
    s
}

/// 기다리는 일이 없는 보드.
fn quiet() -> BoardSnapshot {
    let mut s = fixture();
    s.pending_permissions.clear();
    s.recent.retain(|e| e.kind != "msg.ask");
    s
}

/// 앱을 띄우면 기다리는 일이 있어 확인 요청부터 열린다.
fn inbox(snap: BoardSnapshot) -> App {
    let mut app = start(snap);
    app.ui.wait_for("text:맥락 · 선택한 요청의 카드").unwrap();
    app.ui.settle();
    app.sent();
    app
}

fn top(app: &App, sel: &str) -> f32 {
    app.ui
        .screen()
        .layout(sel)
        .unwrap()
        .unwrap_or_else(|| panic!("{sel} 없음"))
        .bounds
        .origin
        .y
        .0
}

fn selected(app: &App, seq: u64) -> bool {
    app.ui
        .screen()
        .selected(&format!("id:inbox-{seq}"))
        .unwrap()
}

#[test]
fn lists_requests_oldest_first_with_head_and_hints() {
    let app = inbox(fixture());
    let screen = app.ui.screen();
    assert!(screen.shows("확인 요청"));
    assert!(screen.shows("봇이 사람을 기다리는 일 2건 · 오래 기다린 순"));
    for t in ["J", "K", "이동", "A", "D", "거절"] {
        assert!(screen.shows(t), "{t}");
    }
    // 질문 줄: 종류 · 누가 · 프로젝트 · 카드 제목 · 본문 · 직접 답하기.
    assert!(screen.shows("질문"));
    assert!(screen.shows("워커 · p1"));
    assert!(screen.shows("브라우저 지원 범위"));
    assert!(screen.shows("Safari 15도 지원할까요?"));
    assert!(screen.matches("label:직접 답하기").unwrap());
    // 권한 줄: 명령 줄 · 승인/거절 단추.
    assert!(screen.shows("권한 요청"));
    assert!(screen.shows("쿠폰 중복 적용 버그"));
    assert!(screen.texts().iter().any(|t| t.contains("cargo test")));
    assert!(screen.matches("label:승인").unwrap());
    assert!(screen.matches("label:거절").unwrap());
    // 얼마나 기다렸나.
    assert!(screen.texts().iter().any(|t| t.ends_with("째 기다림")));
    // 오래 기다린 순(seq 4가 위), 처음에는 맨 위를 고른다.
    assert!(top(&app, "id:inbox-4") < top(&app, "id:inbox-5"));
    assert!(selected(&app, 4));
    assert!(!selected(&app, 5));
}

#[test]
fn click_selects_and_context_follows() {
    let mut app = inbox(fixture());
    // 처음 맥락: c2 질문.
    assert!(app.ui.screen().shows("직접 답하기"));
    assert!(!app.ui.screen().shows("거절하며 다르게 하라고 말하기"));
    assert!(!app.ui.screen().shows("원인을 찾았습니다."));
    assert!(app.ui.screen().shows("최근 대화"));
    // 단계 진행선(카드 단계 "작업 중").
    assert!(app.ui.screen().shows("작업 중"));

    app.ui.press("id:inbox-5").unwrap();
    app.ui.settle();
    assert!(selected(&app, 5));
    assert!(!selected(&app, 4));
    let screen = app.ui.screen();
    assert!(screen.shows("거절하며 다르게 하라고 말하기"));
    // c1의 최근 대화: 워커가 한 말.
    assert!(screen.shows("원인을 찾았습니다."));
    assert!(screen.shows("워커"));
    // 고르기만 했으니 서버로 간 것은 없다.
    let sent = app.sent();
    assert!(
        !sent
            .iter()
            .any(|a| matches!(a, Action::ResolvePermission { .. })),
        "{sent:?}"
    );

    app.ui.press("id:inbox-4").unwrap();
    app.ui.settle();
    assert!(selected(&app, 4));
    assert!(!app.ui.screen().shows("원인을 찾았습니다."));
}

#[test]
fn approve_and_deny_resolve_the_permission() {
    let mut app = inbox(fixture());
    app.ui.press("id:inbox-ok-5").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 5,
                allow: true
            }
        )),
        "{sent:?}"
    );
    app.ui.wait_for("승인했습니다").unwrap();

    app.ui.press("id:inbox-no-5").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 5,
                allow: false
            }
        )),
        "{sent:?}"
    );
    app.ui.wait_for("거절했습니다").unwrap();
}

#[test]
fn question_options_answer_the_bot() {
    let mut app = inbox(inbox_fixture());
    assert!(
        app.ui
            .screen()
            .shows("봇이 사람을 기다리는 일 4건 · 오래 기다린 순")
    );
    app.ui.press("label:v2로").unwrap();
    app.ui.settle();
    // 서버(`inbox.answer`)가 물은 워커(w-1)를 찾아 전한다.
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::AnswerInbox { reply_to: 6, text } if text == "v2로"
        )),
        "{sent:?}"
    );
}

#[test]
fn enter_answers_the_selected_question_and_clears() {
    let mut app = inbox(fixture());
    app.ui
        .type_text("id:inbox-answer", "네, 지원해 주세요")
        .unwrap();
    app.ui.submit("id:inbox-answer").unwrap();
    app.ui.settle();
    // c2의 질문(seq 4). 워커가 쉬고 있으면 서버가 깨워 전한다.
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::AnswerInbox { reply_to: 4, text } if text == "네, 지원해 주세요"
        )),
        "{sent:?}"
    );
    assert_eq!(
        app.ui.screen().input_text("id:inbox-answer").unwrap(),
        Some("")
    );
    // 빈 말은 보내지 않는다.
    app.ui.type_text("id:inbox-answer", "   ").unwrap();
    app.ui.submit("id:inbox-answer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        !sent.iter().any(|a| matches!(a, Action::AnswerInbox { .. })),
        "{sent:?}"
    );
}

#[test]
fn answer_on_a_permission_denies_with_the_reason() {
    let mut app = inbox(fixture());
    app.ui.press("id:inbox-5").unwrap();
    app.ui.settle();
    app.ui
        .type_text("id:inbox-answer", "테스트 말고 빌드만")
        .unwrap();
    app.ui.submit("id:inbox-answer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ResolvePermission {
                seq: 5,
                allow: false
            }
        )),
        "{sent:?}"
    );
    // 거절 사유는 카드의 워커(w-1)에게 말로 간다.
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SendInstance { instance, text } if instance == "w-1" && text == "테스트 말고 빌드만"
        )),
        "{sent:?}"
    );
}

#[test]
fn shift_enter_is_a_newline() {
    let mut app = inbox(fixture());
    app.ui.type_text("id:inbox-answer", "첫 줄").unwrap();
    app.ui.press_key("shift+enter").unwrap();
    app.ui.type_text("id:inbox-answer", "둘째 줄").unwrap();
    assert_eq!(
        app.ui.screen().input_text("id:inbox-answer").unwrap(),
        Some("첫 줄\n둘째 줄")
    );
    assert!(app.sent().is_empty());
}

#[test]
fn escape_returns_focus_to_the_list_and_reply_button_refocuses() {
    let mut app = inbox(fixture());
    app.ui
        .set_environment("linux desktop", |e| {
            e.os = nsh_core::platform::Os::Linux;
            e.idiom = nsh_core::platform::Idiom::Desktop;
        })
        .unwrap();
    app.ui.type_text("id:inbox-answer", "가").unwrap();
    app.ui.clear_commands();
    app.ui.press_key("escape").unwrap();
    app.ui.settle();
    // 목록이 초점을 받았다.
    assert!(
        app.ui
            .screen()
            .commands()
            .iter()
            .any(|(_, c)| matches!(c, nsh_core::Command::Focus)),
        "{:?}",
        app.ui.screen().commands()
    );
    // 답 칸에는 더 쓰이지 않는다.
    app.ui.press_key("x").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:inbox-answer").unwrap(),
        Some("가")
    );
    // "직접 답하기"는 그 줄을 고르고 답 칸에 초점을 준다.
    app.ui.press("id:inbox-5").unwrap();
    app.ui.settle();
    assert!(selected(&app, 5));
    app.ui.press("id:inbox-reply-4").unwrap();
    app.ui.settle();
    assert!(selected(&app, 4));
    app.ui.press_key("z").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:inbox-answer").unwrap(),
        Some("가z")
    );
}

#[test]
fn a_on_a_question_goes_to_the_answer_box() {
    let mut app = inbox(fixture());
    // 고른 줄(4)은 질문: A는 답 칸으로 가고 글자는 들어가지 않는다.
    app.ui.press_key("a").unwrap();
    app.ui.settle();
    app.ui.press_key("b").unwrap();
    app.ui.settle();
    assert_eq!(
        app.ui.screen().input_text("id:inbox-answer").unwrap(),
        Some("b")
    );
    let sent = app.sent();
    assert!(
        !sent
            .iter()
            .any(|a| matches!(a, Action::ResolvePermission { .. })),
        "{sent:?}"
    );
}

#[test]
fn open_card_button_opens_the_card() {
    let mut app = inbox(fixture());
    app.ui.press("label:카드 열기 →").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c2")),
        "{sent:?}"
    );
    // 보드로 옮겨 갔다.
    assert!(!app.ui.screen().shows("맥락 · 선택한 요청의 카드"));
}

#[test]
fn orchestrator_question_has_no_card() {
    let mut app = inbox(inbox_fixture());
    app.ui.press("id:inbox-7").unwrap();
    app.ui.settle();
    let screen = app.ui.screen();
    assert!(screen.shows("오케스트레이터 대화"));
    assert!(screen.shows("오케스트레이터 · p1"));
    assert!(!screen.matches("label:카드 열기 →").unwrap());
    // 오케스트레이터 대화의 최근 줄.
    assert!(screen.shows("결제 버그 고쳐 줘"));
    assert!(screen.shows("나"));
    // 답은 서버가 오케스트레이터에게 전한다.
    app.ui.type_text("id:inbox-answer", "아니요").unwrap();
    app.ui.submit("id:inbox-answer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::AnswerInbox { reply_to: 7, text } if text == "아니요"
        )),
        "{sent:?}"
    );
    // 답 없이 닫기.
    app.ui.press("id:inbox-dismiss-7").unwrap();
    app.ui.settle();
    assert!(
        app.sent()
            .iter()
            .any(|a| matches!(a, Action::DismissInbox(7)))
    );
}

#[test]
fn empty_inbox_shows_the_calm_screen() {
    let mut app = start(quiet());
    app.ui.press("label:확인 요청").unwrap();
    app.ui.wait_for("기다리는 일이 없습니다").unwrap();
    let screen = app.ui.screen();
    assert!(screen.shows("봇이 사람을 기다리는 일이 없습니다"));
    assert!(screen.shows("✓"));
    assert!(screen.shows(
        "봇이 승인이나 답을 기다리면 여기에 모이고, 데스크톱 알림과 창 제목의 숫자로도 알려 드립니다."
    ));
    assert!(!screen.shows("맥락 · 선택한 요청의 카드"));
}

#[test]
fn snapshot_changes_update_the_list() {
    let mut app = inbox(fixture());
    // 권한 요청을 고른 뒤 그것이 처리되면 남은 질문으로 선택이 줄어든다.
    app.ui.press("id:inbox-5").unwrap();
    app.ui.settle();
    let mut s = fixture();
    s.pending_permissions.clear();
    s.head_seq = 6;
    app.live.replace(s);
    app.ui
        .wait_for("text:봇이 사람을 기다리는 일 1건 · 오래 기다린 순")
        .unwrap();
    app.ui.settle();
    assert!(!app.ui.screen().matches("id:inbox-5").unwrap());
    assert!(selected(&app, 4));
    assert!(app.ui.screen().shows("직접 답하기"));
    // 모두 끝나면 빈 화면.
    app.live.replace(quiet());
    app.ui.wait_for("기다리는 일이 없습니다").unwrap();
}
