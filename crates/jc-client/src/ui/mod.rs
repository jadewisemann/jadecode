//! GPUI 화면.
//!
//! 화면은 넷이다(사이드바에서 고른다):
//! 1. 오케스트레이터: 프로젝트의 오케스트레이터와 나누는 대화. 일을 맡기는 곳.
//! 2. 확인 요청: 봇이 사람을 기다리는 승인·질문을 한곳에서 처리한다.
//! 3. 보드: 칸반 한 장에 들어온 일 · 단계 열 · 회신 대기. 카드를 누르면 오른쪽에 카드 패널이 열린다.
//! 4. 설정: 시작 화면·알림(일반), 연결, 에이전트와 봇.
//!
//! 어느 화면에서든 ⌘J(빠른 입력)로 오케스트레이터에게 말하고, ⌘K(명령 팔레트)로 옮겨 다닌다.
//!
//! 데이터는 `board::Board`가 갖는다. 쓰기 동작은 **별도 연결**로 백그라운드 스레드에서
//! 실행한다(GPUI 실행기와 tokio를 섞지 않는다). 결과는 `Outcome`과 이벤트 구독으로 돌아온다.

mod board_view;
mod chat;
mod diff_view;
pub mod input;
mod overlay;
mod pages;
mod parts;
mod prefs;
pub mod theme;

use crate::board::{
    AgentInfo, Board, BoardSnapshot, BotInfo, Card as CardData, CardDetail, ConnectorInfo,
    EventRow, IntakeItem, PresetInfo,
};
use crate::format;
use crate::view_model::{self as vm, Attention, InboxItem, MdBlock};
use diff_view::{ParsedDiff, ReviewState};
use gpui::prelude::*;
use gpui::{
    actions, div, px, relative, rgb, rgba, size, AnyElement, App, Application, Bounds, ClickEvent,
    Context, Div, ElementId, Entity, FocusHandle, Focusable, KeyBinding, Menu, MenuItem, OsAction,
    ScrollHandle, SharedString, Stateful, Subscription, SystemMenuType, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use input::{InputEvent, TextInput};
use jc_core::proto::body::CardStatusChanged;
use jc_core::proto::params::CardExitStatusResult;
use jc_core::proto::{kind, CardStatus};
use parts::Btn;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use theme::*;

actions!(
    jadecode,
    [
        Quit,
        NewCard,
        NewProject,
        GoOrchestrator,
        GoInbox,
        GoBoard,
        GoSettings,
        QuickAsk,
        Palette,
        InboxNext,
        InboxPrev,
        InboxAllow,
        InboxDeny,
        OpenLogs,
        ReportIssue,
        CheckUpdate,
        About,
        ToggleWaiting,
        CloseModal,
        Refresh,
        FocusComposer,
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Orchestrator,
    Inbox,
    Board,
    Settings,
}

impl Nav {
    fn key(self) -> &'static str {
        match self {
            Nav::Orchestrator => "orchestrator",
            Nav::Inbox => "inbox",
            Nav::Board => "board",
            Nav::Settings => "settings",
        }
    }

    fn from_key(s: &str) -> Option<Self> {
        Some(match s {
            "orchestrator" => Nav::Orchestrator,
            "inbox" => Nav::Inbox,
            "board" => Nav::Board,
            "settings" => Nav::Settings,
            _ => return None,
        })
    }
}

/// 보드 오른쪽 칸에 무엇을 여는가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    None,
    /// 카드 패널(`selected_card`).
    Card,
    /// 들어온 일 하나(수집함 항목 id). 회신 대기면 회신 패널.
    Intake(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Connectors,
    Agents,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardTab {
    Thread,
    Changes,
    Goal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modal {
    NewProject,
    NewCard,
    /// ⌘J: 어디서든 오케스트레이터에게 한마디.
    QuickAsk,
    /// ⌘K: 찾기와 명령.
    Palette,
}

/// 백그라운드에서 실행할 쓰기·읽기 동작.
#[derive(Debug, Clone)]
enum Action {
    /// `from`은 누를 때 화면에 보인 단계(`expect_stage`로 보낸다).
    Advance {
        card: String,
        from: String,
    },
    SetStatus {
        card: String,
        status: String,
    },
    StartWorker {
        project: String,
        card: String,
        /// 어느 봇을 부를지(worker·reviewer·researcher…).
        bot: String,
        agent: Option<String>,
        then_send: Option<String>,
    },
    StopInstance(String),
    ResolvePermission {
        seq: u64,
        allow: bool,
    },
    SendOrchestrator {
        project: String,
        text: String,
    },
    SendInstance {
        instance: String,
        text: String,
    },
    LoadCard(String),
    LoadHistory {
        key: String,
        topics: Vec<String>,
        limit: u64,
    },
    LoadDiff(String),
    AddProject {
        name: String,
        repo: String,
    },
    AddCard {
        project: String,
        title: String,
        body: String,
        start: bool,
        agent: Option<String>,
    },
    LoadAgents,
    OpenFolder {
        card: Option<String>,
        terminal: bool,
    },
    LoadIntake,
    AddMemo {
        project: String,
        text: String,
    },
    TriageToCard {
        id: String,
        title: String,
        brief: String,
        start: bool,
        project: String,
        agent: Option<String>,
    },
    Archive(String),
    CloseIntake(String),
    Reply {
        id: String,
        text: String,
    },
    AskOrchestratorTriage {
        project: String,
        id: String,
    },
    LoadConnectors,
    SaveConnector {
        name: String,
        project: String,
        preset: String,
        fields: serde_json::Value,
    },
    RemoveConnector(String),
    SyncConnectors(Option<String>),
    TestConnector(String),
    /// 지금 단계의 종료 조건 목록(`card.exit_status`).
    LoadGate(String),
    /// 사람이 지금 단계를 승인한다(`card.approve`).
    Approve {
        card: String,
        note: Option<String>,
    },
    /// 칸반에서 끌어 놓아 단계를 옮긴다. `from`은 끌기 시작할 때 본 단계.
    MoveStage {
        card: String,
        from: String,
        stage: String,
    },
    /// 카드 브랜치를 올리고 PR을 연다(`card.pr_open`). 제목이 비면 서버가 카드 제목을 쓴다.
    OpenPr {
        card: String,
        title: String,
    },
    /// 새 판 확인. `true`면 사람이 메뉴에서 부른 것(결과를 늘 알린다).
    CheckUpdate(bool),
    /// 함께 설치된 `jadecode update`로 갈아 끼운다.
    RunUpdate,
    /// 백엔드와 상주 서비스 상태를 읽는다(설정 → 일반).
    LoadService,
    /// 이 워크스페이스 서버를 서비스로 설치한다(`jadecode service install`과 같은 코드).
    InstallService,
    /// 서비스를 내린다.
    UninstallService,
    /// 원격 접속 상태를 읽는다(설정 → 원격 접속).
    LoadRemote,
    /// 원격 접속을 켜거나 끈다(게이트웨이 서비스 설치·제거).
    RemoteEnable(bool),
    /// 휴대폰 연결 코드와 QR을 만든다.
    RemotePair,
    /// 연결한 기기를 지운다(id).
    RemoteRevoke(String),
    /// 받을 주소와 휴대폰 주소를 바꾼다.
    RemoteAddr {
        addr: String,
        url: String,
    },
    /// 원격으로 워크스페이스를 만들 수 있는 폴더를 더하거나 뺀다.
    RemoteRoot {
        dir: String,
        add: bool,
    },
}

/// 설정 화면이 바로 입력 칸을 그리는 커넥터 프리셋.
const SLACK_PRESET: &str = "slack";

/// 백그라운드 동작의 결과.
enum Outcome {
    Info(String),
    Error(String),
    Card(CardDetail),
    /// 카드의 종료 조건 목록.
    Gate(CardExitStatusResult),
    /// 종료 조건 목록을 읽지 못했다.
    GateFailed,
    /// 승인 요청이 끝났다(성공·실패 모두). 카드 경로.
    ApproveDone(String),
    /// PR 열기 요청이 끝났다(성공·실패 모두). 카드 경로.
    PrDone(String),
    /// 종료 조건 때문에 단계를 옮기지 못했다(카드 경로, 못 채운 조건 안내).
    GateRefused(String, String),
    History {
        key: String,
        rows: Vec<EventRow>,
        /// 이력이 빠짐없이 반영한 마지막 seq.
        upto: u64,
    },
    Diff {
        card: String,
        diff: Box<ParsedDiff>,
    },
    ProjectAdded(String),
    CardAdded(String),
    Agents(Vec<AgentInfo>, Vec<BotInfo>),
    Intake(Vec<IntakeItem>),
    /// 커넥터 목록과 프리셋(프리셋을 못 읽었으면 빈 목록).
    Connectors(Vec<ConnectorInfo>, Vec<PresetInfo>),
    /// 새 판(태그). 없으면 None.
    Update {
        latest: Option<String>,
        manual: bool,
    },
    /// 백엔드·서비스 상태. 읽지 못했으면 그 이유.
    Service(Result<Box<crate::local::ServiceView>, String>),
    /// 설치·제거가 끝났다(알릴 말, 오류인가).
    ServiceDone(String, bool),
    /// 원격 접속 상태. 읽지 못했으면 그 이유.
    Remote(Result<Box<crate::remote::RemoteView>, String>),
    /// 원격 접속 동작이 끝났다(알릴 말, 오류인가).
    RemoteDone(String, bool),
    /// 막 만든 연결 코드.
    RemotePaired(Box<crate::remote::PairView>),
}

/// 화면이 한 프레임에 여러 번, 그리고 프레임마다 쓰는 파생 값.
/// 열쇠(스냅숏 판, 이력 판)가 같으면 다시 계산하지 않는다(애니메이션은 매 프레임 그린다).
#[derive(Default)]
struct ViewCache {
    key: (u64, u64),
    attention: Option<Rc<HashMap<String, Attention>>>,
    inbox: Option<Rc<Vec<InboxItem>>>,
    open_q: Option<Rc<std::collections::HashSet<u64>>>,
    threads: HashMap<String, Rc<Vec<EventRow>>>,
    chats: HashMap<String, Rc<ChatCache>>,
}

/// 대화 하나를 그릴 준비가 된 값: 채팅 칸, 미리 나눈 마크다운, seq → 이벤트 위치.
struct ChatCache {
    events: Rc<Vec<EventRow>>,
    rows: Vec<vm::ChatRow>,
    md: HashMap<u64, Vec<MdBlock>>,
    idx: HashMap<u64, usize>,
    /// 인스턴스 → 머리 이름(`워커 2`).
    names: HashMap<String, String>,
}

impl ChatCache {
    fn new(events: Rc<Vec<EventRow>>, instances: &[crate::board::Instance]) -> Self {
        let map = vm::bot_map(&events, instances);
        let rows = vm::chat_rows(&events, &map);
        let md = vm::chat_markdown(&rows);
        let idx = events.iter().enumerate().map(|(i, e)| (e.seq, i)).collect();
        let names = vm::speaker_names(&rows);
        Self {
            events,
            rows,
            md,
            idx,
            names,
        }
    }

    /// seq의 이벤트.
    fn event(&self, seq: u64) -> Option<&EventRow> {
        self.idx.get(&seq).map(|&i| &self.events[i])
    }
}

/// 구독 스레드와 화면이 나누는 상태.
struct Live {
    snap: Mutex<Arc<BoardSnapshot>>,
    /// 스냅숏이 바뀔 때마다 오른다(화면이 다시 그릴지 정한다).
    version: AtomicU64,
    connected: AtomicBool,
}

pub struct Workspace {
    live: Arc<Live>,
    seen_version: u64,
    focus: FocusHandle,
    nav: Nav,
    side: Side,
    /// 패널이 새로 열릴 때마다 오른다(밀려 들어오는 움직임의 id).
    side_epoch: u64,
    settings_tab: SettingsTab,
    /// 보드에서 사람을 기다리는 카드만 보기.
    only_waiting: bool,
    /// 리뷰어·리서처 같은 추가 봇을 쓰는가(설정).
    extra_bots: bool,
    card_tab: CardTab,
    /// 보드·오케스트레이터가 보는 프로젝트. 보드에서 None이면 모든 프로젝트.
    project: Option<String>,
    selected_card: Option<String>,
    details: HashMap<String, CardDetail>,
    /// 고른 카드의 종료 조건 목록(다른 카드 것이면 쓰지 않는다).
    gate: Option<CardExitStatusResult>,
    /// 읽는 중인 카드. 하나만 보낸다(그사이 바뀌면 `gate_again`).
    gate_loading: Option<String>,
    gate_again: bool,
    /// 조건을 다시 읽을지 본 마지막 이벤트 seq.
    gate_seen: u64,
    /// 승인을 보내고 답을 기다리는 카드(그동안 승인 단추를 막는다).
    approving: Option<String>,
    /// PR 제목을 확인받는 중인 카드(PR 단추를 한 번 누른 상태).
    pr_confirm: Option<String>,
    /// PR을 여는 중인 카드(그동안 단추를 막는다).
    pr_busy: Option<String>,
    pr_title: Entity<TextInput>,
    histories: HashMap<String, Vec<EventRow>>,
    /// 이력 키별로 빠짐없이 반영한 마지막 seq.
    hist_synced: HashMap<String, u64>,
    /// 다시 불러오는 중인 이력 키(같은 요청을 거듭 보내지 않는다).
    hist_loading: std::collections::HashSet<String>,
    /// 이력·카드 상세·변경사항을 최근에 쓴 순서(오래된 것부터 버린다).
    hist_lru: vm::RecentKeys,
    card_lru: vm::RecentKeys,
    diffs: HashMap<String, Rc<ParsedDiff>>,
    /// 변경사항 탭의 접기·코멘트 상태(카드별).
    review: HashMap<String, ReviewState>,
    /// 줄 코멘트 입력칸.
    review_input: Entity<TextInput>,
    diff_scroll: ScrollHandle,
    /// 굴려 보일 파일 상자 순번과 남은 프레임 수.
    diff_scroll_to: Option<(usize, u8)>,
    /// 창 너비(카드 패널 너비를 정한다).
    win_w: f32,
    agents: Vec<AgentInfo>,
    bots: Vec<BotInfo>,
    intake: Vec<IntakeItem>,
    connectors: Vec<ConnectorInfo>,
    /// 커넥터 프리셋(입력 칸 이름). 커넥터 목록과 함께 읽는다.
    presets: Vec<PresetInfo>,
    last_intake_seq: u64,
    conn_project: Option<String>,
    /// 새 판이 있으면 그 태그.
    update_available: Option<String>,
    updating: bool,
    memo_input: Entity<TextInput>,
    reply_input: Entity<TextInput>,
    conn_token: Entity<TextInput>,
    conn_team: Entity<TextInput>,
    conn_channel: Entity<TextInput>,
    agent_choice: Option<String>,
    modal: Option<Modal>,
    /// 모달이 열릴 때마다 오른다(나타나는 움직임의 id).
    modal_epoch: u64,
    new_card_start: bool,
    toast: Option<(String, bool, Instant)>,
    backend_label: String,
    /// 지금 붙어 있는 백엔드(서비스 상태를 읽을 때마다 고친다).
    backend_kind: crate::local::BackendKind,
    /// 설정 → 일반의 백엔드·서비스 상태. 읽지 못했으면 그 이유.
    service: Option<Result<crate::local::ServiceView, String>>,
    /// 서비스 설치·제거를 보내고 답을 기다린다.
    service_busy: bool,
    /// 설정 → 원격 접속의 상태. 읽지 못했으면 그 이유.
    remote: Option<Result<crate::remote::RemoteView, String>>,
    /// 막 만든 연결 코드(화면을 떠나면 지운다).
    remote_pair: Option<crate::remote::PairView>,
    /// 원격 접속 켜기·끄기를 보내고 답을 기다린다.
    remote_busy: bool,
    remote_addr: Entity<TextInput>,
    remote_url: Entity<TextInput>,
    remote_root: Entity<TextInput>,
    /// 마지막으로 본 연결 상태(다시 붙으면 서비스 상태를 다시 읽는다).
    was_connected: bool,
    tx: mpsc::Sender<Action>,
    results: mpsc::Receiver<Outcome>,
    // 입력칸
    composer: Entity<TextInput>,
    orch_input: Entity<TextInput>,
    quick_input: Entity<TextInput>,
    palette_input: Entity<TextInput>,
    answer_input: Entity<TextInput>,
    project_name: Entity<TextInput>,
    project_repo: Entity<TextInput>,
    card_title: Entity<TextInput>,
    card_body: Entity<TextInput>,
    thread_scroll: ScrollHandle,
    orch_scroll: ScrollHandle,
    /// 확인 요청 목록(고른 요청이 보이게 굴린다).
    inbox_scroll: ScrollHandle,
    last_thread_len: usize,
    last_orch_len: usize,
    /// 펼친 도구 호출 묶음(첫 seq).
    open_tools: std::collections::HashSet<u64>,
    /// 카드 대화에서 말을 받을 인스턴스(없으면 첫 봇).
    talk_to: Option<String>,
    /// "봇 부르기" 메뉴를 열었는가.
    bot_menu: bool,
    last_title: String,
    /// 이미 알린 확인 요청(seq). 처음 그릴 때 있던 것은 알리지 않는다.
    notified: Option<std::collections::HashSet<u64>>,
    /// 확인 요청 목록의 키보드 포커스와 고른 줄.
    inbox_focus: FocusHandle,
    inbox_sel: usize,
    /// 명령 팔레트에서 고른 줄.
    palette_sel: usize,
    start_screen: prefs::StartScreen,
    /// 기다리는 일이 있으면 시작 화면보다 확인 요청을 먼저 연다.
    inbox_first: bool,
    /// 확인 요청을 데스크톱 알림으로 알린다.
    notify_inbox: bool,
    /// 카드가 끝나면 알린다.
    notify_done: bool,
    /// 이미 알린 완료 이벤트 중 가장 큰 seq.
    last_done_seq: u64,
    /// 이력이 바뀔 때마다 오른다(파생 값 캐시의 열쇠).
    hist_gen: u64,
    /// 같은 데이터 판에서 다시 계산하지 않는 파생 값.
    view: std::cell::RefCell<ViewCache>,
    _subs: Vec<Subscription>,
}

/// 이력·카드 상세·변경사항을 남겨 두는 최대 개수.
const CACHE_KEYS: usize = 20;

/// 이력 키(카드 주제 또는 `orch/<프로젝트>`)를 불러오는 동작.
fn history_request(key: &str) -> Action {
    match key.strip_prefix("orch/") {
        Some(p) => Action::LoadHistory {
            key: key.to_string(),
            topics: vm::orchestrator_topics(p),
            limit: vm::ORCH_HISTORY_LIMIT as u64,
        },
        None => Action::LoadHistory {
            key: key.to_string(),
            topics: vec![key.to_string()],
            limit: vm::CARD_HISTORY_LIMIT as u64,
        },
    }
}

/// 실행 진입점.
pub fn run(workspace: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    // 떠 있는 서버가 있으면 붙고, 없으면 이 프로세스 안에서 로컬 백엔드를 띄운다.
    let backend = crate::local::ensure_backend(workspace.as_deref())?;
    // 이 컴퓨터의 워크스페이스 목록에 넣는다(원격 접속이 보여 준다).
    if let Some(ws) = &backend.workspace {
        jc_server::gateway::store::register_quiet(ws);
    }
    let backend_kind = backend.kind;
    // 어디서(작업 폴더·주소) 무엇에 붙었나.
    let backend_label = format!(
        "{} · {}",
        backend
            .workspace
            .as_ref()
            .map(|w| format!("작업 폴더 {}", tilde(&w.display().to_string())))
            .unwrap_or_else(|| format!("주소 {}", backend.conn.endpoint)),
        backend.label(),
    );
    let conn = backend.conn.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    // 연결은 만든 런타임에 묶이므로 이 런타임을 구독 스레드가 그대로 쓴다.
    let board = rt.block_on(conn.open())?;

    let (tx, rx) = mpsc::channel::<Action>();
    let (res_tx, res_rx) = mpsc::channel::<Outcome>();
    spawn_action_thread(conn.clone(), backend.clone(), rx, res_tx);

    let live = Arc::new(Live {
        snap: Mutex::new(Arc::new(board.snapshot().clone())),
        version: AtomicU64::new(1),
        connected: AtomicBool::new(true),
    });
    spawn_subscription_thread(rt, board, backend.clone(), live.clone());

    Application::new().run(move |cx: &mut App| {
        // 로컬 백엔드는 앱과 함께 사라진다. 어떤 길로 닫든 정상 종료한다:
        // 서버가 에이전트를 프로세스 그룹째 멈추고, 남은 줄을 확정하고, 색인을 clean으로 닫는다.
        // 붙어 있는 서비스·바깥 서버는 건드리지 않는다(로컬 백엔드가 없으면 아무것도 안 한다).
        // 처음엔 서버에 붙었어도 서비스를 내린 뒤 로컬 백엔드를 띄웠을 수 있어 늘 건다.
        cx.on_app_quit(move |_| {
            crate::local::stop_embedded(Duration::from_secs(15));
            async {}
        })
        .detach();
        input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("secondary-q", Quit, None),
            KeyBinding::new("secondary-n", NewCard, None),
            KeyBinding::new("secondary-shift-n", NewProject, None),
            KeyBinding::new("secondary-1", GoOrchestrator, None),
            KeyBinding::new("secondary-2", GoInbox, None),
            KeyBinding::new("secondary-3", GoBoard, None),
            KeyBinding::new("secondary-,", GoSettings, None),
            KeyBinding::new("secondary-j", QuickAsk, None),
            KeyBinding::new("secondary-k", Palette, None),
            KeyBinding::new("secondary-shift-w", ToggleWaiting, None),
            KeyBinding::new("secondary-r", Refresh, None),
            KeyBinding::new("secondary-l", FocusComposer, None),
            KeyBinding::new("escape", CloseModal, Some("Workspace")),
            KeyBinding::new("j", InboxNext, Some("Inbox")),
            KeyBinding::new("down", InboxNext, Some("Inbox")),
            KeyBinding::new("k", InboxPrev, Some("Inbox")),
            KeyBinding::new("up", InboxPrev, Some("Inbox")),
            KeyBinding::new("a", InboxAllow, Some("Inbox")),
            KeyBinding::new("d", InboxDeny, Some("Inbox")),
        ]);
        cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
        cx.on_action(|_: &OpenLogs, _cx: &mut App| {
            let dir = crate::logging::log_dir();
            let _ = std::fs::create_dir_all(&dir);
            open_path(&dir.display().to_string());
        });
        cx.on_action(|_: &ReportIssue, _cx: &mut App| {
            open_path(&issue_url());
        });
        cx.set_menus(vec![
            Menu {
                name: "jadecode".into(),
                items: vec![
                    MenuItem::action("jadecode 정보", About),
                    MenuItem::action("업데이트 확인…", CheckUpdate),
                    MenuItem::separator(),
                    MenuItem::os_submenu("Services", SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action("jadecode 종료", Quit),
                ],
            },
            Menu {
                name: "파일".into(),
                items: vec![
                    MenuItem::action("새 일 맡기기", NewCard),
                    MenuItem::action("오케스트레이터에게 말하기", QuickAsk),
                    MenuItem::action("새 프로젝트", NewProject),
                ],
            },
            Menu {
                name: "편집".into(),
                items: vec![
                    MenuItem::os_action("잘라내기", input::Cut, OsAction::Cut),
                    MenuItem::os_action("복사", input::Copy, OsAction::Copy),
                    MenuItem::os_action("붙여넣기", input::Paste, OsAction::Paste),
                    MenuItem::os_action("모두 선택", input::SelectAll, OsAction::SelectAll),
                ],
            },
            Menu {
                name: "보기".into(),
                items: vec![
                    MenuItem::action("오케스트레이터", GoOrchestrator),
                    MenuItem::action("확인 요청", GoInbox),
                    MenuItem::action("보드", GoBoard),
                    MenuItem::action("찾기와 명령", Palette),
                    MenuItem::action("나를 기다리는 일만 보기", ToggleWaiting),
                    MenuItem::separator(),
                    MenuItem::action("설정", GoSettings),
                    MenuItem::action("새로고침", Refresh),
                ],
            },
            Menu {
                name: "도움말".into(),
                items: vec![
                    MenuItem::action("문제 보고하기…", ReportIssue),
                    MenuItem::action("로그 폴더 열기", OpenLogs),
                ],
            },
        ]);

        // 화면이 작으면(노트북·CI 1024x768) 창이 화면 밖으로 나가지 않게 줄인다.
        let (mut w, mut h) = (px(1280.), px(820.));
        if let Some(d) = cx.primary_display() {
            let ds = d.bounds().size;
            w = w.min(ds.width * 0.94).max(px(960.));
            h = h.min(ds.height * 0.86).max(px(600.));
        }
        // `JADECODE_WINDOW=1440x900`: 창 크기를 고정한다(스크린샷을 같은 크기로 찍으려고).
        if let Some((fw, fh)) = std::env::var("JADECODE_WINDOW").ok().and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?))
        }) {
            w = px(fw.max(960.));
            h = px(fh.max(600.));
        }
        let bounds = Bounds::centered(None, size(w, h), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // 제목 막대를 투명하게 하고 앱이 그 자리까지 그린다(사이드바 위에 신호등 단추).
                    titlebar: Some(TitlebarOptions {
                        title: Some("jadecode".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(px(14.), px(14.))),
                    }),
                    window_min_size: Some(size(px(960.), px(600.))),
                    app_id: Some("dev.jadewisemann.jadecode".into()),
                    ..Default::default()
                },
                {
                    let live = live.clone();
                    let backend_label = backend_label.clone();
                    move |window, cx| {
                        cx.new(|cx| {
                            Workspace::new(
                                window,
                                cx,
                                live,
                                tx,
                                res_rx,
                                backend_label,
                                backend_kind,
                            )
                        })
                    }
                },
            )
            .expect("창을 열 수 없다");
        window
            .update(cx, |ws, window, cx| {
                window.focus(&ws.focus_handle(cx));
                // 화면 확인용: 화면을 차례로 띄우며 스크린샷을 찍고 끝난다(CI에서 쓴다).
                if let Some(dir) = std::env::var_os("JADECODE_SHOTS") {
                    ws.start_shot_tour(std::path::PathBuf::from(dir), window, cx);
                }
            })
            .ok();
        cx.activate(true);
    });
    Ok(())
}

/// 데스크톱 알림(받은편지함에 새 일이 들어왔을 때). 실패해도 조용히 넘어간다.
fn notify_desktop(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        if cfg!(target_os = "macos") {
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                esc(&body),
                esc(&title)
            );
            let _ = std::process::Command::new("osascript")
                .args(["-e", &script])
                .output();
        } else {
            let _ = std::process::Command::new("notify-send")
                .args([&title, &body])
                .output();
        }
    });
}

/// 파일·폴더·URL을 기본 앱으로 연다.
fn open_path(target: &str) {
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut c = std::process::Command::new(cmd);
    c.arg(target);
    let _ = crate::local::spawn_detached(c);
}

/// 문제 보고 주소. 판·운영체제를 미리 채운다(개인 정보는 넣지 않는다).
fn issue_url() -> String {
    let body = format!(
        "**무엇을 하다가**\n\n**무슨 일이 있었나**\n\n**기대한 것**\n\n---\n판: {}\n운영체제: {} {}\n로그: {}",
        jc_core::version::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::logging::log_path().display()
    );
    let enc: String = body
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://github.com/jadewisemann/jadecode/issues/new?labels=alpha&body={enc}")
}

fn tilde(p: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p.to_string(),
    }
}

fn spawn_action_thread(
    conn: crate::board::Connection,
    backend: crate::local::Backend,
    rx: mpsc::Receiver<Action>,
    out: mpsc::Sender<Outcome>,
) {
    std::thread::Builder::new()
        .name("jadecode-client-actions".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    let _ = out.send(Outcome::Error(vm::local_error_text(
                        "동작 스레드를 띄우지 못했습니다",
                        &[e.to_string()],
                    )));
                    return;
                }
            };
            let mut board: Option<Board> = None;
            let mut ws_root: Option<std::path::PathBuf> = None;
            while let Ok(a) = rx.recv() {
                // 답을 못 받고 끝나도 화면이 기다림을 풀 수 있게 보낼 알림.
                let dropped = dropped_outcome(&a);
                let settled = settled_outcome(&a);
                // 바깥 명령(curl·git·업데이트)은 따로 돌려 승인·보내기가 뒤에 막히지 않게 한다.
                if matches!(a, Action::CheckUpdate(_) | Action::RunUpdate) {
                    spawn_local_action(None, a, out.clone());
                    continue;
                }
                // 서비스 설치·제거는 서버 연결 없이 한다(하는 동안 서버가 바뀐다).
                if matches!(
                    a,
                    Action::LoadService | Action::InstallService | Action::UninstallService
                ) {
                    spawn_service_action(backend.clone(), a, out.clone());
                    continue;
                }
                // 원격 접속은 사용자 설정 폴더만 다룬다(서버 연결 없이).
                if is_remote_action(&a) {
                    spawn_remote_action(a, out.clone());
                    continue;
                }
                // 연결이 끊겼으면 다시 연다.
                if board.as_ref().map(|b| !b.is_connected()).unwrap_or(true) {
                    // RPC만 쓴다: 구독하면 알림이 계속 밀려와 서버 일만 늘린다.
                    board = match rt.block_on(conn.open_rpc()) {
                        Ok(b) => Some(b),
                        Err(e) => {
                            eprintln!("백엔드 연결 실패: {e:#}");
                            let _ = out.send(Outcome::Error(vm::rpc_error_text(
                                "백엔드에 연결하지 못했습니다",
                                &e,
                            )));
                            for o in dropped.into_iter().chain(settled) {
                                let _ = out.send(o);
                            }
                            continue;
                        }
                    };
                }
                let b = board.as_mut().unwrap();
                if ws_root.is_none() {
                    ws_root = rt.block_on(b.workspace()).ok();
                }
                if matches!(a, Action::LoadDiff(_) | Action::OpenFolder { .. }) {
                    spawn_local_action(ws_root.clone(), a, out.clone());
                    continue;
                }
                // 한 동작이 패닉해도 동작 스레드는 살아남아 다음 동작을 받는다.
                // 변종 이름만 남긴다(입력값에 토큰이 들어 있을 수 있다).
                let what: String = format!("{a:?}")
                    .split(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or("")
                    .to_string();
                let lost = std::cell::Cell::new(false);
                let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_action(&rt, b, ws_root.as_deref(), a, &lost)
                })) {
                    Ok(r) => r,
                    Err(_) => {
                        eprintln!("동작 중 패닉: {what}");
                        board = None;
                        if let Some(o) = dropped {
                            let _ = out.send(o);
                        }
                        Outcome::Error(
                            "내부 오류로 동작을 끝내지 못했습니다(도움말 → 로그 폴더 열기)".into(),
                        )
                    }
                };
                // 연결이 끊겨 실패했으면 다음 동작 전에 다시 붙도록 버린다.
                // 서버 거절은 연결 문제가 아니다(오류 글에 무엇이 들었든).
                if lost.get() {
                    board = None;
                }
                let _ = out.send(r);
                if let Some(o) = settled {
                    let _ = out.send(o);
                }
            }
        })
        .ok();
}

/// 동작이 답 없이 끝났을 때(연결 실패·패닉) 대신 보낼 알림. 하나씩만 보내는 읽기가
/// 답을 기다리다 영영 멈추지 않게 한다.
fn dropped_outcome(a: &Action) -> Option<Outcome> {
    matches!(a, Action::LoadGate(_)).then_some(Outcome::GateFailed)
}

/// 동작이 어떻게 끝나든 마지막에 보낼 알림("하는 중" 표시를 푼다).
fn settled_outcome(a: &Action) -> Option<Outcome> {
    match a {
        Action::Approve { card, .. } => Some(Outcome::ApproveDone(card.clone())),
        Action::OpenPr { card, .. } => Some(Outcome::PrDone(card.clone())),
        _ => None,
    }
}

fn run_action(
    rt: &tokio::runtime::Runtime,
    b: &mut Board,
    ws: Option<&std::path::Path>,
    a: Action,
    lost: &std::cell::Cell<bool>,
) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| {
        if crate::board::connection_lost(&e) {
            lost.set(true);
        }
        // 원문(코드·이유·메서드 이름)은 로그로, 알림은 한국어로.
        eprintln!("{what}: {e:#}");
        Outcome::Error(vm::rpc_error_text(what, &e))
    };
    match a {
        Action::Advance { card, from } => match rt.block_on(b.advance(&card, &from)) {
            Ok(stage) => Outcome::Info(format!("다음 단계로: {}", format::stage_label(&stage))),
            Err(e) => match crate::board::exit_unmet(&e) {
                Some((stage, rows)) => Outcome::GateRefused(card, vm::refusal_text(&stage, &rows)),
                None => fail("단계 이동 실패", e),
            },
        },
        Action::SetStatus { card, status } => match rt.block_on(b.set_status(&card, &status)) {
            Ok(()) => Outcome::Info(format!("상태: {}", format::status_label(&status))),
            Err(e) => fail("상태 바꾸기 실패", e),
        },
        Action::StartWorker {
            project,
            card,
            bot,
            agent,
            then_send,
        } => {
            let name = vm::bot_look(&bot).name;
            match rt.block_on(b.start_bot(&project, &card, &bot, agent.as_deref())) {
                Ok(id) => {
                    if let Some(text) = then_send {
                        if let Err(e) = rt.block_on(b.send_to_instance(&id, &text)) {
                            return fail(&format!("{name}에게 보내기 실패"), e);
                        }
                    }
                    Outcome::Info(format!("{name}를 대화에 불렀습니다"))
                }
                Err(e) => fail(&format!("{name} 부르기 실패"), e),
            }
        }
        Action::StopInstance(id) => match rt.block_on(b.stop_instance(&id)) {
            Ok(()) => Outcome::Info("워커를 멈췄습니다".into()),
            Err(e) => fail("멈추기 실패", e),
        },
        Action::ResolvePermission { seq, allow } => {
            let m = if allow { "승인" } else { "거절" };
            match rt.block_on(b.resolve_permission(seq, allow, m)) {
                Ok(()) => Outcome::Info(format!("권한 #{seq} {m}")),
                Err(e) => fail("권한 답 실패", e),
            }
        }
        Action::SendOrchestrator { project, text } => {
            match rt.block_on(b.send_to_orchestrator(&project, &text)) {
                Ok(()) => Outcome::Info("오케스트레이터에게 보냈습니다".into()),
                Err(e) => fail("보내기 실패", e),
            }
        }
        Action::SendInstance { instance, text } => {
            match rt.block_on(b.send_to_instance(&instance, &text)) {
                Ok(()) => Outcome::Info("보냈습니다".into()),
                Err(e) => fail("보내기 실패", e),
            }
        }
        Action::LoadGate(card) => match rt.block_on(b.exit_status(&card)) {
            Ok(r) => Outcome::Gate(r),
            Err(e) => {
                if crate::board::connection_lost(&e) {
                    lost.set(true);
                }
                // 이벤트마다 다시 읽으므로 알림 없이 기록만 한다.
                eprintln!("종료 조건 읽기 실패: {e:#}");
                Outcome::GateFailed
            }
        },
        Action::Approve { card, note } => match rt.block_on(b.approve(&card, note.as_deref())) {
            Ok(stage) => Outcome::Info(format!(
                "{} 단계를 승인했습니다",
                format::stage_label(&stage)
            )),
            Err(e) => fail("승인하지 못했습니다", e),
        },
        Action::OpenPr { card, title } => match rt.block_on(b.pr_open(&card, Some(&title))) {
            Ok(r) => Outcome::Info(vm::pr_opened_text(&r)),
            Err(e) => match crate::board::rpc_error(&e) {
                Some(r) => {
                    eprintln!("PR 열기 실패: {e:#}");
                    Outcome::Error(vm::pr_refusal_text(&r))
                }
                None => fail("PR을 열지 못했습니다", e),
            },
        },
        Action::LoadCard(card) => match rt.block_on(b.card_detail(&card)) {
            Ok(d) => Outcome::Card(d),
            Err(e) => fail("카드 읽기 실패", e),
        },
        Action::LoadHistory { key, topics, limit } => {
            match rt.block_on(b.history_upto(&topics, limit)) {
                Ok((rows, upto)) => Outcome::History { key, rows, upto },
                Err(e) => fail("이력 읽기 실패", e),
            }
        }
        Action::AddProject { name, repo } => match rt.block_on(b.add_project(&name, Some(&repo))) {
            Ok(slug) => Outcome::ProjectAdded(slug),
            Err(e) => fail("프로젝트 만들기 실패", e),
        },
        Action::AddCard {
            project,
            title,
            body,
            start,
            agent,
        } => match rt.block_on(b.add_card(&project, &title, Some(&body))) {
            Ok(path) => {
                if start {
                    if let Err(e) = rt.block_on(b.start_worker(&project, &path, agent.as_deref())) {
                        return fail("카드는 만들었지만 워커 시작 실패", e);
                    }
                }
                Outcome::CardAdded(path)
            }
            Err(e) => fail("카드 만들기 실패", e),
        },
        Action::LoadAgents => {
            let agents = rt.block_on(b.agents()).unwrap_or_default();
            let bots = rt.block_on(b.bots()).unwrap_or_default();
            Outcome::Agents(agents, bots)
        }
        Action::LoadIntake => match rt.block_on(b.intake_list(None)) {
            Ok(v) => Outcome::Intake(v),
            Err(e) => fail("수집함 읽기 실패", e),
        },
        Action::AddMemo { project, text } => {
            let (title, body) = match text.split_once(" - ") {
                Some((t, b)) => (t.trim().to_string(), b.trim().to_string()),
                None => (text.trim().to_string(), String::new()),
            };
            match rt.block_on(b.intake_add(&project, &title, &body)) {
                Ok(_) => Outcome::Info("들어온 일에 넣었습니다".into()),
                Err(e) => fail("메모 넣기 실패", e),
            }
        }
        Action::TriageToCard {
            id,
            title,
            brief,
            start,
            project,
            agent,
        } => match rt.block_on(b.intake_triage(&id, "card", Some(&title), Some(&brief))) {
            Ok(Some(card)) => {
                if start {
                    if let Err(e) = rt.block_on(b.start_worker(&project, &card, agent.as_deref())) {
                        return fail("카드는 만들었지만 워커 시작 실패", e);
                    }
                }
                Outcome::CardAdded(card)
            }
            Ok(None) => Outcome::Error("카드를 만들지 못했습니다".into()),
            Err(e) => fail("카드 만들기 실패", e),
        },
        Action::Archive(id) => match rt.block_on(b.intake_triage(&id, "archive", None, None)) {
            Ok(_) => Outcome::Info("보관했습니다".into()),
            Err(e) => fail("보관 실패", e),
        },
        Action::CloseIntake(id) => match rt.block_on(b.intake_close(&id)) {
            Ok(()) => Outcome::Info("닫았습니다".into()),
            Err(e) => fail("닫기 실패", e),
        },
        Action::Reply { id, text } => match rt.block_on(b.intake_reply(&id, &text)) {
            Ok(()) => Outcome::Info("답장을 보냈습니다".into()),
            Err(e) => fail("답장 보내기 실패", e),
        },
        Action::AskOrchestratorTriage { project, id } => {
            let text = format!(
                "수집 항목 {id}를 `intake_get`으로 읽고 `intake_triage`로 분류해 주세요. 코드 작업이면 원문 없이도 일할 수 있게 짧은 brief와 done_when을 써서 카드로 만들고 워커를 붙여 주세요."
            );
            match rt.block_on(b.send_to_orchestrator(&project, &text)) {
                Ok(()) => Outcome::Info("오케스트레이터에게 분류를 맡겼습니다".into()),
                Err(e) => fail("오케스트레이터에게 보내기 실패", e),
            }
        }
        Action::LoadConnectors => match rt.block_on(b.connectors()) {
            Ok(v) => Outcome::Connectors(v, rt.block_on(b.connector_presets()).unwrap_or_default()),
            Err(e) => fail("커넥터 읽기 실패", e),
        },
        Action::SaveConnector {
            name,
            project,
            preset,
            fields,
        } => match rt.block_on(b.connector_save(&name, &project, &preset, fields)) {
            Ok(()) => match rt.block_on(b.connector_sync(Some(&name))) {
                Ok((n, errs)) if errs.is_empty() => {
                    Outcome::Info(format!("{name} 연결됨 · 새 항목 {n}개"))
                }
                Ok((_, errs)) => {
                    Outcome::Error(format!("저장했지만 동기화 실패 · {}", errs.join("; ")))
                }
                Err(e) => fail("저장했지만 동기화 실패", e),
            },
            Err(e) => fail("커넥터 저장 실패", e),
        },
        Action::RemoveConnector(name) => match rt.block_on(b.connector_remove(&name)) {
            Ok(()) => Outcome::Info(format!("{name} 연결을 지웠습니다")),
            Err(e) => fail("지우기 실패", e),
        },
        Action::SyncConnectors(name) => match rt.block_on(b.connector_sync(name.as_deref())) {
            Ok((n, errs)) if errs.is_empty() => Outcome::Info(format!("동기화 · 새 항목 {n}개")),
            Ok((_, errs)) => Outcome::Error(format!("동기화 실패 · {}", errs.join("; "))),
            Err(e) => fail("동기화 실패", e),
        },
        Action::TestConnector(name) => match rt.block_on(b.connector_test(&name)) {
            Ok(tools) => Outcome::Info(format!("{name} 정상 · 도구 {}개", tools.len())),
            Err(e) => fail("연결 시험 실패", e),
        },
        Action::MoveStage { card, from, stage } => {
            match rt.block_on(b.move_to_stage(&card, &from, &stage)) {
                Ok(stage) => {
                    Outcome::Info(format!("{} 단계로 옮겼습니다", format::stage_label(&stage)))
                }
                Err(e) => match crate::board::exit_unmet(&e) {
                    Some((stage, rows)) => {
                        Outcome::GateRefused(card, vm::refusal_text(&stage, &rows))
                    }
                    None => fail("단계를 옮기지 못했습니다", e),
                },
            }
        }
        a @ (Action::CheckUpdate(_)
        | Action::RunUpdate
        | Action::LoadDiff(_)
        | Action::OpenFolder { .. }) => run_local(ws, a),
        Action::LoadService | Action::InstallService | Action::UninstallService => {
            Outcome::Error("서비스 동작은 따로 돈다".into())
        }
        Action::LoadRemote
        | Action::RemoteEnable(_)
        | Action::RemotePair
        | Action::RemoteRevoke(_)
        | Action::RemoteAddr { .. }
        | Action::RemoteRoot { .. } => Outcome::Error("원격 접속 동작은 따로 돈다".into()),
    }
}

fn is_remote_action(a: &Action) -> bool {
    matches!(
        a,
        Action::LoadRemote
            | Action::RemoteEnable(_)
            | Action::RemotePair
            | Action::RemoteRevoke(_)
            | Action::RemoteAddr { .. }
            | Action::RemoteRoot { .. }
    )
}

/// 원격 접속 동작을 따로 스레드에서 돌린다. 끝나면 상태를 다시 읽어 보낸다.
fn spawn_remote_action(a: Action, out: mpsc::Sender<Outcome>) {
    let _ = std::thread::Builder::new()
        .name("jadecode-client-remote".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                use crate::remote as rm;
                let paths = match rm::paths() {
                    Ok(p) => p,
                    Err(e) => {
                        let msg = local_fail("원격 접속 설정 폴더를 찾지 못했습니다", &e);
                        let _ = out.send(Outcome::Remote(Err(msg)));
                        return;
                    }
                };
                let mut runner = jc_server::service::runner_from_env();
                let done: Option<(String, bool)> = match a {
                    Action::RemoteEnable(on) => {
                        Some(match rm::set_enabled(&paths, on, runner.as_mut()) {
                            Ok(m) => (m, false),
                            Err(e) => (local_fail("원격 접속을 바꾸지 못했습니다", &e), true),
                        })
                    }
                    Action::RemotePair => match rm::pair(&paths) {
                        Ok(pv) => {
                            let _ = out.send(Outcome::RemotePaired(Box::new(pv)));
                            None
                        }
                        Err(e) => Some((local_fail("연결 코드를 만들지 못했습니다", &e), true)),
                    },
                    Action::RemoteRevoke(id) => Some(match rm::revoke(&paths, &id) {
                        Ok(true) => ("기기 연결을 끊었습니다".into(), false),
                        Ok(false) => ("이미 없는 기기입니다".into(), false),
                        Err(e) => (local_fail("기기를 지우지 못했습니다", &e), true),
                    }),
                    Action::RemoteAddr { addr, url } => {
                        Some(match rm::save_addr(&paths, &addr, &url) {
                            Ok(()) => (
                                "주소를 바꿨습니다. 게이트웨이를 껐다 켜면 새 주소로 받습니다"
                                    .into(),
                                false,
                            ),
                            Err(e) => (local_fail("주소를 바꾸지 못했습니다", &e), true),
                        })
                    }
                    Action::RemoteRoot { dir, add } => {
                        Some(match rm::edit_root(&paths, &dir, add) {
                            Ok(()) => (
                                if add {
                                    "폴더를 더했습니다".into()
                                } else {
                                    "폴더를 뺐습니다".into()
                                },
                                false,
                            ),
                            Err(e) => (local_fail("폴더를 바꾸지 못했습니다", &e), true),
                        })
                    }
                    _ => None,
                };
                if let Some((msg, err)) = done {
                    let _ = out.send(Outcome::RemoteDone(msg, err));
                }
                let view = rm::load(&paths, runner.as_mut())
                    .map(Box::new)
                    .map_err(|e| local_fail("원격 접속 상태를 읽지 못했습니다", &e));
                let _ = out.send(Outcome::Remote(view));
            }));
            if r.is_err() {
                let _ = out.send(Outcome::RemoteDone(
                    "내부 오류로 원격 접속 동작을 끝내지 못했습니다".into(),
                    true,
                ));
            }
        });
}

/// 서비스 상태 읽기·설치·제거를 따로 스레드에서 돌린다. 끝나면 상태를 다시 읽어 보낸다.
fn spawn_service_action(backend: crate::local::Backend, a: Action, out: mpsc::Sender<Outcome>) {
    let _ = std::thread::Builder::new()
        .name("jadecode-client-service".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut runner = jc_server::service::runner_from_env();
                let done = match a {
                    Action::InstallService => Some(
                        match crate::local::install_service(&backend, runner.as_mut()) {
                            Ok(r) => (vm::service_installed_text(&r), false),
                            Err(e) => (local_fail("서비스를 설치하지 못했습니다", &e), true),
                        },
                    ),
                    Action::UninstallService => Some(
                        match crate::local::uninstall_service(&backend, runner.as_mut()) {
                            Ok(true) => ("서비스를 내리고 지웠습니다".to_string(), false),
                            Ok(false) => ("설치된 서비스가 없습니다".to_string(), false),
                            Err(e) => (local_fail("서비스를 지우지 못했습니다", &e), true),
                        },
                    ),
                    _ => None,
                };
                if let Some((msg, err)) = done {
                    let _ = out.send(Outcome::ServiceDone(msg, err));
                }
                let view = crate::local::service_view(&backend, runner.as_mut())
                    .map(Box::new)
                    .map_err(|e| local_fail("서비스 상태를 읽지 못했습니다", &e));
                let _ = out.send(Outcome::Service(view));
            }));
            if r.is_err() {
                let _ = out.send(Outcome::ServiceDone(
                    "내부 오류로 서비스 동작을 끝내지 못했습니다".into(),
                    true,
                ));
            }
        });
}

/// 앱 안 동작 실패 알림(`{무엇} · {까닭}`). 오류 사슬 전체는 로그로.
fn local_fail(what: &str, e: &anyhow::Error) -> String {
    eprintln!("{what}: {e:#}");
    let chain: Vec<String> = e.chain().map(|c| c.to_string()).collect();
    vm::local_error_text(what, &chain)
}

/// 서버 연결 없이 하는 동작을 따로 스레드에서 돌린다.
fn spawn_local_action(ws: Option<std::path::PathBuf>, a: Action, out: mpsc::Sender<Outcome>) {
    let _ = std::thread::Builder::new()
        .name("jadecode-client-local".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_local(ws.as_deref(), a)
            }))
            .unwrap_or_else(|_| Outcome::Error("내부 오류로 동작을 끝내지 못했습니다".into()));
            let _ = out.send(r);
        });
}

/// 바깥 명령으로 하는 동작(업데이트·변경사항·폴더 열기).
fn run_local(ws: Option<&std::path::Path>, a: Action) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| Outcome::Error(local_fail(what, &e));
    match a {
        Action::LoadDiff(card) => {
            let Some(ws) = ws else {
                return Outcome::Error(
                    "워크스페이스 위치를 몰라 변경사항을 읽지 못했습니다".into(),
                );
            };
            let text = vm::collect_diff(&ws.join(&card), 4000);
            // 나누기와 칠하기도 여기(동작 스레드)에서 한다.
            Outcome::Diff {
                card,
                diff: Box::new(ParsedDiff::new(&text)),
            }
        }
        Action::CheckUpdate(manual) => match latest_release_tag() {
            Ok(tag) => Outcome::Update {
                latest: jc_core::version::is_newer(&tag, jc_core::version::VERSION).then_some(tag),
                manual,
            },
            Err(e) if manual => fail("업데이트를 확인하지 못했습니다", e),
            Err(_) => Outcome::Update {
                latest: None,
                manual,
            },
        },
        Action::RunUpdate => {
            let exe = std::env::current_exe().ok();
            let mut cmd = std::process::Command::new(crate::local::jadecode_cli());
            cmd.arg("update");
            // 지금 실행 중인 앱 번들을 갈아 끼우게 한다(/Applications 밖에 둔 경우 포함).
            if let Some(app) = exe.as_ref().and_then(|e| {
                e.ancestors()
                    .find(|a| a.extension().is_some_and(|x| x == "app"))
            }) {
                cmd.env("JADECODE_APP", app);
            }
            match cmd.output() {
                Ok(o) if o.status.success() => {
                    Outcome::Info("업데이트를 설치했습니다. 앱을 다시 시작하면 적용됩니다".into())
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    eprintln!("업데이트 실패: {}", err.trim());
                    let why = match err.trim() {
                        "" => format!("종료 코드 {}", o.status.code().unwrap_or(-1)),
                        e => e.to_string(),
                    };
                    Outcome::Error(vm::local_error_text("업데이트하지 못했습니다", &[why]))
                }
                Err(e) => Outcome::Error(vm::local_error_text(
                    "업데이트하지 못했습니다",
                    &[vm::spawn_io_text("jadecode", &e)],
                )),
            }
        }
        Action::OpenFolder { card, terminal } => {
            let Some(ws) = ws else {
                return Outcome::Error("워크스페이스 위치를 알 수 없습니다".into());
            };
            let dir = match &card {
                Some(c) => ws.join(c),
                None => ws.to_path_buf(),
            };
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            let r = if cfg!(target_os = "macos") {
                let mut c = std::process::Command::new(opener);
                if terminal {
                    c.args(["-a", "Terminal"]);
                }
                c.arg(&dir);
                crate::local::spawn_detached(c)
            } else {
                let mut c = std::process::Command::new(opener);
                c.arg(&dir);
                crate::local::spawn_detached(c)
            };
            match r {
                Ok(_) => {
                    Outcome::Info(format!("열었습니다: {}", tilde(&dir.display().to_string())))
                }
                Err(e) => Outcome::Error(vm::local_error_text(
                    "폴더를 열지 못했습니다",
                    &[vm::spawn_io_text(opener, &e)],
                )),
            }
        }
        _ => Outcome::Error("지원하지 않는 동작".into()),
    }
}

/// GitHub에서 초안이 아닌 최신 릴리즈 태그를 읽는다(curl 사용, 10초 제한).
fn latest_release_tag() -> anyhow::Result<String> {
    let out = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            "User-Agent: jadecode-app",
            "https://api.github.com/repos/jadewisemann/jadecode/releases?per_page=5",
        ])
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => anyhow::anyhow!("curl을 찾지 못했습니다"),
            _ => anyhow::anyhow!("curl을 실행하지 못했습니다"),
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        eprintln!("업데이트 확인 실패: {}", err.trim());
        anyhow::bail!("{}", vm::update_check_error_text(out.status.code(), &err));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| anyhow::anyhow!("릴리즈 목록을 읽지 못했습니다"))?;
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .find_map(|r| r["tag_name"].as_str().map(String::from))
        .ok_or_else(|| anyhow::anyhow!("릴리즈를 찾지 못했습니다"))
}

/// 이벤트를 받아 공유 스냅숏을 갱신한다. 연결이 끊기면 2초마다 다시 붙는다.
fn spawn_subscription_thread(
    rt: tokio::runtime::Runtime,
    board: Board,
    backend: crate::local::Backend,
    live: Arc<Live>,
) {
    let conn = backend.conn.clone();
    std::thread::Builder::new()
        .name("jadecode-client-sub".into())
        .spawn(move || {
            rt.block_on(async move {
                let mut board = board;
                loop {
                    if !board.is_connected() {
                        live.connected.store(false, Ordering::Relaxed);
                        live.version.fetch_add(1, Ordering::Relaxed);
                        let mut misses = 0;
                        loop {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            // 로컬 백엔드가 죽었거나 붙어 있던 서버가 사라졌으면 로컬 백엔드를 띄운다
                            // (안 그러면 영영 못 붙는다). 서비스가 다시 뜨는 중이면 기다린다.
                            if let Err(e) = backend.revive(misses) {
                                eprintln!("로컬 백엔드 다시 띄우기 실패: {e:#}");
                            }
                            misses += 1;
                            if let Ok(b) = conn.open().await {
                                board = b;
                                break;
                            }
                        }
                        live.connected.store(true, Ordering::Relaxed);
                        if let Ok(mut s) = live.snap.lock() {
                            *s = Arc::new(board.snapshot().clone());
                        }
                        live.version.fetch_add(1, Ordering::Relaxed);
                    }
                    if let Some(rows) = board.poll().await {
                        if let Ok(mut s) = live.snap.lock() {
                            // 이벤트가 왔을 때만 바꾼다. 화면이 옛 사본을 놓았으면 제자리에서.
                            crate::board::publish(&mut s, board.snapshot(), &rows);
                        }
                        live.version.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        })
        .ok();
}
// ---------- 끌어 놓기 ----------

/// 칸반에서 끄는 카드.
#[derive(Clone)]
struct DragCard {
    path: String,
    title: String,
    stage: String,
}

/// 칸반에서 끌고 있는 들어온 일.
struct DragIntake {
    id: String,
    title: String,
    brief: String,
    project: String,
}

/// 끄는 동안 커서를 따라다니는 작은 타일.
struct DragPreview(String);

impl Render for DragPreview {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(10.))
            .w(px(236.))
            .rounded(px(11.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(ACCENT))
            .shadow(parts::float_shadow())
            .text_size(px(FS_UI))
            .font_weight(parts::W_MEDIUM)
            .text_color(rgb(TEXT))
            .truncate()
            .child(self.0.clone())
    }
}

// ---------- 공용 부품(봇 얼굴) ----------

/// 봇 아바타 그림(표정별 SVG를 만들어 캐시한다).
fn bot_image(look: &vm::BotLook, mood: vm::Mood) -> Arc<gpui::Image> {
    use std::sync::OnceLock;
    type Key = (String, u32, vm::Mood);
    static CACHE: OnceLock<Mutex<HashMap<Key, Arc<gpui::Image>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut m = cache.lock().unwrap_or_else(|e| e.into_inner());
    m.entry((look.key.clone(), look.color, mood))
        .or_insert_with(|| {
            let svg = vm::bot_svg(&look.key, look.color, mood);
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Svg,
                vm::swap_red_blue(svg.as_bytes()),
            ))
        })
        .clone()
}

/// 대화 속 봇 얼굴.
fn avatar(look: &vm::BotLook, size: f32) -> Div {
    avatar_mood(look, vm::Mood::Talk, size)
}

/// 상태를 눈으로 보여 주는 봇 얼굴. 일하는 중이면 강조색 고리를 두른다.
fn avatar_mood(look: &vm::BotLook, mood: vm::Mood, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .when(mood == vm::Mood::Work, |d| {
            d.shadow(parts::ring(look.color, 0.32, 3.))
        })
        .child(gpui::img(bot_image(look, mood)).size(px(size)))
}

/// 하위 화면(chat·pages·board_view)도 이 이름으로 쓴다.
pub(crate) use jc_core::time::now_ms;

/// 프로젝트 이름(없으면 slug).
fn project_label(snap: &BoardSnapshot, slug: &str) -> String {
    snap.projects
        .iter()
        .find(|p| p.slug == slug)
        .map(|p| {
            if p.name.is_empty() {
                p.slug.clone()
            } else {
                p.name.clone()
            }
        })
        .unwrap_or_else(|| slug.to_string())
}

/// 카드 상태 → 알약.
fn status_pill(status: &str, needs: bool) -> Div {
    use parts::pill;
    if needs {
        return pill("확인 필요", Tone::Wait);
    }
    // 사람 대기는 "확인 필요"로 쓴다(`format::status_label`은 "사람 대기"). 문구는 일부러 다르다.
    match CardStatus::parse(status) {
        Some(CardStatus::Working) => pill("일하는 중", Tone::Work),
        Some(CardStatus::Done) => pill("끝남", Tone::Done),
        Some(CardStatus::Blocked | CardStatus::Failed) => {
            pill(format::status_label(status), Tone::Err)
        }
        Some(CardStatus::WaitingHuman) => pill("확인 필요", Tone::Wait),
        Some(CardStatus::Idle) | None => pill("대기", Tone::Idle),
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 입력칸 이벤트를 받는 쪽.
type OnInput = fn(&mut Workspace, &InputEvent, &mut Window, &mut Context<Workspace>);

impl Workspace {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        live: Arc<Live>,
        tx: mpsc::Sender<Action>,
        results: mpsc::Receiver<Outcome>,
        backend_label: String,
        backend_kind: crate::local::BackendKind,
    ) -> Self {
        let composer = cx.new(|cx| TextInput::new(cx, "워커에게 말하기").multiline(8).bare());
        let orch_input = cx.new(|cx| {
            TextInput::new(cx, "오케스트레이터에게 할 일을 말하세요")
                .multiline(8)
                .bare()
        });
        let quick_input = cx.new(|cx| {
            TextInput::new(
                cx,
                "무엇을 맡길까요? 예: 결제 쿠폰 중복 버그, 카드 만들고 워커 붙여줘",
            )
            .multiline(6)
            .bare()
        });
        let palette_input = cx.new(|cx| {
            TextInput::new(cx, "화면, 카드, 명령 찾기")
                .keep_on_submit()
                .bare()
        });
        let answer_input = cx.new(|cx| {
            TextInput::new(cx, "직접 답하기 · Enter로 보내기")
                .multiline(5)
                .bare()
        });
        let project_name = cx.new(|cx| TextInput::new(cx, "프로젝트 이름 (영문·숫자)"));
        let project_repo = cx.new(|cx| TextInput::new(cx, "코드 레포 폴더 · 예: ~/code/myapp"));
        let card_title = cx.new(|cx| TextInput::new(cx, "무엇을 할까요?"));
        let card_body =
            cx.new(|cx| TextInput::new(cx, "자세한 설명 (선택) · ⇧Enter 줄바꿈").multiline(6));
        let memo_input = cx.new(|cx| TextInput::new(cx, "메모로 일 추가 · Enter"));
        let reply_input = cx.new(|cx| {
            TextInput::new(cx, "회신 내용 · Enter 보내기 · ⇧Enter 줄바꿈")
                .multiline(8)
                .bare()
        });
        let conn_token = cx.new(|cx| TextInput::new(cx, "봇 토큰 (xoxb-…)").secret());
        let conn_team = cx.new(|cx| TextInput::new(cx, "워크스페이스 ID (T…)"));
        let conn_channel = cx.new(|cx| TextInput::new(cx, "채널 ID (C…)"));
        let remote_addr = cx.new(|cx| TextInput::new(cx, "받을 주소 · 127.0.0.1:7391"));
        let remote_url =
            cx.new(|cx| TextInput::new(cx, "휴대폰 주소 (선택) · https://<기기>.<tailnet>.ts.net"));
        let remote_root = cx.new(|cx| TextInput::new(cx, "폴더 더하기 · 예: ~/work"));
        let review_input = cx.new(|cx| {
            TextInput::new(cx, "이 줄에 대한 코멘트")
                .multiline(4)
                .bare()
        });
        let pr_title = cx.new(|cx| TextInput::new(cx, "PR 제목 · Enter로 열기"));

        let mut subs = vec![];
        {
            let mut watch = |input: &Entity<TextInput>, f: OnInput, cx: &mut Context<Self>| {
                subs.push(cx.subscribe_in(
                    input,
                    window,
                    move |this, _, ev: &InputEvent, window, cx| f(this, ev, window, cx),
                ));
            };
            watch(
                &composer,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.send_from_composer(t.clone(), cx)
                    }
                    InputEvent::Cancelled => window.focus(&this.focus),
                    _ => {}
                },
                cx,
            );
            watch(
                &orch_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.send_to_orchestrator(t.clone(), cx)
                    }
                    InputEvent::Cancelled => window.focus(&this.focus),
                    _ => {}
                },
                cx,
            );
            watch(
                &quick_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.send_to_orchestrator(t.clone(), cx);
                        this.toast("오케스트레이터에게 맡겼습니다", false);
                        this.close_modal(window, cx);
                    }
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    _ => {}
                },
                cx,
            );
            watch(
                &palette_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(_) => this.palette_run(window, cx),
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    InputEvent::Changed => {
                        this.palette_sel = 0;
                        cx.notify();
                    }
                    InputEvent::Nav(d) => {
                        let n = this.palette_items(cx).len().max(1);
                        this.palette_sel =
                            (this.palette_sel as i64 + *d as i64).rem_euclid(n as i64) as usize;
                        cx.notify();
                    }
                },
                cx,
            );
            watch(
                &answer_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.answer_selected(t.clone(), cx)
                    }
                    InputEvent::Cancelled => window.focus(&this.inbox_focus),
                    _ => {}
                },
                cx,
            );
            watch(
                &project_name,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(_) => window.focus(&this.project_repo.focus_handle(cx)),
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    _ => {}
                },
                cx,
            );
            watch(
                &project_repo,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(_) => this.submit_project(window, cx),
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    _ => {}
                },
                cx,
            );
            watch(
                &card_title,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(_) => window.focus(&this.card_body.focus_handle(cx)),
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    _ => {}
                },
                cx,
            );
            watch(
                &card_body,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(_) => this.submit_card(window, cx),
                    InputEvent::Cancelled => this.close_modal(window, cx),
                    _ => {}
                },
                cx,
            );
            watch(
                &memo_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.add_memo(t.clone(), cx)
                    }
                    InputEvent::Cancelled => window.focus(&this.focus),
                    _ => {}
                },
                cx,
            );
            watch(
                &review_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) => this.add_comment(t.clone(), cx),
                    InputEvent::Cancelled => {
                        this.cancel_comment(cx);
                        window.focus(&this.focus);
                    }
                    _ => {}
                },
                cx,
            );
            watch(
                &pr_title,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) => {
                        if let Some(card) = this.pr_confirm.clone() {
                            this.open_pr(card, t.clone(), cx);
                        }
                        window.focus(&this.focus);
                    }
                    InputEvent::Cancelled => {
                        this.pr_confirm = None;
                        window.focus(&this.focus);
                        cx.notify();
                    }
                    _ => {}
                },
                cx,
            );
            watch(
                &reply_input,
                |this, ev, window, cx| match ev {
                    InputEvent::Submitted(t) if !t.trim().is_empty() => {
                        this.send_reply(t.clone(), cx)
                    }
                    InputEvent::Cancelled => window.focus(&this.focus),
                    _ => {}
                },
                cx,
            );
        }
        for (from, to) in [
            (conn_token.clone(), Some(conn_team.clone())),
            (conn_team.clone(), Some(conn_channel.clone())),
            (conn_channel.clone(), None),
        ] {
            subs.push(cx.subscribe_in(
                &from,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::Submitted(_) = ev {
                        match &to {
                            Some(next) => window.focus(&next.focus_handle(cx)),
                            None => this.save_slack(cx),
                        }
                    }
                },
            ));
        }

        // 결과·스냅숏 변화를 화면에 반영하는 주기 작업.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            if this.update(cx, |this, cx| this.pump(cx)).is_err() {
                break;
            }
        })
        .detach();

        let _ = tx.send(Action::LoadAgents);
        let _ = tx.send(Action::LoadIntake);
        let _ = tx.send(Action::LoadConnectors);
        if !jc_core::version::is_dev_build() {
            let _ = tx.send(Action::CheckUpdate(false));
        }

        // 시작 화면: 설정값 → (기다리는 일이 있으면) 확인 요청.
        let start_screen = prefs::load_start_screen();
        let inbox_first = prefs::get_bool("inbox_first", true);
        let snap0 = live.snap.lock().map(|s| s.clone()).unwrap_or_default();
        let mut nav = match start_screen {
            prefs::StartScreen::Orchestrator => Nav::Orchestrator,
            prefs::StartScreen::Inbox => Nav::Inbox,
            prefs::StartScreen::Board => Nav::Board,
            prefs::StartScreen::Last => prefs::get_str("last_screen")
                .and_then(|s| Nav::from_key(&s))
                .unwrap_or(Nav::Orchestrator),
        };
        if inbox_first && !vm::inbox(&snap0).is_empty() {
            nav = Nav::Inbox;
        }
        let project = prefs::get_str("last_project")
            .filter(|p| snap0.projects.iter().any(|x| &x.slug == p))
            .or_else(|| snap0.projects.first().map(|p| p.slug.clone()));
        if let Some(p) = &project {
            let _ = tx.send(history_request(&format!("orch/{p}")));
        }
        let last_done_seq = snap0.head_seq;

        Self {
            live,
            seen_version: 0,
            focus: cx.focus_handle(),
            nav,
            side: Side::None,
            side_epoch: 0,
            settings_tab: SettingsTab::General,
            only_waiting: false,
            extra_bots: prefs::load_extra_bots(),
            card_tab: CardTab::Thread,
            project,
            selected_card: None,
            details: HashMap::new(),
            gate: None,
            gate_loading: None,
            gate_again: false,
            gate_seen: 0,
            approving: None,
            pr_confirm: None,
            pr_busy: None,
            pr_title,
            histories: HashMap::new(),
            hist_synced: HashMap::new(),
            hist_loading: Default::default(),
            hist_lru: Default::default(),
            card_lru: Default::default(),
            diffs: HashMap::new(),
            review: HashMap::new(),
            review_input,
            diff_scroll: ScrollHandle::new(),
            diff_scroll_to: None,
            win_w: 1440.,
            agents: vec![],
            bots: vec![],
            agent_choice: None,
            modal: None,
            modal_epoch: 0,
            new_card_start: true,
            toast: None,
            backend_label,
            backend_kind,
            service: None,
            service_busy: false,
            remote: None,
            remote_pair: None,
            remote_busy: false,
            remote_addr,
            remote_url,
            remote_root,
            was_connected: true,
            tx,
            results,
            composer,
            orch_input,
            quick_input,
            palette_input,
            answer_input,
            project_name,
            project_repo,
            card_title,
            card_body,
            intake: vec![],
            connectors: vec![],
            presets: vec![],
            last_intake_seq: 0,
            conn_project: None,
            update_available: None,
            updating: false,
            memo_input,
            reply_input,
            conn_token,
            conn_team,
            conn_channel,
            thread_scroll: ScrollHandle::new(),
            orch_scroll: ScrollHandle::new(),
            inbox_scroll: ScrollHandle::new(),
            last_thread_len: 0,
            last_orch_len: 0,
            open_tools: Default::default(),
            talk_to: None,
            bot_menu: false,
            last_title: String::new(),
            notified: None,
            inbox_focus: cx.focus_handle(),
            inbox_sel: 0,
            palette_sel: 0,
            start_screen,
            inbox_first,
            notify_inbox: prefs::get_bool("notify_inbox", true),
            notify_done: prefs::get_bool("notify_done", false),
            last_done_seq,
            hist_gen: 0,
            view: Default::default(),
            _subs: subs,
        }
    }

    fn snap(&self) -> Arc<BoardSnapshot> {
        self.live
            .snap
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| Arc::new(BoardSnapshot::default()))
    }

    fn send(&self, a: Action) {
        let _ = self.tx.send(a);
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), error, Instant::now()));
    }

    /// 화면을 옮긴다. 마지막 화면을 기억한다(시작 화면이 "마지막 화면"일 때 쓴다).
    fn go(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav != nav {
            prefs::set_str("last_screen", nav.key());
        }
        self.nav = nav;
        self.modal = None;
        match nav {
            Nav::Orchestrator => {
                if self.project.is_none() {
                    self.project = self.snap().projects.first().map(|p| p.slug.clone());
                }
                if let Some(p) = self.project.clone() {
                    self.load_orchestrator(&p);
                }
                self.orch_scroll.scroll_to_bottom();
                window.focus(&self.orch_input.focus_handle(cx));
            }
            Nav::Inbox => {
                self.inbox_sel = 0;
                window.focus(&self.inbox_focus);
            }
            Nav::Board => window.focus(&self.focus),
            Nav::Settings => {
                self.send(Action::LoadConnectors);
                self.send(Action::LoadAgents);
                self.send(Action::LoadService);
                self.send(Action::LoadRemote);
                window.focus(&self.focus);
            }
        }
        cx.notify();
    }

    fn load_orchestrator(&self, project: &str) {
        self.send(history_request(&format!("orch/{project}")));
    }

    /// 백그라운드 결과를 반영하고, 바뀐 것이 있으면 다시 그린다.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        while let Ok(o) = self.results.try_recv() {
            dirty = true;
            match o {
                Outcome::Info(m) => {
                    if self.updating && m.starts_with("업데이트") {
                        self.updating = false;
                        self.update_available = None;
                    }
                    self.toast(m, false)
                }
                Outcome::Error(m) => {
                    if m.starts_with("업데이트") {
                        self.updating = false;
                    }
                    if m.starts_with("이력 읽기 실패") {
                        // 다음 빈틈에서 다시 시도한다.
                        self.hist_loading.clear();
                    }
                    self.toast(m, true)
                }
                Outcome::Card(d) => {
                    self.card_lru.touch(&d.path);
                    self.details.insert(d.path.clone(), d);
                    self.evict_cards();
                }
                Outcome::Gate(r) => {
                    self.gate_loading = None;
                    if self.selected_card.as_deref() == Some(r.path.as_str()) {
                        self.gate = Some(r);
                    }
                    self.gate_follow_up();
                }
                Outcome::GateFailed => {
                    self.gate_loading = None;
                    self.gate_follow_up();
                }
                Outcome::ApproveDone(card) => {
                    if self.approving.as_deref() == Some(card.as_str()) {
                        self.approving = None;
                    }
                }
                Outcome::PrDone(card) => {
                    if self.pr_busy.as_deref() == Some(card.as_str()) {
                        self.pr_busy = None;
                    }
                }
                Outcome::GateRefused(card, text) => {
                    self.toast(text, true);
                    if self.selected_card.as_deref() == Some(card.as_str()) {
                        self.request_gate(card);
                    }
                }
                Outcome::History { key, rows, upto } => {
                    self.hist_loading.remove(&key);
                    self.hist_lru.touch(&key);
                    self.hist_synced.insert(key.clone(), upto);
                    self.histories.insert(key, rows);
                    self.hist_gen += 1;
                    self.evict_histories();
                    // 받는 사이에 온 실시간 이벤트를 바로 잇는다.
                    self.sync_histories();
                }
                Outcome::Diff { card, diff } => {
                    self.card_lru.touch(&card);
                    self.diffs.insert(card, Rc::from(diff));
                    self.evict_cards();
                }
                Outcome::ProjectAdded(slug) => {
                    self.toast(format!("프로젝트 {slug}를 만들었습니다"), false);
                    self.load_orchestrator(&slug);
                    self.project = Some(slug);
                }
                Outcome::CardAdded(path) => {
                    self.toast("카드를 만들었습니다", false);
                    self.nav = Nav::Board;
                    self.open_card(path, cx);
                }
                Outcome::Agents(a, b) => {
                    self.agents = a;
                    self.bots = b;
                }
                Outcome::Intake(v) => self.intake = v,
                Outcome::Connectors(v, presets) => {
                    self.connectors = v;
                    if !presets.is_empty() {
                        self.presets = presets;
                    }
                }
                Outcome::Update { latest, manual } => {
                    if manual {
                        match &latest {
                            Some(t) => self.toast(format!("새 판 {t}이 있습니다"), false),
                            None => self.toast(
                                format!("최신 판입니다({})", jc_core::version::VERSION),
                                false,
                            ),
                        }
                    }
                    self.update_available = latest;
                }
                Outcome::Service(v) => {
                    if let Ok(v) = &v {
                        self.backend_kind = v.current;
                    }
                    self.service = Some(v.map(|b| *b));
                }
                Outcome::ServiceDone(msg, err) => {
                    self.service_busy = false;
                    self.toast(msg, err);
                }
                Outcome::Remote(v) => {
                    // 처음 읽을 때 입력 칸을 지금 값으로 채운다.
                    if let (None, Ok(v)) = (&self.remote, &v) {
                        let (addr, url) = (v.addr.clone(), v.url.clone());
                        self.remote_addr.update(cx, |i, cx| i.set_text(addr, cx));
                        self.remote_url.update(cx, |i, cx| i.set_text(url, cx));
                    }
                    if v.as_ref().is_ok_and(|v| !v.enabled) {
                        self.remote_pair = None;
                    }
                    self.remote = Some(v.map(|b| *b));
                    self.remote_busy = false;
                }
                Outcome::RemoteDone(msg, err) => {
                    self.remote_busy = false;
                    self.toast(msg, err);
                }
                Outcome::RemotePaired(pv) => self.remote_pair = Some(*pv),
            }
        }
        // 다시 붙으면(서비스로 넘긴 뒤 등) 무엇에 붙었는지 다시 읽는다.
        let connected = self.live.connected.load(Ordering::Relaxed);
        if connected && !self.was_connected {
            self.send(Action::LoadService);
        }
        self.was_connected = connected;
        let v = self.live.version.load(Ordering::Relaxed);
        if v != self.seen_version {
            self.seen_version = v;
            dirty = true;
            self.sync_histories();
            self.notify_new_inbox();
            self.notify_finished();
            self.refetch_gate_on_events();
            // 수집함·카드 상태가 바뀌었으면 수집함을 다시 읽는다.
            let snap = self.snap();
            let newest = snap
                .recent
                .iter()
                .filter(|e| {
                    matches!(
                        e.kind.as_str(),
                        kind::INTAKE_RECEIVED
                            | kind::INTAKE_TRIAGED
                            | kind::INTAKE_CLOSED
                            | kind::CARD_STATUS_CHANGED
                    )
                })
                .map(|e| e.seq)
                .max()
                .unwrap_or(0);
            if newest > self.last_intake_seq {
                if self.last_intake_seq > 0 && self.notify_inbox {
                    let fresh = snap
                        .recent
                        .iter()
                        .filter(|e| e.seq > self.last_intake_seq && e.kind == kind::INTAKE_RECEIVED)
                        .count();
                    if fresh > 0 {
                        notify_desktop(
                            "jadecode · 들어온 일",
                            &format!("새로 들어온 일 {fresh}건"),
                        );
                    }
                }
                self.last_intake_seq = newest;
                self.send(Action::LoadIntake);
            }
            let n = vm::inbox(&snap).len();
            if self.inbox_sel >= n && n > 0 {
                self.inbox_sel = n - 1;
            }
        }
        if let Some((_, _, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
                dirty = true;
            }
        }
        if dirty {
            cx.notify();
        }
    }

    /// 지금 화면에 보이는 대화의 이력 키.
    fn visible_history_keys(&self) -> Vec<String> {
        let mut v = vec![];
        if let Some(c) = &self.selected_card {
            v.push(vm::card_topic(c));
        }
        if let Some(p) = &self.project {
            v.push(format!("orch/{p}"));
        }
        v
    }

    /// 불러 둔 이력에 실시간 이벤트를 붙인다. `recent`가 이력 끝과 이어지지 않으면
    /// (전역 상한에서 밀려났거나 다시 붙었으면) 보이는 대화는 다시 불러오고, 안 보이는 것은 버린다.
    fn sync_histories(&mut self) {
        self.hist_gen += 1;
        let snap = self.snap();
        let visible = self.visible_history_keys();
        let keys: Vec<String> = self.histories.keys().cloned().collect();
        for key in keys {
            let synced = self.hist_synced.entry(key.clone()).or_insert(0);
            let Some(hist) = self.histories.get_mut(&key) else {
                continue;
            };
            if vm::sync_history(&key, hist, synced, &snap.recent) {
                continue;
            }
            if visible.contains(&key) {
                if self.hist_loading.insert(key.clone()) {
                    self.send(history_request(&key));
                }
            } else {
                self.histories.remove(&key);
                self.hist_synced.remove(&key);
                self.hist_lru.forget(&key);
            }
        }
    }

    /// 이력은 최근 것 몇 개만 둔다(보이는 것은 남긴다).
    fn evict_histories(&mut self) {
        let visible = self.visible_history_keys();
        let keep: Vec<&str> = visible.iter().map(|s| s.as_str()).collect();
        for k in self.hist_lru.evict(CACHE_KEYS, &keep) {
            self.hist_gen += 1;
            self.histories.remove(&k);
            self.hist_synced.remove(&k);
        }
    }

    fn evict_cards(&mut self) {
        let keep: Vec<&str> = self.selected_card.iter().map(|s| s.as_str()).collect();
        for k in self.card_lru.evict(CACHE_KEYS, &keep) {
            self.details.remove(&k);
            self.diffs.remove(&k);
        }
    }

    /// 확인 요청에 새로 들어온 것을 데스크톱 알림으로 알린다.
    fn notify_new_inbox(&mut self) {
        let snap = self.snap();
        let items = vm::inbox(&snap);
        let Some(seen) = self.notified.as_mut() else {
            self.notified = Some(items.iter().map(|i| i.event().seq).collect());
            return;
        };
        for it in &items {
            let e = it.event();
            if !seen.insert(e.seq) || !self.notify_inbox {
                continue;
            }
            let card = vm::card_of_topic(&e.topic)
                .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
                .unwrap_or_else(|| e.topic.clone());
            let (title, body) = match it {
                InboxItem::Permission(_) => ("승인이 필요합니다", format::permission_line(e)),
                InboxItem::Question(_) => ("봇이 답을 기다립니다", vm::thread_item(e).text),
                InboxItem::Gate(_) => ("단계 승인을 기다립니다", vm::gate_wait_line(e)),
            };
            notify_desktop(&format!("jadecode · {title}"), &format!("{card}: {body}"));
        }
    }

    /// 카드가 끝나면 알린다(설정에서 켰을 때).
    fn notify_finished(&mut self) {
        let snap = self.snap();
        let mut top = self.last_done_seq;
        for e in snap.recent.iter().filter(|e| {
            e.seq > self.last_done_seq
                && e.body_as::<CardStatusChanged>()
                    .is_some_and(|b| b.to == CardStatus::Done.as_str())
        }) {
            top = top.max(e.seq);
            if self.notify_done {
                let title = vm::card_of_topic(&e.topic)
                    .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
                    .unwrap_or_default();
                notify_desktop("jadecode · 카드가 끝났습니다", &title);
            }
        }
        self.last_done_seq = top;
    }

    fn current_or_first_project(&self) -> Option<String> {
        self.project
            .clone()
            .or_else(|| self.snap().projects.first().map(|p| p.slug.clone()))
    }

    fn add_memo(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(project) = self.current_or_first_project() else {
            self.toast("먼저 프로젝트를 만드세요", true);
            cx.notify();
            return;
        };
        self.send(Action::AddMemo { project, text });
        cx.notify();
    }

    fn send_reply(&mut self, text: String, cx: &mut Context<Self>) {
        let Side::Intake(id) = self.side.clone() else {
            return;
        };
        self.send(Action::Reply { id, text });
        self.reply_input.update(cx, |i, cx| i.clear(cx));
        self.close_side();
        cx.notify();
    }

    fn save_slack(&mut self, cx: &mut Context<Self>) {
        let token = self.conn_token.read(cx).text();
        let team = self.conn_team.read(cx).text();
        let channel = self.conn_channel.read(cx).text();
        let Some(project) = self
            .conn_project
            .clone()
            .or_else(|| self.current_or_first_project())
        else {
            self.toast("먼저 프로젝트를 만드세요", true);
            cx.notify();
            return;
        };
        if token.trim().is_empty() || channel.trim().is_empty() {
            self.toast("봇 토큰과 채널 ID를 넣으세요", true);
            cx.notify();
            return;
        }
        // 칸 이름은 서버 프리셋에서 온다. 입력 칸(토큰·팀·채널)은 프리셋 칸 차례와 같다.
        let Some(preset) = self.presets.iter().find(|p| p.preset == SLACK_PRESET) else {
            self.toast(
                "커넥터 설정을 아직 읽지 못했습니다. 잠시 뒤 다시 저장하세요",
                true,
            );
            self.send(Action::LoadConnectors);
            cx.notify();
            return;
        };
        let fields = preset.fill(&[&token, &team, &channel]);
        let name = format!("slack-{}", channel.trim().to_lowercase());
        self.send(Action::SaveConnector {
            name,
            project,
            preset: SLACK_PRESET.into(),
            fields,
        });
        self.send(Action::LoadConnectors);
        self.conn_token.update(cx, |i, cx| i.clear(cx));
        self.toast(
            "연결을 저장하고 처음 동기화하는 중입니다(npx가 처음 받는 데 시간이 걸릴 수 있습니다)",
            false,
        );
        cx.notify();
    }

    fn open_card(&mut self, path: String, cx: &mut Context<Self>) {
        let topic = vm::card_topic(&path);
        self.send(Action::LoadCard(path.clone()));
        if self.gate.as_ref().is_some_and(|g| g.path != path) {
            self.gate = None;
        }
        // 지금까지의 이벤트는 이번에 읽는 목록에 들어 있다.
        self.gate_seen = self.snap().head_seq;
        self.request_gate(path.clone());
        self.send(history_request(&topic));
        if self.card_tab == CardTab::Changes {
            self.send(Action::LoadDiff(path.clone()));
        }
        if self.side != Side::Card || self.selected_card.as_deref() != Some(&path) {
            self.side_epoch += 1;
        }
        self.selected_card = Some(path);
        self.side = Side::Card;
        self.nav = Nav::Board;
        self.modal = None;
        self.last_thread_len = 0;
        self.thread_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// 들어온 일 하나를 오른쪽 칸에 연다.
    fn open_intake(&mut self, id: String) {
        if self.side != Side::Intake(id.clone()) {
            self.side_epoch += 1;
        }
        self.nav = Nav::Board;
        self.selected_card = None;
        self.side = Side::Intake(id);
    }

    fn close_side(&mut self) {
        self.selected_card = None;
        self.side = Side::None;
    }

    /// 종료 조건 목록을 읽는다. 읽는 중이면 끝난 뒤 한 번 더 읽는다(몰려온 이벤트를 하나로 묶는다).
    fn request_gate(&mut self, card: String) {
        if self.gate_loading.is_some() {
            self.gate_again = true;
            return;
        }
        self.gate_loading = Some(card.clone());
        self.send(Action::LoadGate(card));
    }

    /// 읽기가 끝났다. 그사이 다시 읽을 일이 생겼으면 고른 카드를 읽는다.
    fn gate_follow_up(&mut self) {
        if std::mem::take(&mut self.gate_again) {
            if let Some(c) = self.selected_card.clone() {
                self.request_gate(c);
            }
        }
    }

    /// 고른 카드의 조건을 바꿀 수 있는 이벤트가 새로 왔으면 다시 읽는다(다른 카드 이벤트는 보지 않는다).
    fn refetch_gate_on_events(&mut self) {
        let snap = self.snap();
        let seen = self.gate_seen;
        self.gate_seen = seen.max(snap.head_seq);
        let Some(card) = self.selected_card.clone() else {
            return;
        };
        let hit = snap
            .recent
            .iter()
            .rev()
            .take_while(|e| e.seq > seen)
            .any(|e| vm::gate_refetch(e, &card));
        if hit {
            self.request_gate(card);
        }
    }

    /// 보드가 보는 프로젝트를 바꾼다(None이면 모든 프로젝트).
    fn set_project(&mut self, p: Option<String>, cx: &mut Context<Self>) {
        if let Some(p) = &p {
            prefs::set_str("last_project", p);
            self.load_orchestrator(p);
        }
        self.project = p;
        self.last_orch_len = 0;
        cx.notify();
    }

    /// 지금 데이터 판의 캐시(판이 바뀌었으면 비운다).
    fn cache(&self) -> std::cell::RefMut<'_, ViewCache> {
        let key = (self.live.version.load(Ordering::Relaxed), self.hist_gen);
        let mut c = self.view.borrow_mut();
        if c.key != key {
            *c = ViewCache {
                key,
                ..Default::default()
            };
        }
        c
    }

    /// 카드별 급한 정도.
    fn attention_map(&self) -> Rc<HashMap<String, Attention>> {
        let hit = self.cache().attention.clone();
        if let Some(a) = hit {
            return a;
        }
        let a = Rc::new(vm::attention_map(&self.snap()));
        self.cache().attention = Some(a.clone());
        a
    }

    /// 받은편지함(권한 먼저, 그다음 질문).
    fn inbox(&self) -> Rc<Vec<InboxItem>> {
        let hit = self.cache().inbox.clone();
        if let Some(v) = hit {
            return v;
        }
        let v = Rc::new(vm::inbox(&self.snap()));
        self.cache().inbox = Some(v.clone());
        v
    }

    /// 답을 기다리는 질문의 seq.
    fn open_question_seqs(&self) -> Rc<std::collections::HashSet<u64>> {
        let hit = self.cache().open_q.clone();
        if let Some(v) = hit {
            return v;
        }
        let v: Rc<std::collections::HashSet<u64>> = Rc::new(
            vm::open_questions(&self.snap())
                .iter()
                .map(|e| e.seq)
                .collect(),
        );
        self.cache().open_q = Some(v.clone());
        v
    }

    /// 이력 키의 대화(이력 + 실시간), 판마다 한 번만 만든다.
    fn thread_of(&self, key: &str) -> Rc<Vec<EventRow>> {
        let hit = self.cache().threads.get(key).cloned();
        if let Some(v) = hit {
            return v;
        }
        let hist = self.histories.get(key).map(|v| v.as_slice()).unwrap_or(&[]);
        let recent = &self.snap().recent;
        let v = Rc::new(match key.strip_prefix("orch/") {
            Some(p) => vm::thread_topics(hist, recent, &vm::orchestrator_topics(p)),
            None => vm::thread(hist, recent, key, false),
        });
        self.cache().threads.insert(key.to_string(), v.clone());
        v
    }

    /// 이력 키의 채팅 칸(봇 이름·묶음·마크다운), 판마다 한 번만 만든다.
    fn chat_of(&self, key: &str) -> Rc<ChatCache> {
        let hit = self.cache().chats.get(key).cloned();
        if let Some(v) = hit {
            return v;
        }
        let v = Rc::new(ChatCache::new(self.thread_of(key), &self.snap().instances));
        self.cache().chats.insert(key.to_string(), v.clone());
        v
    }

    /// 카드 대화 이벤트(이력 + 실시간).
    fn card_events(&self, card: &str) -> Rc<Vec<EventRow>> {
        self.thread_of(&vm::card_topic(card))
    }

    /// 오케스트레이터 대화 이벤트.
    fn orch_events(&self, project: &str) -> Rc<Vec<EventRow>> {
        self.thread_of(&format!("orch/{project}"))
    }

    /// 카드 대화에서 말을 받을 봇과, 떠 있으면 그 인스턴스.
    /// 고른 봇 → 첫 참여 봇 → 워커 순서로 정한다.
    fn talk_target(&self, card: &str) -> (String, Option<String>) {
        let snap = self.snap();
        let members = vm::card_members(&self.card_events(card), &snap.instances, card);
        let bot = self
            .talk_to
            .clone()
            .filter(|t| members.iter().any(|(b, _)| b == t))
            .or_else(|| members.first().map(|(b, _)| b.clone()))
            .unwrap_or_else(|| "worker".to_string());
        let inst = members
            .iter()
            .find(|(b, _)| b == &bot)
            .and_then(|(_, i)| i.as_ref().map(|i| i.id.clone()));
        (bot, inst)
    }

    /// 카드의 봇에게 말한다. 쉬고 있으면 깨워서 그 말을 첫 지시로 보낸다.
    fn say_to_card(&mut self, card: &str, bot: Option<String>, text: String) {
        let snap = self.snap();
        let Some(c) = snap.card_by_path(card) else {
            return;
        };
        let (target, inst) = match bot {
            Some(b) => {
                let inst = snap
                    .instances_of(card)
                    .into_iter()
                    .find(|i| i.bot == b)
                    .map(|i| i.id.clone());
                (b, inst)
            }
            None => self.talk_target(card),
        };
        match inst {
            Some(inst) => self.send(Action::SendInstance {
                instance: inst,
                text,
            }),
            None => {
                let name = vm::bot_look(&target).name;
                self.send(Action::StartWorker {
                    project: c.project.clone(),
                    card: card.to_string(),
                    bot: target,
                    agent: self.agent_choice.clone(),
                    then_send: Some(text),
                });
                self.toast(format!("{name}를 깨워 말을 전합니다"), false);
            }
        }
    }

    fn send_from_composer(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(card) = self.selected_card.clone() else {
            return;
        };
        self.say_to_card(&card, None, text);
        self.thread_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn send_to_orchestrator(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(project) = self.current_or_first_project() else {
            self.toast("먼저 프로젝트를 만드세요", true);
            cx.notify();
            return;
        };
        if self.project.is_none() {
            self.set_project(Some(project.clone()), cx);
        }
        self.send(Action::SendOrchestrator { project, text });
        self.orch_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// 확인 요청(질문)에 답한다: 물은 봇에게 돌려준다.
    fn answer(&mut self, e: &EventRow, text: String, cx: &mut Context<Self>) {
        let snap = self.snap();
        match vm::answer_target(e, &snap.instances) {
            Some(vm::AnswerTo::Card {
                card,
                instance: Some(inst),
            }) => {
                let _ = card;
                self.send(Action::SendInstance {
                    instance: inst,
                    text,
                });
            }
            Some(vm::AnswerTo::Card {
                card,
                instance: None,
            }) => {
                let bot = vm::bot_of(e, &vm::bot_map(&snap.recent, &snap.instances));
                let bot = if bot.is_empty() || bot == "orchestrator" {
                    None
                } else {
                    Some(bot)
                };
                self.say_to_card(&card, bot, text);
            }
            Some(vm::AnswerTo::Orchestrator { project }) => {
                self.send(Action::SendOrchestrator { project, text })
            }
            None => self.toast("답을 보낼 곳을 찾지 못했습니다", true),
        }
        self.toast("답을 보냈습니다", false);
        cx.notify();
    }

    /// 확인 요청 목록(오래 기다린 순).
    fn inbox_items(&self) -> Vec<InboxItem> {
        let mut v = (*self.inbox()).clone();
        v.sort_by_key(|i| i.event().seq);
        v
    }

    fn answer_selected(&mut self, text: String, cx: &mut Context<Self>) {
        let items = self.inbox_items();
        let Some(it) = items.get(self.inbox_sel).cloned() else {
            return;
        };
        match it {
            InboxItem::Permission(e) => {
                // 권한 요청에 쓴 말은 거절 사유로 보낸다.
                self.send(Action::ResolvePermission {
                    seq: e.seq,
                    allow: false,
                });
                if let Some(card) = vm::card_of_topic(&e.topic) {
                    self.say_to_card(&card, None, text);
                }
            }
            InboxItem::Question(e) => self.answer(&e, text, cx),
            // 승인하지 않고 카드의 봇에게 말한다.
            InboxItem::Gate(e) => {
                if let Some(card) = vm::card_of_topic(&e.topic) {
                    self.say_to_card(&card, None, text);
                }
            }
        }
        self.answer_input.update(cx, |i, cx| i.clear(cx));
        cx.notify();
    }

    /// 카드의 지금 단계를 승인한다(사람 승인 조건). 답이 오기 전에는 다시 보내지 않는다.
    fn approve_card(&mut self, card: String, note: Option<String>, cx: &mut Context<Self>) {
        if self.approving.as_deref() == Some(card.as_str()) {
            return;
        }
        self.approving = Some(card.clone());
        self.send(Action::Approve { card, note });
        cx.notify();
    }

    /// PR 단추 첫 누름: 카드 제목을 채운 확인 칸을 연다.
    fn ask_pr(&mut self, card: String, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pr_busy.is_some() {
            return;
        }
        let t = vm::pr_title_default(title);
        self.pr_title.update(cx, |i, cx| i.set_text(t, cx));
        self.pr_confirm = Some(card);
        window.focus(&self.pr_title.focus_handle(cx));
        cx.notify();
    }

    /// 두 번째 누름(또는 Enter): PR을 연다. 답이 오기 전에는 다시 보내지 않는다.
    fn open_pr(&mut self, card: String, title: String, cx: &mut Context<Self>) {
        if self.pr_busy.is_some() {
            return;
        }
        self.pr_confirm = None;
        self.pr_busy = Some(card.clone());
        self.send(Action::OpenPr { card, title });
        cx.notify();
    }

    /// 고른 확인 요청이 단계 승인이면 승인한다. 아래 입력칸에 쓴 말은 승인 메모로 남긴다.
    fn approve_selected(&mut self, cx: &mut Context<Self>) {
        let items = self.inbox_items();
        if let Some(InboxItem::Gate(e)) = items.get(self.inbox_sel) {
            if let Some(card) = vm::card_of_topic(&e.topic) {
                if self.approving.as_deref() == Some(card.as_str()) {
                    return;
                }
                let note = self.answer_input.read(cx).text();
                let note = (!note.trim().is_empty()).then_some(note);
                if note.is_some() {
                    self.answer_input.update(cx, |i, cx| i.clear(cx));
                }
                self.approve_card(card, note, cx);
            }
        }
    }

    fn resolve_selected(&mut self, allow: bool, cx: &mut Context<Self>) {
        let items = self.inbox_items();
        if let Some(InboxItem::Permission(e)) = items.get(self.inbox_sel) {
            self.send(Action::ResolvePermission { seq: e.seq, allow });
            self.toast(
                if allow {
                    "승인했습니다"
                } else {
                    "거절했습니다"
                },
                false,
            );
            cx.notify();
        }
    }

    fn open_modal(&mut self, m: Modal, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(m, Modal::NewCard | Modal::QuickAsk) && self.snap().projects.is_empty() {
            self.modal = Some(Modal::NewProject);
        } else {
            self.modal = Some(m);
        }
        self.modal_epoch += 1;
        let target = match self.modal {
            Some(Modal::NewProject) => self.project_name.focus_handle(cx),
            Some(Modal::QuickAsk) => self.quick_input.focus_handle(cx),
            Some(Modal::Palette) => {
                self.palette_sel = 0;
                self.palette_input.update(cx, |i, cx| i.clear(cx));
                self.palette_input.focus_handle(cx)
            }
            _ => self.card_title.focus_handle(cx),
        };
        window.focus(&target);
        cx.notify();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        match self.nav {
            Nav::Inbox => window.focus(&self.inbox_focus),
            _ => window.focus(&self.focus),
        }
        cx.notify();
    }

    /// 레포 폴더 칸 + "폴더 고르기" 버튼.
    fn repo_row(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(self.project_repo.clone())
            .child(
                parts::btn(id, "폴더 고르기…", Btn::Secondary).on_click(
                    cx.listener(|this, _: &ClickEvent, _w, cx| this.pick_repo_folder(cx)),
                ),
            )
    }

    /// 운영체제 폴더 선택 창으로 레포 폴더를 고른다. 이름 칸이 비어 있으면 폴더 이름을 넣는다.
    fn pick_repo_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("이 레포 사용".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let shown = tilde(&p.display().to_string());
                this.project_repo.update(cx, |i, cx| i.set_text(shown, cx));
                if this.project_name.read(cx).text().trim().is_empty() {
                    let leaf = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    this.project_name.update(cx, |i, cx| i.set_text(leaf, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.project_name.read(cx).text();
        let repo = self.project_repo.read(cx).text();
        if name.trim().is_empty() {
            window.focus(&self.project_name.focus_handle(cx));
            return;
        }
        if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
            self.toast(
                "프로젝트 이름에는 영문이나 숫자가 하나 이상 있어야 합니다",
                true,
            );
            cx.notify();
            return;
        }
        self.send(Action::AddProject {
            name: name.trim().to_string(),
            repo: repo.trim().to_string(),
        });
        self.project_name.update(cx, |i, cx| i.clear(cx));
        self.project_repo.update(cx, |i, cx| i.clear(cx));
        self.close_modal(window, cx);
    }

    fn submit_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.card_title.read(cx).text();
        let body = self.card_body.read(cx).text();
        if title.trim().is_empty() {
            window.focus(&self.card_title.focus_handle(cx));
            return;
        }
        let Some(project) = self.current_or_first_project() else {
            self.open_modal(Modal::NewProject, window, cx);
            return;
        };
        self.send(Action::AddCard {
            project,
            title: title.trim().to_string(),
            body: body.trim().to_string(),
            start: self.new_card_start,
            agent: self.agent_choice.clone(),
        });
        self.card_title.update(cx, |i, cx| i.clear(cx));
        self.card_body.update(cx, |i, cx| i.clear(cx));
        self.close_modal(window, cx);
    }
}

// ---------- 사이드바 ----------

impl Workspace {
    /// 사이드바 한 줄. 켜져 있으면 왼쪽에 강조색 막대를 둔다.
    fn nav_row(&self, id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
        div()
            .id(id.into())
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(9.))
            .text_size(px(FS_UI))
            .cursor_pointer()
            .when(on, |d| {
                d.bg(rgb(RAISED)).text_color(rgb(TEXT)).child(
                    div()
                        .absolute()
                        .left(px(-12.))
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded_r(px(3.))
                        .bg(rgb(ACCENT)),
                )
            })
            .when(!on, |d| {
                d.text_color(rgb(MUTED))
                    .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            })
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.snap();
        let att = self.attention_map();
        let needs_of = |p: Option<&str>| {
            snap.cards
                .iter()
                .filter(|c| p.is_none_or(|p| c.project == p))
                .filter(|c| att.get(&c.path) == Some(&Attention::NeedsYou))
                .count()
        };
        let connected = self.live.connected.load(Ordering::Relaxed);
        let waiting = self.inbox().len();
        let orch_busy = snap.instances.iter().any(|i| {
            i.is_orchestrator()
                && i.is_active()
                && self.project.as_deref().is_none_or(|p| i.project == p)
        });

        let mut col = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(232.))
            .h_full()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(LINE))
            .px(px(12.))
            .pb(px(10.))
            .gap(px(3.))
            // 신호등 단추 자리(제목 막대를 투명하게 했다).
            .child(div().flex_none().h(px(34.)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .pt(px(2.))
                    .pb(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .rounded(px(7.))
                            .bg(rgb(ACCENT))
                            .text_color(rgb(BG))
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("j"),
                    )
                    .child(
                        parts::txt(15., TEXT)
                            .font_weight(parts::W_BOLD)
                            .child("jadecode"),
                    ),
            )
            .child(
                parts::btn("new-card-top", "+ 새 일 맡기기", Btn::Primary)
                    .w_full()
                    .rounded(px(10.))
                    .mb(px(8.))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_modal(Modal::QuickAsk, window, cx)
                    })),
            )
            .child(
                div()
                    .id("search")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .px(px(10.))
                    .mb(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(LINE))
                    .text_size(px(FS_SM))
                    .text_color(rgb(FAINT))
                    .cursor_pointer()
                    .hover(|s| s.border_color(rgb(LINE2)).text_color(rgb(MUTED)))
                    .child(div().flex_1().child("찾기 또는 명령"))
                    .child(parts::kbd("⌘K"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_modal(Modal::Palette, window, cx)
                    })),
            );

        // 화면 셋
        col = col
            .child(
                self.nav_row("nav-orch", self.nav == Nav::Orchestrator)
                    .child(div().flex_1().child("오케스트레이터"))
                    .children(orch_busy.then(|| {
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(FS_XS))
                            .text_color(rgb(ACCENT_SOFT))
                            .child(parts::breathing_dot("orch-busy", ACCENT, 6.))
                            .child("일하는 중")
                    }))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go(Nav::Orchestrator, window, cx)
                    })),
            )
            .child(
                self.nav_row("nav-inbox", self.nav == Nav::Inbox)
                    .child(div().flex_1().child("확인 요청"))
                    .children((waiting > 0).then(|| parts::count(waiting, true)))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go(Nav::Inbox, window, cx)
                    })),
            )
            .child(
                self.nav_row("nav-board", self.nav == Nav::Board)
                    .child(div().flex_1().child("보드"))
                    .child(parts::count(snap.cards.len(), false))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go(Nav::Board, window, cx)
                    })),
            );

        // 프로젝트
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(parts::section("프로젝트"))
                .child(div().flex_1())
                .child(
                    div()
                        .id("new-project")
                        .mt(px(10.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(px(15.))
                        .text_color(rgb(FAINT))
                        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                        .cursor_pointer()
                        .child("+")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_modal(Modal::NewProject, window, cx)
                        })),
                ),
        );
        let mut plist = div()
            .id("projects")
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .flex_1()
            .min_h(px(0.));
        let on_board = matches!(self.nav, Nav::Board);
        if snap.projects.len() > 1 {
            let n = needs_of(None);
            plist = plist.child(
                self.nav_row("proj-all", on_board && self.project.is_none())
                    .child(div().size(px(8.)).rounded(px(3.)).bg(rgb(FAINT)))
                    .child(div().flex_1().truncate().child("모든 프로젝트"))
                    .child(if n > 0 {
                        parts::count(n, true)
                    } else {
                        parts::count(snap.cards.len(), false)
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.set_project(None, cx);
                        this.go(Nav::Board, window, cx);
                    })),
            );
        }
        for (i, p) in snap.projects.iter().enumerate() {
            let slug = p.slug.clone();
            let active = self.project.as_deref() == Some(&p.slug)
                && matches!(self.nav, Nav::Board | Nav::Orchestrator);
            let total = snap.cards.iter().filter(|c| c.project == p.slug).count();
            let needs = needs_of(Some(&p.slug));
            plist = plist.child(
                self.nav_row(("proj", i), active)
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded(px(3.))
                            .bg(rgb(project_color(&p.slug))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .child(project_label(&snap, &p.slug)),
                    )
                    .child(if needs > 0 {
                        parts::count(needs, true)
                    } else {
                        parts::count(total, false)
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_project(Some(slug.clone()), cx);
                        if this.nav != Nav::Orchestrator {
                            this.go(Nav::Board, window, cx);
                        }
                    })),
            );
        }
        if snap.projects.is_empty() {
            plist = plist.child(
                parts::txt(FS_XS, FAINT)
                    .px(px(10.))
                    .py(px(4.))
                    .child("아직 프로젝트가 없습니다"),
            );
        }
        col = col.child(plist);

        // 새 판 알림
        if let Some(tag) = self.update_available.clone() {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .mb(px(8.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(rgba(alpha(ACCENT, 0.1)))
                    .border_1()
                    .border_color(rgba(alpha(ACCENT, 0.4)))
                    .child(
                        parts::txt(FS_SM, TEXT)
                            .font_weight(parts::W_MEDIUM)
                            .child(format!("새 판 {tag}")),
                    )
                    .child(
                        parts::btn_sm(
                            "do-update",
                            if self.updating {
                                "설치하는 중…"
                            } else {
                                "업데이트 설치"
                            },
                            Btn::Primary,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _w, cx| {
                                if !this.updating {
                                    this.updating = true;
                                    this.send(Action::RunUpdate);
                                }
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        // 아래: 설정과 연결 상태
        col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .pt(px(10.))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(
                    self.nav_row("nav-settings", self.nav == Nav::Settings)
                        .child(div().flex_1().child("설정"))
                        .child(parts::kbd("⌘,"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.go(Nav::Settings, window, cx)
                        })),
                )
                .child(
                    div()
                        .id("conn")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(9.))
                        .text_size(px(12.))
                        .text_color(rgb(FAINT))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(if connected {
                            div()
                                .flex_none()
                                .size(px(7.))
                                .rounded_full()
                                .bg(rgb(GREEN))
                                .shadow(parts::ring(GREEN, 0.2, 3.))
                                .into_any_element()
                        } else {
                            parts::breathing_dot("reconnect", RED, 7.).into_any_element()
                        })
                        .child(div().flex_1().truncate().child(if connected {
                            format!("연결됨 · {}", self.backend_kind.short())
                        } else {
                            "다시 연결하는 중…".to_string()
                        }))
                        .tooltip({
                            let label = self.backend_label.clone();
                            move |_w, cx| cx.new(|_| Tip(label.clone())).into()
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _w, _cx| {
                            this.send(Action::OpenFolder {
                                card: None,
                                terminal: false,
                            })
                        })),
                ),
        )
    }
}

/// 작은 풀이 말풍선.
struct Tip(String);

impl Render for Tip {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgb(0x22252c))
            .border_1()
            .border_color(rgb(LINE2))
            .shadow(parts::float_shadow())
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

// ---------- 화면 확인용 순회 ----------

impl Workspace {
    /// `JADECODE_SHOTS=<폴더>`: 화면을 하나씩 띄우고 `screencapture`로 찍은 뒤 끝낸다.
    /// GPU가 있는 macOS CI에서 실제 픽셀을 확인하려고 쓴다.
    fn start_shot_tour(
        &mut self,
        dir: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = std::fs::create_dir_all(&dir);
        cx.spawn_in(window, async move |this, cx| {
            let exec = cx.background_executor().clone();
            let wait = |ms: u64| exec.timer(Duration::from_millis(ms));
            wait(2500).await;
            // 이름은 그대로 둔다(문서·잘라 내기 표가 이름으로 찾는다). 새 화면은 번호를 이어 붙이고,
            // 창을 줄이는 15번은 늘 마지막에 찍는다.
            const STEPS: [&str; 22] = [
                "01-orchestrator",
                "02-quick-ask",
                "03-inbox",
                "04-board",
                "05-card-thread",
                "06-card-changes",
                "07-card-goal",
                "08-intake-item",
                "09-palette",
                "10-settings-general",
                "11-settings-connectors",
                "12-settings-agents",
                "13-new-card",
                "14-new-project",
                "16-card-gate",
                "17-inbox-gate",
                "18-card-review",
                "19-card-pr",
                "20-pr-confirm",
                "21-card-worktree",
                "22-settings-remote",
                "15-narrow",
            ];
            // 수집함에 데모 항목을 넣는다(사용자 설정에 기대지 않고 webapp을 고른다).
            let _ = this.update(cx, |this, cx| {
                let demo = this
                    .snap()
                    .projects
                    .iter()
                    .find(|p| p.slug == "webapp")
                    .map(|p| p.slug.clone());
                if let Some(project) = demo.or_else(|| this.current_or_first_project()) {
                    for t in [
                        "로그인 페이지가 사파리에서 깨져요 - 고객 문의: iOS 17 사파리에서 로그인 버튼이 눌리지 않는다고 합니다.",
                        "다음 주 배포 전에 의존성 업데이트 - 보안 공지가 두 건 올라왔습니다.",
                        "결제 영수증 메일 문구 수정",
                    ] {
                        this.send(Action::AddMemo {
                            project: project.clone(),
                            text: t.into(),
                        });
                    }
                }
                this.send(Action::LoadIntake);
                cx.notify();
            });
            wait(1500).await;
            for (i, name) in STEPS.iter().enumerate() {
                let ok = this
                    .update_in(cx, |this, window, cx| {
                        this.modal = None;
                        let snap = this.snap();
                        let first = snap
                            .cards
                            .iter()
                            .find(|c| c.path.contains("safari"))
                            .or(snap.cards.first())
                            .map(|c| c.path.clone());
                        let first_intake = this
                            .intake
                            .iter()
                            .find(|i| i.state == "new")
                            .map(|i| i.id.clone());
                        match i {
                            0 => {
                                this.close_side();
                                // 데모에서 오케스트레이터와 대화가 있는 프로젝트를 보여 준다.
                                if this.snap().projects.iter().any(|p| p.slug == "webapp") {
                                    this.set_project(Some("webapp".into()), cx);
                                }
                                this.go(Nav::Orchestrator, window, cx);
                            }
                            1 => {
                                this.open_modal(Modal::QuickAsk, window, cx);
                                this.quick_input.update(cx, |c, cx| {
                                    c.set_text(
                                        "결제 페이지에서 쿠폰이 두 번 적용되는 버그, 카드 만들어서 워커 붙여줘",
                                        cx,
                                    )
                                });
                            }
                            2 => {
                                this.quick_input.update(cx, |c, cx| c.clear(cx));
                                this.go(Nav::Inbox, window, cx);
                            }
                            3 => this.go(Nav::Board, window, cx),
                            4 => {
                                if let Some(p) = first.clone() {
                                    this.card_tab = CardTab::Thread;
                                    this.open_card(p.clone(), cx);
                                    // 다음 장면(변경사항)에서 바로 파일로 굴릴 수 있게 미리 읽는다.
                                    this.send(Action::LoadDiff(p));
                                }
                            }
                            5 => {
                                this.card_tab = CardTab::Changes;
                                if let Some(p) = first {
                                    this.shot_review(&p);
                                    this.send(Action::LoadDiff(p));
                                }
                            }
                            6 => this.card_tab = CardTab::Goal,
                            7 => {
                                this.card_tab = CardTab::Thread;
                                if let Some(id) = first_intake {
                                    this.open_intake(id);
                                }
                            }
                            8 => {
                                this.close_side();
                                this.open_modal(Modal::Palette, window, cx);
                            }
                            9 => {
                                this.settings_tab = SettingsTab::General;
                                this.go(Nav::Settings, window, cx);
                            }
                            10 => this.settings_tab = SettingsTab::Connectors,
                            11 => this.settings_tab = SettingsTab::Agents,
                            12 => {
                                this.go(Nav::Board, window, cx);
                                this.open_modal(Modal::NewCard, window, cx);
                            }
                            13 => this.open_modal(Modal::NewProject, window, cx),
                            14 => {
                                // 단계 종료 조건이 걸린 카드(데모의 검증 단계 카드).
                                let gated = snap
                                    .cards
                                    .iter()
                                    .find(|c| c.title.contains("재설정"))
                                    .map(|c| c.path.clone());
                                this.go(Nav::Board, window, cx);
                                if let Some(p) = gated {
                                    this.card_tab = CardTab::Thread;
                                    this.open_card(p, cx);
                                }
                            }
                            15 => {
                                // 확인 요청의 단계 승인 항목을 골라 보이게 굴린다.
                                this.close_side();
                                this.go(Nav::Inbox, window, cx);
                                if let Some(n) = this
                                    .inbox_items()
                                    .iter()
                                    .position(|it| matches!(it, InboxItem::Gate(_)))
                                {
                                    this.inbox_sel = n;
                                    this.inbox_scroll.scroll_to_item(n);
                                }
                            }
                            16 => {
                                // 변경사항: 맨 위 파일들과 줄 코멘트를 쓰는 칸.
                                this.go(Nav::Board, window, cx);
                                if let Some(p) = first {
                                    this.card_tab = CardTab::Changes;
                                    this.open_card(p.clone(), cx);
                                    this.shot_compose(&p, window, cx);
                                }
                            }
                            17 => {
                                // 앞 장면에서 쓰던 줄 코멘트는 접는다.
                                this.cancel_comment(cx);
                                // 열린 PR이 있는 카드(데모의 의존성 카드, #42 체크 통과).
                                let with_pr = snap
                                    .cards
                                    .iter()
                                    .find(|c| c.pr.is_some())
                                    .map(|c| c.path.clone());
                                this.go(Nav::Board, window, cx);
                                if let Some(p) = with_pr {
                                    this.card_tab = CardTab::Thread;
                                    this.open_card(p, cx);
                                }
                            }
                            18 => {
                                // PR 단추를 한 번 누른 상태: 카드 제목을 채운 확인 줄.
                                if let Some(c) = first.as_ref().and_then(|p| snap.card_by_path(p)) {
                                    let (p, t) = (c.path.clone(), c.title.clone());
                                    this.card_tab = CardTab::Thread;
                                    this.open_card(p.clone(), cx);
                                    this.ask_pr(p, &t, window, cx);
                                }
                            }
                            19 => {
                                // 끝났지만 워크트리를 남긴 카드(PR은 열었고 커밋하지 않은 잠금 파일 변경이 남았다).
                                // 앞 장면과 같은 카드라 변경사항 탭으로 남긴 까닭(그 변경)을 함께 보인다.
                                let kept = snap
                                    .cards
                                    .iter()
                                    .find(|c| c.title.contains("의존성"))
                                    .map(|c| c.path.clone());
                                this.go(Nav::Board, window, cx);
                                if let Some(p) = kept {
                                    this.card_tab = CardTab::Changes;
                                    this.open_card(p.clone(), cx);
                                    this.send(Action::LoadDiff(p));
                                }
                            }
                            20 => {
                                // 원격 접속: 데모 값으로 그린다(설정 파일은 건드리지 않는다).
                                this.nav = Nav::Settings;
                                this.settings_tab = SettingsTab::Remote;
                                let (v, pv) = crate::remote::demo();
                                this.remote = Some(Ok(v));
                                this.remote_pair = Some(pv);
                            }
                            _ => {
                                this.pr_confirm = None;
                                this.go(Nav::Orchestrator, window, cx);
                                window.resize(size(px(860.), px(640.)));
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
                wait(1800).await;
                let path = dir.join(format!("{name}.png"));
                // 창 영역만 찍는다. 화면 좌표(포인트)와 배율.
                let geom = this
                    .update_in(cx, |_, window, _| {
                        let b = window.bounds();
                        (
                            f32::from(b.origin.x),
                            f32::from(b.origin.y),
                            f32::from(b.size.width),
                            f32::from(b.size.height),
                            window.scale_factor(),
                        )
                    })
                    .ok();
                if cfg!(target_os = "macos") {
                    let mut cmd = std::process::Command::new("screencapture");
                    cmd.args(["-x", "-o"]);
                    if let Some((x, y, w, h, _)) = geom {
                        cmd.arg(format!(
                            "-R{},{},{},{}",
                            x as i32, y as i32, w as i32, h as i32
                        ));
                    }
                    let _ = cmd.arg(&path).status();
                } else {
                    // 리눅스(Xvfb, tools/screenshots.sh): 화면 전체에서 창 영역만 잘라 낸다
                    // (ImageMagick). X11 좌표는 픽셀이라 배율을 곱한다.
                    let mut cmd = std::process::Command::new("import");
                    cmd.args(["-window", "root"]);
                    if let Some((x, y, w, h, s)) = geom {
                        cmd.arg("-crop").arg(format!(
                            "{}x{}+{}+{}",
                            (w * s).round() as i32,
                            (h * s).round() as i32,
                            (x * s).round() as i32,
                            (y * s).round() as i32
                        ));
                        cmd.arg("+repage");
                    }
                    let _ = cmd.arg(&path).status();
                }
                eprintln!("shot {}", path.display());
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 창 제목에 확인이 필요한 일 수를 보인다.
        let n = self.inbox().len();
        let title = if n > 0 {
            format!("jadecode ({n})")
        } else {
            "jadecode".to_string()
        };
        if title != self.last_title {
            window.set_window_title(&title);
            self.last_title = title;
        }
        self.win_w = f32::from(window.viewport_size().width);
        self.apply_diff_scroll(window);
        // 대화가 길어지면 맨 아래로.
        if let Some(card) = &self.selected_card {
            let len = self.card_events(card).len();
            if len != self.last_thread_len {
                self.last_thread_len = len;
                self.thread_scroll.scroll_to_bottom();
            }
        }
        if self.nav == Nav::Orchestrator {
            if let Some(p) = self.project.clone() {
                let len = self.orch_events(&p).len();
                if len != self.last_orch_len {
                    self.last_orch_len = len;
                    self.orch_scroll.scroll_to_bottom();
                }
            }
        }

        let snap = self.snap();
        let page = if snap.projects.is_empty() && snap.cards.is_empty() && self.nav != Nav::Settings
        {
            self.welcome(window, cx)
        } else {
            match self.nav {
                Nav::Orchestrator => self.orchestrator_page(window, cx),
                Nav::Inbox => self.inbox_page(cx),
                Nav::Board => self.board_page(cx),
                Nav::Settings => self.settings_page(cx),
            }
        };
        let modal = self.modal_view(window, cx);
        let toast = self.toast_view();
        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &NewCard, w, cx| this.open_modal(Modal::NewCard, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewProject, w, cx| {
                    this.open_modal(Modal::NewProject, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &QuickAsk, w, cx| {
                if this.modal == Some(Modal::QuickAsk) {
                    this.close_modal(w, cx)
                } else {
                    this.open_modal(Modal::QuickAsk, w, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Palette, w, cx| {
                if this.modal == Some(Modal::Palette) {
                    this.close_modal(w, cx)
                } else {
                    this.open_modal(Modal::Palette, w, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, w, cx| {
                if this.modal.is_some() {
                    this.close_modal(w, cx)
                } else if this.side != Side::None {
                    this.close_side();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &GoSettings, w, cx| this.go(Nav::Settings, w, cx)))
            .on_action(
                cx.listener(|this, _: &GoOrchestrator, w, cx| this.go(Nav::Orchestrator, w, cx)),
            )
            .on_action(cx.listener(|this, _: &GoInbox, w, cx| this.go(Nav::Inbox, w, cx)))
            .on_action(cx.listener(|this, _: &GoBoard, w, cx| this.go(Nav::Board, w, cx)))
            .on_action(cx.listener(|this, _: &CheckUpdate, _w, cx| {
                this.send(Action::CheckUpdate(true));
                this.toast("업데이트를 확인하는 중…", false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &About, _w, cx| {
                this.toast(
                    format!(
                        "jadecode {} · {}",
                        jc_core::version::VERSION,
                        this.backend_label
                    ),
                    false,
                );
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleWaiting, w, cx| {
                this.only_waiting = !this.only_waiting;
                this.go(Nav::Board, w, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _w, cx| {
                this.send(Action::LoadAgents);
                this.send(Action::LoadIntake);
                if let Some(c) = this.selected_card.clone() {
                    this.open_card(c, cx);
                }
                if let Some(p) = this.project.clone() {
                    this.load_orchestrator(&p);
                }
                this.toast("새로 고쳤습니다", false);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusComposer, w, cx| {
                if this.nav == Nav::Orchestrator {
                    w.focus(&this.orch_input.focus_handle(cx));
                } else if this.selected_card.is_some() {
                    this.card_tab = CardTab::Thread;
                    w.focus(&this.composer.focus_handle(cx));
                }
                cx.notify();
            }))
            .relative()
            .flex()
            .flex_row()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_size(px(FS_BODY))
            .font_family(".SystemUIFont")
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(page),
            )
            .children(modal)
            .children(toast)
    }
}
