//! 색인(SQLite) — 정본이 아니라 일지·`task.md`에서 다시 만들 수 있는 투영이다.
//!
//! 지워도 서버가 시작할 때 일지와 `task.md`를 훑어 다시 만든다(아키텍처 ② B2).

use anyhow::{bail, Result};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 파일의 전체 SHA-256(16진 문자열). 릴리즈 체크섬 검증에 쓴다.
pub fn sha_file(p: &std::path::Path) -> anyhow::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub fn sha(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().take(12).map(|x| format!("{:02x}", x)).collect()
}

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events(
  seq     INTEGER PRIMARY KEY,
  ts      INTEGER NOT NULL,
  topic   TEXT NOT NULL,
  kind    TEXT NOT NULL,
  journal TEXT NOT NULL,
  line    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_topic ON events(topic, seq);
CREATE INDEX IF NOT EXISTS events_kind ON events(kind, seq);
CREATE TABLE IF NOT EXISTS journals(path TEXT PRIMARY KEY, off INTEGER NOT NULL, last_seq INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS cards(
  path TEXT PRIMARY KEY, id TEXT, title TEXT, project TEXT,
  stage TEXT, status TEXT, file_hash TEXT, id_hash TEXT, body_hash TEXT
);
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v INTEGER);
";

/// 카드 투영 한 줄.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardRow {
    pub path: String,
    pub id: String,
    pub title: String,
    pub project: String,
    pub stage: String,
    pub status: String,
    pub file_hash: String,
    pub id_hash: String,
    pub body_hash: String,
}

pub fn index_path(root: &Path) -> PathBuf {
    root.join(".jadecode/index.sqlite")
}

pub fn open_index(root: &Path) -> Result<Connection> {
    fs::create_dir_all(root.join(".jadecode"))?;
    let c = Connection::open(index_path(root))?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    c.pragma_update(None, "synchronous", "NORMAL")?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch(SCHEMA)?;
    Ok(c)
}

pub fn open_index_ro(root: &Path) -> Result<Connection> {
    let c = Connection::open_with_flags(
        index_path(root),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(c)
}

pub fn remove_index(root: &Path) {
    for s in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{}", index_path(root).display(), s));
    }
}

/// 워크스페이스에 있는 일지·카드 경로(상대 경로).
#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub journals: Vec<String>,
    pub cards: Vec<String>,    // "work/<p>/<c>"
    pub projects: Vec<String>, // "work/<p>"
}

/// 디렉터리를 훑어 일지·카드를 찾는다. 비재귀(워크트리 안은 보지 않는다).
pub fn scan_layout(root: &Path) -> Result<Layout> {
    let mut l = Layout::default();
    if root.join("events/global.jsonl").exists() {
        l.journals.push("events/global.jsonl".to_string());
    }
    let work = root.join("work");
    if !work.exists() {
        return Ok(l);
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(&work)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for p in dirs {
        let pname = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if pname.starts_with('.') {
            continue;
        }
        let prel = format!("work/{pname}");
        if p.join("project.toml").exists() || p.join("events.jsonl").exists() {
            l.projects.push(prel.clone());
        }
        if p.join("events.jsonl").exists() {
            l.journals.push(format!("{prel}/events.jsonl"));
        }
        if p.join("task.md").exists() {
            // 프로젝트 폴더 자체가 카드인 낡은 모양도 받아 둔다.
            l.cards.push(prel.clone());
        }
        let mut cdirs: Vec<PathBuf> = fs::read_dir(&p)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.path())
            .collect();
        cdirs.sort();
        for c in cdirs {
            let cname = c
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if cname.starts_with('.') {
                continue;
            }
            let rel = format!("{prel}/{cname}");
            if c.join("events.jsonl").exists() {
                l.journals.push(format!("{rel}/events.jsonl"));
            }
            if c.join("task.md").exists() {
                l.cards.push(rel);
            }
        }
    }
    Ok(l)
}

/// 색인에서 카드 투영을 읽는다.
pub fn card_rows(conn: &Connection) -> Result<Vec<CardRow>> {
    let mut s = conn.prepare(
        "SELECT path,id,title,project,stage,status,file_hash,id_hash,body_hash FROM cards ORDER BY path",
    )?;
    let rows = s
        .query_map([], |r| {
            Ok(CardRow {
                path: r.get(0)?,
                id: r.get(1)?,
                title: r.get(2)?,
                project: r.get(3)?,
                stage: r.get(4)?,
                status: r.get(5)?,
                file_hash: r.get(6)?,
                id_hash: r.get(7)?,
                body_hash: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// 이 종류들의 줄 전부(seq 순, `topic`이 있으면 그 주제만). 드문 종류를 한 번에 모아 접을 때 쓴다
/// (`card.pr_*`: 카드마다 따로 묻지 않는다).
pub fn lines_of_kinds(
    conn: &Connection,
    kinds: &[&str],
    topic: Option<&str>,
) -> Result<Vec<String>> {
    if kinds.is_empty() {
        return Ok(vec![]);
    }
    let marks = (0..kinds.len())
        .map(|i| format!("?{}", i + 2))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT line FROM events WHERE kind IN ({marks}) AND (?1 IS NULL OR topic = ?1) ORDER BY seq"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let args: Vec<rusqlite::types::Value> = std::iter::once(match topic {
        Some(t) => rusqlite::types::Value::Text(t.to_string()),
        None => rusqlite::types::Value::Null,
    })
    .chain(
        kinds
            .iter()
            .map(|k| rusqlite::types::Value::Text(k.to_string())),
    )
    .collect();
    let rows = st.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 카드 대화에서 사람에게 보일 마지막 말(목록 미리보기). 없으면 None.
/// 종류 목록은 등록부에서 만들고 SQL 매개변수로 넘긴다.
/// 자동 보고(`auto: true`인 msg.report)는 뺀다. 실시간 반영(`kind::chat_preview`)과 같은 규칙이다.
/// `json_type`으로 참 값만 본다(`auto: 1`은 자동 보고가 아니다, `as_bool`과 같게).
/// `auto`가 없으면 `json_type`이 NULL이라 `=` 대신 `IS`로 비교한다(NOT NULL은 줄을 지운다).
pub fn last_chat_line(conn: &Connection, topic: &str) -> Result<Option<String>> {
    use crate::proto::kind;
    let kinds = kind::chat_kinds();
    let marks = (0..kinds.len())
        .map(|i| format!("?{}", i + 2))
        .collect::<Vec<_>>()
        .join(",");
    let report = kinds.len() + 2;
    let sql = format!(
        "SELECT line FROM events WHERE topic = ?1 AND kind IN ({marks})
           AND NOT (kind = ?{report} AND json_type(line, '$.body.auto') IS 'true')
         ORDER BY seq DESC LIMIT 1"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let args = std::iter::once(topic)
        .chain(kinds.iter().copied())
        .chain(std::iter::once(kind::MSG_REPORT));
    let mut rows = st.query(rusqlite::params_from_iter(args))?;
    Ok(match rows.next()? {
        Some(r) => Some(r.get::<_, String>(0)?),
        None => None,
    })
}

/// 사람 답을 기다리는 권한 요청: `permission.requested` 중 짝 `permission.resolved`가 없는 것.
/// 최근 N개만 보면 바쁜 워커 출력에 밀려 사라지므로 색인 전체를 묻는다(`events_kind`를 탄다).
/// 상관 서브쿼리는 요청마다 events 전체를 훑으므로, 해결된 seq 집합을 한 번만 만든다.
/// NOT IN 안에 NULL 이 섞이면 결과가 비므로 request_seq 없는 행은 거른다.
/// request_seq는 CAST로 정수로 바꿔 비교한다. 정리 질의와 같게 하려고 드러내 적은 것이다.
/// 문자열 "5"는 CAST 없이도 r.seq의 INTEGER 친화성 덕에 이미 seq 5를 닫았다.
/// CAST가 결과를 바꾸는 건 "4abc" 같은 숫자로 시작하는 군더더기 문자열뿐이다(앞 숫자 4로 읽는다).
pub const PENDING_PERMS_SQL: &str = "SELECT r.line FROM events r
     WHERE r.kind = 'permission.requested'
       AND r.seq <= COALESCE((SELECT v FROM meta WHERE k = 'last_seq'), r.seq)
       AND r.seq NOT IN (
         SELECT CAST(json_extract(x.line, '$.body.request_seq') AS INTEGER) FROM events x
         WHERE x.kind = 'permission.resolved'
           AND json_extract(x.line, '$.body.request_seq') IS NOT NULL)
     ORDER BY r.seq";

/// 아직 답이 없는 권한 요청 줄(seq 순).
pub fn pending_permissions(conn: &Connection) -> Result<Vec<serde_json::Value>> {
    let mut st = conn.prepare_cached(PENDING_PERMS_SQL)?;
    let out = st
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(|x| x.ok())
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect();
    Ok(out)
}

/// seq → topic/kind 머리(검사·디버그용).
pub fn seq_heads(conn: &Connection, from: u64, to: u64) -> Result<HashMap<u64, (String, String)>> {
    let mut s = conn.prepare("SELECT seq, topic, kind FROM events WHERE seq BETWEEN ?1 AND ?2")?;
    let mut out = HashMap::new();
    for r in s.query_map([from as i64, to as i64], |r| {
        Ok((
            r.get::<_, i64>(0)? as u64,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (s, t, k) = r?;
        out.insert(s, (t, k));
    }
    Ok(out)
}

/// 색인이 쓸 만한지 보고, 아니면 버린다. 돌려주는 값은 색인이 아는 마지막 seq.
pub fn open_or_rebuild(root: &Path) -> Result<(Connection, u64, bool)> {
    let attempt = || -> Result<(Connection, u64)> {
        let c = open_index(root)?;
        // 지난번에 정상 종료했으면(clean=1) 전체 페이지를 읽는 quick_check는 건너뛴다.
        // WAL은 그 자체로 충돌에 안전하고, quick_check 비용은 기록 양에 비례해 커진다.
        let clean: i64 = c.query_row(
            "SELECT COALESCE((SELECT v FROM meta WHERE k='clean'),0)",
            [],
            |r| r.get(0),
        )?;
        if clean != 1 {
            let q: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            if q != "ok" {
                bail!("quick_check: {q}");
            }
        }
        let last: i64 = c.query_row(
            "SELECT COALESCE((SELECT v FROM meta WHERE k='last_seq'),0)",
            [],
            |r| r.get(0),
        )?;
        Ok((c, last as u64))
    };
    match attempt() {
        Ok((c, last)) => Ok((c, last, false)),
        Err(e) => {
            eprintln!("index unusable ({e}); rebuilding from journals");
            remove_index(root);
            let (c, last) = attempt()?;
            Ok((c, last, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 예전 스키마로 만든 색인도 열 때 `events_kind`가 생기고, 대기 권한 질의가 그것을 탄다.
    #[test]
    fn kind_index_is_added_to_existing_databases() {
        let root = crate::short_temp_root("jcix");
        fs::create_dir_all(root.join(".jadecode")).unwrap();
        let has_kind = |c: &Connection| -> bool {
            let n: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='events_kind'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            n == 1
        };
        {
            let old = Connection::open(index_path(&root)).unwrap();
            old.execute_batch(&SCHEMA.replace(
                "CREATE INDEX IF NOT EXISTS events_kind ON events(kind, seq);",
                "",
            ))
            .unwrap();
            assert!(!has_kind(&old));
        }
        let c = open_index(&root).unwrap();
        assert!(has_kind(&c));
        let plan: Vec<String> = c
            .prepare(&format!("EXPLAIN QUERY PLAN {PENDING_PERMS_SQL}"))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        assert!(plan.iter().any(|l| l.contains("events_kind")), "{plan:?}");
        assert!(!plan.iter().any(|l| l.contains("CORRELATED")), "{plan:?}");
        drop(c);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pending_permissions_skips_resolved_requests() {
        let root = crate::short_temp_root("jcip");
        let c = open_index(&root).unwrap();
        let row = |seq: i64, kind: &str, body: serde_json::Value| {
            let line = json!({"seq": seq, "kind": kind, "body": body}).to_string();
            c.execute(
                "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'t',?2,'j',?3)",
                rusqlite::params![seq, kind, line],
            )
            .unwrap();
        };
        row(1, "permission.requested", json!({"instance": "a"}));
        row(2, "permission.requested", json!({"instance": "b"}));
        row(3, "permission.resolved", json!({"request_seq": 2}));
        // request_seq 없는 해결 줄이 있어도 목록이 비면 안 된다(NOT IN 의 NULL).
        row(4, "permission.resolved", json!({"decision": "deny"}));
        c.execute("INSERT INTO meta(k,v) VALUES('last_seq',4)", [])
            .unwrap();
        let open = pending_permissions(&c).unwrap();
        let seqs: Vec<u64> = open.iter().filter_map(|e| e["seq"].as_u64()).collect();
        assert_eq!(seqs, vec![1]);
        drop(c);
        let _ = fs::remove_dir_all(&root);
    }

    /// 동작 고정: 문자열 `request_seq`도 정수로 읽어 요청을 닫는다(정리 질의의 CAST와 같게).
    /// "5"는 친화성만으로도 닫히지만 "4abc"는 CAST가 있어야 seq 4를 닫는다.
    #[test]
    fn pending_permissions_casts_string_request_seq() {
        let root = crate::short_temp_root("jcis");
        let c = open_index(&root).unwrap();
        let row = |seq: i64, kind: &str, body: serde_json::Value| {
            let line = json!({"seq": seq, "kind": kind, "body": body}).to_string();
            c.execute(
                "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'t',?2,'j',?3)",
                rusqlite::params![seq, kind, line],
            )
            .unwrap();
        };
        row(4, "permission.requested", json!({"instance": "a"}));
        row(5, "permission.requested", json!({"instance": "b"}));
        row(6, "permission.requested", json!({"instance": "c"}));
        row(7, "permission.resolved", json!({"request_seq": "5"}));
        row(8, "permission.resolved", json!({"request_seq": "4abc"}));
        row(9, "permission.resolved", json!({"decision": "deny"}));
        c.execute("INSERT INTO meta(k,v) VALUES('last_seq',9)", [])
            .unwrap();
        let open = pending_permissions(&c).unwrap();
        let seqs: Vec<u64> = open.iter().filter_map(|e| e["seq"].as_u64()).collect();
        assert_eq!(seqs, vec![6]);
        drop(c);
        let _ = fs::remove_dir_all(&root);
    }

    /// 오케스트레이터가 카드 워커에게 보낸 지시도 카드 미리보기의 마지막 말이 된다.
    #[test]
    fn last_chat_line_includes_bot_instructions() {
        let root = crate::short_temp_root("jclc");
        let c = open_index(&root).unwrap();
        let row = |seq: i64, kind: &str, text: &str| {
            let line = json!({"seq": seq, "kind": kind, "body": {"text": text}}).to_string();
            c.execute(
                "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'card',?2,'j',?3)",
                rusqlite::params![seq, kind, line],
            )
            .unwrap();
        };
        row(1, "instance.output", "시작");
        row(2, "msg.instruction", "README를 읽어라");
        row(3, "msg.ack", "");
        let last = last_chat_line(&c, "card").unwrap().unwrap();
        assert!(last.contains("README를 읽어라"), "{last}");
        drop(c);
        let _ = fs::remove_dir_all(&root);
    }

    /// 자동 보고(`auto: true`)는 미리보기에서 뺀다. 실시간 반영과 같은 줄을 보인다.
    #[test]
    fn last_chat_line_skips_auto_report() {
        let root = crate::short_temp_root("jcla");
        let c = open_index(&root).unwrap();
        let row = |seq: i64, kind: &str, body: serde_json::Value| {
            let line = json!({"seq": seq, "kind": kind, "body": body}).to_string();
            c.execute(
                "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,0,'card',?2,'j',?3)",
                rusqlite::params![seq, kind, line],
            )
            .unwrap();
        };
        // auto 칸이 없는 보고는 미리보기가 된다.
        row(1, "msg.report", json!({"text": "auto 없음"}));
        let last = last_chat_line(&c, "card").unwrap().unwrap();
        assert!(last.contains("auto 없음"), "{last}");
        row(2, "msg.ask", json!({"text": "어느 쪽으로 할까요"}));
        row(3, "msg.report", json!({"text": "턴 끝", "auto": true}));
        let last = last_chat_line(&c, "card").unwrap().unwrap();
        assert!(last.contains("어느 쪽으로 할까요"), "{last}");
        // 손으로 쓴 보고는 그대로 미리보기가 된다.
        row(4, "msg.report", json!({"text": "절반 했다", "auto": false}));
        let last = last_chat_line(&c, "card").unwrap().unwrap();
        assert!(last.contains("절반 했다"), "{last}");
        // 참이 아닌 auto 값은 자동 보고가 아니다(실시간 반영의 `as_bool`과 같다).
        row(5, "msg.report", json!({"text": "숫자 auto", "auto": 1}));
        let last = last_chat_line(&c, "card").unwrap().unwrap();
        assert!(last.contains("숫자 auto"), "{last}");
        drop(c);
        let _ = fs::remove_dir_all(&root);
    }
}
