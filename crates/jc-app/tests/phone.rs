//! 휴대폰: 좁은 화면 셸(위 막대·아래 탭·서랍)과 짝짓기 → 연결 → 다시 열기 → 짝 끊기.

mod common;

use common::*;
use jc_server::{ServerConfig, serve, server::Bind, server::Bound};
use nsh_core::geometry::{Size, px};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(30);

fn phone(app: &mut App) {
    app.ui.set_viewport(Size::new(px(390.), px(844.))).unwrap();
    app.ui.wait_for("id:tabs").expect("아래 탭이 없다");
}

fn tab_selected(app: &App, label: &str) -> bool {
    app.ui
        .screen()
        .selected(&format!("id:tabs >> label:{label}"))
        .unwrap_or_else(|e| panic!("{label}: {e}"))
}

#[test]
fn narrow_window_uses_tabs_and_a_drawer() {
    let mut app = start(fixture());
    phone(&mut app);
    assert_eq!(
        app.ui.screen().count("id:sidebar").unwrap(),
        0,
        "사이드바는 서랍 안에만 있다"
    );
    app.ui.press("id:tabs >> label:오케스트레이터").unwrap();
    assert!(tab_selected(&app, "오케스트레이터"));

    app.ui.press("id:tabs >> label:보드").unwrap();
    assert!(tab_selected(&app, "보드"));
    app.ui.wait_for("id:top-bar >> text:보드").unwrap();

    // 서랍: 사이드바가 그대로 들어 있고, 프로젝트를 고르면 닫힌다.
    app.ui.press("id:menu").unwrap();
    app.ui.wait_for("id:drawer >> id:sidebar").unwrap();
    app.ui.press("id:sidebar >> label:결제").unwrap();
    app.ui.wait_for_gone("id:drawer", LONG).unwrap();
    app.ui.wait_for("id:top-bar >> text:결제").unwrap();

    // 막을 눌러도 닫힌다.
    app.ui.press("id:menu").unwrap();
    app.ui.wait_for("id:drawer").unwrap();
    app.ui.press("id:drawer-scrim").unwrap();
    app.ui.wait_for_gone("id:drawer", LONG).unwrap();

    // 머리줄 오른쪽 단추는 휴대폰 폭에 맞게 짧다.
    let texts = app.ui.screen().texts();
    assert!(texts.contains(&"기다림 2"), "{texts:?}");
    assert!(!texts.contains(&"나를 기다리는 일 없음"));
    app.ui.wait_for("label:카드 추가").unwrap();

    // 카드를 열면 패널이 보드를 덮는다.
    app.ui.press("label:쿠폰 중복 적용 버그").unwrap();
    app.ui.wait_for("id:side").unwrap();
    app.ui.press("label:카드 닫기").unwrap();
    app.ui.wait_for_gone("id:side", LONG).unwrap();

    // 넓히면 사이드바로 돌아간다.
    app.ui.set_viewport(Size::new(px(1280.), px(820.))).unwrap();
    app.ui.wait_for("id:sidebar").unwrap();
    assert_eq!(app.ui.screen().count("id:tabs").unwrap(), 0);
    app.ui.wait_for("label:+ 카드").unwrap();
}

#[test]
fn waiting_count_shows_on_the_inbox_tab() {
    let mut app = start(fixture());
    phone(&mut app);
    // 질문 하나 + 권한 요청 하나.
    app.ui.wait_for("id:tabs >> text:2").unwrap();
    app.ui.press("id:tabs >> label:확인 요청").unwrap();
    assert!(tab_selected(&app, "확인 요청"));
}

/// 루프백이 아닌 주소로 서버를 띄운다(인증 없는 연결은 짝짓기만 된다). 관리 소켓도 연다.
fn server() -> (std::path::PathBuf, std::net::SocketAddr, std::path::PathBuf) {
    let ws = jc_core::short_temp_root("jcph");
    let (mut w, _) = jc_core::Workspace::init(&ws, "phone").unwrap();
    w.add_project("shop", None).unwrap();
    let admin = ws.join(".jadecode/a.sock");
    let (tx, rx) = std::sync::mpsc::channel();
    let (root, a2) = (ws.clone(), admin.clone());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let cfg = ServerConfig {
                also_unix: Some(a2),
                ..Default::default()
            };
            let _ = serve(root, Bind::Tcp("0.0.0.0".into(), 0), cfg, move |b| {
                if let Bound::Tcp { addr, .. } = b {
                    let _ = tx.send(*addr);
                }
            })
            .await;
        });
    });
    let addr = rx.recv_timeout(LONG).expect("TCP 리스너");
    (ws, addr, admin)
}

fn pairing_uri(admin: &std::path::Path) -> String {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut c = rt
        .block_on(jc_client_core::Connection::unix(admin.to_path_buf()).open_rpc())
        .unwrap();
    let created = rt
        .block_on(c.call(
            "pairing.create",
            serde_json::json!({"host": "127.0.0.1", "label": "phone"}),
        ))
        .unwrap();
    created["uri"].as_str().unwrap().to_string()
}

fn open_phone() -> Headless {
    let mut ui = Headless::start(EngineConfig::new(jc_app::mobile::root())).expect("헤드리스 엔진");
    ui.set_viewport(Size::new(px(390.), px(844.))).unwrap();
    ui
}

#[test]
fn phone_pairs_reconnects_and_forgets() {
    let _g = PHONE.lock().unwrap_or_else(|e| e.into_inner());
    let (ws, _addr, admin) = server();
    let store = tempfile::tempdir().unwrap();
    jc_app::mobile::set_store_dir(store.path());
    let saved = store.path().join(jc_app::mobile::STORE_FILE);

    // 처음: 짝짓기 화면. 잘못된 주소는 바로 알려 준다.
    let mut ui = open_phone();
    ui.wait_for("id:pair").unwrap();
    ui.type_text("id:pair-uri", "https://example.com").unwrap();
    ui.press("id:pair-go").unwrap();
    ui.wait_for("id:pair-error").unwrap();

    // QR 주소로 짝지으면 셸이 뜨고 프로젝트가 보인다.
    let uri = pairing_uri(&admin);
    ui.clear("id:pair-uri").unwrap();
    ui.type_text("id:pair-uri", &uri).unwrap();
    ui.press("id:pair-go").unwrap();
    ui.wait_for_within("id:tabs", LONG)
        .expect("셸이 뜨지 않았다");
    ui.press("id:menu").unwrap();
    ui.wait_for("id:sidebar >> label:shop").unwrap();
    let body = std::fs::read_to_string(&saved).expect("짝 정보 파일");
    assert!(body.contains("jcd_"), "{body}");

    drop(ui);

    // 다시 열면 저장한 짝으로 곧장 붙는다. 설정에서 짝을 끊으면 처음으로 돌아간다.
    let mut ui = open_phone();
    ui.wait_for_within("id:tabs", LONG)
        .expect("다시 붙지 못했다");
    ui.press("id:tabs >> label:설정").unwrap();
    ui.wait_for("id:forget-pairing").unwrap();
    ui.press("id:forget-pairing").unwrap();
    ui.wait_for("id:pair").unwrap();
    assert!(!saved.exists(), "짝 정보가 남았다");
    drop(ui);
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn unreachable_saved_server_offers_retry_and_unpair() {
    let store = tempfile::tempdir().unwrap();
    // 저장 폴더는 프로세스 전역이라 휴대폰 시험끼리는 차례로 돈다.
    let _g = PHONE.lock().unwrap_or_else(|e| e.into_inner());
    jc_app::mobile::set_store_dir(store.path());
    jc_app::mobile::save(
        &store.path().join(jc_app::mobile::STORE_FILE),
        &jc_client_core::pair::Paired {
            url: "ws://127.0.0.1:1/jadecode".into(),
            token: "jcd_x".into(),
            device_id: String::new(),
            workspace_id: String::new(),
            scopes: vec![],
        },
    )
    .unwrap();
    let mut ui = open_phone();
    ui.wait_for_within("id:offline", LONG).unwrap();
    ui.press("id:retry").unwrap();
    ui.wait_for_within("id:offline", LONG).unwrap();
    ui.press("id:unpair").unwrap();
    ui.wait_for("id:pair").unwrap();
}

static PHONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn camera_link_pairs_without_typing() {
    let _g = PHONE.lock().unwrap_or_else(|e| e.into_inner());
    let (ws, _addr, admin) = server();
    let store = tempfile::tempdir().unwrap();
    jc_app::mobile::set_store_dir(store.path());

    // 카메라 앱이 QR의 `jadecode://pair` 링크로 앱을 연다.
    let mut ui = open_phone();
    ui.wait_for("id:pair").unwrap();
    ui.open_with_url(&pairing_uri(&admin)).unwrap();
    ui.wait_for_within("id:tabs", LONG)
        .expect("링크로 짝짓지 못했다");
    assert!(store.path().join(jc_app::mobile::STORE_FILE).exists());
    drop(ui);
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn launch_link_pairs_on_first_draw() {
    let _g = PHONE.lock().unwrap_or_else(|e| e.into_inner());
    let (ws, _addr, admin) = server();
    let store = tempfile::tempdir().unwrap();
    jc_app::mobile::set_store_dir(store.path());

    // 링크를 들고 뜬 앱(iOS 시뮬레이터 시험)은 짝짓기 화면을 거치지 않고 곧장 짝짓는다.
    jc_app::mobile::set_launch_link(pairing_uri(&admin));
    let mut ui = open_phone();
    ui.wait_for_within("id:tabs", LONG)
        .expect("실행 때 받은 링크로 짝짓지 못했다");
    assert!(store.path().join(jc_app::mobile::STORE_FILE).exists());
    drop(ui);

    // 링크는 한 번만 쓴다: 짝을 지우고 다시 열면 짝짓기 화면이다.
    std::fs::remove_file(store.path().join(jc_app::mobile::STORE_FILE)).unwrap();
    let mut ui = open_phone();
    ui.wait_for("id:pair").unwrap();
    drop(ui);
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn keyboard_hides_the_tabs() {
    let mut app = start(fixture());
    phone(&mut app);
    app.ui
        .set_environment("키보드 올라옴", |e| {
            e.keyboard_height = nsh_core::geometry::Points(300.)
        })
        .unwrap();
    app.ui.wait_for_gone("id:tabs", LONG).unwrap();
    app.ui
        .set_environment("키보드 내려감", |e| {
            e.keyboard_height = nsh_core::geometry::Points(0.)
        })
        .unwrap();
    app.ui.wait_for("id:tabs").unwrap();
}

#[test]
fn touch_devices_hide_shortcut_hints() {
    let (boot, _actions, _outcomes) = jc_app::Boot::offline(fixture());
    jc_app::install(boot);
    let mut config = EngineConfig::new(nsh_core::element::Root::of::<jc_app::App>());
    config.environment.os = nsh_core::platform::Os::Android;
    config.environment.idiom = nsh_core::platform::Idiom::Phone;
    let mut ui = Headless::start(config).expect("헤드리스 엔진");
    ui.set_viewport(Size::new(px(390.), px(844.))).unwrap();
    ui.wait_for("id:tabs").unwrap();
    ui.press("id:menu").unwrap();
    ui.wait_for("id:drawer >> id:sidebar").unwrap();
    for hint in ["Ctrl+K", "⌘K", "Ctrl+J", "⌘J"] {
        assert!(!ui.shows(hint), "{hint}가 보인다");
    }
}
