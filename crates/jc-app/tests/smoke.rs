//! 셸 스모크: 뜨고, 화면을 옮기고, 결과·스냅숏을 받는다.
mod common;
use common::*;
use jc_client_core::controller::{Action, Outcome};

#[test]
fn empty_board_shows_welcome() {
    let mut app = start(empty());
    app.ui.wait_for("새 프로젝트").unwrap();
}

#[test]
fn boot_loads_agents_and_history() {
    let app = start(fixture());
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadAgents)),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadHistory { key, .. } if key == "orch/p1")),
        "{sent:?}"
    );
}

#[test]
fn sidebar_switches_pages() {
    let mut app = start(fixture());
    app.ui.press("label:설정").unwrap();
    app.ui.settle();
    app.ui.press("label:보드").unwrap();
    app.ui.settle();
}

#[test]
fn outcome_error_shows_toast() {
    let mut app = start(fixture());
    app.outcomes
        .send(Outcome::Error("연결이 끊겼습니다".into()))
        .unwrap();
    app.ui.wait_for("연결이 끊겼습니다").unwrap();
}

#[test]
fn snapshot_change_reaches_ui() {
    let mut app = start(empty());
    app.ui.wait_for("새 프로젝트").unwrap();
    app.live.replace(fixture());
    app.ui.wait_for("label:오케스트레이터").unwrap();
    // 첫 화면이 사라졌다.
    app.ui.settle();
    assert!(!app.ui.screen().shows("jadecode에 오신 것을 환영합니다"));
}
