//! jadecode 프로토콜 공용 정의.
//!
//! 서버(`jc-core`·`jc-server`)와 클라이언트(`jc-client-core`, 데스크톱·휴대폰)가 같이 쓴다.
//! 휴대폰 빌드에 SQLite·YAML 같은 서버 의존성을 끌고 가지 않도록 여기에는 순수 함수와 상수만 둔다.

pub mod b64;
pub mod features;
pub mod topic;
pub mod version;

/// 대화 화면에 보이는 이벤트 종류. 색인의 "마지막 대화 줄"과 클라이언트의 대화 목록이 같은 목록을 쓴다.
pub const CHAT_KINDS: &[&str] = &[
    "msg.human",
    "instance.output",
    "msg.ask",
    "msg.report",
    "msg.report_done",
    "msg.propose",
    "msg.escalation",
    "msg.error",
    "permission.requested",
];

/// "사람이 봐야 하는 것"(받은 편지함·알림): 질문·제안·도움 요청·오류·권한, 그리고 카드와
/// 인스턴스의 큰 상태 변화.
pub const ATTENTION_KINDS: &[&str] = &[
    "msg.ask",
    "msg.propose",
    "msg.escalation",
    "msg.error",
    "msg.report_done",
    "msg.human",
    "msg.dismissed",
    "permission.requested",
    "permission.resolved",
    "card.status_changed",
    "card.stage_changed",
    "instance.started",
    "instance.exited",
    "instance.failed",
    "device.*",
];

/// 구독 프로필 → 종류 목록(`card.*` 같은 앞부분 포함). 모르는 이름이면 `None`.
pub fn profile_kinds(name: &str) -> Option<Vec<&'static str>> {
    match name {
        "all" => Some(vec![]),
        "chat" => Some(CHAT_KINDS.to_vec()),
        "attention" => Some(ATTENTION_KINDS.to_vec()),
        "board" => {
            let mut v = ATTENTION_KINDS.to_vec();
            v.extend(["card.*", "intake.*", "project.*"]);
            Some(v)
        }
        _ => None,
    }
}

/// 바꾸는 RPC(같은 `op`로 다시 보내면 서버가 처음 결과를 준다). 클라이언트가 `op`를 붙인다.
pub const MUTATING_METHODS: &[&str] = &[
    "card.set_status",
    "card.advance",
    "card.add",
    "instance.start",
    "instance.send",
    "instance.stop",
    "permission.resolve",
    "inbox.answer",
    "inbox.dismiss",
    "intake.add",
    "intake.triage",
    "intake.close",
    "intake.reply",
    "preview.register",
    "preview.remove",
    "features.set",
    "context.put",
    "card.split",
    "card.set_owner",
    "card.set_pr",
    "automations.save",
    "automations.remove",
    "automations.run",
    "mail.send",
    "mail.stop",
    "mail.archive",
    "card.notes_send",
    "git.draft",
    "git.commit",
    "git.push",
    "git.pr",
    "ci.check",
    "checkpoints.create",
    "checkpoints.restore",
    "bestof.start",
    "bestof.pick",
    "bestof.cancel",
    "autoapprove.set",
    "autoapprove.deny",
    "profiles.save",
    "profiles.remove",
    "card.pause",
    "card.resume",
    "card.switch_agent",
    "scripts.save",
    "scripts.setup",
    "run.start",
    "run.stop",
    "worktrees.clean",
    "worktrees.auto",
    "attach.put",
    "memory.put",
    "issues.start",
];

/// 서버·클라이언트 프로토콜 판(`server.hello`). 서버는 판 N과 N-1을 받는다.
pub const PROTOCOL: u32 = 2;
/// 이 서버가 받는 가장 낮은 클라이언트 프로토콜 판.
pub const MIN_CLIENT_PROTOCOL: u32 = 1;
