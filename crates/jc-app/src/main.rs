//! 데스크톱 진입점: 떠 있는 서버에 붙거나 앱 안에서 로컬 백엔드를 띄운 뒤 창을 연다.

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    use jc_app::{BackendInfo, Boot};
    use jc_client::desktop_host::{DesktopHost, tilde};
    use jc_client_core::controller::Client;
    use std::sync::Arc;

    jc_client::logging::init();
    jc_client::logging::install_panic_hook();
    // 개발용: 휴대폰 루트를 휴대폰 크기 창에 띄운다(짝짓기부터).
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("--phone") {
        return jc_app::desktop::run_phone();
    }
    let workspace = std::env::args().nth(1).map(std::path::PathBuf::from);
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
