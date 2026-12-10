//! 앱 상태: GPUI `Workspace`의 필드를 nsh 시그널로 옮긴 것.
//!
//! `AppState`는 시그널 묶음이라 `Copy`다. 루트에서 한 번 만들어 `provide_context`로 내려 주고,
//! 화면은 만들 때 `st()`로 받아 클로저에 그대로 옮겨 담는다(이벤트 처리기 안에서는
//! `use_context`를 부르지 않는다).
//!
//! 서버 쪽 일은 `Action`으로 보내고, 결과(`Outcome`)와 스냅숏 변화는 `bridge`가
//! 엔진 스레드로 넘겨 `apply_outcome`·`on_snapshot`이 시그널에 반영한다.

use jc_client_core::ade::{BestOfRun, CheckpointInfo, CiReport, DiffNote, GitStatus};
use jc_client_core::agentops::{AutoApprove, CardOps, Profile, Scripts};
use jc_client_core::board::{
    AgentInfo, Automation, BoardSnapshot, BotInfo, CardDetail, CardMeta, ConnectorInfo,
    ContextFile, DeviceInfo, EventRow, IntakeItem, MailThread, PairingOffer,
};
use jc_client_core::controller::{Action, FEATURE_SET_FAILED, Outcome};
use jc_client_core::prefs;
use jc_client_core::view_model::{self as vm, InboxItem};
use jc_proto::features::{FeatureSet, ids};
use nsh_core::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Orchestrator,
    Inbox,
    Board,
    Settings,
}

impl Nav {
    pub fn key(self) -> &'static str {
        match self {
            Nav::Orchestrator => "orchestrator",
            Nav::Inbox => "inbox",
            Nav::Board => "board",
            Nav::Settings => "settings",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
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
    /// 테마·강조색·촘촘함·글자 크기·모서리(이 기기에만 둔다).
    Appearance,
    Connectors,
    /// 짝지은 휴대폰과 짝짓기 QR(관리자).
    Devices,
    Agents,
    /// 기능 깃발(하나씩 켜는 선택 기능).
    Features,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardTab {
    Thread,
    Changes,
    Goal,
    /// 워크트리 파일 보기(`file_browser` 깃발이 켜져 있을 때만 보인다).
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    NewProject,
    NewCard,
    /// ⌘J: 어디서든 오케스트레이터에게 한마디.
    QuickAsk,
    /// ⌘K: 찾기와 명령.
    Palette,
    /// 프로젝트 맥락 파일(`project_context` 깃발): 목록·보기·고치기·새 파일.
    Context,
    /// 자동 실행(`automations` 깃발): 일정·조건 목록과 고치기.
    Automations,
    /// 다른 프로젝트 오케스트레이터의 메시지(`coordinator_mail` 깃발): 읽기 전용 실.
    Mail,
    /// 열린 이슈에서 카드 만들기(`issue_import` 깃발).
    Issues,
    /// 토큰·비용·시간(`usage_meter` 깃발).
    Usage,
}

/// 잠깐 떴다 사라지는 알림.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
}

/// 워크트리형 탭 줄에 남기는 최근 카드 수.
pub const MAX_TABS: usize = 8;

/// 토스트가 떠 있는 시간.
pub const TOAST_MS: u64 = 5000;

/// 앱이 시작할 때 정해지는 것(바뀌지 않음).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackendInfo {
    /// 사이드바 아래에 보이는 설명("로컬 백엔드 · ~/jadecode" 등).
    pub label: String,
    /// 이 프로세스 안에서 띄운 로컬 백엔드인가.
    pub embedded: bool,
    /// 휴대폰처럼 짝지어 저장한 토큰으로 붙었는가(설정에 "짝 끊기"가 보인다).
    pub paired: bool,
    /// 로컬 백엔드가 휴대폰을 받으려고 함께 연 TCP 주소(설정 › 기기).
    pub listening: Option<String>,
}

/// 화면 상태. 모든 필드가 시그널이라 복사해서 클로저에 담는다.
#[derive(Clone, Copy)]
pub struct AppState {
    pub snap: Signal<Arc<BoardSnapshot>>,
    pub connected: Signal<bool>,
    pub backend: Signal<BackendInfo>,
    tx: Signal<Option<mpsc::Sender<Action>>>,

    pub nav: Signal<Nav>,
    pub side: Signal<Side>,
    /// 패널이 새로 열릴 때마다 오른다(밀려 들어오는 움직임의 키).
    pub side_epoch: Signal<u64>,
    pub settings_tab: Signal<SettingsTab>,
    pub card_tab: Signal<CardTab>,
    /// 보드에서 사람을 기다리는 카드만 보기.
    pub only_waiting: Signal<bool>,
    /// 리뷰어·리서처 같은 추가 봇을 쓰는가(설정).
    pub extra_bots: Signal<bool>,
    /// 보드·오케스트레이터가 보는 프로젝트. 보드에서 None이면 모든 프로젝트.
    pub project: Signal<Option<String>>,
    pub selected_card: Signal<Option<String>>,

    pub details: Signal<HashMap<String, CardDetail>>,
    /// 쓰다 만 글(키: `orch:<프로젝트>`, `card:<카드 경로>`, `intake:<id>`). 화면·프로젝트·카드를
    /// 옮겨도 남는다(GPUI는 입력칸 하나를 계속 썼다). 아무도 구독하지 않는 보관함이다.
    drafts: Signal<HashMap<String, String>>,
    pub histories: Signal<HashMap<String, Vec<EventRow>>>,
    pub diffs: Signal<HashMap<String, String>>,
    pub agents: Signal<Vec<AgentInfo>>,
    pub bots: Signal<Vec<BotInfo>>,
    pub intake: Signal<Vec<IntakeItem>>,
    pub connectors: Signal<Vec<ConnectorInfo>>,
    /// 짝지은 기기(관리자 연결에서만 채워진다).
    pub devices: Signal<Vec<DeviceInfo>>,
    /// 방금 만든 짝짓기 코드(QR로 보인다).
    pub pairing: Signal<Option<PairingOffer>>,
    /// 이름을 고치는 중인 기기 id.
    pub renaming: Signal<Option<String>>,
    /// 연결 설정에서 고른 프로젝트.
    pub conn_project: Signal<Option<String>>,

    /// 새 판이 있으면 그 태그.
    pub update_available: Signal<Option<String>>,
    pub updating: Signal<bool>,
    /// 새 카드·워커에 쓸 에이전트(없으면 서버 기본값).
    pub agent_choice: Signal<Option<String>>,
    pub modal: Signal<Option<Modal>>,
    /// 모달이 열릴 때마다 오른다.
    pub modal_epoch: Signal<u64>,
    /// 새 카드를 만들자마자 워커를 붙이는가.
    pub new_card_start: Signal<bool>,
    pub toast: Signal<Option<Toast>>,

    /// 펼친 도구 호출 묶음(첫 seq).
    pub open_tools: Signal<HashSet<u64>>,
    /// 카드 대화에서 말을 받을 봇(없으면 첫 봇).
    pub talk_to: Signal<Option<String>>,
    /// "봇 부르기" 메뉴를 열었는가.
    pub bot_menu: Signal<bool>,
    /// 확인 요청 목록에서 고른 줄.
    pub inbox_sel: Signal<usize>,
    /// 명령 팔레트에서 고른 줄.
    pub palette_sel: Signal<usize>,
    /// 컴포저에 포커스를 달라는 요청(오를 때마다 해당 화면이 포커스를 옮긴다).
    pub focus_composer: Signal<u64>,
    /// 사람이 말을 보낼 때마다 오른다. 대화 목록이 이걸 보고 맨 아래(새 말)로 내려간다.
    pub chat_to_end: Signal<u64>,

    pub start_screen: Signal<prefs::StartScreen>,
    /// 기다리는 일이 있으면 시작 화면보다 확인 요청을 먼저 연다.
    pub inbox_first: Signal<bool>,
    /// 확인 요청을 데스크톱 알림으로 알린다.
    pub notify_inbox: Signal<bool>,
    /// 카드가 끝나면 알린다.
    pub notify_done: Signal<bool>,
    /// 기능 깃발(서버가 가진 값). 읽을 때는 [`AppState::feature`]를 쓴다.
    pub features: Signal<FeatureSet>,
    /// 최근에 연 카드(워크트리형 배치의 탭 줄, 앞이 먼저 연 것). 기본 배치는 읽지 않는다.
    pub open_tabs: Signal<Vec<String>>,
    /// 고정한 카드(워크트리형 사이드바에서 맨 위). 이 기기의 설정 파일에 둔다.
    pub pinned: Signal<Vec<String>>,
    /// 워크트리형 사이드바의 카드 거르기 글.
    pub card_filter: Signal<String>,
    /// 카드로 건너뛰기(워크트리형 ⌘J) 요청. 오를 때마다 거르기 칸이 포커스를 잡는다.
    pub jump: Signal<u64>,
    /// 프로젝트 맥락 파일 목록(프로젝트 → 파일들). `project_context` 깃발이 켜져 있을 때만 채운다.
    pub contexts: Signal<HashMap<String, Vec<ContextFile>>>,
    /// 읽어 온 맥락 파일 글(키: `<프로젝트>/<파일>`).
    pub context_docs: Signal<HashMap<String, String>>,
    /// 맥락 창에서 고른 파일(None이면 새 파일 쓰기).
    pub context_sel: Signal<Option<String>>,
    /// 하위 카드 짝(자식 → 부모). `fan_out` 깃발이 켜져 있을 때만 채운다.
    pub links: Signal<HashMap<String, String>>,
    /// 카드의 담당자·PR과 "나". `task_owners`·`pr_links` 깃발이 켜져 있을 때만 채운다.
    pub card_meta: Signal<CardMeta>,
    /// 보드에서 내가 맡은 카드만 본다(`task_owners`).
    pub mine_only: Signal<bool>,
    /// 자동 실행 규칙(프로젝트 → 규칙들). 자동 실행 창을 열 때 읽는다.
    pub automations: Signal<HashMap<String, Vec<Automation>>>,
    /// 다른 프로젝트와 주고받은 메시지 실(프로젝트 → 실들).
    pub mail: Signal<HashMap<String, Vec<MailThread>>>,
    /// 메시지 창에서 고른 상대 프로젝트.
    pub mail_sel: Signal<Option<String>>,
    /// 변경 줄 메모(카드 → 아직 보내지 않은 메모). `diff_notes` 깃발이 켜져 있을 때만 채운다.
    pub diff_notes: Signal<HashMap<String, Vec<DiffNote>>>,
    /// 카드 워크트리의 git 상태(`git_actions`).
    pub git: Signal<HashMap<String, GitStatus>>,
    /// 서버가 준 커밋 메시지 초안(카드 → (번호, 글)). 번호가 오르면 커밋 칸이 받아 쓴다.
    pub commit_draft: Signal<HashMap<String, (u64, String)>>,
    /// 카드 PR의 검사·리뷰(`ci_feedback`). 본 적 없으면 없다.
    pub ci: Signal<HashMap<String, CiReport>>,
    /// 카드의 체크포인트(`checkpoints`, 새것이 앞).
    pub checkpoints: Signal<HashMap<String, Vec<CheckpointInfo>>>,
    /// 여러 에이전트 비교(`best_of_n`). 읽었는데 없으면 `None`.
    pub bestof: Signal<HashMap<String, Option<BestOfRun>>>,
    /// 카드의 봇·일시정지·자동 승인·실행 상태(`agentops`, 켜진 깃발의 것만 차 있다).
    pub card_ops: Signal<HashMap<String, CardOps>>,
    /// 실행 프로필(`launch_profiles`). 읽기 전이면 `None`.
    pub profiles: Signal<Option<Vec<Profile>>>,
    /// 자동 승인 설정 전부(`auto_approve`). 설정 탭에서 읽는다.
    pub auto_cfg: Signal<Option<AutoApprove>>,
    /// 프로젝트의 준비·실행 스크립트(`run_scripts`).
    pub scripts: Signal<HashMap<String, Scripts>>,
    /// 카드의 실행 로그(받은 것만).
    pub run_logs: Signal<HashMap<String, crate::agentops::RunLogBuf>>,

    // 화면에 보이지 않는 장부(untracked로만 읽는다).
    seen_version: Signal<u64>,
    last_intake_seq: Signal<u64>,
    /// 이미 알린 확인 요청(seq). None이면 아직 첫 스냅숏 전이다.
    notified: Signal<Option<HashSet<u64>>>,
    last_done_seq: Signal<u64>,
    toast_seq: Signal<u64>,
    /// 마지막으로 반영한 `features.changed`의 seq.
    features_seq: Signal<u64>,
    /// 하위 카드 짝을 마지막으로 다시 읽게 한 이벤트의 seq.
    links_seq: Signal<u64>,
    /// 체크포인트·비교·git·CI를 마지막으로 다시 읽게 한 이벤트의 seq.
    pub(crate) ade_seq: Signal<u64>,
    /// 메모 번호.
    pub(crate) note_seq: Signal<u64>,
    /// 카드의 봇·실행 상태를 마지막으로 다시 읽게 한 이벤트의 seq(`agentops`).
    pub(crate) ops_seq: Signal<u64>,
    /// 파일 보기·첨부·워크트리 정리·봇 기억(`filetools`, 켜진 깃발의 것만 차 있다).
    pub files: crate::filetools::FileSignals,
    /// 원본 출력·사용량·키보드 탐색·나란히 보기·이슈(`insight`, 켜진 깃발의 것만 차 있다).
    pub insight: crate::insight::InsightSignals,
    /// 담당자·PR·자동 실행·메시지를 마지막으로 다시 읽게 한 이벤트의 seq.
    team_seq: Signal<u64>,
}

fn never<T: 'static>(v: T) -> Signal<T> {
    signal_with(v, SignalEquals::Never)
}

/// 루트가 내려 준 앱 상태.
pub fn st() -> AppState {
    use_context::<AppState>().expect("AppState는 루트에서 provide_context로 내려 준다")
}

impl AppState {
    /// 첫 스냅숏과 설정값으로 상태를 만든다. 엔진 스레드에서(컴포넌트 안에서) 부른다.
    pub fn new(
        snap0: Arc<BoardSnapshot>,
        tx: Option<mpsc::Sender<Action>>,
        backend: BackendInfo,
    ) -> Self {
        let start_screen = prefs::load_start_screen();
        let inbox_first = prefs::get_bool("inbox_first", true);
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
        let last_done_seq = snap0.head_seq;
        let snap0_head = snap0.head_seq;
        let (features_seq, features0) = vm::latest_features(&snap0).unwrap_or_default();

        let s = Self {
            snap: never(snap0),
            connected: signal(true),
            backend: signal(backend),
            tx: never(tx),
            nav: signal(nav),
            side: signal(Side::None),
            side_epoch: signal(0),
            settings_tab: signal(SettingsTab::General),
            card_tab: signal(CardTab::Thread),
            only_waiting: signal(false),
            extra_bots: signal(prefs::load_extra_bots()),
            project: signal(project.clone()),
            selected_card: signal(None),
            details: never(HashMap::new()),
            drafts: never(HashMap::new()),
            histories: never(HashMap::new()),
            diffs: signal(HashMap::new()),
            agents: never(vec![]),
            bots: never(vec![]),
            intake: never(vec![]),
            connectors: never(vec![]),
            devices: never(vec![]),
            pairing: signal(None),
            renaming: signal(None),
            conn_project: signal(None),
            update_available: signal(None),
            updating: signal(false),
            agent_choice: signal(None),
            modal: signal(None),
            modal_epoch: signal(0),
            new_card_start: signal(true),
            toast: signal(None),
            open_tools: signal(HashSet::new()),
            talk_to: signal(None),
            bot_menu: signal(false),
            inbox_sel: signal(0),
            palette_sel: signal(0),
            focus_composer: signal(0),
            chat_to_end: signal(0),
            start_screen: signal(start_screen),
            inbox_first: signal(inbox_first),
            notify_inbox: signal(prefs::get_bool("notify_inbox", true)),
            notify_done: signal(prefs::get_bool("notify_done", false)),
            features: signal(features0),
            open_tabs: signal(vec![]),
            pinned: signal(prefs::load_pins()),
            card_filter: signal(String::new()),
            jump: signal(0),
            contexts: never(HashMap::new()),
            context_docs: never(HashMap::new()),
            context_sel: signal(None),
            links: never(HashMap::new()),
            card_meta: never(CardMeta::default()),
            mine_only: signal(false),
            automations: never(HashMap::new()),
            mail: never(HashMap::new()),
            mail_sel: signal(None),
            diff_notes: signal(HashMap::new()),
            git: never(HashMap::new()),
            commit_draft: never(HashMap::new()),
            ci: never(HashMap::new()),
            checkpoints: never(HashMap::new()),
            bestof: never(HashMap::new()),
            card_ops: never(HashMap::new()),
            profiles: never(None),
            auto_cfg: never(None),
            scripts: never(HashMap::new()),
            run_logs: never(HashMap::new()),
            ops_seq: signal(snap0_head),
            files: crate::filetools::FileSignals::new(snap0_head),
            insight: crate::insight::InsightSignals::new(snap0_head),
            ade_seq: signal(snap0_head),
            note_seq: signal(0),
            seen_version: signal(0),
            last_intake_seq: signal(0),
            notified: signal(None),
            last_done_seq: signal(last_done_seq),
            toast_seq: signal(0),
            features_seq: signal(features_seq),
            links_seq: signal(snap0_head),
            team_seq: signal(snap0_head),
        };
        s.send(Action::LoadAgents);
        s.send(Action::LoadIntake);
        s.send(Action::LoadConnectors);
        s.send(Action::LoadFeatures);
        s.insight_started();
        if !jc_proto::version::is_dev_build() {
            s.send(Action::CheckUpdate(false));
        }
        if let Some(p) = &project {
            s.load_orchestrator(p);
        }
        s
    }

    /// 지금 스냅숏(구독하며 읽는다).
    pub fn snapshot(&self) -> Arc<BoardSnapshot> {
        self.snap.get()
    }

    fn snap_now(&self) -> Arc<BoardSnapshot> {
        self.snap.get_untracked()
    }

    /// 관리자 연결인가(구독하며 읽는다). 짝지은 휴대폰·원격 TCP는 아니다: 커넥터·새 프로젝트를 숨긴다.
    pub fn is_admin(&self) -> bool {
        self.snap.with(|x| x.is_admin())
    }

    /// 기능 깃발이 켜져 있는가(구독하며 읽는다: 화면 어디서든 `when(move || s.feature(ids::X), ..)`).
    /// 모르는 이름은 꺼짐이다. 이름은 `jc_proto::features::ids`의 상수를 쓴다.
    pub fn feature(&self, id: &str) -> bool {
        self.features.with(|f| f.on(id))
    }

    /// 기능 깃발을 켜거나 끈다. 화면에는 바로 반영하고 서버에 보낸다(관리자). 서버가
    /// 거절하면 값을 다시 읽어 되돌린다.
    pub fn set_feature(&self, id: &str, on: bool) {
        if !jc_proto::features::is_known(id) || self.features.with_untracked(|f| f.on(id)) == on {
            return;
        }
        self.features.update(|f| {
            f.set(id, on);
        });
        self.send(Action::SetFeature {
            id: id.to_string(),
            on,
        });
    }

    /// 서버 쪽 동작을 보낸다. 연결이 없으면(시험) 버린다.
    pub fn send(&self, a: Action) {
        self.tx.with_untracked(|tx| {
            if let Some(tx) = tx {
                let _ = tx.send(a);
            }
        });
    }

    /// 토스트를 띄운다. 내리는 것은 셸의 효과가 `TOAST_MS` 뒤에 한다.
    pub fn toast(&self, msg: impl Into<String>, error: bool) {
        let id = self.toast_seq.get_untracked() + 1;
        self.toast_seq.set(id);
        self.toast.set(Some(Toast {
            id,
            text: msg.into(),
            error,
        }));
    }

    // ---------- 옮겨 다니기 ----------

    /// 화면을 옮긴다. 마지막 화면을 기억한다(시작 화면이 "마지막 화면"일 때 쓴다).
    pub fn go(&self, nav: Nav) {
        crate::shell::close_drawer();
        if self.nav.get_untracked() != nav {
            prefs::set_str("last_screen", nav.key());
        }
        batch(|| {
            self.nav.set(nav);
            self.modal.set(None);
            match nav {
                Nav::Orchestrator => {
                    if self.project.get_untracked().is_none() {
                        self.project
                            .set(self.snap_now().projects.first().map(|p| p.slug.clone()));
                    }
                    if let Some(p) = self.project.get_untracked() {
                        self.load_orchestrator(&p);
                    }
                    self.request_composer_focus();
                }
                Nav::Inbox => self.inbox_sel.set(0),
                Nav::Board => {}
                Nav::Settings => {
                    self.send(Action::LoadConnectors);
                    self.send(Action::LoadAgents);
                }
            }
        });
    }

    pub fn request_composer_focus(&self) {
        self.focus_composer.update(|n| *n += 1);
    }

    pub fn load_orchestrator(&self, project: &str) {
        self.send(Action::LoadHistory {
            key: format!("orch/{project}"),
            topics: vm::orchestrator_topics(project),
            limit: 1000,
        });
    }

    pub fn current_or_first_project(&self) -> Option<String> {
        self.project
            .get_untracked()
            .or_else(|| self.snap_now().projects.first().map(|p| p.slug.clone()))
    }

    /// 보드가 보는 프로젝트를 바꾼다(None이면 모든 프로젝트).
    pub fn set_project(&self, p: Option<String>) {
        if let Some(p) = &p {
            prefs::set_str("last_project", p);
            self.load_orchestrator(p);
        }
        self.project.set(p);
    }

    pub fn open_card(&self, path: String) {
        let topic = vm::card_topic(&path);
        self.send(Action::LoadCard(path.clone()));
        self.send(Action::LoadHistory {
            key: topic.clone(),
            topics: vec![topic],
            limit: 600,
        });
        if self.card_tab.get_untracked() == CardTab::Changes {
            self.send(Action::LoadDiff(path.clone()));
            self.load_changes_extras(&path);
        }
        batch(|| {
            if self.side.get_untracked() != Side::Card
                || self.selected_card.get_untracked().as_deref() != Some(&path)
            {
                self.side_epoch.update(|n| *n += 1);
            }
            if !self.open_tabs.with_untracked(|t| t.contains(&path)) {
                self.open_tabs.update(|t| {
                    t.push(path.clone());
                    if t.len() > MAX_TABS {
                        t.remove(0);
                    }
                });
            }
            self.selected_card.set(Some(path));
            self.side.set(Side::Card);
            self.nav.set(Nav::Board);
            self.modal.set(None);
        });
    }

    /// 워크트리형 탭 하나를 닫는다. 보던 카드였으면 옆 탭(없으면 보드)으로 간다.
    pub fn close_tab(&self, path: &str) {
        let tabs = self.open_tabs.get_untracked();
        let Some(i) = tabs.iter().position(|t| t == path) else {
            return;
        };
        let next = tabs
            .get(i + 1)
            .or_else(|| i.checked_sub(1).and_then(|j| tabs.get(j)))
            .cloned();
        self.open_tabs.update(|t| {
            t.remove(i);
        });
        if self.selected_card.get_untracked().as_deref() == Some(path) {
            match next {
                Some(p) => self.open_card(p),
                None => self.close_side(),
            }
        }
    }

    /// 카드를 고정하거나 푼다(설정 파일에 남는다).
    pub fn toggle_pin(&self, path: &str) {
        self.pinned
            .update(|p| match p.iter().position(|x| x == path) {
                Some(i) => {
                    p.remove(i);
                }
                None => p.push(path.to_string()),
            });
        prefs::save_pins(&self.pinned.get_untracked());
    }

    /// 카드로 건너뛰기(워크트리형): 거르기 칸에 포커스를 달라고 한다.
    pub fn request_jump(&self) {
        self.jump.update(|n| *n += 1);
    }

    /// 들어온 일 하나를 오른쪽 칸에 연다.
    pub fn open_intake(&self, id: String) {
        batch(|| {
            if self.side.get_untracked() != Side::Intake(id.clone()) {
                self.side_epoch.update(|n| *n += 1);
            }
            self.nav.set(Nav::Board);
            self.selected_card.set(None);
            self.side.set(Side::Intake(id));
        });
    }

    /// `key`의 쓰다 만 글을 담은 입력 시그널. 바뀔 때마다 보관함에 적고, 비우면(보냄) 지운다.
    /// 컴포넌트 안에서 부른다.
    pub fn draft(&self, key: String) -> Signal<String> {
        let drafts = self.drafts;
        let start = drafts.with_untracked(|d| d.get(&key).cloned().unwrap_or_default());
        let draft = signal(start);
        effect(move || {
            let t = draft.get();
            let same =
                drafts.with_untracked(|d| d.get(&key).map(String::as_str) == Some(t.as_str()));
            if same || (t.is_empty() && drafts.with_untracked(|d| !d.contains_key(&key))) {
                return;
            }
            drafts.update(|d| {
                if t.is_empty() {
                    d.remove(&key);
                } else {
                    d.insert(key.clone(), t);
                }
            });
        });
        draft
    }

    pub fn close_side(&self) {
        batch(|| {
            self.selected_card.set(None);
            self.side.set(Side::None);
        });
    }

    pub fn set_card_tab(&self, tab: CardTab) {
        self.card_tab.set(tab);
        if tab == CardTab::Changes
            && let Some(c) = self.selected_card.get_untracked()
        {
            self.send(Action::LoadDiff(c.clone()));
            self.load_changes_extras(&c);
        }
    }

    pub fn open_modal(&self, m: Modal) {
        let m = if matches!(m, Modal::NewCard | Modal::QuickAsk)
            && self.snap_now().projects.is_empty()
        {
            Modal::NewProject
        } else {
            m
        };
        if m == Modal::Context {
            match self.current_or_first_project() {
                Some(p) => self.send(Action::LoadContext(p)),
                None => return,
            }
        }
        if m == Modal::Automations {
            match self.current_or_first_project() {
                Some(p) => self.send(Action::LoadAutomations(p)),
                None => return,
            }
        }
        if m == Modal::Mail {
            match self.current_or_first_project() {
                Some(p) => self.send(Action::LoadMail(p)),
                None => return,
            }
        }
        if m == Modal::Issues {
            match self.current_or_first_project() {
                Some(p) if self.features.with_untracked(|f| f.on(ids::ISSUE_IMPORT)) => {
                    self.open_issues(p)
                }
                _ => return,
            }
        }
        if m == Modal::Usage {
            if !self.features.with_untracked(|f| f.on(ids::USAGE_METER)) {
                return;
            }
            self.send(Action::LoadUsage);
        }
        batch(|| {
            if m == Modal::Palette {
                self.palette_sel.set(0);
            }
            self.modal.set(Some(m));
            self.modal_epoch.update(|n| *n += 1);
        });
    }

    /// 같은 모달이 열려 있으면 닫고, 아니면 연다(⌘J·⌘K).
    pub fn toggle_modal(&self, m: Modal) {
        if self.modal.get_untracked() == Some(m) {
            self.close_modal();
        } else {
            self.open_modal(m);
        }
    }

    pub fn close_modal(&self) {
        self.modal.set(None);
    }

    /// Esc: 모달 → 오른쪽 칸 순서로 닫는다.
    pub fn escape(&self) {
        if self.modal.get_untracked().is_some() {
            self.close_modal();
        } else if self.side.get_untracked() != Side::None {
            self.close_side();
        }
    }

    pub fn toggle_waiting(&self) {
        self.only_waiting.update(|w| *w = !*w);
        self.go(Nav::Board);
    }

    /// ⌘R.
    pub fn refresh(&self) {
        self.send(Action::LoadAgents);
        self.send(Action::LoadIntake);
        if let Some(c) = self.selected_card.get_untracked() {
            self.open_card(c);
        }
        if let Some(p) = self.project.get_untracked() {
            self.load_orchestrator(&p);
        }
        self.toast("새로 고쳤습니다", false);
    }

    /// ⌘L: 지금 화면의 입력칸으로.
    pub fn focus_composer_here(&self) {
        if self.nav.get_untracked() != Nav::Orchestrator
            && self.selected_card.get_untracked().is_some()
        {
            self.card_tab.set(CardTab::Thread);
        }
        self.request_composer_focus();
    }

    pub fn check_update(&self) {
        self.send(Action::CheckUpdate(true));
        self.toast("업데이트를 확인하는 중…", false);
    }

    pub fn about(&self) {
        let label = self.backend.with_untracked(|b| b.label.clone());
        self.toast(
            format!("jadecode {} · {label}", jc_proto::version::VERSION),
            false,
        );
    }

    // ---------- 대화 ----------

    /// 카드 대화 이벤트(이력 + 실시간). 구독하며 읽는다.
    pub fn card_events(&self, card: &str) -> Vec<EventRow> {
        let topic = vm::card_topic(card);
        let snap = self.snap.get();
        self.histories.with(|h| {
            let hist = h.get(&topic).map(|v| v.as_slice()).unwrap_or(&[]);
            vm::thread(hist, &snap.recent, &topic, false)
        })
    }

    /// 오케스트레이터 대화 이벤트. 구독하며 읽는다.
    pub fn orch_events(&self, project: &str) -> Vec<EventRow> {
        let snap = self.snap.get();
        self.histories.with(|h| {
            let hist = h
                .get(&format!("orch/{project}"))
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            vm::thread_topics(hist, &snap.recent, &vm::orchestrator_topics(project))
        })
    }

    /// 카드 대화에서 말을 받을 봇과, 떠 있으면 그 인스턴스.
    /// 고른 봇 → 첫 참여 봇 → 워커 순서로 정한다.
    pub fn talk_target(&self, card: &str) -> (String, Option<String>) {
        let snap = self.snap_now();
        let events = untracked(|| self.card_events(card));
        let members = vm::card_members(&events, &snap.instances, card);
        let bot = self
            .talk_to
            .get_untracked()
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
    pub fn say_to_card(&self, card: &str, bot: Option<String>, text: String) {
        let snap = self.snap_now();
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
                    agent: self.agent_choice.get_untracked(),
                    then_send: Some(text),
                });
                self.toast(format!("{name}를 깨워 말을 전합니다"), false);
            }
        }
    }

    /// 카드 패널 컴포저에서 보낸 말.
    pub fn send_from_composer(&self, text: String) {
        if let Some(card) = self.selected_card.get_untracked() {
            self.chat_to_end.update(|n| *n += 1);
            self.say_to_card(&card, None, text);
        }
    }

    pub fn send_to_orchestrator(&self, text: String) {
        let Some(project) = self.current_or_first_project() else {
            self.toast("먼저 프로젝트를 만드세요", true);
            return;
        };
        if self.project.get_untracked().is_none() {
            self.set_project(Some(project.clone()));
        }
        self.chat_to_end.update(|n| *n += 1);
        self.send(Action::SendOrchestrator { project, text });
    }

    // ---------- 확인 요청 ----------

    /// 확인 요청(질문)에 답한다. 서버(`inbox.answer`)가 물은 봇을 찾아(쉬고 있으면 깨워) 전하고
    /// `reply_to`를 단 사람 말을 남긴다. 그래서 휴대폰·다른 창에서도 같은 질문이 닫힌다.
    /// 결과 알림은 컨트롤러가 띄운다.
    pub fn answer(&self, e: &EventRow, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.send(Action::AnswerInbox {
            reply_to: e.seq,
            text,
        });
    }

    /// 답하지 않고 질문을 닫는다.
    pub fn dismiss(&self, seq: u64) {
        self.send(Action::DismissInbox(seq));
    }

    /// 확인 요청 목록(오래 기다린 순). 구독하며 읽는다.
    pub fn inbox_items(&self) -> Vec<InboxItem> {
        let mut v = vm::inbox(&self.snap.get());
        v.sort_by_key(|i| i.event().seq);
        v
    }

    pub fn inbox_move(&self, d: i64) {
        let n = untracked(|| self.inbox_items()).len();
        if n == 0 {
            return;
        }
        let cur = self.inbox_sel.get_untracked() as i64;
        self.inbox_sel
            .set((cur + d).clamp(0, n as i64 - 1) as usize);
    }

    pub fn answer_selected(&self, text: String) {
        let items = untracked(|| self.inbox_items());
        let Some(it) = items.get(self.inbox_sel.get_untracked()).cloned() else {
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
            InboxItem::Question(e) => self.answer(&e, text),
        }
    }

    pub fn resolve_selected(&self, allow: bool) {
        let items = untracked(|| self.inbox_items());
        if let Some(InboxItem::Permission(e)) = items.get(self.inbox_sel.get_untracked()) {
            self.resolve(e.seq, allow);
        }
    }

    pub fn resolve(&self, seq: u64, allow: bool) {
        self.send(Action::ResolvePermission { seq, allow });
        self.toast(
            if allow {
                "승인했습니다"
            } else {
                "거절했습니다"
            },
            false,
        );
    }

    // ---------- 수집함·연결·폼 ----------

    pub fn add_memo(&self, text: String) {
        let Some(project) = self.current_or_first_project() else {
            self.toast("먼저 프로젝트를 만드세요", true);
            return;
        };
        self.send(Action::AddMemo { project, text });
    }

    /// 열린 들어온 일에 회신한다.
    pub fn send_reply(&self, text: String) {
        let Side::Intake(id) = self.side.get_untracked() else {
            return;
        };
        self.send(Action::Reply { id, text });
        self.close_side();
    }

    /// Slack 연결을 저장한다. 성공하면 true(입력칸을 비운다).
    pub fn save_slack(&self, token: &str, team: &str, channel: &str) -> bool {
        let Some(project) = self
            .conn_project
            .get_untracked()
            .or_else(|| self.current_or_first_project())
        else {
            self.toast("먼저 프로젝트를 만드세요", true);
            return false;
        };
        if token.trim().is_empty() || channel.trim().is_empty() {
            self.toast("봇 토큰과 채널 ID를 넣으세요", true);
            return false;
        }
        let name = format!("slack-{}", channel.trim().to_lowercase());
        self.send(Action::SaveConnector {
            name,
            project,
            preset: "slack".into(),
            fields: serde_json::json!({"token": token.trim(), "team_id": team.trim(), "channel_id": channel.trim()}),
        });
        self.send(Action::LoadConnectors);
        self.toast(
            "연결을 저장하고 처음 동기화하는 중입니다 (npx가 처음 받는 데 시간이 걸릴 수 있습니다)",
            false,
        );
        true
    }

    /// 새 프로젝트 폼. 성공하면 true(폼을 비우고 닫는다).
    pub fn submit_project(&self, name: &str, repo: &str) -> bool {
        if name.trim().is_empty() {
            return false;
        }
        if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
            self.toast(
                "프로젝트 이름에는 영문이나 숫자가 하나 이상 있어야 합니다",
                true,
            );
            return false;
        }
        self.send(Action::AddProject {
            name: name.trim().to_string(),
            repo: repo.trim().to_string(),
        });
        self.close_modal();
        true
    }

    /// 새 카드 폼. 성공하면 true.
    pub fn submit_card(&self, title: &str, body: &str) -> bool {
        if title.trim().is_empty() {
            return false;
        }
        let Some(project) = self.current_or_first_project() else {
            self.open_modal(Modal::NewProject);
            return false;
        };
        self.send(Action::AddCard {
            project,
            title: title.trim().to_string(),
            body: body.trim().to_string(),
            start: self.new_card_start.get_untracked(),
            agent: self.agent_choice.get_untracked(),
        });
        self.close_modal();
        true
    }

    // ---------- 백그라운드 결과 반영 ----------

    /// `Outcome` 하나를 반영한다(GPUI `pump`의 앞부분).
    pub fn apply_outcome(&self, o: Outcome) {
        match o {
            Outcome::Info(m) => {
                if self.updating.get_untracked() && m.starts_with("업데이트") {
                    self.updating.set(false);
                    self.update_available.set(None);
                }
                self.toast(m, false)
            }
            Outcome::Error(m) => {
                if m.starts_with("업데이트") {
                    self.updating.set(false);
                }
                if m.starts_with(FEATURE_SET_FAILED) {
                    self.send(Action::LoadFeatures);
                }
                self.toast(m, true)
            }
            Outcome::OpenUrl(url) => {
                // 휴대폰은 Chrome, 데스크톱은 기본 브라우저. 입장권은 한 번만 쓰인다.
                drop(nsh_core::element::open_url(url));
                self.toast("브라우저에서 미리보기를 엽니다", false);
            }
            Outcome::Card(d) => self.details.update(|m| {
                m.insert(d.path.clone(), d);
            }),
            Outcome::History { key, rows } => self.histories.update(|m| {
                m.insert(key, rows);
            }),
            Outcome::Diff { card, text } => self.diffs.update(|m| {
                m.insert(card, text);
            }),
            Outcome::ProjectAdded(slug) => {
                self.toast(format!("프로젝트 {slug}를 만들었습니다"), false);
                self.load_orchestrator(&slug);
                self.project.set(Some(slug));
            }
            Outcome::CardAdded(path) => {
                self.toast("카드를 만들었습니다", false);
                self.open_card(path);
            }
            Outcome::Agents(a, b) => batch(|| {
                self.agents.update(|x| *x = a);
                self.bots.set(b);
            }),
            Outcome::Intake(v) => self.intake.set(v),
            Outcome::Features(f) => self.features_arrived(f),
            Outcome::Context { project, files } => self.contexts.update(|m| {
                m.insert(project, files);
            }),
            Outcome::ContextDoc {
                project,
                name,
                text,
            } => self.context_docs.update(|m| {
                m.insert(format!("{project}/{name}"), text);
            }),
            Outcome::ContextSaved {
                project,
                name,
                text,
                files,
            } => {
                batch(|| {
                    self.context_docs.update(|m| {
                        m.insert(format!("{project}/{name}"), text);
                    });
                    self.contexts.update(|m| {
                        m.insert(project, files);
                    });
                    self.context_sel.set(Some(name.clone()));
                });
                self.toast(format!("{name}를 저장했습니다"), false);
            }
            Outcome::Links(v) => self.links.set(v.into_iter().collect()),
            Outcome::Split {
                parent: _,
                cards,
                links,
            } => {
                self.links.set(links.into_iter().collect());
                self.toast(format!("하위 카드 {}장을 만들었습니다", cards.len()), false);
            }
            Outcome::CardMeta { meta, note } => {
                self.card_meta.set(meta);
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Automations {
                project,
                rules,
                note,
            } => {
                self.automations.update(|m| {
                    m.insert(project, rules);
                });
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Mail {
                project,
                threads,
                note,
            } => {
                self.mail.update(|m| {
                    m.insert(project, threads);
                });
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            o @ (Outcome::NotesSent { .. }
            | Outcome::Git { .. }
            | Outcome::CommitDraft { .. }
            | Outcome::Ci { .. }
            | Outcome::Checkpoints { .. }
            | Outcome::BestOf { .. }) => self.apply_ade(o),
            o @ (Outcome::CardOps { .. }
            | Outcome::AutoApprove { .. }
            | Outcome::Profiles { .. }
            | Outcome::Scripts { .. }
            | Outcome::RunLog { .. }) => self.apply_ops(o),
            o @ (Outcome::FileDir { .. }
            | Outcome::FileBody { .. }
            | Outcome::Attached { .. }
            | Outcome::Worktrees { .. }
            | Outcome::Memory { .. }
            | Outcome::MemoryFile { .. }) => self.apply_files(o),
            o @ (Outcome::Raw { .. }
            | Outcome::Usage(_)
            | Outcome::Issues { .. }
            | Outcome::IssueCard { .. }) => self.apply_insight(o),
            Outcome::Connectors(v) => self.connectors.update(|x| *x = v),
            Outcome::Devices(v) => self.devices.update(|x| *x = v),
            Outcome::Pairing(p) => {
                self.pairing.set(Some(p));
                self.send(Action::LoadDevices);
            }
            Outcome::Update { latest, manual } => {
                if manual {
                    match &latest {
                        Some(t) => self.toast(format!("새 판 {t}이 있습니다"), false),
                        None => self.toast(
                            format!("최신 판입니다 ({})", jc_proto::version::VERSION),
                            false,
                        ),
                    }
                }
                self.update_available.set(latest);
            }
        }
    }

    /// 새 스냅숏을 반영한다(GPUI `pump`의 뒷부분). 알릴 것은 `notify`로 내보낸다.
    pub fn on_snapshot(
        &self,
        version: u64,
        snap: Arc<BoardSnapshot>,
        connected: bool,
        notify: &dyn Fn(&str, &str),
    ) {
        // 다시 붙었으면 그동안 바뀐 기능 깃발을 다시 읽는다.
        if connected && !self.connected.get_untracked() {
            self.send(Action::LoadFeatures);
        }
        if version == self.seen_version.get_untracked() {
            self.connected.set(connected);
            return;
        }
        self.seen_version.set(version);
        batch(|| {
            self.snap.set(snap.clone());
            self.connected.set(connected);
        });
        // 다른 기기(또는 이 앱)가 깃발을 바꾸면 `features.changed`로 따라간다.
        if let Some((seq, f)) = vm::latest_features(&snap)
            && seq > self.features_seq.get_untracked()
        {
            self.features_seq.set(seq);
            self.features_arrived(f);
        }
        // 하위 카드: 부모가 있는 카드가 생기거나 쪼개졌으면 짝을 다시 읽는다.
        if self.features.with_untracked(|f| f.on(ids::FAN_OUT)) {
            let last = self.links_seq.get_untracked();
            let newest = snap
                .recent
                .iter()
                .filter(|e| e.seq > last)
                .filter(|e| {
                    e.kind == "card.split"
                        || (e.kind == "card.created"
                            && e.body["parent"].as_str().is_some_and(|p| !p.is_empty()))
                })
                .map(|e| e.seq)
                .max();
            if let Some(n) = newest {
                self.links_seq.set(n);
                self.send(Action::LoadLinks);
            }
        }
        self.follow_team(&snap);
        self.follow_ade(&snap);
        self.follow_ops(&snap);
        self.follow_files(&snap);
        self.follow_insight(&snap);
        self.notify_new_inbox(&snap, notify);
        self.notify_finished(&snap, notify);
        // 수집함·카드 상태가 바뀌었으면 수집함을 다시 읽는다.
        let newest = snap
            .recent
            .iter()
            .filter(|e| e.kind.starts_with("intake.") || e.kind == "card.status_changed")
            .map(|e| e.seq)
            .max()
            .unwrap_or(0);
        let last = self.last_intake_seq.get_untracked();
        if newest > last {
            if last > 0 && self.notify_inbox.get_untracked() {
                let fresh = snap
                    .recent
                    .iter()
                    .filter(|e| e.seq > last && e.kind == "intake.received")
                    .count();
                if fresh > 0 {
                    notify("jadecode · 들어온 일", &format!("새로 들어온 일 {fresh}건"));
                }
            }
            self.last_intake_seq.set(newest);
            self.send(Action::LoadIntake);
        }
        let n = vm::inbox(&snap).len();
        if self.inbox_sel.get_untracked() >= n && n > 0 {
            self.inbox_sel.set(n - 1);
        }
    }

    /// 담당자·PR·자동 실행·메시지: 관련 이벤트가 새로 오면 그 목록을 다시 읽는다(깃발이 켜져 있을 때만).
    fn follow_team(&self, snap: &BoardSnapshot) {
        let last = self.team_seq.get_untracked();
        let fresh: Vec<&EventRow> = snap.recent.iter().filter(|e| e.seq > last).collect();
        let Some(top) = fresh.iter().map(|e| e.seq).max() else {
            return;
        };
        self.team_seq.set(top);
        let (owners, prs, autos, mail) = self.features.with_untracked(|f| {
            (
                f.on(ids::TASK_OWNERS),
                f.on(ids::PR_LINKS),
                f.on(ids::AUTOMATIONS),
                f.on(ids::COORDINATOR_MAIL),
            )
        });
        if (owners || prs)
            && fresh
                .iter()
                .any(|e| e.kind == "card.owner_changed" || e.kind == "card.pr_linked")
        {
            self.send(Action::LoadCardMeta);
        }
        let project_of = |e: &EventRow| e.topic.split('/').nth(1).map(String::from);
        if autos {
            let loaded = self
                .automations
                .with_untracked(|m| m.keys().cloned().collect::<Vec<_>>());
            let mut hit: Vec<String> = fresh
                .iter()
                .filter(|e| e.kind.starts_with("automation."))
                .filter_map(|e| project_of(e))
                .filter(|p| loaded.contains(p))
                .collect();
            hit.dedup();
            for p in hit {
                self.send(Action::LoadAutomations(p));
            }
        }
        if mail {
            let loaded = self
                .mail
                .with_untracked(|m| m.keys().cloned().collect::<Vec<_>>());
            let current = self.current_or_first_project();
            let mut hit: Vec<String> = fresh
                .iter()
                .filter(|e| e.kind.starts_with("mail.") && e.topic.ends_with("/mail"))
                .filter_map(|e| project_of(e))
                .filter(|p| loaded.contains(p) || current.as_ref() == Some(p))
                .collect();
            hit.dedup();
            for p in hit {
                self.send(Action::LoadMail(p));
            }
        }
    }

    /// 보드에 이 카드를 보이는가: "내 일"만 보기(`task_owners`)가 켜져 있으면 내가 맡은 카드만.
    pub fn card_visible(&self, path: &str) -> bool {
        if !self.mine_only.get() || !self.feature(ids::TASK_OWNERS) {
            return true;
        }
        self.card_meta.with(|m| vm::is_mine(m, path))
    }

    /// 서버가 준 깃발 값을 반영한다. 하위 카드가 새로 켜지면 짝을 읽고, 꺼지면 지운다.
    /// 담당자·PR·메시지도 켜지면 읽고, 꺼지면 비운다.
    fn features_arrived(&self, f: FeatureSet) {
        self.ade_flags_changed(&f);
        self.ops_flags_changed(&f);
        self.files_flags_changed(&f);
        self.insight_flags_changed(&f);
        let fan_before = self.features.with_untracked(|x| x.on(ids::FAN_OUT));
        let fan_now = f.on(ids::FAN_OUT);
        let meta_before = self
            .features
            .with_untracked(|x| x.on(ids::TASK_OWNERS) || x.on(ids::PR_LINKS));
        let meta_now = f.on(ids::TASK_OWNERS) || f.on(ids::PR_LINKS);
        let mail_before = self
            .features
            .with_untracked(|x| x.on(ids::COORDINATOR_MAIL));
        let mail_now = f.on(ids::COORDINATOR_MAIL);
        let meta_changed = self.features.with_untracked(|x| {
            x.on(ids::TASK_OWNERS) != f.on(ids::TASK_OWNERS)
                || x.on(ids::PR_LINKS) != f.on(ids::PR_LINKS)
        });
        self.features.set(f);
        if meta_now && (meta_changed || !meta_before) {
            self.send(Action::LoadCardMeta);
        } else if !meta_now && self.card_meta.with_untracked(|m| *m != CardMeta::default()) {
            batch(|| {
                self.card_meta.set(CardMeta::default());
                self.mine_only.set(false);
            });
        }
        if mail_now && !mail_before {
            if let Some(p) = self.current_or_first_project() {
                self.send(Action::LoadMail(p));
            }
        } else if !mail_now && self.mail.with_untracked(|m| !m.is_empty()) {
            self.mail.set(HashMap::new());
        }
        if fan_now && (!fan_before || self.links.with_untracked(|l| l.is_empty())) {
            self.send(Action::LoadLinks);
        } else if !fan_now && self.links.with_untracked(|l| !l.is_empty()) {
            self.links.set(HashMap::new());
        }
    }

    /// 확인 요청에 새로 들어온 것을 알린다. 처음 본 스냅숏에 있던 것은 알리지 않는다.
    fn notify_new_inbox(&self, snap: &BoardSnapshot, notify: &dyn Fn(&str, &str)) {
        let items = vm::inbox(snap);
        let first = self.notified.with_untracked(|n| n.is_none());
        if first {
            self.notified
                .set(Some(items.iter().map(|i| i.event().seq).collect()));
            return;
        }
        let on = self.notify_inbox.get_untracked();
        let mut fresh = vec![];
        self.notified.update(|seen| {
            let seen = seen.get_or_insert_with(HashSet::new);
            for it in &items {
                if seen.insert(it.event().seq) && on {
                    fresh.push(it.clone());
                }
            }
        });
        for it in fresh {
            let e = it.event();
            let card = vm::card_of_topic(&e.topic)
                .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
                .unwrap_or_else(|| e.topic.clone());
            let (title, body) = match &it {
                InboxItem::Permission(_) => (
                    "승인이 필요합니다",
                    jc_client_core::format::permission_line(e),
                ),
                InboxItem::Question(_) => ("봇이 답을 기다립니다", vm::thread_item(e).text),
            };
            notify(&format!("jadecode · {title}"), &format!("{card}: {body}"));
        }
    }

    /// 카드가 끝나면 알린다(설정에서 켰을 때).
    fn notify_finished(&self, snap: &BoardSnapshot, notify: &dyn Fn(&str, &str)) {
        let last = self.last_done_seq.get_untracked();
        let mut top = last;
        let on = self.notify_done.get_untracked();
        for e in snap.recent.iter().filter(|e| {
            e.seq > last && e.kind == "card.status_changed" && e.body["to"].as_str() == Some("done")
        }) {
            top = top.max(e.seq);
            if on {
                let title = vm::card_of_topic(&e.topic)
                    .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
                    .unwrap_or_default();
                notify("jadecode · 카드가 끝났습니다", &title);
            }
        }
        self.last_done_seq.set(top);
    }

    /// 창 제목: 확인이 필요한 일이 있으면 그 수를 붙인다.
    pub fn window_title(&self) -> String {
        let n = vm::inbox(&self.snap.get()).len();
        if n > 0 {
            format!("jadecode ({n})")
        } else {
            "jadecode".to_string()
        }
    }

    /// 프로젝트 이름(없으면 slug).
    pub fn project_label(&self, slug: &str) -> String {
        project_label(&self.snap.get(), slug)
    }
}

/// 프로젝트 이름(없으면 slug).
pub fn project_label(snap: &BoardSnapshot, slug: &str) -> String {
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

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
