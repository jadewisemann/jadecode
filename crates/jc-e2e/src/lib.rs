//! 시나리오 실행기.
//!
//! 시나리오 파일(`scenarios/*.toml`) 하나가 워크스페이스 하나를 처음부터 끝까지 돈다.
//!
//! ```toml
//! name = "사람 → 오케스트레이터 → 카드 → 워커 → 보고"
//! [bots]                      # 가짜 에이전트 대본(봇 이름별 규칙 목록)
//! worker = [ { on = "", do = [ { mcp = "report", args = { status = "done", summary = "ok" } } ] } ]
//! [[step]]                    # 사람과 시험기가 하는 일
//! rpc = "project.add"
//! params = { name = "api" }
//! ```
//!
//! 단계 종류는 [`World::step`]에 있다. 문자열 안의 `${이름}`은 앞 단계가 저장한 값으로 바뀐다.
//! 서버·MCP·CLI는 실제 바이너리를 띄운다. `cargo llvm-cov`로 돌리면 자식 프로세스 커버리지도 모인다.
//!
//! 맨 위 `env = { 이름 = "값" }`은 서버에만 넘긴다(예: `JADECODE_PR_POLL_SEC`).
//! 서버의 `gh`는 늘 가짜다([`FAKE_GH`]). 진짜 `gh`나 네트워크에는 닿지 않는다.

use anyhow::{anyhow, bail, Context, Result};
use jc_core::proto::{kind, Method};
use jc_rpc::{BlockingClient, Endpoint, Timeout};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 시험에 쓰는 실행 파일들. 시험 바이너리 옆(`target/<profile>/`)에서 찾는다.
#[derive(Clone, Debug)]
pub struct Bins {
    pub jadecode: PathBuf,
    pub mcp: PathBuf,
    pub fake: PathBuf,
}

impl Bins {
    pub fn locate() -> Result<Self> {
        let exe = std::env::current_exe()?;
        // target/<profile>/deps/<test> → target/<profile>
        let mut dir = exe.parent().context("exe dir")?.to_path_buf();
        if dir.ends_with("deps") {
            dir.pop();
        }
        let pick = |env: &str, name: &str| -> Result<PathBuf> {
            let p = std::env::var_os(env)
                .map(PathBuf::from)
                .unwrap_or_else(|| dir.join(name));
            if !p.exists() {
                bail!(
                    "{} 가 없다. 먼저 `cargo build --workspace --bins`를 돌려라",
                    p.display()
                );
            }
            Ok(p)
        };
        Ok(Bins {
            jadecode: pick("JC_E2E_JADECODE", "jadecode")?,
            mcp: pick("JC_E2E_MCP", "jadecode-mcp")?,
            fake: pick("JC_E2E_FAKE", "jc-fake-agent")?,
        })
    }
}

/// 단계 하나의 기록. 보고서에 들어간다.
#[derive(Debug, Clone, serde::Serialize)]
pub struct StepLog {
    pub index: usize,
    pub kind: String,
    pub ms: u128,
    pub note: String,
}

pub struct World {
    pub name: String,
    pub root: PathBuf,
    pub bins: Bins,
    server: Option<Child>,
    pub vars: BTreeMap<String, String>,
    pub log: Vec<StepLog>,
    marks: BTreeMap<String, Instant>,
    pub metrics: BTreeMap<String, u128>,
    keep: bool,
    /// 마지막으로 쓴 클라이언트. 주소가 바뀌면 새로 만든다.
    client: RefCell<Option<BlockingClient>>,
    /// 서버에만 넘길 환경 변수(시나리오 맨 위 `env`).
    pub env: BTreeMap<String, String>,
}

/// 서버가 부르는 가짜 `gh`(`JADECODE_GH`). 상태는 `.e2e/gh-state/`의 파일이다.
/// - `log`: 부른 인자를 한 줄씩 남긴다.
/// - `view.json`: 있으면 `gh pr view`가 그대로 찍는다. 없으면 "no pull requests found"로 실패한다.
/// - `gh pr create`는 1번 PR의 `view.json`(체크 하나 진행 중)을 만들고 주소를 찍는다.
///
/// 시나리오는 `write_file`로 `view.json`을 바꿔 체크 결과·병합을 흉내 낸다.
pub const FAKE_GH: &str = r#"#!/bin/sh
d="$(dirname "$0")/gh-state"
mkdir -p "$d"
echo "$*" >> "$d/log"
case "$1 $2" in
  "pr view")
    if [ -f "$d/view.json" ]; then cat "$d/view.json"; exit 0; fi
    echo "no pull requests found for branch \"$3\"" >&2
    exit 1;;
  "pr create")
    draft=false
    for a in "$@"; do [ "$a" = "--draft" ] && draft=true; done
    cat > "$d/view.json" <<J
{"number":1,"url":"https://example.invalid/e2e/app/pull/1","state":"OPEN","isDraft":$draft,"headRefName":"h","baseRefName":"main","mergeable":"MERGEABLE","reviewDecision":"","statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""}]}
J
    echo "https://example.invalid/e2e/app/pull/1"
    exit 0;;
esac
echo "fake gh: unsupported: $*" >&2
exit 2
"#;

/// e2e 호출 한도. 메서드 표(`JADECODE_RPC_TIMEOUT`)를 따르되 끝없이 기다리지는 않는다.
/// 멈춘 서버는 시나리오를 걸어 두지 않고 실패시킨다.
fn rpc_timeout(env: Option<&str>, method: &str) -> Timeout {
    match Timeout::for_method_with(env, method) {
        Timeout::Infinite => Timeout::for_method_with(None, method),
        t => t,
    }
}

/// 한 번 부른다. 한도는 `rpc_timeout`.
fn rpc_call(c: &BlockingClient, method: &str, params: Value) -> Result<Value> {
    let env = std::env::var(jc_rpc::TIMEOUT_ENV).ok();
    Ok(c.call_within(method, params, rpc_timeout(env.as_deref(), method))?)
}

/// 워크스페이스 폴더 이름 꼬리. 시각(ms)과 pid로 다른 실행과 겹치지 않게 한다.
fn now_tag() -> String {
    format!("{}-{}", jc_core::time::now_ms(), std::process::id())
}

/// `expect_error` 비교. 서버 거절의 이유(`data.reason`)가 같으면 맞다.
/// 아니면 오류 글자에 `want`가 들어 있는지 본다.
pub fn error_matches(e: &anyhow::Error, want: &str) -> bool {
    let reason = e
        .downcast_ref::<jc_rpc::ClientError>()
        .and_then(|c| c.reason());
    if reason.is_some_and(|r| r.as_str() == want) {
        return true;
    }
    e.to_string().contains(want)
}

/// `want`의 모든 칸이 `have`에 같은 값으로 있는가(부분 일치). 문자열 `*`은 아무 값이나.
pub fn json_subset(want: &Value, have: &Value) -> bool {
    match (want, have) {
        (Value::String(w), _) if w == "*" => !have.is_null(),
        (Value::Object(w), Value::Object(h)) => w
            .iter()
            .all(|(k, v)| h.get(k).map(|hv| json_subset(v, hv)).unwrap_or(false)),
        (Value::Array(w), Value::Array(h)) => {
            w.iter().all(|wv| h.iter().any(|hv| json_subset(wv, hv)))
        }
        _ => want == have,
    }
}

impl World {
    /// 빈 워크스페이스를 만들고 가짜 에이전트를 `claude` 자리에 앉힌다. 서버는 아직 띄우지 않는다.
    pub fn new(name: &str, bots: &Value) -> Result<Self> {
        let bins = Bins::locate()?;
        let base = std::env::var_os("JC_E2E_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!(
            "jc-e2e-{}-{}",
            name.replace(|c: char| !c.is_ascii_alphanumeric(), "_"),
            now_tag()
        ));
        std::fs::create_dir_all(&root)?;
        let out = Command::new(&bins.jadecode)
            .args(["init", &root.display().to_string(), "--name", "e2e"])
            .output()?;
        if !out.status.success() {
            bail!("init: {}", String::from_utf8_lossy(&out.stderr));
        }
        // 봇마다 모델을 `fake:<봇>`으로 바꿔 가짜 에이전트가 자기 대본을 찾게 한다.
        for entry in std::fs::read_dir(root.join("bots"))? {
            let p = entry?.path().join("bot.toml");
            if let Ok(s) = std::fs::read_to_string(&p) {
                let bot = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let mut lines: Vec<String> = s
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("model"))
                    .map(String::from)
                    .collect();
                lines.insert(1, format!("model = \"fake:{bot}\""));
                std::fs::write(&p, lines.join("\n") + "\n")?;
            }
        }
        let e2e = root.join(".e2e");
        std::fs::create_dir_all(&e2e)?;
        let script = e2e.join("script.json");
        std::fs::write(
            &script,
            serde_json::to_string_pretty(&json!({"bots": bots}))?,
        )?;
        // 서버는 자식 환경을 화이트리스트로 거른다. 필요한 값은 감싸개에 박아 둔다.
        let mut wrapper = String::from("#!/bin/sh\n");
        if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
            wrapper.push_str(&format!("export LLVM_PROFILE_FILE='{p}'\n"));
        }
        wrapper.push_str(&format!(
            "exec '{}' --script '{}' \"$@\"\n",
            bins.fake.display(),
            script.display()
        ));
        let claude = e2e.join("claude");
        std::fs::write(&claude, wrapper)?;
        std::fs::write(e2e.join("gh"), FAKE_GH)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&claude, &e2e.join("gh")] {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755))?;
            }
        }
        let mut vars = BTreeMap::new();
        vars.insert("ws".into(), root.display().to_string());
        Ok(World {
            name: name.to_string(),
            root,
            bins,
            server: None,
            vars,
            log: vec![],
            marks: BTreeMap::new(),
            metrics: BTreeMap::new(),
            keep: std::env::var("JC_E2E_KEEP").ok().as_deref() == Some("1"),
            client: RefCell::new(None),
            env: BTreeMap::new(),
        })
    }

    /// 이 워크스페이스의 서버 주소(`world_endpoint`).
    pub fn endpoint(&self) -> Endpoint {
        world_endpoint(&self.root)
    }

    pub fn start_server(&mut self) -> Result<()> {
        if self.server.is_some() {
            bail!("server already running");
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join(".e2e/server.log"))?;
        // 에이전트 셸이 `jadecode`를 찾게 실행 파일 폴더를 PATH 앞에 둔다(서버는 PATH를 넘겨준다).
        let mut path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .collect::<Vec<_>>();
        if let Some(d) = self.bins.jadecode.parent() {
            path.insert(0, d.to_path_buf());
        }
        let mut cmd = Command::new(&self.bins.jadecode);
        cmd.arg("server")
            .current_dir(&self.root)
            .env("PATH", std::env::join_paths(path)?)
            .env("JADECODE_WORKSPACE", &self.root)
            .env("JADECODE_CLAUDE", self.root.join(".e2e/claude"))
            .env("JADECODE_MCP", &self.bins.mcp)
            .env("JADECODE_BIN", &self.bins.jadecode)
            // 진짜 gh 대신 가짜를 쓴다(PR 시험이 네트워크·계정에 닿지 않게).
            .env("JADECODE_GH", self.root.join(".e2e/gh"))
            .envs(&self.env)
            // 띄운 서버와 그 자식이 밖의 서버를 가리키지 않게 한다.
            .env_remove(jc_rpc::SOCKET_ENV);
        // 시험을 Claude 세션 안에서 돌려도 서버가 그 세션 변수를 물려받지 않게 한다.
        let child = jc_driver::sys::scrub_session_env(&mut cmd)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()?;
        self.server = Some(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if self.rpc(Method::ServerInfo.name(), json!({})).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        bail!("server did not come up: {}", self.server_log_tail())
    }

    /// SIGKILL. 쓰기 도중이어도 상관없다(그걸 시험한다).
    pub fn kill_server(&mut self) -> Result<()> {
        if let Some(mut c) = self.server.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        Ok(())
    }

    /// SIGTERM으로 정상 종료를 기다린다.
    pub fn stop_server(&mut self) -> Result<()> {
        if let Some(mut c) = self.server.take() {
            unsafe {
                libc::kill(c.id() as i32, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if c.try_wait()?.is_some() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = c.kill();
            let _ = c.wait();
            bail!("server did not stop on SIGTERM");
        }
        Ok(())
    }

    pub fn server_log_tail(&self) -> String {
        let s = std::fs::read_to_string(self.root.join(".e2e/server.log")).unwrap_or_default();
        let lines: Vec<&str> = s.lines().collect();
        lines[lines.len().saturating_sub(40)..].join("\n")
    }

    pub fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let ep = self.endpoint();
        let mut slot = self.client.borrow_mut();
        if slot.as_ref().map(|c| c.endpoint() != &ep).unwrap_or(true) {
            *slot = Some(BlockingClient::new(ep));
        }
        rpc_call(slot.as_ref().expect("client"), method, params)
    }

    /// CLI를 실제로 실행한다(사람이 터미널에서 하는 것과 같다).
    pub fn cli(&self, args: &[String]) -> Result<String> {
        let out = Command::new(&self.bins.jadecode)
            .args(args)
            .current_dir(&self.root)
            .env("JADECODE_WORKSPACE", &self.root)
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            bail!(
                "jadecode {}: {}{}",
                args.join(" "),
                text,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(text)
    }

    pub fn events(&self, topics: &[String]) -> Result<Vec<Value>> {
        let v = self.rpc(
            Method::EventsTail.name(),
            json!({"topics": topics, "limit": 1000}),
        )?;
        Ok(v["events"].as_array().cloned().unwrap_or_default())
    }

    fn expand(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => {
                let mut out = s.clone();
                for (k, val) in &self.vars {
                    out = out.replace(&format!("${{{k}}}"), val);
                }
                // 값 하나만 넣은 자리(`"${req}"`)가 정수면 정수로 비교한다(seq 같은 칸).
                if s.starts_with("${") && s.ends_with('}') && !s[2..].contains("${") {
                    if let Ok(n) = out.parse::<u64>() {
                        return json!(n);
                    }
                }
                Value::String(out)
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| self.expand(x)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (k.clone(), self.expand(x))).collect())
            }
            other => other.clone(),
        }
    }

    /// `save = { 이름 = "/json/pointer" }`: 결과에서 값을 꺼내 변수에 둔다.
    fn save(&mut self, step: &Value, result: &Value) {
        if let Some(m) = step["save"].as_object() {
            for (name, ptr) in m {
                let v = result
                    .pointer(ptr.as_str().unwrap_or(""))
                    .cloned()
                    .unwrap_or(Value::Null);
                let s = match v {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                // 카드 경로(work/<p>/<c>)를 저장하면 그 카드의 주제도 함께 둔다.
                if s.starts_with("work/") {
                    self.vars
                        .insert(format!("{name}_topic"), jc_core::topic::card_topic(&s));
                    if let Some(dir) = s.rsplit('/').next() {
                        self.vars.insert(format!("{name}_dir"), dir.to_string());
                    }
                }
                self.vars.insert(name.clone(), s);
            }
        }
    }

    /// 조건에 맞는 이벤트가 나올 때까지 기다린다.
    fn wait_event(&self, w: &Value) -> Result<Value> {
        let kind = w["kind"].as_str().context("wait.kind")?;
        let topics: Vec<String> = match &w["topic"] {
            Value::String(t) => vec![t.clone()],
            _ => vec![],
        };
        let body = w.get("body").cloned().unwrap_or(json!({}));
        let after = w["after_seq"].as_u64().unwrap_or(0);
        let count = w["count"].as_u64().unwrap_or(1) as usize;
        let timeout = Duration::from_millis(w["timeout_ms"].as_u64().unwrap_or(20_000));
        let deadline = Instant::now() + timeout;
        loop {
            let evs = self.events(&topics)?;
            let hits: Vec<&Value> = evs
                .iter()
                .filter(|e| {
                    e["kind"].as_str() == Some(kind)
                        && e["seq"].as_u64().unwrap_or(0) > after
                        && json_subset(&body, &e["body"])
                })
                .collect();
            if hits.len() >= count {
                return Ok(hits[count - 1].clone());
            }
            if Instant::now() > deadline {
                let seen: Vec<String> = evs
                    .iter()
                    .rev()
                    .take(25)
                    .map(|e| format!("{}#{} {}", e["seq"], e["kind"], e["topic"]))
                    .collect();
                bail!(
                    "{kind} {body} 를 {}ms 안에 보지 못했다(이벤트 {}개 중 {}개 일치). 최근: {}",
                    timeout.as_millis(),
                    evs.len(),
                    hits.len(),
                    seen.join(", ")
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// 대기 중인 권한 요청 하나를 찾아 사람처럼 답한다.
    fn answer_permission(&self, a: &Value) -> Result<Value> {
        let want = a.get("match").cloned().unwrap_or(json!({}));
        let req = self.wait_event(&json!({
            "kind": kind::PERMISSION_REQUESTED,
            "body": want,
            "timeout_ms": a["timeout_ms"].as_u64().unwrap_or(20_000),
            "after_seq": a["after_seq"].as_u64().unwrap_or(0),
        }))?;
        let seq = req["seq"].as_u64().context("seq")?;
        if a["allow"].is_null() {
            return Ok(req); // 답하지 않고 보기만
        }
        let allow = a["allow"].as_bool().unwrap_or(true);
        self.rpc(
            Method::PermissionResolve.name(),
            json!({"request_seq": seq, "allow": allow,
                   "message": a["message"].as_str().unwrap_or("e2e")}),
        )?;
        Ok(req)
    }

    /// 응답(ack)받은 seq가 kill -9 뒤에도 남아 있는지 본다(기준 G4).
    fn crash_ack(&mut self, c: &Value) -> Result<String> {
        let rounds = c["rounds"].as_u64().unwrap_or(5);
        let per = c["per_round"].as_u64().unwrap_or(40);
        let topic = c["topic"].as_str().unwrap_or("global").to_string();
        let mut acked: Vec<u64> = vec![];
        for round in 0..rounds {
            if self.server.is_none() {
                self.start_server()?;
            }
            // 쓰는 스레드와 죽이는 시점을 겹친다. 죽이는 시점은 라운드마다 다르다.
            let client = BlockingClient::new(self.endpoint());
            let t = topic.clone();
            let writer = std::thread::spawn(move || {
                let mut got = vec![];
                for i in 0..per {
                    match rpc_call(
                        &client,
                        Method::EventsAppend.name(),
                        json!({"topic": t, "kind": "test.crash", "body": {"round": round, "i": i}}),
                    ) {
                        Ok(v) => {
                            if let Some(s) = v["seq"].as_u64() {
                                got.push(s);
                            }
                        }
                        Err(_) => break,
                    }
                }
                got
            });
            let delay = 5 + (round * 37 % 60);
            std::thread::sleep(Duration::from_millis(delay));
            self.kill_server()?;
            acked.extend(writer.join().map_err(|_| anyhow!("writer panicked"))?);
        }
        self.start_server()?;
        let report = self.cli(&["check".into()])?;
        let r: Value = serde_json::from_str(&report)?;
        if r["ok"] != true {
            bail!("check failed after crashes: {report}");
        }
        // 일지에 실제로 있는 seq를 모두 읽어 대조한다.
        let mut have = std::collections::BTreeSet::new();
        let mut before: Option<u64> = None;
        loop {
            let mut p = json!({"topics": [topic], "limit": 1000});
            if let Some(b) = before {
                p["before_seq"] = json!(b);
            }
            let v = self.rpc(Method::EventsTail.name(), p)?;
            let evs = v["events"].as_array().cloned().unwrap_or_default();
            if evs.is_empty() {
                break;
            }
            for e in &evs {
                if e["kind"] == "test.crash" {
                    have.insert(e["seq"].as_u64().unwrap_or(0));
                }
            }
            let min = evs
                .iter()
                .filter_map(|e| e["seq"].as_u64())
                .min()
                .unwrap_or(0);
            if min <= 1 {
                break;
            }
            before = Some(min);
        }
        let lost: Vec<u64> = acked
            .iter()
            .filter(|s| !have.contains(s))
            .copied()
            .collect();
        if !lost.is_empty() {
            bail!(
                "응답받은 seq {}개가 사라졌다: {:?}",
                lost.len(),
                &lost[..lost.len().min(20)]
            );
        }
        Ok(format!(
            "rounds={rounds} acked={} journal={}",
            acked.len(),
            have.len()
        ))
    }

    /// 단계 하나.
    pub fn step(&mut self, i: usize, raw: &Value) -> Result<()> {
        let s = self.expand(raw);
        let t0 = Instant::now();
        let (kind, note) = if let Some(m) = s["rpc"].as_str() {
            let params = s.get("params").cloned().unwrap_or(json!({}));
            let r = self.rpc(m, params);
            match (&r, s.get("expect_error")) {
                (Err(e), Some(want)) => {
                    let want = want.as_str().unwrap_or("");
                    if !error_matches(e, want) {
                        bail!("{m}: 오류 '{e}'에 '{want}'가 없다");
                    }
                    ("rpc".into(), format!("{m} → expected error"))
                }
                (Ok(v), Some(_)) => bail!("{m}: 오류를 기대했는데 성공했다: {v}"),
                (Err(e), None) => bail!("{m}: {e}"),
                (Ok(v), None) => {
                    if let Some(want) = s.get("expect") {
                        if !json_subset(want, v) {
                            bail!("{m}: 결과 {v} 에 {want} 가 없다");
                        }
                    }
                    let v = v.clone();
                    self.save(&s, &v);
                    ("rpc".into(), m.to_string())
                }
            }
        } else if let Some(args) = s["cli"].as_array() {
            let args: Vec<String> = args
                .iter()
                .map(|a| match a {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            let out = self.cli(&args)?;
            if let Some(want) = s["expect_stdout"].as_str() {
                if !out.contains(want) {
                    bail!("cli {}: 출력에 '{want}'가 없다: {out}", args.join(" "));
                }
            }
            let v = serde_json::from_str(out.trim()).unwrap_or(Value::String(out.trim().into()));
            self.save(&s, &v);
            // `save_line = "이름"`: 출력의 마지막 줄을 저장한다. 워크스페이스 안 절대 경로면 상대 경로로 바꾼다.
            if let Some(name) = s["save_line"].as_str() {
                let last = out
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("");
                let root = format!("{}/", self.root.display());
                let rel = last
                    .trim()
                    .strip_prefix(&root)
                    .unwrap_or(last.trim())
                    .to_string();
                self.save(&json!({"save": {name: ""}}), &Value::String(rel));
            }
            ("cli".into(), args.join(" "))
        } else if s.get("wait").is_some() {
            let e = self.wait_event(&s["wait"])?;
            self.save(&s, &e);
            (
                "wait".into(),
                s["wait"]["kind"].as_str().unwrap_or("").to_string(),
            )
        } else if s.get("absent").is_some() {
            // 이 이벤트가 (지금까지) 없어야 한다.
            let a = &s["absent"];
            let kind = a["kind"].as_str().unwrap_or("");
            let topics: Vec<String> = a["topic"]
                .as_str()
                .map(|t| vec![t.into()])
                .unwrap_or_default();
            let body = a.get("body").cloned().unwrap_or(json!({}));
            if let Some(ms) = a["settle_ms"].as_u64() {
                std::thread::sleep(Duration::from_millis(ms));
            }
            let evs = self.events(&topics)?;
            if let Some(e) = evs
                .iter()
                .find(|e| e["kind"].as_str() == Some(kind) && json_subset(&body, &e["body"]))
            {
                bail!("있으면 안 되는 이벤트가 있다: {e}");
            }
            ("absent".into(), kind.to_string())
        } else if s.get("permission").is_some() {
            let e = self.answer_permission(&s["permission"])?;
            self.save(&s, &e);
            (
                "permission".into(),
                e["body"]["tool"].as_str().unwrap_or("").to_string(),
            )
        } else if let Some(f) = s.get("file") {
            let p = Path::new(f["path"].as_str().context("file.path")?).to_path_buf();
            let p = if p.is_absolute() {
                p
            } else {
                self.root.join(p)
            };
            let deadline =
                Instant::now() + Duration::from_millis(f["timeout_ms"].as_u64().unwrap_or(5_000));
            let want_absent = f["exists"].as_bool() == Some(false);
            loop {
                let ok = if want_absent {
                    !p.exists()
                } else {
                    let body = std::fs::read_to_string(&p).unwrap_or_default();
                    p.exists()
                        && f["contains"]
                            .as_str()
                            .map(|c| body.contains(c))
                            .unwrap_or(true)
                };
                if ok {
                    break;
                }
                if Instant::now() > deadline {
                    bail!("파일 조건 실패: {} {}", p.display(), f);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            ("file".into(), p.display().to_string())
        } else if let Some(w) = s.get("write_file") {
            let p = self
                .root
                .join(w["path"].as_str().context("write_file.path")?);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d)?;
            }
            let content = match (w["content"].as_str(), w["replace"].as_array()) {
                (Some(c), _) => c.to_string(),
                (None, Some(r)) => {
                    let cur = std::fs::read_to_string(&p)?;
                    cur.replace(
                        r.first().and_then(|x| x.as_str()).unwrap_or(""),
                        r.get(1).and_then(|x| x.as_str()).unwrap_or(""),
                    )
                }
                _ => bail!("write_file needs content or replace"),
            };
            std::fs::write(&p, content)?;
            ("write_file".into(), p.display().to_string())
        } else if s["server"].as_str() == Some("start") {
            self.start_server()?;
            ("server".into(), "start".into())
        } else if s["server"].as_str() == Some("kill") {
            self.kill_server()?;
            ("server".into(), "kill -9".into())
        } else if s["server"].as_str() == Some("stop") {
            self.stop_server()?;
            ("server".into(), "stop".into())
        } else if s["check"].as_bool() == Some(true) {
            let out = self.cli(&["check".into()])?;
            let r: Value = serde_json::from_str(&out)?;
            if r["ok"] != true {
                bail!("jadecode check: {out}");
            }
            ("check".into(), "ok".into())
        } else if s.get("crash_ack").is_some() {
            let note = self.crash_ack(&s["crash_ack"])?;
            ("crash_ack".into(), note)
        } else if let Some(cmd) = s["sh"].as_str() {
            // 사람이 터미널에서 하는 일(로컬 git 준비 등). 워크스페이스에서 돈다.
            let out = Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(&self.root)
                .env("JADECODE_WORKSPACE", &self.root)
                .env("GIT_AUTHOR_NAME", "e2e")
                .env("GIT_AUTHOR_EMAIL", "e2e@example.invalid")
                .env("GIT_COMMITTER_NAME", "e2e")
                .env("GIT_COMMITTER_EMAIL", "e2e@example.invalid")
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                bail!(
                    "sh 실패: {}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            ("sh".into(), cmd.lines().next().unwrap_or("").to_string())
        } else if let Some(m) = s["mark"].as_str() {
            self.marks.insert(m.to_string(), Instant::now());
            ("mark".into(), m.to_string())
        } else if let Some(sp) = s.get("span") {
            // 두 표시 사이 시간을 지표로 남기고, max_ms를 넘으면 실패한다.
            let from = sp["from"].as_str().context("span.from")?;
            let name = sp["name"].as_str().unwrap_or(from).to_string();
            let start = self.marks.get(from).context("unknown mark")?;
            let ms = start.elapsed().as_millis();
            self.metrics.insert(name.clone(), ms);
            if let Some(max) = sp["max_ms"].as_u64() {
                if ms > max as u128 {
                    bail!("{name}: {ms}ms > {max}ms");
                }
            }
            ("span".into(), format!("{name}={ms}ms"))
        } else if let Some(ms) = s["sleep_ms"].as_u64() {
            std::thread::sleep(Duration::from_millis(ms));
            ("sleep".into(), format!("{ms}ms"))
        } else {
            bail!("모르는 단계: {s}");
        };
        self.log.push(StepLog {
            index: i,
            kind,
            ms: t0.elapsed().as_millis(),
            note,
        });
        Ok(())
    }

    pub fn report(&self, ok: bool, error: Option<String>) -> Value {
        json!({
            "scenario": self.name,
            "ok": ok,
            "error": error,
            "workspace": self.root.display().to_string(),
            "steps": self.log,
            "metrics": self.metrics,
        })
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.stop_server();
        // 서버가 끝나면 인스턴스(가짜 에이전트)도 stdin이 닫혀 끝난다.
        if !self.keep && !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// 시나리오 파일 하나를 돈다. 실패하면 서버 로그 끝을 붙여 오류로 돌려준다.
pub fn run_file(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    let doc: Value = toml::from_str(&text).with_context(|| path.display().to_string())?;
    let name = doc["name"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| path.file_stem().unwrap().to_string_lossy().to_string());
    let mut w = World::new(
        path.file_stem().unwrap().to_string_lossy().as_ref(),
        &doc.get("bots").cloned().unwrap_or(json!({})),
    )?;
    w.name = name;
    if let Some(env) = doc.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            let v = v
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            w.env.insert(k.clone(), v);
        }
    }
    if doc["server"].as_bool() != Some(false) {
        w.start_server()?;
    }
    let steps = doc["step"].as_array().cloned().unwrap_or_default();
    let mut result = Ok(());
    for (i, s) in steps.iter().enumerate() {
        if let Err(e) = w.step(i, s) {
            result = Err(anyhow!(
                "{}: 단계 {i} {} 실패: {e:#}\n--- server.log ---\n{}",
                path.display(),
                s,
                w.server_log_tail()
            ));
            break;
        }
    }
    let report = w.report(result.is_ok(), result.as_ref().err().map(|e| e.to_string()));
    if let Some(dir) = std::env::var_os("JC_E2E_REPORT") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let _ = std::fs::write(
            dir.join(format!("{stem}.json")),
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }
    if result.is_err() {
        // 실패한 워크스페이스는 남긴다(보고서에 경로가 있다).
        w.keep = true;
    }
    result.map(|_| report)
}

/// 하니스가 띄운 서버의 주소. `JADECODE_SOCKET`은 보지 않는다.
/// 서버는 그 변수를 읽지 않으므로, 따르면 개발자의 실제 서버에 붙는다.
/// `server.json`, 그다음 `default_socket`(긴 경로는 해시한 짧은 경로) 차례다.
fn world_endpoint(root: &Path) -> Endpoint {
    Endpoint::from_server_json(&root.join(jc_rpc::SERVER_JSON))
        .ok()
        .flatten()
        .unwrap_or_else(|| Endpoint::unix(jc_core::workspace::default_socket(root)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_matching() {
        assert!(json_subset(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
        assert!(!json_subset(&json!({"a": 2}), &json!({"a": 1})));
        assert!(json_subset(&json!({"a": "*"}), &json!({"a": "x"})));
        assert!(!json_subset(&json!({"a": "*"}), &json!({})));
        assert!(json_subset(
            &json!({"l": [{"x": 1}]}),
            &json!({"l": [{"x": 0}, {"x": 1, "y": 2}]})
        ));
    }

    #[test]
    fn endpoint_ignores_socket_env() {
        // 셸에 `JADECODE_SOCKET`이 있어도 하니스는 자기 서버에만 붙는다.
        let dir = jc_core::testkit::TempRoot::new("e2e-endpoint");
        let root = dir.path();
        let prev = std::env::var_os(jc_rpc::SOCKET_ENV);
        std::env::set_var(jc_rpc::SOCKET_ENV, "/nonexistent/other.sock");
        let bare = world_endpoint(root);
        std::fs::create_dir_all(root.join(".jadecode")).unwrap();
        let sock = root.join(".jadecode/listed.sock");
        std::fs::write(
            root.join(jc_rpc::SERVER_JSON),
            json!({"socket": sock}).to_string(),
        )
        .unwrap();
        let listed = world_endpoint(root);
        match prev {
            Some(v) => std::env::set_var(jc_rpc::SOCKET_ENV, v),
            None => std::env::remove_var(jc_rpc::SOCKET_ENV),
        }
        assert_eq!(
            bare,
            Endpoint::unix(jc_core::workspace::default_socket(root))
        );
        assert_eq!(listed, Endpoint::unix(sock));
    }

    #[test]
    fn rpc_timeout_never_waits_forever() {
        let thirty = Timeout::Total(Duration::from_secs(30));
        assert_eq!(rpc_timeout(None, "events.tail"), thirty);
        // 0(끝없이)은 메서드 표의 한도로 바꾼다.
        assert_eq!(rpc_timeout(Some("0"), "events.tail"), thirty);
        assert_eq!(
            rpc_timeout(Some("0"), "permission.request"),
            Timeout::Total(Duration::from_secs(1560))
        );
        // 분명히 정한 값은 따른다.
        assert_eq!(
            rpc_timeout(Some("5"), "events.tail"),
            Timeout::Total(Duration::from_secs(5))
        );
    }

    #[test]
    fn silent_server_fails_within_budget() {
        // 받기만 하고 답하지 않는 서버: 시나리오가 걸리지 않고 오류가 난다.
        let dir = jc_core::testkit::TempRoot::new("e2e-silent");
        let sock = dir.path().join("s.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let hold = std::thread::spawn(move || l.accept().map(|(s, _)| s));
        let c = BlockingClient::new(Endpoint::unix(&sock));
        let t0 = Instant::now();
        let err = c
            .call_within(
                "events.tail",
                json!({}),
                Timeout::Total(Duration::from_millis(300)),
            )
            .unwrap_err();
        assert!(matches!(err, jc_rpc::ClientError::Timeout { .. }), "{err}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        drop(hold);
    }

    #[test]
    fn expect_error_matches_structured_reason() {
        let refused = || {
            jc_rpc::ClientError::Rpc(jc_rpc::RpcError::refused(
                "stage exit not met",
                "exit_unmet",
            ))
        };
        // 앞에 문맥이 붙으면 글자에는 이유가 없다. 그래도 이유로 맞춘다.
        let e = anyhow::Error::from(refused()).context("card.advance");
        assert!(!e.to_string().contains("exit_unmet"));
        assert!(error_matches(&e, "exit_unmet"));
        assert!(!error_matches(&e, "reserved"));
        // 이유가 아니면 글자로 맞춘다.
        let e = anyhow::Error::from(refused());
        assert!(error_matches(&e, "stage exit"));
        assert!(error_matches(&anyhow!("already triaged"), "already"));
        assert!(!error_matches(&anyhow!("already triaged"), "exit_unmet"));
    }
}
