//! 상주 실행(기준 C3): 워크스페이스 하나에 서비스 하나.
//!
//! - macOS: `~/Library/LaunchAgents/dev.jadewisemann.<id>.plist`(LaunchAgent), `launchctl bootstrap/bootout gui/<uid>`.
//! - 리눅스: `~/.config/systemd/user/<id>.service`(사용자 유닛), `systemctl --user enable --now`.
//!
//! 유닛은 지금 `jadecode` 실행 파일의 절대 경로로 `server --root <ws>`를 돌린다. 이름(`<id>`)은 정규화한
//! 워크스페이스 경로의 해시에서 나오므로 같은 워크스페이스는 늘 같은 서비스다. 출력은 `<ws>/.jadecode/logs/server.log`.
//!
//! 유닛 글은 순수 함수가 만든다(`Spec::unit_text`). `launchctl`·`systemctl`은 [`Runner`]로만 부른다.
//! 시험과 `JADECODE_SERVICE_DRYRUN=1`은 [`DryRun`]으로 명령을 적기만 하고 실제 서비스 관리자를 건드리지 않는다.
//! CLI(`jadecode service …`)와 앱의 설정 화면이 이 모듈을 함께 쓴다.
//!
//! 원격 접속 게이트웨이(`jadecode remote serve`)도 같은 유닛 글로 띄운다(`Spec::gateway`).
//! 이름은 늘 `jadecode-remote`이고, 루트 대신 사용자 설정 폴더를 쓴다.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 유닛이 서버에 넘기는 서비스 이름. 서버는 `server.json`의 `service`에 남긴다.
pub const SERVICE_ENV: &str = "JADECODE_SERVICE";
/// `1`이면 `launchctl`·`systemctl`을 부르지 않고 명령만 찍는다.
pub const DRYRUN_ENV: &str = "JADECODE_SERVICE_DRYRUN";
/// 시험용: `launchd`·`systemd`로 플랫폼을 정한다(리눅스에서 plist 경로를 시험할 때).
pub const PLATFORM_ENV: &str = "JADECODE_SERVICE_PLATFORM";
/// launchd 라벨 앞부분(앱 번들 id와 같은 이름공간).
pub const LABEL_PREFIX: &str = "dev.jadewisemann.";
/// 서비스 출력(표준 출력·오류)을 모으는 곳(워크스페이스 기준).
pub const LOG_FILE: &str = ".jadecode/logs/server.log";
/// 원격 접속 게이트웨이 서비스 이름(컴퓨터마다 하나).
pub const GATEWAY_ID: &str = "jadecode-remote";
/// 같은 워크스페이스에 서버가 이미 돌 때 두 번째 서버의 종료 코드(EX_TEMPFAIL).
/// 서비스 관리자는 잠시 뒤 다시 띄우므로, 먼저 돌던 서버가 끝나면 서비스가 이어받는다.
pub const EXIT_LOCKED: i32 = 75;
/// 서비스 관리자가 다시 띄우기 전에 쉬는 시간(초).
const RESTART_SEC: u32 = 10;
/// 끝내라고 한 뒤 강제로 죽이기까지 기다리는 시간(초). 서버 정상 종료(인스턴스 10초 + 쓰기 10초)보다 길다.
const STOP_TIMEOUT_SEC: u32 = 30;
/// 서비스가 뜰 때 로그가 이보다 크면 `server.log.1`로 넘기고 비운다.
pub const LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// 서비스 관리자.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Launchd,
    Systemd,
}

impl Platform {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "launchd" => Some(Self::Launchd),
            "systemd" => Some(Self::Systemd),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launchd => "launchd",
            Self::Systemd => "systemd",
        }
    }

    /// `JADECODE_SERVICE_PLATFORM`이 있으면 그것, 아니면 운영체제로 정한다.
    pub fn detect() -> Result<Self> {
        if let Some(v) = std::env::var(PLATFORM_ENV).ok().filter(|v| !v.is_empty()) {
            return Self::parse(&v)
                .with_context(|| format!("{PLATFORM_ENV}는 launchd 또는 systemd: {v}"));
        }
        if cfg!(target_os = "macos") {
            Ok(Self::Launchd)
        } else if cfg!(target_os = "linux") {
            Ok(Self::Systemd)
        } else {
            bail!("이 운영체제에는 서비스 설치를 지원하지 않는다")
        }
    }
}

/// 루트를 정규화한다. 폴더가 지워졌으면 부모만 정규화해 이름을 붙이고, 그것도 안 되면 받은 그대로.
/// 지워진 워크스페이스의 서비스도 설치할 때와 같은 이름으로 찾게 한다.
pub fn canonical_root(root: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(root) {
        return p;
    }
    match (root.parent(), root.file_name()) {
        (Some(d), Some(n)) if !d.as_os_str().is_empty() => std::fs::canonicalize(d)
            .map(|d| d.join(n))
            .unwrap_or_else(|_| root.to_path_buf()),
        _ => root.to_path_buf(),
    }
}

/// 워크스페이스의 서비스 이름: `jadecode-<폴더 이름>-<경로 해시 12자>`.
/// 정규화한 경로를 받는다(같은 폴더를 다른 경로로 불러도 같은 이름이 되게).
pub fn service_id(root: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let tag: String = root
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(16)
        .collect();
    let tag = tag.trim_matches('-');
    let tag = if tag.is_empty() { "ws" } else { tag };
    let h = jc_core::index::sha(root.as_os_str().as_bytes());
    format!("jadecode-{tag}-{}", &h[..12])
}

/// 서비스 하나의 설정. 유닛 글은 이 값만으로 정해진다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub platform: Platform,
    /// `service_id`.
    pub id: String,
    /// 정규화한 워크스페이스 루트.
    pub root: PathBuf,
    /// `jadecode` 실행 파일의 절대 경로.
    pub exe: PathBuf,
    /// 유닛 파일을 두는 폴더(`~/Library/LaunchAgents`, `~/.config/systemd/user`).
    pub unit_dir: PathBuf,
    pub uid: u32,
    /// 유닛에 넣을 환경(이름, 값). 적힌 차례대로 쓴다.
    pub env: Vec<(String, String)>,
    /// 원격 접속 게이트웨이 유닛이다(`root`는 사용자 설정 폴더).
    pub gateway: bool,
}

impl Spec {
    /// 값을 모두 받아 만든다. 루트는 정규화할 수 있으면 정규화한다.
    /// 환경은 `JADECODE_SERVICE`, `PATH`(서비스 관리자의 PATH는 짧아 에이전트를 못 찾는다), `LANG`.
    pub fn new(
        platform: Platform,
        root: &Path,
        exe: &Path,
        unit_dir: &Path,
        uid: u32,
        path_env: Option<String>,
        lang: Option<String>,
    ) -> Self {
        let root = canonical_root(root);
        let id = service_id(&root);
        let mut env = vec![(SERVICE_ENV.to_string(), id.clone())];
        if let Some(p) = path_env.filter(|p| !p.is_empty()) {
            env.push(("PATH".into(), p));
        }
        if let Some(l) = lang.filter(|l| !l.is_empty()) {
            env.push(("LANG".into(), l));
        }
        Self {
            platform,
            id,
            root,
            exe: exe.to_path_buf(),
            unit_dir: unit_dir.to_path_buf(),
            uid,
            env,
            gateway: false,
        }
    }

    /// 원격 접속 게이트웨이 유닛. `config_dir`은 사용자 설정 폴더(`remote.toml`이 있는 곳).
    pub fn gateway(config_dir: &Path, exe: &Path) -> Result<Self> {
        let mut s = Self::from_env(config_dir, exe)?;
        s.id = GATEWAY_ID.into();
        s.gateway = true;
        for (k, v) in s.env.iter_mut() {
            if k == SERVICE_ENV {
                *v = GATEWAY_ID.into();
            }
        }
        Ok(s)
    }

    /// 이 프로세스의 환경에서 만든다(`HOME`, `XDG_CONFIG_HOME`, `PATH`, `LANG`, uid).
    pub fn from_env(root: &Path, exe: &Path) -> Result<Self> {
        let platform = Platform::detect()?;
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .context("HOME이 없다")?;
        let unit_dir = match platform {
            Platform::Launchd => home.join("Library/LaunchAgents"),
            Platform::Systemd => std::env::var_os("XDG_CONFIG_HOME")
                .filter(|x| !x.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("systemd/user"),
        };
        let uid = unsafe { libc::getuid() };
        Ok(Self::new(
            platform,
            root,
            exe,
            &unit_dir,
            uid,
            std::env::var("PATH").ok(),
            std::env::var("LANG").ok(),
        ))
    }

    /// 서비스 관리자가 부르는 이름: launchd 라벨 또는 systemd 유닛 이름.
    pub fn label(&self) -> String {
        match self.platform {
            Platform::Launchd => format!("{LABEL_PREFIX}{}", self.id),
            Platform::Systemd => format!("{}.service", self.id),
        }
    }

    pub fn unit_path(&self) -> PathBuf {
        match self.platform {
            Platform::Launchd => self.unit_dir.join(format!("{}.plist", self.label())),
            Platform::Systemd => self.unit_dir.join(self.label()),
        }
    }

    pub fn log_path(&self) -> PathBuf {
        if self.gateway {
            return self.root.join("remote.log");
        }
        self.root.join(LOG_FILE)
    }

    /// 워크스페이스 표식(`jadecode.toml`). 이것이 없으면 서비스를 다시 띄우지 않는다.
    /// 게이트웨이는 `remote.toml`.
    pub fn marker(&self) -> PathBuf {
        if self.gateway {
            return self.root.join("remote.toml");
        }
        self.root.join("jadecode.toml")
    }

    /// 유닛이 돌리는 명령.
    pub fn argv(&self) -> Vec<String> {
        if self.gateway {
            return vec![
                self.exe.display().to_string(),
                "remote".into(),
                "serve".into(),
                "--config".into(),
                self.root.display().to_string(),
            ];
        }
        vec![
            self.exe.display().to_string(),
            "server".into(),
            "--root".into(),
            self.root.display().to_string(),
        ]
    }

    /// launchd 대상(`gui/<uid>/<라벨>`).
    fn target(&self) -> String {
        format!("gui/{}/{}", self.uid, self.label())
    }

    pub fn unit_text(&self) -> String {
        match self.platform {
            Platform::Launchd => plist_text(self),
            Platform::Systemd => systemd_text(self),
        }
    }
}

/// launchd LaunchAgent. 로그인하면 뜨고(RunAtLoad), 끝나면 다시 띄운다(KeepAlive).
/// 다시 띄우는 것은 `jadecode.toml`이 있는 동안만이다(`PathState`: 워크스페이스를 지우거나 옮기면 멈춘다).
/// 내릴 때 launchd는 SIGTERM을 보내고 `ExitTimeOut`초 뒤에야 SIGKILL을 보낸다.
pub fn plist_text(s: &Spec) -> String {
    let mut o = String::new();
    o.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    o.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    o.push_str("<plist version=\"1.0\">\n<dict>\n");
    let kv = |o: &mut String, k: &str, v: &str| {
        o.push_str(&format!(
            "\t<key>{k}</key>\n\t<string>{}</string>\n",
            xml_escape(v)
        ));
    };
    kv(&mut o, "Label", &s.label());
    o.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
    for a in s.argv() {
        o.push_str(&format!("\t\t<string>{}</string>\n", xml_escape(&a)));
    }
    o.push_str("\t</array>\n");
    kv(&mut o, "WorkingDirectory", &s.root.display().to_string());
    o.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
    for (k, v) in &s.env {
        o.push_str(&format!(
            "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
            xml_escape(k),
            xml_escape(v)
        ));
    }
    o.push_str("\t</dict>\n");
    o.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    o.push_str("\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>PathState</key>\n\t\t<dict>\n");
    o.push_str(&format!(
        "\t\t\t<key>{}</key>\n\t\t\t<true/>\n",
        xml_escape(&s.marker().display().to_string())
    ));
    o.push_str("\t\t</dict>\n\t</dict>\n");
    o.push_str(&format!(
        "\t<key>ThrottleInterval</key>\n\t<integer>{RESTART_SEC}</integer>\n"
    ));
    o.push_str(&format!(
        "\t<key>ExitTimeOut</key>\n\t<integer>{STOP_TIMEOUT_SEC}</integer>\n"
    ));
    let log = s.log_path().display().to_string();
    kv(&mut o, "StandardOutPath", &log);
    kv(&mut o, "StandardErrorPath", &log);
    o.push_str("</dict>\n</plist>\n");
    o
}

/// systemd 사용자 유닛. 죽으면 다시 띄우고, 멈출 때는 서버에만 SIGTERM을 보낸다(`KillMode=mixed`:
/// 서버가 에이전트 프로세스 그룹을 스스로 거둔다). SIGTERM으로 끝난 종료 코드 143은 정상으로 본다.
/// `jadecode.toml`이 없으면 띄우지 않는다(`ConditionPathExists`: 워크스페이스를 지우면 다시 띄우기를 멈춘다).
pub fn systemd_text(s: &Spec) -> String {
    let mut o = String::new();
    o.push_str("[Unit]\n");
    let what = if s.gateway {
        "remote gateway"
    } else {
        "server"
    };
    o.push_str(&format!(
        "Description=jadecode {what} ({})\n",
        systemd_plain(&s.root.display().to_string())
    ));
    o.push_str(&format!(
        "ConditionPathExists={}\n",
        systemd_plain(&s.marker().display().to_string())
    ));
    o.push_str("\n[Service]\nType=simple\n");
    let exec: Vec<String> = s.argv().iter().map(|a| systemd_quote(a)).collect();
    o.push_str(&format!("ExecStart={}\n", exec.join(" ")));
    o.push_str(&format!(
        "WorkingDirectory={}\n",
        systemd_plain(&s.root.display().to_string())
    ));
    for (k, v) in &s.env {
        o.push_str(&format!(
            "Environment={}\n",
            systemd_quote(&format!("{k}={v}"))
        ));
    }
    o.push_str(&format!("Restart=on-failure\nRestartSec={RESTART_SEC}\n"));
    o.push_str("KillMode=mixed\nKillSignal=SIGTERM\n");
    o.push_str(&format!("TimeoutStopSec={STOP_TIMEOUT_SEC}\n"));
    o.push_str("SuccessExitStatus=130 143\n");
    let log = systemd_plain(&s.log_path().display().to_string());
    o.push_str(&format!("StandardOutput=append:{log}\n"));
    o.push_str(&format!("StandardError=append:{log}\n"));
    o.push_str("\n[Install]\nWantedBy=default.target\n");
    o
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// systemd 따옴표 인자: `\`·`"`는 백슬래시로, 지정자 `%`와 변수 `$`는 두 번 적는다.
fn systemd_quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '%' => o.push_str("%%"),
            '$' => o.push_str("$$"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// 따옴표 없이 쓰는 값(경로): 지정자 `%`만 두 번 적는다.
fn systemd_plain(s: &str) -> String {
    s.replace('%', "%%")
}

// ---------- 서비스 관리자 부르기 ----------

/// 명령 하나의 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOut {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl RunOut {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn success(stdout: &str) -> Self {
        Self {
            code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    pub fn failure(code: i32, stderr: &str) -> Self {
        Self {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    /// 오류 설명(표준 오류, 없으면 표준 출력, 없으면 종료 코드).
    fn reason(&self) -> String {
        let e = self.stderr.trim();
        let o = self.stdout.trim();
        if !e.is_empty() {
            e.to_string()
        } else if !o.is_empty() {
            o.to_string()
        } else {
            format!("종료 코드 {}", self.code)
        }
    }
}

/// `launchctl`·`systemctl`을 부르는 쪽. 시험은 [`DryRun`]을 넣는다.
pub trait Runner: Send {
    fn run(&mut self, argv: &[String]) -> RunOut;
    /// 다시 해 보기 전에 쉰다(가짜는 쉬지 않는다).
    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d)
    }
}

/// 실제로 부른다.
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&mut self, argv: &[String]) -> RunOut {
        let Some((prog, args)) = argv.split_first() else {
            return RunOut::failure(127, "빈 명령");
        };
        match std::process::Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(o) => RunOut {
                code: o.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            },
            Err(e) => RunOut::failure(127, &format!("{prog}: {e}")),
        }
    }
}

type Answer = Box<dyn FnMut(&[String]) -> RunOut + Send>;

/// 부르지 않고 적기만 한다. 답은 기본으로 빈 성공이고, `answering`으로 정할 수 있다.
pub struct DryRun {
    /// 부른 명령(사람이 읽는 한 줄씩).
    pub calls: Vec<String>,
    /// 표준 출력에도 `dry-run: <명령>`으로 찍는다.
    pub echo: bool,
    answer: Option<Answer>,
}

impl DryRun {
    pub fn new(echo: bool) -> Self {
        Self {
            calls: vec![],
            echo,
            answer: None,
        }
    }

    pub fn answering(f: impl FnMut(&[String]) -> RunOut + Send + 'static) -> Self {
        Self {
            calls: vec![],
            echo: false,
            answer: Some(Box::new(f)),
        }
    }
}

impl Runner for DryRun {
    fn run(&mut self, argv: &[String]) -> RunOut {
        let line = show_cmd(argv);
        if self.echo {
            println!("dry-run: {line}");
        }
        self.calls.push(line);
        match &mut self.answer {
            Some(f) => f(argv),
            None => RunOut::default(),
        }
    }

    fn pause(&mut self, _d: Duration) {}
}

/// `JADECODE_SERVICE_DRYRUN=1`이면 찍기만 하는 쪽, 아니면 실제로 부르는 쪽.
pub fn runner_from_env() -> Box<dyn Runner> {
    if dry_run() {
        Box::new(DryRun::new(true))
    } else {
        Box::new(SystemRunner)
    }
}

pub fn dry_run() -> bool {
    std::env::var(DRYRUN_ENV).ok().as_deref() == Some("1")
}

/// 사람이 읽는 명령 한 줄(빈칸이 있는 인자는 작은따옴표로 감싼다).
pub fn show_cmd(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.is_empty() || a.contains(|c: char| c.is_whitespace() || c == '\'') {
                format!("'{}'", a.replace('\'', "'\\''"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn cmd(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

fn systemctl(args: &[&str]) -> Vec<String> {
    let mut v = cmd(&["systemctl", "--user"]);
    v.extend(args.iter().map(|s| s.to_string()));
    v
}

// ---------- 설치·해제·상태 ----------

/// 서비스 상태.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// 유닛 파일이 있다.
    pub installed: bool,
    /// 서비스 관리자가 안다(launchd에 올라감, systemd에서 enabled).
    pub loaded: bool,
    /// 지금 돈다.
    pub running: bool,
    /// 지금은 안 돌지만 서비스 관리자가 곧 (다시) 띄운다(재시작 간격).
    pub starting: bool,
    pub pid: Option<u32>,
}

impl Status {
    /// 서버가 돌거나 곧 뜬다. 앱은 이때 로컬 백엔드를 띄우지 않고 기다린다.
    pub fn up_or_coming(&self) -> bool {
        self.installed && (self.running || self.starting)
    }
}

/// 유닛 파일과 서비스 관리자에게 물어 상태를 낸다. 읽기만 한다.
pub fn status(spec: &Spec, runner: &mut dyn Runner) -> Status {
    let installed = spec.unit_path().exists();
    match spec.platform {
        Platform::Launchd => {
            let out = runner.run(&cmd(&["launchctl", "print", &spec.target()]));
            let (running, pid) = parse_launchctl_print(&out.stdout);
            let loaded = out.ok() && !out.stdout.trim().is_empty();
            Status {
                installed,
                loaded,
                running,
                // KeepAlive라 올라가 있으면 곧 다시 띄운다.
                starting: loaded && !running,
                pid,
            }
        }
        Platform::Systemd => {
            let label = spec.label();
            let out = runner.run(&systemctl(&[
                "show",
                &label,
                "-p",
                "UnitFileState",
                "-p",
                "ActiveState",
                "-p",
                "MainPID",
            ]));
            let (enabled, active, pid) = parse_systemctl_show(&out.stdout);
            Status {
                installed,
                loaded: out.ok() && enabled,
                running: out.ok() && active == "active",
                // 재시작 간격(auto-restart)이나 띄우는 중.
                starting: out.ok() && active == "activating",
                pid,
            }
        }
    }
}

/// `launchctl print`에서 (도는가, pid).
pub fn parse_launchctl_print(out: &str) -> (bool, Option<u32>) {
    let mut running = false;
    let mut pid = None;
    for l in out.lines() {
        let Some((k, v)) = l.trim().split_once(" = ") else {
            continue;
        };
        match k.trim() {
            "state" => running = v.trim() == "running",
            "pid" => pid = v.trim().parse().ok(),
            _ => {}
        }
    }
    (running, pid.filter(|p| *p > 0))
}

/// `systemctl show -p UnitFileState -p ActiveState -p MainPID`에서 (enabled, ActiveState, pid).
pub fn parse_systemctl_show(out: &str) -> (bool, &str, Option<u32>) {
    let (mut enabled, mut active, mut pid) = (false, "", None);
    for l in out.lines() {
        let Some((k, v)) = l.trim().split_once('=') else {
            continue;
        };
        match k {
            "UnitFileState" => enabled = v == "enabled",
            "ActiveState" => active = v,
            "MainPID" => pid = v.parse::<u32>().ok().filter(|p| *p > 0),
            _ => {}
        }
    }
    (enabled, active, pid)
}

/// 유닛 파일이 어떻게 바뀌었나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Created,
    Updated,
    Unchanged,
}

/// 설치 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub change: Change,
    /// 서비스 관리자에게 다시 올렸다(새로 띄웠다).
    pub started: bool,
    pub unit: PathBuf,
    pub log: PathBuf,
    /// 사람에게 알릴 말.
    pub notes: Vec<String>,
}

/// 설치할 수 있는지 본다: 워크스페이스여야 하고, 실행 파일은 절대 경로로 있어야 한다.
pub fn check(spec: &Spec) -> Result<()> {
    // 줄바꿈 같은 제어 문자는 유닛 글에 다른 줄(지시어)을 끼워 넣을 수 있다.
    let ctl = |s: &str| s.chars().any(char::is_control);
    for (what, v) in [
        ("워크스페이스 경로", spec.root.display().to_string()),
        ("실행 파일 경로", spec.exe.display().to_string()),
    ] {
        if ctl(&v) {
            bail!("{what}에 제어 문자가 있어 서비스로 설치할 수 없다: {v:?}");
        }
    }
    if let Some((k, _)) = spec.env.iter().find(|(k, v)| ctl(k) || ctl(v)) {
        bail!("환경 변수 {k:?}에 제어 문자가 있어 서비스로 설치할 수 없다");
    }
    if spec.gateway {
        if !spec.marker().is_file() {
            bail!(
                "원격 접속 설정이 없다(remote.toml 없음): {}",
                spec.root.display()
            );
        }
    } else if !spec.root.join("jadecode.toml").is_file() {
        bail!(
            "jadecode 워크스페이스가 아니다(jadecode.toml 없음): {}",
            spec.root.display()
        );
    }
    if !spec.exe.is_absolute() || !spec.exe.is_file() {
        bail!(
            "jadecode 실행 파일을 찾을 수 없다(절대 경로여야 한다): {}",
            spec.exe.display()
        );
    }
    Ok(())
}

/// 설치하고 띄운다. 다시 불러도 된다: 유닛이 같고 이미 올라가 있으면 아무것도 하지 않고,
/// 유닛이 바뀌었으면 새 유닛으로 다시 띄운다. 없는 폴더(`LaunchAgents`, `systemd/user`, 로그)는 만든다.
pub fn install(spec: &Spec, runner: &mut dyn Runner) -> Result<Installed> {
    check(spec)?;
    let unit = spec.unit_path();
    let log = spec.log_path();
    std::fs::create_dir_all(&spec.unit_dir)
        .with_context(|| format!("만들 수 없다: {}", spec.unit_dir.display()))?;
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d).with_context(|| format!("만들 수 없다: {}", d.display()))?;
    }
    let text = spec.unit_text();
    let change = match std::fs::read_to_string(&unit) {
        Ok(old) if old == text => Change::Unchanged,
        Ok(_) => Change::Updated,
        Err(_) => Change::Created,
    };
    if change != Change::Unchanged {
        write_atomic(&unit, &text)?;
    }
    let mut notes = vec![];
    let started = match spec.platform {
        Platform::Launchd => {
            let st = status(spec, runner);
            if change == Change::Unchanged && st.loaded {
                false
            } else {
                if st.loaded {
                    // 바뀐 plist는 내렸다 올려야 읽는다. 서버는 SIGTERM으로 정상 종료한다.
                    runner.run(&cmd(&["launchctl", "bootout", &spec.target()]));
                }
                // 예전에 `launchctl disable`로 막혔으면 풀어 둔다.
                runner.run(&cmd(&["launchctl", "enable", &spec.target()]));
                let domain = format!("gui/{}", spec.uid);
                let unit_s = unit.display().to_string();
                let boot = cmd(&["launchctl", "bootstrap", &domain, &unit_s]);
                // 막 내린 서비스는 잠시 동안 다시 올리지 못한다(오류 5). 몇 번 다시 해 본다.
                let mut out = runner.run(&boot);
                for _ in 0..5 {
                    if out.ok() {
                        break;
                    }
                    runner.pause(Duration::from_millis(400));
                    out = runner.run(&boot);
                }
                if !out.ok() {
                    bail!("launchctl bootstrap 실패: {}", out.reason());
                }
                true
            }
        }
        Platform::Systemd => {
            let label = spec.label();
            let out = runner.run(&systemctl(&["daemon-reload"]));
            if !out.ok() {
                bail!(
                    "systemctl --user daemon-reload 실패: {} (사용자 systemd가 도는지 확인하라)",
                    out.reason()
                );
            }
            let out = runner.run(&systemctl(&["enable", "--now", &label]));
            if !out.ok() {
                bail!("systemctl --user enable --now 실패: {}", out.reason());
            }
            if change == Change::Updated {
                // 이미 돌던 서비스는 enable --now로 바뀌지 않는다. 새 유닛으로 다시 띄운다.
                let out = runner.run(&systemctl(&["restart", &label]));
                if !out.ok() {
                    bail!("systemctl --user restart 실패: {}", out.reason());
                }
            }
            if let Some(n) = linger_note() {
                notes.push(n);
            }
            change != Change::Unchanged
        }
    };
    Ok(Installed {
        change,
        started,
        unit,
        log,
        notes,
    })
}

/// 사용자 systemd는 로그아웃하면 함께 멈춘다(linger가 꺼져 있으면). 켜는 일은 사람에게 맡긴다.
fn linger_note() -> Option<String> {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty())?;
    if Path::new("/var/lib/systemd/linger").join(&user).exists() {
        return None;
    }
    Some(format!(
        "로그아웃하면 사용자 서비스도 멈춘다. 계속 돌리려면: loginctl enable-linger {user}"
    ))
}

/// 내리고 유닛 파일을 지운다. 서버는 SIGTERM으로 정상 종료한다. 유닛 파일이 있었으면 true.
/// 설치돼 있지 않아도 오류가 아니다(다시 불러도 된다). 워크스페이스가 없어도 된다.
/// 서비스 관리자가 내리지 못하면 유닛 파일을 남기고 오류를 낸다(서버가 계속 도는데 지웠다고 하지 않게).
pub fn uninstall(spec: &Spec, runner: &mut dyn Runner) -> Result<bool> {
    let unit = spec.unit_path();
    let had = unit.exists();
    match spec.platform {
        Platform::Launchd => {
            // 올라가 있지 않으면 bootout은 실패하므로 올라가 있을 때만 부른다.
            if status(spec, runner).loaded {
                let out = runner.run(&cmd(&["launchctl", "bootout", &spec.target()]));
                if !out.ok() {
                    bail!(
                        "launchctl bootout 실패: {} (유닛은 남겨 두었다: {})",
                        out.reason(),
                        unit.display()
                    );
                }
            }
            remove_if_exists(&unit)?;
        }
        Platform::Systemd => {
            let label = spec.label();
            // 유닛 파일이 없으면 systemd도 모른다. 있으면 끄기에 성공해야 지운다.
            let out = runner.run(&systemctl(&["disable", "--now", &label]));
            if had && !out.ok() {
                bail!(
                    "systemctl --user disable --now 실패: {} (유닛은 남겨 두었다: {})",
                    out.reason(),
                    unit.display()
                );
            }
            remove_if_exists(&unit)?;
            // 이미 끄고 지웠다. 다시 읽기에 실패해도 다음 daemon-reload 때 사라진다.
            runner.run(&systemctl(&["daemon-reload"]));
        }
    }
    Ok(had)
}

/// 유닛 폴더에 있는 jadecode 서비스 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub unit: PathBuf,
    /// 유닛 글에서 읽은 워크스페이스(읽지 못했으면 None).
    pub root: Option<PathBuf>,
}

impl Listed {
    /// 워크스페이스가 아직 있는가(없으면 남은 유닛이다).
    pub fn root_exists(&self) -> bool {
        self.root
            .as_ref()
            .is_some_and(|r| r.join("jadecode.toml").is_file())
    }
}

/// 유닛 폴더의 jadecode 서비스들(이름 차례). 워크스페이스를 지운 뒤 남은 유닛을 찾을 때 쓴다.
pub fn list(platform: Platform, unit_dir: &Path) -> Vec<Listed> {
    let Ok(rd) = std::fs::read_dir(unit_dir) else {
        return vec![];
    };
    let mut v: Vec<Listed> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = match platform {
                Platform::Launchd => name
                    .strip_prefix(LABEL_PREFIX)?
                    .strip_suffix(".plist")?
                    .to_string(),
                Platform::Systemd => name.strip_suffix(".service")?.to_string(),
            };
            // 게이트웨이 유닛은 워크스페이스 서비스가 아니다(`jadecode remote`가 다룬다).
            if !id.starts_with("jadecode-") || id == GATEWAY_ID {
                return None;
            }
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            Some(Listed {
                id,
                unit: e.path(),
                root: unit_root(platform, &text),
            })
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// 유닛 글에서 워크스페이스 경로(`WorkingDirectory`)를 읽는다.
pub fn unit_root(platform: Platform, text: &str) -> Option<PathBuf> {
    let raw = match platform {
        Platform::Launchd => {
            let (_, rest) = text.split_once("<key>WorkingDirectory</key>")?;
            let (_, rest) = rest.split_once("<string>")?;
            let (v, _) = rest.split_once("</string>")?;
            xml_unescape(v)
        }
        Platform::Systemd => text
            .lines()
            .find_map(|l| l.strip_prefix("WorkingDirectory="))?
            .replace("%%", "%"),
    };
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// 서비스 이름을 환경에서 꺼내고 지운다. 서버가 띄우는 자식(에이전트, 단계 명령, git 등)이
/// 물려받아 제가 띄운 서버를 서비스라고 적지 않게 한다. 다른 스레드를 띄우기 전에 부른다.
pub fn take_service_env() -> Option<String> {
    let v = std::env::var(SERVICE_ENV).ok().filter(|s| !s.is_empty());
    std::env::remove_var(SERVICE_ENV);
    v
}

/// 로그가 `max`바이트보다 크면 `<이름>.1`로 옮기고(있던 것은 덮는다) 비운다. 옮겼으면 true.
/// 서비스 관리자가 연 파일 서술자는 덧붙이기(`O_APPEND`)라 비운 뒤에도 앞에서부터 이어 쓴다.
pub fn rotate_log(path: &Path, max: u64) -> Result<bool> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("읽을 수 없다: {}", path.display())),
    };
    if len <= max {
        return Ok(false);
    }
    let mut old = path.as_os_str().to_os_string();
    old.push(".1");
    std::fs::copy(path, &old).with_context(|| format!("옮길 수 없다: {}", path.display()))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_len(0))
        .with_context(|| format!("비울 수 없다: {}", path.display()))?;
    Ok(true)
}

fn remove_if_exists(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("지울 수 없다: {}", p.display())),
    }
}

/// 옆 임시 파일에 다 쓴 뒤 이름을 바꾼다(서비스 관리자가 반쪽 파일을 읽지 않게).
fn write_atomic(p: &Path, text: &str) -> Result<()> {
    let mut name = p.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = p.with_file_name(name);
    std::fs::write(&tmp, text).with_context(|| format!("쓸 수 없다: {}", tmp.display()))?;
    std::fs::rename(&tmp, p).with_context(|| format!("쓸 수 없다: {}", p.display()))?;
    Ok(())
}

/// 로그 파일의 마지막 `n`줄. 파일이 크면 끝 256KB만 읽는다. 없으면 빈 글.
pub fn read_tail(path: &Path, n: usize) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e).with_context(|| format!("읽을 수 없다: {}", path.display())),
    };
    let len = f.metadata()?.len();
    let start = len.saturating_sub(256 * 1024);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![];
    f.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    // 중간부터 읽었으면 잘린 첫 줄은 버린다.
    let text = if start > 0 {
        text.split_once('\n').map(|(_, r)| r).unwrap_or("")
    } else {
        &text
    };
    Ok(tail_lines(text, n))
}

/// 글의 마지막 `n`줄(끝 줄바꿈 유지).
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(n);
    let mut o = lines[from..].join("\n");
    if !o.is_empty() {
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(platform: Platform, root: &str, unit_dir: &str) -> Spec {
        let root = PathBuf::from(root);
        let id = service_id(&root);
        Spec {
            platform,
            env: vec![
                (SERVICE_ENV.into(), id.clone()),
                ("PATH".into(), "/opt/homebrew/bin:/usr/bin:/bin".into()),
                ("LANG".into(), "ko_KR.UTF-8".into()),
            ],
            gateway: false,
            id,
            root,
            exe: PathBuf::from("/Applications/jadecode.app/Contents/MacOS/jadecode"),
            unit_dir: PathBuf::from(unit_dir),
            uid: 501,
        }
    }

    #[test]
    fn id_is_stable_and_per_root() {
        let a = service_id(Path::new("/Users/me/jc/Acme Web"));
        assert_eq!(a, "jadecode-acme-web-638febafec2f");
        assert_eq!(a, service_id(Path::new("/Users/me/jc/Acme Web")));
        // 이름이 같아도 경로가 다르면 다른 서비스다.
        assert_ne!(a, service_id(Path::new("/Users/you/jc/Acme Web")));
        assert_eq!(&service_id(Path::new("/"))[..12], "jadecode-ws-");
    }

    #[test]
    fn plist_golden() {
        let s = spec(
            Platform::Launchd,
            "/Users/me/jc/acme",
            "/Users/me/Library/LaunchAgents",
        );
        assert_eq!(s.label(), format!("dev.jadewisemann.{}", s.id));
        assert_eq!(
            s.unit_path(),
            PathBuf::from(format!(
                "/Users/me/Library/LaunchAgents/dev.jadewisemann.{}.plist",
                s.id
            ))
        );
        let want = include_str!("../tests/golden/service.plist").replace("@ID@", &s.id);
        assert_eq!(s.unit_text(), want);
    }

    #[test]
    fn systemd_golden() {
        let s = spec(
            Platform::Systemd,
            "/home/me/jc/acme",
            "/home/me/.config/systemd/user",
        );
        assert_eq!(
            s.unit_path(),
            PathBuf::from(format!("/home/me/.config/systemd/user/{}.service", s.id))
        );
        let want = include_str!("../tests/golden/service.unit").replace("@ID@", &s.id);
        assert_eq!(s.unit_text(), want);
    }

    #[test]
    fn odd_paths_are_escaped() {
        let mut s = spec(Platform::Launchd, "/w/a&b <c>", "/u");
        s.env = vec![("PATH".into(), "/x\"y".into())];
        let p = s.unit_text();
        assert!(p.contains("<string>/w/a&amp;b &lt;c&gt;</string>"), "{p}");
        assert!(p.contains("<string>/x&quot;y</string>"), "{p}");

        let mut s = spec(Platform::Systemd, "/w/my ws 100%", "/u");
        s.exe = PathBuf::from("/opt/a \"b\"/jadecode");
        s.env = vec![("PATH".into(), "/bin:$HOME/bin".into())];
        let u = s.unit_text();
        assert!(
            u.contains(r#"ExecStart="/opt/a \"b\"/jadecode" "server" "--root" "/w/my ws 100%%""#),
            "{u}"
        );
        assert!(u.contains("WorkingDirectory=/w/my ws 100%%\n"), "{u}");
        assert!(u.contains(r#"Environment="PATH=/bin:$$HOME/bin""#), "{u}");
        assert!(
            u.contains("StandardOutput=append:/w/my ws 100%%/.jadecode/logs/server.log"),
            "{u}"
        );
    }

    #[test]
    fn spec_new_collects_env() {
        let s = Spec::new(
            Platform::Systemd,
            Path::new("/no/such/ws"),
            Path::new("/bin/jadecode"),
            Path::new("/u"),
            7,
            Some("/bin".into()),
            None,
        );
        assert_eq!(s.root, PathBuf::from("/no/such/ws"));
        assert_eq!(
            s.env,
            vec![
                (SERVICE_ENV.to_string(), s.id.clone()),
                ("PATH".to_string(), "/bin".to_string())
            ]
        );
    }

    #[test]
    fn parses_manager_output() {
        let print = "gui/501/dev.jadewisemann.x = {\n\tactive count = 1\n\tstate = running\n\tpid = 4242\n\tprogram = /x\n}";
        assert_eq!(parse_launchctl_print(print), (true, Some(4242)));
        assert_eq!(
            parse_launchctl_print("\tstate = not running\n"),
            (false, None)
        );
        let show = "MainPID=77\nActiveState=active\nUnitFileState=enabled\n";
        assert_eq!(parse_systemctl_show(show), (true, "active", Some(77)));
        let show = "MainPID=0\nActiveState=activating\nUnitFileState=disabled\n";
        assert_eq!(parse_systemctl_show(show), (false, "activating", None));
    }

    /// 재시작 간격에 있는 서비스는 곧 뜬다고 본다(앱이 로컬 백엔드를 띄우지 않고 기다리게).
    #[test]
    fn status_tells_restart_gap() {
        let (s, _tmp) = temp_spec(Platform::Systemd);
        install(&s, &mut DryRun::new(false)).unwrap();
        let ask =
            |show: &'static str| status(&s, &mut DryRun::answering(move |_| RunOut::success(show)));
        let st = ask("UnitFileState=enabled\nActiveState=activating\nMainPID=0\n");
        assert!(st.loaded && !st.running && st.starting && st.up_or_coming());
        let st = ask("UnitFileState=enabled\nActiveState=inactive\nMainPID=0\n");
        assert!(
            st.loaded && !st.up_or_coming(),
            "멈춘 서비스는 기다리지 않는다"
        );
        let st = ask("UnitFileState=enabled\nActiveState=active\nMainPID=5\n");
        assert!(st.running && st.up_or_coming());

        let (s, _tmp) = temp_spec(Platform::Launchd);
        let print = |out: RunOut| status(&s, &mut DryRun::answering(move |_| out.clone()));
        // 유닛 파일이 없으면 무엇이 올라가 있든 기다리지 않는다.
        assert!(!print(RunOut::success("state = running\n")).up_or_coming());
        install(&s, &mut DryRun::new(false)).unwrap();
        let st = print(RunOut::success("state = not running\n"));
        assert!(st.starting && st.up_or_coming());
        assert!(!print(RunOut::failure(113, "")).up_or_coming());
    }

    #[test]
    fn tail_keeps_last_lines() {
        assert_eq!(tail_lines("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(tail_lines("a\nb", 5), "a\nb\n");
        assert_eq!(tail_lines("", 5), "");
    }

    /// 임시 워크스페이스와, 아직 없는 유닛 폴더로 만든 설정.
    fn temp_spec(platform: Platform) -> (Spec, jc_core::testkit::TempRoot) {
        let tmp = jc_core::testkit::TempRoot::new("jsv");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        jc_core::Workspace::init(&ws, "ws").unwrap();
        let s = Spec::new(
            platform,
            &ws,
            Path::new("/bin/sh"),
            &tmp.path().join("home/units"),
            501,
            Some("/usr/bin:/bin".into()),
            None,
        );
        (s, tmp)
    }

    /// 게이트웨이 유닛: 같은 유닛 글에 `remote serve --config <폴더>`, 표식은 `remote.toml`, 로그는 `remote.log`.
    fn gateway_spec(platform: Platform) -> (Spec, jc_core::testkit::TempRoot) {
        let tmp = jc_core::testkit::TempRoot::new("jgw");
        let cfg = tmp.path().join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        let mut s = Spec::new(
            platform,
            &cfg,
            Path::new("/bin/sh"),
            &tmp.path().join("units"),
            501,
            None,
            None,
        );
        s.id = GATEWAY_ID.into();
        s.gateway = true;
        s.env[0].1 = GATEWAY_ID.into();
        (s, tmp)
    }

    #[test]
    fn gateway_unit_runs_remote_serve() {
        let (s, tmp) = gateway_spec(Platform::Systemd);
        let cfg = s.root.display().to_string();
        assert_eq!(s.label(), "jadecode-remote.service");
        assert_eq!(
            s.argv(),
            ["/bin/sh", "remote", "serve", "--config", cfg.as_str()]
        );
        let text = s.unit_text();
        assert!(
            text.contains("Description=jadecode remote gateway"),
            "{text}"
        );
        assert!(
            text.contains(&format!("ConditionPathExists={cfg}/remote.toml")),
            "{text}"
        );
        assert!(
            text.contains(&format!("StandardOutput=append:{cfg}/remote.log")),
            "{text}"
        );
        assert!(
            text.contains("Environment=\"JADECODE_SERVICE=jadecode-remote\""),
            "{text}"
        );
        // 설정이 없으면 설치하지 않는다.
        assert!(install(&s, &mut DryRun::new(false)).is_err());
        std::fs::write(s.root.join("remote.toml"), "enabled = true\n").unwrap();
        let mut r = DryRun::new(false);
        let got = install(&s, &mut r).unwrap();
        assert_eq!(got.change, Change::Created);
        assert_eq!(
            r.calls,
            [
                "systemctl --user daemon-reload".to_string(),
                "systemctl --user enable --now jadecode-remote.service".to_string(),
            ]
        );
        // 워크스페이스 서비스 목록에는 나오지 않는다.
        assert!(list(Platform::Systemd, &tmp.path().join("units")).is_empty());
        let mut r = DryRun::new(false);
        assert!(uninstall(&s, &mut r).unwrap());
        assert_eq!(
            r.calls[0],
            "systemctl --user disable --now jadecode-remote.service"
        );

        let (l, _tmp) = gateway_spec(Platform::Launchd);
        assert_eq!(l.label(), "dev.jadewisemann.jadecode-remote");
        let plist = l.unit_text();
        assert!(plist.contains("<string>remote</string>"), "{plist}");
        assert!(plist.contains("remote.toml</key>"), "{plist}");
    }

    #[test]
    fn systemd_install_is_idempotent() {
        let (mut s, _tmp) = temp_spec(Platform::Systemd);
        let u = s.label();
        let mut r = DryRun::new(false);
        let got = install(&s, &mut r).unwrap();
        assert_eq!(got.change, Change::Created);
        assert!(got.started);
        assert_eq!(std::fs::read_to_string(&got.unit).unwrap(), s.unit_text());
        assert!(s.root.join(".jadecode/logs").is_dir(), "로그 폴더를 만든다");
        assert_eq!(
            r.calls,
            [
                "systemctl --user daemon-reload".to_string(),
                format!("systemctl --user enable --now {u}"),
            ]
        );

        // 같은 유닛으로 다시: 다시 띄우지 않는다.
        let mut r = DryRun::new(false);
        let again = install(&s, &mut r).unwrap();
        assert_eq!((again.change, again.started), (Change::Unchanged, false));
        assert!(
            !r.calls.iter().any(|c| c.contains("restart")),
            "{:?}",
            r.calls
        );

        // 유닛이 바뀌면(예: 실행 파일 경로) 새 유닛으로 다시 띄운다.
        s.exe = PathBuf::from("/bin/ls");
        let mut r = DryRun::new(false);
        let upd = install(&s, &mut r).unwrap();
        assert_eq!(upd.change, Change::Updated);
        assert_eq!(
            r.calls.last().unwrap(),
            &format!("systemctl --user restart {u}")
        );

        // 내리기: 파일을 지우고 다시 불러도 오류가 아니다.
        let mut r = DryRun::new(false);
        assert!(uninstall(&s, &mut r).unwrap());
        assert!(!s.unit_path().exists());
        assert_eq!(
            r.calls,
            [
                format!("systemctl --user disable --now {u}"),
                "systemctl --user daemon-reload".to_string(),
            ]
        );
        assert!(!uninstall(&s, &mut DryRun::new(false)).unwrap());
    }

    #[test]
    fn launchd_install_bootstraps_once() {
        let (s, _tmp) = temp_spec(Platform::Launchd);
        let target = format!("gui/501/{}", s.label());
        // 아직 올라가 있지 않다(print 실패).
        let mut r = DryRun::answering(|a| {
            if a[1] == "print" {
                RunOut::failure(113, "Could not find service")
            } else {
                RunOut::default()
            }
        });
        let got = install(&s, &mut r).unwrap();
        assert_eq!((got.change, got.started), (Change::Created, true));
        assert_eq!(
            r.calls,
            [
                format!("launchctl print {target}"),
                format!("launchctl enable {target}"),
                format!("launchctl bootstrap gui/501 {}", s.unit_path().display()),
            ]
        );

        // 같은 plist가 이미 올라가 있으면 아무것도 하지 않는다.
        let mut r = DryRun::answering(|_| RunOut::success("state = running\npid = 9\n"));
        let again = install(&s, &mut r).unwrap();
        assert_eq!((again.change, again.started), (Change::Unchanged, false));
        assert_eq!(r.calls, [format!("launchctl print {target}")]);
        assert_eq!(
            status(&s, &mut r),
            Status {
                installed: true,
                loaded: true,
                running: true,
                starting: false,
                pid: Some(9)
            }
        );

        // 내리기는 올라가 있으면 bootout 뒤 파일을 지운다.
        let mut r = DryRun::answering(|_| RunOut::success("state = running\npid = 9\n"));
        assert!(uninstall(&s, &mut r).unwrap());
        assert_eq!(
            r.calls,
            [
                format!("launchctl print {target}"),
                format!("launchctl bootout {target}")
            ]
        );
        assert!(!s.unit_path().exists());
        // 올라가 있지 않으면 bootout을 부르지 않는다(실패해도 상관없는 호출을 하지 않는다).
        let mut r = DryRun::answering(|_| RunOut::failure(113, "Could not find service"));
        assert!(!uninstall(&s, &mut r).unwrap());
        assert_eq!(r.calls, [format!("launchctl print {target}")]);
    }

    /// 서비스 관리자가 내리지 못하면 유닛을 남기고 오류를 낸다.
    #[test]
    fn uninstall_keeps_unit_when_manager_fails() {
        let (s, _tmp) = temp_spec(Platform::Systemd);
        install(&s, &mut DryRun::new(false)).unwrap();
        let mut r = DryRun::answering(|a| {
            if a[2] == "disable" {
                RunOut::failure(1, "Failed to connect to bus: No medium found")
            } else {
                RunOut::default()
            }
        });
        let e = uninstall(&s, &mut r).unwrap_err().to_string();
        assert!(
            e.contains("No medium found") && e.contains("남겨 두었다"),
            "{e}"
        );
        assert!(s.unit_path().exists());
        assert!(!r.calls.iter().any(|c| c.contains("daemon-reload")));

        let (s, _tmp) = temp_spec(Platform::Launchd);
        install(&s, &mut DryRun::new(false)).unwrap();
        let mut r = DryRun::answering(|a| match a[1].as_str() {
            "print" => RunOut::success("state = running\npid = 9\n"),
            _ => RunOut::failure(5, "Boot-out failed: 5: Input/output error"),
        });
        let e = uninstall(&s, &mut r).unwrap_err().to_string();
        assert!(e.contains("Input/output error"), "{e}");
        assert!(s.unit_path().exists());
    }

    /// 워크스페이스를 지운 뒤에도 같은 이름으로 찾아 내리고, 목록에서 남은 유닛을 알아본다.
    #[test]
    fn orphaned_unit_is_found_and_removed() {
        for platform in [Platform::Systemd, Platform::Launchd] {
            let (s, tmp) = temp_spec(platform);
            install(&s, &mut DryRun::new(false)).unwrap();
            let listed = list(platform, &s.unit_dir);
            assert_eq!(
                listed,
                [Listed {
                    id: s.id.clone(),
                    unit: s.unit_path(),
                    root: Some(s.root.clone()),
                }]
            );
            assert!(listed[0].root_exists());

            std::fs::remove_dir_all(&s.root).unwrap();
            assert!(!list(platform, &s.unit_dir)[0].root_exists());
            // 지운 폴더를 다시 불러도 같은 서비스다.
            let again = Spec::new(
                platform,
                &tmp.path().join("ws"),
                Path::new("/bin/sh"),
                &s.unit_dir,
                501,
                None,
                None,
            );
            assert_eq!(again.id, s.id);
            assert!(uninstall(&again, &mut DryRun::new(false)).unwrap());
            assert!(list(platform, &s.unit_dir).is_empty());
        }
        // jadecode 유닛이 아닌 파일은 보지 않는다.
        let tmp = jc_core::testkit::TempRoot::new("jsl");
        std::fs::write(tmp.path().join("other.service"), "").unwrap();
        std::fs::write(tmp.path().join("dev.jadewisemann.x.plist"), "").unwrap();
        assert!(list(Platform::Systemd, tmp.path()).is_empty());
        assert!(list(Platform::Launchd, tmp.path()).is_empty());
        assert!(list(Platform::Systemd, &tmp.path().join("none")).is_empty());
    }

    #[test]
    fn unit_root_reads_escaped_paths() {
        let s = spec(Platform::Launchd, "/w/a&b <c>", "/u");
        assert_eq!(
            unit_root(Platform::Launchd, &s.unit_text()),
            Some(PathBuf::from("/w/a&b <c>"))
        );
        let s = spec(Platform::Systemd, "/w/my ws 100%", "/u");
        assert_eq!(
            unit_root(Platform::Systemd, &s.unit_text()),
            Some(PathBuf::from("/w/my ws 100%"))
        );
        assert_eq!(unit_root(Platform::Systemd, "[Unit]\n"), None);
    }

    /// 줄바꿈이 든 경로는 유닛에 지시어를 끼워 넣을 수 있어 거절한다.
    #[test]
    fn install_refuses_control_characters() {
        let (mut s, tmp) = temp_spec(Platform::Systemd);
        s.exe = PathBuf::from("/bin/sh\nExecStartPre=/bin/true");
        let e = check(&s).unwrap_err().to_string();
        assert!(e.contains("제어 문자"), "{e}");

        let odd = tmp.path().join("a\nExecStartPre=x");
        std::fs::create_dir_all(&odd).unwrap();
        jc_core::Workspace::init(&odd, "odd").unwrap();
        let s = Spec::new(
            Platform::Systemd,
            &odd,
            Path::new("/bin/sh"),
            &tmp.path().join("u"),
            1,
            None,
            None,
        );
        let mut r = DryRun::new(false);
        let e = install(&s, &mut r).unwrap_err().to_string();
        assert!(e.contains("제어 문자"), "{e}");
        assert!(r.calls.is_empty() && !s.unit_path().exists());

        let (mut s, _tmp) = temp_spec(Platform::Launchd);
        s.env.push(("X".into(), "a\u{7}b".into()));
        assert!(check(&s).is_err());
    }

    #[test]
    fn take_service_env_clears_it() {
        std::env::set_var(SERVICE_ENV, "jadecode-x-1");
        assert_eq!(take_service_env().as_deref(), Some("jadecode-x-1"));
        assert!(std::env::var_os(SERVICE_ENV).is_none());
        assert_eq!(take_service_env(), None);
    }

    #[test]
    fn rotate_log_moves_big_logs() {
        let tmp = jc_core::testkit::TempRoot::new("jsr");
        let log = tmp.path().join("server.log");
        assert!(!rotate_log(&log, 10).unwrap(), "없으면 아무것도 안 한다");
        std::fs::write(&log, "0123456789").unwrap();
        assert!(!rotate_log(&log, 10).unwrap());
        // 덧붙이기로 연 서술자(서비스 관리자)는 비운 뒤 앞에서부터 쓴다.
        let mut fd = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(&mut fd, b"abc").unwrap();
        assert!(rotate_log(&log, 10).unwrap());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("server.log.1")).unwrap(),
            "0123456789abc"
        );
        std::io::Write::write_all(&mut fd, b"new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new\n");
    }

    #[test]
    fn launchd_bootstrap_retries_then_reports() {
        let (s, _tmp) = temp_spec(Platform::Launchd);
        let mut r = DryRun::answering(|a| match a[1].as_str() {
            "bootstrap" => RunOut::failure(5, "Bootstrap failed: 5: Input/output error"),
            "print" => RunOut::failure(113, ""),
            _ => RunOut::default(),
        });
        let e = install(&s, &mut r).unwrap_err().to_string();
        assert!(e.contains("Input/output error"), "{e}");
        assert_eq!(
            r.calls.iter().filter(|c| c.contains("bootstrap")).count(),
            6
        );
    }

    #[test]
    fn install_refuses_non_workspace_and_relative_exe() {
        let (mut s, tmp) = temp_spec(Platform::Systemd);
        s.exe = PathBuf::from("jadecode");
        let e = install(&s, &mut DryRun::new(false))
            .unwrap_err()
            .to_string();
        assert!(e.contains("절대 경로"), "{e}");

        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let s = Spec::new(
            Platform::Systemd,
            &plain,
            Path::new("/bin/sh"),
            &tmp.path().join("u"),
            1,
            None,
            None,
        );
        let mut r = DryRun::new(false);
        let e = install(&s, &mut r).unwrap_err().to_string();
        assert!(e.contains("워크스페이스가 아니다"), "{e}");
        assert!(r.calls.is_empty());
        assert!(!s.unit_path().exists());
    }

    #[test]
    fn systemd_failure_is_reported() {
        let (s, _tmp) = temp_spec(Platform::Systemd);
        let mut r =
            DryRun::answering(|_| RunOut::failure(1, "Failed to connect to bus: No medium found"));
        let e = install(&s, &mut r).unwrap_err().to_string();
        assert!(e.contains("No medium found"), "{e}");
    }

    #[test]
    fn show_cmd_quotes_spaces() {
        let v = cmd(&["launchctl", "bootstrap", "gui/1", "/a b/c.plist"]);
        assert_eq!(show_cmd(&v), "launchctl bootstrap gui/1 '/a b/c.plist'");
    }

    /// 실패 설명은 표준 오류, 표준 출력, 종료 코드 순으로 고른다.
    #[test]
    fn failure_reason_prefers_output() {
        assert_eq!(RunOut::failure(5, " boom \n").reason(), "boom");
        let out = RunOut {
            code: 1,
            stdout: "only out".into(),
            stderr: String::new(),
        };
        assert_eq!(out.reason(), "only out");
        assert_eq!(RunOut::failure(113, "").reason(), "종료 코드 113");
    }
}
