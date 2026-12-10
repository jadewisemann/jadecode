//! 데스크톱 진입점: 떠 있는 서버에 붙거나 앱 안에서 로컬 백엔드를 띄운 뒤 창을 연다.

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    if flag("--help") || flag("-h") {
        println!("usage: jadecode-app [워크스페이스 경로] [--dump] [--version]");
        println!("  워크스페이스를 주지 않으면 떠 있는 서버나 최근 워크스페이스에 붙고,");
        println!("  서버가 없으면 앱 안에서 로컬 백엔드를 띄운다.");
        println!("  --dump: 창을 열지 않고 보드 스냅숏을 JSON으로 찍는다(시험·스크립트용)");
        println!("  JADECODE_SHOTS=<폴더>: 화면을 차례로 띄워 찍고 끝낸다(CI 스크린샷)");
        return Ok(());
    }
    if flag("--version") || flag("-V") {
        println!("jadecode-app {}", jc_proto::version::VERSION);
        return Ok(());
    }
    // 개발용: 휴대폰 루트를 휴대폰 크기 창에 띄운다(짝짓기부터).
    #[cfg(target_os = "linux")]
    if flag("--phone") {
        jc_client::logging::init();
        return jc_app::desktop::run_phone();
    }
    let workspace = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(std::path::PathBuf::from);
    if flag("--dump") {
        // 창을 못 여는 환경(CI·헤드리스)에서 데이터 계층만 확인한다.
        let backend = jc_client::local::ensure_backend(workspace.as_deref())?;
        eprintln!("backend: {} ({})", backend.label(), backend.conn.describe());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut board = rt.block_on(backend.conn.open())?;
        rt.block_on(board.refresh())?;
        println!("{}", serde_json::to_string_pretty(board.snapshot())?);
        return Ok(());
    }
    jc_client::logging::init();
    jc_client::logging::install_panic_hook();
    let r = run(workspace);
    if let Err(e) = &r {
        eprintln!("시작 실패: {e:#}");
        jc_client::logging::fatal_dialog("jadecode를 시작하지 못했습니다", &format!("{e:#}"));
    }
    r
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run(workspace: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    use jc_app::{BackendInfo, Boot};
    use jc_client::desktop_host::{DesktopHost, tilde};
    use jc_client_core::controller::Client;
    use std::sync::Arc;

    let backend = jc_client::local::ensure_backend(workspace.as_deref())?;
    let embedded = matches!(backend.kind, jc_client::local::BackendKind::Embedded);
    let listening = backend.listening.map(|a| a.to_string());
    let label = format!(
        "{} · {}",
        backend.label(),
        backend
            .workspace
            .as_ref()
            .map(|w| tilde(&w.display().to_string()))
            .unwrap_or_else(|| backend.conn.describe())
    );
    let conn = backend.conn.clone();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let board = rt.block_on(conn.open())?;
    drop(rt);
    let client = Client::start(board, conn, Arc::new(DesktopHost));
    jc_app::install(Boot::from_client(
        client,
        BackendInfo {
            label,
            embedded,
            paired: false,
            listening,
        },
    ));
    jc_app::desktop::run()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {
    eprintln!("이 플랫폼에서는 jadecode-app 데스크톱 진입점을 쓰지 않습니다");
}
