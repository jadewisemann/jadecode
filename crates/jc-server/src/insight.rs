//! 보고 고르는 기능 셋(다른 ADE에서 온 기능)의 서버 쪽.
//!
//! - **원본 출력 보기**(`raw_output`): 깃발이 켜져 있으면 봇을 띄울 때 에이전트 stdout 원본을
//!   `.jadecode/instances/<id>/stdout.log`(`<ms>\t<줄>`)에 그대로 남긴다(`jc_driver::RawTee`).
//!   `card.raw {card}`는 카드 주제의 이벤트 원본과, 그 카드에 떴던 봇들의 stdout·stderr 끝을 준다.
//! - **사용량**(`usage_meter`): 깃발이 켜져 있으면 `instance.turn_end`에 그 턴에 걸린 시간
//!   (`duration_ms`)이 붙는다. `usage.get {project?}`는 일지의 `instance.started`·`turn_end`·
//!   `exited`·`stopped`를 접어 인스턴스 · 카드 · 프로젝트 · 전체의 토큰 · 비용 · 시간을 준다.
//! - **이슈에서 시작**(`issue_import`): `issues.list {project}`는 프로젝트 레포의 GitHub 원격
//!   (`gh issue list`)과, 그 프로젝트의 GitHub·Linear 커넥터(MCP 가져오기 도구)에서 열린 이슈를 모은다.
//!   `issues.start {project, key, title, body, url}`은 제목·본문을 채운 카드를 만들고 카드 주제에
//!   `card.from_issue`를 남긴다. 같은 이슈로 다시 만들면 있던 카드를 돌려준다.
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고, 파일을 남기지 않으며 이벤트 몸통도 예전 그대로다.

use crate::projects::need;
use crate::rpc::Error;
use crate::server::{require_str, resolve_card, Shared};
use jc_core::features::ids;
use jc_core::index;
use jc_core::topic::card_topic;
use jc_core::NewEvent;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 원본 출력에서 돌려주는 이벤트 수.
const RAW_EVENTS: usize = 400;
/// 봇마다 돌려주는 stdout 끝 줄 수.
const RAW_LINES: usize = 400;
/// stderr 끝 줄 수.
const ERR_LINES: usize = 80;
/// 원본 출력에서 보는 봇 수(최근 것부터).
const RAW_INSTANCES: usize = 6;
/// 소스 하나에서 가져오는 이슈 수.
const ISSUE_LIMIT: usize = 50;

fn internal(e: impl std::fmt::Display) -> Error {
    Error::internal(e.to_string())
}

/// 일지 색인에서 SQL로 줄을 읽는다(오래된 것부터).
fn query_lines(root: &Path, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Value>, Error> {
    let conn = index::open_index_ro(root).map_err(internal)?;
    let mut st = conn.prepare(sql).map_err(internal)?;
    let rows: Vec<Value> = st
        .query_map(args, |r| r.get::<_, String>(0))
        .map_err(internal)?
        .filter_map(|x| x.ok())
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .collect();
    Ok(rows)
}

/// 파일 끝에서 `max_bytes`만 읽어 마지막 `n`줄을 준다. 없으면 빈 목록.
fn tail_lines(p: &Path, max_bytes: u64, n: usize) -> (Vec<String>, bool) {
    let Ok(mut f) = std::fs::File::open(p) else {
        return (vec![], false);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return (vec![], false);
    }
    let mut buf = vec![];
    let _ = f.take(max_bytes).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    // 중간에서 잘라 읽었으면 첫 줄은 반쪽이다.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let cut = lines.len() > n || start > 0;
    let skip = lines.len().saturating_sub(n);
    (lines.into_iter().skip(skip).collect(), cut)
}

// =====================================================================
// 원본 출력 보기
// =====================================================================

/// 인스턴스 폴더의 원본 stdout 파일.
pub fn raw_path(instance_dir: &Path) -> PathBuf {
    instance_dir.join("stdout.log")
}

/// `<ms>\t<줄>`을 `[ms, 줄]`로. 시각이 없으면 0.
pub fn split_raw(line: &str) -> (u64, String) {
    match line.split_once('\t') {
        Some((ts, rest)) if ts.chars().all(|c| c.is_ascii_digit()) && !ts.is_empty() => {
            (ts.parse().unwrap_or(0), rest.to_string())
        }
        _ => (0, line.to_string()),
    }
}

/// `card.raw {card}` → `{card, events: [{seq, ts, kind, actor, body}], instances: [{instance, bot,
/// agent, started_ms, recorded, stdout: [[ms, 줄]], stderr: [줄], truncated}]}`.
pub async fn rpc_card_raw(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::RAW_OUTPUT)?;
    let card = resolve_card(&sh, &require_str(params, "card")?)?;
    let root = sh.root.clone();
    tokio::task::spawn_blocking(move || card_raw(&root, &card))
        .await
        .map_err(crate::server::blocking_err)?
}

fn card_raw(root: &Path, card: &str) -> Result<Value, Error> {
    let topic = card_topic(card);
    let limit = RAW_EVENTS as i64;
    let mut rows = query_lines(
        root,
        "SELECT line FROM events WHERE topic = ?1 ORDER BY seq DESC LIMIT ?2",
        &[&topic, &limit],
    )?;
    rows.reverse();
    let events: Vec<Value> = rows
        .iter()
        .map(|e| {
            json!({"seq": e["seq"], "ts": e["ts"], "kind": e["kind"],
                   "actor": e.get("actor").cloned().unwrap_or(Value::Null), "body": e["body"]})
        })
        .collect();
    // 이 카드에 떴던 봇(최근 것부터).
    let started = query_lines(
        root,
        "SELECT line FROM events WHERE topic = ?1 AND kind = 'instance.started' ORDER BY seq DESC",
        &[&topic],
    )?;
    let mut seen = HashSet::new();
    let mut instances = vec![];
    for e in &started {
        let b = &e["body"];
        let Some(id) = b["instance"].as_str() else {
            continue;
        };
        if !seen.insert(id.to_string()) || !safe_id(id) {
            continue;
        }
        if instances.len() >= RAW_INSTANCES {
            break;
        }
        let dir = jc_driver::proc::instance_dir(root, id);
        let out = raw_path(&dir);
        let recorded = out.is_file();
        let (lines, cut_out) = tail_lines(&out, 512 * 1024, RAW_LINES);
        let (err, cut_err) = tail_lines(&dir.join("stderr.log"), 64 * 1024, ERR_LINES);
        let stdout: Vec<Value> = lines
            .iter()
            .map(|l| {
                let (ts, text) = split_raw(l);
                json!([ts, text])
            })
            .collect();
        instances.push(json!({
            "instance": id, "bot": b["bot"], "agent": b["agent"], "started_ms": e["ts"],
            "recorded": recorded, "stdout": stdout, "stderr": err, "truncated": cut_out || cut_err,
        }));
    }
    Ok(json!({"card": card, "events": events, "instances": instances}))
}

/// 인스턴스 id가 폴더 이름으로 쓸 만한가(밖으로 나가지 않는다).
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !id.contains("..")
}

// =====================================================================
// 사용량
// =====================================================================

/// 토큰 · 비용 · 시간 묶음.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tally {
    pub turns: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    pub cost_usd: f64,
    /// 턴에 걸린 시간의 합(깃발이 켜진 뒤의 턴만 안다).
    pub active_ms: u64,
    /// 봇이 떠 있던 시간(시작 → 끝, 떠 있으면 지금까지).
    pub wall_ms: u64,
    pub instances: u64,
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.turns += o.turns;
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_create += o.cache_create;
        self.cost_usd += o.cost_usd;
        self.active_ms += o.active_ms;
        self.wall_ms += o.wall_ms;
        self.instances += o.instances;
    }

    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_create
    }

    fn json(&self) -> Value {
        json!({"turns": self.turns, "input": self.input, "output": self.output,
               "cache_read": self.cache_read, "cache_create": self.cache_create,
               "tokens": self.tokens(), "cost_usd": self.cost_usd,
               "active_ms": self.active_ms, "wall_ms": self.wall_ms, "instances": self.instances})
    }
}

#[derive(Debug, Default)]
struct Inst {
    id: String,
    project: String,
    card: Option<String>,
    bot: String,
    agent: String,
    model: Option<String>,
    started: u64,
    last: u64,
    ended: Option<u64>,
    t: Tally,
}

/// 일지 줄(오래된 것부터)을 접어 사용량을 만든다. `live`는 지금 떠 있는 인스턴스, `now`는 지금(ms).
pub fn fold_usage(rows: &[Value], live: &HashSet<String>, now: u64) -> Value {
    let mut by: BTreeMap<String, Inst> = BTreeMap::new();
    for e in rows {
        let b = &e["body"];
        let Some(id) = b["instance"].as_str() else {
            continue;
        };
        let ts = e["ts"].as_u64().unwrap_or(0);
        let topic = e["topic"].as_str().unwrap_or("");
        let i = by.entry(id.to_string()).or_insert_with(|| Inst {
            id: id.to_string(),
            project: topic.split('/').nth(1).unwrap_or("").to_string(),
            started: ts,
            ..Default::default()
        });
        i.last = i.last.max(ts);
        match e["kind"].as_str().unwrap_or("") {
            "instance.started" => {
                i.started = ts;
                i.ended = None;
                i.bot = b["bot"].as_str().unwrap_or("").to_string();
                i.agent = b["agent"].as_str().unwrap_or("").to_string();
                i.card = b["card"].as_str().map(String::from);
                if let Some(m) = b["bot_model"].as_str() {
                    i.model = Some(m.to_string());
                }
            }
            "instance.turn_end" => {
                let u = &b["usage"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                i.t.turns += 1;
                i.t.input += n("input");
                i.t.output += n("output");
                i.t.cache_read += n("cache_read");
                i.t.cache_create += n("cache_create");
                i.t.cost_usd += u["cost_usd"].as_f64().unwrap_or(0.0);
                i.t.active_ms += b["duration_ms"].as_u64().unwrap_or(0);
                if let Some(m) = u["model"].as_str().filter(|m| !m.is_empty()) {
                    i.model = Some(m.to_string());
                }
            }
            "instance.stopped" => i.ended = Some(ts),
            "instance.exited" if b["reason"].as_str() != Some("process_end") => i.ended = Some(ts),
            _ => {}
        }
    }
    let mut total = Tally::default();
    let mut projects: BTreeMap<String, Tally> = BTreeMap::new();
    let mut cards: BTreeMap<String, Tally> = BTreeMap::new();
    let mut list = vec![];
    for (_, mut i) in by {
        let is_live = live.contains(&i.id);
        let end = if is_live {
            now.max(i.last)
        } else {
            i.ended.unwrap_or(i.last)
        };
        i.t.wall_ms = end.saturating_sub(i.started);
        i.t.instances = 1;
        total.add(&i.t);
        projects.entry(i.project.clone()).or_default().add(&i.t);
        if let Some(c) = &i.card {
            cards.entry(c.clone()).or_default().add(&i.t);
        }
        let mut v = i.t.json();
        let o = v.as_object_mut().expect("object");
        o.insert("instance".into(), json!(i.id));
        o.insert("project".into(), json!(i.project));
        o.insert("card".into(), json!(i.card));
        o.insert("bot".into(), json!(i.bot));
        o.insert("agent".into(), json!(i.agent));
        o.insert("model".into(), json!(i.model));
        o.insert("live".into(), json!(is_live));
        o.insert("started_ms".into(), json!(i.started));
        list.push(v);
    }
    // 최근에 시작한 것이 앞.
    list.sort_by_key(|v| std::cmp::Reverse(v["started_ms"].as_u64().unwrap_or(0)));
    let map = |m: BTreeMap<String, Tally>| -> Map<String, Value> {
        m.into_iter().map(|(k, t)| (k, t.json())).collect()
    };
    json!({"total": total.json(), "projects": map(projects), "cards": map(cards),
           "instances": list, "now_ms": now})
}

/// `usage.get {project?}` → [`fold_usage`]의 모양.
pub async fn rpc_usage(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::USAGE_METER)?;
    let project = params["project"].as_str().map(String::from);
    let live: HashSet<String> = sh
        .instances
        .list()
        .await
        .into_iter()
        .filter(|i| i.state != "exited")
        .map(|i| i.id)
        .collect();
    let root = sh.root.clone();
    tokio::task::spawn_blocking(move || {
        let sql = "SELECT line FROM events WHERE kind IN ('instance.started','instance.turn_end',\
                   'instance.exited','instance.stopped') ORDER BY seq";
        let mut rows = query_lines(&root, sql, &[])?;
        if let Some(p) = &project {
            let pre = format!("project/{p}");
            rows.retain(|e| {
                let t = e["topic"].as_str().unwrap_or("");
                t == pre || t.starts_with(&format!("{pre}/"))
            });
        }
        Ok(fold_usage(&rows, &live, jc_core::event::now_ms()))
    })
    .await
    .map_err(crate::server::blocking_err)?
}

// =====================================================================
// 이슈에서 시작
// =====================================================================

/// 원격 주소 → `gh --repo`에 줄 이름(`owner/name`, github.com이 아니면 `host/owner/name`).
/// GitLab처럼 `gh`가 모르는 곳이면 `None`.
pub fn gh_repo_of(remote: &str) -> Option<String> {
    let web = crate::gitwork::web_base(remote)?;
    let rest = web.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if host.contains("gitlab") || host.contains("bitbucket") {
        return None;
    }
    let mut parts = path.split('/').filter(|s| !s.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    Some(if host == "github.com" {
        format!("{owner}/{name}")
    } else {
        format!("{host}/{owner}/{name}")
    })
}

/// 이 커넥터가 이슈를 주는 곳(GitHub·Linear)인가.
pub fn is_issue_connector(c: &crate::connectors::Connector) -> bool {
    let hay = format!(
        "{} {} {} {} {}",
        c.preset,
        c.name,
        c.command,
        c.args.join(" "),
        c.fetch.tool
    )
    .to_lowercase();
    ["github", "linear", "issue"]
        .iter()
        .any(|k| hay.contains(k))
}

/// 이슈 출처 이름(github·linear·그 밖의 커넥터 이름).
fn connector_kind(c: &crate::connectors::Connector) -> &'static str {
    let hay = format!("{} {} {}", c.preset, c.name, c.args.join(" ")).to_lowercase();
    if hay.contains("linear") {
        "linear"
    } else if hay.contains("github") {
        "github"
    } else {
        "connector"
    }
}

/// `gh issue list --json …`의 결과를 이슈 목록으로.
pub fn parse_gh_issues(repo: &str, text: &str) -> Vec<Value> {
    let list: Vec<Value> = serde_json::from_str(text.trim()).unwrap_or_default();
    list.iter()
        .filter_map(|i| {
            let n = i["number"].as_u64()?;
            let labels: Vec<Value> = i["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["name"].as_str().map(|s| json!(s)))
                .collect();
            Some(json!({
                "key": format!("github:{repo}#{n}"),
                "source": "github",
                "where": repo,
                "number": n,
                "title": i["title"].as_str().unwrap_or(""),
                "body": i["body"].as_str().unwrap_or(""),
                "url": i["url"].as_str().unwrap_or(""),
                "from": i["author"]["login"].as_str().unwrap_or(""),
                "labels": labels,
                "updated": i["updatedAt"].as_str().unwrap_or(""),
            }))
        })
        .collect()
}

/// 프로젝트 레포의 `gh` 레포 이름들(원본 폴더의 `origin`).
fn project_gh_repos(root: &Path, project: &str) -> Vec<String> {
    let mut out = vec![];
    for r in crate::worktree::project_repos(root, project) {
        let Some(src) = crate::worktree::source_of(root, project, &r.name) else {
            continue;
        };
        let Ok(o) = std::process::Command::new("git")
            .arg("-C")
            .arg(&src)
            .args(["remote", "get-url", "origin"])
            .output()
        else {
            continue;
        };
        if !o.status.success() {
            continue;
        }
        if let Some(repo) = gh_repo_of(&String::from_utf8_lossy(&o.stdout)) {
            if !out.contains(&repo) {
                out.push(repo);
            }
        }
    }
    out
}

/// `project/<p>/card/<c>` → `work/<p>/<c>`.
fn card_of_topic(t: &str) -> Option<String> {
    match t.split('/').collect::<Vec<_>>().as_slice() {
        ["project", p, "card", c] => Some(format!("work/{p}/{c}")),
        _ => None,
    }
}

/// 이미 이슈로 만든 카드: 이슈 키 → 카드 경로(카드가 남아 있는 것만).
fn imported(root: &Path) -> Result<HashMap<String, String>, Error> {
    let rows = query_lines(
        root,
        "SELECT line FROM events WHERE kind = 'card.from_issue' ORDER BY seq",
        &[],
    )?;
    let mut m = HashMap::new();
    for e in rows {
        let key = e["body"]["key"].as_str().unwrap_or("");
        let card = e["topic"]
            .as_str()
            .and_then(card_of_topic)
            .unwrap_or_default();
        if !key.is_empty() && !card.is_empty() && root.join(&card).join("task.md").is_file() {
            m.insert(key.to_string(), card);
        }
    }
    Ok(m)
}

/// `issues.list {project, repo?}` → `{issues: [{key, source, where, number, title, body, url, from,
/// labels, updated, card?}], sources: [{source, where, ok, count, error?}]}`.
pub async fn rpc_issues_list(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::ISSUE_IMPORT)?;
    let project = require_str(params, "project")?;
    if !sh.root.join("work").join(&project).is_dir() {
        return Err(Error::invalid_params(format!("no project {project}")));
    }
    let root = sh.root.clone();
    let p2 = project.clone();
    let mut repos = tokio::task::spawn_blocking(move || project_gh_repos(&root, &p2))
        .await
        .map_err(crate::server::blocking_err)?;
    if let Some(r) = params["repo"].as_str().filter(|r| r.contains('/')) {
        if !repos.iter().any(|x| x == r) {
            repos.insert(0, r.to_string());
        }
    }
    let mut issues: Vec<Value> = vec![];
    let mut sources: Vec<Value> = vec![];
    let limit = ISSUE_LIMIT.to_string();
    for repo in &repos {
        let args = [
            "issue",
            "list",
            "--repo",
            repo.as_str(),
            "--state",
            "open",
            "--limit",
            limit.as_str(),
            "--json",
            "number,title,body,url,author,labels,updatedAt",
        ];
        match crate::gitwork::gh_run(None, &args).await {
            Ok(Some((true, out, _))) => {
                let list = parse_gh_issues(repo, &out);
                sources.push(
                    json!({"source": "github", "where": repo, "ok": true, "count": list.len()}),
                );
                issues.extend(list);
            }
            Ok(Some((false, _, err))) => sources.push(json!({"source": "github", "where": repo,
                "ok": false, "error": short(err.trim(), 200)})),
            Ok(None) => sources.push(json!({"source": "github", "where": repo, "ok": false,
                "error": "gh CLI가 없습니다 (gh auth login)"})),
            Err(e) => {
                sources.push(json!({"source": "github", "where": repo, "ok": false, "error": e}))
            }
        }
    }
    let connectors = crate::connectors::load(&sh.root).unwrap_or_default();
    // 커넥터는 프로세스를 띄운다(`custom`은 관리자가 정한 아무 명령): 관리자 연결만 부른다.
    let admin = crate::access::current_is_admin();
    for c in connectors
        .iter()
        .filter(|c| c.project == project && c.is_enabled() && is_issue_connector(c))
    {
        let kind = connector_kind(c);
        if !admin {
            sources.push(json!({"source": kind, "where": c.name, "ok": false,
                "error": "커넥터는 서버 머신의 앱에서 불러옵니다"}));
            continue;
        }
        match crate::connectors::fetch(c).await {
            Ok(list) => {
                sources.push(
                    json!({"source": kind, "where": c.name, "ok": true, "count": list.len()}),
                );
                for f in list.into_iter().take(ISSUE_LIMIT) {
                    issues.push(json!({
                        "key": format!("{}:{}", c.name, f.raw_id),
                        "source": kind, "where": c.name, "number": Value::Null,
                        "title": f.title, "body": f.body, "url": f.url, "from": f.from,
                        "labels": [], "updated": "",
                    }));
                }
            }
            Err(e) => sources.push(json!({"source": kind, "where": c.name, "ok": false,
                "error": short(&format!("{e:#}"), 200)})),
        }
    }
    let root = sh.root.clone();
    let done = tokio::task::spawn_blocking(move || imported(&root))
        .await
        .map_err(crate::server::blocking_err)??;
    for i in &mut issues {
        if let Some(card) = i["key"].as_str().and_then(|k| done.get(k)) {
            i["card"] = json!(card);
        }
    }
    Ok(json!({"project": project, "issues": issues, "sources": sources}))
}

/// 카드 본문: 사람이 고친 본문 + 출처 링크(본문에 이미 있으면 붙이지 않는다).
pub fn issue_card_body(body: &str, url: &str, key: &str) -> String {
    let mut s = body.trim().to_string();
    if !url.is_empty() && !s.contains(url) {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str(&format!("## 출처\n\n- 이슈: {url}\n"));
    } else if url.is_empty() && !key.is_empty() {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str(&format!("## 출처\n\n- 이슈 `{key}`\n"));
    }
    s
}

/// `issues.start {project, key, title, body?, url?, source?, number?}` → `{card, duplicate}`.
pub async fn rpc_issues_start(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::ISSUE_IMPORT)?;
    let project = require_str(params, "project")?;
    let key = require_str(params, "key")?;
    let title = require_str(params, "title")?.trim().to_string();
    if title.is_empty() || key.trim().is_empty() {
        return Err(Error::invalid_params(
            "params.title and params.key required",
        ));
    }
    let root = sh.root.clone();
    let done = tokio::task::spawn_blocking(move || imported(&root))
        .await
        .map_err(crate::server::blocking_err)??;
    if let Some(card) = done.get(&key) {
        return Ok(json!({"card": card, "duplicate": true}));
    }
    let s = |k: &str| params[k].as_str().unwrap_or("").to_string();
    let url = s("url");
    let body = issue_card_body(&s("body"), &url, &key);
    let created = crate::server::card_add(
        sh.clone(),
        &json!({"project": project, "title": title, "body": body}),
    )
    .await?;
    let card = created["path"].as_str().unwrap_or("").to_string();
    if card.is_empty() {
        return Err(Error::internal("카드를 만들지 못했습니다"));
    }
    sh.append(vec![NewEvent::new(
        card_topic(&card),
        "card.from_issue",
        json!({"key": key, "url": url, "source": s("source"), "number": params["number"],
               "title": title}),
    )])
    .await?;
    Ok(json!({"card": card, "duplicate": false}))
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: u64, ts: u64, topic: &str, kind: &str, body: Value) -> Value {
        json!({"seq": seq, "ts": ts, "topic": topic, "kind": kind, "body": body})
    }

    #[test]
    fn usage_folds_per_instance_card_and_project() {
        let c = "work/p1/c1";
        let t = "project/p1/card/c1";
        let rows = vec![
            ev(
                1,
                1000,
                t,
                "instance.started",
                json!({"instance": "w-1", "bot": "worker", "agent": "claude", "card": c}),
            ),
            ev(
                2,
                5000,
                t,
                "instance.turn_end",
                json!({"instance": "w-1", "usage": {"input": 100, "output": 20, "cache_read": 5, "cache_create": 0, "cost_usd": 0.5, "model": "m1"}, "duration_ms": 3000}),
            ),
            ev(
                3,
                9000,
                t,
                "instance.turn_end",
                json!({"instance": "w-1", "usage": {"input": 10, "output": 2, "cost_usd": 0.25}}),
            ),
            ev(
                4,
                10000,
                t,
                "instance.exited",
                json!({"instance": "w-1", "reason": "process_end"}),
            ),
            ev(5, 12000, t, "instance.stopped", json!({"instance": "w-1"})),
            ev(
                6,
                2000,
                "project/p1",
                "instance.started",
                json!({"instance": "o-1", "bot": "orchestrator", "agent": "claude"}),
            ),
            ev(
                7,
                4000,
                "project/p1",
                "instance.turn_end",
                json!({"instance": "o-1", "usage": {"input": 1, "output": 1, "cost_usd": 0.0}}),
            ),
        ];
        let live: HashSet<String> = ["o-1".to_string()].into();
        let u = fold_usage(&rows, &live, 20_000);
        assert_eq!(u["total"]["turns"], 3);
        assert_eq!(u["total"]["tokens"], 139);
        assert!((u["total"]["cost_usd"].as_f64().unwrap() - 0.75).abs() < 1e-9);
        assert_eq!(u["cards"][c]["tokens"], 137);
        assert_eq!(u["cards"][c]["active_ms"], 3000);
        // 멈춘 때까지(다시 띄운 process_end는 끝이 아니다).
        assert_eq!(u["cards"][c]["wall_ms"], 11_000);
        assert_eq!(u["projects"]["p1"]["instances"], 2);
        let inst = u["instances"].as_array().unwrap();
        // 떠 있는 오케스트레이터는 지금까지.
        let o = inst.iter().find(|i| i["instance"] == "o-1").unwrap();
        assert_eq!(o["live"], true);
        assert_eq!(o["wall_ms"], 18_000);
        let w = inst.iter().find(|i| i["instance"] == "w-1").unwrap();
        assert_eq!(w["model"], "m1");
        assert_eq!(w["card"], c);
    }

    #[test]
    fn raw_lines_split_and_tail() {
        assert_eq!(split_raw("123\t{\"a\":1}"), (123, "{\"a\":1}".to_string()));
        assert_eq!(split_raw("no tab"), (0, "no tab".to_string()));
        let d = std::env::temp_dir().join(format!("jc-tail-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("x.log");
        let text: String = (0..50).map(|i| format!("line{i}\n")).collect();
        std::fs::write(&p, text).unwrap();
        let (l, cut) = tail_lines(&p, 1 << 20, 3);
        assert_eq!(l, vec!["line47", "line48", "line49"]);
        assert!(cut);
        let (l, _) = tail_lines(&p, 20, 10);
        assert!(l.iter().all(|x| x.starts_with("line4")), "{l:?}");
        assert_eq!(tail_lines(&d.join("none"), 10, 10).0.len(), 0);
        assert!(safe_id("w-1_a") && !safe_id("../x") && !safe_id(""));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn issue_sources_and_bodies() {
        assert_eq!(
            gh_repo_of("git@github.com:acme/shop.git").as_deref(),
            Some("acme/shop")
        );
        assert_eq!(
            gh_repo_of("https://ghe.corp.io/team/api").as_deref(),
            Some("ghe.corp.io/team/api")
        );
        assert_eq!(gh_repo_of("https://gitlab.com/a/b"), None);
        let list = parse_gh_issues(
            "acme/shop",
            r#"[{"number":7,"title":"버그","body":"재현","url":"https://github.com/acme/shop/issues/7",
                "author":{"login":"kim"},"labels":[{"name":"bug"}],"updatedAt":"2026-01-01"}]"#,
        );
        assert_eq!(list[0]["key"], "github:acme/shop#7");
        assert_eq!(list[0]["labels"][0], "bug");
        assert_eq!(list[0]["from"], "kim");
        let b = issue_card_body("고칠 것", "https://x/1", "k");
        assert!(b.starts_with("고칠 것\n\n## 출처") && b.contains("https://x/1"));
        assert_eq!(
            issue_card_body("see https://x/1", "https://x/1", "k"),
            "see https://x/1"
        );
        assert!(issue_card_body("", "", "lin:ABC").contains("`lin:ABC`"));
        let mut c = crate::connectors::Connector {
            name: "linear".into(),
            ..Default::default()
        };
        assert!(is_issue_connector(&c));
        assert_eq!(connector_kind(&c), "linear");
        c.name = "slack".into();
        c.preset = "slack".into();
        c.fetch.tool = "slack_get_channel_history".into();
        assert!(!is_issue_connector(&c));
    }
}
