//! `jadecode service install|uninstall|status|logs|list [--root <ws>]`: 워크스페이스 서버를 상주 서비스로.
//! 유닛 글과 설치는 `jc_server::service`가 한다(앱의 설정 화면도 같은 코드를 쓴다).
//! `JADECODE_SERVICE_DRYRUN=1`이면 `launchctl`·`systemctl`을 부르지 않고 명령만 찍는다.

use anyhow::{bail, Context, Result};
use jc_core::cli_args::{flag, has_flag};
use jc_rpc::{probe_alive, Endpoint};
use jc_server::service::{self, Change, Spec};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const USAGE: &str =
    "service install|uninstall|status|logs [--root <ws>] [-n <줄 수>] | service uninstall --id <id> | service list";

pub fn run(args: &[String]) -> Result<()> {
    let sub = args.get(1).map(String::as_str);
    let exe = || {
        std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .context("jadecode 실행 파일 경로를 알 수 없다")
    };
    let mut runner = service::runner_from_env();
    match sub {
        Some("install") => {
            let spec = Spec::from_env(&service_root(args, true)?, &exe()?)?;
            let got = service::install(&spec, runner.as_mut())?;
            jc_server::gateway::store::register_quiet(&spec.root);
            let what = match got.change {
                Change::Created => "설치했다",
                Change::Updated => "유닛을 고쳐 다시 띄웠다",
                Change::Unchanged if got.started => "다시 올렸다",
                Change::Unchanged => "이미 설치돼 있다(바뀐 것 없음)",
            };
            println!("서비스 {}: {what}", spec.id);
            println!("유닛: {}", got.unit.display());
            println!("로그: {}", got.log.display());
            if let Some(n) = other_server(&spec) {
                println!("{n}");
            }
            for n in got.notes {
                println!("참고: {n}");
            }
            Ok(())
        }
        Some("uninstall") => {
            let spec = match flag(args, "--id") {
                Some(id) => spec_for_id(&id, &exe()?)?,
                None => Spec::from_env(&service_root(args, false)?, &exe()?)?,
            };
            let had = service::uninstall(&spec, runner.as_mut())?;
            if had {
                println!("서비스 {}: 내리고 지웠다", spec.id);
            } else {
                println!("서비스 {}: 설치돼 있지 않다", spec.id);
            }
            Ok(())
        }
        Some("status") => {
            let spec = Spec::from_env(&service_root(args, false)?, &exe()?)?;
            let st = service::status(&spec, runner.as_mut());
            print!("{}", status_text(&spec, &st, &server_info(&spec.root)));
            Ok(())
        }
        Some("list") => {
            let (platform, dir) = unit_dir()?;
            print!("{}", list_text(&service::list(platform, &dir), &dir));
            Ok(())
        }
        Some("logs") => {
            let spec = Spec::from_env(&service_root(args, false)?, &exe()?)?;
            let n = flag(args, "-n")
                .or_else(|| flag(args, "--lines"))
                .map(|s| s.parse::<usize>())
                .transpose()
                .context("-n <줄 수>")?
                .unwrap_or(50);
            let log = spec.log_path();
            if !log.exists() {
                bail!("로그가 아직 없다: {}", log.display());
            }
            print!("{}", service::read_tail(&log, n)?);
            if !has_flag(args, "--quiet") {
                eprintln!("({} · 계속 보려면 tail -f)", log.display());
            }
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// `--root` 또는 `JADECODE_WORKSPACE`·현재 폴더에서 위로 찾은 워크스페이스.
/// 설치(`need_ws`)만 워크스페이스를 요구한다. 내리기·상태·로그는 지웠거나 옮긴 워크스페이스의
/// 경로도 받는다(남은 유닛을 치울 수 있게).
fn service_root(args: &[String], need_ws: bool) -> Result<PathBuf> {
    if let Some(r) = flag(args, "--root") {
        let p = PathBuf::from(&r);
        if need_ws && !p.join("jadecode.toml").is_file() {
            bail!(
                "jadecode 워크스페이스가 아니다(jadecode.toml 없음): {}",
                p.display()
            );
        }
        return Ok(service::canonical_root(&p));
    }
    let start = std::env::var_os("JADECODE_WORKSPACE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(std::env::current_dir)?;
    jc_core::workspace::find_root(&start).with_context(|| {
        format!(
            "jadecode 워크스페이스를 찾을 수 없다({}). --root <ws>로 정하라{}",
            start.display(),
            if need_ws {
                ""
            } else {
                " (남은 서비스는 service list, service uninstall --id <id>)"
            }
        )
    })
}

/// 이 환경의 서비스 관리자와 유닛 폴더.
fn unit_dir() -> Result<(service::Platform, PathBuf)> {
    // 유닛 폴더만 쓰므로 루트·실행 파일은 아무 값이나 된다.
    let spec = Spec::from_env(Path::new("/"), Path::new("/"))?;
    Ok((spec.platform, spec.unit_dir))
}

/// `service list`에서 본 이름으로 설정을 만든다. 워크스페이스는 유닛 글에서 읽는다.
fn spec_for_id(id: &str, exe: &Path) -> Result<Spec> {
    let (platform, dir) = unit_dir()?;
    let Some(l) = service::list(platform, &dir)
        .into_iter()
        .find(|l| l.id == id)
    else {
        bail!(
            "그런 서비스가 없다: {id} ({}). service list로 이름을 보라",
            dir.display()
        );
    };
    let root = l.root.unwrap_or_else(|| PathBuf::from("/"));
    let mut spec = Spec::from_env(&root, exe)?;
    spec.id = l.id;
    Ok(spec)
}

/// `service list` 출력.
pub fn list_text(units: &[service::Listed], dir: &Path) -> String {
    if units.is_empty() {
        return format!("설치된 jadecode 서비스가 없다 ({})\n", dir.display());
    }
    let mut o = String::new();
    for l in units {
        let root = match &l.root {
            Some(r) if l.root_exists() => r.display().to_string(),
            Some(r) => format!(
                "{} (워크스페이스 없음: service uninstall --id {})",
                r.display(),
                l.id
            ),
            None => format!("(워크스페이스를 읽지 못함: {})", l.unit.display()),
        };
        o.push_str(&format!("{}\t{root}\n", l.id));
    }
    o
}

/// 워크스페이스에 떠 있는 서버(`server.json` + 실제로 붙는가).
pub struct ServerInfo {
    pub endpoint: Endpoint,
    pub alive: bool,
    pub pid: Option<u64>,
    pub service: Option<String>,
}

pub fn server_info(root: &Path) -> ServerInfo {
    let v: Value = std::fs::read_to_string(root.join(jc_rpc::SERVER_JSON))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let endpoint = Endpoint::from_server_info(&v)
        .unwrap_or_else(|| Endpoint::Unix(jc_core::workspace::default_socket(root)));
    ServerInfo {
        alive: probe_alive(&endpoint),
        endpoint,
        pid: v["pid"].as_u64(),
        service: v["service"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from),
    }
}

/// 서비스가 아닌 서버가 이미 돌면 알린다(서비스는 그 서버가 끝나면 이어받는다).
fn other_server(spec: &Spec) -> Option<String> {
    let s = server_info(&spec.root);
    if !s.alive || s.service.as_deref() == Some(spec.id.as_str()) {
        return None;
    }
    Some(format!(
        "참고: 이 워크스페이스에 다른 서버가 돌고 있다(pid {}). 그 서버가 끝나면 서비스가 이어받는다",
        s.pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into())
    ))
}

/// `service status` 출력.
pub fn status_text(spec: &Spec, st: &service::Status, srv: &ServerInfo) -> String {
    let mut o = String::new();
    o.push_str(&format!(
        "서비스: {} ({})\n",
        spec.id,
        spec.platform.as_str()
    ));
    if !spec.marker().is_file() {
        o.push_str(&format!(
            "워크스페이스: 없음 ({}, 지웠거나 옮겼다. 남은 유닛은 service uninstall로 치운다)\n",
            spec.root.display()
        ));
    }
    o.push_str(&format!(
        "유닛: {} ({})\n",
        spec.unit_path().display(),
        if st.installed { "있음" } else { "없음" }
    ));
    let state = match (st.running, st.starting, st.loaded) {
        (true, _, _) => match st.pid {
            Some(p) => format!("도는 중 (pid {p})"),
            None => "도는 중".to_string(),
        },
        (false, true, _) => "멈춤, 곧 다시 띄움".to_string(),
        (false, false, true) => "올라가 있지만 멈춤".to_string(),
        (false, false, false) => "내려가 있음".to_string(),
    };
    o.push_str(&format!("상태: {state}\n"));
    let server = if !srv.alive {
        "없음".to_string()
    } else {
        let who = match srv.service.as_deref() {
            Some(s) if s == spec.id => "이 서비스",
            Some(_) => "다른 서비스",
            None => "직접 띄운 서버 또는 앱의 로컬 백엔드",
        };
        let pid = srv.pid.map(|p| format!(", pid {p}")).unwrap_or_default();
        format!("{} 응답함 ({who}{pid})", srv.endpoint)
    };
    o.push_str(&format!("서버: {server}\n"));
    o.push_str(&format!("로그: {}\n", spec.log_path().display()));
    o
}

/// 두 번째 서버가 물러날 때의 설명. 먼저 돌던 서버의 pid·주소를 `server.json`에서 읽는다.
pub fn already_running(root: &Path) -> String {
    let s = server_info(root);
    let who = match (&s.service, s.pid) {
        (Some(name), Some(p)) => format!("서비스 {name}, pid {p}"),
        (None, Some(p)) => format!("pid {p}"),
        _ => "다른 프로세스".to_string(),
    };
    format!(
        "이 워크스페이스에는 이미 서버가 돈다({who}, {}). 쓰기 프로세스는 하나라 두 번째 서버는 띄우지 않는다: {}",
        s.endpoint,
        root.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_server::service::{Platform, Status};

    fn spec() -> Spec {
        Spec::new(
            Platform::Systemd,
            Path::new("/no/such/acme"),
            Path::new("/bin/jadecode"),
            Path::new("/u"),
            1,
            None,
            None,
        )
    }

    #[test]
    fn status_text_names_who_answers() {
        let s = spec();
        let down = ServerInfo {
            endpoint: Endpoint::Unix("/s.sock".into()),
            alive: false,
            pid: None,
            service: None,
        };
        let t = status_text(&s, &Status::default(), &down);
        assert!(t.contains("유닛: /u/"), "{t}");
        assert!(t.contains("(없음)\n상태: 내려가 있음\n서버: 없음\n"), "{t}");

        let up = ServerInfo {
            alive: true,
            pid: Some(42),
            service: Some(s.id.clone()),
            ..down
        };
        let st = Status {
            installed: true,
            loaded: true,
            running: true,
            starting: false,
            pid: Some(42),
        };
        let t = status_text(&s, &st, &up);
        assert!(t.contains("상태: 도는 중 (pid 42)"), "{t}");
        assert!(
            t.contains("서버: /s.sock 응답함 (이 서비스, pid 42)"),
            "{t}"
        );
        let manual = ServerInfo {
            service: None,
            ..up
        };
        let t = status_text(&s, &st, &manual);
        assert!(t.contains("직접 띄운 서버"), "{t}");
    }
}
