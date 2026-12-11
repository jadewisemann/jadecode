//! 카드 패널(pages/card.rs): 머리·행동 단추·참여 봇·봇 부르기·탭(대화·변경사항·목표)·컴포저.
//!
//! 보드 화면과 따로 시험하려고, 카드 패널만 띄우는 시험용 루트를 쓴다(시험 단추로 카드를 연다).
mod common;
use common::*;
use jc_app::Boot;
use jc_app::pages::card::PR_PROMPT;
use jc_client_core::board::{BoardSnapshot, BotInfo, CardDetail, Instance, PreviewLink};
use jc_client_core::controller::{Action, Live, Outcome};
use nsh_core::element::desktop::window;
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use std::sync::{Arc, Mutex, mpsc};

static START: Mutex<()> = Mutex::new(());

const C1: &str = "work/p1/c1";
const C3: &str = "work/p1/c3";

/// 카드 패널 + 토스트 + 시험 단추(카드 열기, 추가 봇 켜기).
#[component]
fn CardRoot() -> impl IntoElement {
    let s = jc_app::bridge::mount();
    window().id("main").content(move || {
        let hook = |label: &'static str, f: Box<dyn Fn()>| {
            view()
                .w(px(10.))
                .h(px(10.))
                .role(AccessibilityRole::Button)
                .label(label)
                .on_press(f)
        };
        view()
            .flex_1()
            .flex_row()
            .child(
                view()
                    .flex_1()
                    .flex_col()
                    .child(hook("t:c1", Box::new(move || s.open_card(C1.into()))))
                    .child(hook("t:c3", Box::new(move || s.open_card(C3.into()))))
                    .child(hook("t:extra", Box::new(move || s.extra_bots.set(true)))),
            )
            .child(
                view()
                    .w(px(440.))
                    .flex_col()
                    .child(jc_app::pages::card::panel()),
            )
            .child(jc_app::overlay::toast_host())
    })
}

fn start_card(snap: BoardSnapshot) -> CardApp {
    let prefs = tempfile::tempdir().unwrap();
    let _g = START.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", prefs.path());
        std::env::set_var("HOME", prefs.path());
    }
    let (boot, actions, outcomes) = Boot::offline(snap);
    let live = boot.live.clone();
    jc_app::install(boot);
    let mut ui = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<CardRoot>()))
        .expect("헤드리스 엔진");
    ui.set_viewport(nsh_core::geometry::Size::new(px(1000.), px(820.)))
        .unwrap();
    ui.wait_for("label:t:c1").expect("시험 루트가 뜨지 않았다");
    CardApp {
        ui,
        actions,
        outcomes,
        live,
        _prefs: prefs,
    }
}

/// 카드 패널 시험 앱(`common::App`과 같은 모양, 루트만 다르다).
struct CardApp {
    ui: Headless,
    actions: mpsc::Receiver<Action>,
    outcomes: mpsc::Sender<Outcome>,
    live: Arc<Live>,
    _prefs: tempfile::TempDir,
}

impl CardApp {
    /// 지금까지 보낸 동작을 모두 꺼낸다.
    fn sent(&self) -> Vec<Action> {
        std::thread::sleep(std::time::Duration::from_millis(50));
        self.actions.try_iter().collect()
    }
}

/// 동작에 `PartialEq`가 없어서 모양(Debug)으로 견준다.
fn same(a: &[Action], b: &[Action]) {
    assert_eq!(format!("{a:#?}"), format!("{b:#?}"));
}

/// 시험 데이터: 기본 + c1에서 리뷰어가 한 번 말했다(지금은 떠 있지 않음).
fn card_fixture() -> BoardSnapshot {
    let mut s = fixture();
    s.recent.push(ev(
        6,
        "project/p1/card/c1",
        "msg.report",
        json!({"text": "리뷰 의견을 남겼습니다.", "bot": "reviewer", "actor": {"bot": "reviewer", "instance": "r-1"}}),
    ));
    s
}

/// 카드를 열고 머리가 뜰 때까지 기다린다.
fn open(snap: BoardSnapshot, which: &str, title: &str) -> CardApp {
    let mut app = start_card(snap);
    app.ui.press(&format!("label:t:{which}")).unwrap();
    app.ui.wait_for(&format!("text:{title}")).unwrap();
    app
}

fn has(sent: &[Action], f: impl Fn(&Action) -> bool) -> bool {
    sent.iter().any(f)
}

#[test]
fn opening_shows_head_and_loads_card() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    let sent = app.sent();
    assert!(
        has(&sent, |a| matches!(a, Action::LoadCard(c) if c == C1)),
        "{sent:?}"
    );
    assert!(
        has(
            &sent,
            |a| matches!(a, Action::LoadHistory { key, .. } if key == "project/p1/card/c1")
        ),
        "{sent:?}"
    );
    app.ui.settle();
    let screen = app.ui.screen();
    // 상태(권한 요청이 있어 확인 필요) · 프로젝트 · 브랜치
    assert!(screen.matches("text:확인 필요").unwrap());
    assert!(screen.matches("text:결제").unwrap());
    assert!(screen.matches("text:jc/c1").unwrap());
    // 단계 진행선: 기본 단계와 카드의 단계.
    assert!(screen.matches("text:구체화").unwrap());
    assert!(screen.matches("text:작업 중").unwrap());
    // 행동 단추(떠 있는 워커가 있고 끝나지 않았다).
    for l in ["봇 멈추기", "다음 단계", "PR", "폴더", "터미널", "끝내기"] {
        assert!(screen.matches(&format!("label:{l}")).unwrap(), "{l}");
    }
    // 추가 봇이 꺼져 있으면 봇 부르기가 없다.
    assert!(!screen.matches("label:+ 봇 부르기").unwrap());
    // 참여 봇: 떠 있는 워커와 말했던 리뷰어. 탭 셋.
    assert!(screen.matches("id:member-worker").unwrap());
    assert!(screen.matches("id:member-reviewer").unwrap());
    for l in ["대화", "변경사항", "목표"] {
        assert!(screen.matches(&format!("label:{l}")).unwrap(), "{l}");
    }
}

#[test]
fn action_buttons_send_actions() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.sent();
    app.ui.press("label:봇 멈추기").unwrap();
    app.ui.press("label:다음 단계").unwrap();
    app.ui.press("label:끝내기").unwrap();
    app.ui.press("label:폴더").unwrap();
    app.ui.press("label:터미널").unwrap();
    app.ui.settle();
    let sent = app.sent();
    same(
        &sent,
        &[
            Action::StopInstance("w-1".into()),
            Action::Advance(C1.into()),
            Action::SetStatus {
                card: C1.into(),
                status: "done".into(),
            },
            Action::OpenFolder {
                card: Some(C1.into()),
                terminal: false,
            },
            Action::OpenFolder {
                card: Some(C1.into()),
                terminal: true,
            },
        ],
    );
}

#[test]
fn stage_path_moves_the_card() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.sent();
    // 지금 단계는 누를 수 없고, 다른 단계를 누르면 그리로 옮긴다(끌기 없이: 휴대폰·키보드).
    assert!(!app.ui.shows("label:작업 중 단계로 옮기기"));
    app.ui
        .press("id:stage-path >> label:구현 단계로 옮기기")
        .unwrap();
    app.ui.settle();
    same(
        &app.sent(),
        &[Action::MoveStage {
            card: C1.into(),
            stage: "implement".into(),
        }],
    );
}

#[test]
fn pr_button_asks_the_live_bot_and_returns_to_thread() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.press("label:목표").unwrap();
    app.ui.wait_for("목표를 불러오는 중입니다").unwrap();
    app.sent();
    app.ui.press("label:PR").unwrap();
    app.ui.wait_for("PR을 만들어 달라고 전했습니다").unwrap();
    let sent = app.sent();
    same(
        &sent,
        &[Action::SendInstance {
            instance: "w-1".into(),
            text: PR_PROMPT.into(),
        }],
    );
    // 대화 탭으로 돌아왔다(컴포저가 보인다).
    app.ui.wait_for("id:composer").unwrap();
}

#[test]
fn done_card_hides_advance_and_finish() {
    let mut s = card_fixture();
    s.cards.iter_mut().find(|c| c.id == "c3").unwrap().status = "done".into();
    let mut app = open(s, "c3", "환불 API 정리");
    app.ui.settle();
    let screen = app.ui.screen();
    assert!(screen.matches("text:끝남").unwrap());
    assert!(!screen.matches("label:다음 단계").unwrap());
    assert!(!screen.matches("label:끝내기").unwrap());
    // 떠 있는 봇이 없으니 멈추기도 없다.
    assert!(!screen.matches("label:봇 멈추기").unwrap());
    assert!(screen.matches("label:PR").unwrap());
}

#[test]
fn close_button_closes_the_panel() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.press("label:카드 닫기").unwrap();
    app.ui
        .wait_for_gone(
            "text:쿠폰 중복 적용 버그",
            std::time::Duration::from_secs(5),
        )
        .unwrap();
    assert!(!app.ui.screen().matches("id:composer").unwrap());
}

#[test]
fn thread_shows_card_talk_and_sends_to_live_worker() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.wait_for("원인을 찾았습니다.").unwrap();
    assert!(app.ui.screen().shows("리뷰 의견을 남겼습니다."));
    // 떠 있는 워커에게 말한다.
    assert_eq!(
        app.ui.screen().input_text("text:워커에게 말하기").unwrap(),
        Some("")
    );
    app.sent();
    app.ui.type_text("id:composer", "테스트도 돌려 줘").unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    same(
        &app.sent(),
        &[Action::SendInstance {
            instance: "w-1".into(),
            text: "테스트도 돌려 줘".into(),
        }],
    );
    assert_eq!(app.ui.screen().input_text("id:composer").unwrap(), Some(""));
}

#[test]
fn picking_a_member_talks_to_it_and_wakes_it() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.press("id:member-reviewer").unwrap();
    app.ui
        .wait_for("text:리뷰어에게 말하기 · 쉬고 있으면 깨워서 전합니다")
        .unwrap();
    app.sent();
    app.ui.type_text("id:composer", "다시 봐 줘").unwrap();
    app.ui.press("label:보내기").unwrap();
    app.ui.wait_for("리뷰어를 깨워 말을 전합니다").unwrap();
    let sent = app.sent();
    same(
        &sent,
        &[Action::StartWorker {
            project: "p1".into(),
            card: C1.into(),
            bot: "reviewer".into(),
            agent: None,
            then_send: Some("다시 봐 줘".into()),
        }],
    );
    // 다시 워커를 고르면 떠 있는 워커에게 말한다.
    app.ui.press("id:member-worker").unwrap();
    app.ui.wait_for("text:워커에게 말하기").unwrap();
}

#[test]
fn empty_thread_shows_hint_and_wakes_worker() {
    let mut app = open(card_fixture(), "c3", "환불 API 정리");
    app.ui.wait_for("아직 대화가 없습니다").unwrap();
    assert!(app.ui.screen().matches("text:대기").unwrap());
    app.sent();
    app.ui
        .type_text("id:composer", "환불 API를 정리해 줘")
        .unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.wait_for("워커를 깨워 말을 전합니다").unwrap();
    let sent = app.sent();
    assert!(
        has(
            &sent,
            |a| matches!(a, Action::StartWorker { card, bot, then_send: Some(t), .. }
            if card == C3 && bot == "worker" && t == "환불 API를 정리해 줘")
        ),
        "{sent:?}"
    );
}

#[test]
fn bot_menu_invites_a_bot() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.press("label:t:extra").unwrap();
    app.ui.wait_for("label:+ 봇 부르기").unwrap();
    app.ui.press("label:+ 봇 부르기").unwrap();
    // 서버가 봇 목록을 주기 전에는 기본 봇 셋.
    app.ui.wait_for("id:invite-researcher").unwrap();
    assert!(app.ui.screen().matches("id:invite-worker").unwrap());
    assert!(app.ui.screen().matches("label:닫기").unwrap());
    app.sent();
    app.ui.press("label:리서처 부르기").unwrap();
    app.ui
        .wait_for_gone("id:invite-researcher", std::time::Duration::from_secs(5))
        .unwrap();
    let sent = app.sent();
    same(
        &sent,
        &[Action::StartWorker {
            project: "p1".into(),
            card: C1.into(),
            bot: "researcher".into(),
            agent: None,
            then_send: None,
        }],
    );
    // 서버가 준 봇 목록(오케스트레이터는 뺀다)으로 다시 연다.
    let bot = |n: &str| BotInfo {
        name: n.into(),
        ..Default::default()
    };
    app.outcomes
        .send(Outcome::Agents(
            vec![],
            vec![bot("orchestrator"), bot("designer")],
        ))
        .unwrap();
    app.ui.settle();
    // 메뉴는 열 때의 봇 목록으로 그려진다. 결과가 앱에 닿기 전에 열었으면 닫고 다시 연다.
    let mut shown = false;
    for _ in 0..20 {
        app.ui.press("label:+ 봇 부르기").unwrap();
        app.ui.settle();
        if app
            .ui
            .wait_for_within("id:invite-designer", std::time::Duration::from_millis(250))
            .is_ok()
        {
            shown = true;
            break;
        }
        app.ui.press("label:닫기").unwrap();
        app.ui.settle();
    }
    assert!(shown, "서버가 준 봇 목록이 메뉴에 오지 않았다");
    assert!(!app.ui.screen().matches("id:invite-orchestrator").unwrap());
    assert!(!app.ui.screen().matches("id:invite-worker").unwrap());
    // 닫기로 메뉴를 접는다.
    app.ui.press("label:닫기").unwrap();
    app.ui
        .wait_for_gone("id:invite-designer", std::time::Duration::from_secs(5))
        .unwrap();
}

const DIFF: &str = "## repo\n?? notes.md\ndiff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n fn keep() {}\n-fn apply_once() {}\n+fn apply_coupon_once() {}\n fn tail() {}\n";

#[test]
fn changes_tab_loads_and_shows_the_diff() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.sent();
    app.ui.press("label:변경사항").unwrap();
    app.ui.wait_for("변경사항을 읽는 중입니다").unwrap();
    let sent = app.sent();
    same(&sent, &[Action::LoadDiff(C1.into())]);
    // 컴포저는 대화 탭에만 있다.
    assert!(!app.ui.screen().matches("id:composer").unwrap());
    app.outcomes
        .send(Outcome::Diff {
            card: C1.into(),
            text: DIFF.into(),
        })
        .unwrap();
    app.ui.wait_for("파일 1개").unwrap();
    app.ui.wait_for("text:fn apply_coupon_once() {}").unwrap();
    let screen = app.ui.screen();
    assert!(screen.matches("text:fn apply_once() {}").unwrap());
    // 탭 옆, 요약 줄, 파일 머리의 +/−.
    assert_eq!(screen.count("text:+1").unwrap(), 3);
    assert_eq!(screen.count("text:−1").unwrap(), 3);
    // git에 아직 없는 새 파일.
    assert!(screen.matches("text:notes.md").unwrap());
    // 파일 머리(경로)를 누르면 그 파일을 접는다.
    app.ui.press("label:src/lib.rs").unwrap();
    app.ui
        .wait_for_gone(
            "text:fn apply_coupon_once() {}",
            std::time::Duration::from_secs(5),
        )
        .unwrap();
    app.ui.press("label:src/lib.rs").unwrap();
    app.ui.wait_for("text:fn apply_coupon_once() {}").unwrap();
    app.sent();
    // 새로고침(터미널은 머리의 행동 줄에만 있다).
    app.ui.press("id:diff-refresh").unwrap();
    app.ui.settle();
    same(&app.sent(), &[Action::LoadDiff(C1.into())]);
}

#[test]
fn empty_diff_says_nothing_changed() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.press("label:변경사항").unwrap();
    app.outcomes
        .send(Outcome::Diff {
            card: C1.into(),
            text: String::new(),
        })
        .unwrap();
    app.ui.wait_for("바뀐 것이 없습니다").unwrap();
    assert!(app.ui.screen().shows("파일 0개"));
}

#[test]
fn goal_tab_shows_card_markdown_and_its_stages() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.sent();
    app.ui.press("label:목표").unwrap();
    app.ui.wait_for("목표를 불러오는 중입니다").unwrap();
    let sent = app.sent();
    assert!(
        has(&sent, |a| matches!(a, Action::LoadCard(c) if c == C1)),
        "{sent:?}"
    );
    app.outcomes
        .send(Outcome::Card(CardDetail {
            path: C1.into(),
            markdown: "---\nid: c1\ntitle: 쿠폰 중복 적용 버그\n---\n\n# 쿠폰 버그\n\n쿠폰은 **한 번만** 적용된다.".into(),
            stages: vec!["refine".into(), "작업 중".into(), "review-x".into()],
            repos: vec![],
            previews: vec![],
        }))
        .unwrap();
    app.ui.wait_for("쿠폰 버그").unwrap();
    // 앞머리(YAML)는 보이지 않는다.
    let texts = app.ui.screen().texts().join("\n");
    assert!(!texts.contains("id: c1"), "{texts}");
    // 카드가 정한 단계 경로를 쓴다(기본 단계 "구현"은 빠진다).
    app.ui.wait_for("text:review-x").unwrap();
    assert!(!app.ui.screen().matches("text:구현").unwrap());
}

#[test]
fn draft_survives_tab_switch() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    app.ui.type_text("id:composer", "적던 말").unwrap();
    app.ui.press("label:목표").unwrap();
    app.ui
        .wait_for_gone("id:composer", std::time::Duration::from_secs(5))
        .unwrap();
    app.ui.press("label:대화").unwrap();
    app.ui.wait_for("id:composer").unwrap();
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("적던 말")
    );
}

#[test]
fn removed_card_and_live_status() {
    let mut app = open(card_fixture(), "c3", "환불 API 정리");
    // 워커가 붙으면 일하는 중 알약과 멈추기 단추가 생긴다.
    let mut s = card_fixture();
    s.instances.push(Instance {
        id: "w-3".into(),
        role: "worker".into(),
        agent: "claude".into(),
        state: "busy".into(),
        bot: "worker".into(),
        card: Some(C3.into()),
        project: "p1".into(),
        turns: 1,
    });
    app.live.replace(s);
    app.ui.wait_for("label:봇 멈추기").unwrap();
    assert!(app.ui.screen().matches("text:일하는 중").unwrap());
    // 카드가 사라지면 안내만 보인다.
    let mut s = card_fixture();
    s.cards.retain(|c| c.id != "c3");
    app.live.replace(s);
    app.ui.wait_for("카드를 찾을 수 없습니다").unwrap();
}

#[test]
fn preview_button_opens_the_dev_server() {
    let mut app = open(card_fixture(), "c1", "쿠폰 중복 적용 버그");
    assert!(!app.ui.screen().matches("id:preview:c1-web").unwrap());
    app.outcomes
        .send(Outcome::Card(CardDetail {
            path: C1.into(),
            markdown: String::new(),
            stages: vec![],
            repos: vec![],
            previews: vec![PreviewLink {
                name: "c1-web".into(),
                target_port: 5173,
                listen_port: 4800,
            }],
        }))
        .unwrap();
    app.ui.wait_for("id:preview:c1-web").unwrap();
    app.sent();
    app.ui.press("id:preview:c1-web").unwrap();
    let sent = app.sent();
    assert!(
        has(
            &sent,
            |a| matches!(a, Action::OpenPreview(n) if n == "c1-web")
        ),
        "{sent:?}"
    );
}
