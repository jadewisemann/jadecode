//! 서버 본체: 쓰기 스레드, WebSocket JSON-RPC 연결, 일지 구독, `task.md` 감시.

use crate::caller::{Caller, Peer};
use crate::dispatch::Cx;
use crate::rpc::{self, Error, Request};
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use jc_core::index::{self, CardRow};
use jc_core::proto::body::{
    Actor, CardAdded, CardApproved, CardCreated, CardExitChecked, CardStageChanged,
    CardStatusChanged, Decoded, MsgAck, MsgAsk, MsgDirect, MsgError, MsgEscalation, MsgHuman,
    MsgInstruction, MsgPropose, MsgReply, MsgReport, MsgReportDone, PermissionRequested,
    ProjectCreated, SecurityRefused,
};
use jc_core::proto::kind::{self as k, Writer};
// 메서드 인자·결과 형.
use jc_core::proto::params::*;
use jc_core::proto::status::InstanceState;
use jc_core::proto::{CardStatus, Reason, ReportStatus, Role, Source};
use jc_core::store::{Fsync, Store};
use jc_core::taskmd::{card_state, read_card, Front, TASK_MD};
use jc_core::topic::{card_topic, instance_topic, project_topic};
use jc_core::workspace::{card_matches, pick_one, PickError};
use jc_core::{NewEvent, Workspace};
use notify::{RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse as HsErrorResponse, Request as HsRequest, Response as HsResponse,
};
use tokio_tungstenite::tungstenite::http::{header, StatusCode};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

/// WebSocket 메시지·프레임 한도.
const MAX_WS_MESSAGE: usize = 8 << 20;
/// 사건 본문 한도(`events.append`, `card.append_event`).
const MAX_EVENT_BODY: usize = 1 << 20;
/// 연결당 구독 수 한도.
pub(crate) const MAX_SUBS_PER_CONN: usize = 64;

/// 쓰기 스레드에 보내는 명령.
pub enum Cmd {
    Append {
        events: Vec<NewEvent>,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    /// 앞머리 전체를 통째로 쓴다. 밖에서 읽은 앞머리를 쓰므로 동시 변경을 덮을 수 있다.
    /// 상태·단계 변경은 `SetStatus`·`Advance`를 쓴다(쓰기 스레드 안에서 읽고 고친다).
    SetFront {
        card: String,
        front: Box<Front>,
        kind: String,
        body: Value,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    /// `card.set_status`: 지금 파일의 상태를 읽어 바꾸고 `card.status_changed`를 남긴다.
    SetStatus {
        card: String,
        status: String,
        source: String,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    /// `card.advance`: 다음 단계(또는 `to`)로. 판단도 쓰기 스레드에서 한다.
    Advance {
        card: String,
        to: Option<String>,
        /// 있으면 지금 단계가 이것일 때만 옮긴다(아니면 `stale`로 거절).
        expect_stage: Option<String>,
        reply: oneshot::Sender<Result<Advanced, String>>,
    },
    CheckCard {
        card: String,
    },
    /// 새로 만든 카드를 색인에 등록한다(사건 없음).
    RegisterCard {
        card: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// 인스턴스 관리자가 카드 상태를 바꾼다(권한 대기 등). `task.md`가 없으면 무시한다.
    SetFrontRaw {
        card: String,
        status: Option<String>,
        stage: Option<String>,
        kind: String,
        body: Value,
        reply: oneshot::Sender<Result<Vec<u64>, String>>,
    },
    Stats {
        reply: oneshot::Sender<Value>,
    },
    /// 정상 종료: 앞선 명령을 마저 확정하고 저장소를 닫는다(clean=1). 이후 명령은 받지 않는다.
    Shutdown {
        reply: oneshot::Sender<Result<(), String>>,
    },
}

pub struct Shared {
    pub root: PathBuf,
    pub head: watch::Receiver<u64>,
    pub cmd: mpsc::Sender<Cmd>,
    pub started: Instant,
    pub sent: AtomicU64,
    /// 살아 있는 구독 작업 수(`server.stats`의 `subscriptions`).
    pub subs_live: AtomicU64,
    /// 정해진 종류인데 모양이 어긋난 채 RPC로 들어온 본문 수(`server.stats`의 `malformed_bodies`).
    pub malformed_bodies: AtomicU64,
    pub instances: crate::instances::InstanceManager,
    /// 백엔드별 실행 파일 경로(설정에서 온 것).
    pub agent_bins: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    /// 연결 분류를 고정한다(시험용, `ServerConfig::peer_override`).
    pub peer_override: Option<Caller>,
    /// PR(`gh` 경로, 카드별 잠금).
    pub prs: crate::pr::Prs,
}

impl Shared {
    /// 이벤트를 일지에 넣는다(관리자·RPC 공통 경로).
    pub async fn append(&self, events: Vec<NewEvent>) -> Result<Vec<u64>, Error> {
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Append { events, reply: tx })
            .await
            .map_err(|_| Error::internal("writer gone"))?;
        rx.await
            .map_err(|_| Error::internal("writer gone"))?
            .map_err(Error::internal)
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub fsync: Fsync,
    pub watch: bool,
    pub debounce: Duration,
    /// 인스턴스가 붙을 MCP 소켓 경로(서버가 여는 소켓과 같아야 한다).
    pub mcp_socket: PathBuf,
    /// `jadecode-mcp` 바이너리 경로(없으면 PATH에서 찾는다).
    pub mcp_bin: Option<PathBuf>,
    /// `claude` 바이너리 경로(없으면 PATH).
    pub claude_bin: Option<String>,
    /// 오케스트레이터 깨우기 안전망 간격. 평소에는 head 알림으로 바로 깨운다.
    pub wake_interval: Duration,
    /// 백엔드별 실행 파일 경로(`jadecode.toml`의 `[agents]`).
    pub bins: std::collections::BTreeMap<String, String>,
    /// 시험용: 모든 연결을 이 분류로 본다(프로세스 트리를 보지 않는다). 운영에서는 `None`.
    #[doc(hidden)]
    pub peer_override: Option<Caller>,
    /// 서비스(launchd·systemd)로 떴으면 그 이름. `server.json`의 `service`에 남겨
    /// 앱이 상주 서버인지 알아보게 한다(`service::SERVICE_ENV`).
    pub service: Option<String>,
    /// `gh` 실행 파일(없으면 `JADECODE_GH`, 그다음 PATH의 `gh`).
    pub gh_bin: Option<String>,
    /// 열린 PR 상태를 다시 읽는 간격. 0이면 끈다. `JADECODE_PR_POLL_SEC`가 있으면 그 값이 먼저다.
    pub pr_poll: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            fsync: Fsync::Batch,
            watch: true,
            debounce: Duration::from_millis(30),
            mcp_socket: PathBuf::new(),
            mcp_bin: None,
            claude_bin: None,
            wake_interval: Duration::from_secs(2),
            bins: Default::default(),
            peer_override: None,
            service: None,
            gh_bin: None,
            pr_poll: Duration::from_secs(60),
        }
    }
}

/// `jadecode-mcp`를 찾는다: `JADECODE_MCP` → 실행 파일 옆 → PATH(`jc_driver::sys::sibling_bin`).
fn default_mcp_bin() -> PathBuf {
    PathBuf::from(jc_driver::sys::sibling_bin("JADECODE_MCP", "jadecode-mcp"))
}

/// seq 응답을 받을 쪽.
type SeqReply = oneshot::Sender<Result<Vec<u64>, String>>;

/// 쓰기 스레드가 미뤄 두었다가 보내는 응답.
enum Reply {
    Seqs(SeqReply, Result<Vec<u64>, String>),
    Unit(oneshot::Sender<Result<(), String>>, Result<(), String>),
    Advance(
        oneshot::Sender<Result<Advanced, String>>,
        Result<Advanced, String>,
    ),
    Stats(oneshot::Sender<Value>, Value),
}

impl Reply {
    /// 묶음 fsync가 실패하면 승인하려던 것을 모두 실패로 바꾼다.
    fn fail(self, e: &str) -> Reply {
        match self {
            Reply::Seqs(r, Ok(_)) => Reply::Seqs(r, Err(e.to_string())),
            Reply::Advance(r, Ok(_)) => Reply::Advance(r, Err(e.to_string())),
            other => other,
        }
    }

    fn send(self) {
        match self {
            Reply::Seqs(r, v) => {
                let _ = r.send(v);
            }
            Reply::Unit(r, v) => {
                let _ = r.send(v);
            }
            Reply::Advance(r, v) => {
                let _ = r.send(v);
            }
            Reply::Stats(r, v) => {
                let _ = r.send(v);
            }
        }
    }
}

/// 모인 `Append` 요청을 한 번에 넣는다. 요청마다 자기 seq만 돌려준다.
/// 합친 묶음이 실패하면(나쁜 요청 하나) 요청별로 다시 넣어 그 요청만 실패시킨다.
/// `Store::append`는 실패한 묶음을 일지에서 되돌리므로 다시 넣어도 중복이 생기지 않는다.
fn flush_appends(
    st: &mut Store,
    pend: &mut Vec<(Vec<NewEvent>, SeqReply)>,
    replies: &mut Vec<Reply>,
    batches: &mut u64,
    appended: &mut u64,
) {
    if pend.is_empty() {
        return;
    }
    let reqs = std::mem::take(pend);
    let mut all: Vec<NewEvent> = vec![];
    let mut parts: Vec<(usize, SeqReply)> = vec![];
    for (ev, r) in reqs {
        parts.push((ev.len(), r));
        all.extend(ev);
    }
    match st.append_slice(&all) {
        Ok(seqs) => {
            let mut off = 0;
            for (n, r) in parts {
                replies.push(Reply::Seqs(r, Ok(seqs[off..off + n].to_vec())));
                off += n;
            }
            *batches += 1;
            *appended += all.len() as u64;
        }
        Err(e) if parts.len() == 1 => {
            let (_, r) = parts.pop().unwrap();
            replies.push(Reply::Seqs(r, Err(e.to_string())));
        }
        Err(_) => {
            let mut off = 0;
            for (n, r) in parts {
                let res = st
                    .append_slice(&all[off..off + n])
                    .map_err(|e| e.to_string());
                if res.is_ok() {
                    *batches += 1;
                    *appended += n as u64;
                }
                replies.push(Reply::Seqs(r, res));
                off += n;
            }
        }
    }
}

/// 쓰기 스레드: `Store`를 혼자 소유한다. 여러 명령을 묶어 한 번에 커밋한다(묶음 쓰기).
/// 응답은 묶음 끝에서 보낸다: (BatchGroup이면) fsync·색인 커밋 → head 갱신 → 응답.
/// 그래서 승인받은 seq는 언제나 디스크에 있고 `events.head` 이하다.
fn writer_thread(mut st: Store, mut rx: mpsc::Receiver<Cmd>, head: watch::Sender<u64>) {
    let mut batches = 0u64;
    let mut appended = 0u64;
    let mut watch_checks = 0u64;
    let mut shutdown: Vec<oneshot::Sender<Result<(), String>>> = vec![];
    while let Some(first) = rx.blocking_recv() {
        let mut cmds = vec![first];
        while cmds.len() < 512 {
            match rx.try_recv() {
                Ok(c) => cmds.push(c),
                Err(_) => break,
            }
        }
        let mut pend: Vec<(Vec<NewEvent>, SeqReply)> = vec![];
        let mut replies: Vec<Reply> = vec![];
        for c in cmds {
            if let Cmd::Append { events, reply } = c {
                pend.push((events, reply));
                continue;
            }
            // 순서를 지킨다: 앞서 모인 append를 먼저 넣는다.
            flush_appends(
                &mut st,
                &mut pend,
                &mut replies,
                &mut batches,
                &mut appended,
            );
            match c {
                Cmd::Append { .. } => unreachable!(),
                Cmd::SetFront {
                    card,
                    front,
                    kind,
                    body,
                    reply,
                } => {
                    let r = st
                        .set_front(&card, &front, &kind, body)
                        .map_err(|e| e.to_string());
                    replies.push(Reply::Seqs(reply, r));
                }
                Cmd::SetStatus {
                    card,
                    status,
                    source,
                    reply,
                } => {
                    let r = set_status(&mut st, &card, &status, &source).map_err(|e| e.to_string());
                    replies.push(Reply::Seqs(reply, r));
                }
                Cmd::Advance {
                    card,
                    to,
                    expect_stage,
                    reply,
                } => {
                    let r = advance(&mut st, &card, to.as_deref(), expect_stage.as_deref())
                        .map_err(|e| e.to_string());
                    replies.push(Reply::Advance(reply, r));
                }
                Cmd::RegisterCard { card, reply } => {
                    let r = st.register_card(&card).map_err(|e| e.to_string());
                    replies.push(Reply::Unit(reply, r));
                }
                Cmd::SetFrontRaw {
                    card,
                    status,
                    stage,
                    kind,
                    body,
                    reply,
                } => {
                    let r = set_front_raw(
                        &mut st,
                        &card,
                        status.as_deref(),
                        stage.as_deref(),
                        &kind,
                        body,
                    )
                    .map_err(|e| e.to_string());
                    replies.push(Reply::Seqs(reply, r));
                }
                Cmd::CheckCard { card } => {
                    watch_checks += 1;
                    if let Err(e) = st.check_card(&card, "watch") {
                        eprintln!("check_card {card}: {e}");
                    }
                }
                Cmd::Stats { reply } => {
                    let v = json!({
                        "batches": batches,
                        "appended": appended,
                        "last_seq": st.last_seq(),
                        "watch_checks": watch_checks,
                        "self_write_suppressed": st.stats_self_suppressed,
                        "cas_retries": st.cas_retries,
                    });
                    replies.push(Reply::Stats(reply, v));
                }
                Cmd::Shutdown { reply } => shutdown.push(reply),
            }
        }
        flush_appends(
            &mut st,
            &mut pend,
            &mut replies,
            &mut batches,
            &mut appended,
        );
        // BatchGroup: 묶음 전체를 fsync 한 번으로 확정한 뒤에만 승인한다(다른 모드는 이미 확정됨).
        let synced = if st.has_pending() {
            st.flush_sync().map_err(|e| e.to_string())
        } else {
            Ok(())
        };
        match synced {
            Ok(()) => {
                // 구독자 알림(head)을 응답보다 먼저: 받은 seq로 바로 구독해도 head 안에 있다.
                let _ = head.send(st.last_seq());
                for r in replies {
                    r.send();
                }
            }
            Err(e) => {
                eprintln!("journal fsync failed; store stopped: {e}");
                for r in replies {
                    r.fail(&e).send();
                }
            }
        }
        if !shutdown.is_empty() {
            break;
        }
    }
    // 종료 요청이 왔거나 채널이 닫혔다. 남은 것을 확정하고 clean=1을 남긴다.
    let r = st.close().map_err(|e| e.to_string());
    if let Err(e) = &r {
        eprintln!("store close: {e}");
    }
    for s in shutdown {
        let _ = s.send(r.clone());
    }
}

/// `card.advance` 결과.
pub enum Advanced {
    /// 옮겼다(같은 단계면 seq 없음).
    Moved { stage: String, seqs: Vec<u64> },
    /// 거절(경로 끝·경로 밖·예상 단계와 다름). `data`는 화면 글에 쓸 칸(`stage`·`expected`).
    Refused {
        message: String,
        reason: Reason,
        data: serde_json::Map<String, Value>,
    },
}

/// `edit_front`에 넘길 종류 이름.
fn body_kind<B: jc_core::proto::EventBody>(_: &B) -> String {
    B::KIND.to_string()
}

/// `edit_front`에 넘길 본문(일지에 쓰는 모양).
fn body_value<B: jc_core::proto::EventBody>(b: &B) -> Value {
    serde_json::to_value(b).expect("event body serializes")
}

/// 상태 칸 바꾸기. 지금 파일을 쓰기 스레드 안에서 읽으므로 `from`이 정확하다.
fn set_status(st: &mut Store, card: &str, status: &str, source: &str) -> Result<Vec<u64>> {
    st.edit_front(card, |cur| {
        let cur = cur.context("task.md front is unreadable")?;
        let mut f = cur.clone();
        let from = std::mem::replace(&mut f.status, status.to_string());
        let body = CardStatusChanged {
            from,
            to: status.to_string(),
            // 서버는 늘 `rpc`를 넘긴다(`Cmd::SetStatus`의 모양은 그대로 둔다).
            source: Source::parse(source),
        };
        Ok(Some((f, body_kind(&body), body_value(&body))))
    })
}

/// 거절 `data`에 더할 글 칸들.
pub(crate) fn refusal_data(kv: &[(&str, &str)]) -> serde_json::Map<String, Value> {
    kv.iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
        .collect()
}

/// 단계 옮기기. 다음 단계(또는 `to`)를 지금 파일 기준으로 정한다(동시 advance가 서로를 덮지 않게).
fn advance(
    st: &mut Store,
    card: &str,
    to: Option<&str>,
    expect_stage: Option<&str>,
) -> Result<Advanced> {
    let mut out: Option<Advanced> = None;
    let seqs = st.edit_front(card, |cur| {
        let cur = cur.context("task.md front is unreadable")?;
        if let Some(e) = expect_stage {
            if cur.stage != e {
                out = Some(Advanced::Refused {
                    message: format!("card is at {} (expected {e})", cur.stage),
                    reason: Reason::Stale,
                    data: refusal_data(&[("stage", &cur.stage), ("expected", e)]),
                });
                return Ok(None);
            }
        }
        // `to`가 있으면 경로 안의 그 단계로 바로 옮긴다(칸반 끌어 놓기). 없으면 다음 단계.
        let (index, next) = match to {
            Some(to) => match cur.path.iter().position(|s| s == to) {
                Some(i) => (i, to.to_string()),
                None => {
                    out = Some(Advanced::Refused {
                        message: format!("stage {to} is not on this card's path"),
                        reason: Reason::NotOnPath,
                        data: refusal_data(&[("stage", to)]),
                    });
                    return Ok(None);
                }
            },
            None => match cur.next_stage() {
                Some(n) => (cur.path_index + 1, n.to_string()),
                None => {
                    out = Some(Advanced::Refused {
                        message: format!("card at end of path ({})", cur.stage),
                        reason: Reason::PathEnd,
                        data: refusal_data(&[("stage", &cur.stage)]),
                    });
                    return Ok(None);
                }
            },
        };
        let from = cur.stage.clone();
        out = Some(Advanced::Moved {
            stage: next.clone(),
            seqs: vec![],
        });
        if from == next {
            return Ok(None);
        }
        let mut f = cur.clone();
        f.path_index = index;
        f.stage = next.clone();
        f.status = CardStatus::Idle.as_str().into();
        let body = CardStageChanged {
            from,
            to: next,
            source: Source::Rpc,
        };
        Ok(Some((f, body_kind(&body), body_value(&body))))
    })?;
    match out {
        Some(Advanced::Moved { stage, .. }) => Ok(Advanced::Moved { stage, seqs }),
        Some(r) => Ok(r),
        None => bail!("advance: no outcome"),
    }
}

/// `task.md` 감시: 프로젝트 폴더(새 카드)와 카드 폴더를 비재귀로 본다(워크트리 안은 안 본다).
fn start_watcher(root: PathBuf, cmd: mpsc::Sender<Cmd>, debounce: Duration) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut w = notify::recommended_watcher(tx)?;
    let layout = index::scan_layout(&root)?;
    let work = root.join("work");
    // work/ 자체도 본다: 나중에 생긴 프로젝트 폴더를 알아야 그 안의 카드를 볼 수 있다.
    std::fs::create_dir_all(&work)?;
    let mut nwatch = 0;
    // 폴더 하나가 시작 중에 사라져도 서버는 뜬다(기록만 남긴다).
    let mut add = |w: &mut notify::RecommendedWatcher, p: &std::path::Path| match w
        .watch(p, RecursiveMode::NonRecursive)
    {
        Ok(()) => nwatch += 1,
        Err(e) => eprintln!("watch {}: {e}", p.display()),
    };
    add(&mut w, &work);
    for p in std::fs::read_dir(&work)?.flatten() {
        if p.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            add(&mut w, &p.path());
        }
    }
    for c in &layout.cards {
        add(&mut w, &root.join(c));
    }
    eprintln!("watcher: {nwatch} dirs");
    std::thread::spawn(move || {
        let mut w = w;
        let mut due: HashMap<String, Instant> = HashMap::new();
        loop {
            let timeout = due
                .values()
                .min()
                .map(|d| d.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_secs(3600));
            match rx.recv_timeout(timeout) {
                Ok(Ok(ev)) => {
                    // 읽기(open/close-nowrite/access)는 무시: 서버 자신의 읽기가 되먹임을 만든다.
                    if let notify::EventKind::Access(a) = ev.kind {
                        if a != notify::event::AccessKind::Close(notify::event::AccessMode::Write) {
                            continue;
                        }
                    }
                    for p in ev.paths {
                        let Ok(rel) = p.strip_prefix(&root) else {
                            continue;
                        };
                        let parts: Vec<String> = rel
                            .iter()
                            .map(|s| s.to_string_lossy().to_string())
                            .collect();
                        // work/<p> 새 프로젝트 폴더: 그 폴더와 이미 생긴 카드 폴더를 본다.
                        if parts.len() == 2
                            && parts[0] == "work"
                            && ev.kind.is_create()
                            && p.is_dir()
                        {
                            let _ = w.watch(&p, RecursiveMode::NonRecursive);
                            for c in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                                if c.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                    let _ = w.watch(&c.path(), RecursiveMode::NonRecursive);
                                    let name = c.file_name().to_string_lossy().to_string();
                                    due.insert(
                                        format!("work/{}/{name}", parts[1]),
                                        Instant::now() + debounce,
                                    );
                                }
                            }
                            continue;
                        }
                        // work/<p>/<c> 새 카드 폴더
                        if parts.len() == 3
                            && parts[0] == "work"
                            && ev.kind.is_create()
                            && p.is_dir()
                        {
                            let _ = w.watch(&p, RecursiveMode::NonRecursive);
                            due.insert(parts.join("/"), Instant::now() + debounce);
                            continue;
                        }
                        if parts.len() == 4 && parts[0] == "work" && parts[3] == "task.md" {
                            due.insert(parts[..3].join("/"), Instant::now() + debounce);
                        }
                    }
                }
                Ok(Err(e)) => eprintln!("watch error: {e}"),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
            let now = Instant::now();
            let ready: Vec<String> = due
                .iter()
                .filter(|(_, d)| **d <= now)
                .map(|(k, _)| k.clone())
                .collect();
            for k in ready {
                due.remove(&k);
                let _ = cmd.blocking_send(Cmd::CheckCard { card: k });
            }
        }
    });
    Ok(())
}

/// 서버를 띄운다. `listener`가 준비되면 `on_ready`를 부른다(테스트·CLI가 포트를 알 수 있게).
/// 스스로 끝나지 않는다. 정상 종료가 필요하면 `serve_until`을 쓴다.
pub async fn serve<F>(root: PathBuf, bind: Bind, config: ServerConfig, on_ready: F) -> Result<()>
where
    F: FnOnce(&Bound),
{
    serve_until(root, bind, config, on_ready, std::future::pending()).await
}

/// `serve`와 같되 `shutdown`이 끝나면 정상 종료한다: 연결 받기를 멈추고, 쓰기 스레드가
/// 남은 줄을 확정·저장소를 닫은 뒤(clean=1) 돌아온다. 다음 시작은 quick_check를 건너뛴다.
pub async fn serve_until<F, S>(
    root: PathBuf,
    bind: Bind,
    config: ServerConfig,
    on_ready: F,
    shutdown: S,
) -> Result<()>
where
    F: FnOnce(&Bound),
    S: std::future::Future<Output = ()>,
{
    let t0 = Instant::now();
    let root = std::fs::canonicalize(&root)
        .with_context(|| format!("no such workspace: {}", root.display()))?;
    // 워크스페이스인지 확인(정본 파일이 있는 곳에서만 돈다).
    Workspace::open(&root)?;

    let r2 = root.clone();
    let fs = config.fsync;
    let (mut st, stats, reconcile) =
        tokio::task::spawn_blocking(move || Store::open(&r2, fs)).await??;
    eprintln!("recovery: {}", serde_json::to_string(&stats)?);
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>(4096);
    let (head_tx, head_rx) = watch::channel(st.last_seq());
    // 정리 감시는 복구가 남길 `card.reconciled`와 시작 정리(`instance.exited`)부터 본다.
    let before_reconcile = st.last_seq();
    if !reconcile.is_empty() {
        st.append(reconcile)?;
        // BatchGroup이면 아직 fsync·색인 커밋 전이다. 확정한 뒤에만 head를 올린다.
        if st.has_pending() {
            st.flush_sync()?;
        }
        let _ = head_tx.send(st.last_seq());
    }
    std::thread::spawn(move || writer_thread(st, cmd_rx, head_tx));
    if config.watch {
        start_watcher(root.clone(), cmd_tx.clone(), config.debounce)?;
    }
    // 지난 실행에서 남은 인스턴스와 권한 요청을 닫는다(이 프로세스에는 살아 있는 인스턴스가 없다).
    match crate::instances::sweep_orphans(&root, &cmd_tx).await {
        Ok(0) => {}
        Ok(n) => eprintln!("swept {n} orphan instance/permission records"),
        Err(e) => eprintln!("orphan sweep failed: {e:#}"),
    }

    let bound = bind.listen().await?;
    on_ready(&bound);
    eprintln!(
        "jadecode server listening on {} pid={} ready_ms={}",
        bound.describe(),
        std::process::id(),
        t0.elapsed().as_millis()
    );
    let _ = std::fs::create_dir_all(root.join(".jadecode"));
    // TCP 토큰이 들어 있으므로 주인만 읽게 쓴다(0600).
    let mut info = json!({"pid": std::process::id(), "endpoint": bound.endpoint(), "started": jc_core::event::now_ms(),
           "socket": match &bound { Bound::Unix{path,..} => path.display().to_string(), _ => String::new() }});
    if let Some(name) = config.service.as_deref().filter(|s| !s.is_empty()) {
        info["service"] = json!(name);
    }
    let _ = write_private(&root.join(".jadecode/server.json"), &info.to_string());
    let unix_path = match &bound {
        Bound::Unix { path, .. } => Some(path.clone()),
        Bound::Tcp { .. } => None,
    };

    // MCP 소켓은 인스턴스가 붙을 곳이다. 지정이 없으면 연 소켓을 그대로 쓴다(Unix일 때).
    let socket_for_mcp = if config.mcp_socket.as_os_str().is_empty() {
        match &bound {
            Bound::Unix { path, .. } => path.clone(),
            Bound::Tcp { .. } => PathBuf::new(),
        }
    } else {
        config.mcp_socket.clone()
    };
    let claude_bin = config
        .claude_bin
        .clone()
        .or_else(|| std::env::var("JADECODE_CLAUDE").ok())
        .unwrap_or_else(|| "claude".to_string());
    let mcp_bin = config.mcp_bin.clone().unwrap_or_else(default_mcp_bin);
    let instances = crate::instances::InstanceManager::spawn(
        root.clone(),
        cmd_tx.clone(),
        claude_bin,
        mcp_bin,
        socket_for_mcp,
        head_rx.clone(),
        config.wake_interval,
    );
    let shared = Arc::new(Shared {
        root: root.clone(),
        head: head_rx,
        cmd: cmd_tx,
        started: t0,
        sent: AtomicU64::new(0),
        subs_live: AtomicU64::new(0),
        malformed_bodies: AtomicU64::new(0),
        instances,
        agent_bins: std::sync::Mutex::new(config.bins.clone()),
        peer_override: config.peer_override,
        prs: crate::pr::Prs::new(crate::pr::default_gh(config.gh_bin.as_deref())),
    });

    if std::env::var("JADECODE_NO_CONNECTORS").is_err() {
        spawn_connector_loop(shared.clone());
    }
    let pr_poll = std::env::var("JADECODE_PR_POLL_SEC")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(config.pr_poll);
    if !pr_poll.is_zero() {
        crate::pr::spawn_poll(shared.clone(), pr_poll);
    }
    // 카드가 끝나면 워크트리를 정리한다(`[worktree] cleanup = "on_done"`일 때만).
    crate::worktree_life::spawn_done_watch(shared.clone(), before_reconcile);

    // 종료는 이 한 곳에서만 한다. 외부 요청(`shutdown`)이면 정리한 뒤 돌아오고,
    // Ctrl-C·SIGTERM이면 정리한 뒤 신호의 기본 동작처럼 프로세스를 끝낸다(앱에 묻힌 서버도 같다).
    tokio::pin!(shutdown);
    let code = tokio::select! {
        r = accept_loop(bound, shared.clone()) => return r,
        _ = &mut shutdown => None,
        code = shutdown_signal() => Some(code),
    };
    eprintln!("jadecode server: shutting down");
    graceful_shutdown(&shared, unix_path.as_deref()).await;
    if let Some(code) = code {
        std::process::exit(code);
    }
    Ok(())
}

/// 받기 루프. `accept` 오류(EMFILE 등)는 기록하고 잠깐 쉰 뒤 계속한다(서버 전체를 끝내지 않는다).
async fn accept_loop(bound: Bound, shared: Arc<Shared>) -> Result<()> {
    match bound {
        Bound::Tcp {
            listener, token, ..
        } => loop {
            let (sock, peer_addr) = match listener.accept().await {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("accept: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let _ = sock.set_nodelay(true);
            let local_addr = sock.local_addr().unwrap_or(peer_addr);
            let sh = shared.clone();
            let token = token.clone();
            tokio::spawn(async move {
                // 오류 응답 모양은 tungstenite가 정한다.
                #[allow(clippy::result_large_err)]
                let cb = move |req: &HsRequest, resp: HsResponse| match authorize_tcp(req, &token) {
                    Ok(()) => Ok(resp),
                    Err((code, msg)) => {
                        let mut r = HsErrorResponse::new(Some(msg.to_string()));
                        *r.status_mut() = code;
                        Err(r)
                    }
                };
                match tokio_tungstenite::accept_hdr_async_with_config(sock, cb, Some(ws_config()))
                    .await
                {
                    Ok(ws) => {
                        // 토큰은 에이전트도 읽을 수 있다. 상대 프로세스로 가른다(caller.rs).
                        let peer = Arc::new(Peer::tcp(local_addr, peer_addr));
                        if let Some(k) = sh.peer_override {
                            peer.force(k);
                        }
                        if let Err(e) = handle_ws(sh, ws, peer).await {
                            eprintln!("conn end: {e}");
                        }
                    }
                    Err(e) => eprintln!("handshake: {e}"),
                }
            });
        },
        Bound::Unix { listener, .. } => loop {
            let sock = match listener.accept().await {
                Ok((sock, _)) => sock,
                Err(e) => {
                    eprintln!("accept: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            // 상대 pid는 연결할 때 정해진다. 분류는 사람·에이전트를 가려야 할 때 처음 한 번 한다(caller.rs).
            let peer = Arc::new(Peer::unix(sock.peer_cred().ok().and_then(|c| c.pid())));
            if let Some(k) = shared.peer_override {
                peer.force(k);
            }
            let sh = shared.clone();
            tokio::spawn(async move {
                match tokio_tungstenite::accept_async_with_config(sock, Some(ws_config())).await {
                    Ok(ws) => {
                        if let Err(e) = handle_ws(sh, ws, peer).await {
                            eprintln!("conn end: {e}");
                        }
                    }
                    Err(e) => eprintln!("handshake: {e}"),
                }
            });
        },
    }
}

/// WebSocket 크기 한도(기본 64 MiB 메시지를 줄인다).
fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE))
        .max_frame_size(Some(MAX_WS_MESSAGE))
}

/// TCP 연결 검사: 브라우저(`Origin` 헤더)는 막고 토큰(`Authorization: Bearer` 또는 `?token=`)을 요구한다.
/// 브라우저는 WebSocket에 CORS를 걸지 않으므로 아무 웹 페이지나 127.0.0.1에 붙을 수 있다.
fn authorize_tcp(req: &HsRequest, token: &str) -> Result<(), (StatusCode, &'static str)> {
    if req.headers().contains_key(header::ORIGIN) {
        return Err((StatusCode::FORBIDDEN, "browser origins are not allowed"));
    }
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim);
    let query = req
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("token="));
    match bearer.or(query) {
        Some(t) if !token.is_empty() && ct_eq(t.as_bytes(), token.as_bytes()) => Ok(()),
        _ => Err((
            StatusCode::UNAUTHORIZED,
            "token required (see .jadecode/server.json)",
        )),
    }
}

/// 길이가 같으면 끝까지 비교한다(시간으로 토큰을 알아내지 못하게).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 새 TCP 토큰(무작위).
fn new_token() -> String {
    format!("{}{}", jc_core::ulid::uuid4(), jc_core::ulid::uuid4()).replace('-', "")
}

/// 주인만 읽고 쓰는 파일로 쓴다.
/// 옆 임시 파일에 다 쓴 뒤 이름을 바꾼다. 읽는 쪽은 빈 파일이나 반쪽 내용을 보지 않는다.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let _ = std::fs::remove_file(&tmp);
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Ctrl-C면 130, SIGTERM이면 143(셸 관례의 종료 코드).
async fn shutdown_signal() -> i32 {
    use tokio::signal::unix::{signal, SignalKind};
    let Ok(mut term) = signal(SignalKind::terminate()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        r = tokio::signal::ctrl_c() => match r {
            Ok(()) => 130,
            Err(_) => std::future::pending().await,
        },
        _ = term.recv() => 143,
    }
}

/// 끝내기 전 정리. 순서가 중요하다.
/// 1. 인스턴스(프로세스 그룹)를 모두 멈춘다. 이후 시작은 거절된다.
/// 2. 쓰기 스레드에 `Shutdown`을 보낸다. 앞선 명령을 마저 확정하고 저장소를 닫는다(clean=1).
///    그래서 인스턴스가 마지막으로 쓴 `instance.exited`까지 색인에 들어간 뒤에 끝난다.
/// 3. server.json·소켓을 지운다(다른 서버가 덮어쓴 것은 건드리지 않는다).
async fn graceful_shutdown(sh: &Shared, socket: Option<&std::path::Path>) {
    let _ = tokio::time::timeout(Duration::from_secs(10), sh.instances.shutdown()).await;
    let (tx, rx) = oneshot::channel();
    if sh.cmd.send(Cmd::Shutdown { reply: tx }).await.is_ok() {
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(Err(e))) => eprintln!("shutdown: {e}"),
            Err(_) => eprintln!("shutdown: writer did not finish in 10s"),
            _ => {}
        }
    }
    let sj = sh.root.join(".jadecode/server.json");
    let ours = std::fs::read_to_string(&sj)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| v["pid"].as_u64() == Some(std::process::id() as u64))
        .unwrap_or(false);
    if ours {
        let _ = std::fs::remove_file(&sj);
        if let Some(p) = socket {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// 어디에 붙을지.
#[derive(Debug, Clone)]
pub enum Bind {
    Tcp(String, u16),
    Unix(PathBuf),
}

/// 준비된 리스너.
pub enum Bound {
    Tcp {
        listener: tokio::net::TcpListener,
        addr: std::net::SocketAddr,
        /// 연결할 때 내야 하는 토큰(`server.json`의 `endpoint.token`).
        token: String,
    },
    Unix {
        listener: tokio::net::UnixListener,
        path: PathBuf,
    },
}

impl Bind {
    async fn listen(self) -> Result<Bound> {
        Ok(match self {
            Bind::Tcp(host, port) => {
                let l = tokio::net::TcpListener::bind((host.as_str(), port))
                    .await
                    .with_context(|| format!("bind {host}:{port}"))?;
                let addr = l.local_addr()?;
                Bound::Tcp {
                    listener: l,
                    addr,
                    token: new_token(),
                }
            }
            Bind::Unix(path) => {
                // macOS의 유닉스 소켓 경로 한도(sun_path 104바이트)를 넘으면 bind가
                // 알 수 없는 오류로 실패한다. 원인을 바로 알 수 있게 먼저 검사한다.
                let len = path.as_os_str().len();
                let limit = if cfg!(target_os = "macos") { 103 } else { 107 };
                if len > limit {
                    bail!(
                        "유닉스 소켓 경로가 너무 길다({len}자 > {limit}자): {}. \
                         더 짧은 경로를 --socket 으로 주거나 워크스페이스를 짧은 곳에 두라 \
                         (예: /tmp/jc / ~/jc)",
                        path.display()
                    );
                }
                if let Some(d) = path.parent() {
                    std::fs::create_dir_all(d)?;
                }
                let _ = std::fs::remove_file(&path);
                let l = tokio::net::UnixListener::bind(&path)?;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                Bound::Unix { listener: l, path }
            }
        })
    }
}

impl Bound {
    pub fn describe(&self) -> String {
        match self {
            Bound::Tcp { addr, .. } => addr.to_string(),
            Bound::Unix { path, .. } => path.display().to_string(),
        }
    }
    pub fn endpoint(&self) -> Value {
        match self {
            Bound::Tcp { addr, token, .. } => {
                json!({"transport":"tcp","addr":addr.to_string(),"token":token})
            }
            Bound::Unix { path, .. } => {
                json!({"transport":"unix","path":path.display().to_string()})
            }
        }
    }
}

/// 편의 함수: 유닉스 소켓 하나로 서버를 띄운다(첫 버전 기본).
pub async fn serve_unix(root: PathBuf, socket: PathBuf, config: ServerConfig) -> Result<()> {
    serve(root, Bind::Unix(socket), config, |_| {}).await
}

/// 사건 본문 크기 검사.
fn check_body(body: &Value) -> Result<(), Error> {
    let n = serde_json::to_string(body).map(|s| s.len()).unwrap_or(0);
    if n > MAX_EVENT_BODY {
        return Err(Error::invalid_params(format!(
            "body too large: {n} bytes (max {MAX_EVENT_BODY})"
        )));
    }
    Ok(())
}

/// 정해진 종류인데 모양이 어긋난 본문을 센다. 넣기는 막지 않는다(옛 도구가 쓴 줄도 받는다).
fn count_malformed(sh: &Shared, kind: &str, body: &Value) {
    if let Decoded::Malformed { .. } = jc_core::proto::body::decode(kind, body) {
        sh.malformed_bodies.fetch_add(1, Ordering::Relaxed);
    }
}

/// 서버만 쓰는 종류(`card.approved` 등)는 RPC로 넣을 수 없다. 사람 승인을 흉내 내지 못하게 한다.
fn check_kind(kind: &str) -> Result<(), Error> {
    if crate::stages::is_reserved(kind) {
        return Err(Error::refused(
            format!("event kind {kind} is written only by the server"),
            Reason::Reserved,
        ));
    }
    Ok(())
}

/// 쓰는 쪽 등급 검사(등록부의 `Writer`).
/// - `ServerOnly`(`card.approved` 등)는 누구도 넣을 수 없다.
/// - `Server`(`instance.started`·`permission.resolved`·`card.stage_changed`·`msg.human` 등)는
///   에이전트 연결이 넣을 수 없다. 넣게 두면 리뷰 관문을 통과한 척하거나, 권한 요청을 닫거나,
///   단계 진입 seq를 옮기거나, 사람 말인 척할 수 있다.
/// - 자동 보고(`msg.report`의 `auto: true`)도 서버만 쓴다.
/// - 본문에 `actor`가 있으면 에이전트 연결은 자기 인스턴스만 적을 수 있다([`check_actor`]).
///
/// 연결 분류(프로세스 표 읽기)는 이 경우에만 한다. 사람·에이전트가 보통 쓰는 종류는 비용이 없다.
async fn check_writer(cx: &Cx, method: rpc::Method, kind: &str, body: &Value) -> Result<(), Error> {
    check_kind(kind)?;
    let peer = &cx.peer;
    let server_tier = k::writer(kind) == Writer::Server;
    let auto = k::is_auto_report(kind, body);
    let actor = body.get("actor").filter(|a| !a.is_null());
    if !(server_tier || auto || actor.is_some()) || peer.kind().await != Caller::Agent {
        return Ok(());
    }
    if let (false, false, Some(actor)) = (server_tier, auto, actor) {
        return check_actor(cx, method, actor).await;
    }
    let what = if auto {
        format!("automatic {kind} (auto: true)")
    } else {
        format!("event kind {kind}")
    };
    Err(Error::refused(
        format!("{what} is written by the server; agent connections cannot append it"),
        Reason::Reserved,
    ))
}

/// 에이전트 연결이 날것으로 넣는 줄의 `actor`는 `msg.post`가 찍는 값(부른 인스턴스)과 같아야 한다.
/// 적은 칸은 모두 맞아야 하고 `instance`는 꼭 있어야 한다. 다르면 거절하고 `security.refused`를 남긴다.
/// 그렇지 않으면 워커가 진짜 리뷰 봇의 id로 `msg.report_done`을 지어 리뷰 관문을 넘을 수 있다.
async fn check_actor(cx: &Cx, method: rpc::Method, actor: &Value) -> Result<(), Error> {
    let me = calling_instance(cx).await.ok();
    let ok = me.as_ref().is_some_and(|me| {
        let stamped = json!(Actor::new(me.role, me.id.clone(), me.card.clone()));
        actor["instance"] == stamped["instance"]
            && actor
                .as_object()
                .is_some_and(|o| o.iter().all(|(k, v)| stamped.get(k) == Some(v)))
    });
    if ok {
        return Ok(());
    }
    let peer = &cx.peer;
    let _ = cx
        .sh
        .append(vec![NewEvent::typed(
            "global",
            &SecurityRefused {
                method: method.name().to_string(),
                pid: peer.pid(),
                reason: Reason::Reserved,
            },
        )])
        .await;
    let who = me.map_or_else(|| "no running instance".to_string(), |m| m.id);
    Err(Error::refused(
        format!(
            "body.actor must be the calling instance ({who}); \
             agent connections cannot write events on behalf of another instance"
        ),
        Reason::Reserved,
    ))
}

/// 살아 있는 구독 수를 센다(작업이 끝나거나 중단되면 줄어든다).
pub(crate) struct LiveSub(Arc<Shared>);

impl LiveSub {
    pub(crate) fn new(sh: Arc<Shared>) -> Self {
        sh.subs_live.fetch_add(1, Ordering::Relaxed);
        Self(sh)
    }
}

impl Drop for LiveSub {
    fn drop(&mut self) {
        self.0.subs_live.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn handle_ws<S>(
    sh: Arc<Shared>,
    ws: tokio_tungstenite::WebSocketStream<S>,
    peer: Arc<Peer>,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws.split();
    // 연결당 보내기 줄 하나. 작게 묶어 느린 클라이언트가 서버 메모리를 키우지 않게 한다(TCP 역압).
    let (out_tx, mut out_rx) = mpsc::channel::<String>(64);
    let sender = tokio::spawn(async move {
        while let Some(s) = out_rx.recv().await {
            if sink.send(Message::text(s)).await.is_err() {
                break;
            }
        }
    });

    let mut cn = crate::dispatch::Conn::new(sh, peer, out_tx.clone());
    let mut end: Result<()> = Ok(());
    while let Some(msg) = stream.next().await {
        // 닫기 프레임 없이 끊긴 연결도 아래 정리(구독 중단)를 거치게 한다.
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                end = Err(e.into());
                break;
            }
        };
        let Message::Text(t) = msg else {
            if let Message::Close(_) = msg {
                break;
            }
            continue;
        };
        let t: String = t.to_string();
        let req: Request = match rpc::parse_request(&t) {
            Ok(r) => r,
            Err(bad) => {
                let (id, e) = *bad;
                let _ = out_tx.send(rpc::err(&id, e)).await;
                continue;
            }
        };
        if cn.dispatch(req).await.is_break() {
            break;
        }
    }
    cn.close();
    sender.abort();
    end
}

/// `server.info` — 이름·판·메서드 목록(표 순서)·메서드별 인자 칸·작업 공간.
/// `params`는 `{메서드: [{name, required, ty}]}`(뒤에 더한 칸이다. `methods`는 그대로).
pub(crate) async fn server_info(cx: Cx, _: NoParams) -> Result<Value, Error> {
    let params: serde_json::Map<String, Value> = rpc::Method::ALL
        .iter()
        .map(|m| (m.name().to_string(), json!(m.params_spec())))
        .collect();
    Ok(json!({
        "name": "jadecode",
        "version": jc_core::version::VERSION,
        "methods": rpc::names(),
        "params": params,
        "workspace": cx.sh.root.display().to_string(),
        "transport": "websocket+jsonrpc2",
    }))
}

/// `server.stats` — 쓰기 스레드 수치에 알림·구독·가동 시간을 더한다.
pub(crate) async fn server_stats(cx: Cx, _: NoParams) -> Result<Value, Error> {
    let sh = cx.sh;
    let (tx, rx) = oneshot::channel();
    let _ = sh.cmd.send(Cmd::Stats { reply: tx }).await;
    let mut v = rx.await.unwrap_or(json!({}));
    v["sent_notifications"] = json!(sh.sent.load(Ordering::Relaxed));
    v["uptime_ms"] = json!(sh.started.elapsed().as_millis() as u64);
    v["subscriptions"] = json!(sh.subs_live.load(Ordering::Relaxed));
    v["malformed_bodies"] = json!(sh.malformed_bodies.load(Ordering::Relaxed));
    Ok(v)
}

/// 카드 상태·단계 칸을 바꾸고 사건을 남긴다. 인스턴스 관리자·권한 처리에서 쓴다.
fn set_front_raw(
    st: &mut Store,
    card: &str,
    status: Option<&str>,
    stage: Option<&str>,
    kind: &str,
    body: Value,
) -> Result<Vec<u64>> {
    // 읽기-고치기-쓰기를 한 번에(바깥 편집 확인 뒤의 파일을 기준으로 고친다).
    st.edit_front(card, |cur| {
        let mut front = cur.context("task.md front is unreadable")?.clone();
        if let Some(s) = status {
            front.status = s.to_string();
        }
        if let Some(s) = stage {
            front.stage = s.to_string();
            if let Some(i) = front.path.iter().position(|x| x == s) {
                front.path_index = i;
            }
        }
        Ok(Some((front, kind.to_string(), body.clone())))
    })
}

/// 쓰기 스레드에 이벤트를 넣고 커밋을 기다린다(승인 시점 = 돌려준 seq).
async fn append(sh: Arc<Shared>, events: Vec<NewEvent>) -> Result<Vec<u64>, Error> {
    let (tx, rx) = oneshot::channel();
    sh.cmd
        .send(Cmd::Append { events, reply: tx })
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    rx.await
        .map_err(|_| Error::internal("writer gone"))?
        .map_err(Error::internal)
}

/// `events.append {topic, kind?, body?}`. 주제가 없거나 비었으면 -32602다(쓰기까지 가서 -32603이 나지 않게).
pub(crate) async fn events_append(
    cx: Cx,
    p: EventsAppendParams,
) -> Result<EventsAppendResult, Error> {
    if p.topic.trim().is_empty() {
        return Err(Error::invalid_params("params.topic required"));
    }
    let (kind, body) = (p.kind().to_string(), p.body());
    check_body(&body)?;
    check_writer(&cx, rpc::Method::EventsAppend, &kind, &body).await?;
    count_malformed(&cx.sh, &kind, &body);
    let seqs = append(cx.sh, vec![NewEvent::new(p.topic, kind, body)]).await?;
    let seq = seqs.last().copied();
    Ok(EventsAppendResult { seqs, seq })
}

/// `events.head` — 승인된 마지막 seq.
pub(crate) async fn events_head(cx: Cx, _: NoParams) -> Result<EventsHeadResult, Error> {
    Ok(EventsHeadResult {
        seq: *cx.sh.head.borrow(),
    })
}

/// `events.tail {topics?, limit?, before_seq?}` — 최근 줄(오래된 것부터). `limit`은 기본 50, 많아야 1000.
pub(crate) async fn events_tail(cx: Cx, p: EventsTailParams) -> Result<EventsPage, Error> {
    let topics = p.topics();
    let limit = p.limit();
    let before = p.before_seq;
    let root = cx.sh.root.clone();
    let (cond, args) = jc_core::topic::topic_sql(&topics, 2);
    let rows = tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, u64)> {
        let conn = index::open_index_ro(&root)?;
        // 감시 채널(head)은 묶음 끝에 갱신되므로, 색인이 아는 마지막 seq를 직접 읽는다(승인된 seq).
        let last: u64 = conn
            .query_row(
                "SELECT COALESCE((SELECT v FROM meta WHERE k='last_seq'),0)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as u64;
        let head = match before {
            Some(b) => b.saturating_sub(1),
            None => last,
        };
        let sql = format!(
            "SELECT line FROM events WHERE seq <= ?1 AND ({cond}) ORDER BY seq DESC LIMIT {limit}"
        );
        let mut st = conn.prepare(&sql)?;
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(head as i64)];
        for a in &args {
            p.push(Box::new(a.clone()));
        }
        let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let v: Vec<Value> = st
            .query_map(pr.as_slice(), |r| r.get::<_, String>(0))?
            .filter_map(|x| x.ok())
            .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
            .collect();
        Ok((v.into_iter().rev().collect(), last))
    })
    .await
    .map_err(|e| Error::internal(e.to_string()))?
    .map_err(|e| Error::internal(e.to_string()))?;
    Ok(EventsPage {
        events: rows.0,
        head_seq: rows.1,
    })
}

/// 봇·프로젝트 이름을 경로 칸으로 쓸 수 있는지 검사한다(숨은 폴더 이름도 막는다).
fn check_name(what: &str, s: &str) -> Result<(), Error> {
    if s.starts_with('.') {
        return Err(Error::invalid_params(format!("bad {what} name: {s:?}")));
    }
    check_repo(s)
}

/// 프로젝트 이름 검사(slug 규칙: 영문·숫자로 시작하고 영문·숫자·`_`·`-`, 128자 이내).
/// 주제·환경 변수·프롬프트로 흘러가므로 경로 한 칸 규칙보다 좁다. `project.add`가 만드는 slug는 늘 맞는다.
pub(crate) fn check_project(s: &str) -> Result<(), Error> {
    jc_core::names::check_project(s).map_err(|e| Error::invalid_params(e.to_string()))
}

/// 레포 이름 검사(카드 폴더 아래 한 칸).
fn check_repo(s: &str) -> Result<(), Error> {
    crate::worktree::validate_name("name", s).map_err(|e| Error::invalid_params(e.to_string()))
}

/// 카드 폴더를 찾는다(상대 경로·폴더 이름·ULID·ULID 앞부분).
/// 정확한 경로면 바로 쓴다. 온전한 ULID는 색인에서 찾으면 끝이다.
/// 폴더 이름·ULID 앞부분은 아직 색인에 없는 카드(감시 지연)와도 겹칠 수 있으므로,
/// 폴더를 훑어 색인에 없는 카드만 `task.md`를 읽어 함께 본다.
pub(crate) fn resolve_card(sh: &Shared, needle: &str) -> Result<String, Error> {
    let needle = needle.trim_end_matches('/');
    if needle.is_empty() {
        return Err(Error::invalid_params("card required"));
    }
    let has_task = |c: &str| sh.root.join(c).join(TASK_MD).is_file();
    if jc_core::names::is_card_rel(needle) && has_task(needle) {
        return Ok(needle.to_string());
    }
    let indexed: Vec<(String, String)> = index::open_index_ro(&sh.root)
        .ok()
        .and_then(|conn| index_card_ids(&conn).ok())
        .unwrap_or_default();
    let mut hits: Vec<String> = indexed
        .iter()
        .filter(|(path, id)| card_matches(path, id, needle) && has_task(path))
        .map(|(path, _)| path.clone())
        .collect();
    if jc_core::ulid::is_ulid(needle) && !hits.is_empty() {
        return pick_card(hits, needle);
    }
    let known: std::collections::HashSet<&str> = indexed.iter().map(|(p, _)| p.as_str()).collect();
    let layout = index::scan_layout(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    for c in layout.cards {
        if known.contains(c.as_str()) {
            continue;
        }
        if card_matches(&c, "", needle) {
            hits.push(c);
            continue;
        }
        if let Ok(cs) = read_card(&sh.root, &c) {
            if card_matches("", &cs.front.id, needle) {
                hits.push(c);
            }
        }
    }
    pick_card(hits, needle)
}

/// 색인에 든 카드 (경로, ULID) 전부.
fn index_card_ids(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut st = conn.prepare_cached("SELECT path, COALESCE(id,'') FROM cards ORDER BY path")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect()
}

/// 하나만 고른다. 없거나 여럿이면 -32602에 이유(`not_found`·`ambiguous`)를 실어 둘을 가른다.
fn pick_card(hits: Vec<String>, needle: &str) -> Result<String, Error> {
    pick_one(hits, needle).map_err(|e| {
        let reason = match e {
            PickError::NotFound { .. } => Reason::NotFound,
            PickError::Ambiguous { .. } => Reason::Ambiguous,
        };
        Error::invalid_params(e.to_string()).with_reason(reason)
    })
}

/// `card::materialize` 실패를 RPC 오류로. 디스크 오류는 서버 쪽 문제(-32603), 나머지는 인자 문제(-32602).
fn materialize_error(e: anyhow::Error) -> Error {
    if e.chain().any(|c| c.is::<std::io::Error>()) {
        Error::internal(format!("{e:#}"))
    } else {
        Error::invalid_params(e.to_string())
    }
}

fn card_rows(sh: &Shared) -> Result<Vec<CardRow>, Error> {
    let conn = index::open_index_ro(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    index::card_rows(&conn).map_err(|e| Error::internal(e.to_string()))
}

/// `cards.list {project?, stage?}`
pub(crate) fn cards_list(sh: &Shared, p: CardsListParams) -> Result<CardsListResult, Error> {
    let project = p.project.as_deref();
    if let Some(p) = project {
        check_project(p)?;
    }
    let stage = p.stage.as_deref();
    let conn = index::open_index_ro(&sh.root).ok();
    // 카드의 PR(드문 종류라 한 번에 모아 접는다).
    let prs = crate::pr::all_prs(&sh.root);
    let rows: Vec<Value> = card_rows(sh)?
        .into_iter()
        .filter(|r| {
            project
                .map(|p| r.path.starts_with(&format!("work/{p}/")))
                .unwrap_or(true)
        })
        .filter(|r| stage.map(|s| r.stage == s).unwrap_or(true))
        .map(|r| {
            let last = conn
                .as_ref()
                .and_then(|c| index::last_chat_line(c, &card_topic(&r.path)).ok().flatten())
                .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                .map(|v| json!({"seq":v["seq"],"ts":v["ts"],"topic":v["topic"],"kind":v["kind"],"body":v["body"]}));
            let pr = prs.get(&card_topic(&r.path));
            json!({"path":r.path,"id":r.id,"title":r.title,"project":r.project,
                   "stage":r.stage,"status":r.status,"last":last,"pr":pr})
        })
        .collect();
    Ok(CardsListResult {
        cards: rows,
        head_seq: *sh.head.borrow(),
    })
}

/// `card.get {card}`
pub(crate) fn card_get(sh: &Shared, p: CardRefParams) -> Result<Value, Error> {
    let rel = resolve_card(sh, &p.card)?;
    let content = std::fs::read_to_string(sh.root.join(&rel).join(TASK_MD))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    let row: Option<(String, String, String)> = index::open_index_ro(&sh.root)
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT COALESCE(stage,''), COALESCE(status,''), COALESCE(file_hash,'') FROM cards WHERE path=?1",
                [&rel],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()
        });
    Ok(json!({
        "path": rel,
        "id": cs.front.id,
        "title": cs.front.title,
        "project": cs.front.project,
        "front": cs.front,
        "stage": cs.front.stage,
        "status": cs.front.status,
        "indexed": row.map(|(stage, status, file_hash)| json!({"stage":stage,"status":status,"file_hash":file_hash})),
        "markdown": content,
        "head_seq": *sh.head.borrow(),
    }))
}

/// `card.append_event {card, kind?, body?}` — 카드 주제에 남긴다. 종류는 `card.`·`msg.`·`instance.`로 시작해야 한다.
pub(crate) async fn card_append(
    cx: Cx,
    p: CardAppendEventParams,
) -> Result<CardAppendEventResult, Error> {
    let sh = cx.sh.clone();
    let rel = resolve_card(&sh, &p.card)?;
    let kind = p.kind().to_string();
    if !kind.starts_with("card.") && !kind.starts_with("msg.") && !kind.starts_with("instance.") {
        return Err(Error::invalid_params(
            "kind must start with card./msg./instance.",
        ));
    }
    let body = p.body();
    check_body(&body)?;
    // 앞 글자 검사 뒤에 쓰는 쪽 등급을 본다.
    check_writer(&cx, rpc::Method::CardAppendEvent, &kind, &body).await?;
    count_malformed(&sh, &kind, &body);
    let seqs = append(
        sh.clone(),
        vec![NewEvent::new(card_topic(&rel), kind.clone(), body)],
    )
    .await?;
    Ok(CardAppendEventResult {
        path: rel,
        kind,
        seqs,
    })
}

/// 쓰기 스레드에 명령을 보내고 응답을 기다린다.
async fn writer_call<T>(
    sh: &Shared,
    make: impl FnOnce(oneshot::Sender<Result<T, String>>) -> Cmd,
) -> Result<T, Error> {
    let (tx, rx) = oneshot::channel();
    sh.cmd
        .send(make(tx))
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    rx.await
        .map_err(|_| Error::internal("writer gone"))?
        .map_err(Error::internal)
}

/// `card.set_status {card, status}`
pub(crate) async fn card_set_status(
    cx: Cx,
    p: CardSetStatusParams,
) -> Result<CardSetStatusResult, Error> {
    let sh = &cx.sh;
    let CardSetStatusParams {
        card: needle,
        status,
    } = p;
    if CardStatus::parse(&status).is_none() {
        let ok: Vec<&str> = CardStatus::ALL.iter().map(|s| s.as_str()).collect();
        return Err(Error::invalid_params(format!(
            "status must be one of {ok:?}"
        )));
    }
    let rel = resolve_card(sh, &needle)?;
    // 읽기-고치기-쓰기는 쓰기 스레드 안에서 한다(동시 advance·set_status가 서로를 덮지 않게).
    let seqs = writer_call(sh, |reply| Cmd::SetStatus {
        card: rel.clone(),
        status: status.clone(),
        source: "rpc".into(),
        reply,
    })
    .await?;
    Ok(CardSetStatusResult {
        path: rel,
        status,
        seqs,
    })
}

/// 다음 단계로 옮긴다. 경로 끝이면 거절한다(완료는 별도 사람 절차).
/// `to`가 있으면 경로 안의 그 단계로, `expect_stage`가 있으면 지금 단계가 그것일 때만 옮긴다.
///
/// 앞으로 옮길 때는 지금 단계의 종료 조건(`policy/stages.toml`)을 먼저 본다(C1).
/// 하나라도 못 채우면 옮기지 않고 `card.exit_checked(ok=false)`를 남긴 뒤 `exit_unmet`으로 거절한다.
/// 조건이 있는 단계를 건너뛰는 이동(`to`로 두 칸 이상)도 거절한다. 뒤로 옮기는 것은 막지 않는다.
/// 조건이 없으면 예전과 똑같이 움직인다.
pub(crate) async fn card_advance(cx: Cx, p: CardAdvanceParams) -> Result<CardStageResult, Error> {
    let sh = &cx.sh;
    let rel = resolve_card(sh, &p.card)?;
    let to = p.to;
    let mut expect_stage = p.expect_stage;
    if let Some(gate) = exit_gate(sh, &rel, to.as_deref(), expect_stage.as_deref()).await? {
        // 확인한 단계에서만 옮긴다(그새 다른 이동이 있었으면 `stale`로 거절된다).
        expect_stage = Some(gate);
    }
    let r = writer_call(sh, |reply| Cmd::Advance {
        card: rel.clone(),
        to,
        expect_stage,
        reply,
    })
    .await?;
    match r {
        Advanced::Moved { stage, seqs } => Ok(CardStageResult {
            path: rel,
            stage,
            seqs,
        }),
        Advanced::Refused {
            message,
            reason,
            data,
        } => Err(Error::refused_with(message, reason, data)),
    }
}

/// 카드 앞머리를 읽는다.
fn read_front(sh: &Shared, rel: &str) -> Result<Front, Error> {
    read_card(&sh.root, rel)
        .map(|cs| cs.front)
        .map_err(|e| Error::internal(e.to_string()))
}

/// `work/<p>/<c>` → `<p>`
fn project_of(rel: &str) -> String {
    jc_core::topic::project_of_rel(rel).to_string()
}

/// 종료 조건 확인. 확인한(조건이 있던) 단계 이름을 돌려준다. 조건이 없거나 앞으로 가는 이동이 아니면 `None`.
async fn exit_gate(
    sh: &Shared,
    rel: &str,
    to: Option<&str>,
    expect_stage: Option<&str>,
) -> Result<Option<String>, Error> {
    let front = read_front(sh, rel)?;
    // 예상 단계가 다르면 쓰기 스레드가 `stale`로 거절한다. 여기서는 손대지 않는다.
    if expect_stage.is_some_and(|e| e != front.stage) {
        return Ok(None);
    }
    let cur = front.path_index;
    let target = match to {
        Some(t) => front.path.iter().position(|s| s == t),
        None => Some(cur + 1).filter(|i| *i < front.path.len()),
    };
    // 경로 밖·경로 끝·제자리·뒤로: 조건과 상관없다(거절은 쓰기 스레드가 한다).
    let Some(target) = target.filter(|t| *t > cur) else {
        return Ok(None);
    };
    let project = project_of(rel);
    let config = |e: String| Error::refused(e, Reason::ExitConfig);
    let conds = crate::stages::load(&sh.root, &project, &front.stage).map_err(config)?;
    let mut results: Vec<Value> = vec![];
    for skipped in &front.path[cur + 1..target] {
        if !crate::stages::load(&sh.root, &project, skipped)
            .map_err(config)?
            .is_empty()
        {
            results.push(json!({"kind": "skip", "stage": skipped, "ok": false,
                "detail": format!("stage {skipped} has exit conditions; advance one stage at a time")}));
        }
    }
    if conds.is_empty() && results.is_empty() {
        return Ok(None);
    }
    results.extend(
        crate::stages::evaluate(&sh.root, rel, &front.stage, &conds)
            .await
            .map_err(Error::internal)?,
    );
    let ok = results.iter().all(|r| r["ok"] == true);
    sh.append(vec![NewEvent::typed(
        card_topic(rel),
        &CardExitChecked {
            stage: front.stage.clone(),
            to: front.path[target].clone(),
            ok,
            results: results.clone(),
        },
    )])
    .await?;
    if ok {
        return Ok(Some(front.stage));
    }
    let unmet: Vec<String> = results
        .iter()
        .filter(|r| r["ok"] != true)
        .map(|r| {
            let what = match r["kind"].as_str().unwrap_or("") {
                "command" => format!("command `{}`", r["command"].as_str().unwrap_or("")),
                "report" => format!("report {}", r["report"].as_str().unwrap_or("")),
                "review" => format!("review by {}", r["review"].as_str().unwrap_or("")),
                "human" => "human approval".to_string(),
                k => k.to_string(),
            };
            format!("{what}: {}", r["detail"].as_str().unwrap_or(""))
        })
        .collect();
    let mut extra = serde_json::Map::new();
    extra.insert("stage".into(), json!(front.stage));
    extra.insert("results".into(), json!(results));
    Err(Error::refused_with(
        format!(
            "exit conditions of stage {} are not met: {}",
            front.stage,
            unmet.join("; ")
        ),
        Reason::ExitUnmet,
        extra,
    ))
}

/// `card.approve {card, note?}` — 사람이 지금 단계를 승인한다. `human = true` 조건을 채운다.
/// 사람만 부를 수 있다(에이전트 연결은 handle_ws에서 거절된다).
pub(crate) async fn card_approve(cx: Cx, p: CardApproveParams) -> Result<CardStageResult, Error> {
    let sh = &cx.sh;
    // 사람만 부르는 메서드라 `remote`(기록용 표시)는 사람 연결이 적은 것이다.
    let remote = p.remote.clone();
    let rel = resolve_card(sh, &p.card)?;
    let front = read_front(sh, &rel)?;
    let note = p.note().to_string();
    let seqs = sh
        .append(vec![NewEvent::typed(
            card_topic(&rel),
            &CardApproved {
                stage: front.stage.clone(),
                note,
                source: Source::Human,
                remote,
            },
        )])
        .await?;
    Ok(CardStageResult {
        path: rel,
        stage: front.stage,
        seqs,
    })
}

/// `card.exit_status {card}` — 지금 단계의 종료 조건과 상태. 명령은 돌리지 않는다
/// (마지막 `card.exit_checked`의 결과를 보여 주고, 없으면 "not run").
pub(crate) fn card_exit_status(
    sh: &Shared,
    p: CardRefParams,
) -> Result<CardExitStatusResult, Error> {
    let rel = resolve_card(sh, &p.card)?;
    let front = read_front(sh, &rel)?;
    let conds = match crate::stages::load(&sh.root, &project_of(&rel), &front.stage) {
        Ok(c) => c,
        Err(e) => {
            return Ok(CardExitStatusResult {
                path: rel,
                stage: front.stage,
                error: Some(e),
                ..Default::default()
            })
        }
    };
    let conn = index::open_index_ro(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    let rows = crate::stages::status(&conn, &rel, &front.stage, &conds)
        .map_err(|e| Error::internal(e.to_string()))?;
    let ok = rows.iter().all(|r| r.met());
    Ok(CardExitStatusResult {
        path: rel,
        stage: front.stage,
        conditions: rows,
        ok,
        config: Some(crate::stages::STAGES_FILE.to_string()),
        error: None,
    })
}

/// `projects.list`
pub(crate) fn projects_list(sh: &Shared, _: NoParams) -> Result<Value, Error> {
    let layout = index::scan_layout(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    let cards = card_rows(sh)?;
    let rows: Vec<Value> = layout
        .projects
        .iter()
        .map(|p| {
            let slug = p.rsplit('/').next().unwrap_or("").to_string();
            let toml = std::fs::read_to_string(sh.root.join(p).join("project.toml")).ok();
            let name = toml
                .as_deref()
                .and_then(|s| s.parse::<toml::Table>().ok())
                .and_then(|t| t.get("name").and_then(|v| v.as_str().map(String::from)))
                .unwrap_or_else(|| slug.clone());
            let n = cards
                .iter()
                .filter(|c| c.path.starts_with(&format!("{p}/")))
                .count();
            json!({"path":p,"slug":slug,"topic":project_topic(p),"name":name,"cards":n})
        })
        .collect();
    Ok(json!({"projects": rows}))
}

/// 구독: `from_seq` 뒤 이벤트를 색인에서 읽어 보낸다. 구독자별 버퍼가 없다.
pub(crate) async fn subscription(
    sh: Arc<Shared>,
    sid: u64,
    topics: Vec<String>,
    from_seq: u64,
    out: mpsc::Sender<String>,
) -> Result<()> {
    const LIMIT: i64 = 512;
    let root = sh.root.clone();
    let conn = Arc::new(Mutex::new(index::open_index_ro(&root)?));
    let (cond, args) = jc_core::topic::topic_sql(&topics, 3);
    let sql = format!(
        "SELECT seq, line FROM events WHERE seq > ?1 AND seq <= ?2 AND ({cond}) ORDER BY seq LIMIT {LIMIT}"
    );
    let mut cursor = from_seq;
    let mut head_rx = sh.head.clone();
    loop {
        let head = *head_rx.borrow_and_update();
        if head > cursor {
            let c = conn.clone();
            let sql2 = sql.clone();
            let args2 = args.clone();
            let rows: Vec<(u64, String)> =
                tokio::task::spawn_blocking(move || -> Result<Vec<(u64, String)>> {
                    let c = c.lock().unwrap();
                    let mut st = c.prepare_cached(&sql2)?;
                    let mut p: Vec<Box<dyn rusqlite::ToSql>> =
                        vec![Box::new(cursor as i64), Box::new(head as i64)];
                    for a in &args2 {
                        p.push(Box::new(a.clone()));
                    }
                    let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
                    let v = st
                        .query_map(pr.as_slice(), |r| {
                            Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(v)
                })
                .await??;
            let n = rows.len();
            let mut last = cursor;
            for (seq, line) in rows {
                // 일지 줄은 다시 쓰지 않고 그대로 붙인다(바이트가 일지와 같다).
                let params = format!(r#"{{"subscription":{sid},"event":{line}}}"#);
                let msg = rpc::notify(jc_core::proto::method::EVENTS_EVENT, &params);
                out.send(msg).await.map_err(|_| anyhow::anyhow!("closed"))?;
                sh.sent.fetch_add(1, Ordering::Relaxed);
                last = seq;
            }
            cursor = if (n as i64) < LIMIT { head } else { last };
            continue;
        }
        head_rx.changed().await?;
    }
}

// ---------- 인스턴스·권한·봇·정책 RPC ----------

/// `instances.list` → `{instances, head_seq}`
pub(crate) async fn instances_list(cx: Cx, _: NoParams) -> Result<Value, Error> {
    let mut v = json!({"instances": cx.sh.instances.list().await});
    v["head_seq"] = json!(*cx.sh.head.borrow());
    Ok(v)
}

/// `instance.start {role?, project, bot?, card?, model?, agent?, id?}` — 워커는 `card`가 꼭 있어야 한다.
/// `agent`(`claude`·`opencode`·`omp`·`pi`)는 봇이 정한 백엔드를 이번 시작에만 바꾼다.
pub(crate) async fn instance_start(cx: Cx, p: InstanceStartParams) -> Result<Value, Error> {
    let sh = &cx.sh;
    let (role, bot) = (p.role(), p.bot().to_string());
    check_name("project", &p.project)?;
    check_name("bot", &bot)?;
    let card = match role {
        Role::Worker => {
            let needle = p
                .card
                .as_deref()
                .ok_or_else(|| Error::invalid_params("params.card required"))?;
            Some(resolve_card(sh, needle)?)
        }
        Role::Orchestrator => None,
    };
    // 워크트리를 열고 준비한다(공유 링크, 새 워크트리의 셋업 명령). 셋업이 꼭 필요한데 실패하면 거절한다.
    if let Some(c) = &card {
        crate::worktree_life::prepare_card(sh, c).await?;
    }
    let id = p.id.clone().unwrap_or_else(|| {
        let tag = match role {
            Role::Worker => "w",
            Role::Orchestrator => "o",
        };
        format!("{tag}-{}", jc_core::ulid::new_id().to_lowercase())
    });
    let mut spec = crate::instances::build_spec(&sh.root, id, role, p.project, card, &bot, p.model)
        .map_err(|e| Error::invalid_params(e.to_string()))?;
    if let Some(a) = p.agent.as_deref() {
        spec.agent =
            jc_driver::AgentKind::parse(a).map_err(|e| Error::invalid_params(e.to_string()))?;
        // 바꾼 종류로 다시 확인한다(`acp`는 봇 정의의 command가 있어야 한다).
        jc_driver::agent::check_bot(spec.agent, &spec.bot, std::env::var_os("PATH"))
            .map_err(|e| Error::invalid_params(e.to_string()))?;
    }
    let info = sh.instances.start(spec).await.map_err(start_error)?;
    Ok(json!({"instance": info}))
}

/// `card.worktree_cleanup {card, force?}` → `{path, results}`. 레포마다 지웠는지, 남겼으면 왜인지.
/// `force`는 사람만 쓸 수 있다(커밋하지 않은 작업도 지운다). 에이전트 연결이 쓰면 `human_only`로
/// 거절하고 `security.refused`를 남긴다. `force` 없이는 누구나 부를 수 있다(지워도 잃는 것이 없을 때만 지운다).
pub(crate) async fn card_worktree_cleanup(
    cx: Cx,
    p: CardWorktreeCleanupParams,
) -> Result<CardWorktreeCleanupResult, Error> {
    let sh = &cx.sh;
    let force = p.force();
    if force && cx.peer.kind().await == Caller::Agent {
        let _ = sh
            .append(vec![NewEvent::typed(
                "global",
                &SecurityRefused {
                    method: rpc::Method::CardWorktreeCleanup.name().to_string(),
                    pid: cx.peer.pid(),
                    reason: Reason::HumanOnly,
                },
            )])
            .await;
        return Err(Error::refused(
            "card.worktree_cleanup with force is a human-only action (it deletes uncommitted work)",
            Reason::HumanOnly,
        ));
    }
    let rel = resolve_card(sh, &p.card)?;
    let results =
        crate::worktree_life::cleanup_card(sh, &rel, force, jc_core::proto::CleanupTrigger::Manual)
            .await?;
    Ok(CardWorktreeCleanupResult { path: rel, results })
}

/// 시작 실패를 RPC 오류로. 같은 id가 살아 있으면 `exists` 거절(부른 쪽이 고칠 일),
/// 나머지(띄우기 실패 등)는 서버 쪽 문제(-32603).
/// 에이전트를 띄우지 못한 까닭은 `data.failure`(`jc_driver::failure_code`)에 싣는다(앱이 한국어로 옮긴다).
fn start_error(e: anyhow::Error) -> Error {
    let m = e.to_string();
    if m.starts_with("instance exists") {
        return Error::refused(m, Reason::Exists);
    }
    let mut err = Error::internal(m);
    let code = jc_driver::failure_code(&e);
    if code != "other" {
        err.data = Some(serde_json::json!({ "failure": code }));
    }
    err
}

/// `instance.send {instance, text, from?}` → `{instance, sent, topic}`
/// `topic`은 받는 인스턴스의 주제(카드면 카드 주제). 봇은 자기 말을 그 주제에 남긴다.
pub(crate) async fn instance_send(
    cx: Cx,
    p: InstanceSendParams,
) -> Result<InstanceSendResult, Error> {
    let sh = &cx.sh;
    let says_human = p.is_human();
    let InstanceSendParams {
        instance: inst,
        text,
        remote,
        ..
    } = p;
    sh.instances
        .send(&inst, &text)
        .await
        .map_err(|e| Error::refused(e.to_string(), Reason::Instance))?;
    let topic = sh
        .instances
        .list()
        .await
        .into_iter()
        .find(|i| i.id == inst)
        .map(|info| instance_topic(info.card.as_deref(), &info.project));
    // 사람이 보낸 말도 이력으로 남긴다(늦게 봐도 대화 앞뒤가 이어지도록).
    // 봇이 보낸 말(`from`이 사람이 아님)은 MCP 도구가 `msg.post`로 받는 쪽 주제에 `msg.instruction`·`msg.reply`로 남긴다.
    // `from`은 부르는 쪽이 정하므로, 에이전트 연결이면 `from`과 상관없이 사람 말로 남기지 않는다
    // (에이전트가 `jadecode instance send`를 부르면 `from`이 없다). 서버는 다른 이벤트도 쓰지 않는다.
    let human = says_human && cx.peer.kind().await == Caller::Human;
    if let (true, Some(t)) = (human, &topic) {
        let _ = sh
            .append(vec![NewEvent::typed(
                t.clone(),
                &MsgHuman {
                    instance: inst.clone(),
                    text: text.clone(),
                    from: "human".into(),
                    remote,
                },
            )])
            .await;
    }
    Ok(InstanceSendResult {
        instance: inst,
        sent: true,
        topic,
    })
}

/// `instance.stop {instance}`
pub(crate) async fn instance_stop(
    cx: Cx,
    p: InstanceStopParams,
) -> Result<InstanceStopResult, Error> {
    cx.sh
        .instances
        .stop(&p.instance)
        .await
        .map_err(|e| Error::refused(e.to_string(), Reason::Instance))?;
    Ok(InstanceStopResult {
        instance: p.instance,
        stopped: true,
    })
}

/// 부른 쪽 프로세스(또는 그 조상)인 살아 있는 인스턴스. 가까운 조상부터 찾는다.
/// 없으면(사람, TCP, 서버가 띄우지 않은 프로세스) `instance` 거절이다.
pub(crate) async fn calling_instance(cx: &Cx) -> Result<crate::instances::InstanceInfo, Error> {
    let peer = cx.peer.clone();
    let pids = crate::dispatch::blocking(move || Ok(peer.ancestor_pids())).await?;
    let list = cx.sh.instances.list().await;
    pids.iter()
        .find_map(|pid| {
            list.iter()
                .find(|i| i.pid == *pid && i.state != InstanceState::Exited)
        })
        .cloned()
        .ok_or_else(|| Error::refused("caller is not a running instance", Reason::Instance))
}

/// `msg.post {msg}` — 에이전트의 말을 서버가 남긴다. 말한 쪽은 연결의 프로세스로 정한다
/// (`actor`를 부르는 쪽이 정하지 않는다).
/// - `report`·`ask`·`propose`·`error`·`escalation`·`ack`: 말한 인스턴스의 주제(카드 주제, 없으면 프로젝트 주제).
///   `report`는 카드 상태 칸도 바꾼다(`card.set_status`와 같은 길).
/// - `reply`·`instruction`: 받는 인스턴스에 먼저 전하고(실패면 `instance` 거절) 받는 쪽 주제에 남긴다.
pub(crate) async fn msg_post(cx: Cx, p: MsgPostParams) -> Result<MsgPostResult, Error> {
    let me = calling_instance(&cx).await?;
    let actor = Actor::new(me.role, me.id.clone(), me.card.clone());
    let my_topic = instance_topic(me.card.as_deref(), &me.project);
    let mut seqs = Vec::new();
    let is_reply = matches!(p.msg, AgentMsg::Reply { .. });
    let (topic, ev) = match p.msg {
        AgentMsg::Report {
            status,
            summary,
            evidence,
        } => {
            // 보고가 곧 상태 신호다. 카드가 없거나 바꾸지 못해도 보고는 남긴다(MCP `report`와 같다).
            if let Some(card) = &me.card {
                let set = CardSetStatusParams {
                    card: card.clone(),
                    status: status.card_status().as_str().to_string(),
                };
                if let Ok(r) = card_set_status(cx.clone(), set).await {
                    seqs.extend(r.seqs);
                }
            }
            let body = MsgReport {
                status: Some(status),
                summary,
                evidence: Some(json!(evidence)),
                auto: None,
                actor,
            };
            let ev = match status {
                ReportStatus::Done => NewEvent::typed(my_topic.clone(), &MsgReportDone(body)),
                _ => NewEvent::typed(my_topic.clone(), &body),
            };
            (my_topic, ev)
        }
        AgentMsg::Ask { question, options } => {
            let body = MsgAsk {
                question,
                options: Some(json!(options)),
                via: None,
                instance: None,
                actor,
            };
            (my_topic.clone(), NewEvent::typed(my_topic, &body))
        }
        AgentMsg::Propose { summary, detail } => {
            let body = MsgPropose {
                summary,
                detail,
                propose_kind: "human_procedure".into(),
                actor,
            };
            (my_topic.clone(), NewEvent::typed(my_topic, &body))
        }
        AgentMsg::Error { message } => {
            let body = MsgError { message, actor };
            (my_topic.clone(), NewEvent::typed(my_topic, &body))
        }
        AgentMsg::Escalation {
            summary,
            detail,
            escalated_from,
        } => {
            let body = MsgEscalation {
                summary,
                detail,
                escalated_from,
                actor,
            };
            (my_topic.clone(), NewEvent::typed(my_topic, &body))
        }
        AgentMsg::Ack { upto } => {
            let body = MsgAck { upto, actor };
            (my_topic.clone(), NewEvent::typed(my_topic, &body))
        }
        AgentMsg::Reply { to, text, reply_to } | AgentMsg::Instruction { to, text, reply_to } => {
            cx.sh
                .instances
                .send(&to, &text)
                .await
                .map_err(|e| Error::refused(e.to_string(), Reason::Instance))?;
            // 받는 쪽 주제(카드 대화)에 한 번만 남긴다. 받는 쪽을 모르면 내 주제에.
            let topic = cx
                .sh
                .instances
                .list()
                .await
                .into_iter()
                .find(|i| i.id == to)
                .map(|i| instance_topic(i.card.as_deref(), &i.project))
                .unwrap_or(my_topic);
            let body = MsgDirect {
                to,
                text,
                reply_to,
                actor,
            };
            let ev = if is_reply {
                NewEvent::typed(topic.clone(), &MsgReply(body))
            } else {
                NewEvent::typed(topic.clone(), &MsgInstruction(body))
            };
            (topic, ev)
        }
    };
    let kind = ev.kind.clone();
    seqs.extend(cx.sh.append(vec![ev]).await?);
    Ok(MsgPostResult { kind, topic, seqs })
}

/// `permission.request {instance, tool_name?, input?, tool_use_id?, card?}`
/// `card`가 있으면 인스턴스의 카드와 같아야 한다(다르면 `instance` 거절).
/// Claude Code의 `--permission-prompt-tool`이 부른다. 응답 계약을 그대로 돌려준다.
pub(crate) async fn permission_request(cx: Cx, p: PermissionRequestParams) -> Result<Value, Error> {
    let sh = cx.sh;
    let (inst, tool, input, tuid) = (
        p.instance.clone(),
        p.tool_name().to_string(),
        p.input(),
        p.tool_use_id().to_string(),
    );
    // 부른 쪽이 말한 카드가 인스턴스의 카드와 다르면 받지 않는다(다른 카드의 요청인 척 못 하게).
    if let Some(card) = p.card.as_deref().filter(|c| !c.is_empty()) {
        let info = sh.instances.list().await.into_iter().find(|i| i.id == inst);
        if let Some(info) = info.filter(|i| i.card.as_deref() != Some(card)) {
            return Err(Error::refused(
                format!(
                    "card {card} is not the card of instance {inst} ({})",
                    info.card.as_deref().unwrap_or("none")
                ),
                Reason::Instance,
            ));
        }
    }
    // AskUserQuestion은 권한 RPC가 곧 질문 RPC다(S2). 질문 메시지로 바꾼다.
    if tool == "AskUserQuestion" {
        return ask_user_question(sh, &inst, &input).await;
    }
    let d = sh
        .instances
        .permission(&inst, &tool, input.clone(), &tuid)
        .await;
    Ok(if d.allow {
        json!({"behavior": "allow", "updatedInput": input})
    } else {
        json!({"behavior": "deny", "message": d.message})
    })
}

/// `permission.resolve {request_seq, allow, message?}`. `allow`가 없거나 참·거짓이 아니면,
/// `request_seq`가 없으면 -32602로 거절한다(빠진 칸을 거절·seq 0으로 읽지 않는다).
pub(crate) async fn permission_resolve(
    cx: Cx,
    p: PermissionResolveParams,
) -> Result<PermissionResolveResult, Error> {
    cx.sh
        .instances
        .resolve_permission(p.request_seq, p.allow, p.message(), p.remote.clone())
        .await
        .map_err(|e| Error::refused(e.to_string(), Reason::Permission))?;
    Ok(PermissionResolveResult {
        request_seq: p.request_seq,
        allow: p.allow,
    })
}

/// `permissions.pending` — 답이 없는 `permission.requested` 줄(색인, seq 순).
/// 멈춤·재시작·시간 초과·서버 재시작(sweep_orphans)이 모두 `permission.resolved`를 남기므로
/// 색인만으로 살아 있는 대기와 맞는다.
pub(crate) async fn permissions_pending(cx: Cx, _: NoParams) -> Result<EventsPage, Error> {
    let root = cx.sh.root.clone();
    let head = *cx.sh.head.borrow();
    crate::dispatch::blocking(move || {
        let conn = index::open_index_ro(&root).map_err(|e| Error::internal(e.to_string()))?;
        let rows: Vec<Value> = index::pending_permissions(&conn)
            .map_err(|e| Error::internal(e.to_string()))?
            .into_iter()
            .filter(needs_human)
            .collect();
        Ok(EventsPage {
            events: rows,
            head_seq: head,
        })
    })
    .await
}

/// 사람 답을 기다리는 요청 줄인가. 정책이 이미 허용한 요청(`mode: auto_allow`)은 빼서
/// 어떤 클라이언트도 이미 답이 난 요청을 대기로 보이지 않게 한다. 모양을 못 읽으면 남긴다.
fn needs_human(line: &Value) -> bool {
    serde_json::from_value::<PermissionRequested>(line["body"].clone())
        .map(|b| b.needs_human())
        .unwrap_or(true)
}

/// AskUserQuestion → `msg.ask` 이벤트 → 사람/오케스트레이터가 `permission.resolve`로 답하면
/// `updatedInput.answers`로 돌려준다. 지금은 답이 오면 allow, 시간 초과면 deny.
async fn ask_user_question(sh: Arc<Shared>, inst: &str, input: &Value) -> Result<Value, Error> {
    let qs = input
        .get("questions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = qs.first().cloned().unwrap_or(json!({}));
    let q = first
        .get("question")
        .and_then(|v| v.as_str())
        .unwrap_or("질문")
        .to_string();
    let options: Vec<String> = first
        .get("options")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|o| o.get("label").and_then(|l| l.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let (topic, card) = {
        let list = sh.instances.list().await;
        match list.into_iter().find(|i| i.id == inst) {
            Some(i) => (instance_topic(i.card.as_deref(), &i.project), i.card),
            None => ("global".to_string(), None),
        }
    };
    let seqs = sh
        .append(vec![NewEvent::typed(
            topic,
            &MsgAsk {
                question: q,
                options: Some(json!(options)),
                via: Some("AskUserQuestion".into()),
                instance: Some(inst.to_string()),
                actor: Actor::new(Role::Worker, inst, card),
            },
        )])
        .await?;
    let seq = *seqs.first().unwrap_or(&0);
    // 사람 답은 `permission.resolve`로 온다. 여기서는 구현을 단순하게: 바로 deny하고
    // 질문 이벤트로 남긴다(답은 다음 턴으로 전달 — S3가 시험한 방식).
    let _ = seq;
    Ok(json!({
        "behavior": "deny",
        "message": "이 질문은 jadecode가 이벤트로 남겼다. 답이 오면 새 메시지로 전달된다. 지금은 하던 일을 계속하거나 기다려라.",
    }))
}

/// `bots.list`
pub(crate) fn bots_list(sh: &Shared, _: NoParams) -> Result<Value, Error> {
    let dir = sh.root.join("bots");
    let mut out = vec![];
    if dir.is_dir() {
        let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| Error::internal(e.to_string()))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        names.sort();
        for p in names {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            match jc_driver::spec::BotSpec::load(&p) {
                Ok(spec) => out.push(json!({
                    "name": spec.name, "dir": name, "title": spec.title,
                    "agent": spec.agent, "model": spec.model, "policy": spec.policy,
                    "instructions": spec.instructions, "skills": spec.skills,
                    "agent_name": spec.agent_name, "command": spec.command,
                })),
                Err(e) => out.push(json!({"name": name, "dir": name, "error": e.to_string()})),
            }
        }
    }
    Ok(json!({"bots": out}))
}

/// `policy.get` — 사람이 정한 값(봇 수 상한·예산·사람 절차·권한 시간 상한).
pub(crate) fn policy_get(sh: &Shared, _: NoParams) -> Result<Value, Error> {
    let p = sh.root.join(jc_core::policy::POLICY_FILE);
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let table: toml::Table = text.parse().unwrap_or_default();
    let v = serde_json::to_value(table).map_err(|e| Error::internal(e.to_string()))?;
    let mut out = json!({"policy": v, "path": p.display().to_string()});
    out["defaults"] = json!({
        "permission_timeout_min": jc_core::policy::PERMISSION_TIMEOUT_MIN,
        "human_procedures": jc_core::policy::HUMAN_PROCEDURES,
        "bots_max": jc_core::policy::BOTS_MAX,
    });
    Ok(out)
}

// ---------- 생성 RPC(서버가 돌 때 CLI가 쓴다) ----------

/// `card.add {project, title, path?, repos?, depends_on?, parent?, body?}`
/// `repos`의 항목이 `{repo, branch?, base?}` 모양이 아니면 -32602다(조용히 빼지 않는다).
/// 수집함 분류(`intake.triage`)도 이 길로 카드를 만든다.
pub(crate) async fn card_add(sh: Arc<Shared>, p: CardAddParams) -> Result<CardAddResult, Error> {
    card_add_as(sh, p, Caller::Agent).await
}

/// `card.add`를 부른 쪽에 맞춰: 원격 접속 표시(`remote`)는 사람 연결이 적었을 때만 남긴다.
pub(crate) async fn card_add_rpc(cx: Cx, p: CardAddParams) -> Result<CardAddResult, Error> {
    let who = if p.remote.is_some() {
        cx.peer.kind().await
    } else {
        Caller::Agent
    };
    card_add_as(cx.sh, p, who).await
}

async fn card_add_as(
    sh: Arc<Shared>,
    p: CardAddParams,
    who: Caller,
) -> Result<CardAddResult, Error> {
    let remote = p.remote.clone().filter(|_| who == Caller::Human);
    let path = p.path();
    let CardAddParams {
        project,
        title,
        repos,
        depends_on,
        parent,
        body,
        ..
    } = p;
    check_project(&project)?;
    let mut repos = repos.unwrap_or_default();
    for r in &repos {
        check_repo(&r.repo)?;
        // git 인자로 넘어간다: 앞 `-`(옵션), NUL·줄바꿈을 막는다(워크트리를 열 때와 같은 규칙).
        for (what, v) in [("branch", &r.branch), ("base", &r.base)] {
            jc_core::names::check_git_ref(what, v).map_err(|e| {
                Error::invalid_params(format!("bad {what} for repo {}: {e}", r.repo))
            })?;
        }
    }
    // 레포를 안 정하면 프로젝트의 레포를 쓴다(브랜치는 워크트리를 열 때 카드 이름으로 정한다).
    if repos.is_empty() {
        repos = crate::worktree::project_repos(&sh.root, &project)
            .into_iter()
            .map(|r| jc_core::taskmd::RepoRef {
                repo: r.name,
                branch: String::new(),
                base: String::new(),
            })
            .collect();
    }
    let depends_on = depends_on.unwrap_or_default();
    let nc = jc_core::NewCard {
        project,
        title,
        path,
        repos,
        depends_on,
        parent,
        body,
    };
    let root = sh.root.clone();
    let (rel, id, front) =
        tokio::task::spawn_blocking(move || jc_core::card::materialize(&root, &nc))
            .await
            .map_err(|e| Error::internal(e.to_string()))?
            .map_err(materialize_error)?;
    let (rtx, rrx) = oneshot::channel();
    sh.cmd
        .send(Cmd::RegisterCard {
            card: rel.clone(),
            reply: rtx,
        })
        .await
        .map_err(|_| Error::internal("writer gone"))?;
    let _ = rrx.await;
    let seqs = sh
        .append(vec![
            NewEvent::typed(
                card_topic(&rel),
                &CardCreated {
                    id: id.clone(),
                    title: front.title.clone(),
                    project: front.project.clone(),
                    path: front.path.clone(),
                    repos: front.repos.clone(),
                    depends_on: front.depends_on.clone(),
                    parent: front.parent.clone(),
                },
            ),
            NewEvent::typed(
                project_topic(&format!("work/{}", front.project)),
                &CardAdded {
                    card: rel.clone(),
                    id: id.clone(),
                    title: front.title.clone(),
                    remote,
                },
            ),
        ])
        .await?;
    Ok(CardAddResult {
        path: rel,
        id,
        seqs,
    })
}

/// `project.add {name, repo_path?, repo?}`
/// - `repo_path`: 사람 컴퓨터의 레포 폴더(`~/` 허용). 카드마다 여기서 워크트리를 연다.
/// - `repo`: 레포 이름(카드 폴더 아래 한 칸). 없으면 `repo_path`의 폴더 이름.
pub(crate) async fn project_add(cx: Cx, p: ProjectAddParams) -> Result<ProjectAddResult, Error> {
    let sh = cx.sh;
    let name = p.name;
    let repo_path = p
        .repo_path
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let s = match (s.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(h)) => std::path::PathBuf::from(h).join(rest),
                _ => std::path::PathBuf::from(s),
            };
            std::fs::canonicalize(&s).unwrap_or(s)
        });
    if let Some(p) = &repo_path {
        if !crate::worktree::is_git_repo(p) {
            return Err(Error::invalid_params(format!(
                "not a git repository: {}",
                p.display()
            )));
        }
    }
    let repo = p
        .repo
        .as_deref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            repo_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
        });
    // 레포 이름은 카드 폴더 아래 한 칸이 된다. 잘못된 이름을 적으면 모든 카드가 워크트리를 못 연다.
    if let Some(r) = &repo {
        check_repo(r)?;
    }
    let root = sh.root.clone();
    // CLI(`Workspace::add_project`)와 같은 규칙이어야 같은 폴더를 가리킨다.
    let slug = jc_core::workspace::slugify(&name);
    if slug.is_empty() {
        return Err(Error::invalid_params(
            "project name needs ascii letters or digits",
        ));
    }
    // 너무 긴 이름은 폴더·주제로 쓰지 않는다(다른 메서드가 같은 규칙으로 프로젝트를 받는다).
    check_project(&slug)?;
    let rel = format!("work/{slug}");
    let abs = root.join(&rel);
    if abs.exists() {
        return Err(Error::refused(
            format!("project exists: {slug}"),
            Reason::Exists,
        ));
    }
    {
        let (abs, name, slug, repo) = (abs.clone(), name.clone(), slug.clone(), repo.clone());
        let repo_path = repo_path.as_ref().map(|p| p.display().to_string());
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            std::fs::create_dir_all(&abs)?;
            jc_core::workspace::write_project_toml(
                &abs,
                &name,
                &slug,
                repo.as_deref(),
                repo_path.as_deref(),
            )
        })
        .await
        .map_err(|e| Error::internal(e.to_string()))?
        .map_err(|e| Error::internal(e.to_string()))?;
    }
    let seqs = sh
        .append(vec![NewEvent::typed(
            project_topic(&rel),
            &ProjectCreated {
                name: name.clone(),
                slug: slug.clone(),
                repos: repo.clone(),
                // 서버는 칸을 늘 쓴다(없으면 null).
                repo_path: Some(repo_path.as_ref().map(|p| p.display().to_string())),
            },
        )])
        .await?;
    Ok(ProjectAddResult {
        path: rel,
        slug,
        seqs,
    })
}

// ---------- 커넥터 RPC ----------

/// `connectors.presets`
pub(crate) async fn connectors_presets(_: Cx, _: NoParams) -> Result<Value, Error> {
    Ok(json!({"presets": crate::connectors::presets()}))
}

/// 설정 파일 읽기·쓰기 실패는 서버 쪽 문제다.
fn connector_io(e: anyhow::Error) -> Error {
    Error::internal(format!("{e:#}"))
}

/// `connectors.list` — 비밀 값을 가린 설정과 마지막 동기화 상태.
pub(crate) fn connectors_list(sh: &Shared, _: NoParams) -> Result<Value, Error> {
    use crate::connectors;
    let list = connectors::load(&sh.root).map_err(connector_io)?;
    let rows: Vec<Value> = list
        .iter()
        .map(|c| {
            let mut v = c.redacted();
            v["status"] = connectors::status_of(&c.name);
            v
        })
        .collect();
    Ok(json!({"connectors": rows, "path": connectors::config_path(&sh.root).display().to_string()}))
}

/// `connectors.save {name, project, preset, fields?}` — 사람만 부른다.
pub(crate) fn connectors_save(sh: &Shared, p: ConnectorsSaveParams) -> Result<Value, Error> {
    use crate::connectors;
    check_project(&p.project)?;
    if !sh.root.join("work").join(&p.project).is_dir() {
        return Err(Error::invalid_params(format!("no project {}", p.project)));
    }
    let c = connectors::from_preset(&p.preset, &p.name, &p.project, &p.fields())
        .map_err(|e| Error::invalid_params(format!("{e:#}")))?;
    let mut list = connectors::load(&sh.root).map_err(connector_io)?;
    list.retain(|x| x.name != p.name);
    list.push(c);
    connectors::save(&sh.root, &list).map_err(connector_io)?;
    Ok(json!({"saved": p.name}))
}

/// `connectors.remove {name}` — 사람만 부른다.
pub(crate) fn connectors_remove(sh: &Shared, p: ConnectorNameParams) -> Result<Value, Error> {
    use crate::connectors;
    let mut list = connectors::load(&sh.root).map_err(connector_io)?;
    list.retain(|x| x.name != p.name);
    connectors::save(&sh.root, &list).map_err(connector_io)?;
    Ok(json!({"removed": p.name}))
}

/// `connectors.test {name}` — 커넥터 서버에 붙어 도구 목록을 받아 본다.
pub(crate) async fn connectors_test(cx: Cx, p: ConnectorNameParams) -> Result<Value, Error> {
    use crate::connectors;
    let list = connectors::load(&cx.sh.root).map_err(connector_io)?;
    let c = list
        .iter()
        .find(|c| c.name == p.name)
        .ok_or_else(|| Error::invalid_params(format!("{} 커넥터가 없습니다", p.name)))?;
    let tools = connectors::test(c)
        .await
        .map_err(|e| connectors::refusal(&e, Reason::TestFailed, c))?;
    Ok(json!({"ok": true, "tools": tools}))
}

/// `connectors.sync {name?}` — 이름이 없으면 켜진 커넥터 모두.
pub(crate) async fn connectors_sync(cx: Cx, p: ConnectorsSyncParams) -> Result<Value, Error> {
    use crate::connectors;
    let sh = cx.sh;
    let only = p.name.as_deref();
    let list = connectors::load(&sh.root).map_err(connector_io)?;
    let mut out = vec![];
    for c in list
        .iter()
        .filter(|c| only.map(|n| n == c.name).unwrap_or(c.is_enabled()))
    {
        let r = crate::intake::sync_connector(sh.clone(), c).await;
        connectors::record(&c.name, &r);
        out.push(match r {
            Ok(n) => json!({"name": c.name, "added": n}),
            Err(e) => {
                let kind = e.data.as_ref().and_then(|d| d.get("kind")).cloned();
                json!({"name": c.name, "error": e.message, "kind": kind, "command": c.command})
            }
        });
    }
    Ok(json!({"results": out}))
}

/// 켜진 커넥터를 주기마다 동기화한다(설정 파일은 매번 다시 읽는다).
fn spawn_connector_loop(sh: Arc<Shared>) {
    tokio::spawn(async move {
        let mut last: std::collections::HashMap<String, Instant> = Default::default();
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Ok(list) = crate::connectors::load(&sh.root) else {
                continue;
            };
            for c in list.iter().filter(|c| c.is_enabled()) {
                let due = last
                    .get(&c.name)
                    .map(|t| t.elapsed() >= Duration::from_secs(c.interval_sec.max(15)))
                    .unwrap_or(true);
                if !due {
                    continue;
                }
                last.insert(c.name.clone(), Instant::now());
                let r = crate::intake::sync_connector(sh.clone(), c).await;
                crate::connectors::record(&c.name, &r);
            }
        }
    });
}

/// `agents.list` — 지원 백엔드와 설치 여부.
pub(crate) fn agents_list(sh: &Shared, _: NoParams) -> Result<Value, Error> {
    let bins = sh.agent_bins.lock().unwrap().clone();
    let mut rows: Vec<Value> = jc_driver::AgentKind::all()
        .iter()
        .map(|k| {
            let explicit = bins.get(k.as_str()).map(|s| s.as_str());
            jc_driver::any::probe(*k, explicit)
        })
        .collect();
    // 일반 ACP는 실행 파일이 봇마다 다르므로 `agent = "acp"` 봇마다 한 줄씩 붙인다.
    rows.extend(acp_bots(&sh.root).iter().map(jc_driver::any::probe_bot));
    Ok(json!({"agents": rows, "default": "claude"}))
}

/// `agent = "acp"`인 봇 정의(이름순). 읽지 못하는 봇은 건너뛴다(`bots.list`가 오류를 보인다).
fn acp_bots(root: &std::path::Path) -> Vec<jc_driver::spec::BotSpec> {
    let Ok(rd) = std::fs::read_dir(root.join("bots")) else {
        return vec![];
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.iter()
        .filter_map(|d| jc_driver::spec::BotSpec::load(d).ok())
        .filter(|b| jc_driver::AgentKind::parse(&b.agent).ok() == Some(jc_driver::AgentKind::Acp))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// server.json을 다시 쓰는 동안 읽는 쪽은 빈 파일이나 반쪽 내용을 보지 않는다.
    #[test]
    fn write_private_never_exposes_partial_file() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = std::env::temp_dir().join(format!("jc-wp-{}", jc_core::ulid::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.json");
        let text = json!({"pad": "x".repeat(64 * 1024)}).to_string();
        write_private(&path, &text).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let reader = {
            let (path, text, stop) = (path.clone(), text.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut bad = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    match std::fs::read_to_string(&path) {
                        Ok(t) if t == text => {}
                        _ => bad += 1,
                    }
                }
                bad
            })
        };
        for _ in 0..500 {
            write_private(&path, &text).unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            reader.join().unwrap(),
            0,
            "reader saw a missing or partial file"
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn card_add_disk_errors_are_internal() {
        // 디스크 오류(권한·공간·이름 길이)는 서버 쪽 문제다
        let io =
            anyhow::Error::from(std::io::Error::other("disk full")).context("create work/p1/c");
        assert_eq!(materialize_error(io).code, rpc::error_codes::INTERNAL);
        // 인자 문제(없는 프로젝트 등)는 그대로 -32602
        let bad = anyhow::anyhow!("no such project: x");
        assert_eq!(
            materialize_error(bad).code,
            rpc::error_codes::INVALID_PARAMS
        );
    }

    #[test]
    fn duplicate_instance_is_an_exists_refusal() {
        let e = start_error(anyhow::anyhow!("instance exists: w1"));
        assert_eq!(e.code, rpc::error_codes::REFUSED);
        assert_eq!(e.reason(), Some(Reason::Exists));
        let e = start_error(anyhow::anyhow!("spawn failed"));
        assert_eq!(e.code, rpc::error_codes::INTERNAL);
    }

    #[test]
    fn card_lookup_failures_carry_distinct_reasons() {
        let none = pick_card(vec![], "x").unwrap_err();
        assert_eq!(none.code, rpc::error_codes::INVALID_PARAMS);
        assert_eq!(none.reason(), Some(Reason::NotFound));
        let two = pick_card(vec!["a".into(), "b".into()], "x").unwrap_err();
        assert_eq!(two.code, rpc::error_codes::INVALID_PARAMS);
        assert_eq!(two.reason(), Some(Reason::Ambiguous));
        assert!(two.message.contains("2 cards match"), "{two}");
        assert_eq!(pick_card(vec!["a".into()], "x").unwrap(), "a");
    }
}
