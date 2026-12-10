//! 설정 화면: 탭, 시작 화면, 스위치(설정 파일에 남는다), 업데이트, 로그, 에이전트·봇, 연결, 기기.
mod common;
use common::*;
use jc_client_core::board::{AgentInfo, BotInfo, ConnectorInfo, DeviceInfo, PairingOffer, Project};
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::prefs;
use nsh_core::{Checked, Command};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// 설정 파일 위치를 환경 변수로 정하므로, 이 파일의 시험은 하나씩 돈다.
static ONE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 설정 화면을 연다. 처음 뜰 때 보낸 동작은 비운다.
fn open(snap: jc_client_core::board::BoardSnapshot) -> App {
    let mut app = start(snap);
    app.ui.press("label:설정").unwrap();
    app.ui.wait_for("앱을 열면 먼저 볼 화면").unwrap();
    let _ = app.sent();
    app
}

fn tab(app: &mut App, label: &str) {
    app.ui.press(&format!("label:{label}")).unwrap();
    app.ui.settle();
}

fn checked(app: &App, sel: &str) -> bool {
    app.ui.screen().accessibility_state(sel).unwrap().checked == Some(Checked::True)
}

fn feed(app: &mut App, o: Outcome) {
    app.outcomes.send(o).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
}

/// 프로젝트가 둘인 보드.
fn two_projects() -> jc_client_core::board::BoardSnapshot {
    let mut s = fixture();
    s.projects.push(Project {
        slug: "p2".into(),
        name: "검색".into(),
        cards: 0,
    });
    s
}

fn agents() -> Outcome {
    let a = |name: &str, installed: bool| AgentInfo {
        name: name.into(),
        installed,
        version: if installed {
            "1.2.3".into()
        } else {
            String::new()
        },
        detail: if installed {
            "(로그인됨)".into()
        } else {
            String::new()
        },
    };
    Outcome::Agents(
        vec![a("claude", true), a("opencode", true), a("codex", false)],
        vec![
            BotInfo {
                name: "worker".into(),
                agent: "claude".into(),
                model: "opus".into(),
            },
            BotInfo {
                name: "reviewer".into(),
                agent: "opencode".into(),
                model: String::new(),
            },
        ],
    )
}

fn connectors() -> Outcome {
    Outcome::Connectors(vec![
        ConnectorInfo {
            name: "slack-c1".into(),
            project: "p1".into(),
            preset: "slack".into(),
            enabled: true,
            can_reply: true,
            status: Some((true, "메시지 3건을 가져왔습니다".into())),
        },
        ConnectorInfo {
            name: "mail".into(),
            project: "p1".into(),
            preset: "custom".into(),
            enabled: true,
            can_reply: false,
            status: Some((false, "npx를 찾지 못했습니다".into())),
        },
    ])
}

#[test]
fn tabs_switch_and_reload_lists() {
    let _g = lock();
    let mut app = open(fixture());
    assert!(app.ui.screen().selected("label:일반").unwrap());
    assert!(app.ui.screen().shows("진입점과 알림"));

    tab(&mut app, "연결");
    app.ui.wait_for("연결된 출처").unwrap();
    assert!(app.ui.screen().selected("label:연결").unwrap());
    assert!(!app.ui.screen().selected("label:일반").unwrap());
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadConnectors)),
        "{sent:?}"
    );
    // 첫 답이 와야 빈 안내를 보인다(그 전에는 자리만 깜박인다).
    feed(&mut app, Outcome::Connectors(vec![]));
    app.ui
        .wait_for("아직 연결이 없습니다. 아래에서 Slack 채널을 연결하세요.")
        .unwrap();

    tab(&mut app, "에이전트·봇");
    app.ui.wait_for("확인하는 중…").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadAgents)),
        "{sent:?}"
    );

    tab(&mut app, "일반");
    app.ui.wait_for("앱을 열면 먼저 볼 화면").unwrap();
    assert!(app.sent().is_empty());
}

#[test]
fn start_screen_choice_is_saved() {
    let _g = lock();
    let mut app = open(fixture());
    assert!(checked(&app, "id:start-orchestrator"));
    app.ui.press("id:start-board").unwrap();
    app.ui.settle();
    assert!(checked(&app, "id:start-board"));
    assert!(!checked(&app, "id:start-orchestrator"));
    assert_eq!(prefs::load_start_screen(), prefs::StartScreen::Board);

    app.ui.press("id:start-last").unwrap();
    app.ui.settle();
    assert!(checked(&app, "id:start-last"));
    assert_eq!(prefs::load_start_screen(), prefs::StartScreen::Last);
}

#[test]
fn switches_toggle_and_persist() {
    let _g = lock();
    let mut app = open(fixture());
    // 기본값: 확인 요청부터 켬, 확인 요청 알림 켬, 완료 알림 끔, 추가 봇 끔.
    assert!(checked(&app, "label:기다리는 일이 있으면 확인 요청부터"));
    assert!(checked(&app, "label:확인 요청 알림"));
    assert!(!checked(&app, "label:완료 알림"));
    assert!(!checked(&app, "label:리뷰어와 리서처 쓰기"));

    app.ui.press("label:완료 알림").unwrap();
    app.ui.settle();
    assert!(checked(&app, "label:완료 알림"));
    assert!(prefs::get_bool("notify_done", false));

    app.ui.press("label:확인 요청 알림").unwrap();
    app.ui.settle();
    assert!(!checked(&app, "label:확인 요청 알림"));
    assert!(!prefs::get_bool("notify_inbox", true));

    app.ui
        .press("label:기다리는 일이 있으면 확인 요청부터")
        .unwrap();
    app.ui.settle();
    assert!(!prefs::get_bool("inbox_first", true));

    app.ui.press("label:리뷰어와 리서처 쓰기").unwrap();
    app.ui.settle();
    assert!(checked(&app, "label:리뷰어와 리서처 쓰기"));
    assert!(prefs::load_extra_bots());

    app.ui.press("label:완료 알림").unwrap();
    app.ui.settle();
    assert!(!checked(&app, "label:완료 알림"));
    assert!(!prefs::get_bool("notify_done", true));
}

#[test]
fn update_check_and_install() {
    let _g = lock();
    let mut app = open(fixture());
    app.ui.press("label:업데이트 확인").unwrap();
    app.ui.wait_for("업데이트를 확인하는 중…").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::CheckUpdate(true))),
        "{sent:?}"
    );

    feed(
        &mut app,
        Outcome::Update {
            latest: Some("v9.9.9".into()),
            manual: true,
        },
    );
    app.ui.wait_for("새 판 v9.9.9").unwrap();
    app.ui.press("id:version >> label:업데이트 설치").unwrap();
    app.ui.wait_for("id:version >> label:설치하는 중…").unwrap();
    // 설치하는 동안 단추는 눌리지 않아 한 번만 보낸다.
    assert!(app.ui.press("id:version >> label:설치하는 중…").is_err());
    let sent = app.sent();
    assert_eq!(
        sent.iter()
            .filter(|a| matches!(a, Action::RunUpdate))
            .count(),
        1,
        "{sent:?}"
    );

    // 설치가 끝나면 확인 단추로 돌아간다.
    feed(&mut app, Outcome::Info("업데이트를 설치했습니다".into()));
    app.ui.wait_for("label:업데이트 확인").unwrap();
    assert!(!app.ui.screen().shows("새 판 v9.9.9"));
}

#[test]
fn update_error_lets_you_retry() {
    let _g = lock();
    let mut app = open(fixture());
    feed(
        &mut app,
        Outcome::Update {
            latest: Some("v2.0.0".into()),
            manual: false,
        },
    );
    app.ui.press("id:version >> label:업데이트 설치").unwrap();
    app.ui.wait_for("id:version >> label:설치하는 중…").unwrap();
    feed(
        &mut app,
        Outcome::Error("업데이트 실패: 내려받지 못했습니다".into()),
    );
    app.ui
        .wait_for("id:version >> label:업데이트 설치")
        .unwrap();
    let _ = app.sent();
    app.ui.press("id:version >> label:업데이트 설치").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::RunUpdate)),
        "{sent:?}"
    );
}

#[test]
fn backend_about_and_logs() {
    let _g = lock();
    let mut app = open(fixture());
    let s = app.ui.screen();
    assert!(s.shows(&format!("jadecode {}", jc_proto::version::VERSION)));
    assert!(s.shows("따로 떠 있는 서버에 붙어 있습니다"));
    assert!(s.shows("연결됨"));

    app.ui.press("label:정보").unwrap();
    app.ui
        .wait_for(&format!(
            "jadecode {} · 오프라인",
            jc_proto::version::VERSION
        ))
        .unwrap();

    // 파일을 열 수 없는 플랫폼이면 알린다.
    app.ui.press("label:로그 폴더 열기").unwrap();
    app.ui
        .wait_for("text:/^로그 폴더를 열지 못했습니다/")
        .unwrap();
    assert!(app.ui.screen().file_requests().is_empty());

    app.ui
        .set_environment("파일 요청", |e| e.file_requests = true)
        .unwrap();
    app.ui.press("label:로그 폴더 열기").unwrap();
    app.ui.settle();
    let opened: Vec<_> = app
        .ui
        .screen()
        .file_requests()
        .iter()
        .filter_map(|r| match r {
            nsh_core::file_dialog::FileRequest::OpenPath(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(opened[0].ends_with("jadecode"), "{opened:?}");
    assert!(opened[0].is_dir(), "로그 폴더를 만들고 연다");
}

#[test]
fn agents_bots_and_choice() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "에이전트·봇");
    feed(&mut app, agents());
    app.ui.wait_for("1.2.3 (로그인됨)").unwrap();
    let s = app.ui.screen();
    assert!(s.shows("설치되지 않았습니다"));
    assert_eq!(s.count("text:설치됨").unwrap(), 2);
    assert_eq!(s.count("text:설치되지 않음").unwrap(), 1);
    assert!(s.matches("id:bot:worker").unwrap());
    assert!(s.matches("id:bot:reviewer").unwrap());
    assert!(s.shows(" · opus") || s.texts().iter().any(|t| t.ends_with(" · opus")));

    // 새 일에 쓸 에이전트: 설치된 것만, 기본이 먼저 골라져 있다.
    assert!(s.selected("id:agent-choice:").unwrap());
    assert!(!s.matches("id:agent-choice:codex").unwrap());
    app.ui.press("id:agent-choice:opencode").unwrap();
    app.ui.settle();
    assert!(
        app.ui
            .screen()
            .selected("id:agent-choice:opencode")
            .unwrap()
    );
    assert!(!app.ui.screen().selected("id:agent-choice:").unwrap());
}

#[test]
fn running_bots_open_and_stop() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "에이전트·봇");
    app.ui.wait_for("id:inst:w-1").unwrap();
    assert!(app.ui.screen().shows("실행 중인 봇"));
    let _ = app.sent();

    // 멈추기는 두 번 눌러야 한다.
    app.ui.press("id:inst:w-1 >> label:멈추기").unwrap();
    app.ui.settle();
    assert!(app.sent().is_empty());
    app.ui.press("id:inst:w-1 >> label:정말 멈추기").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::StopInstance(i) if i == "w-1")),
        "{sent:?}"
    );

    app.ui.press("id:inst:w-1 >> label:열기").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCard(p) if p == "work/p1/c1")),
        "{sent:?}"
    );
}

#[test]
fn connector_actions() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "연결");
    feed(&mut app, connectors());
    app.ui.wait_for("id:conn:slack-c1").unwrap();
    let s = app.ui.screen();
    assert!(s.shows("메시지 3건을 가져왔습니다"));
    assert!(s.shows("정상"));
    assert!(s.shows("오류"));
    assert!(s.shows("slack · p1 · 회신 가능"));
    assert!(s.shows("custom · p1"));
    let _ = app.sent();

    app.ui.press("id:conn:slack-c1 >> label:동기화").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::SyncConnectors(Some(n)), Action::LoadConnectors] if n == "slack-c1"),
        "{sent:?}"
    );

    app.ui.press("id:conn:mail >> label:시험").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::TestConnector(n), Action::LoadConnectors] if n == "mail"),
        "{sent:?}"
    );

    app.ui.press("id:conn:mail >> label:지우기").unwrap();
    app.ui.settle();
    assert!(app.sent().is_empty());
    app.ui.press("id:conn:mail >> label:정말 지우기").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::RemoveConnector(n), Action::LoadConnectors] if n == "mail"),
        "{sent:?}"
    );
}

#[test]
fn slack_form_enter_moves_then_saves() {
    let _g = lock();
    let mut app = open(two_projects());
    tab(&mut app, "연결");
    app.ui.wait_for("id:conn-token").unwrap();
    let _ = app.sent();
    // 보던 프로젝트(p1)가 먼저 골라져 있다. p2로 바꾼다.
    assert!(app.ui.screen().selected("id:conn-proj:p1").unwrap());
    app.ui.press("id:conn-proj:p2").unwrap();
    app.ui.settle();
    assert!(app.ui.screen().selected("id:conn-proj:p2").unwrap());
    assert!(!app.ui.screen().selected("id:conn-proj:p1").unwrap());

    app.ui.clear_commands();
    app.ui.type_text("id:conn-token", "xoxb-1").unwrap();
    app.ui.submit("id:conn-token").unwrap();
    let team = app.ui.screen().id("id:conn-team").unwrap();
    assert!(
        app.ui
            .screen()
            .commands()
            .iter()
            .any(|(id, c)| *id == team && *c == Command::Focus),
        "Enter가 워크스페이스 칸으로 옮기지 않았다"
    );
    app.ui.type_text("id:conn-team", "T1").unwrap();
    app.ui.submit("id:conn-team").unwrap();
    let channel = app.ui.screen().id("id:conn-channel").unwrap();
    assert!(
        app.ui
            .screen()
            .commands()
            .iter()
            .any(|(id, c)| *id == channel && *c == Command::Focus)
    );
    let sent = app.sent();
    assert!(
        sent.is_empty(),
        "마지막 칸 전에는 저장하지 않는다: {sent:?}"
    );

    app.ui.type_text("id:conn-channel", " C77 ").unwrap();
    app.ui.submit("id:conn-channel").unwrap();
    app.ui
        .wait_for(
            "연결을 저장하고 처음 동기화하는 중입니다 (npx가 처음 받는 데 시간이 걸릴 수 있습니다)",
        )
        .unwrap();
    let sent = app.sent();
    let save = sent
        .iter()
        .find_map(|a| match a {
            Action::SaveConnector {
                name,
                project,
                preset,
                fields,
            } => Some((
                name.clone(),
                project.clone(),
                preset.clone(),
                fields.clone(),
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("저장하지 않았다: {sent:?}"));
    assert_eq!(save.0, "slack-c77");
    assert_eq!(save.1, "p2");
    assert_eq!(save.2, "slack");
    assert_eq!(
        save.3,
        serde_json::json!({"token": "xoxb-1", "team_id": "T1", "channel_id": "C77"})
    );
    assert!(sent.iter().any(|a| matches!(a, Action::LoadConnectors)));
    // 토큰 칸만 비운다.
    assert_eq!(
        app.ui.screen().input_text("id:conn-token").unwrap(),
        Some("")
    );
    assert_eq!(
        app.ui.screen().input_text("id:conn-team").unwrap(),
        Some("T1")
    );
    assert_eq!(
        app.ui.screen().input_text("id:conn-channel").unwrap(),
        Some(" C77 ")
    );
}

#[test]
fn slack_form_needs_token_and_channel() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "연결");
    app.ui.wait_for("id:conn-channel").unwrap();
    app.ui.type_text("id:conn-channel", "C1").unwrap();
    app.ui.press("label:저장하고 연결").unwrap();
    app.ui.wait_for("봇 토큰과 채널 ID를 넣으세요").unwrap();
    let sent = app.sent();
    assert!(
        !sent
            .iter()
            .any(|a| matches!(a, Action::SaveConnector { .. })),
        "{sent:?}"
    );
    assert_eq!(
        app.ui.screen().input_text("id:conn-channel").unwrap(),
        Some("C1")
    );
}

#[test]
fn save_button_keeps_composing_text() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "연결");
    app.ui.wait_for("id:conn-token").unwrap();
    app.ui.type_text("id:conn-token", "xoxb-2").unwrap();
    app.ui.type_text("id:conn-channel", "채널").unwrap();
    // 조합 중인 음절이 남은 채로 저장 단추를 누른다.
    app.ui.compose("id:conn-channel", "하").unwrap();
    app.ui.press("label:저장하고 연결").unwrap();
    let sent = app.sent();
    let fields = sent
        .iter()
        .find_map(|a| match a {
            Action::SaveConnector {
                fields, project, ..
            } => Some((fields.clone(), project.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("저장하지 않았다: {sent:?}"));
    assert_eq!(fields.0["channel_id"], "채널하");
    assert_eq!(fields.1, "p1");
}

#[test]
fn paired_phone_does_not_see_admin_only_controls() {
    let _l = lock();
    let mut snap = fixture();
    snap.scope = "act".into();
    let mut app = open(snap);
    let screen = app.ui.screen();
    assert!(screen.shows("일반"));
    assert!(
        !screen.matches("label:연결").unwrap(),
        "{:?}",
        screen.texts()
    );
    assert!(screen.shows("에이전트·봇"));
    assert!(!screen.matches("label:새 프로젝트").unwrap());
    // 관리자 연결이면 보인다.
    app.ui.press("label:보드").unwrap();
    app.ui.wait_for("id:kanban").unwrap();
    assert!(!app.ui.screen().matches("label:지금 동기화").unwrap());
}

#[test]
fn admin_connection_sees_connectors() {
    let _l = lock();
    let app = open(fixture());
    let screen = app.ui.screen();
    assert!(screen.matches("label:연결").unwrap());
    assert!(screen.matches("label:새 프로젝트").unwrap());
}

fn devices() -> Outcome {
    Outcome::Devices(vec![
        DeviceInfo {
            id: "dev_a".into(),
            name: "내 폰".into(),
            platform: "android".into(),
            scopes: vec!["read".into(), "act".into()],
            last_seen_ms: 1,
            node: "pixel-8".into(),
            ..Default::default()
        },
        DeviceInfo {
            id: "dev_b".into(),
            name: "옛 폰".into(),
            platform: "ios".into(),
            revoked: true,
            ..Default::default()
        },
    ])
}

fn offer(listening: Option<&str>) -> Outcome {
    Outcome::Pairing(PairingOffer {
        display: "ABCD-EFGH".into(),
        uri: "jadecode://pair?host=100.64.0.9&port=7810&ws=ws_1&v=2#code=ABCDEFGH".into(),
        expires_ms: jc_app::state::now_ms() + 300_000,
        listening: listening.map(String::from),
    })
}

#[test]
fn devices_tab_lists_renames_and_revokes() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "기기");
    let sent = app.sent();
    assert!(matches!(&sent[..], [Action::LoadDevices]), "{sent:?}");
    feed(&mut app, Outcome::Devices(vec![]));
    app.ui
        .wait_for("text:/^아직 짝지은 기기가 없습니다/")
        .unwrap();

    feed(&mut app, devices());
    app.ui.wait_for("id:device:dev_a").unwrap();
    let s = app.ui.screen();
    assert!(s.shows("짝지은 기기"), "{:?}", s.texts());
    assert!(s.shows("1"), "{:?}", s.texts());
    assert!(s.shows("사용 중"));
    assert!(s.shows("해지됨"));
    assert!(
        s.texts()
            .iter()
            .any(|t| t.contains("android") && t.contains("tailnet pixel-8"))
    );
    // 해지한 기기에는 단추가 없다.
    assert!(!s.matches("id:device:dev_b >> label:해지").unwrap());

    // 해지는 두 번 눌러야 한다.
    app.ui.press("id:device:dev_a >> label:해지").unwrap();
    app.ui.settle();
    assert!(app.sent().is_empty());
    app.ui.press("id:device:dev_a >> label:정말 해지").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::RevokeDevice(id), Action::LoadDevices] if id == "dev_a"),
        "{sent:?}"
    );

    app.ui
        .press("id:device:dev_a >> label:이름 바꾸기")
        .unwrap();
    app.ui.wait_for("id:device-name").unwrap();
    app.ui.type_text("id:device-name", " 2").unwrap();
    app.ui.submit("id:device-name").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::RenameDevice { id, name }, Action::LoadDevices]
            if id == "dev_a" && name == "내 폰 2"),
        "{sent:?}"
    );
    app.ui.settle();
    assert!(!app.ui.screen().matches("id:device-name").unwrap());
}

#[test]
fn pairing_shows_a_qr_and_warns_when_unreachable() {
    let _g = lock();
    let mut app = open(fixture());
    tab(&mut app, "기기");
    let _ = app.sent();
    // 따로 떠 있는 서버에서는 휴대폰 접속 스위치가 없다.
    assert!(!app.ui.screen().matches("id:phone-listen").unwrap());

    app.ui.press("id:pair-create").unwrap();
    let sent = app.sent();
    assert!(
        matches!(&sent[..], [Action::CreatePairing { .. }]),
        "{sent:?}"
    );

    feed(&mut app, offer(None));
    app.ui.wait_for("id:pair-qr").unwrap();
    let s = app.ui.screen();
    assert!(s.shows("ABCD-EFGH"));
    assert!(s.shows("5분 안에 쓰세요"), "{:?}", s.texts());
    assert!(s.matches("id:pair-unreachable").unwrap());
    assert!(
        s.texts()
            .iter()
            .any(|t| t.contains("jadecode server --port"))
    );
    // 짝짓기 코드를 받으면 목록도 다시 읽는다.
    let sent = app.sent();
    assert!(matches!(&sent[..], [Action::LoadDevices]), "{sent:?}");

    feed(&mut app, offer(Some("0.0.0.0:7810")));
    app.ui.settle();
    assert!(!app.ui.screen().matches("id:pair-unreachable").unwrap());

    app.ui.press("id:pairing >> label:닫기").unwrap();
    app.ui.wait_for("id:pair-create").unwrap();
}

#[test]
fn embedded_backend_can_take_phones() {
    let _g = lock();
    let mut app = start_with(fixture(), |b| b.backend.embedded = true);
    app.ui.press("label:설정").unwrap();
    app.ui.wait_for("앱을 열면 먼저 볼 화면").unwrap();
    tab(&mut app, "기기");
    app.ui.wait_for("id:phone-listen").unwrap();
    assert!(!checked(&app, "id:phone-listen"));
    assert_eq!(prefs::phone_listen(), None);

    app.ui.press("id:phone-listen").unwrap();
    app.ui.settle();
    assert!(checked(&app, "id:phone-listen"));
    assert_eq!(
        prefs::phone_listen().as_deref(),
        Some(prefs::PHONE_LISTEN_DEFAULT)
    );
    app.ui
        .wait_for("text:/^앱을 다시 열면 로컬 백엔드를/")
        .unwrap();

    // 로컬 백엔드에서 닿지 않으면 스위치를 켜라고 안내한다.
    feed(&mut app, offer(None));
    app.ui.wait_for("id:pair-unreachable").unwrap();
    assert!(
        app.ui
            .screen()
            .texts()
            .iter()
            .any(|t| t.contains("휴대폰 접속을 켜고"))
    );

    app.ui.press("id:phone-listen").unwrap();
    app.ui.settle();
    assert_eq!(prefs::phone_listen(), None);
}

#[test]
fn phone_access_note_shows_the_open_address() {
    let _g = lock();
    let mut app = start_with(fixture(), |b| {
        b.backend.embedded = true;
        b.backend.listening = Some("0.0.0.0:7812".into());
    });
    app.ui.press("label:설정").unwrap();
    app.ui.wait_for("앱을 열면 먼저 볼 화면").unwrap();
    tab(&mut app, "기기");
    app.ui
        .wait_for("text:/^지금은 0.0.0.0:7812에서 받고 있습니다/")
        .unwrap();
    app.ui.press("id:phone-listen").unwrap();
    app.ui
        .wait_for("text:/^지금 0.0.0.0:7812에서 휴대폰을 받고 있습니다/")
        .unwrap();
}

#[test]
fn shortcuts_use_ctrl_off_macos() {
    let _g = lock();
    let app = open(fixture());
    let s = app.ui.screen();
    assert!(s.shows("Ctrl+1"), "{:?}", s.texts());
    assert!(s.shows("Ctrl+J"));
    assert!(
        !s.texts().iter().any(|t| t.contains('⌘')),
        "{:?}",
        s.texts()
    );
}

#[test]
fn paired_phone_has_no_devices_tab() {
    let _l = lock();
    let mut snap = fixture();
    snap.scope = "act".into();
    let app = open(snap);
    assert!(!app.ui.screen().matches("label:기기").unwrap());
}

/// 기능 탭에서 받은 `SetFeature`만 골라 (이름, 켬) 목록으로.
fn feature_sets(sent: &[Action]) -> Vec<(String, bool)> {
    sent.iter()
        .filter_map(|a| match a {
            Action::SetFeature { id, on } => Some((id.clone(), *on)),
            _ => None,
        })
        .collect()
}

#[test]
fn features_tab_toggles_flags_and_follows_the_server() {
    let _g = lock();
    let mut app = open(fixture());
    app.ui.press("id:settings-tab-features").unwrap();
    app.ui.wait_for("Cursor Projects 풍").unwrap();
    assert!(app.ui.screen().shows("다른 ADE에서 온 기능"));
    assert!(app.ui.screen().shows(
        "모두 꺼진 채로 시작합니다. 필요한 것만 하나씩 켜세요. 값은 서버에 두므로 휴대폰과 데스크톱이 같이 씁니다."
    ));
    assert!(
        app.ui
            .screen()
            .selected("id:settings-tab-features")
            .unwrap()
    );
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadFeatures)),
        "{sent:?}"
    );
    // 깃발마다 한 줄, 모두 꺼짐.
    for f in jc_proto::features::ALL {
        assert!(
            !checked(&app, &format!("id:feature-{}", f.id)),
            "{} 꺼짐",
            f.id
        );
    }

    // 켜면 상태가 바뀌고 서버에 보낸다. 다시 누르면 끈다(상태가 켜짐이었으니 보낼 것이 있다).
    app.ui.press("id:feature-fan_out").unwrap();
    app.ui.settle();
    assert!(checked(&app, "id:feature-fan_out"));
    assert_eq!(feature_sets(&app.sent()), vec![("fan_out".into(), true)]);
    app.ui.press("id:feature-fan_out").unwrap();
    app.ui.settle();
    assert!(!checked(&app, "id:feature-fan_out"));
    assert_eq!(feature_sets(&app.sent()), vec![("fan_out".into(), false)]);

    // 서버가 준 값(다른 기기에서 바꿈)을 따라간다.
    let mut on = jc_proto::features::FeatureSet::new();
    on.set("pr_links", true);
    on.set("keyboard_nav", true);
    feed(&mut app, Outcome::Features(on));
    assert!(checked(&app, "id:feature-pr_links"));
    assert!(checked(&app, "id:feature-keyboard_nav"));
    assert!(!checked(&app, "id:feature-fan_out"));

    // 실시간 `features.changed` 이벤트도 따라간다.
    let mut snap = fixture();
    snap.recent.push(ev(
        50,
        "global",
        "features.changed",
        serde_json::json!({"features": {"pr_links": false, "split_view": true}}),
    ));
    app.live.replace(snap);
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
    assert!(!checked(&app, "id:feature-pr_links"));
    assert!(checked(&app, "id:feature-split_view"));

    // 서버가 거절하면 값을 다시 읽는다.
    let _ = app.sent();
    feed(
        &mut app,
        Outcome::Error(format!(
            "{}: 거절",
            jc_client_core::controller::FEATURE_SET_FAILED
        )),
    );
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadFeatures)),
        "{sent:?}"
    );
}

#[test]
fn features_are_read_only_on_a_paired_phone_connection() {
    let _g = lock();
    let mut snap = fixture();
    snap.scope = "act".into();
    let mut app = open(snap);
    app.ui.press("id:settings-tab-features").unwrap();
    app.ui
        .wait_for("이 기기에서는 볼 수만 있습니다. 서버 머신의 앱에서 바꾸세요.")
        .unwrap();
    let _ = app.sent();
    let _ = app.ui.press("id:feature-fan_out");
    app.ui.settle();
    assert!(!checked(&app, "id:feature-fan_out"));
    assert!(feature_sets(&app.sent()).is_empty());
}
