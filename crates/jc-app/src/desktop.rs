//! 데스크톱 접착: 메뉴, 단축키, 트레이 상주, 알림. 휴대폰에서는 알림만 쓴다.

use crate::state::AppState;
use nsh_core::prelude::*;

/// 루트에서 한 번 부른다: 메뉴·단축키·트레이를 건다.
pub fn install(_s: AppState) {}

/// 시스템 알림. 실패해도 조용히 넘어간다.
pub fn notify(title: &str, body: &str) {
    let id = format!("jc-{}", crate::state::now_ms());
    drop(show_notification(
        nsh_core::notifications::Notification::new(id, title, body),
    ));
}

/// 데스크톱 창을 띄우고 끝날 때까지 돈다(`install` 뒤에 부른다).
#[cfg(target_os = "linux")]
pub fn run() -> anyhow::Result<()> {
    use nsh_platform_linux::{AppOptions, AppSource, Appearance, Root, run_app};
    let options = AppOptions {
        app_id: "dev.jadewisemann.jadecode".into(),
        title: "jadecode".into(),
        size: (1280, 820),
        appearance: Appearance::Dark,
        ..AppOptions::default()
    };
    let _ = run_app(AppSource::Rust(Root::of::<crate::App>()), options);
    Ok(())
}

/// 데스크톱 창을 띄우고 끝날 때까지 돈다(`install` 뒤에 부른다).
#[cfg(target_os = "macos")]
pub fn run() -> anyhow::Result<()> {
    use nsh_platform_macos::{AppOptions, AppSource, Appearance, Root, run_app};
    let options = AppOptions {
        app_id: "dev.jadewisemann.jadecode".into(),
        title: "jadecode".into(),
        size: (1280, 820),
        appearance: Appearance::Dark,
        ..AppOptions::default()
    };
    let _ = run_app(AppSource::Rust(Root::of::<crate::App>()), options);
    Ok(())
}
