//! 일지(정본) + 색인(투영) 쓰기 경로와 복구. 단일 쓰기 스레드가 이 구조체를 소유한다.
//!
//! 쓰기 순서(아키텍처 ② B2 쓰기 규칙 1):
//!   seq 부여 → 일지 덧붙이기 → fsync → 색인 커밋 → (그 뒤) 구독자 알림·RPC 승인
//! 복구(규칙 2): 색인의 `journals(path, off)`부터 일지 꼬리를 읽어 색인에 넣는다.
//!   찢긴 마지막 줄은 자르고, seq 빈틈 뒤 줄은 미승인으로 보고 `.jadecode/recovery/`로 옮긴다.
//!   색인이 깨졌으면 묻지 않고 다시 만든다.

use crate::event::{now_ms, parse_line_head, parse_line_meta, NewEvent};
use crate::index::{self, sha, CardRow};
use crate::proto::body::{self, EventBody, StageStatus};
use crate::taskmd::{card_state, read_card, with_front, CardState, TASK_MD};
use crate::topic::{card_topic, journal_for_topic};
use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fsync {
    /// 한 줄마다 fsync (테스트·아주 보수적)
    Always,
    /// 한 묶음(append 호출) 끝에 한 번
    Batch,
    /// 여러 묶음을 모아 한 번 fsync(처리량용). `batch_window`/`batch_max`를 따른다.
    BatchGroup,
    /// fsync 없음(벤치)
    Off,
}

impl std::str::FromStr for Fsync {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "always" => Fsync::Always,
            "batch" => Fsync::Batch,
            "batch-group" => Fsync::BatchGroup,
            "off" => Fsync::Off,
            _ => bail!("fsync: always|batch|batch-group|off"),
        })
    }
}

#[derive(Debug, Default, serde::Serialize)]
pub struct RecoveryStats {
    pub index_discarded: bool,
    pub index_last_seq_before: u64,
    pub journals: usize,
    pub cards: usize,
    pub tail_lines: usize,
    pub torn_lines_truncated: usize,
    pub torn_bytes: u64,
    pub gap_discarded: usize,
    /// 새로 색인할 때 본 seq 빈칸 수(지워진 일지일 수 있어 자르지 않는다).
    pub seq_holes: u64,
    /// 읽을 수 없는 완결 줄(깨진 UTF-8·JSON). `recovery/corrupt.log`에 남긴다.
    pub corrupt_lines: usize,
    pub journal_shrunk_reindexed: usize,
    pub stale_dup_skipped: usize,
    pub cards_reconciled: usize,
    pub tmp_files_removed: usize,
    pub last_seq_after: u64,
    pub ms_total: u128,
}

/// 일지 한 줄을 파싱한 것.
struct ParsedLine {
    seq: u64,
    ts: u64,
    topic: String,
    kind: String,
    line: String,
    journal: String,
    offset: u64,
}

/// 색인에 넣을 한 줄(쓰기 경로).
struct Row {
    seq: u64,
    ts: u64,
    topic: String,
    kind: String,
    journal: String,
    line: String,
    /// 이 줄을 쓴 뒤 일지 길이.
    end: u64,
}

pub struct Store {
    pub root: PathBuf,
    pub conn: Connection,
    /// 워크스페이스당 쓰기 프로세스는 하나다(B2 단일 쓰기 스레드). 다른 프로세스가 열면 여기서 막힌다.
    _lock: File,
    next_seq: u64,
    pub fsync: Fsync,
    /// 일지 상대 경로 → 현재 바이트 길이
    jlen: HashMap<String, u64>,
    files: HashMap<String, File>,
    /// 카드 상대 경로 → 서버가 마지막으로 본/쓴 상태
    known: HashMap<String, CardState>,
    pub stats_self_suppressed: u64,
    pub cas_retries: u64,
    /// BatchGroup에서 fsync를 기다리는 파일(경로).
    dirty: Vec<String>,
    /// BatchGroup에서 모인 append 횟수.
    pending_group: usize,
    /// BatchGroup: fsync 뒤에 색인에 커밋할 줄(쓰기 순서: 일지 → fsync → 색인).
    pending_rows: Vec<Row>,
    /// 예전 설정 칸. 지금은 쓰지 않는다(묶음 fsync는 호출자의 `flush_sync`가 정한다).
    pub batch_window: std::time::Duration,
    /// BatchGroup: `flush_sync` 없이 모을 최대 append 횟수(넘으면 스스로 fsync).
    pub batch_max: usize,
    /// 되돌리기마저 실패했다. 일지 상태를 믿을 수 없으니 더 쓰지 않는다(재시작해야 한다).
    poisoned: bool,
    /// `close`를 이미 했다(Drop에서 다시 하지 않는다).
    closed: bool,
}

impl Store {
    /// 시작 경로 = 복구 경로.
    pub fn open(root: &Path, fsync: Fsync) -> Result<(Store, RecoveryStats, Vec<NewEvent>)> {
        let t0 = Instant::now();
        let mut st = RecoveryStats::default();
        let lock = acquire_writer_lock(root)?;
        let (mut conn, index_last, discarded) = index::open_or_rebuild(root)?;
        st.index_discarded = discarded;
        st.index_last_seq_before = index_last;

        let mut known_off: HashMap<String, u64> = HashMap::new();
        {
            let mut s = conn.prepare("SELECT path, off FROM journals")?;
            for r in s.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
            })? {
                let (p, o) = r?;
                known_off.insert(p, o);
            }
        }
        let layout = index::scan_layout(root)?;
        st.journals = layout.journals.len();
        st.cards = layout.cards.len();

        // 색인이 비었으면(지웠거나 버림) 일지 전체를 처음부터 읽는다. 이때는 빈틈을 미승인으로 볼 수 없다.
        let fresh = index_last == 0 && known_off.is_empty();

        // 1) 일지 꼬리 읽기 + 찢긴 줄 자르기
        let mut tails: Vec<ParsedLine> = vec![];
        let mut jlen: HashMap<String, u64> = HashMap::new();
        let mut reindex: Vec<String> = vec![];
        for j in &layout.journals {
            let path = root.join(j);
            let mut f = OpenOptions::new().read(true).write(true).open(&path)?;
            let len = f.metadata()?.len();
            let mut off = *known_off.get(j).unwrap_or(&0);
            if len < off {
                // 일지가 색인이 아는 것보다 짧다 = 바깥에서 줄었다. 그 일지를 처음부터 다시 색인한다.
                st.journal_shrunk_reindexed += 1;
                reindex.push(j.clone());
                off = 0;
            }
            if len == off {
                jlen.insert(j.clone(), len);
                continue;
            }
            f.seek(SeekFrom::Start(off))?;
            let mut buf = Vec::with_capacity((len - off) as usize);
            f.read_to_end(&mut buf)?;
            let complete = buf
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(0);
            if complete < buf.len() {
                st.torn_lines_truncated += 1;
                st.torn_bytes += (buf.len() - complete) as u64;
                save_recovery(root, j, &buf[complete..], "torn")?;
                f.set_len(off + complete as u64)?;
                f.sync_data()?;
            }
            // 색인이 믿을 만하고 처음부터 다시 읽는 일지가 아니면, 꼬리 줄은 전부 미승인이다.
            let trusted_tail = !fresh && !reindex.contains(j);
            let mut pos = off;
            let mut end = off + complete as u64;
            for chunk in buf[..complete].split_inclusive(|&b| b == b'\n') {
                let raw = &chunk[..chunk.len() - 1];
                if raw.is_empty() {
                    pos += 1;
                    continue;
                }
                let meta = std::str::from_utf8(raw)
                    .ok()
                    .and_then(|s| parse_line_meta(s).ok().map(|m| (s, m)));
                let Some((line, m)) = meta else {
                    // 읽을 수 없는 완결 줄(NUL로 늘어난 꼬리·손 편집 등). 서버는 그래도 뜬다.
                    st.corrupt_lines += 1;
                    if trusted_tail {
                        // 미승인 꼬리 안이다: 빈틈처럼 여기서부터 따로 남기고 자른다.
                        let rest = &buf[(pos - off) as usize..complete];
                        save_recovery(root, j, rest, "corrupt")?;
                        f.set_len(pos)?;
                        f.sync_data()?;
                        end = pos;
                        break;
                    }
                    // 승인된 기록 가운데일 수 있다: 자르지 않고 건너뛴다(사본만 남긴다).
                    save_recovery(root, j, raw, "corrupt")?;
                    pos += chunk.len() as u64;
                    continue;
                };
                tails.push(ParsedLine {
                    seq: m.seq,
                    ts: m.ts,
                    topic: m.topic,
                    kind: m.kind,
                    line: line.to_string(),
                    journal: j.clone(),
                    offset: pos,
                });
                pos += chunk.len() as u64;
            }
            jlen.insert(j.clone(), end);
        }
        st.tail_lines = tails.len();
        tails.sort_by_key(|t| t.seq);

        // 2) seq 이어 붙이기. 색인이 이미 가진 seq(재색인)와 빈틈 뒤(미승인)를 가른다.
        if fresh {
            // 빈 색인을 채울 때는 WAL에 거대한 트랜잭션을 쌓지 않는다. 죽으면 지우고 다시 만들면 된다.
            conn.pragma_update(None, "journal_mode", "OFF")?;
            conn.pragma_update(None, "synchronous", "OFF")?;
        }
        let tx = conn.transaction()?;
        for j in &reindex {
            tx.execute("DELETE FROM events WHERE journal=?1", [j])?;
        }
        let mut have_upto = index_last;
        let mut accepted: Vec<&ParsedLine> = vec![];
        let mut discard_from: BTreeMap<String, u64> = BTreeMap::new();
        let mut gap = false;
        for t in &tails {
            if fresh {
                // 새 색인: 빈틈은 지워지거나 옮겨진 일지일 수 있다. 정본은 자르지 않고 다 받는다.
                if t.seq <= have_upto {
                    st.stale_dup_skipped += 1;
                    continue;
                }
                st.seq_holes += t.seq - have_upto - 1;
                have_upto = t.seq;
                accepted.push(t);
                continue;
            }
            if gap {
                st.gap_discarded += 1;
                discard_from.entry(t.journal.clone()).or_insert(t.offset);
                continue;
            }
            if t.seq <= have_upto {
                if reindex.contains(&t.journal) {
                    accepted.push(t);
                } else {
                    st.stale_dup_skipped += 1;
                }
                continue;
            }
            if t.seq == have_upto + 1 {
                have_upto = t.seq;
                accepted.push(t);
            } else {
                gap = true;
                st.gap_discarded += 1;
                discard_from.entry(t.journal.clone()).or_insert(t.offset);
            }
        }
        for (j, off) in &discard_from {
            // 빈틈 뒤 줄은 색인 커밋 전이라 아직 승인·발송되지 않았다. 따로 남기고 자른다.
            let path = root.join(j);
            let mut f = OpenOptions::new().read(true).write(true).open(&path)?;
            f.seek(SeekFrom::Start(*off))?;
            let mut rest = vec![];
            f.read_to_end(&mut rest)?;
            save_recovery(root, j, &rest, "gap")?;
            f.set_len(*off)?;
            f.sync_data()?;
            jlen.insert(j.clone(), *off);
        }
        {
            let mut ins = tx.prepare(
                "INSERT OR REPLACE INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for t in &accepted {
                ins.execute(params![
                    t.seq as i64,
                    t.ts as i64,
                    t.topic,
                    t.kind,
                    t.journal,
                    t.line
                ])?;
            }
            let mut up = tx.prepare(
                "INSERT INTO journals(path,off,last_seq) VALUES(?1,?2,?3)
                 ON CONFLICT(path) DO UPDATE SET off=excluded.off, last_seq=MAX(last_seq, excluded.last_seq)",
            )?;
            let mut lastj: HashMap<&str, u64> = HashMap::new();
            for t in &accepted {
                lastj.insert(t.journal.as_str(), t.seq);
            }
            for (j, len) in &jlen {
                up.execute(params![
                    j,
                    *len as i64,
                    *lastj.get(j.as_str()).unwrap_or(&0) as i64
                ])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta(k,v) VALUES('last_seq',?1)",
                [have_upto as i64],
            )?;
            // 열려 있는 동안은 '깨끗하지 않음'. 정상 종료(Drop)에서 1로 돌린다.
            tx.execute("INSERT OR REPLACE INTO meta(k,v) VALUES('clean',0)", [])?;
        }
        tx.commit()?;
        if fresh {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }

        // 3) task.md 투영 맞추기 — 서버가 꺼진 동안의 변경은 파일이 정본이다.
        let mut known = HashMap::new();
        let mut reconcile_events = vec![];
        {
            let mut prev: HashMap<String, CardRow> = HashMap::new();
            for r in index::card_rows(&conn)? {
                prev.insert(r.path.clone(), r);
            }
            let tx = conn.transaction()?;
            {
                let mut up = tx.prepare(
                    "INSERT OR REPLACE INTO cards(path,id,title,project,stage,status,file_hash,id_hash,body_hash)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                )?;
                for c in &layout.cards {
                    let tmp = root.join(c).join(".task.md.jadecode-tmp");
                    if tmp.exists() {
                        let _ = fs::remove_file(&tmp);
                        st.tmp_files_removed += 1;
                    }
                    let cs = match read_card(root, c) {
                        Ok(x) => x,
                        Err(e) => {
                            eprintln!("skip {c}/task.md: {e}");
                            continue;
                        }
                    };
                    let row = part_row(c, &cs);
                    match prev.get(c) {
                        Some(old) if old.file_hash == row.file_hash => {}
                        other => {
                            up.execute(params![
                                row.path,
                                row.id,
                                row.title,
                                row.project,
                                row.stage,
                                row.status,
                                row.file_hash,
                                row.id_hash,
                                row.body_hash
                            ])?;
                            if let Some(old) = other {
                                st.cards_reconciled += 1;
                                reconcile_events.push(NewEvent::typed(
                                    card_topic(c),
                                    &body::CardReconciled {
                                        source: "recovery".into(),
                                        prev_hash: old.file_hash.clone(),
                                        hash: row.file_hash.clone(),
                                        prev: StageStatus {
                                            stage: old.stage.clone(),
                                            status: old.status.clone(),
                                        },
                                        now: StageStatus {
                                            stage: row.stage.clone(),
                                            status: row.status.clone(),
                                        },
                                    },
                                ));
                            }
                        }
                    }
                    known.insert(c.clone(), cs);
                }
            }
            tx.commit()?;
        }
        st.last_seq_after = have_upto;
        st.ms_total = t0.elapsed().as_millis();
        Ok((
            Store {
                root: root.to_path_buf(),
                conn,
                _lock: lock,
                next_seq: have_upto + 1,
                fsync,
                jlen,
                files: HashMap::new(),
                known,
                stats_self_suppressed: 0,
                cas_retries: 0,
                dirty: vec![],
                pending_group: 0,
                pending_rows: vec![],
                batch_window: std::time::Duration::from_millis(20),
                batch_max: 256,
                poisoned: false,
                closed: false,
            },
            st,
            reconcile_events,
        ))
    }

    pub fn last_seq(&self) -> u64 {
        self.next_seq - 1
    }

    pub fn known_card(&self, rel: &str) -> Option<&CardState> {
        self.known.get(rel)
    }

    /// BatchGroup에서 모아 둔 줄을 확정한다: 일지 fsync → 색인 커밋.
    /// 쓰기 스레드는 묶음마다 이걸 부른 뒤에만 seq를 승인·알린다. 다른 모드에서는 할 일이 없다.
    /// 실패하면 일지 상태를 믿을 수 없으니 저장소를 멈춘다(이후 쓰기는 모두 실패, 재시작이 복구한다).
    pub fn flush_sync(&mut self) -> Result<()> {
        self.check_poisoned()?;
        let r = self.sync_and_commit();
        if r.is_err() {
            self.poisoned = true;
        }
        r
    }

    /// 확정 안 된(fsync·색인 커밋 전) 줄이 있는지.
    pub fn has_pending(&self) -> bool {
        !self.dirty.is_empty() || !self.pending_rows.is_empty()
    }

    /// 실패하면 모인 줄을 그대로 남긴다(`has_pending`이 참으로 남아 호출자가 승인하지 않는다).
    fn sync_and_commit(&mut self) -> Result<()> {
        let paths: Vec<String> = std::mem::take(&mut self.dirty);
        for j in &paths {
            if let Err(e) = self.file(j).and_then(|f| Ok(f.sync_data()?)) {
                self.dirty = paths;
                return Err(e);
            }
        }
        let rows = std::mem::take(&mut self.pending_rows);
        if let Err(e) = self.commit_rows(&rows) {
            self.pending_rows = rows;
            return Err(e);
        }
        self.pending_group = 0;
        Ok(())
    }

    fn check_poisoned(&self) -> Result<()> {
        if self.poisoned {
            bail!("store stopped after a failed journal write; restart the server to recover");
        }
        Ok(())
    }

    fn file(&mut self, j: &str) -> Result<&mut File> {
        if !self.files.contains_key(j) {
            if self.files.len() > 256 {
                self.files.clear();
            }
            let p = self.root.join(j);
            if let Some(d) = p.parent() {
                if !d.exists() {
                    fs::create_dir_all(d)?;
                    if let Some(dd) = d.parent() {
                        fsync_dir(dd)?;
                    }
                }
            }
            let existed = p.exists();
            let f = OpenOptions::new().create(true).append(true).open(&p)?;
            if !existed {
                // 새 일지: 디렉터리 항목까지 내려야 fsync한 줄이 살아남는다.
                if let Some(d) = p.parent() {
                    fsync_dir(d)?;
                }
            }
            self.files.insert(j.to_string(), f);
        }
        Ok(self.files.get_mut(j).unwrap())
    }

    /// 색인 커밋(쓰기 순서의 마지막 단계).
    fn commit_rows(&mut self, rows: &[Row]) -> Result<()> {
        let Some(last) = rows.last() else {
            return Ok(());
        };
        let tx = self.conn.transaction()?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO events(seq,ts,topic,kind,journal,line) VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            let mut up = tx.prepare_cached(
                "INSERT INTO journals(path,off,last_seq) VALUES(?1,?2,?3)
                 ON CONFLICT(path) DO UPDATE SET off=excluded.off, last_seq=excluded.last_seq",
            )?;
            for r in rows {
                ins.execute(params![
                    r.seq as i64,
                    r.ts as i64,
                    r.topic,
                    r.kind,
                    r.journal,
                    r.line
                ])?;
                up.execute(params![r.journal, r.end as i64, r.seq as i64])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta(k,v) VALUES('last_seq',?1)",
                [last.seq as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 실패한 묶음을 지운다: 건드린 일지를 쓰기 전 길이로 자른다.
    /// 자르기마저 실패하면 저장소를 멈춘다(다음 줄이 조각 뒤에 붙어 일지가 깨지지 않게).
    fn rollback(&mut self, pre: &[(String, u64)]) {
        for (j, len) in pre {
            self.files.remove(j);
            let r = (|| -> Result<()> {
                let f = OpenOptions::new().write(true).open(self.root.join(j))?;
                f.set_len(*len)?;
                f.sync_data()?;
                Ok(())
            })();
            match r {
                Ok(()) => {
                    self.jlen.insert(j.clone(), *len);
                }
                Err(e) => {
                    eprintln!("rollback {j}: {e}");
                    self.poisoned = true;
                }
            }
        }
    }

    /// 묶음 쓰기. 돌려준 seq는 일지에 fsync되고 색인에 커밋된 것이다 = 승인 가능.
    /// 예외: `Fsync::BatchGroup`에서는 `flush_sync`가 성공한 뒤에야 승인 가능하다.
    /// 실패하면 묶음 전체가 없던 일이 된다(일지를 쓰기 전 길이로 되돌린다).
    pub fn append(&mut self, evs: Vec<NewEvent>) -> Result<Vec<u64>> {
        self.append_slice(&evs)
    }

    /// `append`와 같다. 실패한 묶음을 요청별로 다시 넣을 수 있게 빌려 받는다.
    pub fn append_slice(&mut self, evs: &[NewEvent]) -> Result<Vec<u64>> {
        self.check_poisoned()?;
        if evs.is_empty() {
            return Ok(vec![]);
        }
        // 1) 파일을 건드리기 전에 주제 검사와 직렬화를 끝낸다(나쁜 주제 하나가 반쯤 쓴 묶음을 남기지 않게).
        let ts = now_ms();
        let mut rows: Vec<Row> = Vec::with_capacity(evs.len());
        for (i, e) in evs.iter().enumerate() {
            let seq = self.next_seq + i as u64;
            let journal = journal_for_topic(&e.topic)?;
            let line = serde_json::to_string(&serde_json::json!({
                "seq": seq, "ts": ts, "topic": e.topic, "kind": e.kind, "body": e.body
            }))?;
            rows.push(Row {
                seq,
                ts,
                topic: e.topic.clone(),
                kind: e.kind.clone(),
                journal,
                line,
                end: 0,
            });
        }
        // 2) 쓰기 전 일지 길이를 기억한다(되돌리기용).
        let mut pre: Vec<(String, u64)> = vec![];
        for r in &rows {
            if pre.iter().any(|(j, _)| j == &r.journal) {
                continue;
            }
            let len = match self.jlen.get(&r.journal) {
                Some(l) => *l,
                None => {
                    let f = self.file(&r.journal)?;
                    let l = f.metadata()?.len();
                    self.jlen.insert(r.journal.clone(), l);
                    l
                }
            };
            pre.push((r.journal.clone(), len));
        }
        // 3) 일지 덧붙이기 → fsync → (BatchGroup이 아니면) 색인 커밋. 어디서든 실패하면 되돌린다.
        if let Err(e) = self.write_rows(&mut rows, &pre) {
            self.rollback(&pre);
            return Err(e);
        }
        let out: Vec<u64> = rows.iter().map(|r| r.seq).collect();
        self.next_seq += rows.len() as u64;
        if self.fsync == Fsync::BatchGroup {
            // fsync와 색인 커밋은 호출자의 flush_sync에서 한꺼번에 한다(그 뒤에 승인한다).
            for (j, _) in &pre {
                if !self.dirty.contains(j) {
                    self.dirty.push(j.clone());
                }
            }
            self.pending_rows.extend(rows);
            self.pending_group += 1;
            if self.pending_group >= self.batch_max {
                self.flush_sync()?;
            }
        }
        Ok(out)
    }

    /// `append`의 I/O 부분. 실패하면 호출자가 되돌린다.
    fn write_rows(&mut self, rows: &mut [Row], touched: &[(String, u64)]) -> Result<()> {
        let fsync = self.fsync;
        for r in rows.iter_mut() {
            let mut line = std::mem::take(&mut r.line);
            line.push('\n');
            let f = self.file(&r.journal)?;
            let w = f.write_all(line.as_bytes());
            let w = w.and_then(|_| {
                if fsync == Fsync::Always {
                    f.sync_data()
                } else {
                    Ok(())
                }
            });
            line.pop();
            r.line = line;
            w?;
            let len = self.jlen.entry(r.journal.clone()).or_insert(0);
            *len += r.line.len() as u64 + 1;
            r.end = *len;
        }
        if fsync == Fsync::Batch {
            // 묶음 안에서 건드린 일지만 fsync한다. 카드 1,000개 워크스페이스에서는 묶음마다
            // 서로 다른 일지가 나오므로, 이건 사실상 "이벤트 1건 = fsync 1회"다.
            // 처리량이 필요하면 BatchGroup을 쓴다(묶음을 여러 개 모아 한 번에 fsync).
            for (j, _) in touched {
                self.file(j)?.sync_data()?;
            }
        }
        if fsync != Fsync::BatchGroup {
            self.commit_rows(rows)?;
        }
        Ok(())
    }

    /// 서버 소유 칸(앞머리 `jadecode:`) 쓰기. 먼저 바깥 편집이 있었는지 보고 그 사건을 남긴다.
    pub fn set_front(
        &mut self,
        card: &str,
        f: &crate::taskmd::Front,
        kind: &str,
        body: serde_json::Value,
    ) -> Result<Vec<u64>> {
        self.edit_front(card, |_| {
            Ok(Some((f.clone(), kind.to_string(), body.clone())))
        })
    }

    /// `set_front`의 정해진 모양 판: 사건 종류는 본문 타입이 정한다(`card.status_changed` 등).
    pub fn set_front_typed<B: EventBody>(
        &mut self,
        card: &str,
        f: &crate::taskmd::Front,
        body: &B,
    ) -> Result<Vec<u64>> {
        let v = serde_json::to_value(body)?;
        self.set_front(card, f, B::KIND, v)
    }

    /// 앞머리 읽기-고치기-쓰기를 쓰기 스레드 안에서 한 번에 한다.
    /// `edit`는 지금 파일의 앞머리(읽을 수 없으면 None)를 받아 (새 앞머리, 사건 종류, 사건 본문)을 돌려준다.
    /// None을 돌려주면 쓰지 않는다. 밖에서 미리 읽은 앞머리를 쓰면 동시 변경이 서로를 덮는다.
    pub fn edit_front<F>(&mut self, card: &str, mut edit: F) -> Result<Vec<u64>>
    where
        F: FnMut(
            Option<&crate::taskmd::Front>,
        ) -> Result<Option<(crate::taskmd::Front, String, serde_json::Value)>>,
    {
        let path = self.root.join(card).join(TASK_MD);
        let mut seqs = vec![];
        for _attempt in 0..20 {
            seqs.extend(self.check_card(card, "pre-write")?);
            let content = fs::read_to_string(&path)?;
            let based = sha(content.as_bytes());
            let cur = card_state(&content).ok().map(|c| c.front);
            let Some((f, kind, body)) = edit(cur.as_ref())? else {
                return Ok(seqs);
            };
            let new = with_front(&content, &f)?;
            let cs = card_state(&new)?;
            if !write_cas(&path, &based, new.as_bytes())? {
                self.cas_retries += 1;
                continue;
            }
            self.known.insert(card.to_string(), cs.clone());
            seqs.extend(self.append(vec![NewEvent::new(card_topic(card), kind, body)])?);
            self.upsert_card(card, &cs)?;
            return Ok(seqs);
        }
        bail!("set_front: file keeps changing")
    }

    fn upsert_card(&self, card: &str, cs: &CardState) -> Result<()> {
        let row = part_row(card, cs);
        self.conn.execute(
            "INSERT OR REPLACE INTO cards(path,id,title,project,stage,status,file_hash,id_hash,body_hash)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                row.path, row.id, row.title, row.project, row.stage, row.status, row.file_hash,
                row.id_hash, row.body_hash
            ],
        )?;
        Ok(())
    }

    /// 새로 만든 카드를 색인·known에 등록한다(사건은 만들지 않는다 — card.created가 따로 있다).
    pub fn register_card(&mut self, card: &str) -> Result<()> {
        let cs = read_card(&self.root, card)?;
        self.known.insert(card.to_string(), cs.clone());
        self.upsert_card(card, &cs)
    }

    /// 감시가 알린(또는 쓰기 전에 확인하는) `task.md` 변화 처리. 쓰기 스레드에서만 부른다.
    pub fn check_card(&mut self, card: &str, source: &str) -> Result<Vec<u64>> {
        let path = self.root.join(card).join(TASK_MD);
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]), // 이름 바꾸기 도중
            Err(e) => return Err(e.into()),
        };
        let prev = self.known.get(card).cloned();
        let h = sha(content.as_bytes());
        if let Some(p) = &prev {
            if p.file_hash == h {
                if source == "watch" {
                    self.stats_self_suppressed += 1;
                }
                return Ok(vec![]);
            }
        }
        let cs = match card_state(&content) {
            Ok(c) => c,
            Err(e) => {
                // 반쯤 쓴 파일이거나 앞머리가 깨짐. 다음 알림에서 다시 본다. 사건은 남긴다.
                let why = e.downcast_ref::<crate::taskmd::FrontError>();
                let at = why.and_then(|w| w.location());
                let seqs = self.append(vec![NewEvent::typed(
                    card_topic(card),
                    &body::CardFileInvalid {
                        hash: h.clone(),
                        error: e.to_string(),
                        source: source.into(),
                        code: why.map(|w| w.code().to_string()),
                        line: at.map(|a| a.0),
                        column: at.map(|a| a.1),
                    },
                )])?;
                let mut k = prev.unwrap_or_default();
                k.file_hash = h;
                self.known.insert(card.to_string(), k);
                return Ok(seqs);
            }
        };
        let mut evs = vec![];
        let jc_changed = prev
            .as_ref()
            .map(|p| p.id_hash != cs.id_hash)
            .unwrap_or(false);
        let body_changed = prev
            .as_ref()
            .map(|p| p.body_hash != cs.body_hash)
            .unwrap_or(true);
        if body_changed {
            evs.push(NewEvent::typed(
                card_topic(card),
                &body::CardFileChanged {
                    prev_hash: prev.as_ref().map(|p| p.file_hash.clone()),
                    hash: h.clone(),
                    source: source.into(),
                },
            ));
        }
        let mut final_cs = cs.clone();
        if jc_changed {
            let p = prev.as_ref().unwrap();
            // 서버 소유 칸을 바깥에서 바꿈 → 거절하고 되돌린다(종료 조건 검사 전).
            let restored = with_front(&content, &p.front)?;
            final_cs = card_state(&restored)?;
            if !write_cas(&path, &h, restored.as_bytes())? {
                // 되돌리는 사이 또 바뀜: 이번 내용의 사건만 남기고 다음 확인에서 다시 본다.
                self.cas_retries += 1;
                let mut k = p.clone();
                k.file_hash = h.clone();
                k.body_hash = cs.body_hash.clone();
                self.known.insert(card.to_string(), k);
                if evs.is_empty() {
                    return Ok(vec![]);
                }
                let seqs = self.append(evs)?;
                self.upsert_card(card, &final_cs)?;
                let more = self.check_card(card, source)?;
                return Ok([seqs, more].concat());
            }
            self.known.insert(card.to_string(), final_cs.clone());
            evs.push(NewEvent::typed(
                card_topic(card),
                &body::CardStateChangeRejected {
                    attempted: StageStatus {
                        stage: cs.stage().into(),
                        status: cs.status().into(),
                    },
                    kept: StageStatus {
                        stage: p.stage().into(),
                        status: p.status().into(),
                    },
                    source: source.into(),
                },
            ));
        } else {
            self.known.insert(card.to_string(), final_cs.clone());
        }
        if evs.is_empty() {
            return Ok(vec![]);
        }
        let seqs = self.append(evs)?;
        self.upsert_card(card, &final_cs)?;
        Ok(seqs)
    }
}

impl Store {
    /// 정상 종료: 모아 둔 줄을 확정하고 '깨끗함'(clean=1)을 남긴다(다음 시작은 quick_check를 건너뛴다).
    /// 서버는 종료 신호를 받으면 쓰기 스레드에서 이걸 부른다. 실패하면 clean은 0으로 남는다.
    pub fn close(mut self) -> Result<()> {
        self.close_inner()
    }

    fn close_inner(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        self.check_poisoned()?;
        if self.has_pending() {
            self.flush_sync()?;
        }
        self.conn
            .execute("INSERT OR REPLACE INTO meta(k,v) VALUES('clean',1)", [])?;
        Ok(())
    }
}

impl Drop for Store {
    /// `close`를 부르지 않고 버려도 같은 일을 한다.
    fn drop(&mut self) {
        let poisoned = self.poisoned;
        if let Err(e) = self.close_inner() {
            if !poisoned {
                eprintln!("store close: {e}");
            }
        }
    }
}

/// 디렉터리 fsync: 새로 만든 파일·폴더의 항목을 내린다.
fn fsync_dir(d: &Path) -> Result<()> {
    File::open(d)?.sync_all()?;
    Ok(())
}

/// 다른 프로세스(보통 다른 서버)가 쓰기 잠금을 잡고 있다. 부르는 쪽이 `downcast_ref`로 가린다
/// (같은 워크스페이스의 두 번째 서버는 이 오류로 깨끗이 물러난다).
#[derive(Debug)]
pub struct WriterLocked {
    pub lock: PathBuf,
}

impl std::fmt::Display for WriterLocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "workspace is already open for writing by another process ({}). 서버가 돌고 있으면 RPC를 써라: jadecode rpc …",
            self.lock.display()
        )
    }
}

impl std::error::Error for WriterLocked {}

/// 워크스페이스 쓰기 잠금. 서버가 살아 있는 동안 CLI가 직접 쓰면 seq가 어긋난다
/// (두 프로세스가 각자 `next_seq`를 들고 색인에 쓰면 `UNIQUE constraint failed: events.seq`).
pub fn acquire_writer_lock(root: &Path) -> Result<File> {
    use std::os::unix::io::AsRawFd;
    let dir = root.join(".jadecode");
    fs::create_dir_all(&dir)?;
    let p = dir.join("writer.lock");
    // 잠금 파일은 비우면 안 된다(다른 프로세스가 잡고 있을 수 있다). truncate 하지 않는다.
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&p)?;
    // 잠깐 기다렸다 다시 잡는다. 같은 프로세스가 방금 놓은 잠금도, 그 사이 fork된 자식 프로세스가
    // exec 전까지 파일 설명자를 들고 있으면 잠시 잡힌 것으로 보인다(macOS CI에서 실제로 났다).
    let mut tries = 0;
    let r = loop {
        let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        let busy =
            r != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK);
        if !busy || tries >= 40 {
            break r;
        }
        tries += 1;
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    if r != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(WriterLocked { lock: p }.into());
        }
        return Err(anyhow!("flock: {e}"));
    }
    Ok(f)
}

fn part_row(rel: &str, cs: &CardState) -> CardRow {
    CardRow {
        path: rel.to_string(),
        id: cs.front.id.clone(),
        title: cs.front.title.clone(),
        project: cs.front.project.clone(),
        stage: cs.front.stage.clone(),
        status: cs.front.status.clone(),
        file_hash: cs.file_hash.clone(),
        id_hash: cs.id_hash.clone(),
        body_hash: cs.body_hash.clone(),
    }
}

/// 비교 후 교체: tmp를 다 쓰고 fsync한 뒤, `task.md`가 아직 `based`인지 보고 그때만 맞바꾼다.
/// 맞바꾸기(`RENAME_EXCHANGE`)를 쓰므로 밀려난 내용을 사후에도 확인할 수 있다.
/// 그냥 tmp + rename은 동시 편집에서 에이전트 편집을 잃었다(S5 4).
pub fn write_cas(path: &Path, based: &str, data: &[u8]) -> Result<bool> {
    let tmp = path.with_file_name(".task.md.jadecode-tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_data()?;
    }
    let cur = fs::read(path).unwrap_or_default();
    if sha(&cur) != based {
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    // 바꾼 이름(디렉터리 항목)까지 내려야 전원이 나가도 새 내용이 남는다.
    let sync_dir = || match path.parent() {
        Some(d) => fsync_dir(d),
        None => Ok(()),
    };
    if !exchange(&tmp, path)? {
        fs::rename(&tmp, path)?;
        sync_dir()?;
        return Ok(true);
    }
    let displaced = fs::read(&tmp)?;
    if sha(&displaced) == based {
        let _ = fs::remove_file(&tmp);
        sync_dir()?;
        return Ok(true);
    }
    // 확인과 맞바꾸기 사이에 누가 썼다 → 그 내용을 되돌려 놓고 실패로 알린다.
    let _ = exchange(&tmp, path)?;
    let _ = fs::remove_file(&tmp);
    Ok(false)
}

/// Linux `renameat2(RENAME_EXCHANGE)`, macOS `renamex_np(RENAME_SWAP)`.
/// 지원하지 않으면 `Ok(false)`(호출자가 rename으로 물러난다).
#[cfg(target_os = "linux")]
fn exchange(a: &Path, b: &Path) -> Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let ca = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let cb = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            ca.as_ptr(),
            libc::AT_FDCWD,
            cb.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if r == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP) => Ok(false),
        _ => Err(anyhow!("renameat2: {e}")),
    }
}

#[cfg(target_vendor = "apple")]
fn exchange(a: &Path, b: &Path) -> Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let ca = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let cb = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    let r = unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) };
    if r == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP) => Ok(false),
        _ => Err(anyhow!("renamex_np: {e}")),
    }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
fn exchange(_a: &Path, _b: &Path) -> Result<bool> {
    Ok(false)
}

fn save_recovery(root: &Path, j: &str, bytes: &[u8], why: &str) -> Result<()> {
    let d = root.join(".jadecode/recovery");
    fs::create_dir_all(&d)?;
    let p = d.join(format!("{why}.log"));
    let existed = p.exists();
    // 복구 기록은 덧붙이기만 한다(open_options: create + append).
    let mut f = OpenOptions::new().create(true).append(true).open(&p)?;
    writeln!(f, "# {} {} {} bytes", now_ms(), j, bytes.len())?;
    f.write_all(bytes)?;
    writeln!(f)?;
    // 호출자가 곧 일지를 자른다. 사본이 먼저 디스크에 있어야 한다.
    f.sync_data()?;
    if !existed {
        fsync_dir(&d)?;
    }
    Ok(())
}

// ---------- 전수 검사 ----------

#[derive(Debug, Default, serde::Serialize)]
pub struct CheckReport {
    pub journal_events: usize,
    pub index_events: usize,
    /// 일지에 있는 최고 seq(색인 끝 뒤 꼬리 포함).
    pub last_seq: u64,
    /// 색인 최고 seq. 일지는 이 seq까지만 대조한다.
    pub index_last_seq: u64,
    pub seq_gaps: usize,
    pub seq_dups: usize,
    pub missing_in_index: usize,
    pub extra_in_index: usize,
    pub line_mismatch: usize,
    pub journal_offset_mismatch: usize,
    pub card_projection_mismatch: usize,
    /// 색인 끝 뒤에 있는 일지 줄(쓰는 중이거나 다음 시작 때 복구할 꼬리).
    /// 서버가 돌 때만 오류가 아니다(`writer_live`).
    pub unindexed_tail: usize,
    /// 다시 볼 때마다 바뀌어 맞는지 가리지 못한 카드(쓰는 중). 서버가 돌 때만 센다.
    pub cards_in_flight: usize,
    /// 검사하는 동안 쓰기 잠금을 다른 프로세스가 쥐고 있었다(서버가 돈다).
    /// 아니면 쓰는 쪽이 없으니 `unindexed_tail`도 오류다(색인이 커밋을 잃었거나 복구 전).
    pub writer_live: bool,
    pub ok: bool,
}

/// 쓰기 잠금을 지금 누가 쥐고 있는지 한 번만 본다(기다리지 않는다).
/// 잡히면 바로 놓는다. 막 뜨는 서버는 잠금을 잠깐 기다리므로 방해하지 않는다.
fn writer_lock_held(root: &Path) -> bool {
    use std::os::unix::io::AsRawFd;
    let p = root.join(".jadecode").join("writer.lock");
    // 잠금 파일이 없으면 쓰는 프로세스가 연 적도 없다.
    let Ok(f) = OpenOptions::new().read(true).write(true).open(&p) else {
        return false;
    };
    let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    r != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
}

/// 일지를 처음부터 따로 읽어 색인과 줄 단위로 대조한다.
///
/// 서버가 쓰는 중이어도 맞게 본다. 쓰기 순서가 일지 → fsync → 색인이라 일지는 색인보다 늦지 않다.
/// 그래서 색인을 한 읽기 트랜잭션으로 먼저 찍고(최고 seq = hw), 그 뒤 일지를 읽어
/// hw 이하만 엄격히 대조한다. 색인 끝(`journals.off`) 뒤의 hw 초과 줄은 `unindexed_tail`로만 센다.
/// 쓰기 잠금이 검사 처음과 끝에 모두 비어 있으면 쓰는 쪽이 없으니 그 꼬리도 오류로 보고,
/// 카드도 다시 보지 않는다(예전처럼 엄격하게 본다).
pub fn full_check(root: &Path) -> Result<CheckReport> {
    let mut r = CheckReport::default();
    let mut live = writer_lock_held(root);
    let mut conn = index::open_index(root)?;
    // (카드, 마지막으로 본 모습, 그 앞과 달랐는지)
    let mut card_suspects: Vec<(String, Option<CardLook>, bool)> = vec![];
    {
        // 트랜잭션 안의 첫 읽기가 스냅숏을 정한다. 끝날 때까지 같은 색인을 본다.
        let tx = conn.transaction()?;
        let hw = tx.query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |x| {
            x.get::<_, i64>(0)
        })? as u64;
        let offs: HashMap<String, u64> = {
            let mut st = tx.prepare("SELECT path, off FROM journals")?;
            let rows = st.query_map([], |x| {
                Ok((x.get::<_, String>(0)?, x.get::<_, i64>(1)? as u64))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let layout = index::scan_layout(root)?;
        let mut jmap: HashMap<u64, (String, String)> = HashMap::new();
        for j in &layout.journals {
            let text = fs::read(root.join(j))?;
            let off = offs.get(j).copied().unwrap_or(0);
            check_journal(&mut r, &mut jmap, j, &text, off, hw);
        }
        r.journal_events = jmap.len();
        r.index_last_seq = hw;
        for s in 1..=hw {
            if !jmap.contains_key(&s) {
                r.seq_gaps += 1;
            }
        }
        let mut have = std::collections::HashSet::new();
        let mut s = tx.prepare("SELECT seq, journal, line FROM events")?;
        for row in s.query_map([], |x| {
            Ok((
                x.get::<_, i64>(0)? as u64,
                x.get::<_, String>(1)?,
                x.get::<_, String>(2)?,
            ))
        })? {
            let (seq, j, line) = row?;
            r.index_events += 1;
            have.insert(seq);
            match jmap.get(&seq) {
                None => r.extra_in_index += 1,
                Some((jj, l)) => {
                    if *jj != j || *l != line {
                        r.line_mismatch += 1;
                    }
                }
            }
        }
        drop(s);
        for k in jmap.keys() {
            if !have.contains(k) {
                r.missing_in_index += 1;
            }
        }
        for c in &layout.cards {
            match look_card(&tx, root, c) {
                Ok(l) if l.ok => {}
                l => card_suspects.push((c.clone(), l.ok(), true)),
            }
        }
    }
    // 카드 파일 쓰기와 색인의 카드 줄 갱신은 한 번에 일어나지 않는다(바깥 편집은 감시가 조금 늦게 본다).
    // 어긋난 카드만 잠깐씩 기다리며 다시 본다. 마지막 두 번이 똑같이 어긋나면 진짜 어긋남,
    // 그 사이에도 파일이나 카드 줄이 바뀌고 있으면 쓰는 중으로만 센다.
    // 카드 주제에 사건이 늘어나는 것만으로는 쓰는 중으로 보지 않는다(낡은 카드 줄을 숨긴다).
    live = live || writer_lock_held(root);
    let waits: &[u64] = if live { &[20, 50, 100, 200, 400] } else { &[] };
    for ms in waits {
        if card_suspects.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(*ms));
        let mut still = vec![];
        for (c, prev, _) in card_suspects {
            // 못 읽은 카드도 검사 전체를 멈추지 않는다. 계속 못 읽으면 어긋남,
            // 읽히다가 못 읽게 됐으면(또는 그 반대) 바뀌는 중으로 센다.
            let l = look_card(&conn, root, &c).ok();
            if l.as_ref().is_some_and(|l| l.ok) {
                continue;
            }
            let moved = prev != l;
            still.push((c, l, moved));
        }
        card_suspects = still;
    }
    for (_, _, moved) in &card_suspects {
        // 쓰는 쪽이 없으면 다시 보지 않았다. 어긋난 카드는 모두 어긋남이다.
        if live && *moved {
            r.cards_in_flight += 1;
        } else {
            r.card_projection_mismatch += 1;
        }
    }
    r.writer_live = live || writer_lock_held(root);
    r.ok = r.seq_gaps == 0
        && r.seq_dups == 0
        && r.missing_in_index == 0
        && r.extra_in_index == 0
        && r.line_mismatch == 0
        && r.journal_offset_mismatch == 0
        && r.card_projection_mismatch == 0
        && (r.writer_live || r.unindexed_tail == 0);
    Ok(r)
}

/// 일지 하나를 줄 단위로 본다. `off`(색인이 아는 일지 끝)까지는 색인된 구역, 그 뒤는 꼬리다.
/// hw 이하 줄은 `jmap`에 모으고, 어긋남은 `r`에 센다.
fn check_journal(
    r: &mut CheckReport,
    jmap: &mut HashMap<u64, (String, String)>,
    j: &str,
    text: &[u8],
    off: u64,
    hw: u64,
) {
    // 일지가 색인이 아는 것보다 짧으면 승인된 줄이 잘린 것이다.
    let mut bad_off = off > text.len() as u64;
    let off = off as usize;
    let mut start = 0usize;
    while start < text.len() {
        let tail = start >= off;
        let Some(n) = text[start..].iter().position(|&b| b == b'\n') else {
            // 줄 끝이 없는 조각: 꼬리면 쓰는 중, 색인된 구역이면 찢긴 줄.
            if tail {
                r.unindexed_tail += 1;
            } else {
                r.line_mismatch += 1;
                bad_off = true;
            }
            break;
        };
        let end = start + n + 1;
        if !tail && end > off {
            bad_off = true; // 색인 끝이 줄 가운데에 걸림
        }
        let raw = &text[start..end - 1];
        start = end;
        if raw.is_empty() {
            continue;
        }
        // 읽을 수 없는 줄은 멈추지 않고 어긋남으로 센다(쓰는 쪽은 온전한 줄만 쓴다).
        let Some((line, seq)) = std::str::from_utf8(raw)
            .ok()
            .and_then(|l| parse_line_head(l).ok().map(|h| (l, h.0)))
        else {
            r.line_mismatch += 1;
            continue;
        };
        r.last_seq = r.last_seq.max(seq);
        if seq > hw {
            if tail {
                r.unindexed_tail += 1;
            } else {
                bad_off = true; // 색인된 구역에 색인보다 새 줄
            }
            continue;
        }
        if tail {
            bad_off = true; // 색인됐어야 할 줄이 색인 끝 뒤에 있다
        }
        if jmap
            .insert(seq, (j.to_string(), line.to_string()))
            .is_some()
        {
            r.seq_dups += 1;
        }
    }
    if bad_off {
        r.journal_offset_mismatch += 1;
    }
}

/// 카드 한 장을 한 번 본 모습.
#[derive(PartialEq)]
struct CardLook {
    /// 파일과 색인의 카드 줄이 맞는지
    ok: bool,
    file: (String, String, String),
    row: Option<(String, String, String)>,
}

fn look_card(conn: &Connection, root: &Path, c: &str) -> Result<CardLook> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT file_hash, stage, status FROM cards WHERE path=?1",
            [c],
            |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)),
        )
        .ok();
    let cs = read_card(root, c)?;
    let file = (cs.file_hash, cs.front.stage, cs.front.status);
    Ok(CardLook {
        ok: row.as_ref() == Some(&file),
        file,
        row,
    })
}

pub fn card_topic_of(rel: &str) -> String {
    card_topic(rel)
}

/// 최근 이벤트(색인에서 읽는다). 서버 없이 CLI `tail`이 쓴다.
pub fn read_tail(root: &Path, topics: &[String], limit: u64) -> Result<Vec<serde_json::Value>> {
    let conn = index::open_index_ro(root)?;
    let (cond, args) = crate::topic::topic_sql(topics, 2);
    let last: i64 = conn
        .query_row(
            "SELECT COALESCE((SELECT v FROM meta WHERE k='last_seq'),0)",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let sql = format!(
        "SELECT line FROM events WHERE seq <= ?1 AND ({cond}) ORDER BY seq DESC LIMIT {limit}"
    );
    let mut st = conn.prepare(&sql)?;
    let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(last)];
    for a in &args {
        p.push(Box::new(a.clone()));
    }
    let pr: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
    let mut v: Vec<serde_json::Value> = st
        .query_map(pr.as_slice(), |r| r.get::<_, String>(0))?
        .filter_map(|x| x.ok())
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect();
    v.reverse();
    Ok(v)
}

#[allow(dead_code)]
fn _ctx<T>(r: Result<T>) -> Result<T> {
    r.context("store")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::body::CardStatusChanged;
    use crate::proto::Source;
    use crate::testkit::workspace_with_cards_on;
    use serde_json::json;

    /// 카드 일지에서 `kind` 줄을 찾아 본문 글자를 돌려준다(줄 그대로, 다시 직렬화하지 않는다).
    fn body_text(root: &Path, rel: &str, kind: &str) -> String {
        let j = fs::read_to_string(root.join(rel).join("events.jsonl")).unwrap();
        let line = j
            .lines()
            .rfind(|l| l.contains(&format!("\"kind\":\"{kind}\"")))
            .unwrap_or_else(|| panic!("no {kind}: {j}"));
        let at = line.find("\"body\":").unwrap() + "\"body\":".len();
        // 본문 객체가 끝나는 곳까지(키 순서는 모드마다 다르다).
        let mut it =
            serde_json::Deserializer::from_str(&line[at..]).into_iter::<serde::de::IgnoredAny>();
        it.next().unwrap().unwrap();
        line[at..at + it.byte_offset()].to_string()
    }

    /// 정해진 모양으로 바꾼 생산자도 예전 `json!` 글자와 같은 바이트를 쓴다(두 모드 모두).
    #[test]
    fn typed_producers_write_old_bytes() {
        let (ws, tmp, cards) = workspace_with_cards_on(&["refine", "implement"], 1);
        let root = tmp.path();
        let rel = cards[0].rel.clone();
        let p = root.join(&rel).join("task.md");
        let mut store = ws.store().unwrap();

        // set_front_typed: card.status_changed
        let mut front = cards[0].state.front.clone();
        front.status = "working".into();
        store
            .set_front_typed(
                &rel,
                &front,
                &CardStatusChanged {
                    from: "idle".into(),
                    to: "working".into(),
                    source: Some(Source::Cli),
                },
            )
            .unwrap();
        assert_eq!(
            body_text(root, &rel, "card.status_changed"),
            json!({"from": "idle", "to": "working", "source": "cli"}).to_string()
        );

        // 본문과 서버 칸을 함께 바깥에서 고친다: file_changed + state_change_rejected.
        let before = fs::read_to_string(&p).unwrap();
        let prev_hash = sha(before.as_bytes());
        let hacked = before
            .replace("status: working", "status: done")
            .replace("## 목표", "## 목표\n\n사람이 쓴 목표");
        fs::write(&p, &hacked).unwrap();
        let h = sha(hacked.as_bytes());
        store.check_card(&rel, "watch").unwrap();
        assert_eq!(
            body_text(root, &rel, "card.file_changed"),
            json!({"prev_hash": Some(prev_hash), "hash": h, "source": "watch"}).to_string()
        );
        assert_eq!(
            body_text(root, &rel, "card.state_change_rejected"),
            json!({
                "attempted": {"stage": "refine", "status": "done"},
                "kept": {"stage": "refine", "status": "working"},
                "source": "watch"
            })
            .to_string()
        );
        // 되돌린 파일(색인에 들어간 마지막 모양).
        let kept = fs::read_to_string(&p).unwrap();

        // 깨진 앞머리: card.file_invalid
        let broken = "---\nfoo: [\n";
        fs::write(&p, broken).unwrap();
        store.check_card(&rel, "watch").unwrap();
        let err = card_state(broken).unwrap_err().to_string();
        assert_eq!(
            body_text(root, &rel, "card.file_invalid"),
            json!({"hash": sha(broken.as_bytes()), "error": err, "source": "watch",
                "code": "not_closed"})
            .to_string()
        );
        drop(store);

        // 서버가 꺼진 동안 바뀐 상태: 복구가 card.reconciled를 남긴다.
        let now = before.replace("status: working", "status: blocked");
        fs::write(&p, &now).unwrap();
        let (mut store, _, evs) = Store::open(root, Fsync::Batch).unwrap();
        store.append(evs).unwrap();
        drop(store);
        assert_eq!(
            body_text(root, &rel, "card.reconciled"),
            json!({
                "source": "recovery",
                "prev_hash": sha(kept.as_bytes()),
                "hash": sha(now.as_bytes()),
                "prev": {"stage": "refine", "status": "working"},
                "now": {"stage": "refine", "status": "blocked"},
            })
            .to_string()
        );
    }
}
