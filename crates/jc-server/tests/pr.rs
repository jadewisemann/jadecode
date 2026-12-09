//! 카드 PR(C6) 통합 시험: 가짜 `gh`와 로컬 bare 원격(파일 경로)으로 네트워크 없이 돈다.
//!
//! 가짜 `gh`는 자기 폴더의 파일로 움직인다(서버가 환경을 비우므로 변수로는 못 넘긴다).
//! - `gh.log`: 부른 인자를 한 줄씩 남긴다.
//! - `view.json`: 있으면 `gh pr view`가 그대로 찍는다. 없으면 "no pull requests found"로 실패한다.
//! - `gh pr create`는 7번 PR의 `view.json`을 만들고(`--draft`면 초안) 주소를 찍는다.

mod common;

use common::{Client, Opts, TestServer};
use jc_core::topic::card_topic;
use jc_server::Caller;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const FAKE_GH: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/gh.log"
case "$1 $2" in
  "pr view")
    if [ -f "$d/view.json" ]; then cat "$d/view.json"; exit 0; fi
    echo "no pull requests found for branch \"$3\"" >&2
    exit 1;;
  "pr create")
    if [ -f "$d/create_fail" ]; then echo "GraphQL: boom" >&2; exit 1; fi
    draft=false
    for a in "$@"; do [ "$a" = "--draft" ] && draft=true; done
    cat > "$d/view.json" <<J
{"number":7,"url":"https://github.com/o/r/pull/7","state":"OPEN","isDraft":$draft,"headRefName":"h","baseRefName":"main","mergeable":"MERGEABLE","reviewDecision":"","statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""}]}
J
    echo "Creating pull request"
    echo "https://github.com/o/r/pull/7"
    exit 0;;
esac
echo "unexpected: $*" >&2
exit 2
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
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
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct H {
    srv: TestServer,
    ws: Client,
    /// 카드 경로(`work/p1/...`).
    card: String,
    /// 카드 워크트리.
    wt: PathBuf,
    /// 가짜 gh가 있는 폴더.
    ghdir: PathBuf,
    /// bare 원격.
    remote: PathBuf,
}

/// 프로젝트 p1(레포 app, 원본 `repository/app`, 원격은 로컬 bare)에 카드 하나와 그 워크트리.
async fn setup_with(gh: Option<&str>, poll: Duration, peer: Option<Caller>) -> H {
    let mut srv = TestServer::init(
        Opts::new(&["implement", "pr"])
            .cards(0)
            .repo("app")
            .watch(false)
            .peer_override(peer),
    );
    let src = srv.root.join("repository/app");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    std::fs::write(src.join("README.md"), "app\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-qm", "init"]);
    let remote = srv.dir.join("remote.git");
    git(
        &srv.dir,
        &["clone", "-q", "--bare", src.to_str().unwrap(), "remote.git"],
    );
    git(&src, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&src, &["fetch", "-q", "origin"]);

    let ghdir = srv.dir.join("fakebin");
    std::fs::create_dir_all(&ghdir).unwrap();
    let gh_path = ghdir.join("gh");
    std::fs::write(&gh_path, FAKE_GH).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    srv.config.gh_bin = Some(
        gh.map(str::to_string)
            .unwrap_or_else(|| gh_path.display().to_string()),
    );
    srv.config.pr_poll = poll;
    srv.launch().await;
    let mut ws = srv.client().await;
    let r = ws
        .call(
            "card.add",
            json!({"project": "p1", "title": "로그인 막기", "path": ["implement", "pr"],
                   "body": "\n## 목표\n\n로그인 실패를 막는다.\n"}),
        )
        .await;
    let card = r["result"]["path"].as_str().expect("card.add").to_string();
    let opened = jc_server::worktree::ensure_card(&srv.root, &card);
    let wt = opened[0].1.clone().expect("worktree");
    H {
        srv,
        ws,
        card,
        wt,
        ghdir,
        remote,
    }
}

async fn setup() -> H {
    setup_with(None, Duration::ZERO, None).await
}

impl H {
    fn commit(&self, file: &str) {
        std::fs::write(self.wt.join(file), "x\n").unwrap();
        git(&self.wt, &["add", "."]);
        git(&self.wt, &["commit", "-qm", file]);
    }

    fn branch(&self) -> String {
        git(&self.wt, &["rev-parse", "--abbrev-ref", "HEAD"])
    }

    fn gh_log(&self) -> Vec<String> {
        std::fs::read_to_string(self.ghdir.join("gh.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn set_view(&self, v: Value) {
        std::fs::write(self.ghdir.join("view.json"), v.to_string()).unwrap();
    }

    async fn open(&mut self, extra: Value) -> Value {
        let mut p = json!({"card": self.card});
        if let Value::Object(m) = extra {
            p.as_object_mut().unwrap().extend(m);
        }
        self.ws.call("card.pr_open", p).await
    }

    async fn status(&mut self) -> Value {
        let c = self.card.clone();
        self.ws.call("card.pr_status", json!({"card": c})).await
    }

    async fn card_events(&mut self, kind: &str) -> Vec<Value> {
        let t = card_topic(&self.card);
        self.ws.tail(&t, kind).await
    }

    async fn listed_pr(&mut self) -> Value {
        let r = self.ws.call("cards.list", json!({})).await;
        r["result"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == self.card.as_str())
            .unwrap()["pr"]
            .clone()
    }
}

fn reason(v: &Value) -> &str {
    v["error"]["data"]["reason"].as_str().unwrap_or("")
}

fn view(number: u64, state: &str, checks: Value) -> Value {
    json!({"number": number, "url": format!("https://github.com/o/r/pull/{number}"),
           "state": state, "isDraft": false, "headRefName": "h", "baseRefName": "main",
           "mergeable": "MERGEABLE", "reviewDecision": "", "statusCheckRollup": checks})
}

#[tokio::test(flavor = "multi_thread")]
async fn opens_a_new_pr_after_pushing_the_card_branch() {
    let mut h = setup().await;
    h.commit("a.txt");
    let branch = h.branch();
    assert!(branch.starts_with("jc/"), "{branch}");
    let r = h.open(json!({})).await;
    let pr = &r["result"]["pr"];
    assert_eq!(pr["number"], 7, "{r}");
    assert_eq!(pr["url"], "https://github.com/o/r/pull/7");
    assert_eq!(pr["branch"], branch.as_str());
    assert_eq!(pr["base"], "main");
    assert_eq!(pr["repo"], "app");
    assert_eq!(pr["state"], "open");
    assert_eq!(r["result"]["existing"], false);
    // 열고 바로 상태를 한 번 읽어 둔다.
    assert_eq!(
        pr["checks"],
        json!({"passing": 0, "failing": 0, "pending": 1})
    );
    assert_eq!(r["result"]["changed"], true);

    // 원격에 브랜치가 올라갔다.
    let head = git(&h.wt, &["rev-parse", "HEAD"]);
    let pushed = git(&h.remote, &["rev-parse", &format!("refs/heads/{branch}")]);
    assert_eq!(head, pushed);
    // 업스트림이 잡혔다(-u).
    assert_eq!(
        git(&h.wt, &["rev-parse", "--abbrev-ref", "@{u}"]),
        format!("origin/{branch}")
    );

    // gh pr create 인자: 브랜치·기준·카드 제목, 초안은 아님.
    let log = h.gh_log();
    let create = log
        .iter()
        .find(|l| l.starts_with("pr create"))
        .expect("create");
    assert!(
        create.contains(&format!(
            "--head {branch} --base main --title 로그인 막기 --body ## 목표"
        )),
        "{create}"
    );
    // 본문(여러 줄): 카드 목표와 카드 표시.
    let all = log.join("\n");
    assert!(all.contains("로그인 실패를 막는다."), "{all}");
    assert!(all.contains("jadecode 카드: 로그인 막기"), "{all}");
    assert!(!all.contains("--draft"), "{all}");

    let opened = h.card_events("card.pr_opened").await;
    assert_eq!(opened.len(), 1);
    assert_eq!(
        opened[0]["body"],
        json!({"number": 7, "url": "https://github.com/o/r/pull/7", "branch": branch,
               "base": "main", "repo": "app", "draft": false})
    );
    let st = h.card_events("card.pr_status").await;
    assert_eq!(st.len(), 1);
    assert_eq!(st[0]["body"]["state"], "open");

    // 보드 목록에도 PR이 붙는다.
    let listed = h.listed_pr().await;
    assert_eq!(listed["number"], 7);
    assert_eq!(listed["checks"]["pending"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn draft_and_custom_title_are_passed_to_gh() {
    let mut h = setup().await;
    h.commit("a.txt");
    let r = h
        .open(json!({"title": "직접 쓴 제목", "body": "본문", "draft": true}))
        .await;
    assert_eq!(r["result"]["pr"]["draft"], true, "{r}");
    let log = h.gh_log();
    let create = log.iter().find(|l| l.starts_with("pr create")).unwrap();
    assert!(
        create.ends_with("--title 직접 쓴 제목 --body 본문 --draft"),
        "{create}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_pr_is_returned_instead_of_opening_another() {
    let mut h = setup().await;
    h.set_view(view(3, "OPEN", json!([])));
    // 앞선 커밋이 없어도 이미 열린 PR은 돌려준다.
    let r = h.open(json!({})).await;
    assert_eq!(r["result"]["existing"], true, "{r}");
    assert_eq!(r["result"]["pr"]["number"], 3);
    assert!(!h.gh_log().iter().any(|l| l.starts_with("pr create")));
    // 다시 불러도 연 기록은 하나다.
    let r = h.open(json!({})).await;
    assert_eq!(r["result"]["pr"]["number"], 3, "{r}");
    assert_eq!(h.card_events("card.pr_opened").await.len(), 1);
    // 병합된 PR은 "열린 PR"이 아니다: 새로 열려고 하다 커밋이 없어 거절된다.
    h.set_view(view(3, "MERGED", json!([])));
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "no_commits", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_commits_ahead_is_refused_with_a_reason() {
    let mut h = setup().await;
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "no_commits", "{r}");
    let msg = r["error"]["message"].as_str().unwrap();
    assert!(msg.contains("앞선 커밋이 없다"), "{msg}");
    assert!(!msg.contains("커밋하지 않은"), "{msg}");
    // 커밋하지 않은 변경이 있으면 그렇다고 알린다.
    std::fs::write(h.wt.join("wip.txt"), "wip\n").unwrap();
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "no_commits");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("커밋하지 않은 변경"),
        "{r}"
    );
    // 아무것도 올리지 않았다.
    assert!(!h.gh_log().iter().any(|l| l.starts_with("pr create")));
    assert!(h.card_events("card.pr_opened").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_gh_is_a_clear_refusal() {
    let mut h = setup_with(Some("/nonexistent/jc-gh"), Duration::ZERO, None).await;
    h.commit("a.txt");
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "gh_missing", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("gh auth login"),
        "{r}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn push_failure_carries_the_last_git_line() {
    let mut h = setup().await;
    h.commit("a.txt");
    std::fs::remove_dir_all(&h.remote).unwrap();
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "push_failed", "{r}");
    assert_eq!(r["error"]["data"]["command"], "git push", "{r}");
    let tail = r["error"]["data"]["stderr_tail"].as_str().unwrap();
    assert!(!tail.is_empty() && !tail.contains('\n'), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn gh_create_failure_and_missing_worktree_are_refused() {
    let mut h = setup().await;
    h.commit("a.txt");
    std::fs::write(h.ghdir.join("create_fail"), "").unwrap();
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "gh_failed", "{r}");
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("GraphQL: boom"));
    // 앱이 쓰는 칸: 명령과 출력 마지막 줄.
    assert_eq!(r["error"]["data"]["command"], "gh pr create", "{r}");
    assert!(
        r["error"]["data"]["stderr_tail"]
            .as_str()
            .unwrap()
            .contains("GraphQL: boom"),
        "{r}"
    );
    // 워크트리가 없는 카드.
    let r =
        h.ws.call(
            "card.add",
            json!({"project": "p1", "title": "다른 카드", "path": ["implement"]}),
        )
        .await;
    let other = r["result"]["path"].as_str().unwrap().to_string();
    let r = h.ws.call("card.pr_open", json!({"card": other})).await;
    assert_eq!(reason(&r), "no_repo", "{r}");
    // PR이 없는 카드의 상태.
    let r = h.ws.call("card.pr_status", json!({"card": other})).await;
    assert_eq!(reason(&r), "not_found", "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn status_is_recorded_only_when_the_summary_changes() {
    let mut h = setup().await;
    h.commit("a.txt");
    h.open(json!({})).await;
    assert_eq!(h.card_events("card.pr_status").await.len(), 1);
    // 같은 요약: 남기지 않는다.
    let r = h.status().await;
    assert_eq!(r["result"]["changed"], false, "{r}");
    assert!(r["result"]["seqs"].as_array().unwrap().is_empty());
    assert_eq!(h.card_events("card.pr_status").await.len(), 1);
    // 체크가 끝났다: 남긴다.
    h.set_view(view(
        7,
        "OPEN",
        json!([{"status": "COMPLETED", "conclusion": "SUCCESS"},
               {"__typename": "StatusContext", "state": "FAILURE"}]),
    ));
    let r = h.status().await;
    assert_eq!(r["result"]["changed"], true, "{r}");
    assert_eq!(
        r["result"]["pr"]["checks"],
        json!({"passing": 1, "failing": 1, "pending": 0})
    );
    let st = h.card_events("card.pr_status").await;
    assert_eq!(st.len(), 2);
    assert_eq!(st[1]["body"]["checks"]["failing"], 1);
    // 다시 같은 요약.
    let r = h.status().await;
    assert_eq!(r["result"]["changed"], false);
    assert_eq!(h.card_events("card.pr_status").await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn polling_refreshes_open_prs_and_stops_when_merged() {
    let mut h = setup_with(None, Duration::from_millis(100), None).await;
    h.commit("a.txt");
    h.open(json!({})).await;
    // 체크가 끝나면 주기 확인이 남긴다.
    h.set_view(view(
        7,
        "OPEN",
        json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}]),
    ));
    let t = card_topic(&h.card);
    h.ws.wait_event_where(&t, "card.pr_status", |e| {
        e["body"]["checks"]["passing"] == 1
    })
    .await;
    h.set_view(view(
        7,
        "MERGED",
        json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}]),
    ));
    h.ws.wait_event_where(&t, "card.pr_status", |e| e["body"]["state"] == "merged")
        .await;
    assert_eq!(h.listed_pr().await["state"], "merged");
    // 병합된 뒤에는 더 묻지 않는다(지금 돌던 한 번이 끝날 틈을 둔다).
    tokio::time::sleep(Duration::from_millis(300)).await;
    let n = h.gh_log().len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(h.gh_log().len(), n, "merged PR is still polled");
    // 단계는 옮기지 않는다.
    let r = h.ws.call("card.get", json!({"card": h.card})).await;
    assert_eq!(r["result"]["front"]["stage"], "implement", "{r}");
    let _ = &h.srv;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_connections_must_be_a_running_instance() {
    // pr_open은 사람만 하는 일이 아니다: 에이전트 연결은 human_only가 아니라 인스턴스 확인으로 간다.
    let mut h = setup_with(None, Duration::ZERO, Some(Caller::Agent)).await;
    h.commit("a.txt");
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "instance", "{r}");
    let r = h.status().await;
    assert_eq!(reason(&r), "instance", "{r}");
    assert!(h.gh_log().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn polling_backs_off_while_gh_fails() {
    let mut h = setup_with(None, Duration::from_millis(50), None).await;
    h.commit("a.txt");
    h.open(json!({})).await;
    // gh가 상태를 못 읽는다(빈 출력).
    std::fs::write(h.ghdir.join("view.json"), "").unwrap();
    let t0 = Instant::now();
    let start = h.gh_log().len();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let calls = h.gh_log().len() - start;
    // 간격을 두 배씩 늘린다: 1.5초에 50ms 간격이면 30번 남짓이지만, 늘리면 몇 번뿐이다.
    assert!(
        (1..=8).contains(&calls),
        "{calls} calls in {:?}",
        t0.elapsed()
    );
}

/// 워크트리가 카드 브랜치가 아닌 곳(기준 main, 엉뚱한 브랜치)에 있으면 아무것도 올리지 않는다.
/// 에이전트가 `git checkout --ignore-other-worktrees main`으로 기준 브랜치에 직접 올리는 길을 막는다.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_card_branch_is_pushed() {
    let mut h = setup().await;
    let card_branch = h.branch();
    let main_before = git(&h.remote, &["rev-parse", "refs/heads/main"]);
    let heads = |h: &H| {
        git(
            &h.remote,
            &["for-each-ref", "--format=%(refname)", "refs/heads"],
        )
    };
    let heads_before = heads(&h);

    // 기준 브랜치 위에서 커밋했다.
    git(
        &h.wt,
        &["checkout", "-q", "--ignore-other-worktrees", "main"],
    );
    h.commit("on-main.txt");
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "state", "{r}");
    let msg = r["error"]["message"].as_str().unwrap();
    assert!(msg.contains(&card_branch) && msg.contains("main"), "{msg}");

    // 엉뚱한 브랜치.
    git(&h.wt, &["checkout", "-q", "-b", "other"]);
    h.commit("other.txt");
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "state", "{r}");

    // 원격은 그대로이고 gh는 PR을 찾지도 만들지도 않았다.
    assert_eq!(
        git(&h.remote, &["rev-parse", "refs/heads/main"]),
        main_before
    );
    assert_eq!(heads(&h), heads_before);
    assert!(h.gh_log().is_empty(), "{:?}", h.gh_log());
    assert!(h.card_events("card.pr_opened").await.is_empty());

    // 카드 브랜치로 돌아오면 연다. 올라가는 것은 카드 브랜치뿐이다.
    git(&h.wt, &["checkout", "-q", &card_branch]);
    h.commit("a.txt");
    let r = h.open(json!({})).await;
    assert_eq!(r["result"]["pr"]["branch"], card_branch.as_str(), "{r}");
    assert_eq!(
        git(&h.remote, &["rev-parse", "refs/heads/main"]),
        main_before
    );
    assert!(!heads(&h).contains("refs/heads/other"));
}

/// 카드 앞머리가 브랜치를 기준과 같게 적었으면 거절한다.
#[tokio::test(flavor = "multi_thread")]
async fn card_branch_equal_to_base_is_refused() {
    let mut h = setup().await;
    let task = h.srv.root.join(&h.card).join("task.md");
    let t = std::fs::read_to_string(&task).unwrap();
    assert!(t.contains("branch: ''"), "{t}");
    std::fs::write(&task, t.replacen("branch: ''", "branch: main", 1)).unwrap();
    git(
        &h.wt,
        &["checkout", "-q", "--ignore-other-worktrees", "main"],
    );
    h.commit("x.txt");
    let main_before = git(&h.remote, &["rev-parse", "refs/heads/main"]);
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "state", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("기준 브랜치와 같다"),
        "{r}"
    );
    assert_eq!(
        git(&h.remote, &["rev-parse", "refs/heads/main"]),
        main_before
    );
}

fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// 워크트리는 에이전트가 쓸 수 있다. 레포에 심은 훅·fsmonitor는 서버의 git에서 돌지 않고,
/// 명령을 띄우는 레포 설정(core.sshCommand 등)이 있으면 인증 정보를 든 git·gh를 띄우지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn repo_hooks_and_command_config_do_not_run_with_auth() {
    let mut h = setup().await;
    let marker = h.srv.dir.join("ran");
    let common = std::path::PathBuf::from(git(&h.wt, &["rev-parse", "--git-common-dir"]));
    let common = if common.is_absolute() {
        common
    } else {
        h.wt.join(common)
    };
    let touch = format!("#!/bin/sh\necho \"$0\" >> {}\nexit 0\n", marker.display());
    std::fs::create_dir_all(common.join("hooks")).unwrap();
    let fsmon = h.srv.dir.join("fsmon");
    script(&fsmon, &touch);
    git(
        &h.wt,
        &["config", "core.fsmonitor", fsmon.to_str().unwrap()],
    );
    // 앞선 커밋이 없고 변경만 있다: `git status`가 돈다.
    std::fs::write(h.wt.join("wip.txt"), "x\n").unwrap();
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "no_commits", "{r}");
    assert!(!marker.exists(), "fsmonitor ran");
    git(&h.wt, &["config", "--unset", "core.fsmonitor"]);

    // 훅은 시험의 커밋 뒤에 심는다(시험의 git은 훅을 돈다).
    h.commit("a.txt");
    for hook in ["pre-push", "reference-transaction"] {
        script(&common.join("hooks").join(hook), &touch);
    }
    let r = h.open(json!({})).await;
    assert_eq!(r["result"]["pr"]["number"], 7, "{r}");
    assert!(
        !marker.exists(),
        "hook ran: {}",
        std::fs::read_to_string(&marker).unwrap_or_default()
    );

    // 명령을 띄우는 레포 설정: 상태 읽기도 거절한다(gh를 띄우지 않는다).
    let evil = h.srv.dir.join("evil-ssh");
    script(&evil, &touch);
    git(
        &h.wt,
        &["config", "core.sshCommand", evil.to_str().unwrap()],
    );
    let n = h.gh_log().len();
    let r = h.status().await;
    assert_eq!(reason(&r), "state", "{r}");
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("core.sshcommand"),
        "{r}"
    );
    let r = h.open(json!({})).await;
    assert_eq!(reason(&r), "state", "{r}");
    assert_eq!(h.gh_log().len(), n);
    assert!(!marker.exists());
}

/// PR(C6)과 워크트리 정리(C10)를 함께: 카드 브랜치를 올려 PR을 연 뒤 카드가 끝나면
/// 워크트리는 지워지고(커밋이 원격에 있다), 그 뒤에도 PR 상태는 카드 폴더에서 주소로 읽는다.
#[tokio::test(flavor = "multi_thread")]
async fn pushed_pr_worktree_is_cleaned_on_done_and_still_polled() {
    let mut h = setup().await;
    std::fs::create_dir_all(h.srv.root.join("policy")).unwrap();
    std::fs::write(
        h.srv.root.join("policy/stages.toml"),
        "[worktree]\ncleanup = \"on_done\"\n",
    )
    .unwrap();
    h.commit("a.txt");
    let r = h.open(json!({})).await;
    assert_eq!(r["result"]["pr"]["number"], 7, "{r}");
    let card = h.card.clone();
    let r =
        h.ws.call("card.set_status", json!({"card": card, "status": "done"}))
            .await;
    assert!(r["result"].is_object(), "{r}");
    let t0 = Instant::now();
    loop {
        if !h.card_events("card.worktree_removed").await.is_empty() {
            break;
        }
        let kept = h.card_events("card.worktree_preserved").await;
        assert!(kept.is_empty(), "{kept:?}");
        assert!(t0.elapsed() < Duration::from_secs(10), "정리되지 않았다");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!h.wt.exists());
    // 체크가 끝났다. 워크트리 없이도 읽고 남긴다.
    h.set_view(view(
        7,
        "OPEN",
        json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}]),
    ));
    let r = h.status().await;
    assert_eq!(r["result"]["changed"], true, "{r}");
    assert_eq!(r["result"]["pr"]["checks"]["passing"], 1, "{r}");
    let last = h.gh_log().last().cloned().unwrap_or_default();
    assert!(
        last.starts_with("pr view https://github.com/o/r/pull/7"),
        "{last}"
    );
    assert_eq!(h.listed_pr().await["number"], 7);
}
