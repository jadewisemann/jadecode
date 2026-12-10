//! 에이전트를 부리는 일(agentops.rs): 일시정지·재개, 에이전트 바꿔 넘기기, 실행 프로필, 자동 승인,
//! 준비·실행 스크립트. 깃발이 모두 꺼져 있으면 카드 패널과 설정에 새 것이 보이지 않고 새 동작도
//! 보내지 않는다.
mod common;
use common::*;
use jc_client_core::agentops::{
    AutoApprove, AutoState, CardOps, LiveAgent, PausedInfo, Profile, RunInfo, ScriptFlags, Scripts,
    SetupInfo,
};
use jc_client_core::board::AgentInfo;
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::look::Layout;
use jc_client_core::prefs;
use jc_proto::features::{FeatureSet, ids};
use serde_json::json;
use std::time::Duration;

const C1: &str = "work/p1/c1";
const C3: &str = "work/p1/c3";

fn feed(app: &mut App, o: Outcome) {
    app.outcomes.send(o).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
}

fn flags(on: &[&str]) -> Outcome {
    let mut f = FeatureSet::new();
    for id in on {
        f.set(id, true);
    }
    Outcome::Features(f)
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn shows_id(app: &App, id: &str) -> bool {
    app.ui.screen().matches(&format!("id:{id}")).unwrap()
}

fn open(app: &mut App, card: &str) {
    press(app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
    press(app, &format!("id:tile:{card}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
}

fn settings_agents(app: &mut App) {
    press(app, "label:설정");
    press(app, "id:settings-tab-agents");
    app.ui.wait_for("id:agents").unwrap();
    app.ui.settle();
}

fn card_ops(card: &str, ops: CardOps) -> Outcome {
    Outcome::CardOps {
        card: card.into(),
        ops: Box::new(ops),
        note: None,
    }
}

fn live() -> LiveAgent {
    LiveAgent {
        instance: "w-1".into(),
        agent: "claude".into(),
        bot: "worker".into(),
        model: Some("m-big".into()),
        state: "working".into(),
    }
}

/// 이 기능들의 동작만 보인다.
fn ops_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter(|a| {
            matches!(
                a,
                Action::StartWorkerProfile { .. }
                    | Action::LoadCardOps(_)
                    | Action::PauseCard { .. }
                    | Action::ResumeCard(_)
                    | Action::SwitchAgent { .. }
                    | Action::SetCardAutoApprove { .. }
                    | Action::LoadAutoApprove
                    | Action::SetProjectAutoApprove { .. }
                    | Action::SetDenyList(_)
                    | Action::LoadProfiles
                    | Action::SaveProfile(_)
                    | Action::RemoveProfile(_)
                    | Action::LoadScripts(_)
                    | Action::SaveScripts { .. }
                    | Action::RerunSetup(_)
                    | Action::StartRun(_)
                    | Action::StopRun(_)
                    | Action::LoadRunLog { .. }
            )
        })
        .map(|a| format!("{a:?}"))
        .collect()
}

const CARD_IDS: [&str; 4] = [
    "card-ops-bot",
    "card-ops-profile",
    "card-ops-approve",
    "card-ops-run",
];

#[test]
fn flags_off_nothing_changes() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[]));
    open(&mut app, C1);
    for id in CARD_IDS {
        assert!(!shows_id(&app, id), "{id}");
    }
    // 서버가 잘못 보내 와도 그리지 않는다.
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                live: Some(live()),
                paused: Some(PausedInfo::default()),
                ..Default::default()
            },
        ),
    );
    for id in CARD_IDS {
        assert!(!shows_id(&app, id), "{id}");
    }
    settings_agents(&mut app);
    for id in ["profiles-block", "auto-block", "scripts-block"] {
        assert!(!shows_id(&app, id), "{id}");
    }
    assert!(ops_kinds(&app.sent()).is_empty());
}

#[test]
fn pause_resume_and_switch_agent() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::PAUSE_RESUME, ids::AGENT_SWITCH]));
    feed(
        &mut app,
        Outcome::Agents(
            vec![
                AgentInfo {
                    name: "claude".into(),
                    installed: true,
                    ..Default::default()
                },
                AgentInfo {
                    name: "codex".into(),
                    installed: true,
                    ..Default::default()
                },
            ],
            vec![],
        ),
    );
    open(&mut app, C1);
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCardOps(c) if c == C1)),
        "{sent:?}"
    );
    // 다른 깃발의 것은 읽지 않는다.
    assert!(
        !sent
            .iter()
            .any(|a| matches!(a, Action::LoadProfiles | Action::LoadRunLog { .. })),
        "{sent:?}"
    );
    app.ui.wait_for("id:card-ops-bot").unwrap();
    for id in ["card-ops-profile", "card-ops-approve", "card-ops-run"] {
        assert!(!shows_id(&app, id), "{id}");
    }
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                live: Some(live()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("text:워커 · Claude Code · m-big").unwrap();
    press(&mut app, "id:ops-pause");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::PauseCard { card, .. } if card == C1)),
        "{sent:?}"
    );
    // 일시정지: 남긴 커밋과 "이어서 하기".
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                paused: Some(PausedInfo {
                    commits: vec![json!({"repo": "api", "sha": "abc"})],
                    note: "점심 뒤에".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:ops-resume").unwrap();
    assert!(!shows_id(&app, "ops-pause"));
    assert!(app.ui.screen().shows("일시정지"));
    assert!(
        app.ui
            .screen()
            .shows("하던 변경을 커밋 1개로 남겼습니다 · 점심 뒤에")
    );
    press(&mut app, "id:ops-resume");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::ResumeCard(c) if c == C1)),
        "{sent:?}"
    );
    // 바꿔 넘기기: 에이전트를 골라야 넘길 수 있다.
    press(&mut app, "id:ops-switch");
    app.ui.wait_for("id:switch-box").unwrap();
    press(&mut app, "id:switch-go");
    assert!(
        !app.sent()
            .iter()
            .any(|a| matches!(a, Action::SwitchAgent { .. }))
    );
    press(&mut app, "id:switch-agent:codex");
    app.ui
        .type_text("id:switch-note", "테스트부터 고쳐 주세요")
        .unwrap();
    press(&mut app, "id:switch-go");
    let sent = app.sent();
    let sw = sent
        .iter()
        .find_map(|a| match a {
            Action::SwitchAgent {
                card,
                agent,
                profile,
                note,
            } => Some((card.clone(), agent.clone(), profile.clone(), note.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(
        sw,
        (
            C1.to_string(),
            Some("codex".to_string()),
            None,
            "테스트부터 고쳐 주세요".to_string()
        )
    );
    app.ui
        .wait_for_gone("id:switch-box", Duration::from_secs(3))
        .unwrap();
}

#[test]
fn switch_only_has_no_pause_button() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::AGENT_SWITCH]));
    open(&mut app, C1);
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                live: Some(live()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:ops-switch").unwrap();
    assert!(!shows_id(&app, "ops-pause"));
}

fn profile(name: &str) -> Profile {
    Profile {
        name: name.into(),
        agent: "claude".into(),
        model: "m-fast".into(),
        args: vec!["--verbose".into()],
        env_keys: vec!["JC_X".into()],
        ..Default::default()
    }
}

#[test]
fn launch_profiles_start_and_edit() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::LAUNCH_PROFILES]));
    // 봇이 떠 있는 카드에는 "프로필로 시작"이 없다.
    open(&mut app, C1);
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a, Action::LoadProfiles)),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|a| matches!(a, Action::LoadCardOps(_))));
    feed(
        &mut app,
        Outcome::Profiles {
            list: vec![profile("빠른 시험")],
            note: None,
        },
    );
    assert!(!shows_id(&app, "card-ops-profile"));
    open(&mut app, C3);
    app.ui.wait_for("id:card-ops-profile").unwrap();
    press(&mut app, "id:profile-start:빠른 시험");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::StartWorkerProfile { card, profile, project, .. }
                if card == C3 && profile == "빠른 시험" && project == "p1")),
        "{sent:?}"
    );
    // 설정: 목록, 고치기, 저장, 지우기.
    settings_agents(&mut app);
    app.ui.wait_for("id:profiles-block").unwrap();
    app.ui.wait_for("id:profile:빠른 시험").unwrap();
    assert!(
        app.ui
            .screen()
            .shows("Claude Code · m-fast · --verbose · 환경 JC_X")
    );
    press(&mut app, "id:profile-edit:빠른 시험");
    assert_eq!(
        app.ui.screen().input_text("id:profile-name").unwrap(),
        Some("빠른 시험")
    );
    assert_eq!(
        app.ui.screen().input_text("id:profile-env").unwrap(),
        Some("JC_X=")
    );
    press(&mut app, "id:profile-clear");
    app.ui.type_text("id:profile-name", "느린 검토").unwrap();
    app.ui.type_text("id:profile-model", "m-slow").unwrap();
    app.ui
        .type_text("id:profile-args", "--append \"a b\" -v")
        .unwrap();
    app.ui.type_text("id:profile-env", "JC_Y=2").unwrap();
    app.sent();
    press(&mut app, "id:profile-save");
    let sent = app.sent();
    let saved = sent
        .iter()
        .find_map(|a| match a {
            Action::SaveProfile(p) => Some(p.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(saved.name, "느린 검토");
    assert_eq!(saved.model, "m-slow");
    assert_eq!(saved.args, vec!["--append", "a b", "-v"]);
    assert_eq!(saved.env.get("JC_Y").map(String::as_str), Some("2"));
    assert_eq!(
        app.ui.screen().input_text("id:profile-name").unwrap(),
        Some("")
    );
    press(&mut app, "id:profile-remove:빠른 시험");
    press(&mut app, "id:profile-remove:빠른 시험");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::RemoveProfile(n) if n == "빠른 시험")),
        "{sent:?}"
    );
}

#[test]
fn auto_approve_card_and_project() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::AUTO_APPROVE]));
    open(&mut app, C1);
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                auto_approve: Some(AutoState::default()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:card-ops-approve").unwrap();
    assert!(app.ui.screen().shows("프로젝트는 사람에게 묻습니다"));
    assert!(!app.ui.screen().shows("자동 승인"));
    assert!(!shows_id(&app, "card-ops-bot"));
    press(&mut app, "id:auto-card:on");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SetCardAutoApprove { card, on: Some(true) } if card == C1)),
        "{sent:?}"
    );
    // 화면은 서버 답을 기다리지 않고 바뀐다.
    app.ui.wait_for("text:자동 승인").unwrap();
    press(&mut app, "id:auto-card:inherit");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::SetCardAutoApprove { on: None, .. })),
        "{sent:?}"
    );
    // 설정: 프로젝트마다 켜기, 막을 목록.
    settings_agents(&mut app);
    app.ui.wait_for("id:auto-block").unwrap();
    let sent = app.sent();
    assert!(sent.iter().any(|a| matches!(a, Action::LoadAutoApprove)));
    feed(
        &mut app,
        Outcome::AutoApprove {
            cfg: AutoApprove {
                deny: vec!["rm -rf".into(), "git push --force".into()],
                ..Default::default()
            },
            note: None,
        },
    );
    assert_eq!(
        app.ui.screen().input_text("id:deny-list").unwrap(),
        Some("rm -rf\ngit push --force")
    );
    press(&mut app, "id:auto-project:p1");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SetProjectAutoApprove { project, on: true } if project == "p1")),
        "{sent:?}"
    );
    app.ui.type_text("id:deny-list", "\ncargo publish").unwrap();
    press(&mut app, "id:deny-save");
    let sent = app.sent();
    let deny = sent
        .iter()
        .find_map(|a| match a {
            Action::SetDenyList(d) => Some(d.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(
        deny,
        Some(vec![
            "rm -rf".to_string(),
            "git push --force".to_string(),
            "cargo publish".to_string()
        ])
    );
    press(&mut app, "id:deny-reset");
    assert!(
        app.sent()
            .iter()
            .any(|a| matches!(a, Action::SetDenyList(None)))
    );
}

#[test]
fn auto_approved_permission_reads_as_a_quiet_line() {
    let mut snap = fixture();
    snap.recent.push(ev(
        6,
        "project/p1/card/c1",
        "permission.requested",
        json!({"tool": "Bash", "input": {"command": "cargo build"}, "mode": "auto_approve"}),
    ));
    snap.recent.push(ev(
        7,
        "project/p1/card/c1",
        "permission.resolved",
        json!({"request_seq": 6, "source": "auto_approve", "decision": "allow"}),
    ));
    snap.head_seq = 7;
    let mut app = start(snap);
    open(&mut app, C1);
    app.ui
        .wait_for("text:자동 승인 · #6 Bash: cargo build")
        .unwrap();
}

#[test]
fn run_scripts_run_stop_log_and_setup() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::RUN_SCRIPTS]));
    open(&mut app, C1);
    let scripts = Some(ScriptFlags {
        setup: true,
        run: true,
    });
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                scripts,
                run: Some(RunInfo::default()),
                setup: Some(SetupInfo {
                    ok: false,
                    tail: vec!["npm ERR! missing".into()],
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:card-ops-run").unwrap();
    app.ui.wait_for("id:setup-fail").unwrap();
    assert!(app.ui.screen().shows("준비 실패"));
    press(&mut app, "id:setup-rerun");
    press(&mut app, "id:run-start");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::RerunSetup(c) if c == C1)),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::StartRun(c) if c == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                scripts,
                run: Some(RunInfo {
                    running: true,
                    port: 4100,
                    ..Default::default()
                }),
                setup: Some(SetupInfo {
                    ok: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:run-stop").unwrap();
    assert!(app.ui.screen().shows("포트 4100 · 준비 끝남"));
    assert!(!shows_id(&app, "run-start"));
    assert!(!shows_id(&app, "setup-fail"));
    // 로그: 열면 처음부터 읽고, 받은 줄을 보인다.
    press(&mut app, "id:run-log-toggle");
    app.ui.wait_for("id:run-log").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::LoadRunLog { card, after: 0 } if card == C1)),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::RunLog {
            card: C1.into(),
            lines: vec!["listening on 4100".into(), "ready".into()],
            next: 2,
            first: 0,
            running: true,
        },
    );
    app.ui.wait_for("text:listening on 4100").unwrap();
    // 실행 중이면 이어서 읽는다(받은 줄 다음부터).
    std::thread::sleep(Duration::from_millis(1200));
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadRunLog { after: 2, .. })),
        "{sent:?}"
    );
    press(&mut app, "id:run-stop");
    assert!(
        app.sent()
            .iter()
            .any(|a| matches!(a, Action::StopRun(c) if c == C1))
    );
    // 설정: 프로젝트의 스크립트를 읽고 저장한다.
    settings_agents(&mut app);
    app.ui.wait_for("id:scripts-block").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadScripts(p) if p == "p1")),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::Scripts {
            project: "p1".into(),
            scripts: Scripts {
                setup: "npm ci".into(),
                run: String::new(),
            },
            note: None,
        },
    );
    assert_eq!(
        app.ui.screen().input_text("id:script-setup").unwrap(),
        Some("npm ci")
    );
    app.ui
        .type_text("id:script-run", "npm run dev -- --port $PORT")
        .unwrap();
    press(&mut app, "id:scripts-save");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SaveScripts { project, setup, run }
                if project == "p1" && setup == "npm ci" && run == "npm run dev -- --port $PORT")),
        "{sent:?}"
    );
}

#[test]
fn no_scripts_points_to_settings() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::RUN_SCRIPTS]));
    open(&mut app, C1);
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                scripts: Some(ScriptFlags::default()),
                run: Some(RunInfo::default()),
                ..Default::default()
            },
        ),
    );
    app.ui
        .wait_for("text:프로젝트에 스크립트가 없습니다")
        .unwrap();
    assert!(!shows_id(&app, "run-start"));
    press(&mut app, "id:run-settings");
    app.ui.wait_for("id:scripts-block").unwrap();
}

#[test]
fn turning_flags_off_clears_rows() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::RUN_SCRIPTS, ids::AUTO_APPROVE]));
    open(&mut app, C1);
    app.ui.wait_for("id:card-ops-run").unwrap();
    app.ui.wait_for("id:card-ops-approve").unwrap();
    feed(&mut app, flags(&[ids::AUTO_APPROVE]));
    app.ui
        .wait_for_gone("id:card-ops-run", Duration::from_secs(5))
        .unwrap();
    assert!(shows_id(&app, "card-ops-approve"));
    app.sent();
    // 다시 켜면 열린 카드의 것을 읽는다.
    feed(&mut app, flags(&[ids::AUTO_APPROVE, ids::PAUSE_RESUME]));
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadCardOps(c) if c == C1)),
        "{sent:?}"
    );
    app.ui.wait_for("id:card-ops-bot").unwrap();
}

#[test]
fn rows_show_in_worktree_layout_and_on_phone() {
    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Worktree));
    app.ui.wait_for("id:desk-worktree").unwrap();
    feed(&mut app, flags(&[ids::RUN_SCRIPTS, ids::PAUSE_RESUME]));
    press(&mut app, &format!("id:tree-card:{C1}"));
    app.ui.wait_for("id:card-ops-run").unwrap();
    app.ui.wait_for("id:card-ops-bot").unwrap();

    let mut app = start(fixture());
    app.ui
        .set_viewport(nsh_core::geometry::Size::new(
            nsh_core::geometry::px(390.),
            nsh_core::geometry::px(844.),
        ))
        .unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    feed(&mut app, flags(&[ids::PAUSE_RESUME]));
    press(&mut app, "id:tabs >> label:보드");
    press(&mut app, &format!("id:tile:{C1}"));
    feed(
        &mut app,
        card_ops(
            C1,
            CardOps {
                live: Some(live()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:ops-pause").unwrap();
}
