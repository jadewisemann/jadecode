//! jc-server 통합 시험이 같이 쓰는 도우미: 시험 서버(`TestServer`)와 연결(`Client`).
//!
//! - `TestServer`는 짧은 임시 폴더(`TempRoot`)에 워크스페이스(프로젝트 p1, 카드 N장)를 만들고
//!   실제 유닉스 소켓(또는 TCP)에 서버를 띄운다. 버려지면 서버를 멈추고 폴더를 지운다.
//! - `Client`는 `jc_rpc` 위의 연결 하나다. 응답은 프레임 그대로(`result`·`error`) 돌려준다.

// 시험 파일마다 쓰는 도우미가 다르다.
#![allow(dead_code)]

use jc_core::store::Fsync;
use jc_core::testkit::TempRoot;
use jc_core::workspace::{CardEntry, Workspace};
use jc_core::NewCard;
use jc_rpc::{ClientError, Endpoint, FrameSink, FrameStream, Timeout};
use jc_server::{server::Bind, Caller, ServerConfig};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 응답 하나를 기다리는 한도.
pub const CALL_WAIT: Duration = Duration::from_secs(20);
/// 서버가 뜨기·붙기를 기다리는 한도.
pub const START_WAIT: Duration = Duration::from_secs(10);
/// 일지에 이벤트가 나타나기를 기다리는 한도.
pub const EVENT_WAIT: Duration = Duration::from_secs(10);
/// `events.tail`이 한 번에 주는 최대 줄 수(서버 한도).
pub const TAIL_LIMIT: u64 = 1000;

/// 즉시 끝나는 더미 실행 파일(리눅스·macOS 공통). `/bin/false`는 macOS에 없다.
pub fn dud_bin() -> String {
    if cfg!(target_os = "macos") {
        "/usr/bin/true".to_string()
    } else {
        "/bin/true".to_string()
    }
}

/// 워크스페이스 폴더를 받아 claude 실행 파일 경로를 돌려준다(가짜 claude 스크립트를 거기 쓴다).
type ClaudeFn = Box<dyn FnOnce(&Path) -> String + Send>;

/// 시험 서버 설정. `Opts::new(path)`에서 시작해 고친다.
pub struct Opts {
    /// 카드 경로(단계 이름들).
    pub path: Vec<String>,
    /// 처음에 만들 카드 수(제목 `card 0`, `card 1`, ...).
    pub cards: usize,
    /// 프로젝트 p1의 레포 이름.
    pub repo: Option<String>,
    /// `policy/stages.toml` 내용.
    pub stages: Option<String>,
    /// claude 실행 파일. 없으면 즉시 끝나는 더미(`dud_bin`)라 실제 claude는 뜨지 않는다.
    pub claude_bin: Option<ClaudeFn>,
    pub fsync: Fsync,
    pub watch: bool,
    /// 모든 연결을 이 분류로 본다(`ServerConfig::peer_override`).
    pub peer_override: Option<Caller>,
    /// 유닉스 소켓 대신 TCP(127.0.0.1, 빈 포트)에 띄운다.
    pub tcp: bool,
}

impl Opts {
    pub fn new(path: &[&str]) -> Self {
        Self {
            path: path.iter().map(|s| s.to_string()).collect(),
            cards: 1,
            repo: None,
            stages: None,
            claude_bin: None,
            fsync: Fsync::Batch,
            watch: true,
            peer_override: None,
            tcp: false,
        }
    }

    pub fn cards(mut self, n: usize) -> Self {
        self.cards = n;
        self
    }

    pub fn repo(mut self, repo: &str) -> Self {
        self.repo = Some(repo.to_string());
        self
    }

    pub fn stages(mut self, toml: Option<&str>) -> Self {
        self.stages = toml.map(str::to_string);
        self
    }

    pub fn claude_bin(mut self, f: impl FnOnce(&Path) -> String + Send + 'static) -> Self {
        self.claude_bin = Some(Box::new(f));
        self
    }

    pub fn fsync(mut self, fsync: Fsync) -> Self {
        self.fsync = fsync;
        self
    }

    pub fn watch(mut self, watch: bool) -> Self {
        self.watch = watch;
        self
    }

    pub fn peer_override(mut self, peer: Option<Caller>) -> Self {
        self.peer_override = peer;
        self
    }

    pub fn tcp(mut self) -> Self {
        self.tcp = true;
        self
    }
}

/// 떠 있는 서버 하나.
struct Running {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

/// 임시 워크스페이스 위의 시험 서버. 버려지면 서버를 끊고(abort) 폴더를 지운다.
pub struct TestServer {
    /// 짧은 임시 폴더(소켓 경로 한도 때문에 짧다).
    pub dir: PathBuf,
    /// 워크스페이스 루트(`Workspace::root`, 정규화한 경로).
    pub root: PathBuf,
    /// 유닉스 소켓 경로(TCP면 쓰지 않는다).
    pub socket: PathBuf,
    /// 처음 만든 카드들.
    pub cards: Vec<CardEntry>,
    /// 다음 `launch`가 쓸 설정. 띄우기 전에 고칠 수 있다.
    pub config: ServerConfig,
    tcp: bool,
    endpoint: Option<Endpoint>,
    run: Option<Running>,
    tmp: TempRoot,
}

impl TestServer {
    /// 워크스페이스를 만들고 서버를 띄운다. 소켓에 붙을 수 있을 때 돌아온다.
    pub async fn start(opts: Opts) -> Self {
        let mut s = Self::init(opts);
        s.launch().await;
        s
    }

    /// 워크스페이스만 만든다(서버는 `launch`로 띄운다). 띄우기 전에 파일을 고치는 시험용.
    pub fn init(opts: Opts) -> Self {
        let tmp = TempRoot::new("jcs");
        let dir = tmp.to_path_buf();
        let (mut ws, _) = Workspace::init(&dir, "test").expect("init workspace");
        ws.add_project("p1", opts.repo.as_deref())
            .expect("add project");
        for i in 0..opts.cards {
            ws.add_card(NewCard {
                project: "p1".into(),
                title: format!("card {i}"),
                path: opts.path.clone(),
                ..Default::default()
            })
            .expect("add card");
        }
        let cards = ws.cards().expect("list cards");
        if let Some(s) = &opts.stages {
            std::fs::write(dir.join("policy/stages.toml"), s).expect("write stages.toml");
        }
        let socket = dir.join(".jadecode/s.sock");
        let claude = match opts.claude_bin {
            Some(f) => f(&dir),
            None => dud_bin(),
        };
        let config = ServerConfig {
            fsync: opts.fsync,
            watch: opts.watch,
            debounce: Duration::from_millis(20),
            // TCP면 비워 둔다(서버가 연 곳을 쓴다).
            mcp_socket: if opts.tcp {
                PathBuf::new()
            } else {
                socket.clone()
            },
            claude_bin: Some(claude),
            peer_override: opts.peer_override,
            ..Default::default()
        };
        Self {
            dir,
            root: ws.root.clone(),
            socket,
            cards,
            config,
            tcp: opts.tcp,
            endpoint: None,
            run: None,
            tmp,
        }
    }

    /// 서버를 띄우고 받을 준비가 될 때까지 기다린다. 멈춘 뒤 다시 띄울 수도 있다.
    pub async fn launch(&mut self) {
        assert!(self.run.is_none(), "server is already running");
        let bind = if self.tcp {
            Bind::Tcp("127.0.0.1".into(), 0)
        } else {
            Bind::Unix(self.socket.clone())
        };
        let (stop, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Value>();
        let (root, cfg) = (self.dir.clone(), self.config.clone());
        let task = tokio::spawn(async move {
            jc_server::serve_until(
                root,
                bind,
                cfg,
                move |b| {
                    let _ = ready_tx.send(b.endpoint());
                },
                async move {
                    // 보내는 쪽이 그냥 버려진 것은 멈추라는 뜻이 아니다(버릴 때는 abort한다).
                    if stop_rx.await.is_err() {
                        std::future::pending::<()>().await;
                    }
                },
            )
            .await
        });
        let ep = match tokio::time::timeout(START_WAIT, ready_rx).await {
            Ok(Ok(ep)) => ep,
            Ok(Err(_)) => {
                // 준비 전에 끝났다: 서버 오류를 그대로 보인다.
                let r = task.await;
                panic!("server ended before it was ready: {r:?}");
            }
            Err(_) => {
                task.abort();
                panic!("server not ready in {START_WAIT:?}");
            }
        };
        self.endpoint = Some(if self.tcp {
            Endpoint::Tcp {
                addr: ep["addr"].as_str().expect("tcp addr").to_string(),
                token: ep["token"].as_str().expect("tcp token").to_string(),
            }
        } else {
            Endpoint::Unix(self.socket.clone())
        });
        self.run = Some(Running { stop, task });
    }

    /// 정상 종료: 남은 줄을 확정하고 저장소를 닫을 때까지 기다린다(폴더는 남긴다).
    pub async fn stop(&mut self) {
        let run = self.run.take().expect("server is not running");
        let _ = run.stop.send(());
        tokio::time::timeout(START_WAIT, run.task)
            .await
            .expect("server did not stop")
            .expect("server task panicked")
            .expect("server returned an error");
    }

    /// 붙을 곳. 띄운 뒤에만 있다.
    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone().expect("server was never launched")
    }

    /// 새 연결.
    pub async fn client(&self) -> Client {
        Client::connect(self.endpoint()).await
    }

    /// 카드 `i`의 폴더 이름(`work/p1/<이것>`).
    pub fn card_dir(&self, i: usize) -> String {
        let rel = &self.cards[i].rel;
        rel.rsplit('/').next().unwrap_or(rel).to_string()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(run) = self.run.take() {
            run.task.abort();
            // 끊긴 서버가 더 쓰지 않게 잠깐 기다린다(블로킹 작업이 끝나야 태스크도 끝난다).
            let t0 = Instant::now();
            while !run.task.is_finished() && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // 지우는 사이에 남은 프로세스가 파일을 만들면 한 번에 안 지워질 수 있다.
        for _ in 0..50 {
            let _ = std::fs::remove_dir_all(self.tmp.path());
            if !self.tmp.path().exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// 서버 연결 하나(`jc_rpc`). 요청 id는 1부터 늘어난다. 호출 중에 온 알림은 쌓아 둔다.
pub struct Client {
    tx: FrameSink,
    rx: FrameStream,
    next: u64,
    notes: VecDeque<Value>,
}

impl Client {
    /// 붙는다. 서버가 막 떴으면 붙을 때까지 다시 해 본다.
    pub async fn connect(ep: impl Into<Endpoint>) -> Self {
        let ep = ep.into();
        let t0 = Instant::now();
        loop {
            match Self::try_connect(&ep).await {
                Ok(c) => return c,
                Err(e) if t0.elapsed() > START_WAIT => panic!("cannot connect to {ep}: {e}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    }

    /// 한 번만 붙어 본다(거절을 보는 시험용).
    pub async fn try_connect(ep: &Endpoint) -> Result<Self, ClientError> {
        let c = jc_rpc::Client::connect_within(ep, Timeout::Total(START_WAIT)).await?;
        // 답을 기다리지 않고 여럿 보내려고(call_many) 나눠 쓴다.
        let (tx, rx) = c.into_split();
        Ok(Self {
            tx,
            rx,
            next: 1,
            notes: VecDeque::new(),
        })
    }

    /// 호출 하나. 응답 프레임 전체(`result` 또는 `error`)를 돌려준다.
    pub async fn call(&mut self, method: &str, params: Value) -> Value {
        self.call_many([(method, params)]).await.remove(0)
    }

    /// 요청을 한꺼번에 보내고(서버에서 동시에 돈다) 응답을 보낸 순서대로 모은다.
    pub async fn call_many<'a>(
        &mut self,
        reqs: impl IntoIterator<Item = (&'a str, Value)>,
    ) -> Vec<Value> {
        let base = self.next;
        for (method, params) in reqs {
            let id = self.next;
            self.next += 1;
            self.send(
                &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
            )
            .await;
        }
        let n = (self.next - base) as usize;
        let mut out = vec![Value::Null; n];
        let mut got = 0;
        while got < n {
            let v = self.next_reply().await;
            match v["id"].as_u64() {
                Some(id) if (base..self.next).contains(&id) => {
                    out[(id - base) as usize] = v;
                    got += 1;
                }
                // 지난 응답·id가 null인 오류는 건너뛴다.
                _ => {}
            }
        }
        out
    }

    /// 날 줄 하나를 보낸다.
    pub async fn send(&mut self, text: &str) {
        self.tx.send(text.to_string()).await.expect("send");
    }

    /// 날 줄을 보내고 다음 응답 하나를 받는다(알림은 쌓아 둔다).
    pub async fn send_raw(&mut self, text: &str) -> Value {
        self.send(text).await;
        self.next_reply().await
    }

    /// 다음 응답 프레임(id가 무엇이든). 그 사이에 온 알림은 쌓아 둔다.
    pub async fn next_reply(&mut self) -> Value {
        loop {
            let text = tokio::time::timeout(CALL_WAIT, self.rx.next())
                .await
                .expect("timeout")
                .expect("closed");
            let v: Value = serde_json::from_str(&text).expect("json frame");
            if v.get("method").is_some() && v.get("id").is_none() {
                self.notes.push_back(v);
                continue;
            }
            return v;
        }
    }

    /// 다음 구독 알림(`events.event`). 쌓아 둔 것이 먼저다.
    pub async fn next_notification(&mut self) -> Value {
        loop {
            let v = match self.notes.pop_front() {
                Some(v) => v,
                None => {
                    let text = tokio::time::timeout(CALL_WAIT, self.rx.next())
                        .await
                        .expect("timeout")
                        .expect("closed");
                    serde_json::from_str(&text).expect("json frame")
                }
            };
            if v["method"] == jc_core::proto::method::EVENTS_EVENT {
                return v;
            }
        }
    }

    /// 주제의 최근 이벤트(오래된 것부터, 많아야 `TAIL_LIMIT`줄).
    pub async fn events(&mut self, topic: &str) -> Vec<Value> {
        let r = self
            .call(
                "events.tail",
                json!({"topics": [topic], "limit": TAIL_LIMIT}),
            )
            .await;
        r["result"]["events"]
            .as_array()
            .unwrap_or_else(|| panic!("events.tail {topic}: {r}"))
            .clone()
    }

    /// 주제의 최근 이벤트 중 `kind`인 것(오래된 것부터).
    pub async fn tail(&mut self, topic: &str, kind: &str) -> Vec<Value> {
        self.events(topic)
            .await
            .into_iter()
            .filter(|e| e["kind"] == kind)
            .collect()
    }

    /// 주제에 `kind` 이벤트가 생길 때까지 기다리고 가장 최근 것을 돌려준다.
    pub async fn wait_event(&mut self, topic: &str, kind: &str) -> Value {
        let t0 = Instant::now();
        loop {
            if let Some(e) = self.tail(topic, kind).await.pop() {
                return e;
            }
            if t0.elapsed() > EVENT_WAIT {
                let evs = self.events(topic).await;
                panic!("no {kind} on {topic}: {evs:?}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// 주제에 `kind`이고 `pick`이 맞는 이벤트가 생길 때까지 기다리고 첫 것을 돌려준다.
    pub async fn wait_event_where(
        &mut self,
        topic: &str,
        kind: &str,
        pick: impl Fn(&Value) -> bool,
    ) -> Value {
        let t0 = Instant::now();
        loop {
            if let Some(e) = self.tail(topic, kind).await.into_iter().find(|e| pick(e)) {
                return e;
            }
            if t0.elapsed() > EVENT_WAIT {
                let evs = self.events(topic).await;
                panic!("no matching {kind} on {topic}: {evs:?}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// 이 시험 실행 파일을 자식 프로세스로 다시 띄워 `test` 하나만 돌린다. 자식은 서버(이 프로세스)의
/// 자손이므로 서버는 에이전트로 본다. 자식 시험은 `env`의 변수가 있을 때만 일하고 `CHILD:` 줄로 답한다.
/// 막히는 함수다(비동기 시험에서는 `spawn_blocking`으로 부른다).
pub fn run_child(test: &str, env: &[(&str, &str)]) -> String {
    let exe = std::env::current_exe().expect("test binary");
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["--exact", test, "--nocapture", "--test-threads=1", "-q"]);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run child test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .filter_map(|l| l.strip_prefix("CHILD:"))
        .collect::<Vec<_>>()
        .join("\n")
}
