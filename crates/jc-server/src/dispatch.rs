//! RPC 처리 표. 메서드 표(`jc_core::for_each_method!`)를 펼쳐 메서드마다 처리기 하나를 고른다.
//!
//! - `match`에 `_` 갈래가 없다. 표에 메서드를 더하면 여기 처리기를 더할 때까지 컴파일이 안 된다.
//! - 공통 길 하나: 사람만 하는 일 검사 → 인자 읽기(`parse_params`) → 동시 요청 허가 → 작업 띄우기
//!   (막히는 처리기는 블로킹 풀) → 응답 틀 짜기.
//! - 처리기는 표의 인자 형을 받고 결과 형을 돌려준다(`Rpc::Params`·`Rpc::Result`).

use crate::caller::{Caller, Peer};
use crate::intake;
use crate::rpc::{self, error_codes, Error, Method, Request};
use crate::server::{self, subscription, LiveSub, Shared, MAX_SUBS_PER_CONN};
use jc_core::proto::body::SecurityRefused;
use jc_core::proto::method::m;
use jc_core::proto::params::{
    from_params, EventsSubscribeParams, EventsSubscribeResult, ParamFields, Rpc,
};
use jc_core::proto::Reason;
use jc_core::NewEvent;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::future::Future;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Semaphore};

/// 연결당 동시에 처리하는 요청 수 한도.
const MAX_INFLIGHT_PER_CONN: usize = 64;
/// 막히는 작업(파일 읽기·자식 프로세스)의 응답 시간 한도.
const BLOCKING_LIMIT: Duration = Duration::from_secs(20);

/// 처리기가 받는 것: 서버 공유 상태와 부른 쪽.
#[derive(Clone)]
pub(crate) struct Cx {
    pub sh: Arc<Shared>,
    pub peer: Arc<Peer>,
}

/// 연결 하나. 구독(`events.subscribe`)은 연결에 묶이고 연결이 끝나면 멈춘다.
pub(crate) struct Conn {
    pub cx: Cx,
    /// 이 연결의 보내기 줄.
    pub out: mpsc::Sender<String>,
    pub inflight: Arc<Semaphore>,
    pub subs: Vec<tokio::task::JoinHandle<()>>,
    pub next_sub: u64,
}

/// 연결을 계속 읽을지.
pub(crate) type Flow = ControlFlow<()>;

/// 인자 JSON을 표의 인자 형으로 읽는다. 오류는 -32602:
/// 빠진 칸은 `params.<칸> required`, 모양이 틀린 칸은 `params.<칸>: <이유>`.
pub(crate) fn parse_params<P: DeserializeOwned + ParamFields>(v: &Value) -> Result<P, Error> {
    from_params(v)
}

/// 결과를 응답 틀에 담는다.
fn frame<R: Serialize>(id: &Value, r: Result<R, Error>) -> String {
    match r.and_then(|v| serde_json::to_value(v).map_err(|e| Error::internal(e.to_string()))) {
        Ok(v) => rpc::ok(id, v),
        Err(e) => rpc::err(id, e),
    }
}

/// 막히는 일을 블로킹 풀에서 돌린다. 오래 걸리면 기다리지 않고 오류로 답한다.
pub(crate) async fn blocking<T, F>(f: F) -> Result<T, Error>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, Error> + Send + 'static,
{
    match tokio::time::timeout(BLOCKING_LIMIT, tokio::task::spawn_blocking(f)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(Error::internal(e.to_string())),
        Err(_) => Err(Error::internal(format!(
            "timed out after {}s",
            BLOCKING_LIMIT.as_secs()
        ))),
    }
}

impl Conn {
    pub fn new(sh: Arc<Shared>, peer: Arc<Peer>, out: mpsc::Sender<String>) -> Self {
        Self {
            cx: Cx { sh, peer },
            out,
            inflight: Arc::new(Semaphore::new(MAX_INFLIGHT_PER_CONN)),
            subs: vec![],
            next_sub: 1,
        }
    }

    /// 연결이 끝났다: 구독을 멈춘다.
    pub fn close(&mut self) {
        for s in self.subs.drain(..) {
            s.abort();
        }
    }

    /// 바로 답한다(작업을 띄우지 않는다).
    pub async fn reply<R: Serialize>(&self, id: &Value, r: Result<R, Error>) {
        let _ = self.out.send(frame(id, r)).await;
    }

    /// 요청 하나를 처리한다. `Break`면 연결을 끝낸다.
    pub async fn dispatch(&mut self, req: Request) -> Flow {
        let Request {
            id, method, params, ..
        } = req;
        let Some(m) = Method::parse(&method) else {
            let e = Error::new(error_codes::METHOD_NOT_FOUND, format!("no method {method}"));
            self.reply::<Value>(&id, Err(e)).await;
            return Flow::Continue(());
        };
        // 사람만 하는 일은 에이전트 연결에서 거절하고 기록을 남긴다(C2).
        if m.spec().human_only && self.cx.peer.kind().await == Caller::Agent {
            self.refuse_human_only(m, &id).await;
            return Flow::Continue(());
        }
        route(self, m, id, params).await
    }

    async fn refuse_human_only(&self, m: Method, id: &Value) {
        let peer = &self.cx.peer;
        let _ = self
            .cx
            .sh
            .append(vec![NewEvent::typed(
                "global",
                &SecurityRefused {
                    method: m.name().to_string(),
                    pid: peer.pid(),
                    reason: Reason::HumanOnly,
                },
            )])
            .await;
        let e = Error::refused(
            format!(
                "{} is a human-only action and this connection comes from an agent \
                 (pid {}, a process started by the jadecode server). \
                 Ask a human to do it from the jadecode app or their own terminal.",
                m.name(),
                peer.pid().unwrap_or(0)
            ),
            Reason::HumanOnly,
        );
        self.reply::<Value>(id, Err(e)).await;
    }

    /// 공통 길: 인자를 읽고, 허가를 받고, 처리기를 작업으로 띄워 답한다.
    async fn run<M, F, Fut>(&mut self, id: Value, params: Value, f: F) -> Flow
    where
        M: Rpc,
        M::Params: Send + 'static,
        F: FnOnce(Cx, M::Params) -> Fut + Send + 'static,
        Fut: Future<Output = Result<M::Result, Error>> + Send + 'static,
    {
        let p = match parse_params::<M::Params>(&params) {
            Ok(p) => p,
            Err(e) => {
                self.reply::<Value>(&id, Err(e)).await;
                return Flow::Continue(());
            }
        };
        let Ok(permit) = self.inflight.clone().acquire_owned().await else {
            return Flow::Break(());
        };
        let (cx, out) = (self.cx.clone(), self.out.clone());
        tokio::spawn(async move {
            let r = f(cx, p).await;
            let _ = out.send(frame(&id, r)).await;
            drop(permit);
        });
        Flow::Continue(())
    }

    /// `events.subscribe {topics?, from_seq?}` — 연결에 묶인 구독. 답을 먼저 보낸 뒤 알림을 보낸다.
    async fn subscribe(&mut self, id: Value, p: EventsSubscribeParams) -> Flow {
        let (topics, from_seq) = (p.topics(), p.from_seq());
        self.subs.retain(|h| !h.is_finished());
        if self.subs.len() >= MAX_SUBS_PER_CONN {
            let e = Error::refused(
                format!("too many subscriptions (max {MAX_SUBS_PER_CONN})"),
                Reason::Limit,
            );
            self.reply::<Value>(&id, Err(e)).await;
            return Flow::Continue(());
        }
        let sh = self.cx.sh.clone();
        let head = *sh.head.borrow();
        if from_seq > head {
            let e = Error::invalid_params(format!("from_seq {from_seq} > head {head}"));
            self.reply::<Value>(&id, Err(e)).await;
            return Flow::Continue(());
        }
        let sid = self.next_sub;
        self.next_sub += 1;
        let r = EventsSubscribeResult {
            subscription: sid,
            head_seq: head,
            from_seq,
        };
        self.reply(&id, Ok(r)).await;
        let live = LiveSub::new(sh.clone());
        let out = self.out.clone();
        self.subs.push(tokio::spawn(async move {
            let _live = live;
            if let Err(e) = subscription(sh, sid, topics, from_seq, out).await {
                eprintln!("sub {sid} end: {e}");
            }
        }));
        Flow::Continue(())
    }

    /// 연결에 묶인 처리기의 인자를 읽는다. 틀리면 답하고 `None`.
    async fn params<P: DeserializeOwned + ParamFields>(&self, id: &Value, v: &Value) -> Option<P> {
        match parse_params(v) {
            Ok(p) => Some(p),
            Err(e) => {
                self.reply::<Value>(id, Err(e)).await;
                None
            }
        }
    }

    /// 막히는 처리기(색인·파일 읽기)를 블로킹 풀에서 돌린다.
    async fn run_blocking<M, F>(&mut self, id: Value, params: Value, f: F) -> Flow
    where
        M: Rpc,
        M::Params: Send + 'static,
        M::Result: Send + 'static,
        F: FnOnce(&Shared, M::Params) -> Result<M::Result, Error> + Send + 'static,
    {
        self.run::<M, _, _>(id, params, move |cx, p| async move {
            blocking(move || f(&cx.sh, p)).await
        })
        .await
    }
}

/// 비동기 처리기 `async fn(Cx, 인자) -> Result<결과, Error>`.
macro_rules! run {
    (($cn:ident, $id:ident, $p:ident), $v:ident, $f:expr) => {
        $cn.run::<m::$v, _, _>($id, $p, $f).await
    };
}

/// 막히는 처리기 `fn(&Shared, 인자) -> Result<결과, Error>`(블로킹 풀).
macro_rules! blocking {
    (($cn:ident, $id:ident, $p:ident), $v:ident, $f:path) => {
        $cn.run_blocking::<m::$v, _>($id, $p, $f).await
    };
}

/// 연결에 묶인 처리기 `Conn::f(&mut self, id, 인자) -> Flow`.
macro_rules! conn {
    (($cn:ident, $id:ident, $p:ident), $v:ident, $f:ident) => {
        match $cn.params::<<m::$v as Rpc>::Params>(&$id, &$p).await {
            Some(p) => $cn.$f($id, p).await,
            None => Flow::Continue(()),
        }
    };
}

/// 메서드마다 처리기 하나(한 줄에 하나). 표에 있는 메서드가 여기 없으면 컴파일이 안 된다.
#[rustfmt::skip]
macro_rules! handler {
    // 서버
    ($a:tt, ServerInfo) => { run!($a, ServerInfo, server::server_info) };
    ($a:tt, ServerStats) => { run!($a, ServerStats, server::server_stats) };
    // 일지
    ($a:tt, EventsAppend) => { run!($a, EventsAppend, server::events_append) };
    ($a:tt, EventsSubscribe) => { conn!($a, EventsSubscribe, subscribe) };
    ($a:tt, EventsHead) => { run!($a, EventsHead, server::events_head) };
    ($a:tt, EventsTail) => { run!($a, EventsTail, server::events_tail) };
    // 카드
    ($a:tt, CardsList) => { blocking!($a, CardsList, server::cards_list) };
    ($a:tt, CardGet) => { blocking!($a, CardGet, server::card_get) };
    ($a:tt, CardSetStatus) => { run!($a, CardSetStatus, server::card_set_status) };
    ($a:tt, CardAdvance) => { run!($a, CardAdvance, server::card_advance) };
    ($a:tt, CardApprove) => { run!($a, CardApprove, server::card_approve) };
    ($a:tt, CardExitStatus) => { blocking!($a, CardExitStatus, server::card_exit_status) };
    ($a:tt, CardAppendEvent) => { run!($a, CardAppendEvent, server::card_append) };
    ($a:tt, CardAdd) => { run!($a, CardAdd, server::card_add_rpc) };
    // 프로젝트
    ($a:tt, ProjectAdd) => { run!($a, ProjectAdd, server::project_add) };
    ($a:tt, ProjectsList) => { blocking!($a, ProjectsList, server::projects_list) };
    // 인스턴스·권한
    ($a:tt, InstancesList) => { run!($a, InstancesList, server::instances_list) };
    ($a:tt, InstanceStart) => { run!($a, InstanceStart, server::instance_start) };
    ($a:tt, InstanceSend) => { run!($a, InstanceSend, server::instance_send) };
    ($a:tt, InstanceStop) => { run!($a, InstanceStop, server::instance_stop) };
    ($a:tt, PermissionRequest) => { run!($a, PermissionRequest, server::permission_request) };
    ($a:tt, PermissionResolve) => { run!($a, PermissionResolve, server::permission_resolve) };
    ($a:tt, PermissionsPending) => { run!($a, PermissionsPending, server::permissions_pending) };
    // 봇·백엔드·정책
    ($a:tt, BotsList) => { blocking!($a, BotsList, server::bots_list) };
    ($a:tt, AgentsList) => { blocking!($a, AgentsList, server::agents_list) };
    ($a:tt, PolicyGet) => { blocking!($a, PolicyGet, server::policy_get) };
    // 수집함
    ($a:tt, IntakeAdd) => { run!($a, IntakeAdd, intake::add) };
    ($a:tt, IntakeList) => { blocking!($a, IntakeList, intake::list) };
    ($a:tt, IntakeGet) => { run!($a, IntakeGet, intake::get) };
    ($a:tt, IntakeTriage) => { run!($a, IntakeTriage, intake::triage) };
    ($a:tt, IntakeClose) => { run!($a, IntakeClose, intake::close) };
    ($a:tt, IntakeReply) => { run!($a, IntakeReply, intake::reply) };
    ($a:tt, IntakeSyncGithub) => { run!($a, IntakeSyncGithub, intake::sync_github) };
    // 커넥터
    ($a:tt, ConnectorsList) => { blocking!($a, ConnectorsList, server::connectors_list) };
    ($a:tt, ConnectorsPresets) => { run!($a, ConnectorsPresets, server::connectors_presets) };
    ($a:tt, ConnectorsSave) => { blocking!($a, ConnectorsSave, server::connectors_save) };
    ($a:tt, ConnectorsRemove) => { blocking!($a, ConnectorsRemove, server::connectors_remove) };
    ($a:tt, ConnectorsSync) => { run!($a, ConnectorsSync, server::connectors_sync) };
    ($a:tt, ConnectorsTest) => { run!($a, ConnectorsTest, server::connectors_test) };
    ($a:tt, MsgPost) => { run!($a, MsgPost, server::msg_post) };
    // PR
    ($a:tt, CardPrOpen) => { run!($a, CardPrOpen, crate::pr::open) };
    ($a:tt, CardPrStatus) => { run!($a, CardPrStatus, crate::pr::status) };
    // 워크트리
    ($a:tt, CardWorktreeCleanup) => { run!($a, CardWorktreeCleanup, server::card_worktree_cleanup) };
    // 확인 요청
    ($a:tt, InboxList) => { run!($a, InboxList, crate::inbox::list) };
}

/// 메서드 표를 펼쳐 `match Method`를 만든다(`_` 갈래 없음).
macro_rules! server_dispatch {
    ($( ($v:ident, $n:literal, $p:ty, $r:ty) ),* $(,)?) => {
        async fn route(cn: &mut Conn, method: Method, id: Value, params: Value) -> Flow {
            match method {
                $( Method::$v => handler!((cn, id, params), $v), )*
            }
        }
    };
}

jc_core::for_each_method!(server_dispatch);
