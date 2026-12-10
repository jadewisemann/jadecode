//! 클라이언트 컨트롤러: 화면과 서버 사이의 동작·결과·실시간 스냅숏.
//!
//! 화면(GPUI 데스크톱, nsh 데스크톱·휴대폰)은 [`Action`]을 보내고 [`Outcome`]을 받으며,
//! 구독 스레드가 갱신하는 [`Live`] 스냅숏을 그린다. 플랫폼마다 다른 일(로컬 폴더 열기,
//! 업데이트)은 [`Host`]가 맡는다.

use crate::ade::{BestOfRun, CheckpointInfo, CiReport, DiffNote, GitStatus};
use crate::board::{
    AgentInfo, Automation, Board, BoardSnapshot, BotInfo, CardDetail, CardMeta, Connection,
    ConnectorInfo, ContextFile, DeviceInfo, EventRow, IntakeItem, MailThread, PairingOffer, PrInfo,
};
use crate::format;
use crate::view_model as vm;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// 플랫폼마다 다른 동작. 기본 구현은 "이 기기에서는 못 한다"를 돌려준다.
pub trait Host: Send + Sync + 'static {
    /// 카드 폴더(또는 워크스페이스)를 파일 관리자나 터미널로 연다.
    fn open_folder(
        &self,
        _ws: Option<&std::path::Path>,
        _card: Option<&str>,
        _terminal: bool,
    ) -> Outcome {
        Outcome::Error("이 기기에서는 폴더를 열 수 없습니다".into())
    }
    /// 카드 워크트리를 편집기로 연다(`template`의 `{path}`가 경로로 바뀐다, `open_in_editor`).
    fn open_editor(&self, _ws: Option<&std::path::Path>, _card: &str, _template: &str) -> Outcome {
        Outcome::Error("이 기기에서는 편집기를 열 수 없습니다(서버 컴퓨터의 앱에서 여세요)".into())
    }
    /// 최신 릴리스 태그.
    fn latest_release_tag(&self) -> anyhow::Result<String> {
        anyhow::bail!("이 기기에서는 업데이트를 확인하지 않습니다")
    }
    /// 새 판을 설치한다.
    fn run_update(&self) -> Outcome {
        Outcome::Error("이 기기에서는 업데이트할 수 없습니다".into())
    }
}

/// 플랫폼 동작이 하나도 없는 호스트(원격·휴대폰·시험용).
pub struct NoHost;
impl Host for NoHost {}

/// 동작 스레드·구독 스레드를 묶은 손잡이. 화면 하나가 하나를 가진다.
pub struct Client {
    pub live: Arc<Live>,
    pub conn: Connection,
    tx: mpsc::Sender<Action>,
    results: mpsc::Receiver<Outcome>,
}

impl Client {
    /// 서버에 붙고(스냅숏 + 구독) 두 스레드를 띄운다.
    pub fn connect(conn: Connection, host: Arc<dyn Host>) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let board = rt.block_on(conn.open())?;
        drop(rt);
        Ok(Self::start(board, conn, host))
    }

    /// 이미 연 보드로 두 스레드를 띄운다.
    pub fn start(board: Board, conn: Connection, host: Arc<dyn Host>) -> Self {
        let (tx, rx) = mpsc::channel::<Action>();
        let (res_tx, res_rx) = mpsc::channel::<Outcome>();
        spawn_action_thread(conn.clone(), rx, res_tx, host);
        let live = Arc::new(Live::new(board.snapshot().clone()));
        spawn_subscription_thread(board, conn.clone(), live.clone());
        Self {
            live,
            conn,
            tx,
            results: res_rx,
        }
    }

    /// 동작을 보낸다(결과는 [`Client::try_recv`]로).
    pub fn send(&self, a: Action) {
        let _ = self.tx.send(a);
    }

    /// 도착한 결과 하나. 없으면 None.
    pub fn try_recv(&self) -> Option<Outcome> {
        self.results.try_recv().ok()
    }

    /// 동작 보내는 쪽(다른 스레드에 넘길 때).
    pub fn sender(&self) -> mpsc::Sender<Action> {
        self.tx.clone()
    }

    /// 결과 받는 쪽을 넘긴다(데스크톱 앱처럼 화면 구조체가 직접 들고 있을 때).
    pub fn into_parts(self) -> (Arc<Live>, mpsc::Sender<Action>, mpsc::Receiver<Outcome>) {
        (self.live, self.tx, self.results)
    }
}

/// 백그라운드에서 실행할 쓰기·읽기 동작.
#[derive(Debug, Clone)]
pub enum Action {
    Advance(String),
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
    /// 받은 편지함 질문에 답한다. 서버가 보낼 곳을 정하고(봇이 내려가 있으면 다시 띄움)
    /// `msg.human{reply_to}`를 남긴다. 옛 서버면 `Err`가 나므로 부르는 쪽이 예전 길로 간다.
    AnswerInbox {
        reply_to: u64,
        text: String,
    },
    /// 답하지 않고 질문을 닫는다.
    DismissInbox(u64),
    /// 개발 서버 미리보기를 브라우저로 연다(1회용 입장권 주소를 받는다).
    OpenPreview(String),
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
    /// 짝지은 기기 목록(관리자).
    LoadDevices,
    RenameDevice {
        id: String,
        name: String,
    },
    RevokeDevice(String),
    /// 휴대폰 짝짓기 코드를 만든다(관리자).
    CreatePairing {
        label: String,
    },
    /// 칸반에서 끌어 놓아 단계를 옮긴다.
    MoveStage {
        card: String,
        stage: String,
    },
    /// 기능 깃발을 읽는다(모든 연결). 결과는 [`Outcome::Features`].
    LoadFeatures,
    /// 기능 깃발 하나를 켜거나 끈다(관리자). 결과는 [`Outcome::Features`], 실패하면
    /// [`FEATURE_SET_FAILED`]로 시작하는 [`Outcome::Error`].
    SetFeature {
        id: String,
        on: bool,
    },
    /// 프로젝트 맥락 파일 목록(`project_context`). 결과는 [`Outcome::Context`].
    LoadContext(String),
    /// 맥락 파일 하나를 읽는다. 결과는 [`Outcome::ContextDoc`].
    OpenContext {
        project: String,
        name: String,
    },
    /// 맥락 파일을 쓴다(새 파일이면 만든다). 결과는 [`Outcome::ContextSaved`].
    SaveContext {
        project: String,
        name: String,
        text: String,
    },
    /// 하위 카드 짝을 읽는다(`fan_out`). 결과는 [`Outcome::Links`].
    LoadLinks,
    /// 카드를 하위 카드로 쪼갠다. 결과는 [`Outcome::Split`].
    SplitCard {
        card: String,
        titles: Vec<String>,
    },
    /// 카드의 담당자·PR을 읽는다(`task_owners`·`pr_links`). 결과는 [`Outcome::CardMeta`].
    LoadCardMeta,
    /// 담당자를 바꾼다: `owner`가 없으면 내가 맡고, 빈 글이면 비운다. 다른 사람이면 메모와 함께 넘긴다.
    SetOwner {
        card: String,
        owner: Option<String>,
        note: String,
    },
    /// 카드에 PR 주소를 붙인다(빈 글이면 뗀다). 결과는 [`Outcome::CardMeta`].
    SetPr {
        card: String,
        url: String,
    },
    /// PR 상태를 다시 읽는다.
    RefreshPr(String),
    /// 자동 실행 규칙 목록(`automations`). 결과는 [`Outcome::Automations`].
    LoadAutomations(String),
    /// 규칙을 저장한다(id가 비었으면 새것).
    SaveAutomation {
        project: String,
        rule: Automation,
    },
    RemoveAutomation {
        project: String,
        id: String,
    },
    /// 지금 한 번 실행한다.
    RunAutomation {
        project: String,
        id: String,
    },
    /// 다른 프로젝트와 주고받은 메시지(`coordinator_mail`). 결과는 [`Outcome::Mail`].
    LoadMail(String),
    /// 메시지 실을 멈추거나 다시 열거나 보관한다.
    MarkMail {
        project: String,
        peer: String,
        mark: MailMark,
    },
    /// 변경 줄 메모를 한 메시지로 카드의 봇에게 보낸다(`diff_notes`). 결과는 [`Outcome::NotesSent`].
    SendDiffNotes {
        card: String,
        notes: Vec<DiffNote>,
    },
    /// 카드 워크트리의 git 상태(`git_actions`). 결과는 [`Outcome::Git`].
    LoadGit(String),
    /// 커밋 메시지 초안(바뀐 파일로; `ask_agent`면 떠 있는 봇에게도 부탁한다). 결과는 [`Outcome::CommitDraft`].
    DraftCommit {
        card: String,
        ask_agent: bool,
    },
    /// 바뀐 것을 모두 커밋한다.
    Commit {
        card: String,
        message: String,
    },
    /// 카드 브랜치를 푸시한다.
    Push(String),
    /// PR을 연다(`gh`가 없으면 브라우저의 비교 화면).
    OpenPr(String),
    /// 카드 PR의 검사·리뷰를 본다(`ci_feedback`). `send`면 새것을 봇에게 보낸다. 결과는 [`Outcome::Ci`].
    CheckCi {
        card: String,
        send: bool,
    },
    /// 마지막으로 본 CI 결과(서버가 기억한 것).
    LoadCi(String),
    /// 체크포인트 목록(`checkpoints`). 결과는 [`Outcome::Checkpoints`].
    LoadCheckpoints(String),
    /// 지금 모습을 체크포인트로 찍는다.
    SaveCheckpoint(String),
    /// 체크포인트로 되돌린다.
    RestoreCheckpoint {
        card: String,
        n: u64,
    },
    /// 여러 에이전트 비교(`best_of_n`). 결과는 [`Outcome::BestOf`].
    LoadBestOf(String),
    /// 에이전트마다 시도 하나로 시작한다(빈 이름은 봇이 정한 에이전트).
    StartBestOf {
        card: String,
        agents: Vec<String>,
        prompt: String,
    },
    /// 시도 k를 카드의 결과로 남긴다.
    PickBestOf {
        card: String,
        k: u32,
    },
    CancelBestOf(String),
    /// 실행 프로필로 워커를 띄운다(`launch_profiles`). 프로필이 없으면 화면은 [`Action::StartWorker`]를 쓴다.
    StartWorkerProfile {
        project: String,
        card: String,
        bot: String,
        agent: Option<String>,
        profile: String,
        then_send: Option<String>,
    },
    /// 카드의 일시정지·봇·자동 승인·실행 상태(`card.ops`). 결과는 [`Outcome::CardOps`].
    LoadCardOps(String),
    /// 봇을 멈추고 하던 변경을 커밋으로 남긴다(`pause_resume`).
    PauseCard {
        card: String,
        note: String,
    },
    /// 일시정지된 카드에 워커를 다시 띄운다.
    ResumeCard(String),
    /// 다른 에이전트(또는 프로필)로 바꿔 넘긴다(`agent_switch`).
    SwitchAgent {
        card: String,
        agent: Option<String>,
        profile: Option<String>,
        note: String,
    },
    /// 카드의 자동 승인(`auto_approve`). `None`이면 프로젝트를 따른다.
    SetCardAutoApprove {
        card: String,
        on: Option<bool>,
    },
    /// 자동 승인 설정 전부. 결과는 [`Outcome::AutoApprove`].
    LoadAutoApprove,
    SetProjectAutoApprove {
        project: String,
        on: bool,
    },
    /// 막을 목록을 바꾼다(`None`이면 기본값). 관리자.
    SetDenyList(Option<Vec<String>>),
    /// 실행 프로필 목록. 결과는 [`Outcome::Profiles`].
    LoadProfiles,
    /// 프로필을 저장한다(같은 이름은 바꾼다). 관리자.
    SaveProfile(crate::agentops::ProfileEdit),
    RemoveProfile(String),
    /// 프로젝트의 준비·실행 스크립트(`run_scripts`). 결과는 [`Outcome::Scripts`].
    LoadScripts(String),
    /// 스크립트를 저장한다. 관리자.
    SaveScripts {
        project: String,
        setup: String,
        run: String,
    },
    /// 카드 워크트리에서 준비 스크립트를 다시 돌린다.
    RerunSetup(String),
    /// 실행 스크립트를 띄운다·멈춘다. 결과는 [`Outcome::CardOps`].
    StartRun(String),
    StopRun(String),
    /// 실행 로그(`after`는 이미 받은 줄 수). 결과는 [`Outcome::RunLog`].
    LoadRunLog {
        card: String,
        after: u64,
    },
    /// 카드 워크트리를 이 컴퓨터의 편집기로 연다(`open_in_editor`). `template`은 명령 틀(`code {path}`).
    OpenEditor {
        card: String,
        template: String,
    },
    /// 카드 폴더의 한 폴더(`file_browser`). 결과는 [`Outcome::FileDir`].
    LoadDir {
        card: String,
        dir: String,
    },
    /// 파일 하나를 미리 본다. 결과는 [`Outcome::FileBody`].
    ReadFile {
        card: String,
        path: String,
    },
    /// 첨부를 올린다(`attachments`). `key`는 컴포저(입력 글 보관 키). 결과는 [`Outcome::Attached`].
    Attach {
        key: String,
        card: Option<String>,
        project: String,
        name: String,
        data: Vec<u8>,
    },
    /// 정리할 수 있는 워크트리(`worktree_cleanup`). 결과는 [`Outcome::Worktrees`].
    LoadWorktrees,
    CleanWorktrees {
        paths: Vec<String>,
        force: bool,
    },
    /// 자동 정리 날수(`None`이면 끈다). 관리자.
    SetWorktreeAuto(Option<u32>),
    /// 봇 기억 폴더(`bot_memory`). 결과는 [`Outcome::Memory`].
    LoadMemory,
    ReadMemory {
        bot: String,
        file: String,
    },
    SaveMemory {
        bot: String,
        file: String,
        text: String,
    },
    /// 카드의 원본 출력(`raw_output`). 결과는 [`Outcome::Raw`].
    LoadRaw(String),
    /// 사용량(`usage_meter`). 결과는 [`Outcome::Usage`].
    LoadUsage,
    /// 프로젝트의 열린 이슈(`issue_import`). 결과는 [`Outcome::Issues`].
    LoadIssues(String),
    /// 이슈로 카드를 만든다(`start`면 워커도 붙인다). 결과는 [`Outcome::IssueCard`].
    StartFromIssue {
        project: String,
        issue: crate::insight::Issue,
        title: String,
        body: String,
        start: bool,
        agent: Option<String>,
    },
    /// 새 판 확인. `true`면 사람이 메뉴에서 부른 것(결과를 늘 알린다).
    CheckUpdate(bool),
    /// 함께 설치된 `jadecode update`로 갈아 끼운다.
    RunUpdate,
}

/// 백그라운드 동작의 결과.
#[derive(Debug)]
pub enum Outcome {
    Info(String),
    Error(String),
    Card(CardDetail),
    History {
        key: String,
        rows: Vec<EventRow>,
    },
    Diff {
        card: String,
        text: String,
    },
    ProjectAdded(String),
    CardAdded(String),
    Agents(Vec<AgentInfo>, Vec<BotInfo>),
    Intake(Vec<IntakeItem>),
    Connectors(Vec<ConnectorInfo>),
    Devices(Vec<DeviceInfo>),
    Pairing(PairingOffer),
    /// 이 주소를 시스템 브라우저로 연다(미리보기).
    OpenUrl(String),
    /// 기능 깃발 값 전부(서버가 가진 것).
    Features(jc_proto::features::FeatureSet),
    /// 프로젝트 맥락 파일 목록.
    Context {
        project: String,
        files: Vec<ContextFile>,
    },
    /// 맥락 파일 하나의 글.
    ContextDoc {
        project: String,
        name: String,
        text: String,
    },
    /// 맥락 파일을 썼다(서버가 고른 이름과 새 목록).
    ContextSaved {
        project: String,
        name: String,
        text: String,
        files: Vec<ContextFile>,
    },
    /// 하위 카드 짝 `(자식, 부모)` 전부.
    Links(Vec<(String, String)>),
    /// 카드를 쪼갰다: 부모, 만든 하위 카드, 새 짝 전부.
    Split {
        parent: String,
        cards: Vec<String>,
        links: Vec<(String, String)>,
    },
    /// 카드의 담당자·PR. `note`가 있으면 알림으로 띄운다.
    CardMeta {
        meta: CardMeta,
        note: Option<String>,
    },
    /// 한 프로젝트의 자동 실행 규칙. `note`가 있으면 알림으로 띄운다.
    Automations {
        project: String,
        rules: Vec<Automation>,
        note: Option<String>,
    },
    /// 한 프로젝트의 메시지 실들.
    Mail {
        project: String,
        threads: Vec<MailThread>,
        note: Option<String>,
    },
    /// 변경 줄 메모를 보냈다(화면은 그 카드의 메모를 비운다).
    NotesSent {
        card: String,
        note: String,
    },
    /// 카드 워크트리의 git 상태. `note`가 있으면 알림, `open`이 있으면 브라우저로 연다.
    Git {
        card: String,
        status: GitStatus,
        note: Option<String>,
        open: Option<String>,
    },
    /// 커밋 메시지 초안.
    CommitDraft {
        card: String,
        message: String,
        note: Option<String>,
    },
    /// CI·리뷰를 본 결과(없으면 아직 본 적 없음).
    Ci {
        card: String,
        report: Option<CiReport>,
        note: Option<String>,
    },
    /// 체크포인트 목록(새것이 앞).
    Checkpoints {
        card: String,
        list: Vec<CheckpointInfo>,
        note: Option<String>,
    },
    /// 여러 에이전트 비교(없으면 None).
    BestOf {
        card: String,
        run: Option<BestOfRun>,
        note: Option<String>,
    },
    /// 카드의 일시정지·봇·자동 승인·실행 상태. `note`가 있으면 알림.
    CardOps {
        card: String,
        ops: Box<crate::agentops::CardOps>,
        note: Option<String>,
    },
    /// 자동 승인 설정 전부.
    AutoApprove {
        cfg: crate::agentops::AutoApprove,
        note: Option<String>,
    },
    /// 실행 프로필 목록.
    Profiles {
        list: Vec<crate::agentops::Profile>,
        note: Option<String>,
    },
    /// 프로젝트의 준비·실행 스크립트.
    Scripts {
        project: String,
        scripts: crate::agentops::Scripts,
        note: Option<String>,
    },
    /// 실행 로그 조각(`first`는 서버가 들고 있는 첫 줄 번호, `next`는 다음 번호).
    RunLog {
        card: String,
        lines: Vec<String>,
        next: u64,
        first: u64,
        running: bool,
    },
    /// 카드 폴더의 한 폴더.
    FileDir {
        card: String,
        dir: String,
        entries: Vec<crate::filetools::FileEntry>,
        truncated: bool,
    },
    /// 미리 볼 파일.
    FileBody {
        card: String,
        body: Box<crate::filetools::FileBody>,
    },
    /// 첨부를 올린 결과(실패면 이유).
    Attached {
        key: String,
        name: String,
        result: Result<crate::filetools::AttachedFile, String>,
    },
    /// 정리할 수 있는 워크트리.
    Worktrees {
        report: crate::filetools::WorktreeReport,
        note: Option<String>,
    },
    /// 봇 기억 폴더들.
    Memory {
        bots: Vec<crate::filetools::BotMemory>,
        note: Option<String>,
    },
    /// 기억 파일 하나의 글.
    MemoryFile {
        bot: String,
        file: String,
        text: String,
        note: Option<String>,
    },
    /// 카드 하나의 원본 출력.
    Raw {
        card: String,
        log: Box<crate::insight::RawLog>,
    },
    /// 사용량 전부.
    Usage(Box<crate::insight::UsageReport>),
    /// 프로젝트의 열린 이슈와 가져온 곳들(실패한 곳은 `error`).
    Issues {
        project: String,
        issues: Vec<crate::insight::Issue>,
        sources: Vec<crate::insight::IssueSource>,
    },
    /// 이슈로 만든(또는 이미 있던) 카드.
    IssueCard {
        card: String,
        note: String,
    },
    /// 새 판(태그). 없으면 None.
    Update {
        latest: Option<String>,
        manual: bool,
    },
}

/// 메시지 실에 하는 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailMark {
    /// 그 상대와 주고받기를 멈춘다.
    Stop,
    /// 멈춘 것을 다시 연다.
    Resume,
    /// 새 메시지가 올 때까지 접어 둔다.
    Archive,
}

fn pr_note(pr: &Option<PrInfo>, gh: bool) -> String {
    match pr {
        None => "PR 연결을 뗐습니다".into(),
        Some(p) if !gh => format!("PR #{}을 붙였습니다 · gh가 없어 상태는 모릅니다", p.number),
        Some(p) => format!("PR #{} · {}", p.number, format::pr_state_label(&p.state)),
    }
}

/// [`Action::SetFeature`]가 실패했을 때 오류 글의 머리. 화면은 이것을 보고 값을 다시 읽는다.
pub const FEATURE_SET_FAILED: &str = "기능 설정을 바꾸지 못했습니다";

/// 구독 스레드와 화면이 나누는 상태.
pub struct Live {
    pub snap: Mutex<Arc<BoardSnapshot>>,
    /// 스냅숏이 바뀔 때마다 오른다(화면이 다시 그릴지 정한다).
    pub version: AtomicU64,
    pub connected: AtomicBool,
    /// 스냅숏이 바뀌면 부른다. 화면 쪽이 폴링 대신 깨어나는 데 쓴다(없어도 된다).
    waker: Mutex<Option<Waker>>,
}

/// 화면을 깨우는 함수.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

impl Live {
    pub fn new(snap: BoardSnapshot) -> Self {
        Self {
            snap: Mutex::new(Arc::new(snap)),
            version: AtomicU64::new(1),
            connected: AtomicBool::new(true),
            waker: Mutex::new(None),
        }
    }

    /// 지금 스냅숏.
    pub fn snapshot(&self) -> Arc<BoardSnapshot> {
        self.snap.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// 스냅숏이 바뀔 때마다 부를 함수를 건다.
    pub fn set_waker(&self, w: Waker) {
        if let Ok(mut g) = self.waker.lock() {
            *g = Some(w);
        }
    }

    /// 스냅숏을 통째로 바꾸고 화면을 깨운다(시험·오프라인 화면용).
    pub fn replace(&self, snap: BoardSnapshot) {
        self.publish(&snap);
        self.bump();
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
        let w = self.waker.lock().ok().and_then(|g| g.clone());
        if let Some(w) = w {
            w();
        }
    }

    fn publish(&self, snap: &BoardSnapshot) {
        if let Ok(mut s) = self.snap.lock() {
            *s = Arc::new(snap.clone());
        }
    }
}

/// 동작을 하나씩 받아 서버에 보내고 결과를 돌려주는 스레드를 띄운다.
/// 연결이 끊겼으면 다음 동작 때 다시 붙는다.
pub fn spawn_action_thread(
    conn: Connection,
    rx: mpsc::Receiver<Action>,
    out: mpsc::Sender<Outcome>,
    host: Arc<dyn Host>,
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
                    let _ = out.send(Outcome::Error(format!("런타임 오류: {e}")));
                    return;
                }
            };
            let mut board: Option<Board> = None;
            let mut ws_root: Option<std::path::PathBuf> = None;
            while let Ok(a) = rx.recv() {
                // 연결이 끊겼으면 다시 연다.
                if board.as_ref().map(|b| !b.is_connected()).unwrap_or(true) {
                    board = match rt.block_on(conn.open_rpc()) {
                        Ok(b) => Some(b),
                        Err(e) => {
                            let _ = out
                                .send(Outcome::Error(format!("백엔드에 연결하지 못했습니다: {e}")));
                            continue;
                        }
                    };
                }
                let b = board.as_mut().unwrap();
                if ws_root.is_none() {
                    ws_root = rt.block_on(b.workspace()).ok();
                }
                // 한 동작이 패닉해도 동작 스레드는 살아남아 다음 동작을 받는다.
                // 변종 이름만 남긴다(입력값에 토큰이 들어 있을 수 있다).
                let what: String = format!("{a:?}")
                    .split(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or("")
                    .to_string();
                let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_action(&rt, b, ws_root.as_deref(), host.as_ref(), a)
                })) {
                    Ok(r) => r,
                    Err(_) => {
                        eprintln!("동작 중 패닉: {what}");
                        board = None;
                        Outcome::Error(
                            "내부 오류로 동작을 끝내지 못했습니다 (도움말 → 로그 폴더 열기)".into(),
                        )
                    }
                };
                // RPC가 실패했으면 다음 동작 전에 다시 붙도록 연결을 버린다.
                if let Outcome::Error(e) = &r {
                    if e.contains("연결") || e.contains("closed") {
                        board = None;
                    }
                }
                let _ = out.send(r);
            }
        })
        .ok();
}

/// 관리자 범위가 필요한 동작을 관리자가 아닌 연결(짝지은 휴대폰·원격 TCP)에서 부르면
/// 서버에 보내지 않고 답을 정한다: 커넥터 목록은 빈 것, 나머지는 안내.
fn admin_only(scope: &str, a: &Action) -> Option<Outcome> {
    if scope == "admin" {
        return None;
    }
    match a {
        Action::LoadConnectors => Some(Outcome::Connectors(vec![])),
        Action::LoadDevices => Some(Outcome::Devices(vec![])),
        Action::SaveConnector { .. }
        | Action::RenameDevice { .. }
        | Action::RevokeDevice(_)
        | Action::CreatePairing { .. }
        | Action::RemoveConnector(_)
        | Action::SyncConnectors(_)
        | Action::TestConnector(_)
        | Action::AddProject { .. } => Some(Outcome::Error(
            "이 연결로는 할 수 없습니다(서버 머신의 앱이나 CLI에서 하세요)".into(),
        )),
        Action::SaveProfile(_)
        | Action::RemoveProfile(_)
        | Action::SaveScripts { .. }
        | Action::SetDenyList(_)
        | Action::SetCardAutoApprove { .. }
        | Action::SetProjectAutoApprove { .. }
        | Action::CleanWorktrees { force: true, .. }
        | Action::SetWorktreeAuto(_) => Some(Outcome::Error(
            "이 연결로는 바꿀 수 없습니다(서버 머신의 앱에서 하세요)".into(),
        )),
        Action::SetFeature { .. } => Some(Outcome::Error(format!(
            "{FEATURE_SET_FAILED}: 이 연결로는 바꿀 수 없습니다(서버 머신의 앱이나 CLI에서 하세요)"
        ))),
        _ => None,
    }
}

fn run_action(
    rt: &tokio::runtime::Runtime,
    b: &mut Board,
    ws: Option<&std::path::Path>,
    host: &dyn Host,
    a: Action,
) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| Outcome::Error(format!("{what}: {e:#}"));
    if let Some(o) = admin_only(b.scope(), &a) {
        return o;
    }
    match a {
        Action::Advance(card) => match rt.block_on(b.advance(&card)) {
            Ok(stage) => Outcome::Info(format!("다음 단계로: {}", format::stage_label(&stage))),
            Err(e) => fail("단계 이동 실패", e),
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
        Action::AnswerInbox { reply_to, text } => {
            let p = serde_json::json!({"reply_to": reply_to, "text": text});
            match rt.block_on(b.call("inbox.answer", p)) {
                // 완료 후 검토 질문(`review_return`)의 답.
                Ok(v) if v["review"] == "accepted" && v["done"] == true => {
                    Outcome::Info("받았습니다 · 카드를 끝냈습니다".into())
                }
                Ok(v) if v["review"] == "accepted" => Outcome::Info(format!(
                    "받았습니다 · 다음 단계: {}",
                    format::stage_label(v["stage"].as_str().unwrap_or(""))
                )),
                Ok(v) if v["review"] == "returned" => {
                    Outcome::Info("돌려보냈습니다 · 워커가 다시 봅니다".into())
                }
                Ok(v) if v["started"] == true => Outcome::Info("봇을 깨워 답을 보냈습니다".into()),
                Ok(_) => Outcome::Info("답을 보냈습니다".into()),
                Err(e) => fail("답 보내기 실패", e),
            }
        }
        Action::DismissInbox(seq) => {
            match rt.block_on(b.call("inbox.dismiss", serde_json::json!({"seq": seq}))) {
                Ok(_) => Outcome::Info("질문을 닫았습니다".into()),
                Err(e) => fail("닫기 실패", e),
            }
        }
        Action::OpenPreview(name) => match rt.block_on(b.preview_open(&name)) {
            Ok(url) => Outcome::OpenUrl(url),
            Err(e) => fail("미리보기 열기 실패", e),
        },
        Action::SendInstance { instance, text } => {
            match rt.block_on(b.send_to_instance(&instance, &text)) {
                Ok(()) => Outcome::Info("보냈습니다".into()),
                Err(e) => fail("보내기 실패", e),
            }
        }
        Action::LoadCard(card) => match rt.block_on(b.card_detail(&card)) {
            Ok(d) => Outcome::Card(d),
            Err(e) => fail("카드 읽기 실패", e),
        },
        Action::LoadHistory { key, topics, limit } => {
            match rt.block_on(b.history(&topics, limit)) {
                Ok(rows) => Outcome::History { key, rows },
                Err(e) => fail("이력 읽기 실패", e),
            }
        }
        Action::LoadDiff(card) => {
            match rt.block_on(b.call("card.diff", serde_json::json!({"card": card}))) {
                Ok(v) => Outcome::Diff {
                    card,
                    text: v["text"].as_str().unwrap_or_default().to_string(),
                },
                Err(e) => fail("변경사항 읽기 실패", e),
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
            Ok(v) => Outcome::Connectors(v),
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
                    Outcome::Error(format!("저장했지만 동기화 실패: {}", errs.join("; ")))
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
            Ok((_, errs)) => Outcome::Error(format!("동기화 실패: {}", errs.join("; "))),
            Err(e) => fail("동기화 실패", e),
        },
        Action::TestConnector(name) => match rt.block_on(b.connector_test(&name)) {
            Ok(tools) => Outcome::Info(format!("{name} 정상 · 도구 {}개", tools.len())),
            Err(e) => fail("연결 시험 실패", e),
        },
        Action::LoadDevices => match rt.block_on(b.devices()) {
            Ok(v) => Outcome::Devices(v),
            Err(e) => fail("기기 목록 읽기 실패", e),
        },
        Action::RenameDevice { id, name } => match rt.block_on(b.device_rename(&id, &name)) {
            Ok(()) => Outcome::Info(format!("기기 이름을 {name}(으)로 바꿨습니다")),
            Err(e) => fail("기기 이름 바꾸기 실패", e),
        },
        Action::RevokeDevice(id) => match rt.block_on(b.device_revoke(&id)) {
            Ok(()) => Outcome::Info("기기 연결을 해지했습니다".into()),
            Err(e) => fail("기기 해지 실패", e),
        },
        Action::CreatePairing { label } => match rt.block_on(b.pairing_create(&label)) {
            Ok(p) => Outcome::Pairing(p),
            Err(e) => fail("짝짓기 코드 만들기 실패", e),
        },
        Action::MoveStage { card, stage } => match rt.block_on(b.move_to_stage(&card, &stage)) {
            Ok(stage) => {
                Outcome::Info(format!("{} 단계로 옮겼습니다", format::stage_label(&stage)))
            }
            Err(e) => fail("단계를 옮기지 못했습니다", e),
        },
        Action::SendDiffNotes { card, notes } => match rt.block_on(b.notes_send(&card, &notes)) {
            Ok((delivered, _)) => Outcome::NotesSent {
                card,
                note: if delivered {
                    format!("메모 {}개를 봇에게 보냈습니다", notes.len())
                } else {
                    "메모를 남겼지만 봇에게 전하지 못했습니다".to_string()
                },
            },
            Err(e) => fail("메모 보내기 실패", e),
        },
        Action::LoadGit(card) => match rt.block_on(b.git_status(&card)) {
            Ok(status) => Outcome::Git {
                card,
                status,
                note: None,
                open: None,
            },
            Err(e) => fail("git 상태 읽기 실패", e),
        },
        Action::DraftCommit { card, ask_agent } => {
            match rt.block_on(b.git_draft(&card, ask_agent)) {
                Ok((message, asked)) => Outcome::CommitDraft {
                    card,
                    message,
                    note: asked.then(|| "봇에게 초안을 부탁했습니다 · 답은 대화에 옵니다".into()),
                },
                Err(e) => fail("초안 만들기 실패", e),
            }
        }
        Action::Commit { card, message } => match rt.block_on(b.git_commit(&card, &message)) {
            Ok(n) => Outcome::Git {
                status: rt.block_on(b.git_status(&card)).unwrap_or_default(),
                card,
                note: Some(if n > 1 {
                    format!("레포 {n}개에 커밋했습니다")
                } else {
                    "커밋했습니다".into()
                }),
                open: None,
            },
            Err(e) => fail("커밋 실패", e),
        },
        Action::Push(card) => match rt.block_on(b.git_push(&card)) {
            Ok(branches) => Outcome::Git {
                status: rt.block_on(b.git_status(&card)).unwrap_or_default(),
                card,
                note: Some(format!("푸시했습니다 · {}", branches.join(", "))),
                open: None,
            },
            Err(e) => fail("푸시 실패", e),
        },
        Action::OpenPr(card) => match rt.block_on(b.git_pr(&card)) {
            Ok((url, created)) => Outcome::Git {
                status: rt.block_on(b.git_status(&card)).unwrap_or_default(),
                card,
                note: Some(if created {
                    "PR을 열었습니다".into()
                } else {
                    "gh가 없어 브라우저에서 PR 화면을 엽니다".into()
                }),
                open: Some(url),
            },
            Err(e) => fail("PR 열기 실패", e),
        },
        Action::CheckCi { card, send } => match rt.block_on(b.ci_check(&card, send)) {
            Ok((_, false, _)) => Outcome::Ci {
                card,
                report: None,
                note: Some("gh가 없어 검사를 읽지 못했습니다".into()),
            },
            Ok((report, true, sent)) => {
                let note = if sent {
                    "새로 걸린 것을 봇에게 보냈습니다".to_string()
                } else if report.failed() == 0 && report.comments.is_empty() {
                    "실패한 검사와 리뷰가 없습니다".to_string()
                } else if send {
                    "새로 걸린 것이 없습니다(이미 보냈습니다)".to_string()
                } else {
                    format!("실패 {} · 리뷰 {}", report.failed(), report.comments.len())
                };
                Outcome::Ci {
                    card,
                    report: Some(report),
                    note: Some(note),
                }
            }
            Err(e) => fail("CI 확인 실패", e),
        },
        Action::LoadCi(card) => match rt.block_on(b.ci_status(&card)) {
            Ok(report) => Outcome::Ci {
                card,
                report,
                note: None,
            },
            Err(e) => fail("CI 결과 읽기 실패", e),
        },
        Action::LoadCheckpoints(card) => match rt.block_on(b.checkpoints(&card)) {
            Ok(list) => Outcome::Checkpoints {
                card,
                list,
                note: None,
            },
            Err(e) => fail("체크포인트 읽기 실패", e),
        },
        Action::SaveCheckpoint(card) => match rt.block_on(b.checkpoint_create(&card)) {
            Ok(n) => Outcome::Checkpoints {
                list: rt.block_on(b.checkpoints(&card)).unwrap_or_default(),
                card,
                note: Some(match n {
                    Some(n) => format!("체크포인트 {n}을 찍었습니다"),
                    None => "지난 체크포인트와 같아 찍지 않았습니다".into(),
                }),
            },
            Err(e) => fail("체크포인트 찍기 실패", e),
        },
        Action::RestoreCheckpoint { card, n } => {
            match rt.block_on(b.checkpoint_restore(&card, n)) {
                Ok(()) => Outcome::Checkpoints {
                    list: rt.block_on(b.checkpoints(&card)).unwrap_or_default(),
                    card,
                    note: Some(format!("체크포인트 {n}로 되돌렸습니다")),
                },
                Err(e) => fail("되돌리기 실패", e),
            }
        }
        Action::LoadBestOf(card) => match rt.block_on(b.bestof_get(&card)) {
            Ok(run) => Outcome::BestOf {
                card,
                run,
                note: None,
            },
            Err(e) => fail("비교 읽기 실패", e),
        },
        Action::StartBestOf {
            card,
            agents,
            prompt,
        } => match rt.block_on(b.bestof_start(&card, &agents, &prompt)) {
            Ok(()) => Outcome::BestOf {
                run: rt.block_on(b.bestof_get(&card)).ok().flatten(),
                card,
                note: Some(format!("에이전트 {}개가 따로 시작했습니다", agents.len())),
            },
            Err(e) => fail("여러 에이전트로 시작 실패", e),
        },
        Action::PickBestOf { card, k } => match rt.block_on(b.bestof_pick(&card, k)) {
            Ok(()) => Outcome::BestOf {
                run: rt.block_on(b.bestof_get(&card)).ok().flatten(),
                card,
                note: Some(format!("시도 {k}를 남겼습니다")),
            },
            Err(e) => fail("고르기 실패", e),
        },
        Action::CancelBestOf(card) => match rt.block_on(b.bestof_cancel(&card)) {
            Ok(()) => Outcome::BestOf {
                run: rt.block_on(b.bestof_get(&card)).ok().flatten(),
                card,
                note: Some("비교를 그만두었습니다".into()),
            },
            Err(e) => fail("그만두기 실패", e),
        },
        a @ (Action::StartWorkerProfile { .. }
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
        | Action::LoadRunLog { .. }) => crate::agentops::run(rt, b, a),
        a @ (Action::LoadDir { .. }
        | Action::ReadFile { .. }
        | Action::Attach { .. }
        | Action::LoadWorktrees
        | Action::CleanWorktrees { .. }
        | Action::SetWorktreeAuto(_)
        | Action::LoadMemory
        | Action::ReadMemory { .. }
        | Action::SaveMemory { .. }) => crate::filetools::run(rt, b, a),
        a @ (Action::LoadRaw(_)
        | Action::LoadUsage
        | Action::LoadIssues(_)
        | Action::StartFromIssue { .. }) => crate::insight::run(rt, b, a),
        Action::CheckUpdate(manual) => match host.latest_release_tag() {
            Ok(tag) => Outcome::Update {
                latest: jc_proto::version::is_newer(&tag, jc_proto::version::VERSION)
                    .then_some(tag),
                manual,
            },
            Err(e) if manual => fail("업데이트를 확인하지 못했습니다", e),
            Err(_) => Outcome::Update {
                latest: None,
                manual,
            },
        },
        Action::LoadFeatures => match rt.block_on(b.features()) {
            Ok(f) => Outcome::Features(f),
            Err(e) => fail("기능 설정 읽기 실패", e),
        },
        Action::SetFeature { id, on } => match rt.block_on(b.set_feature(&id, on)) {
            Ok(f) => Outcome::Features(f),
            Err(e) => fail(FEATURE_SET_FAILED, e),
        },
        Action::LoadContext(project) => match rt.block_on(b.context_list(&project)) {
            Ok(files) => Outcome::Context { project, files },
            Err(e) => fail("맥락 파일 읽기 실패", e),
        },
        Action::OpenContext { project, name } => {
            match rt.block_on(b.context_get(&project, &name)) {
                Ok(text) => Outcome::ContextDoc {
                    project,
                    name,
                    text,
                },
                Err(e) => fail("맥락 파일 읽기 실패", e),
            }
        }
        Action::SaveContext {
            project,
            name,
            text,
        } => match rt.block_on(b.context_put(&project, &name, &text)) {
            Ok(name) => {
                let files = rt.block_on(b.context_list(&project)).unwrap_or_default();
                Outcome::ContextSaved {
                    project,
                    name,
                    text,
                    files,
                }
            }
            Err(e) => fail("맥락 파일 저장 실패", e),
        },
        Action::LoadLinks => match rt.block_on(b.card_links()) {
            Ok(v) => Outcome::Links(v),
            Err(e) => fail("하위 카드 읽기 실패", e),
        },
        Action::SplitCard { card, titles } => match rt.block_on(b.card_split(&card, &titles)) {
            Ok(cards) => {
                let links = rt.block_on(b.card_links()).unwrap_or_default();
                Outcome::Split {
                    parent: card,
                    cards,
                    links,
                }
            }
            Err(e) => fail("하위 카드 만들기 실패", e),
        },
        Action::LoadCardMeta => match rt.block_on(b.card_meta()) {
            Ok(meta) => Outcome::CardMeta { meta, note: None },
            Err(e) => fail("담당자·PR 읽기 실패", e),
        },
        Action::SetOwner { card, owner, note } => {
            match rt.block_on(b.set_owner(&card, owner.as_deref(), &note)) {
                Ok(v) => {
                    let meta = rt.block_on(b.card_meta()).unwrap_or_default();
                    let to = v["owner"].as_str().unwrap_or("").to_string();
                    let note = if to.is_empty() {
                        "담당을 비웠습니다".to_string()
                    } else if to == meta.me {
                        "내가 맡았습니다".to_string()
                    } else {
                        format!("{to}에게 넘겼습니다")
                    };
                    Outcome::CardMeta {
                        meta,
                        note: Some(note),
                    }
                }
                Err(e) => fail("담당자 바꾸기 실패", e),
            }
        }
        Action::SetPr { card, url } => match rt.block_on(b.set_pr(&card, &url)) {
            Ok((pr, gh)) => Outcome::CardMeta {
                meta: rt.block_on(b.card_meta()).unwrap_or_default(),
                note: Some(pr_note(&pr, gh)),
            },
            Err(e) => fail("PR 붙이기 실패", e),
        },
        Action::RefreshPr(card) => match rt.block_on(b.pr_refresh(&card)) {
            Ok((pr, gh)) => Outcome::CardMeta {
                meta: rt.block_on(b.card_meta()).unwrap_or_default(),
                note: Some(if gh {
                    pr_note(&pr, true)
                } else {
                    "gh가 없어 PR 상태를 읽지 못했습니다".into()
                }),
            },
            Err(e) => fail("PR 새로고침 실패", e),
        },
        Action::LoadAutomations(project) => match rt.block_on(b.automations(&project)) {
            Ok(rules) => Outcome::Automations {
                project,
                rules,
                note: None,
            },
            Err(e) => fail("자동 실행 읽기 실패", e),
        },
        Action::SaveAutomation { project, rule } => {
            match rt.block_on(b.automation_save(&project, &rule)) {
                Ok(saved) => Outcome::Automations {
                    rules: rt.block_on(b.automations(&project)).unwrap_or_default(),
                    project,
                    note: Some(format!("{}을 저장했습니다", saved.name)),
                },
                Err(e) => fail("자동 실행 저장 실패", e),
            }
        }
        Action::RemoveAutomation { project, id } => {
            match rt.block_on(b.automation_remove(&project, &id)) {
                Ok(()) => Outcome::Automations {
                    rules: rt.block_on(b.automations(&project)).unwrap_or_default(),
                    project,
                    note: Some("자동 실행을 지웠습니다".into()),
                },
                Err(e) => fail("자동 실행 지우기 실패", e),
            }
        }
        Action::RunAutomation { project, id } => {
            match rt.block_on(b.automation_run(&project, &id)) {
                Ok((sent, name)) => Outcome::Automations {
                    rules: rt.block_on(b.automations(&project)).unwrap_or_default(),
                    project,
                    note: Some(if sent {
                        format!("{name} · 오케스트레이터에게 보냈습니다")
                    } else {
                        format!("{name} · 오케스트레이터에게 보내지 못했습니다")
                    }),
                },
                Err(e) => fail("자동 실행 실패", e),
            }
        }
        Action::LoadMail(project) => match rt.block_on(b.mail(&project)) {
            Ok(threads) => Outcome::Mail {
                project,
                threads,
                note: None,
            },
            Err(e) => fail("메시지 읽기 실패", e),
        },
        Action::MarkMail {
            project,
            peer,
            mark,
        } => {
            let (method, on, note) = match mark {
                MailMark::Stop => ("mail.stop", true, format!("{peer}와 주고받기를 멈췄습니다")),
                MailMark::Resume => ("mail.stop", false, format!("{peer}와 다시 주고받습니다")),
                MailMark::Archive => (
                    "mail.archive",
                    true,
                    format!("{peer} 메시지를 보관했습니다"),
                ),
            };
            match rt.block_on(b.mail_mark(method, &project, &peer, on)) {
                Ok(()) => Outcome::Mail {
                    threads: rt.block_on(b.mail(&project)).unwrap_or_default(),
                    project,
                    note: Some(note),
                },
                Err(e) => fail("메시지 실 바꾸기 실패", e),
            }
        }
        Action::RunUpdate => host.run_update(),
        Action::OpenFolder { card, terminal } => host.open_folder(ws, card.as_deref(), terminal),
        Action::OpenEditor { card, template } => host.open_editor(ws, &card, &template),
    }
}

/// 이벤트를 받아 공유 스냅숏을 갱신한다. 연결이 끊기면 2초마다 다시 붙는다.
pub fn spawn_subscription_thread(board: Board, conn: Connection, live: Arc<Live>) {
    std::thread::Builder::new()
        .name("jadecode-client-sub".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let mut board = board;
                loop {
                    if !board.is_connected() {
                        live.connected.store(false, Ordering::Relaxed);
                        live.bump();
                        loop {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            if let Ok(b) = conn.open().await {
                                board = b;
                                break;
                            }
                        }
                        live.connected.store(true, Ordering::Relaxed);
                        live.publish(board.snapshot());
                        live.bump();
                    }
                    if board.poll().await.is_some() {
                        // 이벤트가 왔을 때만 새 스냅숏을 만든다(프레임마다 아님).
                        live.publish(board.snapshot());
                        live.bump();
                    }
                }
            });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_connections_skip_admin_actions() {
        assert!(admin_only("admin", &Action::LoadConnectors).is_none());
        assert!(admin_only("admin", &Action::LoadDevices).is_none());
        assert!(matches!(
            admin_only("act", &Action::LoadDevices),
            Some(Outcome::Devices(v)) if v.is_empty()
        ));
        assert!(matches!(
            admin_only("read", &Action::CreatePairing { label: "x".into() }),
            Some(Outcome::Error(_))
        ));
        assert!(matches!(
            admin_only("act", &Action::RevokeDevice("dev_1".into())),
            Some(Outcome::Error(_))
        ));
        assert!(matches!(
            admin_only("act", &Action::LoadConnectors),
            Some(Outcome::Connectors(v)) if v.is_empty()
        ));
        assert!(matches!(
            admin_only("act", &Action::SyncConnectors(None)),
            Some(Outcome::Error(_))
        ));
        assert!(admin_only("act", &Action::LoadIntake).is_none());
        assert!(admin_only("read", &Action::LoadFeatures).is_none());
        assert!(matches!(
            admin_only("act", &Action::SetFeature { id: "fan_out".into(), on: true }),
            Some(Outcome::Error(e)) if e.starts_with(FEATURE_SET_FAILED)
        ));
        assert!(admin_only(
            "admin",
            &Action::SetFeature {
                id: "fan_out".into(),
                on: true
            }
        )
        .is_none());
        assert!(admin_only("read", &Action::DismissInbox(3)).is_none());
    }

    #[test]
    fn agentops_admin_only() {
        // 서버 머신에서 무엇이 돌지 정하는 것(자동 승인·프로필·스크립트·막을 목록)은 관리자만.
        for a in [
            Action::SetCardAutoApprove {
                card: "c".into(),
                on: Some(true),
            },
            Action::SetProjectAutoApprove {
                project: "p".into(),
                on: true,
            },
            Action::SaveProfile(Default::default()),
            Action::RemoveProfile("a".into()),
            Action::SaveScripts {
                project: "p".into(),
                setup: String::new(),
                run: String::new(),
            },
            Action::SetDenyList(None),
        ] {
            assert!(
                matches!(admin_only("act", &a), Some(Outcome::Error(_))),
                "{a:?}"
            );
            assert!(admin_only("admin", &a).is_none());
        }
        // 나머지는 휴대폰도 한다.
        for a in [
            Action::PauseCard {
                card: "c".into(),
                note: String::new(),
            },
            Action::StartRun("c".into()),
            Action::LoadAutoApprove,
            Action::LoadProfiles,
        ] {
            assert!(admin_only("act", &a).is_none(), "{a:?}");
        }
    }

    #[test]
    fn filetools_admin_only() {
        // 자동 정리 날수는 관리자만. 보고·지우기·첨부·기억은 휴대폰도 한다.
        assert!(matches!(
            admin_only("act", &Action::SetWorktreeAuto(Some(3))),
            Some(Outcome::Error(_))
        ));
        assert!(admin_only("admin", &Action::SetWorktreeAuto(None)).is_none());
        // 커밋하지 않은 변경까지 지우기도 관리자만.
        let force = Action::CleanWorktrees {
            paths: vec![],
            force: true,
        };
        assert!(matches!(admin_only("act", &force), Some(Outcome::Error(_))));
        assert!(admin_only("admin", &force).is_none());
        for a in [
            Action::LoadWorktrees,
            Action::CleanWorktrees {
                paths: vec![],
                force: false,
            },
            Action::LoadDir {
                card: "c".into(),
                dir: String::new(),
            },
            Action::SaveMemory {
                bot: "worker".into(),
                file: "MEMORY.md".into(),
                text: String::new(),
            },
        ] {
            assert!(admin_only("act", &a).is_none(), "{a:?}");
        }
    }
}
