//! `jadecode service …`와 `jadecode server`의 상주 실행 동작을 실제 바이너리로 본다.
//! HOME은 임시 폴더이고 `JADECODE_SERVICE_DRYRUN=1`이라 launchctl·systemctl은 부르지 않는다.

use jc_core::testkit::TempRoot;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_jadecode");

struct Env {
    tmp: TempRoot,
    ws: PathBuf,
}

impl Env {
    fn new(tag: &str) -> Self {
        let tmp = TempRoot::new(tag);
        let ws = tmp.path().join("acme");
        std::fs::create_dir_all(&ws).unwrap();
        jc_core::Workspace::init(&ws, "acme").unwrap();
        let ws = std::fs::canonicalize(&ws).unwrap();
        Self { tmp, ws }
    }

    fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    /// 바깥 환경(HOME·작업 폴더·소켓)에 기대지 않는 명령.
    fn cmd(&self, platform: &str, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(self.tmp.path())
            .env("HOME", self.home())
            .env("JADECODE_SERVICE_DRYRUN", "1")
            .env("JADECODE_SERVICE_PLATFORM", platform)
            .env("JADECODE_NO_CONNECTORS", "1")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("JADECODE_WORKSPACE")
            .env_remove("JADECODE_SOCKET")
            .env_remove("JADECODE_SERVICE")
            .stdin(Stdio::null());
        c
    }

    fn run(&self, platform: &str, args: &[&str]) -> (bool, String, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = self.cmd(platform, args).output().unwrap();
        (
            status.success(),
            String::from_utf8_lossy(&stdout).into_owned(),
            String::from_utf8_lossy(&stderr).into_owned(),
        )
    }

    fn id(&self) -> String {
        jc_server::service::service_id(&self.ws)
    }
}

fn exe() -> String {
    std::fs::canonicalize(BIN).unwrap().display().to_string()
}

#[test]
fn systemd_install_status_uninstall_dry_run() {
    let e = Env::new("jcsv");
    let ws = e.ws.display().to_string();
    let id = e.id();
    let unit = e.home().join(format!(".config/systemd/user/{id}.service"));

    let (ok, out, err) = e.run("systemd", &["service", "install", "--root", &ws]);
    assert!(ok, "{out}\n{err}");
    assert!(
        out.contains("dry-run: systemctl --user daemon-reload\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "dry-run: systemctl --user enable --now {id}.service\n"
        )),
        "{out}"
    );
    assert!(out.contains(&format!("서비스 {id}: 설치했다")), "{out}");
    // 없던 폴더(~/.config/systemd/user, 로그 폴더)를 만들고, 지금 바이너리의 절대 경로를 적는다.
    let text = std::fs::read_to_string(&unit).unwrap();
    assert!(
        text.contains(&format!(
            "ExecStart=\"{}\" \"server\" \"--root\" \"{ws}\"\n",
            exe()
        )),
        "{text}"
    );
    assert!(text.contains(&format!("Environment=\"JADECODE_SERVICE={id}\"")));
    assert!(e.ws.join(".jadecode/logs").is_dir());

    // 다시 설치해도 같다.
    let (ok, out, _) = e.run("systemd", &["service", "install", "--root", &ws]);
    assert!(ok);
    assert!(out.contains("이미 설치돼 있다"), "{out}");
    assert!(!out.contains("restart"), "{out}");

    // 워크스페이스 안에서는 --root 없이도 찾는다.
    let mut c = e.cmd("systemd", &["service", "status"]);
    c.current_dir(e.ws.join("work"));
    let out = String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned();
    assert!(out.contains(&format!("서비스: {id} (systemd)")), "{out}");
    assert!(out.contains("(있음)"), "{out}");
    assert!(out.contains("서버: 없음"), "{out}");

    let (ok, out, _) = e.run("systemd", &["service", "uninstall", "--root", &ws]);
    assert!(ok);
    assert!(out.contains(&format!(
        "dry-run: systemctl --user disable --now {id}.service"
    )));
    assert!(out.contains("내리고 지웠다"), "{out}");
    assert!(!unit.exists());
    let (ok, out, _) = e.run("systemd", &["service", "uninstall", "--root", &ws]);
    assert!(ok);
    assert!(out.contains("설치돼 있지 않다"), "{out}");
}

#[test]
fn launchd_install_writes_plist_and_bootstraps() {
    let e = Env::new("jclv");
    let ws = e.ws.display().to_string();
    let id = e.id();
    let plist = e
        .home()
        .join(format!("Library/LaunchAgents/dev.jadewisemann.{id}.plist"));
    let (ok, out, err) = e.run("launchd", &["service", "install", "--root", &ws]);
    assert!(ok, "{out}\n{err}");
    assert!(
        out.contains("dry-run: launchctl bootstrap gui/")
            && out.contains(&format!(" {}\n", plist.display())),
        "{out}"
    );
    let text = std::fs::read_to_string(&plist).unwrap();
    assert!(
        text.contains(&format!("\t\t<string>{}</string>\n", exe())),
        "{text}"
    );
    // 워크스페이스(jadecode.toml)가 있는 동안만 다시 띄운다.
    assert!(
        text.contains(&format!(
            "<key>KeepAlive</key>\n\t<dict>\n\t\t<key>PathState</key>\n\t\t<dict>\n\t\t\t<key>{ws}/jadecode.toml</key>\n\t\t\t<true/>"
        )),
        "{text}"
    );
    assert!(text.contains(&format!("<string>{ws}/.jadecode/logs/server.log</string>")));

    let (ok, out, _) = e.run("launchd", &["service", "uninstall", "--root", &ws]);
    assert!(ok);
    // 올라가 있을 때만 bootout한다(dry-run은 아무것도 올라가 있지 않다고 본다).
    assert!(
        out.contains("dry-run: launchctl print gui/")
            && out.contains(&format!("/dev.jadewisemann.{id}\n")),
        "{out}"
    );
    assert!(!out.contains("bootout"), "{out}");
    assert!(!plist.exists());
}

#[test]
fn install_refuses_non_workspace() {
    let e = Env::new("jcnv");
    let plain = e.tmp.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let (ok, out, err) = e.run(
        "systemd",
        &["service", "install", "--root", &plain.display().to_string()],
    );
    assert!(!ok, "{out}");
    assert!(err.contains("워크스페이스가 아니다"), "{err}");
    assert!(!out.contains("dry-run"), "{out}");
    assert!(!e.home().exists(), "아무것도 만들지 않는다");
    // 워크스페이스 밖에서 --root 없이 불러도 거절한다.
    let (ok, _, err) = e.run("systemd", &["service", "install"]);
    assert!(!ok);
    assert!(err.contains("--root"), "{err}");
}

/// 워크스페이스를 지운 뒤에도 서비스를 찾아 내린다(--root 그대로, 또는 service list의 이름으로).
#[test]
fn orphaned_service_can_be_listed_and_removed() {
    for platform in ["systemd", "launchd"] {
        let e = Env::new("jcov");
        let ws = e.ws.display().to_string();
        let id = e.id();
        let (ok, out, err) = e.run(platform, &["service", "install", "--root", &ws]);
        assert!(ok, "{out}\n{err}");
        let (ok, out, _) = e.run(platform, &["service", "list"]);
        assert!(ok);
        assert_eq!(out, format!("{id}\t{ws}\n"));

        std::fs::remove_dir_all(&e.ws).unwrap();
        let (_, out, _) = e.run(platform, &["service", "list"]);
        assert!(out.contains("워크스페이스 없음"), "{out}");
        assert!(
            out.contains(&format!("service uninstall --id {id}")),
            "{out}"
        );
        let (ok, out, err) = e.run(platform, &["service", "status", "--root", &ws]);
        assert!(ok, "{err}");
        assert!(out.contains(&format!("서비스: {id}")), "{out}");
        assert!(out.contains("워크스페이스: 없음"), "{out}");
        // 설치는 여전히 거절한다.
        let (ok, _, err) = e.run(platform, &["service", "install", "--root", &ws]);
        assert!(!ok && err.contains("워크스페이스가 아니다"), "{err}");

        let (ok, out, err) = if platform == "systemd" {
            e.run(platform, &["service", "uninstall", "--root", &ws])
        } else {
            e.run(platform, &["service", "uninstall", "--id", &id])
        };
        assert!(ok, "{out}\n{err}");
        assert!(
            out.contains(&format!("서비스 {id}: 내리고 지웠다")),
            "{out}"
        );
        let (_, out, _) = e.run(platform, &["service", "list"]);
        assert!(out.contains("설치된 jadecode 서비스가 없다"), "{out}");
        let (ok, _, err) = e.run(platform, &["service", "uninstall", "--id", &id]);
        assert!(!ok && err.contains("그런 서비스가 없다"), "{err}");
    }
}

#[test]
fn logs_prints_the_tail() {
    let e = Env::new("jcgv");
    let ws = e.ws.display().to_string();
    let (ok, _, err) = e.run("systemd", &["service", "logs", "--root", &ws]);
    assert!(!ok);
    assert!(err.contains("로그가 아직 없다"), "{err}");
    let log = e.ws.join(".jadecode/logs/server.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "one\ntwo\nthree\n").unwrap();
    let (ok, out, _) = e.run("systemd", &["service", "logs", "--root", &ws, "-n", "2"]);
    assert!(ok);
    assert_eq!(out, "two\nthree\n");
}

/// 서비스 유닛이 띄우는 그대로(`server --root`, `JADECODE_SERVICE`) 띄우고,
/// 두 번째 서버는 75로 물러나며, SIGTERM이면 정상 종료(143)하고 server.json을 치운다.
#[test]
fn server_refuses_second_and_stops_on_sigterm() {
    let e = Env::new("jcsg");
    let ws = e.ws.display().to_string();
    // 서비스로 뜨면 너무 큰 로그를 넘긴다.
    let log = e.ws.join(".jadecode/logs/server.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let big = vec![b'x'; jc_server::service::LOG_MAX_BYTES as usize + 1];
    std::fs::write(&log, &big).unwrap();
    let mut first = e.cmd("systemd", &["server", "--root", &ws]);
    first
        .env("JADECODE_SERVICE", "jadecode-acme-test")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = first.spawn().unwrap();
    let sj = e.ws.join(".jadecode/server.json");
    let info = wait_for(&sj, Duration::from_secs(30));
    assert_eq!(info["service"], "jadecode-acme-test");
    assert_eq!(info["pid"], child.id());
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
    assert_eq!(
        std::fs::metadata(log.with_file_name("server.log.1"))
            .unwrap()
            .len(),
        big.len() as u64
    );

    let out = e
        .cmd("systemd", &["server", "--root", &ws])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(75), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("이미 서버가 돈다"), "{err}");
    assert!(err.contains("서비스 jadecode-acme-test"), "{err}");
    // 먼저 돌던 서버는 그대로다.
    assert_eq!(wait_for(&sj, Duration::from_secs(1)), info);

    let st = e.run("systemd", &["service", "status", "--root", &ws]).1;
    assert!(st.contains("응답함 (다른 서비스"), "{st}");

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let t0 = Instant::now();
    let code = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s.code();
        }
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "SIGTERM 뒤 끝나지 않았다"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code, Some(143));
    assert!(!sj.exists(), "정상 종료하면 server.json을 지운다");
}

fn wait_for(p: &Path, within: Duration) -> serde_json::Value {
    let t0 = Instant::now();
    loop {
        if let Some(v) = std::fs::read_to_string(p)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
        {
            return v;
        }
        assert!(t0.elapsed() < within, "{}이 생기지 않았다", p.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}
