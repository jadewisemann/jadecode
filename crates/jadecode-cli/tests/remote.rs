//! `jadecode remote …`를 실제 바이너리로 본다. HOME·XDG_CONFIG_HOME은 임시 폴더이고
//! `JADECODE_SERVICE_DRYRUN=1`이라 systemctl은 부르지 않는다(실제 사용자 설정은 건드리지 않는다).

use jc_core::testkit::TempRoot;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_jadecode");

struct Env {
    tmp: TempRoot,
}

impl Env {
    fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    fn config(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home().join("Library/Application Support/jadecode")
        } else {
            self.tmp.path().join("xdg/jadecode")
        }
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.tmp.path())
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.tmp.path().join("xdg"))
            .env("JADECODE_SERVICE_DRYRUN", "1")
            .env("JADECODE_SERVICE_PLATFORM", "systemd")
            .env_remove("JADECODE_WORKSPACE")
            .env_remove("JADECODE_SOCKET")
            .env_remove("JADECODE_SERVICE")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

fn ok(r: (bool, String, String)) -> String {
    assert!(r.0, "실패: {}{}", r.1, r.2);
    r.1
}

#[test]
fn remote_enable_pair_and_disable_in_a_temp_config() {
    let e = Env {
        tmp: TempRoot::new("jcrc"),
    };
    std::fs::create_dir_all(e.home()).unwrap();
    // init은 이 컴퓨터의 워크스페이스 목록에 넣는다.
    let ws = e.tmp.path().join("acme");
    ok(e.run(&["init", ws.to_str().unwrap()]));
    let reg = std::fs::read_to_string(e.config().join("workspaces.json")).unwrap();
    assert!(reg.contains("acme"), "{reg}");

    let (ok_pair, _, err) = e.run(&["remote", "pair"]);
    assert!(!ok_pair && err.contains("꺼져"), "{err}");

    let root = e.tmp.path().join("roots").display().to_string();
    let out = ok(e.run(&["remote", "enable", "--root", &root]));
    assert!(
        out.contains("dry-run: systemctl --user enable --now jadecode-remote.service"),
        "{out}"
    );
    let unit = e
        .tmp
        .path()
        .join("xdg/systemd/user/jadecode-remote.service");
    let text = std::fs::read_to_string(&unit).unwrap();
    assert!(text.contains("\"remote\" \"serve\" \"--config\""), "{text}");

    let out = ok(e.run(&["remote", "status"]));
    assert!(out.contains("원격 접속: 켜짐"), "{out}");
    assert!(out.contains(&root), "{out}");

    let out = ok(e.run(&["remote", "pair"]));
    let code = out
        .lines()
        .find_map(|l| l.strip_prefix("코드: "))
        .expect("코드 줄")
        .replace('-', "");
    assert_eq!(code.len(), 16, "{out}");
    assert!(out.contains("#pair="), "{out}");
    let stored = std::fs::read_to_string(e.config().join("remote-pairing.json")).unwrap();
    assert!(!stored.contains(&code), "코드는 해시로만 남는다");

    let out = ok(e.run(&["remote", "devices"]));
    assert!(out.contains("연결한 기기가 없다"), "{out}");
    let (gone, _, err) = e.run(&["remote", "revoke", "nobody"]);
    assert!(!gone && err.contains("그런 기기가 없다"), "{err}");

    // 경고: 밖에서 닿는 주소.
    let out = ok(e.run(&["remote", "enable", "--addr", "0.0.0.0:7391", "--no-service"]));
    assert!(out.contains("경고"), "{out}");

    let out = ok(e.run(&["remote", "disable"]));
    assert!(out.contains("껐다"), "{out}");
    assert!(!unit.exists());
}

/// 워크스페이스 서버 아래(에이전트 자리)에서 부르면 기기를 더하지 못한다.
#[test]
fn remote_pair_is_refused_under_a_workspace_server() {
    let e = Env {
        tmp: TempRoot::new("jcra"),
    };
    std::fs::create_dir_all(e.home()).unwrap();
    let ws = e.tmp.path().join("acme");
    ok(e.run(&["init", ws.to_str().unwrap()]));
    ok(e.run(&["remote", "enable", "--no-service"]));
    // 이 시험 프로세스가 그 워크스페이스의 서버인 것처럼 적는다. CLI는 이 프로세스의 자식이다.
    write_server_json(&ws, std::process::id());
    let (done, _, err) = e.run(&["remote", "pair"]);
    assert!(!done, "에이전트 자리에서 코드가 나왔다");
    assert!(err.contains("에이전트 안에서는"), "{err}");
    // 읽기는 된다.
    ok(e.run(&["remote", "status"]));
}

fn write_server_json(ws: &Path, pid: u32) {
    std::fs::write(
        ws.join(".jadecode/server.json"),
        format!("{{\"pid\":{pid},\"socket\":\"\"}}"),
    )
    .unwrap();
}
