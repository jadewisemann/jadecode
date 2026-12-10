//! 보고 고르는 기능(insight.rs): 원본 출력, 사용량, 키보드 탐색, 나란히 보기, 이슈에서 시작.
//! 깃발이 모두 꺼져 있으면 새 것이 보이지 않고 새 동작도 보내지 않으며 키도 잡지 않는다.
mod common;
use common::*;
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::insight::{
    Issue, IssueSource, RawEvent, RawInstance, RawLog, Tally, UsageReport,
};
use jc_client_core::look::Layout;
use jc_client_core::prefs;
use jc_proto::features::{FeatureSet, ids};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// 설정 파일 위치를 환경 변수로 정하므로(배치를 고른다), 이 파일의 시험은 하나씩 돈다.
static ONE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

const C1: &str = "work/p1/c1";
const C2: &str = "work/p1/c2";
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

fn key(app: &mut App, k: &str) {
    app.ui.press_key(k).unwrap_or_else(|e| panic!("{k}: {e}"));
    app.ui.settle();
}

fn shows(app: &App, sel: &str) -> bool {
    app.ui.screen().matches(sel).unwrap()
}

fn shows_id(app: &App, id: &str) -> bool {
    shows(app, &format!("id:{id}"))
}

fn board(app: &mut App) {
    press(app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
}

fn open(app: &mut App, card: &str) {
    board(app);
    press(app, &format!("id:tile:{card}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
}

/// 이 기능들의 동작만 이름으로.
fn new_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter_map(|a| match a {
            Action::LoadRaw(c) => Some(format!("LoadRaw {c}")),
            Action::LoadUsage => Some("LoadUsage".into()),
            Action::LoadIssues(p) => Some(format!("LoadIssues {p}")),
            Action::StartFromIssue { .. } => Some("StartFromIssue".into()),
            _ => None,
        })
        .collect()
}

fn loaded_card(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter_map(|a| match a {
            Action::LoadCard(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

fn tally(tokens: u64, cost: f64, turns: u64) -> Tally {
    Tally {
        turns,
        input: tokens - tokens / 5,
        output: tokens / 5,
        tokens,
        cost_usd: cost,
        active_ms: 12_000,
        wall_ms: 60_000,
        instances: 1,
        ..Default::default()
    }
}

fn usage() -> Outcome {
    let mut cards = BTreeMap::new();
    cards.insert(C1.to_string(), tally(1200, 0.5, 2));
    let mut projects = BTreeMap::new();
    projects.insert("p1".to_string(), tally(1500, 0.75, 3));
    Outcome::Usage(Box::new(UsageReport {
        total: tally(1500, 0.75, 3),
        projects,
        cards,
        instances: vec![],
    }))
}

const ALL: [&str; 5] = [
    ids::RAW_OUTPUT,
    ids::USAGE_METER,
    ids::KEYBOARD_NAV,
    ids::SPLIT_VIEW,
    ids::ISSUE_IMPORT,
];

/// 깃발을 켜면 생기는 자리.
const NEW_IDS: [&str; 9] = [
    "raw-bar",
    "card-usage",
    "split-pin",
    "issues-open",
    "usage-chip",
    "kb-ring",
    "split-pane",
    "rail-usage",
    "status-usage",
];

#[test]
fn flags_off_nothing_changes() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[]));
    open(&mut app, C1);
    for id in NEW_IDS {
        assert!(!shows_id(&app, id), "{id}");
    }
    assert!(!shows(&app, "label:원본"));
    // 서버가 잘못 보내 와도 담지 않는다.
    feed(&mut app, usage());
    assert!(!shows_id(&app, "card-usage"));
    // 키를 잡지 않는다: 카드 패널이 열린 채 J를 눌러도 고리가 없고 탭도 그대로다.
    app.sent();
    key(&mut app, "j");
    key(&mut app, "]");
    assert!(!shows_id(&app, "kb-ring"));
    let sent = app.sent();
    assert!(
        !sent.iter().any(|a| matches!(a, Action::LoadDiff(_))),
        "{sent:?}"
    );
    // 새 카드 창에 이슈 고리가 없고, 팔레트에도 없다.
    app.ui.press_key("mod+n").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:nc-title").unwrap();
    assert!(!shows_id(&app, "nc-issues"));
    key(&mut app, "escape");
    std::thread::sleep(Duration::from_millis(200));
    app.ui.settle();
    app.ui.press_key("mod+k").unwrap();
    app.ui.settle();
    app.ui.type_text("id:palette-input", "사용량").unwrap();
    app.ui.settle();
    assert!(!shows(&app, "label:사용량"));
    assert!(new_kinds(&app.sent()).is_empty());
}

#[test]
fn flags_off_in_every_layout() {
    let _g = lock();
    for layout in [Layout::Worktree, Layout::Project, Layout::Focus] {
        let mut app = start_with(fixture(), move |_| prefs::save_layout(layout));
        app.ui
            .wait_for(&format!("id:desk-{}", layout.key()))
            .unwrap();
        app.ui.settle();
        feed(&mut app, flags(&[]));
        for id in NEW_IDS {
            assert!(!shows_id(&app, id), "{layout:?} {id}");
        }
        assert!(new_kinds(&app.sent()).is_empty(), "{layout:?}");
    }
}

// ---------- 원본 출력 ----------

fn raw_log() -> RawLog {
    RawLog {
        card: C1.into(),
        events: vec![
            RawEvent {
                seq: 3,
                ts: 1_000,
                kind: "msg.report".into(),
                actor: json!("instance:w-1"),
                body: json!({"text": "원인을 찾았습니다."}),
            },
            RawEvent {
                seq: 7,
                ts: 4_500,
                kind: "instance.turn_end".into(),
                actor: json!(null),
                body: json!({"instance": "w-1"}),
            },
        ],
        instances: vec![
            RawInstance {
                instance: "w-1".into(),
                bot: Some("worker".into()),
                agent: Some("claude".into()),
                started_ms: 1_000,
                recorded: true,
                stdout: vec![
                    (1_200, "{\"type\":\"system\"}".into()),
                    (2_000, "not json: tool chatter".into()),
                ],
                stderr: vec!["warn: slow".into()],
                truncated: false,
            },
            RawInstance {
                instance: "w-0".into(),
                bot: Some("reviewer".into()),
                recorded: false,
                ..Default::default()
            },
        ],
    }
}

#[test]
fn raw_output_switches_the_thread_to_a_log() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::RAW_OUTPUT]));
    open(&mut app, C1);
    assert!(shows_id(&app, "raw-bar"));
    assert!(!shows_id(&app, "raw-view"));
    app.sent();
    press(&mut app, "id:raw-bar >> label:원본");
    app.ui.wait_for("id:raw-view").unwrap();
    assert_eq!(new_kinds(&app.sent()), vec![format!("LoadRaw {C1}")]);
    assert!(shows(&app, "text:원본을 읽는 중"));
    feed(
        &mut app,
        Outcome::Raw {
            card: C1.into(),
            log: Box::new(raw_log()),
        },
    );
    assert!(shows(&app, "text:+00:03.5"), "시각은 첫 줄로부터");
    assert!(shows(&app, "text:instance.turn_end {\"instance\":\"w-1\"}"));
    // 에이전트 출력: 봇마다 머리, stdout 그대로, stderr, 기록 없는 봇의 안내.
    press(&mut app, "label:에이전트 출력");
    app.ui.wait_for("text:not json: tool chatter").unwrap();
    assert!(
        shows(&app, "text:worker · Claude Code · w-1") || shows(&app, "text:worker · claude · w-1")
    );
    assert!(shows(&app, "text:warn: slow"));
    assert!(shows(
        &app,
        "text:기록 없음 · 원본 출력을 켜기 전에 뜬 봇입니다"
    ));
    // 카드에 새 이벤트가 오면 다시 읽는다.
    app.sent();
    let mut snap = fixture();
    snap.head_seq = 9;
    snap.recent.push(ev(
        9,
        "project/p1/card/c1",
        "msg.report",
        json!({"text": "더 봤습니다", "actor": {"bot": "worker", "instance": "w-1"}}),
    ));
    app.live.replace(snap);
    std::thread::sleep(Duration::from_millis(100));
    app.ui.settle();
    assert_eq!(new_kinds(&app.sent()), vec![format!("LoadRaw {C1}")]);
    // 대화로 돌아가면 로그가 사라진다.
    press(&mut app, "id:raw-bar >> label:대화");
    app.ui.settle();
    assert!(!shows_id(&app, "raw-view"));
    // 깃발을 끄면 묶음 단추도 사라진다.
    press(&mut app, "id:raw-bar >> label:원본");
    feed(&mut app, flags(&[]));
    assert!(!shows_id(&app, "raw-bar"));
    assert!(!shows_id(&app, "raw-view"));
}

// ---------- 사용량 ----------

#[test]
fn usage_meter_shows_totals_card_usage_and_dialog() {
    let _g = lock();
    let mut app = start(fixture());
    app.sent();
    feed(&mut app, flags(&[ids::USAGE_METER]));
    assert_eq!(new_kinds(&app.sent()), vec!["LoadUsage".to_string()]);
    assert!(shows(&app, "id:usage-chip >> text:사용량 읽는 중"));
    feed(&mut app, usage());
    assert!(shows(
        &app,
        "id:usage-chip >> text:사용량 · 1.5k 토큰 · $0.75 · 12초"
    ));
    open(&mut app, C1);
    assert!(shows(
        &app,
        "id:card-usage >> text:이 카드 · 1.2k 토큰 · $0.50 · 12초 · 턴 2"
    ));
    press(&mut app, &format!("id:tile:{C3}"));
    assert!(shows(&app, "id:card-usage >> text:이 카드 · 사용량 없음"));
    // 창: 합계와 카드 줄. 열 때 다시 읽는다.
    app.sent();
    press(&mut app, "id:usage-chip");
    app.ui.wait_for("id:usage-dialog").unwrap();
    assert_eq!(new_kinds(&app.sent()), vec!["LoadUsage".to_string()]);
    assert!(shows(&app, "id:usage-total >> text:1.5k 토큰"));
    assert!(shows(&app, "id:usage-total >> text:$0.75"));
    assert!(shows_id(&app, &format!("usage-row:{C1}")));
    press(&mut app, "id:usage-dialog >> label:프로젝트");
    assert!(shows(&app, "id:usage-row:p1 >> text:결제"));
    // 카드 줄을 누르면 그 카드를 연다.
    press(&mut app, "id:usage-dialog >> label:카드");
    press(&mut app, &format!("id:usage-row:{C1}"));
    std::thread::sleep(Duration::from_millis(200));
    app.ui.settle();
    assert!(!shows_id(&app, "usage-dialog"));
    assert!(loaded_card(&app.sent()).contains(&C1.to_string()));
    // 턴이 끝나면 다시 읽는다.
    let mut snap = fixture();
    snap.head_seq = 9;
    snap.recent.push(ev(
        9,
        "project/p1/card/c1",
        "instance.turn_end",
        json!({"instance": "w-1", "usage": {"input": 1, "output": 1}}),
    ));
    app.live.replace(snap);
    std::thread::sleep(Duration::from_millis(100));
    app.ui.settle();
    assert_eq!(new_kinds(&app.sent()), vec!["LoadUsage".to_string()]);
    // 끄면 모두 사라진다.
    feed(&mut app, flags(&[]));
    assert!(!shows_id(&app, "usage-chip"));
    assert!(!shows_id(&app, "card-usage"));
}

#[test]
fn usage_meter_in_rail_and_status_bar_layouts() {
    let _g = lock();
    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Worktree));
    app.ui.wait_for("id:desk-worktree").unwrap();
    feed(&mut app, flags(&[ids::USAGE_METER]));
    feed(&mut app, usage());
    assert!(shows(
        &app,
        "id:status-usage >> text:1.5k 토큰 · $0.75 · 12초"
    ));
    assert!(shows_id(&app, "rail-usage"));
    press(&mut app, "id:status-usage");
    app.ui.wait_for("id:usage-dialog").unwrap();

    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Focus));
    app.ui.wait_for("id:desk-focus").unwrap();
    feed(&mut app, flags(&[ids::USAGE_METER]));
    assert!(shows_id(&app, "rail-usage"));
    press(&mut app, "id:rail-usage");
    app.ui.wait_for("id:usage-dialog").unwrap();

    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Project));
    app.ui.wait_for("id:desk-project").unwrap();
    feed(&mut app, flags(&[ids::USAGE_METER]));
    assert!(shows_id(&app, "usage-chip"));
}

// ---------- 키보드 탐색 ----------

/// 고리가 있는 타일.
fn ringed(app: &App, prefix: &str) -> Option<String> {
    [C1, C2, C3]
        .into_iter()
        .find(|c| shows(app, &format!("id:{prefix}:{c} >> id:kb-ring")))
        .map(String::from)
}

#[test]
fn keyboard_nav_moves_over_cards_and_opens() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::KEYBOARD_NAV]));
    board(&mut app);
    assert!(!shows_id(&app, "kb-ring"));
    key(&mut app, "j");
    let first = ringed(&app, "tile").expect("J로 첫 카드에 고리");
    key(&mut app, "j");
    let second = ringed(&app, "tile").expect("둘째 카드");
    assert_ne!(first, second);
    key(&mut app, "k");
    assert_eq!(ringed(&app, "tile").as_deref(), Some(first.as_str()));
    app.sent();
    key(&mut app, "enter");
    app.ui.wait_for("id:side").unwrap();
    assert!(loaded_card(&app.sent()).contains(&first));
    // 카드가 열려 있으면 ] 는 다음 카드 탭(변경사항)으로.
    key(&mut app, "]");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::LoadDiff(c) if *c == first)),
        "{sent:?}"
    );
    key(&mut app, "[");
    // 확인 요청: Enter는 고른 줄의 카드를 연다(J/K는 원래대로).
    press(&mut app, "label:확인 요청");
    app.ui.wait_for("text:맥락 · 선택한 요청의 카드").unwrap();
    app.ui.settle();
    app.sent();
    key(&mut app, "enter");
    let opened = loaded_card(&app.sent());
    assert_eq!(opened.len(), 1, "{opened:?}");
    // 카드가 닫혀 있으면 ] 는 화면을 넘긴다(확인 요청 → 보드).
    key(&mut app, "escape");
    press(&mut app, "label:확인 요청");
    key(&mut app, "]");
    app.ui.wait_for("id:kanban").unwrap();
    // 깃발을 끄면 고리도 키도 사라진다.
    key(&mut app, "j");
    assert!(shows_id(&app, "kb-ring"));
    feed(&mut app, flags(&[]));
    assert!(!shows_id(&app, "kb-ring"));
    key(&mut app, "j");
    assert!(!shows_id(&app, "kb-ring"));
}

#[test]
fn keyboard_nav_ignores_keys_while_typing() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::KEYBOARD_NAV]));
    open(&mut app, C1);
    app.ui.type_text("id:composer", "jk").unwrap();
    app.ui.settle();
    key(&mut app, "j");
    // 키는 입력칸으로 가고 고리는 생기지 않는다.
    assert_eq!(
        app.ui.screen().input_text("id:composer").unwrap(),
        Some("jkj")
    );
    assert!(!shows_id(&app, "kb-ring"));
}

#[test]
fn keyboard_nav_walks_the_tree_in_worktree_layout() {
    let _g = lock();
    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Worktree));
    app.ui.wait_for("id:desk-worktree").unwrap();
    feed(&mut app, flags(&[ids::KEYBOARD_NAV]));
    press(&mut app, "id:rail >> label:보드");
    key(&mut app, "j");
    assert_eq!(ringed(&app, "tree-card").as_deref(), Some(C1));
    key(&mut app, "j");
    assert_eq!(ringed(&app, "tree-card").as_deref(), Some(C2));
    app.sent();
    key(&mut app, "enter");
    assert!(loaded_card(&app.sent()).contains(&C2.to_string()));
}

// ---------- 나란히 보기 ----------

#[test]
fn split_view_pins_a_card_beside_another() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::SPLIT_VIEW]));
    open(&mut app, C1);
    press(&mut app, "id:split-pin");
    // 같은 카드는 두 번 보이지 않는다.
    assert!(!shows_id(&app, "split-pane"));
    press(&mut app, &format!("id:tile:{C2}"));
    app.ui.wait_for("id:split-pane").unwrap();
    assert!(shows(&app, "id:split-pane >> text:쿠폰 중복 적용 버그"));
    assert!(shows(&app, "id:side >> text:브라우저 지원 범위"));
    // 고정 칸의 컴포저는 고정한 카드의 봇에게 말한다.
    app.sent();
    let input = "id:split-pane >> id:composer";
    app.ui.type_text(input, "옆에서 한마디").unwrap();
    app.ui.submit(input).unwrap();
    app.ui.settle();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(a,
            Action::SendInstance { instance, text } if instance == "w-1" && text == "옆에서 한마디")),
        "{sent:?}"
    );
    // 바꾸기: 고정한 카드가 가운데로, 열려 있던 카드가 옆으로.
    press(&mut app, "id:split-swap");
    app.ui.settle();
    assert!(shows(&app, "id:split-pane >> text:브라우저 지원 범위"));
    assert!(shows(&app, "id:side >> text:쿠폰 중복 적용 버그"));
    // 닫기.
    press(&mut app, "id:split-close");
    std::thread::sleep(Duration::from_millis(250));
    app.ui.settle();
    assert!(!shows_id(&app, "split-pane"));
    // 다시 고정한 뒤 깃발을 끄면 사라진다.
    press(&mut app, "id:split-pin");
    press(&mut app, &format!("id:tile:{C3}"));
    app.ui.wait_for("id:split-pane").unwrap();
    feed(&mut app, flags(&[]));
    std::thread::sleep(Duration::from_millis(250));
    app.ui.settle();
    assert!(!shows_id(&app, "split-pane"));
    assert!(!shows_id(&app, "split-pin"));
}

#[test]
fn split_view_in_other_layouts() {
    let _g = lock();
    for layout in [Layout::Worktree, Layout::Focus, Layout::Project] {
        let mut app = start_with(fixture(), move |_| prefs::save_layout(layout));
        app.ui
            .wait_for(&format!("id:desk-{}", layout.key()))
            .unwrap();
        feed(&mut app, flags(&[ids::SPLIT_VIEW]));
        let row = match layout {
            Layout::Worktree => "tree-card",
            Layout::Project => "task",
            _ => "tile",
        };
        match layout {
            Layout::Focus => board(&mut app),
            Layout::Project => {
                key(&mut app, "mod+1");
                app.ui.wait_for("id:tasks-column").unwrap();
            }
            _ => {}
        }
        press(&mut app, &format!("id:{row}:{C1}"));
        app.ui.wait_for("id:split-pin").unwrap();
        press(&mut app, "id:split-pin");
        match layout {
            // 시트를 닫고 다른 카드를 연다.
            Layout::Focus => press(&mut app, "id:sheet-scrim"),
            // 작업 목록 위의 카드 패널을 닫는다.
            Layout::Project => key(&mut app, "escape"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(300));
        app.ui.settle();
        press(&mut app, &format!("id:{row}:{C2}"));
        app.ui
            .wait_for("id:split-pane")
            .unwrap_or_else(|e| panic!("{layout:?}: {e}"));
        assert!(
            shows(&app, "id:split-pane >> text:쿠폰 중복 적용 버그"),
            "{layout:?}"
        );
    }
}

// ---------- 이슈에서 시작 ----------

fn issues() -> Outcome {
    Outcome::Issues {
        project: "p1".into(),
        issues: vec![
            Issue {
                key: "github:acme/pay#7".into(),
                source: "github".into(),
                place: "acme/pay".into(),
                number: Some(7),
                title: "쿠폰이 두 번 붙는다".into(),
                body: "결제 화면에서 쿠폰을 두 번 누르면 두 번 할인된다.".into(),
                url: "https://github.com/acme/pay/issues/7".into(),
                labels: vec!["bug".into()],
                ..Default::default()
            },
            Issue {
                key: "github:acme/pay#9".into(),
                source: "github".into(),
                place: "acme/pay".into(),
                number: Some(9),
                title: "환불 API 정리".into(),
                card: Some(C3.into()),
                ..Default::default()
            },
        ],
        sources: vec![
            IssueSource {
                source: "github".into(),
                place: "acme/pay".into(),
                ok: true,
                count: 2,
                error: None,
            },
            IssueSource {
                source: "linear".into(),
                place: "linear".into(),
                ok: false,
                count: 0,
                error: Some("401".into()),
            },
        ],
    }
}

#[test]
fn issue_import_prefills_and_starts_a_card() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::ISSUE_IMPORT]));
    board(&mut app);
    app.sent();
    press(&mut app, "id:issues-open");
    app.ui.wait_for("id:issues-dialog").unwrap();
    assert_eq!(new_kinds(&app.sent()), vec!["LoadIssues p1".to_string()]);
    assert!(shows(&app, "text:이슈를 읽는 중"));
    feed(&mut app, issues());
    assert!(shows_id(&app, "issue:github:acme/pay#7"));
    assert!(shows(&app, "id:issue:github:acme/pay#9 >> text:카드 있음"));
    assert!(shows(&app, "text:linear linear: 401"));
    // 거르기.
    app.ui.type_text("id:issue-query", "쿠폰").unwrap();
    app.ui.settle();
    assert!(!shows_id(&app, "issue:github:acme/pay#9"));
    // 고르면 제목·내용이 채워진다. 고쳐서 만든다.
    press(&mut app, "id:issue:github:acme/pay#7");
    assert_eq!(
        app.ui.screen().input_text("id:issue-title").unwrap(),
        Some("쿠폰이 두 번 붙는다")
    );
    assert_eq!(
        app.ui.screen().input_text("id:issue-body").unwrap(),
        Some("결제 화면에서 쿠폰을 두 번 누르면 두 번 할인된다.")
    );
    app.ui.clear("id:issue-title").unwrap();
    app.ui
        .type_text("id:issue-title", "쿠폰 중복 할인 막기")
        .unwrap();
    app.ui.settle();
    press(&mut app, "id:issue-start");
    app.sent();
    press(&mut app, "id:issue-create");
    let sent = app.sent();
    let start = sent
        .iter()
        .find_map(|a| match a {
            Action::StartFromIssue {
                project,
                issue,
                title,
                body,
                start,
                ..
            } => Some((
                project.clone(),
                issue.key.clone(),
                title.clone(),
                body.clone(),
                *start,
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert_eq!(
        start,
        (
            "p1".to_string(),
            "github:acme/pay#7".to_string(),
            "쿠폰 중복 할인 막기".to_string(),
            "결제 화면에서 쿠폰을 두 번 누르면 두 번 할인된다.".to_string(),
            false
        )
    );
    // 서버가 카드를 만들면 창이 닫히고 그 카드가 열린다.
    feed(
        &mut app,
        Outcome::IssueCard {
            card: C1.into(),
            note: "이슈로 카드를 만들었습니다".into(),
        },
    );
    std::thread::sleep(Duration::from_millis(250));
    app.ui.settle();
    assert!(!shows_id(&app, "issues-dialog"));
    assert!(loaded_card(&app.sent()).contains(&C1.to_string()));
    assert!(shows(&app, "text:이슈로 카드를 만들었습니다"));
}

#[test]
fn issue_import_opens_existing_card_and_other_entry_points() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::ISSUE_IMPORT]));
    // 새 카드 창에서 넘어간다.
    app.ui.press_key("mod+n").unwrap();
    app.ui.settle();
    app.ui.wait_for("id:nc-issues").unwrap();
    press(&mut app, "id:nc-issues");
    app.ui.wait_for("id:issues-dialog").unwrap();
    feed(&mut app, issues());
    // 이미 카드가 있는 이슈는 "카드 열기".
    press(&mut app, "id:issue:github:acme/pay#9");
    assert!(shows(&app, "id:issue-create >> text:카드 열기"));
    app.sent();
    press(&mut app, "id:issue-create");
    std::thread::sleep(Duration::from_millis(250));
    app.ui.settle();
    let sent = app.sent();
    assert!(new_kinds(&sent).is_empty(), "{sent:?}");
    assert!(loaded_card(&sent).contains(&C3.to_string()));
    // 팔레트에서도 찾는다.
    app.ui.press_key("mod+k").unwrap();
    app.ui.settle();
    app.ui.type_text("id:palette-input", "이슈").unwrap();
    app.ui.settle();
    assert!(shows(&app, "label:이슈에서 카드 만들기"));
    // 프로젝트형 작업 목록 머리에도 단추가 있다.
    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Project));
    app.ui.wait_for("id:desk-project").unwrap();
    feed(&mut app, flags(&[ids::ISSUE_IMPORT]));
    key(&mut app, "mod+1");
    app.ui.wait_for("id:tasks-column").unwrap();
    assert!(shows(&app, "id:tasks-column >> id:issues-open"));
}

#[test]
fn all_flags_on_build_together() {
    let _g = lock();
    let mut app = start(fixture());
    feed(&mut app, flags(&ALL));
    feed(&mut app, usage());
    open(&mut app, C1);
    for id in [
        "raw-bar",
        "card-usage",
        "split-pin",
        "issues-open",
        "usage-chip",
    ] {
        assert!(shows_id(&app, id), "{id}");
    }
}
