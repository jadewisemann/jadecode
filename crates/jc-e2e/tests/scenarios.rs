//! `scenarios/*.toml`을 하나씩 실제 서버로 돈다.
//!
//! 바이너리가 먼저 있어야 한다: `cargo build --workspace --bins`.
//! 실패한 워크스페이스는 지우지 않고 경로를 오류에 남긴다. `JC_E2E_KEEP=1`이면 성공해도 남긴다.
//! `JC_E2E_REPORT=<폴더>`면 시나리오마다 단계 시간과 지표를 JSON으로 남긴다.

use std::path::PathBuf;

fn run(name: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scenarios")
        .join(format!("{name}.toml"));
    match jc_e2e::run_file(&path) {
        Ok(report) => eprintln!("{}", serde_json::to_string(&report["metrics"]).unwrap()),
        Err(e) => panic!("{e:#}"),
    }
}

macro_rules! scenarios {
    ($($name:ident),* $(,)?) => {
        $( #[test] fn $name() { run(stringify!($name)); } )*

        /// 폴더의 시나리오 파일이 모두 위 목록에 있는지 본다(빠뜨리면 실패).
        #[test]
        fn every_scenario_file_is_listed() {
            let listed = [$(stringify!($name)),*];
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios");
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.extension().and_then(|x| x.to_str()) == Some("toml") {
                    let stem = p.file_stem().unwrap().to_string_lossy().to_string();
                    assert!(listed.contains(&stem.as_str()), "scenarios! 목록에 {stem} 이 없다");
                }
            }
        }
    };
}

scenarios!(
    worker_report,
    orchestrator_loop,
    orchestrator_send,
    policy_and_deny,
    worker_crash_resume,
    crash_ack,
    intake_triage,
    front_protection,
    instance_stop,
    restart_pending_permission,
    cli_flow,
    stage_gates,
    no_self_approval,
    agent_forgery,
    card_pr,
    card_pr_agent,
    acp_generic,
);
