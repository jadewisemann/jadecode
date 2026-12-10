//! 인스턴스 관리자: 봇 인스턴스를 띄우고, 턴을 넣고, 이벤트를 일지로 옮기고, 죽으면 이어 붙인다.
//!
//! 스파이크 반영(S1·S2·S3):
//! - 인스턴스당 `claude` 프로세스는 하나(R-a). 죽으면 같은 카드 폴더에서 `--resume`.
//! - 시작 때 init의 `mcp_servers[]`에 `jadecode`가 `connected`가 아니면 바로 실패로 두고 다시 띄운다(S2).
//! - 턴이 도구 호출 없이 끝났고 `report`가 없었으면 마지막 응답을 `report(auto)`로 남긴다.
//!   단 자동 기록은 **깨우지 않는다**(S3 규칙 1).
//! - 오케스트레이터는 깨우는 이벤트를 0.3초 모아 다이제스트 사용자 턴으로 받는다(S3 H2).

use anyhow::{Context, Result};
use jc_core::index;
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use jc_driver::acp::AcpPermission;
use jc_driver::any::{AgentDriver, SpawnHooks};
use jc_driver::proc::{instance_dir, DriverConfig};
use jc_driver::spec::{BotSpec, PermissionPolicy};
use jc_driver::stream::AssistantBlock;
use jc_driver::stream::DriverEvent;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Worker,
    Orchestrator,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Worker => "worker",
            Role::Orchestrator => "orchestrator",
        }
    }
    pub fn parse(s: &str) -> Self {
        if s == "orchestrator" {
            Role::Orchestrator
        } else {
            Role::Worker
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstanceSpec {
    pub id: String,
    pub role: Role,
    pub project: String,
    /// 카드 상대 경로(`work/<p>/<c>`). 오케스트레이터는 없음.
    pub card: Option<String>,
    pub bot_dir: PathBuf,
    pub bot: BotSpec,
    pub policy: PermissionPolicy,
    pub session_id: String,
    pub cwd: PathBuf,
    pub add_dirs: Vec<PathBuf>,
    /// 사람이 정한 값: 승인 없이 허용할 도구 규칙. 비면 규칙 밖은 사람에게 묻는다.
    pub auto_allow: Vec<String>,
    /// 사람 답을 기다리는 상한(분). CLI 무응답 중단(1800초)보다 짧아야 한다.
    pub permission_timeout_min: u64,
    /// 어느 에이전트로 돌릴지(봇 정의가 정한다).
    pub agent: jc_driver::AgentKind,
    /// 실행 파일 경로(없으면 PATH).
    pub bin: Option<String>,
    /// 재시작 때 다시 쓰는 설정(비어 있으면 task가 채운다).
    pub driver_config: DriverConfig,
    pub hooks: SpawnHooks,
    /// 첫 브리프 끝에 덧붙이는 글(여러 에이전트 비교의 "너는 시도 k다" 같은 것). 보통 비어 있다.
    pub extra_brief: String,
    /// 실행 프로필(`launch_profiles`)이 준 추가 CLI 인자·환경 변수와 그 이름. 보통 비어 있다.
    pub extra_args: Vec<String>,
    pub extra_env: BTreeMap<String, String>,
    pub profile: Option<String>,
    /// 준비 스크립트(`run_scripts`)가 끝날 때까지 첫 브리프를 미룬다. 받은 글은 브리프 끝에 붙는다.
    pub setup_gate: Option<SetupGate>,
}

/// 준비 스크립트가 끝나면 브리프에 붙일 글을 보내는 수신자(한 번만 꺼낸다).
pub type SetupGate = Arc<Mutex<Option<oneshot::Receiver<String>>>>;

impl InstanceSpec {
    pub fn journal_topic(&self) -> String {
        match (&self.card, self.role) {
            (Some(c), _) => card_topic(c),
            (None, _) => format!("project/{}", self.project),
        }
    }
    pub fn cwd_label(&self) -> String {
        self.cwd.display().to_string()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceInfo {
    pub id: String,
    pub role: String,
    pub project: String,
    pub card: Option<String>,
    pub bot: String,
    pub agent: String,
    pub model: Option<String>,
    pub session_id: String,
    pub pid: u32,
    pub state: String,
    pub turns: u64,
    pub started_ms: u64,
    pub last_report: Option<String>,
}

/// 인스턴스에 보내는 명령.
enum InstMsg {
    Prompt {
        text: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Stop {
        reply: oneshot::Sender<Result<()>>,
    },
}

/// 관리자에 보내는 명령.
pub enum ManagerMsg {
    Start {
        spec: Box<InstanceSpec>,
        reply: oneshot::Sender<Result<InstanceInfo>>,
    },
    Send {
        instance: String,
        text: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Stop {
        instance: String,
        reply: oneshot::Sender<Result<()>>,
    },
    List {
        reply: oneshot::Sender<Vec<InstanceInfo>>,
    },
    /// 권한 RPC. 정책으로 답하고, 규칙 밖이면 사람에게 올린다.
    Permission {
        instance: String,
        tool: String,
        input: Value,
        tool_use_id: String,
        reply: oneshot::Sender<PermissionDecision>,
    },
    /// 사람(또는 오케스트레이터)이 권한 요청에 답했다.
    ResolvePermission {
        request_seq: u64,
        allow: bool,
        message: String,
        actor: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Stats {
        reply: oneshot::Sender<Value>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct PermissionDecision {
    pub allow: bool,
    pub message: String,
    pub seq: Option<u64>,
}

struct Live {
    tx: mpsc::Sender<InstMsg>,
    info: Arc<Mutex<InstanceInfo>>,
}

pub struct InstanceManager {
    tx: mpsc::Sender<ManagerMsg>,
    pub instances_dir: PathBuf,
}

impl InstanceManager {
    pub fn spawn(
        root: PathBuf,
        store_cmd: mpsc::Sender<crate::server::Cmd>,
        claude_bin: String,
        mcp_bin: PathBuf,
        socket: PathBuf,
        wake_interval: Duration,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<ManagerMsg>(512);
        let instances_dir = root.join(".jadecode/instances");
        let mgr = Manager {
            root: root.clone(),
            live: HashMap::new(),
            pending_perms: Arc::new(Mutex::new(HashMap::new())),
            store_cmd: store_cmd.clone(),
            claude_bin,
            mcp_bin,
            socket,
            wake_cursor: HashMap::new(),
            started: jc_core::event::now_ms(),
        };
        tokio::spawn(mgr.run(rx, wake_interval));
        Self { tx, instances_dir }
    }

    pub async fn start(&self, spec: InstanceSpec) -> Result<InstanceInfo> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ManagerMsg::Start {
                spec: Box::new(spec),
                reply: tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("manager gone"))?;
        rx.await?
    }

    pub async fn send(&self, instance: &str, text: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ManagerMsg::Send {
                instance: instance.to_string(),
                text: text.to_string(),
                reply: tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("manager gone"))?;
        rx.await?
    }

    pub async fn stop(&self, instance: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ManagerMsg::Stop {
                instance: instance.to_string(),
                reply: tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("manager gone"))?;
        rx.await?
    }

    pub async fn list(&self) -> Vec<InstanceInfo> {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ManagerMsg::List { reply: tx }).await.is_err() {
            return vec![];
        }
        rx.await.unwrap_or_default()
    }

    pub async fn permission(
        &self,
        instance: &str,
        tool: &str,
        input: Value,
        tool_use_id: &str,
    ) -> PermissionDecision {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ManagerMsg::Permission {
                instance: instance.to_string(),
                tool: tool.to_string(),
                input,
                tool_use_id: tool_use_id.to_string(),
                reply: tx,
            })
            .await
            .is_err()
        {
            return PermissionDecision {
                allow: false,
                message: "권한 서버 없음".into(),
                seq: None,
            };
        }
        rx.await.unwrap_or(PermissionDecision {
            allow: false,
            message: "권한 처리 중단".into(),
            seq: None,
        })
    }

    pub async fn resolve_permission(
        &self,
        seq: u64,
        allow: bool,
        message: &str,
        actor: &str,
    ) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ManagerMsg::ResolvePermission {
                request_seq: seq,
                allow,
                message: message.to_string(),
                actor: actor.to_string(),
                reply: tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("manager gone"))?;
        rx.await?
    }

    pub async fn stats(&self) -> Value {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(ManagerMsg::Stats { reply: tx }).await.is_err() {
            return json!({});
        }
        rx.await.unwrap_or_else(|_| json!({}))
    }
}

/// 권한 대기자들: 요청 seq → 답을 기다리는 송신자.
/// 답을 기다리는 권한 요청: (허용, 메시지, 답한 주체).
type PendingPerms = Arc<Mutex<HashMap<u64, oneshot::Sender<(bool, String, String)>>>>;

/// 대기자가 아직 자리를 잡지 않은 답을 다시 찾아보는 횟수(10ms 간격, 모두 2초).
const PERM_LATE_TRIES: u32 = 200;

struct Manager {
    root: PathBuf,
    live: HashMap<String, Live>,
    /// 권한 요청 seq → 응답자. 사람 답을 기다리는 일은 별도 태스크로 넘긴다
    /// (관리자 루프가 막히면 깨우기·메시지가 모두 멈춘다).
    pending_perms: PendingPerms,
    store_cmd: mpsc::Sender<crate::server::Cmd>,
    claude_bin: String,
    mcp_bin: PathBuf,
    socket: PathBuf,
    /// 오케스트레이터별 마지막으로 다이제스트한 seq
    wake_cursor: HashMap<String, u64>,
    started: u64,
}

impl Manager {
    async fn emit(&self, events: Vec<NewEvent>) -> Result<Vec<u64>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let (tx, rx) = oneshot::channel();
        self.store_cmd
            .send(crate::server::Cmd::Append { events, reply: tx })
            .await
            .map_err(|_| anyhow::anyhow!("writer gone"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("writer gone"))?
            .map_err(|e| anyhow::anyhow!(e))
    }

    async fn run(mut self, mut rx: mpsc::Receiver<ManagerMsg>, wake_interval: Duration) {
        let mut tick = tokio::time::interval(wake_interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                msg = rx.recv() => {
                    let Some(msg) = msg else { break };
                    self.handle(msg).await;
                }
                _ = tick.tick() => {
                    self.wake_loop().await;
                }
            }
        }
        // 종료 시 인스턴스 정리
        let ids: Vec<String> = self.live.keys().cloned().collect();
        for id in ids {
            if let Some(l) = self.live.remove(&id) {
                let (tx, _rx) = oneshot::channel();
                let _ = l.tx.send(InstMsg::Stop { reply: tx }).await;
            }
        }
    }

    async fn handle(&mut self, msg: ManagerMsg) {
        match msg {
            ManagerMsg::Start { spec, reply } => {
                let r = self.start(*spec).await;
                let _ = reply.send(r);
            }
            ManagerMsg::Send {
                instance,
                text,
                reply,
            } => {
                let r = match self.live.get(&instance) {
                    Some(l) => {
                        let (tx, rx) = oneshot::channel();
                        match l.tx.send(InstMsg::Prompt { text, reply: tx }).await {
                            Ok(_) => rx
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("instance gone"))),
                            Err(_) => Err(anyhow::anyhow!("instance gone")),
                        }
                    }
                    None => Err(anyhow::anyhow!("no such instance: {instance}")),
                };
                let _ = reply.send(r);
            }
            ManagerMsg::Stop { instance, reply } => {
                let r = match self.live.remove(&instance) {
                    Some(l) => {
                        let (tx, rx) = oneshot::channel();
                        let _ = l.tx.send(InstMsg::Stop { reply: tx }).await;
                        rx.await
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("instance gone")))
                    }
                    None => Err(anyhow::anyhow!("no such instance: {instance}")),
                };
                let _ = reply.send(r);
            }
            ManagerMsg::List { reply } => {
                let v = self.infos();
                let _ = reply.send(v);
            }
            ManagerMsg::Permission {
                instance,
                tool,
                input,
                tool_use_id,
                reply,
            } => {
                // 답을 기다리는 동안 관리자 루프를 막지 않는다.
                let root = self.root.clone();
                let store_cmd = self.store_cmd.clone();
                let pending = self.pending_perms.clone();
                let infos = self.infos();
                let timeout_min = infos
                    .iter()
                    .find(|i| i.id == instance)
                    .map(|i| self.permission_timeout_for(i))
                    .unwrap_or(25);
                tokio::spawn(async move {
                    let d = decide_permission_task(
                        root,
                        store_cmd,
                        pending,
                        infos,
                        instance,
                        tool,
                        input,
                        tool_use_id,
                        timeout_min,
                    )
                    .await;
                    let _ = reply.send(d);
                });
            }
            ManagerMsg::ResolvePermission {
                request_seq,
                allow,
                message,
                actor,
                reply,
            } => {
                let taken = self.pending_perms.lock().unwrap().remove(&request_seq);
                match taken {
                    Some(tx) => {
                        let r = tx
                            .send((allow, message, actor))
                            .map_err(|_| anyhow::anyhow!("waiter gone"));
                        let _ = reply.send(r);
                    }
                    None => {
                        // `permission.requested`가 기록된 뒤 대기자가 자리를 잡기 전에 답이 올 수
                        // 있다(클라이언트가 이벤트를 보자마자 답할 때). 관리자 루프를 막지 않고
                        // 잠깐 더 기다렸다가 넘긴다. 끝내 없으면 예전처럼 오류다.
                        let pending = self.pending_perms.clone();
                        tokio::spawn(async move {
                            for _ in 0..PERM_LATE_TRIES {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                                let taken = pending.lock().unwrap().remove(&request_seq);
                                if let Some(tx) = taken {
                                    let r = tx
                                        .send((allow, message, actor))
                                        .map_err(|_| anyhow::anyhow!("waiter gone"));
                                    let _ = reply.send(r);
                                    return;
                                }
                            }
                            let _ = reply
                                .send(Err(anyhow::anyhow!("no pending permission {request_seq}")));
                        });
                    }
                }
            }
            ManagerMsg::Stats { reply } => {
                let (tx, rx) = oneshot::channel();
                let _ = self
                    .store_cmd
                    .send(crate::server::Cmd::Stats { reply: tx })
                    .await;
                let mut v = rx.await.unwrap_or_else(|_| json!({}));
                v["instances"] = json!(self.infos());
                v["pending_permissions"] = json!(self.pending_perms.lock().unwrap().len());
                v["manager_uptime_ms"] =
                    json!(jc_core::event::now_ms().saturating_sub(self.started));
                let _ = reply.send(v);
            }
        }
    }

    fn infos(&self) -> Vec<InstanceInfo> {
        let mut v: Vec<InstanceInfo> = self
            .live
            .values()
            .map(|l| l.info.lock().unwrap().clone())
            .collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    async fn start(&mut self, mut spec: InstanceSpec) -> Result<InstanceInfo> {
        if self.live.contains_key(&spec.id) {
            anyhow::bail!("instance exists: {}", spec.id);
        }
        if spec.role == Role::Worker && spec.card.is_none() {
            anyhow::bail!("worker needs a card");
        }
        let dir = instance_dir(&self.root, &spec.id);
        std::fs::create_dir_all(&dir)?;
        let cfg = DriverConfig {
            cwd: spec.cwd.clone(),
            session_id: spec.session_id.clone(),
            bot_dir: spec.bot_dir.clone(),
            bot: spec.bot.clone(),
            policy: spec.policy.clone(),
            mcp_command: self.mcp_bin.display().to_string(),
            mcp_args: vec![
                "--socket".into(),
                self.socket.display().to_string(),
                "--role".into(),
                spec.role.as_str().into(),
                "--instance".into(),
                spec.id.clone(),
                "--project".into(),
                spec.project.clone(),
            ]
            .into_iter()
            .chain(
                spec.card
                    .clone()
                    .map(|c| vec!["--card".into(), c])
                    .unwrap_or_default(),
            )
            // 켜진 기능 깃발에 따라 봇 도구가 늘어난다(맥락 파일·하위 카드). 꺼져 있으면 붙이지 않는다.
            .chain({
                let f = crate::projects::mcp_features(&self.root);
                if f.is_empty() {
                    vec![]
                } else {
                    vec!["--features".into(), f.join(",")]
                }
            })
            .collect(),
            // 실행 프로필의 환경 변수(없으면 빈 것 — 예전과 같다).
            mcp_env: spec.extra_env.clone(),
            add_dirs: spec.add_dirs.clone(),
            resume: false,
            bin: spec.bin.clone().or_else(|| {
                if spec.agent == jc_driver::AgentKind::Claude {
                    Some(self.claude_bin.clone())
                } else {
                    None
                }
            }),
            state_dir: Some(dir.clone()),
            max_turns: None,
            extra_args: spec.extra_args.clone(),
            // 원본 출력 보기(`raw_output`)가 켜져 있을 때만 stdout을 그대로 남긴다.
            raw_log: crate::features::is_on(&self.root, jc_core::features::ids::RAW_OUTPUT)
                .then(|| crate::insight::raw_path(&dir)),
            agent: spec.agent,
            socket: self.socket.clone(),
            instance_id: spec.id.clone(),
            project: spec.project.clone(),
            card: spec.card.clone(),
            workspace: self.root.clone(),
        };
        // ACP·Pi는 클라이언트 콜백이 필요하다(권한·파일 쓰기).
        let hooks = self.hooks_for(&spec);
        let driver = AgentDriver::spawn(cfg.clone(), hooks.clone()).await?;
        // 재시작 때 같은 설정·콜백을 다시 쓴다.
        spec.driver_config = cfg;
        spec.hooks = hooks;
        let info = Arc::new(Mutex::new(InstanceInfo {
            id: spec.id.clone(),
            role: spec.role.as_str().into(),
            project: spec.project.clone(),
            card: spec.card.clone(),
            bot: spec.bot.name.clone(),
            agent: spec.agent.as_str().into(),
            model: spec.bot.model.clone(),
            session_id: spec.session_id.clone(),
            pid: driver.pid(),
            state: "starting".into(),
            turns: 0,
            started_ms: jc_core::event::now_ms(),
            last_report: None,
        }));
        let (tx, rx) = mpsc::channel::<InstMsg>(128);
        self.live.insert(
            spec.id.clone(),
            Live {
                tx,
                info: info.clone(),
            },
        );
        let mut started = json!({
            "instance": spec.id,
            "role": spec.role.as_str(),
            "bot": spec.bot.name,
            "bot_model": spec.bot.model,
            "session_id": spec.session_id,
            "pid": driver.pid(),
            "agent": spec.agent.as_str(),
            "protocol": spec.agent.protocol().as_str(),
            "cwd": spec.cwd_label(),
            "card": spec.card,
            "policy": spec.policy.default_mode,
        });
        if let Some(p) = &spec.profile {
            started["profile"] = json!(p);
        }
        if spec.setup_gate.is_some() {
            started["preparing"] = json!(true);
        }
        let seqs = self
            .emit(vec![NewEvent::new(
                spec.journal_topic(),
                "instance.started",
                started,
            )])
            .await?;
        let started_seq = seqs.first().copied().unwrap_or(0);
        // 인스턴스 태스크
        let root = self.root.clone();
        let store_cmd = self.store_cmd.clone();
        let spec2 = spec.clone();
        tokio::spawn(run_instance(
            spec2,
            driver,
            rx,
            info,
            store_cmd,
            root,
            started_seq,
        ));
        Ok(self
            .live
            .get(&spec.id)
            .unwrap()
            .info
            .lock()
            .unwrap()
            .clone())
    }

    /// ACP·Pi 백엔드에 넘길 콜백(권한·파일 쓰기).
    fn hooks_for(&self, spec: &InstanceSpec) -> SpawnHooks {
        let info = InstanceInfo {
            id: spec.id.clone(),
            role: spec.role.as_str().into(),
            project: spec.project.clone(),
            card: spec.card.clone(),
            bot: spec.bot.name.clone(),
            agent: spec.agent.as_str().into(),
            model: spec.bot.model.clone(),
            session_id: spec.session_id.clone(),
            pid: 0,
            state: "starting".into(),
            turns: 0,
            started_ms: jc_core::event::now_ms(),
            last_report: None,
        };
        let root = self.root.clone();
        let store_cmd = self.store_cmd.clone();
        let pending = self.pending_perms.clone();
        let timeout_min = self.permission_timeout_for(&info);
        let perm: jc_driver::any::PermissionHook = Arc::new(move |p: AcpPermission| {
            let (tx, rx) = oneshot::channel();
            let root = root.clone();
            let store_cmd = store_cmd.clone();
            let pending = pending.clone();
            let info = info.clone();
            let input = serde_json::json!({
                "title": p.title,
                "kind": p.tool_kind,
                "toolCall": p.tool_call,
            });
            tokio::spawn(async move {
                let d = decide_permission_task(
                    root,
                    store_cmd,
                    pending,
                    vec![info.clone()],
                    info.id.clone(),
                    p.tool_kind.clone(),
                    input,
                    p.tool_call
                        .get("toolCallId")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    timeout_min,
                )
                .await;
                let _ = tx.send((d.allow, d.message));
            });
            rx
        });
        let store_cmd2 = self.store_cmd.clone();
        let topic = spec.journal_topic();
        let inst = spec.id.clone();
        let on_file: jc_driver::any::FileHook = Arc::new(move |path: &str, ok: bool| {
            let (tx, _rx) = oneshot::channel();
            let _ = store_cmd2.try_send(crate::server::Cmd::Append {
                events: vec![NewEvent::new(
                    topic.clone(),
                    "instance.file_written",
                    serde_json::json!({"instance": inst, "path": path, "ok": ok}),
                )],
                reply: tx,
            });
        });
        SpawnHooks {
            permission: Some(perm),
            on_file: Some(on_file),
        }
    }

    fn permission_timeout_for(&self, _info: &InstanceInfo) -> u64 {
        // S2: 처리기 상한(25분) < CLI 무응답 중단(1800초).
        std::fs::read_to_string(self.root.join("policy/policy.toml"))
            .ok()
            .and_then(|s| s.parse::<toml::Table>().ok())
            .and_then(|t| t.get("permission_timeout_min").and_then(|v| v.as_integer()))
            .map(|x| x.clamp(1, 25) as u64)
            .unwrap_or(25)
    }

    /// 깨우는 이벤트를 모아 오케스트레이터에게 다이제스트 턴으로 넣는다(S3).
    async fn wake_loop(&mut self) {
        let orchestrators: Vec<InstanceInfo> = self
            .infos()
            .into_iter()
            .filter(|i| i.role == "orchestrator" && i.state != "exited")
            .collect();
        if orchestrators.is_empty() {
            return;
        }
        let known: Vec<Option<u64>> = orchestrators
            .iter()
            .map(|i| self.wake_cursor.get(&i.id).copied())
            .collect();
        let root = self.root.clone();
        let scan = tokio::task::spawn_blocking(move || -> Result<WakeScan> {
            let conn = index::open_index_ro(&root)?;
            scan_wake_rows(&conn, &known)
        })
        .await
        .ok()
        .and_then(|r| r.ok());
        let Some((head, by_cursor)) = scan else {
            return;
        };

        for inst in orchestrators {
            // 처음 보는 오케스트레이터는 지금 head부터 본다(과거 이벤트를 몰아 받지 않는다).
            let Some(cursor) = self.wake_cursor.get(&inst.id).copied() else {
                self.wake_cursor.insert(inst.id.clone(), head);
                continue;
            };
            let Some(rows) = by_cursor.get(&cursor) else {
                continue;
            };
            let prefix = format!("project/{}", inst.project);
            let review_on =
                crate::features::is_on(&self.root, jc_core::features::ids::REVIEW_RETURN);
            let mail_on =
                crate::features::is_on(&self.root, jc_core::features::ids::COORDINATOR_MAIL);
            let mut picked: Vec<(u64, String, Value)> = vec![];
            let mut max_seq = cursor;
            for (seq, topic, kind, line) in rows {
                if *seq <= cursor {
                    continue;
                }
                max_seq = max_seq.max(*seq);
                if !(topic == &prefix || topic.starts_with(&format!("{prefix}/"))) {
                    continue;
                }
                if !is_wake_kind(kind) {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                // 자기 자신이 낸 이벤트는 깨우지 않는다.
                if v["body"]["actor"]["role"].as_str() == Some("orchestrator") {
                    continue;
                }
                // 여러 에이전트 비교의 시도는 사람이 고른다. 시도의 보고·끝남으로는 깨지 않는다.
                if v["body"]["actor"]["instance"]
                    .as_str()
                    .or_else(|| v["body"]["instance"].as_str())
                    .is_some_and(crate::bestof::is_attempt)
                {
                    continue;
                }
                // 자동 기록(report auto)은 깨우지 않는다(S3 규칙 1).
                if kind == "msg.report" && v["body"]["auto"].as_bool().unwrap_or(false) {
                    continue;
                }
                // 완료 후 검토 대기: 사람이 먼저 본다. 끝났다는 보고와 검토 질문으로는 깨지 않고,
                // 사람이 받아 단계가 바뀌면(`card.stage_changed`) 깬다.
                // 깃발이 꺼져 있으면 `review: true`가 붙은 질문도 여느 `msg.ask`와 같다.
                if review_on && (crate::projects::is_review(&v) || kind == "msg.report_done") {
                    continue;
                }
                // 오케스트레이터끼리 메시지: 깃발이 켜져 있고 서버가 쓴 메일만 깨운다.
                if kind == "mail.received"
                    && (!mail_on || v["actor"].as_str() != Some(crate::mail::ACTOR))
                {
                    continue;
                }
                picked.push((*seq, kind.clone(), v));
            }
            if picked.is_empty() {
                if max_seq > cursor {
                    self.wake_keys_settle(&inst.id, max_seq);
                }
                continue;
            }
            let last = picked.last().map(|p| p.0).unwrap_or(max_seq);
            let digest = digest_text(&inst.project, &picked);
            let sent = match self.live.get(&inst.id) {
                Some(l) => {
                    let (tx, rx) = oneshot::channel();
                    match l
                        .tx
                        .send(InstMsg::Prompt {
                            text: digest,
                            reply: tx,
                        })
                        .await
                    {
                        Ok(_) => rx.await.map(|r| r.is_ok()).unwrap_or(false),
                        Err(_) => false,
                    }
                }
                None => false,
            };
            if sent {
                self.wake_cursor.insert(inst.id.clone(), last);
                let _ = self
                    .emit(vec![NewEvent::new(
                        format!("instance/{}", inst.id),
                        "instance.wake_digest",
                        json!({"events": picked.len(), "upto": last}),
                    )])
                    .await;
            } else {
                // 못 넣었으면 다음 tick에 다시 시도한다(이벤트는 남아 있다).
                self.wake_keys_settle(&inst.id, cursor);
            }
        }
    }

    fn wake_keys_settle(&mut self, id: &str, seq: u64) {
        self.wake_cursor.insert(id.to_string(), seq);
    }
}

type WakeRow = (u64, String, String, String);

/// 깨우기 한 번에 읽는 이벤트 수. 더 남았으면 다음 tick이 이어서 읽는다.
const WAKE_SCAN_LIMIT: i64 = 500;

type WakeScan = (u64, HashMap<u64, Vec<WakeRow>>);

/// 색인에서 head와, 아는 커서마다 그 뒤의 이벤트를 최대 `WAKE_SCAN_LIMIT`개 읽는다.
/// 오케스트레이터마다 자기 커서 뒤를 읽으므로 한 쪽이 뒤처져도 다른 쪽이 멈추지 않는다.
fn scan_wake_rows(conn: &rusqlite::Connection, known: &[Option<u64>]) -> Result<WakeScan> {
    let head: i64 = conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?;
    let mut st = conn.prepare(
        "SELECT seq, topic, kind, line FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let mut by_cursor = HashMap::new();
    for from in wake_scan_starts(known) {
        let v: Vec<WakeRow> = st
            .query_map(rusqlite::params![from as i64, WAKE_SCAN_LIMIT], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .filter_map(|x| x.ok())
            .collect();
        by_cursor.insert(from, v);
    }
    Ok((head as u64, by_cursor))
}

/// 깨우기 탐색을 시작할 seq들: 아는 커서마다 하나(중복 없이).
/// 처음 보는 오케스트레이터(커서 없음)는 읽지 않고 head에서 시작한다.
fn wake_scan_starts(known: &[Option<u64>]) -> Vec<u64> {
    let mut v: Vec<u64> = known.iter().flatten().copied().collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// 깨우는 이벤트 종류.
fn is_wake_kind(kind: &str) -> bool {
    matches!(
        kind,
        "msg.report_done"
            | "msg.ask"
            | "msg.propose"
            | "msg.error"
            | "msg.escalation"
            | "instance.exited"
            | "card.blocked_on_permission"
            | "card.stage_changed"
            | "card.file_missing"
            | "card.state_change_rejected"
            | "intake.received"
            | "card.children_done"
            | "mail.received"
    )
}

fn digest_text(project: &str, picked: &[(u64, String, Value)]) -> String {
    let mut s = format!(
        "[jadecode] 프로젝트 `{project}`에서 깨울 이벤트 {}건. 마지막 seq {}.\n\
         아래는 그동안 일어난 일이다. 필요한 행동을 하고, 처리한 마지막 seq를 `ack` 도구로 남겨라.\n",
        picked.len(),
        picked.last().map(|p| p.0).unwrap_or(0)
    );
    for (seq, kind, v) in picked {
        let b = &v["body"];
        let who = b["actor"]["instance"].as_str().unwrap_or("?");
        let card = b["actor"]["card"].as_str().unwrap_or("");
        s.push_str(&format!(
            "- #{seq} {kind} from {who}{}: {}\n",
            if card.is_empty() {
                String::new()
            } else {
                format!(" ({card})")
            },
            compact_body(b)
        ));
    }
    if picked.iter().any(|p| p.1 == "intake.received") {
        s.push_str(
            "\n새 수집 항목(intake.received)이 있다. `intake_get`으로 원문을 읽고 `intake_triage`로 분류하라: \
             코드 작업이면 decision=card(제목, 2~5문장 brief, done_when을 직접 써서 원문 없이도 일할 수 있게), \
             할 일이 아니면 decision=archive. 카드를 만들면 필요할 때 `instance_start`로 워커를 붙여라.",
        );
    }
    if picked.iter().any(|p| p.1 == "mail.received") {
        s.push_str(crate::mail::DIGEST_NOTE);
    }
    s.push_str(&format!(
        "\n필요하면 `send`·`reply`로 인스턴스에 지시하고, 사람 결정이 필요하면 `escalate`를 써라. 마지막 seq: {}",
        picked.last().map(|p| p.0).unwrap_or(0)
    ));
    s
}

fn compact_body(b: &Value) -> String {
    let pick = |k: &str| b.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mut parts = vec![];
    for k in [
        "id",
        "source",
        "title",
        "status",
        "summary",
        "question",
        "message",
        "text",
        "from",
        "to",
        "from_project",
    ] {
        let v = pick(k);
        if !v.is_empty() {
            parts.push(format!("{k}={v}"));
        }
    }
    if parts.is_empty() {
        let s = b.to_string();
        s.chars().take(200).collect()
    } else {
        parts.join(" ")
    }
}

/// 상태 갱신은 짧게 잡는다(잠금이 await를 넘지 않게).
fn set_info(info: &Mutex<InstanceInfo>, f: impl FnOnce(&mut InstanceInfo)) {
    f(&mut info.lock().unwrap());
}

/// 인스턴스 하나의 실행 루프. 프로세스가 죽으면 같은 폴더에서 `--resume`으로 이어 붙인다.
async fn run_instance(
    spec: InstanceSpec,
    mut driver: AgentDriver,
    mut rx: mpsc::Receiver<InstMsg>,
    info: Arc<Mutex<InstanceInfo>>,
    store_cmd: mpsc::Sender<crate::server::Cmd>,
    root: PathBuf,
    started_seq: u64,
) {
    let mut turns: u64 = 0;
    let mut restarts = 0u32;
    let mut stopping = false;
    // 이번 턴을 넣은 때(사용량 `usage_meter`가 켜져 있으면 턴 끝에 걸린 시간을 남긴다).
    let mut turn_t0: Option<std::time::Instant> = None;
    let mut last_report_in_turn = false;
    let mut saw_tool_in_turn = false;
    let mut last_text: Option<String> = None;
    let mut _idle_turns_without_report = 0u32;
    let _ = started_seq;

    fn emit(store_cmd: &mpsc::Sender<crate::server::Cmd>, events: Vec<NewEvent>) {
        if events.is_empty() {
            return;
        }
        let (tx, _rx) = oneshot::channel();
        let _ = store_cmd.try_send(crate::server::Cmd::Append { events, reply: tx });
    }

    let topic = spec.journal_topic();
    // 준비 스크립트를 기다린다(`run_scripts`가 워크트리를 새로 만들었을 때만). 그동안 온 지시는
    // 받아 두었다가 브리프 뒤에 넣는다. 관리자 루프는 막지 않는다(지시에는 바로 답한다).
    let gate = spec
        .setup_gate
        .as_ref()
        .and_then(|g| g.lock().ok().and_then(|mut x| x.take()));
    let mut queued: Vec<String> = vec![];
    let mut setup_note = String::new();
    if let Some(mut gate) = gate {
        set_info(&info, |i| i.state = "preparing".into());
        loop {
            tokio::select! {
                r = &mut gate => {
                    setup_note = r.unwrap_or_default();
                    break;
                }
                msg = rx.recv() => match msg {
                    Some(InstMsg::Prompt { text, reply }) => {
                        queued.push(text);
                        let _ = reply.send(Ok(()));
                    }
                    Some(InstMsg::Stop { reply }) => {
                        let r = driver.terminate().await;
                        let _ = reply.send(r);
                        set_info(&info, |i| i.state = "exited".into());
                        return;
                    }
                    None => {
                        let _ = driver.terminate().await;
                        set_info(&info, |i| i.state = "exited".into());
                        return;
                    }
                },
            }
        }
    }
    // 첫 브리프를 넣는다. 이 턴이 init을 만들고 작업을 시작한다.
    let mut brief = build_brief(&spec);
    brief.push_str(&setup_note);
    if !brief.is_empty() {
        match driver.prompt(&brief).await {
            Ok(()) => {
                turn_t0 = Some(std::time::Instant::now());
                set_info(&info, |i| i.state = "busy".into());
                emit(
                    &store_cmd,
                    vec![NewEvent::new(
                        topic.clone(),
                        "instance.briefed",
                        json!({"instance":spec.id,"chars":brief.len()}),
                    )],
                );
                for q in queued.drain(..) {
                    let _ = driver.prompt(&q).await;
                }
            }
            Err(e) => {
                emit(
                    &store_cmd,
                    vec![NewEvent::new(
                        topic.clone(),
                        "instance.failed",
                        json!({"instance":spec.id,"error":e.to_string()}),
                    )],
                );
                return;
            }
        }
    }
    loop {
        tokio::select! {
            biased;
            msg = rx.recv() => {
                match msg {
                    Some(InstMsg::Prompt { text, reply }) => {
                        match driver.prompt(&text).await {
                            Ok(_) => {
                                turn_t0.get_or_insert_with(std::time::Instant::now);
                                set_info(&info, |i| i.state = "busy".into());
                                last_report_in_turn = false;
                                saw_tool_in_turn = false;
                                let _ = reply.send(Ok(()));
                            }
                            Err(e) => { let _ = reply.send(Err(e)); }
                        }
                    }
                    Some(InstMsg::Stop { reply }) => {
                        stopping = true;
                        let r = driver.terminate().await;
                        let _ = reply.send(r);
                        break;
                    }
                    None => { stopping = true; break; }
                }
            }
            ev = driver.next_event() => {
                match ev {
                    None => {
                        // 프로세스가 끝났다.
                        if stopping { break; }
                        set_info(&info, |i| i.state = "exited".into());
                        emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.exited",
                            json!({"instance":spec.id,"turns":turns,"restarts":restarts,"reason":"process_end"}))]);
                        // claude가 한가할 때 stdin이 닫히면 정상 종료다. 아니면 다시 띄운다.
                        restarts += 1;
                        if restarts > 5 { break; }
                        let mut cfg_driver = spec.driver_config.clone();
                        cfg_driver.resume = true;
                        match AgentDriver::spawn(cfg_driver, spec.hooks.clone()).await {
                            Ok(d) => {
                                driver = d;
                                set_info(&info, |i| {
                                    i.state = "starting".into();
                                    i.pid = driver.pid();
                                });
                                emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.restarted",
                                    json!({"instance":spec.id,"resume":true,"attempt":restarts,"pid":driver.pid()}))]);
                                // 재시작 전에 밀린 지시가 있으면 한 번 넣는다.
                                let pending = format!(
                                    "[jadecode] 이전 프로세스가 끝나 같은 세션으로 다시 이어 붙였다. 카드 `{}` 작업을 이어서 하라. 진행 상황을 `report`로 남겨라.",
                                    spec.card.clone().unwrap_or_default()
                                );
                                if driver.prompt(&pending).await.is_ok() {
                                    set_info(&info, |i| i.state = "busy".into());
                                }
                            }
                            Err(e) => {
                                emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.failed",
                                    json!({"instance":spec.id,"error":e.to_string()}))]);
                                break;
                            }
                        }
                    }
                    Some(ev) => {
                        match &ev {
                            DriverEvent::Init { session_id, mcp_servers, model, .. } => {
                                let jc = mcp_servers.iter().find(|m| m.name == "jadecode");
                                // MCP를 쓰지 않는 백엔드(pi)는 "미연결"이 정상이다.
                                let connected = if !spec.agent.supports_mcp() {
                                    true
                                } else {
                                    jc.map(|m| m.status == "connected").unwrap_or(false)
                                };
                                let model2 = model.clone();
                                set_info(&info, |i| {
                                    i.state = "idle".into();
                                    if !model2.is_empty() {
                                        i.model = Some(model2);
                                    }
                                });
                                emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.init",
                                    json!({"instance":spec.id,"session_id":session_id,"model":model,
                                            "mcp_jadecode": jc.map(|m| m.status.clone()),
                                            "mcp_connected": connected}))]);
                                // MCP가 붙지 않았으면 첫 권한 요청에서 result 없이 죽는다(S2 H2). 바로 다시 띄운다.
                                if !connected {
                                    emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.mcp_missing",
                                        json!({"instance":spec.id,"servers":mcp_servers}))]);
                                    stopping = false;
                                    let mut cfg_driver = spec.driver_config.clone();
                                    cfg_driver.resume = true;
                                    restarts += 1;
                                    if restarts <= 5 {
                                        if let Ok(d) = AgentDriver::spawn(cfg_driver, spec.hooks.clone()).await {
                                            driver = d;
                                            let pid = driver.pid();
                                            set_info(&info, |i| i.pid = pid);
                                        } else { break; }
                                    } else { break; }
                                }
                            }
                            DriverEvent::Assistant { blocks, .. } => {
                                for b in blocks {
                                    match b {
                                        AssistantBlock::Text { text } => {
                                            if !text.trim().is_empty() {
                                                last_text = Some(text.clone());
                                                emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.output",
                                                    json!({"instance":spec.id,"bot":spec.bot.name,"kind":"text","text":text}))]);
                                            }
                                        }
                                        AssistantBlock::ToolUse { name, input, .. } => {
                                            saw_tool_in_turn = true;
                                            if name.contains("report") { last_report_in_turn = true; }
                                            emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.tool_use",
                                                json!({"instance":spec.id,"bot":spec.bot.name,"tool":name,"input":input}))]);
                                        }
                                        _ => {}
                                    }
                                }
                                set_info(&info, |i| i.state = "busy".into());
                            }
                            DriverEvent::Result { is_error, text, usage, num_turns, .. } => {
                                turns += 1;
                                set_info(&info, |i| {
                                    i.state = "idle".into();
                                    i.turns = turns;
                                });
                                let summary = text.clone().or_else(|| last_text.clone());
                                let mut end = json!({"instance":spec.id,"turn":turns,"num_turns":num_turns,
                                            "is_error":is_error,"usage":{"input":usage.input_tokens,"output":usage.output_tokens,
                                                "cache_create":usage.cache_creation_input_tokens,"cache_read":usage.cache_read_input_tokens,
                                                "cost_usd":usage.cost_usd,"model":usage.model},
                                            "text":summary});
                                // 사용량(`usage_meter`): 이 턴에 걸린 시간. 꺼져 있으면 예전과 같은 몸통이다.
                                let took = turn_t0.take().map(|t| t.elapsed().as_millis() as u64);
                                if let Some(ms) = took.filter(|_| crate::features::is_on(&root, jc_core::features::ids::USAGE_METER)) {
                                    end["duration_ms"] = json!(ms);
                                }
                                emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.turn_end", end)]);
                                // 도구 없는 턴은 "알겠다/기다리겠다"일 수 있다. 자동 보고는 깨우지 않는다(S3 규칙 1).
                                if !last_report_in_turn && !saw_tool_in_turn {
                                    _idle_turns_without_report += 1;
                                    if let Some(t) = &summary {
                                        emit(&store_cmd, vec![NewEvent::new(topic.clone(), "msg.report",
                                            json!({"status":"progress","summary":t,"auto":true,
                                                   "actor":{"role":"worker","instance":spec.id,"card":spec.card}}))]);
                                    }
                                } else if last_report_in_turn {
                                    _idle_turns_without_report = 0;
                                }
                                if *is_error {
                                    emit(&store_cmd, vec![NewEvent::new(topic.clone(), "instance.turn_error",
                                        json!({"instance":spec.id,"turn":turns,"text":summary}))]);
                                }
                                // 턴이 끝나면 큐에 쌓인 지시를 넣는다(오케스트레이터 메시지는 프롬프트로 온다).
                                last_report_in_turn = false;
                                saw_tool_in_turn = false;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    set_info(&info, |i| i.state = "exited".into());
    if !stopping {
        emit(
            &store_cmd,
            vec![NewEvent::new(
                topic.clone(),
                "instance.exited",
                json!({"instance":spec.id,"turns":turns,"restarts":restarts}),
            )],
        );
    }
    let _ = root;
}

/// 인스턴스에 넣는 첫 브리프. 카드 문서·단계·규칙·도구 이름을 담는다(S3: 지침에 도구 이름을 적으면
/// 모델이 바로 찾았다).
pub fn build_brief(spec: &InstanceSpec) -> String {
    let mut s = String::new();
    match (&spec.card, spec.role) {
        (Some(card), _) => {
            // 워크트리에서 일하면 cwd는 레포다. 카드 문서는 카드 폴더에 있다.
            let card_dir = spec
                .bot_dir
                .parent()
                .and_then(|b| b.parent())
                .map(|root| root.join(card))
                .filter(|d| d.join("task.md").exists())
                .unwrap_or_else(|| spec.cwd.clone());
            let p = card_dir.join("task.md");
            let doc = std::fs::read_to_string(&p).unwrap_or_default();
            let cs = jc_core::taskmd::card_state(&doc).ok();
            if card_dir == spec.cwd {
                s.push_str(&format!(
                    "[jadecode] 카드 `{card}`에서 일을 시작한다. 카드 문서는 `task.md`(이 폴더)에 있다.\n\n"
                ));
            } else {
                s.push_str(&format!(
                    "[jadecode] 카드 `{card}`에서 일을 시작한다. 지금 폴더(cwd)는 이 카드 전용 git 워크트리다(브랜치가 카드마다 따로다). \
                     코드는 여기서 고치고 커밋한다. 카드 문서는 `{}`에 있다.\n\n",
                    p.display()
                ));
            }
            if let Some(cs) = &cs {
                s.push_str(&format!(
                    "현재 단계: **{}** / 상태: {}\n경로: {}\n\n",
                    cs.front.stage,
                    cs.front.status,
                    cs.front.path.join(" → ")
                ));
            }
            s.push_str("카드 앞머리 `jadecode:` 묶음은 서버 소유다. 본문(목표·범위·완료 조건 등)은 네가 고칠 수 있다.\n\n");
            s.push_str("## 카드 문서\n\n");
            s.push_str(&doc);
            s.push_str("\n\n## 이번 턴에서 할 일\n\n");
            s.push_str("1. 카드의 목표·완료 조건을 읽고 지금 단계에서 할 일을 정한다.\n");
            s.push_str("2. 일을 한다(파일 읽기·편집, 명령 실행, 테스트).\n");
            s.push_str("3. 끝나면 `report` 도구를 부른다. status=done(단계 완료)·progress(계속)·blocked(막힘).\n");
            s.push_str("   사람 승인이 필요한 일이면 직접 하지 말고 `propose`로 올린다.\n");
            s.push_str("   답이 필요하면 `ask`로 묻고, 할 수 있는 일을 계속한다.\n");
            s.push_str("4. 이 폴더 안에서는 `cd` 대신 cwd 기준 경로를 쓰고, 파일 쓰기는 Write/Edit 도구를 쓴다.\n");
            if !spec.add_dirs.is_empty() {
                s.push_str("\n추가로 열어 준 폴더:\n");
                for d in &spec.add_dirs {
                    s.push_str(&format!("- `{}`\n", d.display()));
                }
            }
            s.push_str(&feature_brief(spec, false));
            s.push_str(&spec.extra_brief);
        }
        (None, Role::Orchestrator) => {
            let p = spec.cwd.join("project.toml");
            let doc = std::fs::read_to_string(&p).unwrap_or_default();
            s.push_str(&format!(
                "[jadecode] 프로젝트 `{}`의 오케스트레이터로 시작한다. 프로젝트 폴더는 `{}`다.\n\n",
                spec.project,
                spec.cwd.display()
            ));
            s.push_str("## project.toml\n\n");
            s.push_str(&doc);
            s.push_str("\n\n## 역할\n\n");
            s.push_str("- 사람의 의도를 받아 카드를 만들고 단계 경로를 정한다. `card_add` 도구를 쓴다(project·title, path 선택).\n");
            s.push_str("- 워커를 띄우려면 `instance_start` 도구를 쓴다(card, bot=worker).\n");
            s.push_str("- 카드를 다음 단계로 옮기려면 `card_advance`를 쓴다.\n");
            s.push_str("- 워커 메시지가 오면 다이제스트 사용자 턴으로 전달된다. 처리한 마지막 seq를 `ack`로 남긴다.\n");
            s.push_str("- 사람 결정이 필요하면 `escalate`로 올린다. 네가 승인하지 않는다.\n");
            s.push_str(
                "- 지금은 사람의 첫 지시를 기다린다. 필요하면 `read_event`로 최근 이벤트를 본다.\n",
            );
            s.push_str(&feature_brief(spec, true));
        }
        _ => {}
    }
    s
}

/// 켜진 기능 깃발에 따른 브리프 덧말(맥락 파일·조정만 하기·하위 카드·검토 대기). 모두 꺼져
/// 있으면 빈 글이다.
fn feature_brief(spec: &InstanceSpec, orchestrator: bool) -> String {
    use jc_core::features::ids;
    let Some(root) = spec.bot_dir.parent().and_then(|b| b.parent()) else {
        return String::new();
    };
    let f = crate::features::Features::for_root(root);
    let mut s = String::new();
    if f.on(ids::PROJECT_CONTEXT) {
        s.push_str(&crate::projects::context_brief(root, &spec.project));
    }
    if orchestrator && f.on(ids::STRICT_COORDINATOR) {
        s.push_str(crate::projects::coordinator_brief());
    }
    if orchestrator && f.on(ids::FAN_OUT) {
        s.push_str(crate::projects::fan_out_brief());
    }
    if f.on(ids::REVIEW_RETURN) {
        s.push_str(crate::projects::review_brief(orchestrator));
    }
    if orchestrator && f.on(ids::AUTOMATIONS) {
        s.push_str(crate::automations::brief());
    }
    if orchestrator && f.on(ids::COORDINATOR_MAIL) {
        s.push_str(&crate::mail::brief(root, &spec.project));
    }
    if f.on(ids::PR_LINKS) {
        s.push_str(crate::cardmeta::pr_brief());
    }
    if !orchestrator && (f.on(ids::DIFF_NOTES) || f.on(ids::CI_FEEDBACK)) {
        s.push_str(crate::gitwork::brief());
    }
    if f.on(ids::PAUSE_RESUME) {
        s.push_str(&crate::agentops::brief(root, orchestrator));
    }
    if f.on(ids::ATTACHMENTS) {
        s.push_str(crate::files::attach_brief());
    }
    if f.on(ids::BOT_MEMORY) {
        s.push_str(&crate::files::memory_brief(&spec.bot_dir));
    }
    s
}

/// 봇 폴더를 읽어 인스턴스 spec을 만든다(서버 RPC에서 쓴다).
pub fn build_spec(
    root: &Path,
    id: String,
    role: Role,
    project: String,
    card: Option<String>,
    bot_name: &str,
    model_override: Option<String>,
) -> Result<InstanceSpec> {
    let bot_dir = root.join("bots").join(bot_name);
    let mut bot = BotSpec::load(&bot_dir)?;
    if let Some(m) = model_override {
        bot.model = Some(m);
    }
    let agent = jc_driver::AgentKind::parse(&bot.agent)?;
    let bot_bin = bot.bin.clone();
    let policy = PermissionPolicy::load(root, &bot.policy)?;
    let cwd = match &card {
        Some(c) => root.join(c),
        None => root.join(format!("work/{project}")),
    };
    if !cwd.is_dir() {
        anyhow::bail!("cwd 없음: {}", cwd.display());
    }
    // 카드의 레포 워크트리를 열고(없으면 만든다) 함께 연다.
    let mut cwd = cwd;
    let mut add_dirs = vec![];
    if let Some(c) = &card {
        let mut trees = vec![];
        for (repo, r) in crate::worktree::ensure_card(root, c) {
            match r {
                Ok(wt) => trees.push(wt),
                Err(e) => eprintln!("jadecode: {c} 레포 {repo} 워크트리를 열지 못했다: {e}"),
            }
        }
        // 레포가 하나면 워커는 그 워크트리에서 일한다(git·빌드가 바로 된다). 카드 폴더는 함께 연다.
        if trees.len() == 1 {
            add_dirs.push(cwd.clone());
            cwd = trees.remove(0);
        } else {
            add_dirs.extend(trees);
        }
    }
    for d in &bot.add_dirs {
        let p = root.join(d);
        if p.is_dir() {
            add_dirs.push(p);
        }
    }
    // 프로젝트 맥락 파일: 워커도 맥락 폴더를 읽을 수 있게 연다(오케스트레이터는 이미 cwd 안이다).
    if card.is_some() && crate::features::is_on(root, jc_core::features::ids::PROJECT_CONTEXT) {
        let d = crate::projects::context_dir(root, &project);
        if std::fs::create_dir_all(&d).is_ok() && !add_dirs.contains(&d) {
            add_dirs.push(d);
        }
    }
    // 봇 기억 파일: 기억 폴더를 열어 봇이 읽고 덧붙이게 한다.
    if crate::features::is_on(root, jc_core::features::ids::BOT_MEMORY) {
        let d = bot_dir.join("memory");
        if std::fs::create_dir_all(&d).is_ok() && !add_dirs.contains(&d) {
            add_dirs.push(d);
        }
    }
    Ok(InstanceSpec {
        id,
        role,
        project,
        card,
        bot_dir,
        bot,
        policy,
        session_id: jc_core::ulid::uuid4(),
        cwd,
        add_dirs,
        auto_allow: vec![],
        permission_timeout_min: 25,
        agent,
        bin: bot_bin.clone(),
        driver_config: DriverConfig {
            cwd: PathBuf::new(),
            session_id: String::new(),
            bot_dir: PathBuf::new(),
            bot: BotSpec::placeholder(),
            policy: PermissionPolicy::default(),
            mcp_command: String::new(),
            mcp_args: vec![],
            mcp_env: std::collections::BTreeMap::new(),
            add_dirs: vec![],
            resume: false,
            bin: None,
            state_dir: None,
            max_turns: None,
            extra_args: vec![],
            raw_log: None,
            agent,
            socket: PathBuf::new(),
            instance_id: String::new(),
            project: String::new(),
            card: None,
            workspace: PathBuf::new(),
        },
        hooks: SpawnHooks::default(),
        extra_brief: String::new(),
        extra_args: vec![],
        extra_env: BTreeMap::new(),
        profile: None,
        setup_gate: None,
    })
}

/// 상수: 사용하지 않는 경고를 막기 위한 표시.
pub static TURN_COUNTER: AtomicU64 = AtomicU64::new(0);
pub fn _touch() -> u64 {
    TURN_COUNTER.load(Ordering::Relaxed)
}
pub fn _ctx<T>(r: anyhow::Result<T>) -> anyhow::Result<T> {
    r.context("instances")
}

/// 권한 요청 하나를 결정한다. 정책 auto_allow에 걸리면 바로 허용, 아니면 사람 답을 기다린다.
#[allow(clippy::too_many_arguments)]
async fn decide_permission_task(
    root: PathBuf,
    store_cmd: mpsc::Sender<crate::server::Cmd>,
    pending: PendingPerms,
    infos: Vec<InstanceInfo>,
    instance: String,
    tool: String,
    input: Value,
    tool_use_id: String,
    timeout_min: u64,
) -> PermissionDecision {
    let Some(info) = infos.into_iter().find(|i| i.id == instance) else {
        return PermissionDecision {
            allow: false,
            message: "unknown instance".into(),
            seq: None,
        };
    };
    let topic = match &info.card {
        Some(c) => card_topic(c),
        None => format!("project/{}", info.project),
    };
    // 조정만 하는 오케스트레이터: 쓰기·명령은 사람에게 묻지 않고 거절한다.
    let coordinator_deny = info.role == "orchestrator"
        && crate::features::is_on(&root, jc_core::features::ids::STRICT_COORDINATOR)
        && crate::projects::coordinator_denies(&tool);
    async fn emit(store_cmd: &mpsc::Sender<crate::server::Cmd>, ev: NewEvent) -> Vec<u64> {
        let (tx, rx) = oneshot::channel();
        if store_cmd
            .send(crate::server::Cmd::Append {
                events: vec![ev],
                reply: tx,
            })
            .await
            .is_err()
        {
            return vec![];
        }
        rx.await.ok().and_then(|r| r.ok()).unwrap_or_default()
    }
    async fn set_status(
        store_cmd: &mpsc::Sender<crate::server::Cmd>,
        card: String,
        status: &str,
        kind: &str,
        body: Value,
    ) {
        let (tx, _rx) = oneshot::channel();
        let _ = store_cmd
            .send(crate::server::Cmd::SetFrontRaw {
                card,
                status: Some(status.to_string()),
                stage: None,
                kind: kind.to_string(),
                body,
                reply: tx,
            })
            .await;
    }

    // 사람이 정한 auto_allow(봇 폴더 밖 policy/). 없으면 모두 사람에게 묻는다.
    let auto_list: Vec<String> = std::fs::read_to_string(
        root.join("policy/permissions")
            .join(format!("{}.toml", info.bot)),
    )
    .ok()
    .and_then(|s| s.parse::<toml::Table>().ok())
    .and_then(|t| {
        t.get("auto_allow").and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
    })
    .unwrap_or_default();
    let blob = input.to_string();
    let auto = auto_list.iter().any(|r| {
        let (name, needle) = match r.split_once(':') {
            Some((a, b)) => (a, b.trim_start_matches('*').trim()),
            None => (r.as_str(), ""),
        };
        name == tool && (needle.is_empty() || blob.contains(needle))
    });

    // 자동 승인: 켜진 프로젝트·카드면 묻지 않고 허용한다. 막을 목록에 걸리면 사람에게 묻는다.
    let auto_approve = if !auto
        && !coordinator_deny
        && crate::features::is_on(&root, jc_core::features::ids::AUTO_APPROVE)
    {
        crate::agentops::auto_decide(&root, &info.project, info.card.as_deref(), &tool, &input)
    } else {
        crate::agentops::AutoDecision::Off
    };
    if auto_approve == crate::agentops::AutoDecision::Approve {
        let seqs = emit(
            &store_cmd,
            NewEvent::new(
                topic.clone(),
                "permission.requested",
                json!({"instance":instance,"tool":tool,"tool_use_id":tool_use_id,"input":input,
                       "mode":"auto_approve"}),
            ),
        )
        .await;
        let seq = *seqs.first().unwrap_or(&0);
        let _ = emit(
            &store_cmd,
            NewEvent::new(
                topic,
                "permission.resolved",
                json!({"instance":instance,"tool":tool,"decision":"allow","source":"auto_approve",
                       "request_seq":seq}),
            )
            .with_actor("system:auto_approve"),
        )
        .await;
        return PermissionDecision {
            allow: true,
            message: "auto approve".into(),
            seq: Some(seq),
        };
    }
    if coordinator_deny {
        let seqs = emit(
            &store_cmd,
            NewEvent::new(
                topic.clone(),
                "permission.requested",
                json!({"instance":instance,"tool":tool,"tool_use_id":tool_use_id,"input":input,
                       "mode":"coordinator_deny"}),
            ),
        )
        .await;
        let seq = *seqs.first().unwrap_or(&0);
        let _ = emit(
            &store_cmd,
            NewEvent::new(
                topic,
                "permission.resolved",
                json!({"instance":instance,"tool":tool,"decision":"deny","source":"coordinator",
                       "request_seq":seq,"message":crate::projects::COORDINATOR_DENY}),
            )
            .with_actor("system:policy"),
        )
        .await;
        return PermissionDecision {
            allow: false,
            message: crate::projects::COORDINATOR_DENY.into(),
            seq: Some(seq),
        };
    }
    let timeout = Duration::from_secs(timeout_min.max(1) * 60);
    let mut req_body = json!({"instance":instance,"tool":tool,"tool_use_id":tool_use_id,"input":input,
                              "mode": if auto {"auto_allow"} else {"ask_human"}});
    if !auto {
        // 사람이 답할 수 있는 마감(휴대폰이 "n분 남음"을 보이고, 지나면 시간 초과로 거부된다).
        req_body["deadline_ts"] = json!(jc_core::event::now_ms() + timeout.as_millis() as u64);
    }
    if let crate::agentops::AutoDecision::Denied(d) = &auto_approve {
        req_body["deny_match"] = json!(d);
    }
    let seqs = emit(
        &store_cmd,
        NewEvent::new(topic.clone(), "permission.requested", req_body),
    )
    .await;
    let seq = *seqs.first().unwrap_or(&0);
    if auto {
        let _ = emit(
            &store_cmd,
            NewEvent::new(
                topic,
                "permission.resolved",
                json!({"instance":instance,"tool":tool,"decision":"allow","source":"policy","request_seq":seq}),
            )
            .with_actor("system:policy"),
        )
        .await;
        return PermissionDecision {
            allow: true,
            message: "policy allow".into(),
            seq: Some(seq),
        };
    }
    // 답을 받을 자리를 먼저 잡는다(요청이 기록되자마자 사람이 답할 수 있다).
    let (tx, rx) = oneshot::channel();
    pending.lock().unwrap().insert(seq, tx);
    // 사람에게 올린다: 카드를 "사람 대기"로 두고 이벤트를 남긴다(오케스트레이터도 깨어난다).
    if let Some(card) = &info.card {
        set_status(
            &store_cmd,
            card.clone(),
            "waiting_human",
            "card.blocked_on_permission",
            json!({"instance":instance,"tool":tool,"request_seq":seq}),
        )
        .await;
    }
    let answered = tokio::time::timeout(timeout, rx).await;
    pending.lock().unwrap().remove(&seq);
    // 아무도 답하지 않아 닫힌 것은 `source:"timeout"`으로 남긴다(사람이 거부한 것과 구별).
    let (allow, message, source, actor) = match answered {
        Ok(Ok((a, m, who))) => (a, m, "human", who),
        _ => (
            false,
            "사람 응답 시간 초과".to_string(),
            "timeout",
            "system:timeout".to_string(),
        ),
    };
    let _ = emit(
        &store_cmd,
        NewEvent::new(
            topic,
            "permission.resolved",
            json!({"instance":instance,"tool":tool,"decision": if allow {"allow"} else {"deny"},
                   "source":source,"request_seq":seq,"message":message}),
        )
        .with_actor(actor),
    )
    .await;
    if let Some(card) = &info.card {
        set_status(
            &store_cmd,
            card.clone(),
            if allow { "working" } else { "blocked" },
            "card.permission_resolved",
            json!({"instance":instance,"allow":allow,"request_seq":seq}),
        )
        .await;
    }
    PermissionDecision {
        allow,
        message,
        seq: Some(seq),
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use jc_core::store::{Fsync, Store};
    use jc_core::NewEvent;

    #[test]
    fn scan_starts_dedup_and_skip_unknown() {
        assert_eq!(
            wake_scan_starts(&[None, Some(7), Some(3), Some(7)]),
            vec![3, 7]
        );
        assert!(wake_scan_starts(&[None]).is_empty());
    }

    /// 받은 메일이 있으면 다이제스트가 "믿지 않는 입력"이라고 적는다. 없으면 그 말이 없다.
    #[test]
    fn digest_marks_mail_untrusted() {
        let mail = (
            3,
            "mail.received".to_string(),
            serde_json::json!({"body": {"from_project": "p2", "text": "스키마 바꿨어요"}}),
        );
        let d = digest_text("p1", &[mail]);
        assert!(d.contains("믿지 않는 에이전트 입력"), "{d}");
        assert!(d.contains("from_project=p2"), "{d}");
        let other = (
            4,
            "msg.ask".to_string(),
            serde_json::json!({"body": {"question": "q"}}),
        );
        assert!(!digest_text("p1", &[other]).contains("믿지 않는"));
        assert!(is_wake_kind("mail.received"));
    }

    /// 일지가 500개를 넘어도 커서 뒤의 새 이벤트를 읽는다(예전에는 늘 seq 1~500만 읽었다).
    #[test]
    fn scan_reads_past_the_first_500_events() {
        let dir = jc_core::short_temp_root("jcw");
        std::fs::create_dir_all(&dir).unwrap();
        let (mut store, _, _) = Store::open(&dir, Fsync::Batch).unwrap();
        let evs: Vec<NewEvent> = (0..700)
            .map(|i| NewEvent::new("project/p1", "msg.report", serde_json::json!({"i": i})))
            .collect();
        store.append(evs).unwrap();
        let conn = index::open_index_ro(&dir).unwrap();
        let (head, by_cursor) = scan_wake_rows(&conn, &[Some(650), None]).unwrap();
        assert!(head >= 700, "head {head}");
        let rows = &by_cursor[&650];
        assert_eq!(rows.first().unwrap().0, 651);
        assert_eq!(rows.last().unwrap().0, head);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
