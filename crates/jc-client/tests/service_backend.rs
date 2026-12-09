//! 앱과 상주 서비스: 서비스가 떠 있으면 붙고 멈추지 않는다. 설정 화면의 설치는 로컬 백엔드를
//! 닫아 서비스에 넘기고, 제거하면 로컬 백엔드가 다시 뜬다.
//!
//! 서비스 관리자는 가짜다: `systemctl --user enable --now`를 받으면 이 프로세스 안에서
//! `server.json`에 서비스 이름을 남기는 서버를 띄우고, `disable --now`면 멈춘다.
//! 환경 변수(HOME 등)를 바꾸므로 이 파일의 시험은 하나뿐이다(시험 파일마다 프로세스가 따로다).

use jc_client::local::{
    ensure_backend_with, install_service, service_view, uninstall_service, TAKEOVER_MISSES,
};
use jc_client::{ensure_backend, BackendKind};
use jc_server::service::{DryRun, RunOut, Status};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 이 프로세스 안에서 도는 "서비스" 서버.
struct FakeService {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<anyhow::Result<()>>,
}

fn start_service(ws: &Path, name: &str) -> FakeService {
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let root = ws.to_path_buf();
    let socket = jc_core::workspace::default_socket(ws);
    let cfg = jc_server::ServerConfig {
        service: Some(name.to_string()),
        ..Default::default()
    };
    let thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(jc_server::serve_until(
            root,
            jc_server::server::Bind::Unix(socket),
            cfg,
            |_| {},
            async move {
                let _ = rx.await;
            },
        ))
    });
    FakeService { stop, thread }
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !ok() {
        assert!(t0.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn service_in_json(ws: &Path) -> Option<String> {
    jc_client::local::read_server_json(ws)?["service"]
        .as_str()
        .map(String::from)
}

#[test]
fn embedded_hands_over_to_service_and_back() {
    let tmp = jc_core::testkit::TempRoot::new("jch");
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    jc_core::Workspace::init(&ws, "ws").unwrap();
    let ws = std::fs::canonicalize(&ws).unwrap();
    let home = tmp.path().join("home");
    std::env::set_var("HOME", &home);
    std::env::remove_var("XDG_CONFIG_HOME");
    std::env::set_var(jc_server::service::PLATFORM_ENV, "systemd");
    // 유닛이 돌릴 실행 파일(있는 절대 경로면 된다. 가짜 관리자는 돌리지 않는다).
    std::env::set_var(jc_client::local::JADECODE_BIN_ENV, "/bin/sh");
    std::env::remove_var("JADECODE_NO_EMBED");
    std::env::remove_var(jc_rpc::SOCKET_ENV);
    // 가짜 관리자를 넣지 않은 곳(`revive`)이 실제 systemctl을 부르지 않게 한다.
    std::env::set_var(jc_server::service::DRYRUN_ENV, "1");

    // 1) 서버가 없으면 로컬 백엔드.
    let b = ensure_backend(Some(&ws)).expect("로컬 백엔드");
    assert_eq!(b.kind, BackendKind::Embedded);
    let id = jc_server::service::service_id(&ws);

    // 2) 설정 화면의 설치: 로컬 백엔드를 닫고, 가짜 관리자가 서비스를 띄운다.
    let svc: Arc<Mutex<Option<FakeService>>> = Arc::default();
    let manager = {
        let (svc, ws, id) = (svc.clone(), ws.clone(), id.clone());
        move |a: &[String]| -> RunOut {
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["systemctl", "--user", "enable", "--now", _] => {
                    *svc.lock().unwrap() = Some(start_service(&ws, &id));
                }
                ["systemctl", "--user", "disable", "--now", _] => {
                    if let Some(s) = svc.lock().unwrap().take() {
                        let _ = s.stop.send(());
                        s.thread.join().unwrap().unwrap();
                    }
                }
                ["systemctl", "--user", "show", ..] => {
                    let on = svc.lock().unwrap().is_some();
                    return RunOut::success(if on {
                        "UnitFileState=enabled\nActiveState=active\nMainPID=1\n"
                    } else {
                        "UnitFileState=\nActiveState=inactive\nMainPID=0\n"
                    });
                }
                _ => {}
            }
            RunOut::default()
        }
    };
    let mut runner = DryRun::answering(manager);
    let got = install_service(&b, &mut runner).expect("설치");
    assert!(got.unit.starts_with(home.join(".config/systemd/user")));
    let unit = std::fs::read_to_string(&got.unit).unwrap();
    assert!(
        unit.contains(&format!("\"--root\" \"{}\"", ws.display())),
        "{unit}"
    );
    assert!(!b.alive.load(Ordering::SeqCst), "로컬 백엔드는 닫혔다");
    assert!(!b.embed.load(Ordering::SeqCst));
    // 같은 소켓으로 서비스에 다시 붙는다. 서비스는 되살리지 않는다.
    wait("서비스가 server.json을 쓰지 않았다", || {
        service_in_json(&ws).as_deref() == Some(id.as_str())
    });
    assert_eq!(b.current(), BackendKind::Service);
    assert!(!b.revive(0).unwrap());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let board = rt.block_on(b.conn.open()).expect("서비스에 붙는다");
    drop(board);
    let view = service_view(&b, &mut runner).unwrap();
    assert_eq!(view.current, BackendKind::Service);
    assert_eq!(view.id, id);
    assert_eq!(view.platform, "systemd");
    assert_eq!(
        view.status,
        Status {
            installed: true,
            loaded: true,
            running: true,
            starting: false,
            pid: Some(1)
        }
    );

    // 3) 앱을 다시 열면 서비스에 붙고, 닫을 때 인스턴스를 멈추지 않는다.
    let again = ensure_backend(Some(&ws)).unwrap();
    assert_eq!(again.kind, BackendKind::Service);
    assert_eq!(again.label(), "백그라운드 서비스에 연결");
    assert_eq!(again.stop_instances(Duration::from_secs(5)).unwrap(), 0);
    assert!(!again.revive(0).unwrap());

    // 4) 제거: 서비스가 멈추고, 끊긴 앱은 로컬 백엔드를 다시 띄운다.
    assert!(uninstall_service(&b, &mut runner).unwrap());
    assert!(!got.unit.exists());
    assert!(b.embed.load(Ordering::SeqCst));
    assert!(b.revive(0).unwrap(), "로컬 백엔드를 다시 띄운다");
    assert_eq!(b.current(), BackendKind::Embedded);
    let board = rt.block_on(b.conn.open()).expect("로컬 백엔드에 붙는다");
    drop(board);

    // 5) 서비스를 앱 밖(CLI)에서 지우면, 서비스에 붙어 있던 앱은 몇 번 다시 붙어 본 뒤
    //    로컬 백엔드로 이어 간다. 다른 창은 살아 있는 그 백엔드를 보고 또 띄우지 않는다.
    install_service(&b, &mut runner).expect("다시 설치");
    wait("서비스가 다시 뜨지 않았다", || {
        service_in_json(&ws).as_deref() == Some(id.as_str())
    });
    let c = ensure_backend_with(Some(&ws), &mut runner).unwrap();
    assert_eq!(c.kind, BackendKind::Service);
    let spec = jc_server::service::Spec::from_env(&ws, Path::new("/bin/sh")).unwrap();
    assert!(jc_server::service::uninstall(&spec, &mut runner).unwrap());
    assert!(
        !c.revive(TAKEOVER_MISSES - 1).unwrap(),
        "잠깐 끊긴 것일 수 있다"
    );
    assert!(
        c.revive(TAKEOVER_MISSES).unwrap(),
        "서버가 사라졌으면 이어 간다"
    );
    assert_eq!(c.current(), BackendKind::Embedded);
    assert!(!b.revive(TAKEOVER_MISSES).unwrap());
    jc_client::local::stop_embedded(Duration::from_secs(10));
    wait("로컬 백엔드가 끝나지 않았다", || {
        !c.alive.load(Ordering::SeqCst)
    });

    // 6) 서비스가 재시작 간격에 있으면 앱은 로컬 백엔드로 쓰기 잠금을 잡지 않고 서비스를 기다린다.
    jc_server::service::install(&spec, &mut DryRun::new(false)).unwrap();
    let late: Arc<Mutex<Option<FakeService>>> = Arc::default();
    let starter = {
        let (late, ws, id) = (late.clone(), ws.clone(), id.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            *late.lock().unwrap() = Some(start_service(&ws, &id));
        })
    };
    let mut gap = DryRun::answering(|_| {
        RunOut::success("UnitFileState=enabled\nActiveState=activating\nMainPID=0\n")
    });
    let t0 = Instant::now();
    let d = ensure_backend_with(Some(&ws), &mut gap).unwrap();
    assert_eq!(d.kind, BackendKind::Service);
    assert!(
        !d.alive.load(Ordering::SeqCst),
        "로컬 백엔드를 띄우지 않았다"
    );
    assert!(t0.elapsed() < Duration::from_secs(15));
    assert!(gap
        .calls
        .iter()
        .all(|c| c.starts_with("systemctl --user show")));
    starter.join().unwrap();
    let s = late.lock().unwrap().take().unwrap();
    let _ = s.stop.send(());
    s.thread.join().unwrap().unwrap();
    jc_server::service::uninstall(&spec, &mut DryRun::new(false)).unwrap();
    let _: PathBuf = ws;
}
