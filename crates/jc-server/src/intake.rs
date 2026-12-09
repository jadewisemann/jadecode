//! 외부 사이클: 코드 밖에서 들어온 일(메일·메신저·이슈·메모)을 모으고, 분류해 카드로 만든다.
//!
//! 흐름: `intake.add`(수집) → `intake.triage`(카드로 / 보관) → 카드가 끝나면 "회신 대기" →
//! `intake.close`(회신했거나 닫음).
//!
//! 정본은 프로젝트 일지의 `project/<p>/intake` 주제 이벤트다. 상태는 이벤트를 접어서 만든다.
//!
//! - `intake.received {id, source, title, body, url, from, external_id}`
//! - `intake.triaged {id, decision: "card"|"archive", card?, brief?}`
//! - `intake.closed {id, note?}`
//!
//! 카드에는 원문 전체가 아니라 **짧은 요약(brief)과 완료 조건, 출처 링크**만 넣는다.
//! 내부 사이클(코드 작업 에이전트)로 넘어가는 맥락을 작게 유지하기 위해서다.

use crate::caller::Caller;
use crate::dispatch::Cx;
use crate::rpc::Error;
use crate::server::{check_project, Shared};
use jc_core::index;
use jc_core::proto::body::{CardFromIntake, IntakeClosed, IntakeReceived, IntakeTriaged};
use jc_core::proto::kind as k;
use jc_core::proto::params::{
    CardAddParams, IntakeAddParams, IntakeCloseParams, IntakeCloseResult, IntakeIdParams,
    IntakeListParams, IntakeReplyParams, IntakeReplyResult, IntakeSyncGithubParams,
    IntakeTriageParams,
};
use jc_core::proto::{CardStatus, Reason};
use jc_core::text::ellipsize;
pub use jc_core::topic::intake_topic;
use jc_core::NewEvent;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// 수집함의 "확인 → 쓰기"를 워크스페이스마다 줄 세운다(RPC·동기화 루프가 함께 돈다).
fn intake_lock(root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    type Locks = Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>;
    static LOCKS: OnceLock<Locks> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(root.to_path_buf())
        .or_default()
        .clone()
}

/// 답장을 보내는 중인 항목(같은 항목을 두 번 보내지 않게).
fn replying() -> &'static Mutex<HashSet<(PathBuf, String)>> {
    static R: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// 답장 중 표시를 끝나면 지운다.
struct ReplyingGuard(PathBuf, String);

impl Drop for ReplyingGuard {
    fn drop(&mut self) {
        replying()
            .lock()
            .unwrap()
            .remove(&(std::mem::take(&mut self.0), std::mem::take(&mut self.1)));
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct IntakeItem {
    pub id: String,
    pub project: String,
    pub source: String,
    pub title: String,
    pub body: String,
    pub url: String,
    pub from: String,
    pub external_id: String,
    /// 가져온 커넥터 이름(직접 넣은 메모면 빈칸).
    pub connector: String,
    /// 커넥터 안에서의 원래 id(답장할 때 쓴다).
    pub raw_id: String,
    /// new | carded | archived | reply_pending | closed
    pub state: String,
    pub card: Option<String>,
    pub brief: String,
    pub seq: u64,
    pub ts: u64,
}

/// 이벤트(오래된 것부터)를 접어 항목 목록을 만든다. 카드 상태는 `card_done`으로 묻는다.
pub fn fold(events: &[Value], card_done: impl Fn(&str) -> bool) -> Vec<IntakeItem> {
    let mut items: Vec<IntakeItem> = vec![];
    // id → 자리(항목이 많아도 선형으로 접는다)
    let mut idx: HashMap<String, usize> = HashMap::new();
    for e in events {
        let b = &e["body"];
        let id = b["id"].as_str().unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
        match e["kind"].as_str().unwrap_or("") {
            k::INTAKE_RECEIVED => {
                if idx.contains_key(&id) {
                    continue;
                }
                idx.insert(id.clone(), items.len());
                let topic = e["topic"].as_str().unwrap_or("");
                let project = topic.split('/').nth(1).unwrap_or("").to_string();
                items.push(IntakeItem {
                    id,
                    project,
                    source: s("source"),
                    title: s("title"),
                    body: s("body"),
                    url: s("url"),
                    from: s("from"),
                    external_id: s("external_id"),
                    connector: s("connector"),
                    raw_id: s("raw_id"),
                    state: "new".into(),
                    card: None,
                    brief: String::new(),
                    seq: e["seq"].as_u64().unwrap_or(0),
                    ts: e["ts"].as_u64().unwrap_or(0),
                });
            }
            k::INTAKE_TRIAGED => {
                if let Some(i) = idx.get(&id).map(|&k| &mut items[k]) {
                    match b["decision"].as_str() {
                        Some("card") => {
                            i.state = "carded".into();
                            i.card = b["card"].as_str().map(String::from);
                            i.brief = s("brief");
                        }
                        Some("archive") => i.state = "archived".into(),
                        _ => {}
                    }
                }
            }
            k::INTAKE_CLOSED => {
                if let Some(i) = idx.get(&id).map(|&k| &mut items[k]) {
                    i.state = "closed".into();
                }
            }
            _ => {}
        }
    }
    for i in &mut items {
        if i.state == "carded" {
            if let Some(c) = &i.card {
                if card_done(c) {
                    i.state = "reply_pending".into();
                }
            }
        }
    }
    items
}

/// 카드 본문: 짧은 요약 + 완료 조건 + 출처 링크. 원문은 넣지 않는다.
pub fn card_body(item: &IntakeItem, brief: &str, done_when: &str) -> String {
    let mut s = String::new();
    s.push_str("## 할 일\n\n");
    s.push_str(brief.trim());
    s.push_str("\n\n");
    if !done_when.trim().is_empty() {
        s.push_str("## 완료 조건\n\n");
        s.push_str(done_when.trim());
        s.push_str("\n\n");
    }
    s.push_str("## 출처\n\n");
    s.push_str(&format!(
        "- {} · {}{}\n",
        item.source,
        if item.from.is_empty() {
            "보낸 사람 모름".to_string()
        } else {
            item.from.clone()
        },
        if item.url.is_empty() {
            String::new()
        } else {
            format!(" · {}", item.url)
        }
    ));
    s.push_str(&format!(
        "- 수집 항목 `{}` (원문은 `intake_get`으로 읽는다)\n",
        item.id
    ));
    s
}

fn read_items(root: &Path, project: Option<&str>) -> Result<Vec<IntakeItem>, Error> {
    let conn = index::open_index_ro(root).map_err(|e| Error::internal(e.to_string()))?;
    let (sql, arg) = match project {
        Some(p) => (
            "SELECT line FROM events WHERE topic = ?1 ORDER BY seq",
            intake_topic(p),
        ),
        None => (
            "SELECT line FROM events WHERE topic GLOB ?1 ORDER BY seq",
            "project/*/intake".to_string(),
        ),
    };
    let mut st = conn
        .prepare(sql)
        .map_err(|e| Error::internal(e.to_string()))?;
    let rows: Vec<Value> = st
        .query_map([arg], |r| r.get::<_, String>(0))
        .map_err(|e| Error::internal(e.to_string()))?
        .filter_map(|x| x.ok())
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .collect();
    let cards = index::card_rows(&conn).map_err(|e| Error::internal(e.to_string()))?;
    let done: HashSet<String> = cards
        .into_iter()
        .filter(|r| r.status == CardStatus::Done.as_str())
        .map(|r| r.path)
        .collect();
    Ok(fold(&rows, |c| done.contains(c)))
}

/// 비동기 쪽에서는 색인 읽기·접기를 블로킹 스레드로 넘긴다.
async fn read_items_bg(root: PathBuf, project: Option<String>) -> Result<Vec<IntakeItem>, Error> {
    tokio::task::spawn_blocking(move || read_items(&root, project.as_deref()))
        .await
        .map_err(|e| Error::internal(e.to_string()))?
}

fn pick(items: Vec<IntakeItem>, id: &str) -> Result<IntakeItem, Error> {
    items
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| Error::invalid_params(format!("no intake item {id}")))
}

/// 항목을 찾는다. 에이전트는 자기 인스턴스의 프로젝트에서만 찾는다(다른 프로젝트 항목은 `not_found`).
/// 사람은 모든 프로젝트에서 찾는다. 인스턴스로 이어지지 않는 에이전트 연결은 `instance`로 거절한다.
async fn find_for(cx: &Cx, id: &str) -> Result<IntakeItem, Error> {
    if cx.peer.kind().await != Caller::Agent {
        return pick(read_items_bg(cx.sh.root.clone(), None).await?, id);
    }
    let project = crate::server::calling_instance(cx).await?.project;
    pick(
        read_items_bg(cx.sh.root.clone(), Some(project.clone())).await?,
        id,
    )
    .map_err(|_| {
        Error::refused(
            format!("no intake item {id} in project {project}"),
            Reason::NotFound,
        )
    })
}

/// 빈 칸 오류(칸은 있지만 공백뿐).
fn blank(field: &str) -> Error {
    Error::invalid_params(format!("params.{field} must not be empty"))
}

/// 선택 글 칸의 앞뒤 공백을 뗀 값(없으면 빈칸).
fn trimmed(v: &Option<String>) -> String {
    v.as_deref().unwrap_or("").trim().to_string()
}

/// `intake.list {project?, state?}`
pub fn list(sh: &Shared, p: IntakeListParams) -> Result<Value, Error> {
    let project = p.project.as_deref();
    if let Some(p) = project {
        check_project(p)?;
    }
    let state = p.state.as_deref();
    let items: Vec<IntakeItem> = read_items(&sh.root, project)?
        .into_iter()
        .filter(|i| state.map(|s| i.state == s).unwrap_or(true))
        .collect();
    Ok(json!({"items": items}))
}

/// `intake.get {id}` — 원문 포함.
pub(crate) async fn get(cx: Cx, p: IntakeIdParams) -> Result<Value, Error> {
    Ok(json!({"item": find_for(&cx, &p.id).await?}))
}

/// `intake.add {project, title, source?, body?, url?, from?, external_id?, connector?, raw_id?}`
/// 같은 `external_id`가 이미 있으면 새로 넣지 않는다(동기화를 여러 번 해도 안전하다).
///
/// `connector`·`raw_id`(답장할 곳)는 사람만 붙인다. 에이전트가 붙이면 사람이 나중에
/// `intake.reply`로 에이전트가 고른 곳에 답장하게 된다. 커넥터 동기화는 서버 안에서 붙인다.
pub(crate) async fn add(cx: Cx, p: IntakeAddParams) -> Result<Value, Error> {
    let set = |v: &Option<String>| !trimmed(v).is_empty();
    if (set(&p.connector) || set(&p.raw_id)) && cx.peer.kind().await == Caller::Agent {
        return Err(Error::refused(
            "connector/raw_id (the reply target) can be set only by a human or a connector sync",
            Reason::HumanOnly,
        ));
    }
    let project = p.project.trim().to_string();
    let mut out = add_many(&cx.sh, &project, std::slice::from_ref(&p)).await?;
    Ok(out.pop().unwrap_or(Value::Null))
}

/// 한 프로젝트에 항목 여럿을 한 번에 넣는다. 색인은 한 번만 읽고 일지에는 한 묶음으로 쓴다.
/// 결과는 입력 순서대로 `{id, duplicate: true}` 또는 `{id, seqs}`. 항목의 `project` 칸은 보지 않는다.
pub async fn add_many(
    sh: &Arc<Shared>,
    project: &str,
    items: &[IntakeAddParams],
) -> Result<Vec<Value>, Error> {
    if project.is_empty() {
        return Err(blank("project"));
    }
    if items.iter().any(|p| p.title.trim().is_empty()) {
        return Err(blank("title"));
    }
    check_project(project)?;
    if !sh.root.join("work").join(project).is_dir() {
        return Err(Error::invalid_params(format!("no project {project}")));
    }
    let lock = intake_lock(&sh.root);
    let _g = lock.lock().await;
    // external_id → 이미 있는 항목 id
    let mut seen: HashMap<String, String> = HashMap::new();
    if items.iter().any(|p| !trimmed(&p.external_id).is_empty()) {
        for i in read_items_bg(sh.root.clone(), Some(project.to_string())).await? {
            if !i.external_id.is_empty() {
                seen.insert(i.external_id, i.id);
            }
        }
    }
    let mut out = Vec::with_capacity(items.len());
    let mut events = vec![];
    let mut fresh = vec![];
    for p in items {
        let external_id = trimmed(&p.external_id);
        if let Some(id) = seen.get(&external_id).filter(|_| !external_id.is_empty()) {
            out.push(json!({"id": id, "duplicate": true}));
            continue;
        }
        let id = format!("in-{}", jc_core::ulid::new_id().to_lowercase());
        if !external_id.is_empty() {
            seen.insert(external_id.clone(), id.clone());
        }
        events.push(NewEvent::typed(
            intake_topic(project),
            &IntakeReceived {
                id: id.clone(),
                source: p.source().to_string(),
                title: p.title.trim().to_string(),
                body: p.body.clone().unwrap_or_default(),
                url: trimmed(&p.url),
                from: trimmed(&p.from),
                external_id,
                connector: trimmed(&p.connector),
                raw_id: trimmed(&p.raw_id),
            },
        ));
        fresh.push(out.len());
        out.push(json!({"id": id}));
    }
    if !events.is_empty() {
        let seqs = sh.append(events).await?;
        for (k, &i) in fresh.iter().enumerate() {
            out[i]["seqs"] = json!(seqs.get(k).map(|x| vec![*x]).unwrap_or_default());
        }
    }
    Ok(out)
}

/// `intake.triage {id, decision: "card"|"archive", title?, brief?, done_when?, note?}`
pub(crate) async fn triage(cx: Cx, p: IntakeTriageParams) -> Result<Value, Error> {
    let id = p.id.clone();
    // 카드 만들기까지 잠근다(동시에 두 번 분류해 카드가 둘 생기지 않게).
    let lock = intake_lock(&cx.sh.root);
    let _g = lock.lock().await;
    let item = find_for(&cx, &id).await?;
    let sh = cx.sh;
    if item.state != "new" {
        return Err(Error::refused(
            format!("intake {id} is already {}", item.state),
            Reason::State,
        ));
    }
    match p.decision() {
        "archive" => {
            let seqs = sh
                .append(vec![NewEvent::typed(
                    intake_topic(&item.project),
                    &IntakeTriaged {
                        id: id.clone(),
                        decision: "archive".into(),
                        note: Some(p.note.clone().unwrap_or_default()),
                        card: None,
                        brief: None,
                    },
                )])
                .await?;
            Ok(json!({"id": id, "decision": "archive", "seqs": seqs}))
        }
        "card" => {
            let title = p
                .title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&item.title)
                .to_string();
            let brief = p
                .brief
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| ellipsize(&item.body, 600));
            let done_when = p.done_when.as_deref().unwrap_or("");
            let body = card_body(&item, &brief, done_when);
            let created = crate::server::card_add(
                sh.clone(),
                CardAddParams {
                    project: item.project.clone(),
                    title,
                    body: Some(body),
                    ..Default::default()
                },
            )
            .await?;
            let card = created.path;
            let seqs = sh
                .append(vec![
                    NewEvent::typed(
                        intake_topic(&item.project),
                        &IntakeTriaged {
                            id: id.clone(),
                            decision: "card".into(),
                            note: None,
                            card: Some(card.clone()),
                            brief: Some(brief.clone()),
                        },
                    ),
                    NewEvent::typed(
                        jc_core::topic::card_topic(&card),
                        &CardFromIntake {
                            intake: id.clone(),
                            source: item.source.clone(),
                            url: item.url.clone(),
                            from: item.from.clone(),
                        },
                    ),
                ])
                .await?;
            Ok(json!({"id": id, "decision": "card", "card": card, "seqs": seqs}))
        }
        other => Err(Error::invalid_params(format!("unknown decision {other}"))),
    }
}

/// `intake.close {id, note?}` — 회신했거나 더 할 것이 없다.
pub(crate) async fn close(cx: Cx, p: IntakeCloseParams) -> Result<IntakeCloseResult, Error> {
    let lock = intake_lock(&cx.sh.root);
    let _g = lock.lock().await;
    let item = find_for(&cx, &p.id).await?;
    let sh = cx.sh;
    let seqs = sh
        .append(vec![NewEvent::typed(
            intake_topic(&item.project),
            &IntakeClosed {
                id: p.id.clone(),
                note: p.note.unwrap_or_default(),
                reply: None,
                via: None,
            },
        )])
        .await?;
    Ok(IntakeCloseResult { id: p.id, seqs })
}

/// `intake.reply {id, text}` — 사람이 승인한 답장을 원래 출처로 보내고 항목을 닫는다.
pub(crate) async fn reply(cx: Cx, p: IntakeReplyParams) -> Result<IntakeReplyResult, Error> {
    let sh = cx.sh;
    let id = p.id;
    let text = p.text.trim().to_string();
    if text.is_empty() {
        return Err(blank("text"));
    }
    let lock = intake_lock(&sh.root);
    // 상태 확인과 "보내는 중" 표시는 잠금 안에서 한다. 바깥 호출 동안은 잠그지 않는다.
    let (item, _sending) = {
        let _g = lock.lock().await;
        let item = pick(read_items_bg(sh.root.clone(), None).await?, &id)?;
        if item.state != "reply_pending" && item.state != "carded" {
            return Err(Error::refused(
                format!("intake {id} is {}; 회신할 수 없다", item.state),
                Reason::State,
            ));
        }
        if !replying()
            .lock()
            .unwrap()
            .insert((sh.root.clone(), id.clone()))
        {
            return Err(Error::refused(
                format!("intake {id}: 이미 회신을 보내는 중이다"),
                Reason::State,
            ));
        }
        let guard = ReplyingGuard(sh.root.clone(), id.clone());
        (item, guard)
    };
    if item.connector.is_empty() {
        return Err(Error::refused(
            "직접 넣은 항목이라 보낼 곳이 없다",
            Reason::NoConnector,
        ));
    }
    let list = crate::connectors::load(&sh.root).map_err(|e| Error::internal(e.to_string()))?;
    let c = list
        .iter()
        .find(|c| c.name == item.connector)
        .ok_or_else(|| {
            Error::refused(
                format!("커넥터 {}가 없다", item.connector),
                Reason::NoConnector,
            )
        })?;
    crate::connectors::reply(c, &item.raw_id, &text)
        .await
        .map_err(|e| crate::connectors::refusal(&e, Reason::ReplyFailed, c))?;
    let _g = lock.lock().await;
    let seqs = sh
        .append(vec![NewEvent::typed(
            intake_topic(&item.project),
            &IntakeClosed {
                id: id.clone(),
                note: "replied".into(),
                reply: Some(text.clone()),
                via: Some(item.connector.clone()),
            },
        )])
        .await?;
    Ok(IntakeReplyResult {
        id,
        sent: true,
        seqs,
    })
}

/// 커넥터 하나를 한 번 동기화한다. 새로 넣은 수를 돌려준다.
pub async fn sync_connector(
    sh: Arc<Shared>,
    c: &crate::connectors::Connector,
) -> Result<usize, Error> {
    let fetched = crate::connectors::fetch(c)
        .await
        .map_err(|e| crate::connectors::refusal(&e, Reason::FetchFailed, c))?;
    let items: Vec<IntakeAddParams> = fetched
        .into_iter()
        .map(|f| IntakeAddParams {
            project: c.project.clone(),
            title: f.title,
            source: Some(c.name.clone()),
            body: Some(f.body),
            url: Some(f.url),
            from: Some(f.from),
            external_id: Some(format!("{}:{}", c.name, f.raw_id)),
            connector: Some(c.name.clone()),
            raw_id: Some(f.raw_id),
        })
        .collect();
    if items.is_empty() {
        return Ok(0);
    }
    let out = add_many(&sh, &c.project, &items).await?;
    Ok(out
        .iter()
        .filter(|r| r["duplicate"].as_bool() != Some(true))
        .count())
}

/// `intake.sync_github {project, repo, limit?}` — 열린 이슈를 수집한다(`gh` CLI 사용).
pub(crate) async fn sync_github(cx: Cx, p: IntakeSyncGithubParams) -> Result<Value, Error> {
    let sh = cx.sh;
    let project = p.project.clone();
    // gh를 돌리기 전에 본다.
    check_project(&project)?;
    if !p.repo.contains('/') {
        return Err(Error::invalid_params(
            "params.repo는 owner/name 형식이어야 한다",
        ));
    }
    let repo = p.repo.clone();
    let limit = p.limit().to_string();
    let out = tokio::process::Command::new("gh")
        .args([
            "issue",
            "list",
            "--repo",
            &repo,
            "--state",
            "open",
            "--limit",
            &limit,
            "--json",
            "number,title,body,url,author",
        ])
        .output()
        .await
        .map_err(|e| {
            Error::refused(
                format!(
                    "gh CLI를 실행하지 못했다({e}). `brew install gh && gh auth login`이 필요하다"
                ),
                Reason::GhMissing,
            )
        })?;
    if !out.status.success() {
        return Err(Error::refused(
            format!(
                "gh issue list 실패: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            Reason::GhFailed,
        ));
    }
    let issues: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let items: Vec<IntakeAddParams> = issues
        .iter()
        .map(|i| IntakeAddParams {
            project: project.clone(),
            title: format!("#{} {}", i["number"], s(&i["title"])),
            source: Some("github".into()),
            body: Some(s(&i["body"])),
            url: Some(s(&i["url"])),
            from: Some(s(&i["author"]["login"])),
            external_id: Some(format!("github:{repo}#{}", i["number"])),
            connector: None,
            raw_id: None,
        })
        .collect();
    let added = if items.is_empty() {
        0
    } else {
        add_many(&sh, &project, &items)
            .await?
            .iter()
            .filter(|r| r["duplicate"].as_bool() != Some(true))
            .count()
    };
    Ok(json!({"seen": issues.len(), "added": added}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: u64, kind: &str, body: Value) -> Value {
        json!({"seq": seq, "ts": 0, "topic": "project/p/intake", "kind": kind, "body": body})
    }

    #[test]
    fn folds_lifecycle() {
        let evs = vec![
            ev(
                1,
                "intake.received",
                json!({"id":"a","source":"memo","title":"A"}),
            ),
            ev(
                2,
                "intake.received",
                json!({"id":"b","source":"github","title":"B"}),
            ),
            ev(
                3,
                "intake.received",
                json!({"id":"c","source":"email","title":"C"}),
            ),
            ev(
                4,
                "intake.received",
                json!({"id":"d","source":"email","title":"D"}),
            ),
            ev(
                5,
                "intake.triaged",
                json!({"id":"a","decision":"card","card":"work/p/a1","brief":"짧게"}),
            ),
            ev(6, "intake.triaged", json!({"id":"b","decision":"archive"})),
            ev(
                7,
                "intake.triaged",
                json!({"id":"c","decision":"card","card":"work/p/c1"}),
            ),
            ev(8, "intake.closed", json!({"id":"d"})),
        ];
        let items = fold(&evs, |c| c == "work/p/c1");
        let st: Vec<_> = items
            .iter()
            .map(|i| (i.id.as_str(), i.state.as_str()))
            .collect();
        assert_eq!(
            st,
            vec![
                ("a", "carded"),
                ("b", "archived"),
                ("c", "reply_pending"),
                ("d", "closed")
            ]
        );
        assert_eq!(items[0].project, "p");
        assert_eq!(items[0].brief, "짧게");
    }

    #[test]
    fn fold_is_linear_in_items() {
        // 항목마다 받기·분류·닫기 세 건. 제곱 시간이면 수십 초가 걸린다.
        let n = 50_000u64;
        let mut evs = Vec::with_capacity(3 * n as usize + 1);
        for i in 0..n {
            evs.push(ev(
                i,
                "intake.received",
                json!({"id": format!("i{i}"), "title": "t"}),
            ));
        }
        // 같은 id가 다시 와도 하나로 본다
        evs.push(ev(
            n,
            "intake.received",
            json!({"id": "i0", "title": "dup"}),
        ));
        for i in 0..n {
            evs.push(ev(
                n + 1 + i,
                "intake.triaged",
                json!({"id": format!("i{i}"), "decision": "card", "card": format!("work/p/c{i}")}),
            ));
        }
        for i in (0..n).step_by(2) {
            evs.push(ev(
                2 * n + 1 + i,
                "intake.closed",
                json!({"id": format!("i{i}")}),
            ));
        }
        let done: HashSet<String> = (0..n).map(|i| format!("work/p/c{i}")).collect();
        let t0 = std::time::Instant::now();
        let items = fold(&evs, |c| done.contains(c));
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            t0.elapsed()
        );
        assert_eq!(items.len(), n as usize);
        assert_eq!(items[0].title, "t");
        assert_eq!(items[0].state, "closed");
        assert_eq!(items[1].state, "reply_pending");
    }

    #[test]
    fn card_body_keeps_context_small() {
        let item = IntakeItem {
            id: "in-1".into(),
            project: "p".into(),
            source: "email".into(),
            title: "t".into(),
            body: "아주 긴 원문".repeat(500),
            url: "https://x".into(),
            from: "kim".into(),
            external_id: String::new(),
            connector: String::new(),
            raw_id: String::new(),
            state: "new".into(),
            card: None,
            brief: String::new(),
            seq: 1,
            ts: 0,
        };
        let b = card_body(&item, "로그인 오류를 고친다", "테스트 통과");
        assert!(b.contains("로그인 오류를 고친다"));
        assert!(b.contains("## 완료 조건"));
        assert!(b.contains("https://x"));
        assert!(!b.contains("아주 긴 원문"));
        assert!(b.len() < 400);
    }
}
