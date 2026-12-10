//! `inbox.list`: 사람을 기다리는 일(권한 요청, 단계 승인, 질문)을 서버에서 모은다.
//!
//! 규칙은 앱의 확인 요청 화면과 같다(`jc_core::inbox`, 권한은 `permissions.pending`).
//! 원격 접속 게이트웨이가 휴대폰 페이지에 보일 목록을 이 메서드로 받는다.

use crate::dispatch::Cx;
use crate::rpc::Error;
use jc_core::event::Event;
use jc_core::index;
use jc_core::proto::body::PermissionRequested;
use jc_core::proto::params::{InboxEntry, InboxKind, InboxListResult, NoParams};
use jc_core::proto::Role;
use jc_core::text::ellipsize;
use jc_core::topic::{card_rel_from_topic, card_topic, project_of_rel};
use serde_json::Value;
use std::collections::HashMap;

/// 질문을 가릴 때 읽는 최근 줄 수(질문·답 종류만 센다).
const QUESTION_LINES: usize = 2000;
/// 자세한 글의 최대 길이.
const DETAIL_MAX: usize = 600;

/// `inbox.list` — 권한 요청, 단계 승인, 질문 순(각각 오래된 것부터).
pub(crate) async fn list(cx: Cx, _: NoParams) -> Result<InboxListResult, Error> {
    let live = cx.sh.instances.list().await;
    let orchestrators: Vec<String> = live
        .iter()
        .filter(|i| i.role == Role::Orchestrator)
        .map(|i| i.id.clone())
        .collect();
    let bots: HashMap<String, String> =
        live.iter().map(|i| (i.id.clone(), i.bot.clone())).collect();
    let root = cx.sh.root.clone();
    let head = *cx.sh.head.borrow();
    crate::dispatch::blocking(move || {
        let conn = index::open_index_ro(&root).map_err(|e| Error::internal(e.to_string()))?;
        collect(&conn, &orchestrators, &bots, head).map_err(|e| Error::internal(e.to_string()))
    })
    .await
}

fn collect(
    conn: &rusqlite::Connection,
    orchestrators: &[String],
    bots: &HashMap<String, String>,
    head: u64,
) -> anyhow::Result<InboxListResult> {
    let cards: HashMap<String, index::CardRow> = index::card_rows(conn)?
        .into_iter()
        .map(|r| (card_topic(&r.path), r))
        .collect();
    let mut items = Vec::new();
    // 권한 요청(정책이 바로 허용한 것은 뺀다).
    for line in index::pending_permissions(conn)? {
        let Ok(e) = serde_json::from_value::<Event>(line) else {
            continue;
        };
        let needs = e
            .body_as::<PermissionRequested>()
            .is_none_or(|p| p.needs_human());
        if needs {
            items.push(entry(&e, InboxKind::Permission, &cards, bots));
        }
    }
    // 단계 승인: 확인 기록을 모두 접는다(드문 종류라 전부 읽는다).
    let mut checks = Vec::new();
    for l in index::lines_of_kinds(conn, jc_core::inbox::GATE_KINDS, None)? {
        if let Ok(e) = serde_json::from_str::<Event>(&l) {
            jc_core::inbox::note_gate(&mut checks, &e);
        }
    }
    let waits = jc_core::inbox::gate_waits(&checks, |topic| {
        cards
            .get(topic)
            .map(|c| (c.stage.clone(), c.status.clone()))
    });
    items.extend(
        waits
            .iter()
            .map(|e| entry(e, InboxKind::Gate, &cards, bots)),
    );
    // 질문: 질문·답 종류의 최근 줄만 읽는다.
    let qs = recent_lines(conn, &jc_core::inbox::question_kinds(), QUESTION_LINES)?;
    let open = jc_core::inbox::open_questions(qs.iter(), |q| {
        jc_core::inbox::actor_is_orchestrator(q)
            || jc_core::inbox::speaker_of(q).is_some_and(|i| orchestrators.contains(&i))
    });
    items.extend(
        open.iter()
            .map(|e| entry(e, InboxKind::Question, &cards, bots)),
    );
    Ok(InboxListResult {
        items,
        head_seq: head,
    })
}

/// 이 종류들의 최근 줄(seq 순, 많아야 `limit`).
fn recent_lines(
    conn: &rusqlite::Connection,
    kinds: &[&str],
    limit: usize,
) -> anyhow::Result<Vec<Event>> {
    let marks = (0..kinds.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(",");
    let sql =
        format!("SELECT line FROM events WHERE kind IN ({marks}) ORDER BY seq DESC LIMIT {limit}");
    let mut st = conn.prepare(&sql)?;
    let mut v: Vec<Event> = st
        .query_map(rusqlite::params_from_iter(kinds.iter()), |r| {
            r.get::<_, String>(0)
        })?
        .filter_map(|x| x.ok())
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect();
    v.reverse();
    Ok(v)
}

/// 이벤트 하나를 확인 요청 한 줄로.
fn entry(
    e: &Event,
    kind: InboxKind,
    cards: &HashMap<String, index::CardRow>,
    bots: &HashMap<String, String>,
) -> InboxEntry {
    let card = card_rel_from_topic(&e.topic);
    let project = match &card {
        Some(rel) => project_of_rel(rel).to_string(),
        None => e
            .topic
            .strip_prefix("project/")
            .and_then(|r| r.split('/').next())
            .unwrap_or("")
            .to_string(),
    };
    let instance = jc_core::inbox::speaker_of(e);
    let bot = e.body["bot"]
        .as_str()
        .filter(|b| !b.is_empty())
        .map(String::from)
        .or_else(|| instance.as_ref().and_then(|i| bots.get(i).cloned()))
        .or_else(|| jc_core::inbox::actor_is_orchestrator(e).then(|| "orchestrator".into()));
    let b = &e.body;
    let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let (title, detail, options, stage, to) = match kind {
        InboxKind::Permission => (s("tool"), input_text(&b["input"]), vec![], None, None),
        InboxKind::Gate => (
            format!("{} → {}", s("stage"), s("to")),
            String::new(),
            vec![],
            Some(s("stage")),
            Some(s("to")),
        ),
        InboxKind::Question => {
            let title = ["question", "summary", "message", "text"]
                .iter()
                .find_map(|k| b[*k].as_str().filter(|t| !t.is_empty()))
                .unwrap_or("")
                .to_string();
            let options = b["options"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| {
                            v.as_str()
                                .map(String::from)
                                .or_else(|| v["label"].as_str().map(String::from))
                        })
                        .filter(|o| !o.trim().is_empty())
                        .take(4)
                        .collect()
                })
                .unwrap_or_default();
            (title, s("detail"), options, None, None)
        }
    };
    InboxEntry {
        kind,
        seq: e.seq,
        ts: e.ts,
        topic: e.topic.clone(),
        project,
        card_title: card
            .as_ref()
            .and_then(|c| cards.get(&card_topic(c)).map(|r| r.title.clone())),
        card,
        instance,
        bot,
        title: ellipsize(&title, 300),
        detail: ellipsize(&detail, DETAIL_MAX),
        options,
        stage,
        to,
    }
}

/// 권한 요청 입력을 한 글로: 명령·경로·주소가 있으면 그것, 아니면 짧은 JSON.
fn input_text(input: &Value) -> String {
    for k in ["command", "file_path", "path", "url", "pattern"] {
        if let Some(v) = input[k].as_str().filter(|v| !v.is_empty()) {
            return v.to_string();
        }
    }
    match input {
        Value::Null => String::new(),
        v => serde_json::to_string(v).unwrap_or_default(),
    }
}
