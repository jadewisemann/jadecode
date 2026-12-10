//! 서버의 작은 상태 저장소(`.jadecode/state.sqlite`).
//!
//! 일지에서 다시 만들 수 없는 것만 둔다: `op` 멱등성 결과, (M1) 기기·페어링·토큰.
//! 색인(`index.sqlite`)과 달리 지우면 정보가 사라지므로 색인 재생성이 건드리지 않는다.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

const SCHEMA: &str = "
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS ops(
  key    TEXT PRIMARY KEY,
  at_ms  INTEGER NOT NULL,
  result TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ops_at ON ops(at_ms);
";

pub struct StateDb {
    conn: Mutex<Connection>,
}

impl StateDb {
    pub fn open(root: &Path) -> Result<Self> {
        let dir = root.join(".jadecode");
        std::fs::create_dir_all(&dir)?;
        let conn = Connection::open(dir.join("state.sqlite"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `keep_ms`보다 오래된 `op` 결과를 지운다.
    pub fn prune_ops(&self, now_ms: u64, keep_ms: u64) -> Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM ops WHERE at_ms < ?1",
            params![now_ms.saturating_sub(keep_ms) as i64],
        )?)
    }

    pub fn op_get(&self, key: &str, not_before_ms: u64) -> Option<Value> {
        let s: Option<String> = self
            .lock()
            .query_row(
                "SELECT result FROM ops WHERE key = ?1 AND at_ms >= ?2",
                params![key, not_before_ms as i64],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        s.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn op_put(&self, key: &str, at_ms: u64, result: &Value) -> Result<()> {
        self.lock().execute(
            "INSERT OR REPLACE INTO ops(key, at_ms, result) VALUES (?1, ?2, ?3)",
            params![key, at_ms as i64, result.to_string()],
        )?;
        Ok(())
    }
}
