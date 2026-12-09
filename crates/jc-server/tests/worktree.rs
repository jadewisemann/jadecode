//! 카드 워크트리 수명(기준 C10) 통합 시험: 실제 임시 git 레포 위의 셋업 명령·공유 경로·정리.
//! 바깥 네트워크는 쓰지 않는다(원격은 임시 bare 레포다).

mod common;

use common::{Client, Opts, TestServer};
use jc_core::topic::card_topic;
use jc_server::Caller;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// git을 부른다(작성자 정보는 시험용으로 넣는다). 실패하면 멈춘다.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

struct H {
    srv: TestServer,
    ws: Client,
    /// 원본 체크아웃(`repository/app`).
    src: PathBuf,
}

/// 프로젝트 p1(레포 app, 원본은 `repository/app`)과 `policy/stages.toml`.
async fn setup(config: &str) -> H {
    setup_as(config, None).await
}

async fn setup_as(config: &str, peer: Option<Caller>) -> H {
    let opts = Opts::new(&["implement", "verify"])
        .peer_override(peer)
        .watch(false);
    setup_with(config, opts).await
}

async fn setup_with(config: &str, opts: Opts) -> H {
    let mut srv = TestServer::init(opts.repo("app").cards(0).stages(Some(config)));
    let src = srv.root.join("repository/app");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README"), "x\n").unwrap();
    std::fs::write(src.join(".gitignore"), "node_modules/\n.env.local\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "init"]);
    srv.launch().await;
    let ws = srv.client().await;
    H { srv, ws, src }
}

impl H {
    async fn card(&mut self, title: &str) -> String {
        let r = self
            .ws
            .call(
                "card.add",
                json!({"project": "p1", "title": title, "path": ["implement", "verify"]}),
            )
            .await;
        r["result"]["path"]
            .as_str()
            .unwrap_or_else(|| panic!("card.add: {r}"))
            .to_string()
    }

    async fn start(&mut self, card: &str) -> Value {
        self.ws
            .call(
                "instance.start",
                json!({"role": "worker", "project": "p1", "bot": "worker", "card": card}),
            )
            .await
    }

    /// 인스턴스 없이 워크트리만 연다(정리 시험용).
    fn open(&self, card: &str) -> PathBuf {
        let opened = jc_server::worktree::ensure_card(&self.srv.root, card);
        assert_eq!(opened.len(), 1, "{opened:?}");
        opened[0].1.clone().unwrap()
    }

    async fn events(&mut self, card: &str, kind: &str) -> Vec<Value> {
        self.ws.tail(&card_topic(card), kind).await
    }

    async fn wait(&mut self, card: &str, kind: &str) -> Value {
        self.ws.wait_event(&card_topic(card), kind).await
    }

    /// 카드에 살아 있는 인스턴스가 없을 때까지 기다린다.
    async fn wait_no_instance(&mut self, card: &str) {
        let t0 = Instant::now();
        loop {
            let l = self.ws.call("instances.list", json!({})).await;
            let live = l["result"]["instances"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["card"] == json!(card) && i["state"] != "exited");
            if !live {
                return;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "{l}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn cleanup(&mut self, card: &str, force: Option<bool>) -> Value {
        let mut p = json!({"card": card});
        if let Some(f) = force {
            p["force"] = json!(f);
        }
        self.ws.call("card.worktree_cleanup", p).await
    }
}

fn reason(v: &Value) -> &str {
    v["error"]["data"]["reason"].as_str().unwrap_or("")
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_runs_once_in_the_new_worktree_and_logs_output() {
    // 문자열 명령은 셸 없이 나눈다: `&&`는 echo의 인자가 된다.
    let mut h = setup(
        r#"[worktree]
setup = [["sh", "-c", "echo hi > setup.txt; echo to-log"], "echo a && echo b"]
"#,
    )
    .await;
    let card = h.card("setup ok").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let wt = h.srv.root.join(&card).join("app");
    assert_eq!(
        std::fs::read_to_string(wt.join("setup.txt")).unwrap(),
        "hi\n"
    );
    let ev = h.wait(&card, "card.worktree_setup").await;
    let b = &ev["body"];
    assert_eq!(b["repo"], "app");
    assert_eq!(b["ok"], true);
    assert_eq!(b["required"], false);
    let steps = b["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["cmd"], "sh -c 'echo hi > setup.txt; echo to-log'");
    assert_eq!(steps[1]["cmd"], "echo a '&&' echo b");
    for s in steps {
        assert_eq!(s["exit_code"], 0);
        assert!(s["ms"].is_u64());
    }
    let log = b["log"].as_str().unwrap();
    assert!(log.starts_with(".jadecode/logs/worktree/p1/"), "{log}");
    let text = std::fs::read_to_string(h.srv.root.join(log)).unwrap();
    assert!(text.contains("to-log"), "{text}");
    assert!(text.contains("a && echo b"), "{text}");

    // 이미 있는 워크트리(마지막 셋업 성공)는 다시 돌리지 않는다.
    std::fs::remove_file(wt.join("setup.txt")).unwrap();
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    assert!(!wt.join("setup.txt").exists());
    assert_eq!(h.events(&card, "card.worktree_setup").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_runs_without_api_keys_in_the_tool_env() {
    // 서버(같은 프로세스)의 환경에 인증 변수를 넣어 둔다. 셋업 명령에 새면 env.txt에 보인다.
    let planted = [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "AWS_SECRET_ACCESS_KEY",
    ];
    for k in planted {
        assert!(jc_driver::sys::AUTH_ENV.contains(&k), "{k}");
        std::env::set_var(k, "planted-secret");
    }
    std::env::set_var("CLAUDECODE", "1");
    let mut h = setup(
        r#"[worktree]
setup = [["sh", "-c", "env > env.txt"]]
"#,
    )
    .await;
    let card = h.card("env").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let env = std::fs::read_to_string(h.srv.root.join(&card).join("app/env.txt")).unwrap();
    assert!(env.lines().any(|l| l.starts_with("PATH=")), "{env}");
    // 프록시·CA는 도구 환경에도 있다. 그 밖의 인증 변수(API 키 등)는 없다.
    let keys = jc_driver::sys::AUTH_ENV
        .iter()
        .filter(|k| !jc_driver::sys::NETWORK_ENV.contains(k));
    for k in keys {
        assert!(
            !env.lines().any(|l| l.starts_with(&format!("{k}="))),
            "{k} leaked: {env}"
        );
    }
    assert!(!env.contains("CLAUDECODE"), "{env}");
    assert!(!env.contains("planted-secret"), "{env}");
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_step_does_not_wait_for_background_children_and_kills_them() {
    // 배경 프로세스가 출력을 쥐고 있어도 단계는 명령이 끝나면 끝나고, 남은 자손은 죽는다.
    let mut h = setup(
        r#"[worktree]
setup = [["sh", "-c", "sleep 30 & echo $! > bg.pid; echo started"]]
timeout_sec = 20
"#,
    )
    .await;
    let card = h.card("bg").await;
    let t0 = Instant::now();
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    assert!(t0.elapsed() < Duration::from_secs(10), "{:?}", t0.elapsed());
    let ev = h.wait(&card, "card.worktree_setup").await;
    assert_eq!(ev["body"]["ok"], true, "{ev}");
    assert_eq!(ev["body"]["steps"][0]["exit_code"], 0);
    let wt = h.srv.root.join(&card).join("app");
    let pid: i32 = std::fs::read_to_string(wt.join("bg.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    eventually("background child killed", || {
        !jc_driver::sys::pid_alive(pid)
    })
    .await;
    let log = ev["body"]["log"].as_str().unwrap();
    let text = std::fs::read_to_string(h.srv.root.join(log)).unwrap();
    assert!(
        text.contains("started") && text.contains("[exit 0,"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_setup_keeps_the_worktree_and_blocks_only_when_required() {
    let failing = r#"[worktree]
setup = [["sh", "-c", "echo broken; exit 3"], ["sh", "-c", "touch never.txt"]]
"#;
    let mut h = setup(failing).await;

    // 필수가 아니면 워커는 뜬다. 실패한 단계 뒤는 돌리지 않는다.
    let card = h.card("soft fail").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_setup").await;
    assert_eq!(ev["body"]["ok"], false);
    let steps = ev["body"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0]["exit_code"], 3);
    assert_eq!(steps[0]["detail"], "exit 3");
    assert!(steps[0].get("error_kind").is_none(), "{steps:?}");
    let wt = h.srv.root.join(&card).join("app");
    assert!(wt.join("README").exists());
    assert!(!wt.join("never.txt").exists());

    // 필수면 거절하고 워크트리는 남긴다.
    std::fs::write(
        h.srv.root.join("policy/stages.toml"),
        format!("{failing}setup_required = true\n"),
    )
    .unwrap();
    let card2 = h.card("hard fail").await;
    let r = h.start(&card2).await;
    assert_eq!(reason(&r), "setup_failed", "{r}");
    assert_eq!(r["error"]["data"]["repo"], "app", "{r}");
    assert!(
        r["error"]["data"]["log"]
            .as_str()
            .unwrap()
            .ends_with("app.log"),
        "{r}"
    );
    let msg = r["error"]["message"].as_str().unwrap();
    assert!(msg.contains("exit 3") && msg.contains(".log"), "{msg}");
    let wt2 = h.srv.root.join(&card2).join("app");
    assert!(wt2.join("README").exists());
    let ev = h.wait(&card2, "card.worktree_setup").await;
    assert_eq!(ev["body"]["required"], true);
    assert_eq!(ev["body"]["ok"], false);
    let list = h.ws.call("instances.list", json!({})).await;
    let on_card2 = list["result"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["card"] == json!(card2))
        .count();
    assert_eq!(on_card2, 0, "{list}");

    // 고치면 다음 시작이 셋업을 다시 돌리고 통과한다.
    std::fs::write(
        h.srv.root.join("policy/stages.toml"),
        "[worktree]\nsetup = [[\"sh\", \"-c\", \"touch fixed.txt\"]]\nsetup_required = true\n",
    )
    .unwrap();
    let r = h.start(&card2).await;
    assert!(r["result"].is_object(), "{r}");
    assert!(wt2.join("fixed.txt").exists());
    let all = h.events(&card2, "card.worktree_setup").await;
    assert_eq!(all.len(), 2);
    assert_eq!(all[1]["body"]["ok"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_config_refuses_the_start() {
    let mut h = setup("[worktree]\ncleanup = \"sometimes\"\n").await;
    let card = h.card("bad config").await;
    let r = h.start(&card).await;
    assert_eq!(reason(&r), "exit_config", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_paths_are_linked_and_escapes_are_refused() {
    let mut h = setup(
        r#"[worktree]
shared = ["node_modules", ".env.local", "README", "../outside", "/etc", "missing", "esc/x", ".git"]
"#,
    )
    .await;
    // 원본: 추적하지 않는 node_modules·.env.local, 밖을 가리키는 커밋된 링크 esc.
    std::fs::create_dir_all(h.src.join("node_modules/pkg")).unwrap();
    std::fs::write(h.src.join("node_modules/pkg/index.js"), "1").unwrap();
    std::fs::write(h.src.join(".env.local"), "K=v\n").unwrap();
    let outside = h.srv.dir.join("outside");
    std::fs::create_dir_all(outside.join("x")).unwrap();
    std::os::unix::fs::symlink(&outside, h.src.join("esc")).unwrap();
    git(&h.src, &["add", "esc"]);
    git(&h.src, &["commit", "-qm", "esc link"]);

    let card = h.card("shared").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_setup").await;
    let b = &ev["body"];
    assert_eq!(b["ok"], true, "{b}");
    assert!(b["steps"].as_array().unwrap().is_empty());
    let by: std::collections::HashMap<&str, &Value> = b["shared"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["path"].as_str().unwrap(), s))
        .collect();
    assert_eq!(by["node_modules"]["ok"], true, "{b}");
    assert_eq!(by["node_modules"]["detail"], "linked");
    assert_eq!(by[".env.local"]["ok"], true);
    assert!(by["node_modules"].get("code").is_none(), "{b}");
    for (p, why, code) in [
        ("README", "tracked", "tracked"),
        ("../outside", "..", "refused_path"),
        ("/etc", "absolute", "refused_path"),
        ("missing", "not in the main checkout", "not_in_main"),
        ("esc/x", "outside the repository", "outside_repo"),
        (".git", ".git", "refused_path"),
    ] {
        assert_eq!(by[p]["ok"], false, "{p}: {b}");
        let d = by[p]["detail"].as_str().unwrap();
        assert!(d.contains(why), "{p}: {d}");
        // 클라이언트가 한국어 글을 고르는 이름.
        assert_eq!(by[p]["code"], code, "{p}: {b}");
    }
    let wt = h.srv.root.join(&card).join("app");
    assert!(is_link(&wt.join("node_modules")));
    assert_eq!(
        std::fs::read_to_string(wt.join("node_modules/pkg/index.js")).unwrap(),
        "1"
    );
    assert!(is_link(&wt.join(".env.local")));
    assert!(!is_link(&wt.join("README")));
    assert!(!h.srv.dir.join("etc").exists());
    // 링크는 추적하지 않는 파일로 보이지 않는다(공통 info/exclude).
    let st = git(&wt, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(st.trim().is_empty(), "{st}");

    // 여러 번 걸어도 같다.
    let again = jc_server::worktree_life::link_shared(
        &h.src,
        &wt,
        &["node_modules".to_string(), ".env.local".to_string()],
    );
    assert!(
        again.iter().all(|l| l.ok && l.detail == "already linked"),
        "{again:?}"
    );
    let exclude = std::fs::read_to_string(h.src.join(".git/info/exclude")).unwrap();
    assert_eq!(
        exclude.lines().filter(|l| *l == "/node_modules").count(),
        1,
        "{exclude}"
    );
    // 워크트리에 이미 다른 것이 있으면 덮지 않는다.
    std::fs::remove_file(wt.join(".env.local")).unwrap();
    std::fs::write(wt.join(".env.local"), "mine").unwrap();
    let clash = jc_server::worktree_life::link_shared(&h.src, &wt, &[".env.local".to_string()]);
    assert!(
        !clash[0].ok && clash[0].detail.contains("already exists"),
        "{clash:?}"
    );
    assert_eq!(clash[0].code.as_deref(), Some("exists"));
    assert_eq!(
        std::fs::read_to_string(wt.join(".env.local")).unwrap(),
        "mine"
    );
}

/// `cond`가 참이 될 때까지 기다린다.
async fn eventually(what: &str, cond: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !cond() {
        assert!(t0.elapsed() < Duration::from_secs(10), "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn done_removes_a_clean_merged_worktree_and_prunes_it() {
    let mut h = setup(
        r#"[worktree]
shared = ["node_modules"]
cleanup = "on_done"
"#,
    )
    .await;
    std::fs::create_dir_all(h.src.join("node_modules")).unwrap();
    let card = h.card("clean").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let wt = h.srv.root.join(&card).join("app");
    assert!(is_link(&wt.join("node_modules")));
    // 워커가 브랜치에 커밋하고, 그 브랜치가 main에 병합됐다.
    std::fs::write(wt.join("feature.txt"), "f\n").unwrap();
    git(&wt, &["add", "feature.txt"]);
    git(&wt, &["commit", "-qm", "feature"]);
    let branch = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
    git(&h.src, &["merge", "-q", "--ff-only", branch.trim()]);
    // 워커는 끝났다(더미 claude). 살아 있으면 정리는 남긴다.
    h.wait_no_instance(&card).await;

    let r =
        h.ws.call("card.set_status", json!({"card": card, "status": "done"}))
            .await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_removed").await;
    assert_eq!(ev["body"]["repo"], "app");
    assert_eq!(ev["body"]["forced"], false);
    assert_eq!(ev["body"]["trigger"], "done");
    eventually("worktree removed", || !wt.exists()).await;
    let list = git(&h.src, &["worktree", "list", "--porcelain"]);
    assert!(!list.contains(&wt.display().to_string()), "{list}");
    // 브랜치는 남는다. 공유 원본은 그대로다.
    git(&h.src, &["rev-parse", "--verify", branch.trim()]);
    assert!(h.src.join("node_modules").is_dir());
    assert!(h.events(&card, "card.worktree_preserved").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn done_preserves_dirty_and_unpushed_worktrees() {
    let mut h = setup("[worktree]\ncleanup = \"on_done\"\n").await;
    // 더러운 것: 추적하지 않는 파일.
    let dirty = h.card("dirty").await;
    let wt_d = h.open(&dirty);
    std::fs::write(wt_d.join("wip.txt"), "wip").unwrap();
    // 푸시 안 한 것: 커밋은 있지만 다른 브랜치·원격에 없다.
    let ahead = h.card("ahead").await;
    let wt_a = h.open(&ahead);
    std::fs::write(wt_a.join("a.txt"), "a").unwrap();
    git(&wt_a, &["add", "a.txt"]);
    git(&wt_a, &["commit", "-qm", "a"]);

    for c in [&dirty, &ahead] {
        let r =
            h.ws.call("card.set_status", json!({"card": c, "status": "done"}))
                .await;
        assert!(r["result"].is_object(), "{r}");
    }
    let d = h.wait(&dirty, "card.worktree_preserved").await;
    assert_eq!(d["body"]["reason"], "dirty");
    assert_eq!(d["body"]["trigger"], "done");
    assert!(
        d["body"]["detail"].as_str().unwrap().contains("wip.txt"),
        "{d}"
    );
    // 클라이언트가 글을 만드는 칸.
    assert_eq!(d["body"]["files"], json!(["wip.txt"]), "{d}");
    assert_eq!(d["body"]["count"], 1, "{d}");
    let a = h.wait(&ahead, "card.worktree_preserved").await;
    assert_eq!(a["body"]["reason"], "unpushed");
    assert!(
        a["body"]["detail"].as_str().unwrap().contains("1 commit"),
        "{a}"
    );
    assert_eq!(a["body"]["commits"], 1, "{a}");
    assert!(
        a["body"]["branch"].as_str().is_some_and(|b| !b.is_empty()),
        "{a}"
    );
    assert!(a["body"].get("files").is_none(), "{a}");
    assert!(wt_d.join("wip.txt").exists());
    assert!(wt_a.join("a.txt").exists());
    assert!(h.events(&dirty, "card.worktree_removed").await.is_empty());

    // 원격에 푸시하면 지울 수 있다(원격은 임시 bare 레포).
    let remote = h.srv.dir.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(
        &h.src,
        &["remote", "add", "origin", &remote.display().to_string()],
    );
    git(&wt_a, &["push", "-q", "origin", "HEAD"]);
    let r = h.cleanup(&ahead, None).await;
    let rows = r["result"]["results"].as_array().unwrap();
    assert_eq!(rows[0]["removed"], true, "{r}");
    assert!(!wt_a.exists());
    let removed = h.wait(&ahead, "card.worktree_removed").await;
    assert_eq!(removed["body"]["trigger"], "manual");
}

#[tokio::test(flavor = "multi_thread")]
async fn never_cleanup_leaves_done_worktrees_alone() {
    let mut h = setup("[worktree]\ncleanup = \"never\"\n").await;
    let card = h.card("keep").await;
    let wt = h.open(&card);
    let r =
        h.ws.call("card.set_status", json!({"card": card, "status": "done"}))
            .await;
    assert!(r["result"].is_object(), "{r}");
    // 정리 감시가 돌 시간을 준 뒤에도 그대로다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(wt.join("README").exists());
    assert!(h.events(&card, "card.worktree_removed").await.is_empty());
    assert!(h.events(&card, "card.worktree_preserved").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_cleanup_needs_human_force_for_uncommitted_work() {
    let mut h = setup("").await;
    let card = h.card("force").await;
    let wt = h.open(&card);
    std::fs::write(wt.join("README"), "changed\n").unwrap();
    let r = h.cleanup(&card, None).await;
    let row = &r["result"]["results"][0];
    assert_eq!(row["removed"], false, "{r}");
    assert_eq!(row["reason"], "dirty");
    let ev = h.wait(&card, "card.worktree_preserved").await;
    assert_eq!(ev["body"]["trigger"], "manual");
    assert!(wt.exists());
    let r = h.cleanup(&card, Some(true)).await;
    assert_eq!(r["result"]["results"][0]["removed"], true, "{r}");
    assert!(!wt.exists());
    let ev = h.wait(&card, "card.worktree_removed").await;
    assert_eq!(ev["body"]["forced"], true);
    let list = git(&h.src, &["worktree", "list", "--porcelain"]);
    assert!(!list.contains(&wt.display().to_string()), "{list}");
    // 워크트리가 없으면 할 일이 없다.
    let r = h.cleanup(&card, None).await;
    let row = &r["result"]["results"][0];
    assert_eq!(row["removed"], false);
    assert!(row.get("reason").is_none(), "{r}");
    assert_eq!(row["detail"], "no worktree");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_cannot_force_cleanup() {
    let mut h = setup_as("", Some(Caller::Agent)).await;
    let card = h.card("agent").await;
    let wt = h.open(&card);
    std::fs::write(wt.join("wip.txt"), "wip").unwrap();
    let r = h.cleanup(&card, Some(true)).await;
    assert_eq!(reason(&r), "human_only", "{r}");
    assert!(wt.join("wip.txt").exists());
    let refused = h.ws.wait_event("global", "security.refused").await;
    assert_eq!(refused["body"]["method"], "card.worktree_cleanup");
    // 강제가 아니면 부를 수 있고, 일이 남아 있으면 지우지 않는다.
    let r = h.cleanup(&card, Some(false)).await;
    assert_eq!(r["result"]["results"][0]["reason"], "dirty", "{r}");
    assert!(wt.exists());
}

/// 계속 떠 있는 가짜 claude: MCP가 붙은 init을 내고 줄마다 result를 낸다.
fn live_claude(dir: &Path) -> String {
    let script = dir.join("live-claude.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
echo '{"type":"system","subtype":"init","session_id":"s","model":"fake","mcp_servers":[{"name":"jadecode","status":"connected"}],"tools":[]}'
while IFS= read -r line; do
  echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1,"session_id":"s","usage":{"input_tokens":1,"output_tokens":1}}'
done
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn running_worker_keeps_its_worktree_even_with_force() {
    let mut h = setup_with(
        "[worktree]\ncleanup = \"on_done\"\n",
        Opts::new(&["implement", "verify"])
            .watch(false)
            .claude_bin(live_claude),
    )
    .await;
    let card = h.card("busy").await;
    let r = h.start(&card).await;
    let id = r["result"]["instance"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    let wt = h.srv.root.join(&card).join("app");
    let r = h.cleanup(&card, Some(true)).await;
    let row = &r["result"]["results"][0];
    assert_eq!(row["removed"], false, "{r}");
    assert_eq!(row["reason"], "running");
    assert!(wt.exists());
    let r = h.ws.call("instance.stop", json!({"instance": id})).await;
    assert!(r["result"].is_object(), "{r}");
    h.wait_no_instance(&card).await;
    let r = h.cleanup(&card, None).await;
    assert_eq!(r["result"]["results"][0]["removed"], true, "{r}");
    assert!(!wt.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn done_card_with_a_live_worker_is_cleaned_when_the_worker_stops() {
    let mut h = setup_with(
        "[worktree]\ncleanup = \"on_done\"\n",
        Opts::new(&["implement", "verify"])
            .watch(false)
            .claude_bin(live_claude),
    )
    .await;
    let card = h.card("idle worker").await;
    let r = h.start(&card).await;
    let id = r["result"]["instance"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_string();
    let wt = h.srv.root.join(&card).join("app");
    // 워커가 한가하게 떠 있는 채로 카드가 끝난다: 지우지 않고 running으로 남긴다.
    let r =
        h.ws.call("card.set_status", json!({"card": card, "status": "done"}))
            .await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_preserved").await;
    assert_eq!(ev["body"]["reason"], "running", "{ev}");
    assert_eq!(ev["body"]["trigger"], "done");
    assert!(wt.exists());
    // 워커를 멈추면 다시 정리해 지운다.
    let r = h.ws.call("instance.stop", json!({"instance": id})).await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_removed").await;
    assert_eq!(ev["body"]["trigger"], "done");
    assert_eq!(ev["body"]["forced"], false);
    eventually("worktree removed", || !wt.exists()).await;
    assert_eq!(h.events(&card, "card.worktree_preserved").await.len(), 1);
}

/// `task.md`의 `status:` 줄을 바꾼다(서버가 꺼진 동안 사람이 고친 것).
fn set_status_in_file(md: &Path, status: &str) {
    let text = std::fs::read_to_string(md).unwrap();
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("status:") {
                let indent = &l[..l.len() - l.trim_start().len()];
                format!("{indent}status: {status}")
            } else {
                l.to_string()
            }
        })
        .collect();
    std::fs::write(md, out.join("\n") + "\n").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_edits_clean_new_done_cards_but_not_old_ones() {
    let mut h = setup("[worktree]\ncleanup = \"on_done\"\n").await;
    // 이미 done인 카드(일이 남아 한 번 남겼다).
    let old = h.card("old done").await;
    let wt_old = h.open(&old);
    std::fs::write(wt_old.join("wip.txt"), "wip").unwrap();
    let r =
        h.ws.call("card.set_status", json!({"card": old, "status": "done"}))
            .await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&old, "card.worktree_preserved").await;
    assert_eq!(ev["body"]["reason"], "dirty");
    // 아직 끝나지 않은 카드(깨끗한 워크트리).
    let fresh = h.card("fresh").await;
    let wt_fresh = h.open(&fresh);

    // 서버가 꺼진 동안 사람이 끝난 카드의 본문을 고치고, 다른 카드를 done으로 바꾼다.
    h.srv.stop().await;
    let md = h.srv.root.join(&old).join("task.md");
    let text = std::fs::read_to_string(&md).unwrap();
    std::fs::write(&md, text.replace("## 목표", "## 목표\n\n끝난 뒤 고침")).unwrap();
    set_status_in_file(&h.srv.root.join(&fresh).join("task.md"), "done");
    h.srv.launch().await;
    h.ws = h.srv.client().await;

    // 복구가 남긴 card.reconciled로 새로 끝난 카드는 정리한다.
    let ev = h.wait(&fresh, "card.worktree_removed").await;
    assert_eq!(ev["body"]["trigger"], "done");
    eventually("fresh worktree removed", || !wt_fresh.exists()).await;
    // 이미 done이던 카드는 다시 정리하지 않는다.
    assert_eq!(h.events(&old, "card.reconciled").await.len(), 1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.events(&old, "card.worktree_preserved").await.len(), 1);
    assert!(wt_old.join("wip.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_paths_not_ignored_in_the_main_checkout_leave_the_exclude_alone() {
    let mut h = setup("[worktree]\nshared = [\"cache\"]\n").await;
    // 원본에서 추적하지 않지만 무시하지도 않는 경로.
    std::fs::create_dir_all(h.src.join("cache")).unwrap();
    std::fs::write(h.src.join("cache/a"), "1").unwrap();
    let card = h.card("not ignored").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let ev = h.wait(&card, "card.worktree_setup").await;
    assert_eq!(ev["body"]["shared"][0]["ok"], true, "{ev}");
    let wt = h.srv.root.join(&card).join("app");
    assert!(is_link(&wt.join("cache")));
    // 공통 exclude는 그대로라 원본의 git status도 그대로다.
    let exclude = std::fs::read_to_string(h.src.join(".git/info/exclude")).unwrap_or_default();
    assert!(!exclude.contains("/cache"), "{exclude}");
    let st = git(&h.src, &["status", "--porcelain"]);
    assert!(st.contains("?? cache/"), "{st}");
    // 워크트리에서는 링크가 추적하지 않는 파일로 보이지만 정리는 링크를 세지 않는다.
    let st = git(&wt, &["status", "--porcelain"]);
    assert!(st.contains("?? cache"), "{st}");
    h.wait_no_instance(&card).await;
    let r = h.cleanup(&card, None).await;
    assert_eq!(r["result"]["results"][0]["removed"], true, "{r}");
    assert!(!wt.exists());
    assert_eq!(std::fs::read_to_string(h.src.join("cache/a")).unwrap(), "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_folder_at_a_shared_path_keeps_the_worktree() {
    let mut h = setup("[worktree]\nshared = [\"node_modules\"]\n").await;
    std::fs::create_dir_all(h.src.join("node_modules")).unwrap();
    let card = h.card("real folder").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let wt = h.srv.root.join(&card).join("app");
    assert!(is_link(&wt.join("node_modules")));
    h.wait_no_instance(&card).await;
    // 워커가 링크를 진짜 폴더로 바꿨다. git은 무시하지만 일이 들어 있을 수 있다.
    std::fs::remove_file(wt.join("node_modules")).unwrap();
    std::fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
    std::fs::write(wt.join("node_modules/pkg/patch.js"), "work").unwrap();
    let st = git(&wt, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(st.trim().is_empty(), "{st}");
    let r = h.cleanup(&card, None).await;
    let row = &r["result"]["results"][0];
    assert_eq!(row["removed"], false, "{r}");
    assert_eq!(row["reason"], "dirty");
    assert!(
        row["detail"].as_str().unwrap().contains("node_modules"),
        "{r}"
    );
    assert_eq!(row["shared_not_link"], json!(["node_modules"]), "{r}");
    assert!(wt.join("node_modules/pkg/patch.js").exists());
    // 설정에서 빠져도(공통 exclude에 남은 표시로) 지키고, 강제는 넘는다.
    std::fs::write(h.srv.root.join("policy/stages.toml"), "").unwrap();
    let r = h.cleanup(&card, None).await;
    assert_eq!(r["result"]["results"][0]["reason"], "dirty", "{r}");
    let r = h.cleanup(&card, Some(true)).await;
    assert_eq!(r["result"]["results"][0]["removed"], true, "{r}");
    assert!(!wt.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_removal_puts_the_shared_links_back() {
    let mut h = setup("[worktree]\nshared = [\"node_modules\", \".env.local\"]\n").await;
    std::fs::create_dir_all(h.src.join("node_modules")).unwrap();
    std::fs::write(h.src.join(".env.local"), "K=v\n").unwrap();
    let card = h.card("locked").await;
    let r = h.start(&card).await;
    assert!(r["result"].is_object(), "{r}");
    let wt = h.srv.root.join(&card).join("app");
    h.wait_no_instance(&card).await;
    // 잠긴 워크트리는 git이 지우기를 거절한다(강제 하나로도).
    git(&h.src, &["worktree", "lock", &wt.display().to_string()]);
    let r = h.cleanup(&card, Some(true)).await;
    let row = &r["result"]["results"][0];
    assert_eq!(row["removed"], false, "{r}");
    assert_eq!(row["reason"], "error");
    assert!(wt.join("README").exists());
    assert!(is_link(&wt.join("node_modules")));
    assert!(is_link(&wt.join(".env.local")));
    assert_eq!(
        std::fs::read_to_string(wt.join(".env.local")).unwrap(),
        "K=v\n"
    );
}
