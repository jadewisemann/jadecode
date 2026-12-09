//! `tools/demo-seed.py`를 실제 서버에 대고 돈다(화면 확인용 데모 데이터).
//!
//! 바이너리가 먼저 있어야 한다: `cargo build --workspace --bins`. `python3`이 없으면 건너뛴다.

use jc_core::proto::{kind, Method};
use jc_e2e::World;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn seed_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/demo-seed.py")
}

fn have_python() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 이 시험 파일만 쓰는 폴더. 데모 레포(`<ws>/../demo-app`)가 다른 실행과 겹치지 않게
/// 워크스페이스를 그 아래에 만든다. 환경 변수는 World를 만들기 전에 한 번만 바꾼다.
fn base() -> &'static Path {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| {
        let b = std::env::temp_dir().join(format!(
            "jc-demo-seed-{}-{}",
            std::process::id(),
            jc_core::time::now_ms()
        ));
        std::fs::create_dir_all(&b).unwrap();
        std::env::set_var("JC_E2E_DIR", &b);
        b
    })
}

/// `root` 아래 `depth` 단계까지에서 이름이 `prefix`로 시작하는 폴더를 찾는다.
fn find_dir(root: &Path, prefix: &str, depth: usize) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in &dirs {
        let name = d.file_name().map(|n| n.to_string_lossy().to_string());
        if name.is_some_and(|n| n.starts_with(prefix)) {
            return Some(d.clone());
        }
    }
    if depth == 0 {
        return None;
    }
    dirs.iter().find_map(|d| find_dir(d, prefix, depth - 1))
}

/// 비었으면 공용 폴더를 지운다(마지막에 끝난 시험이 지운다).
fn cleanup() {
    let _ = std::fs::remove_dir(base());
}

fn world(name: &str) -> World {
    base();
    let mut w = World::new(name, &json!({})).unwrap();
    w.start_server().unwrap();
    w
}

/// 모듈로 읽어 `rpc()` 하나만 부른다. (종료 코드, stderr).
fn call_rpc(w: &World, method: &str, params: &str) -> (bool, String) {
    let code = "import importlib.util, json, sys\n\
                s = importlib.util.spec_from_file_location('seed', sys.argv[1])\n\
                m = importlib.util.module_from_spec(s)\n\
                s.loader.exec_module(m)\n\
                m.ws, m.jc = sys.argv[2], sys.argv[3]\n\
                sys.exit(0 if m.rpc(sys.argv[4], json.loads(sys.argv[5])) else 1)\n";
    let out = Command::new("python3")
        // 모듈로 읽으면 tools/__pycache__를 만든다. 저장소를 더럽히지 않게 막는다.
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg("-c")
        .arg(code)
        .arg(seed_script())
        .arg(&w.root)
        .arg(&w.bins.jadecode)
        .arg(method)
        .arg(params)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// 실패한 호출은 서버가 보낸 오류 프레임(stdout)을 찍는다. 예전에는 빈 stderr만 찍었다.
#[test]
fn rpc_failure_prints_the_error_frame() {
    if !have_python() {
        eprintln!("python3 없음: 건너뛴다");
        return;
    }
    let w = world("demo_seed_err");
    let (ok, err) = call_rpc(&w, Method::CardGet.name(), r#"{"card":"no-such-card"}"#);
    assert!(!ok, "실패해야 한다: {err}");
    assert!(err.contains("rpc fail"), "{err}");
    assert!(err.contains("-32602"), "오류 코드가 보여야 한다: {err}");
    assert!(err.contains("no-such-card"), "오류 글이 보여야 한다: {err}");
    drop(w);
    cleanup();
}

/// 데모 본문은 실제 생산자 모양이다. 예전에는 `instance.started`·`turn_end`에 `instance`가 없어
/// 화면이 줄을 버렸고, `msg.ask`·`error`·`report_done`은 `text` 칸으로 써서 모양이 어긋났다.
#[test]
fn seed_writes_producer_shaped_bodies() {
    if !have_python() {
        eprintln!("python3 없음: 건너뛴다");
        return;
    }
    let w = world("demo_seed_shapes");
    let out = Command::new("python3")
        .arg(seed_script())
        .arg(&w.root)
        .arg(&w.bins.jadecode)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "demo-seed 실패: {err}");
    assert!(!err.contains("rpc fail"), "{err}");
    let stats = w.rpc(Method::ServerStats.name(), json!({})).unwrap();
    assert!(stats["appended"].as_u64().unwrap_or(0) > 30, "{stats}");
    assert_eq!(stats["malformed_bodies"], 0, "{stats}");
    // 화면이 인스턴스를 알아보는 칸.
    let tail = w
        .rpc(Method::EventsTail.name(), json!({"limit": 1000}))
        .unwrap();
    let evs: Vec<_> = tail["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e["kind"] == kind::INSTANCE_STARTED || e["kind"] == kind::INSTANCE_TURN_END)
        .collect();
    // 인스턴스 9개(오케스트레이터, Safari 워커·리뷰어, 다른 카드 넷, 승인 대기 카드 워커·리뷰어)의
    // instance.started와 turn_end 둘.
    assert_eq!(evs.len(), 11, "{evs:?}");
    for e in &evs {
        assert!(e["body"]["instance"].is_string(), "{e}");
    }
    // 승인 대기 카드: 서버가 조건을 확인하고 거절했다. 명령·완료 보고는 채웠고 리뷰·사람 승인이 남았다.
    let checked: Vec<_> = tail["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e["kind"] == kind::CARD_EXIT_CHECKED)
        .collect();
    assert_eq!(checked.len(), 1, "{checked:?}");
    assert_eq!(checked[0]["body"]["ok"], false);
    let card = jc_core::topic::card_rel_from_topic(checked[0]["topic"].as_str().unwrap()).unwrap();
    let st = w
        .rpc(Method::CardExitStatus.name(), json!({"card": card}))
        .unwrap();
    assert_eq!(st["stage"], "verify", "{st}");
    let ok: Vec<_> = st["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["kind"].as_str().unwrap().to_string(), c["ok"].clone()))
        .collect();
    assert_eq!(
        ok,
        vec![
            ("command".to_string(), json!(true)),
            ("report".to_string(), json!(true)),
            ("review".to_string(), json!(false)),
            ("human".to_string(), json!(false)),
        ],
        "{st}"
    );
    // Safari 카드 워크트리: 변경사항 탭이 그릴 여러 모양의 파일이 다 있다.
    let safari = find_dir(&w.root, "safari-", 4).expect("Safari 카드 폴더");
    let text = jc_client::view_model::collect_diff(&safari, 4000);
    let d = jc_client::diff::parse(&text);
    let mut got: Vec<_> = d
        .files
        .iter()
        .map(|f| (f.path().to_string(), f.status, f.binary))
        .collect();
    got.sort();
    use jc_client::diff::FileStatus::*;
    let mut want = vec![
        ("README.md".to_string(), Modified, false),
        ("package-lock.json".to_string(), Modified, false),
        ("package.json".to_string(), Modified, false),
        ("public/safari-pinned-tab.png".to_string(), Added, true),
        ("src/form/validity.ts".to_string(), Renamed, false),
        ("src/legacy-submit.js".to_string(), Deleted, false),
        ("src/login.test.ts".to_string(), Added, false),
        ("src/login.ts".to_string(), Modified, false),
    ];
    want.sort();
    assert_eq!(got, want, "{text}");
    let renamed = d.files.iter().find(|f| f.status == Renamed).unwrap();
    assert_eq!(renamed.old_path.as_deref(), Some("src/util.ts"));
    let login = d.files.iter().find(|f| f.path() == "src/login.ts").unwrap();
    assert!(login.adds >= 8 && login.dels >= 2, "{login:?}");
    // 잠금 파일은 기본으로 접힌다.
    let fold = jc_client::diff::folded_by_default(&d.files);
    let lock = d
        .files
        .iter()
        .position(|f| f.path() == "package-lock.json")
        .unwrap();
    assert!(fold[lock]);
    // 열린 PR 카드: 서버가 가짜 gh로 연 #42와, 체크 셋이 통과한 상태.
    let pr: Vec<_> = tail["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e["kind"] == kind::CARD_PR_OPENED || e["kind"] == kind::CARD_PR_STATUS)
        .collect();
    let kinds: Vec<_> = pr.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        vec![
            kind::CARD_PR_OPENED,
            kind::CARD_PR_STATUS,
            kind::CARD_PR_STATUS
        ],
        "{pr:?}"
    );
    assert_eq!(pr[0]["body"]["number"], 42, "{pr:?}");
    assert_eq!(
        pr[0]["body"]["draft"], false,
        "사람이 연 PR은 초안이 아니다"
    );
    assert_eq!(
        pr[2]["body"]["checks"],
        json!({"passing": 3, "failing": 0, "pending": 0})
    );
    // 브랜치가 로컬 bare 원격에 올라갔다.
    let remote = base().join("demo-app.git");
    let log = Command::new("git")
        .arg("-C")
        .arg(&remote)
        .args(["log", "--all", "--format=%s"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&log.stdout).contains("의존성 보안 업데이트"),
        "{log:?}"
    );
    // 같은 카드의 남긴 워크트리: 브랜치는 올라갔으니 이유는 커밋하지 않은 파일이고, 파일도 실제로 있다.
    let kept: Vec<_> = tail["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e["kind"] == kind::CARD_WORKTREE_PRESERVED)
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0]["topic"], pr[0]["topic"], "{kept:?}");
    assert_eq!(kept[0]["body"]["reason"], "dirty", "{kept:?}");
    let wt = w.root.join(kept[0]["body"]["path"].as_str().unwrap());
    let st = Command::new("git")
        .arg("-C")
        .arg(&wt)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&st.stdout).trim(),
        "M package-lock.json",
        "{st:?}"
    );
    drop(w);
    let _ = std::fs::remove_dir_all(base().join("demo-app"));
    let _ = std::fs::remove_dir_all(remote);
    cleanup();
}
