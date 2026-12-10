//! 시험 공용: 서버 없이 고정 스냅숏으로 앱을 헤드리스로 띄운다.
#![allow(dead_code)]

use jc_app::Boot;
use jc_client_core::board::{BoardSnapshot, Card, EventRow, Instance, Project};
use jc_client_core::controller::{Action, Outcome};
use nsh_core::geometry::{Size, px};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

/// 시작 데이터는 전역 칸 하나로 넘기므로, 앱을 띄우는 동안만 잠근다.
static START: Mutex<()> = Mutex::new(());

pub struct App {
    pub ui: Headless,
    /// 앱이 서버에 보낸 동작.
    pub actions: mpsc::Receiver<Action>,
    /// 서버 결과를 흉내 내어 앱에 넣는다.
    pub outcomes: mpsc::Sender<Outcome>,
    pub live: std::sync::Arc<jc_client_core::controller::Live>,
    _prefs: tempfile::TempDir,
}

impl App {
    /// 지금까지 보낸 동작을 모두 꺼낸다.
    pub fn sent(&self) -> Vec<Action> {
        std::thread::sleep(Duration::from_millis(50));
        self.actions.try_iter().collect()
    }
}

pub fn ev(seq: u64, topic: &str, kind: &str, body: serde_json::Value) -> EventRow {
    EventRow {
        seq,
        ts: 1_700_000_000_000 + seq * 1000,
        topic: topic.into(),
        kind: kind.into(),
        body,
    }
}

/// 프로젝트 하나(p1), 카드 셋, 워커 하나, 오케스트레이터 대화, 권한 요청 하나, 질문 하나.
pub fn fixture() -> BoardSnapshot {
    let card = |id: &str, title: &str, stage: &str, status: &str| Card {
        path: format!("work/p1/{id}"),
        id: id.into(),
        title: title.into(),
        project: "p1".into(),
        stage: stage.into(),
        status: status.into(),
        last: None,
    };
    let recent = vec![
        ev(
            1,
            "project/p1",
            "msg.human",
            json!({"text": "결제 버그 고쳐 줘", "actor": {"human": "me"}}),
        ),
        ev(
            2,
            "project/p1",
            "msg.reply",
            json!({"text": "카드를 만들고 워커를 붙였습니다.", "actor": {"bot": "orchestrator"}}),
        ),
        ev(
            3,
            "project/p1/card/c1",
            "msg.report",
            json!({"text": "원인을 찾았습니다.", "actor": {"bot": "worker", "instance": "w-1"}}),
        ),
        ev(
            4,
            "project/p1/card/c2",
            "msg.ask",
            json!({"question": "Safari 15도 지원할까요?", "actor": {"bot": "worker", "instance": "w-2"}}),
        ),
    ];
    BoardSnapshot {
        projects: vec![Project {
            slug: "p1".into(),
            name: "결제".into(),
            cards: 3,
        }],
        cards: vec![
            card("c1", "쿠폰 중복 적용 버그", "작업 중", "working"),
            card("c2", "브라우저 지원 범위", "작업 중", "waiting_human"),
            card("c3", "환불 API 정리", "대기", "idle"),
        ],
        instances: vec![Instance {
            id: "w-1".into(),
            role: "worker".into(),
            agent: "claude".into(),
            state: "working".into(),
            bot: "worker".into(),
            card: Some("work/p1/c1".into()),
            project: "p1".into(),
            turns: 3,
        }],
        head_seq: 5,
        messages: vec![],
        pending_permissions: vec![ev(
            5,
            "project/p1/card/c1",
            "permission.requested",
            json!({"tool": "Bash", "input": {"command": "cargo test"}, "actor": {"bot": "worker", "instance": "w-1"}}),
        )],
        recent,
        scope: String::new(),
    }
}

/// 빈 보드(첫 화면).
pub fn empty() -> BoardSnapshot {
    BoardSnapshot::default()
}

/// 앱을 띄운다. 창 크기는 데스크톱(1280x820).
pub fn start(snap: BoardSnapshot) -> App {
    start_with(snap, |_| {})
}

/// `start`와 같되, 띄우기 전에 시작 데이터를 고친다(앱 안 로컬 백엔드처럼 보이기 등).
pub fn start_with(snap: BoardSnapshot, tweak: impl FnOnce(&mut Boot)) -> App {
    let prefs = tempfile::tempdir().unwrap();
    let _g = START.lock().unwrap_or_else(|e| e.into_inner());
    // 설정 파일을 시험마다 따로 둔다(사용자 설정을 건드리지 않는다).
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", prefs.path());
        std::env::set_var("HOME", prefs.path());
    }
    let (mut boot, actions, outcomes) = Boot::offline(snap);
    tweak(&mut boot);
    let live = boot.live.clone();
    jc_app::install(boot);
    // 헤드리스의 기본은 iOS 휴대폰이다. 데스크톱 화면을 보는 시험이니 Linux 데스크톱으로 띄운다.
    let mut config = EngineConfig::new(nsh_core::element::Root::of::<jc_app::App>());
    config.environment.os = nsh_core::platform::Os::Linux;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    let mut ui = Headless::start(config).expect("헤드리스 엔진");
    ui.set_viewport(Size::new(px(1280.), px(820.))).unwrap();
    ui.wait_for("label:설정").expect("셸이 뜨지 않았다");
    App {
        ui,
        actions,
        outcomes,
        live,
        _prefs: prefs,
    }
}
