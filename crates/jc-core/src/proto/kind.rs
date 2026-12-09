//! 이벤트 종류 등록부. 종류 이름과 그 성질(누가 쓰나, 깨우나, 어디에 보이나)을 한 표에 둔다.
//!
//! 예전에는 같은 목록이 여러 곳에 따로 있었다(깨우기 `WAKE_KINDS`, 미리보기 `CHAT_KINDS`,
//! 예약 `RESERVED_KINDS`, 스레드 `is_thread_event`, 화면 이름표). 모두 이 표에서 뽑는다.
//! 일지에 이미 쓴 이름은 바꾸지 않는다(`tests/proto_registry.rs`가 고정한다).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

/// 누가 이 종류를 쓸 수 있나(`events.append`·`card.append_event`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writer {
    /// 에이전트를 포함해 누구나.
    Agent,
    /// 서버가 쓴다. 에이전트 연결이 RPC로 넣으면 거절한다.
    Server,
    /// 서버만 쓴다. RPC로는 누구도 넣을 수 없다(사람 승인 흉내 방지).
    ServerOnly,
    /// 모양이 정해지지 않은 자유 메모(`card.note`, 기본 종류 `msg`).
    Free,
}

/// 오케스트레이터를 깨우나.
#[derive(Clone, Copy)]
pub enum Wake {
    Never,
    Always,
    /// 본문을 보고 정한다.
    When(fn(&Value) -> bool),
}

impl std::fmt::Debug for Wake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Wake::Never => f.write_str("Never"),
            Wake::Always => f.write_str("Always"),
            Wake::When(_) => f.write_str("When(..)"),
        }
    }
}

/// 묶음. 질문(사람·오케스트레이터 답을 기다린다)과 그 답.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    None,
    Question,
    HumanReply,
}

/// 종류 하나의 성질.
#[derive(Debug, Clone, Copy)]
pub struct KindSpec {
    pub name: &'static str,
    pub writer: Writer,
    pub wake: Wake,
    /// 카드 목록 미리보기(마지막 말)에 쓰나.
    pub chat_preview: bool,
    /// 오케스트레이터 대화 목록에 넣나.
    pub conversation: bool,
    /// 카드·프로젝트 스레드에 보이나.
    pub thread: bool,
    pub group: Group,
    /// 화면 이름표(대화 목록 한 줄).
    pub label: Option<&'static str>,
}

impl KindSpec {
    const fn base(name: &'static str, writer: Writer) -> Self {
        Self {
            name,
            writer,
            wake: Wake::Never,
            chat_preview: false,
            conversation: false,
            thread: false,
            group: Group::None,
            label: None,
        }
    }
    const fn server(name: &'static str) -> Self {
        Self::base(name, Writer::Server)
    }
    const fn server_only(name: &'static str) -> Self {
        Self::base(name, Writer::ServerOnly)
    }
    const fn agent(name: &'static str) -> Self {
        Self::base(name, Writer::Agent)
    }
    const fn free(name: &'static str) -> Self {
        Self::base(name, Writer::Free)
    }
    const fn wake(mut self) -> Self {
        self.wake = Wake::Always;
        self
    }
    const fn wake_when(mut self, f: fn(&Value) -> bool) -> Self {
        self.wake = Wake::When(f);
        self
    }
    const fn chat(mut self) -> Self {
        self.chat_preview = true;
        self
    }
    const fn conv(mut self) -> Self {
        self.conversation = true;
        self
    }
    const fn thread(mut self) -> Self {
        self.thread = true;
        self
    }
    const fn group(mut self, g: Group) -> Self {
        self.group = g;
        self
    }
    const fn label(mut self, l: &'static str) -> Self {
        self.label = Some(l);
        self
    }
}

/// 자동 보고(`auto: true`)인가. 턴마다 서버가 남기는 진행 보고다.
pub fn is_auto_report(kind: &str, body: &Value) -> bool {
    kind == MSG_REPORT && body["auto"].as_bool() == Some(true)
}

/// `msg.report`는 막혔을 때만 깨운다(자동 보고는 빼고).
fn report_wakes(body: &Value) -> bool {
    body["status"] == "blocked" && body["auto"] != true
}

macro_rules! kinds {
    ($( $(#[$m:meta])* $C:ident = $s:literal => $ctor:ident () $( . $meth:ident ( $($arg:expr),* ) )* ; )*) => {
        $( $(#[$m])* pub const $C: &str = $s; )*
        /// 실행 중에 쓰는 종류 전부(등록 순서).
        pub const ALL: &[KindSpec] = &[ $( KindSpec::$ctor($s) $( .$meth($($arg),*) )* ),* ];
    };
}

kinds! {
    // ---- card.* ----
    CARD_ADDED = "card.added" => server().thread();
    CARD_APPROVED = "card.approved" => server_only().wake();
    CARD_BLOCKED_ON_PERMISSION = "card.blocked_on_permission" => server().wake();
    CARD_CREATED = "card.created" => server().thread();
    CARD_EXIT_CHECKED = "card.exit_checked" => server_only();
    CARD_FILE_CHANGED = "card.file_changed" => server();
    /// 반쯤 쓴 파일에서도 나오므로 깨우지 않는다. 고친 사람이 스레드에서 본다.
    CARD_FILE_INVALID = "card.file_invalid" => server().thread().label("task.md 오류");
    /// 만드는 곳이 없다(옛 일지 호환용으로만 남긴다).
    CARD_FILE_MISSING = "card.file_missing" => server();
    CARD_FROM_INTAKE = "card.from_intake" => server().thread();
    CARD_NOTE = "card.note" => free();
    CARD_PERMISSION_RESOLVED = "card.permission_resolved" => server();
    /// 서버가 카드 브랜치로 PR을 열었다(`card.pr_open`). 스레드에 한 줄 보인다.
    CARD_PR_OPENED = "card.pr_opened" => server().thread();
    /// PR 상태 요약. 바뀔 때만 남지만 스레드에는 보이지 않는다(카드 머리의 알약이 보인다).
    CARD_PR_STATUS = "card.pr_status" => server();
    CARD_RECONCILED = "card.reconciled" => server();
    CARD_STAGE_CHANGED = "card.stage_changed" => server().wake().thread();
    CARD_STATE_CHANGE_REJECTED = "card.state_change_rejected" => server().wake();
    CARD_STATUS_CHANGED = "card.status_changed" => server().thread();
    /// 새 워크트리를 준비했다(공유 경로 링크·셋업 명령). 실패해도 워크트리는 남긴다.
    CARD_WORKTREE_SETUP = "card.worktree_setup" => server().thread();
    /// 워크트리를 지웠다(깨끗하고 푸시·병합된 것, 또는 사람이 강제로).
    CARD_WORKTREE_REMOVED = "card.worktree_removed" => server().thread();
    /// 워크트리를 지우지 않고 남겼다. `reason`이 이유다(더러움·푸시 안 됨 등).
    CARD_WORKTREE_PRESERVED = "card.worktree_preserved" => server().thread();
    // ---- instance.* ----
    /// 감사용 기록(첫 브리프 길이). 화면에 보이지 않고 깨우지 않는다.
    INSTANCE_BRIEFED = "instance.briefed" => server();
    INSTANCE_EXITED = "instance.exited" => server().wake().thread();
    INSTANCE_FAILED = "instance.failed" => server().thread();
    INSTANCE_FILE_WRITTEN = "instance.file_written" => server().thread();
    INSTANCE_INIT = "instance.init" => server();
    /// 감사용 기록(MCP가 붙지 않아 다시 띄움). 화면에 보이지 않고 깨우지 않는다.
    INSTANCE_MCP_MISSING = "instance.mcp_missing" => server();
    INSTANCE_OUTPUT = "instance.output" => server().chat().conv().thread().label("출력");
    INSTANCE_RESTARTED = "instance.restarted" => server().thread();
    INSTANCE_STARTED = "instance.started" => server().thread();
    INSTANCE_TOOL_USE = "instance.tool_use" => server().thread();
    INSTANCE_TURN_END = "instance.turn_end" => server().thread();
    INSTANCE_TURN_ERROR = "instance.turn_error" => server().thread();
    INSTANCE_WAKE_DIGEST = "instance.wake_digest" => server().conv().label("깨우기");
    // ---- intake.* ----
    INTAKE_CLOSED = "intake.closed" => server();
    INTAKE_RECEIVED = "intake.received" => server().wake().thread();
    INTAKE_TRIAGED = "intake.triaged" => server().thread();
    // ---- msg.* ----
    MSG_ACK = "msg.ack" => agent().conv().thread().label("확인");
    MSG_ASK = "msg.ask" => agent().wake().chat().conv().thread().group(Group::Question).label("질문");
    MSG_ERROR = "msg.error" => agent().wake().chat().conv().thread().group(Group::Question).label("오류");
    MSG_ESCALATION = "msg.escalation" => agent().wake().chat().conv().thread().group(Group::Question).label("사람에게 올림");
    MSG_HUMAN = "msg.human" => server().chat().conv().thread().group(Group::HumanReply);
    MSG_INSTRUCTION = "msg.instruction" => agent().chat().conv().thread().group(Group::HumanReply).label("지시");
    MSG_PROPOSE = "msg.propose" => agent().wake().chat().conv().thread().group(Group::Question).label("제안");
    MSG_REPLY = "msg.reply" => agent().chat().conv().thread().group(Group::HumanReply).label("답");
    MSG_REPORT = "msg.report" => agent().wake_when(report_wakes).chat().conv().thread().label("보고");
    MSG_REPORT_DONE = "msg.report_done" => agent().wake().chat().conv().thread().label("완료 보고");
    // ---- permission.* ----
    PERMISSION_REQUESTED = "permission.requested" => server().chat().thread();
    PERMISSION_RESOLVED = "permission.resolved" => server().thread();
    // ---- project.* · security.* ----
    PROJECT_CREATED = "project.created" => server();
    SECURITY_REFUSED = "security.refused" => server_only();
    // ---- workspace.* ----
    /// 원격 접속 게이트웨이가 워크스페이스를 만들었다(주제 `global`, 첫 줄). RPC로는 누구도 못 넣는다.
    WORKSPACE_CREATED = "workspace.created" => server_only();
}

/// `events.append`에 종류가 없을 때 쓰는 기본 종류(점 없음, 자유 모양).
pub const DEFAULT_APPEND: &str = "msg";

/// 시험·도구에서만 쓰는 종류. 등록하지 않는다(쓰는 쪽은 `Agent` 취급).
pub const TEST_ONLY: &[&str] = &[
    "msg.note",
    "msg.t",
    "project.note",
    "bot.created",
    "test.crash",
];

fn by_name() -> &'static HashMap<&'static str, &'static KindSpec> {
    static M: OnceLock<HashMap<&'static str, &'static KindSpec>> = OnceLock::new();
    M.get_or_init(|| ALL.iter().map(|k| (k.name, k)).collect())
}

fn names_where(
    cell: &'static OnceLock<Vec<&'static str>>,
    f: fn(&KindSpec) -> bool,
) -> &'static [&'static str] {
    cell.get_or_init(|| ALL.iter().filter(|k| f(k)).map(|k| k.name).collect())
}

/// 등록된 종류의 성질.
pub fn spec(kind: &str) -> Option<&'static KindSpec> {
    by_name().get(kind).copied()
}

/// 누가 쓸 수 있나. 등록되지 않은 종류는 `Agent`다.
pub fn writer(kind: &str) -> Writer {
    if kind == DEFAULT_APPEND {
        return Writer::Free;
    }
    spec(kind).map(|k| k.writer).unwrap_or(Writer::Agent)
}

/// 이 이벤트가 오케스트레이터를 깨우나(본문 규칙까지 본다).
pub fn wakes(kind: &str, body: &Value) -> bool {
    match spec(kind).map(|k| k.wake) {
        Some(Wake::Always) => true,
        Some(Wake::When(f)) => f(body),
        _ => false,
    }
}

/// 깨울 수도 있는 종류(색인 SQL `kind IN (...)` 앞거르기). 본문 규칙은 `wakes`로 다시 본다.
pub fn wake_prefilter() -> &'static [&'static str] {
    static C: OnceLock<Vec<&'static str>> = OnceLock::new();
    names_where(&C, |k| !matches!(k.wake, Wake::Never))
}

/// 카드 목록 미리보기에 쓰는 종류.
pub fn chat_kinds() -> &'static [&'static str] {
    static C: OnceLock<Vec<&'static str>> = OnceLock::new();
    names_where(&C, |k| k.chat_preview)
}

/// 이 이벤트를 미리보기(마지막 말)로 쓰나. 자동 보고는 뺀다.
pub fn chat_preview(kind: &str, body: &Value) -> bool {
    spec(kind).is_some_and(|k| k.chat_preview) && !is_auto_report(kind, body)
}

/// 오케스트레이터 대화 목록에 넣나. 모르는 종류는 `msg.`로 시작하면 넣는다. 자동 보고는 뺀다.
pub fn is_conversation(kind: &str, body: &Value) -> bool {
    let yes = match spec(kind) {
        Some(k) => k.conversation,
        None => kind.starts_with("msg."),
    };
    yes && !is_auto_report(kind, body)
}

/// 스레드에 보이나. 모르는 종류는 `msg.`로 시작하면 보인다.
pub fn is_thread(kind: &str) -> bool {
    match spec(kind) {
        Some(k) => k.thread,
        None => kind.starts_with("msg."),
    }
}

/// 화면 이름표.
pub fn label(kind: &str) -> Option<&'static str> {
    spec(kind).and_then(|k| k.label)
}

/// 묶음(질문·답).
pub fn group(kind: &str) -> Group {
    spec(kind).map(|k| k.group).unwrap_or(Group::None)
}

/// RPC로 누구도 넣을 수 없는 종류.
pub fn server_only() -> &'static [&'static str] {
    static C: OnceLock<Vec<&'static str>> = OnceLock::new();
    names_where(&C, |k| k.writer == Writer::ServerOnly)
}
