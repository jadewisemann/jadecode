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
CREATE TABLE IF NOT EXISTS devices(
  id           TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  platform     TEXT NOT NULL DEFAULT '',
  app_version  TEXT NOT NULL DEFAULT '',
  token_hash   TEXT NOT NULL UNIQUE,
  scopes       TEXT NOT NULL,
  peer         TEXT NOT NULL DEFAULT '',
  created_ms   INTEGER NOT NULL,
  last_seen_ms INTEGER NOT NULL DEFAULT 0,
  revoked_ms   INTEGER
);
CREATE TABLE IF NOT EXISTS pairings(
  code_hash   TEXT PRIMARY KEY,
  label       TEXT NOT NULL,
  scopes      TEXT NOT NULL,
  expires_ms  INTEGER NOT NULL,
  consumed_ms INTEGER,
  device_id   TEXT
);
CREATE TABLE IF NOT EXISTS previews(
  name        TEXT PRIMARY KEY,
  target_port INTEGER NOT NULL,
  listen_port INTEGER NOT NULL,
  project     TEXT NOT NULL DEFAULT '',
  card        TEXT NOT NULL DEFAULT '',
  actor       TEXT NOT NULL DEFAULT '',
  created_ms  INTEGER NOT NULL
);
";

/// 짝지은 기기(토큰 해시로 찾은 것).
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub revoked: bool,
    /// 짝지을 때 묶은 tailnet 노드(`StableID`). 비어 있으면 묶지 않았다.
    pub node_id: String,
}

/// 코드 교환에 쓰는 기기 정보.
pub struct NewDevice<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub platform: &'a str,
    pub app_version: &'a str,
    pub token_hash: &'a str,
    pub peer: &'a str,
    /// whois로 알아낸 노드(없으면 빈 문자열).
    pub node_id: &'a str,
    pub node_name: &'a str,
}

/// 코드 교환 결과.
pub enum Exchange {
    /// 기기를 만들었다(코드의 범위).
    Paired(Vec<String>),
    /// 코드가 없거나, 이미 썼거나, 만료됐다.
    Invalid,
}

/// 이전 판의 `state.sqlite`에 새 칸을 더한다.
fn migrate(conn: &Connection) -> Result<()> {
    let has = |table: &str, col: &str| -> Result<bool> {
        let mut st = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let cols: Vec<String> = st
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(cols.iter().any(|c| c == col))
    };
    for col in ["node_id", "node_name"] {
        if !has("devices", col)? {
            conn.execute_batch(&format!(
                "ALTER TABLE devices ADD COLUMN {col} TEXT NOT NULL DEFAULT ''"
            ))?;
        }
    }
    Ok(())
}

pub struct StateDb {
    conn: Mutex<Connection>,
}

impl StateDb {
    pub fn open(root: &Path) -> Result<Self> {
        let dir = root.join(".jadecode");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("state.sqlite");
        let conn = Connection::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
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

    // --- 짝짓기·기기 ---

    pub fn pairing_put(
        &self,
        code_hash: &str,
        label: &str,
        scopes: &[String],
        expires_ms: u64,
    ) -> Result<()> {
        self.lock().execute(
            "INSERT INTO pairings(code_hash, label, scopes, expires_ms) VALUES (?1, ?2, ?3, ?4)",
            params![code_hash, label, scopes.join(","), expires_ms as i64],
        )?;
        Ok(())
    }

    /// 코드를 기기로 바꾼다. 기기를 만든 **뒤** 같은 트랜잭션에서 코드를 쓴 것으로 표시한다
    /// (발급이 실패하면 코드는 그대로 남는다).
    pub fn pairing_exchange(&self, code_hash: &str, now_ms: u64, d: NewDevice) -> Result<Exchange> {
        let mut c = self.lock();
        let tx = c.transaction()?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT label, scopes FROM pairings \
                 WHERE code_hash = ?1 AND consumed_ms IS NULL AND expires_ms >= ?2",
                params![code_hash, now_ms as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((label, scopes)) = row else {
            return Ok(Exchange::Invalid);
        };
        let name = if d.name.trim().is_empty() {
            label.as_str()
        } else {
            d.name
        };
        tx.execute(
            "INSERT INTO devices(id, name, platform, app_version, token_hash, scopes, peer, created_ms, node_id, node_name) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![d.id, name, d.platform, d.app_version, d.token_hash, scopes, d.peer, now_ms as i64, d.node_id, d.node_name],
        )?;
        tx.execute(
            "UPDATE pairings SET consumed_ms = ?2, device_id = ?3 WHERE code_hash = ?1",
            params![code_hash, now_ms as i64, d.id],
        )?;
        tx.commit()?;
        Ok(Exchange::Paired(
            scopes
                .split(',')
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect(),
        ))
    }

    pub fn device_by_token_hash(&self, token_hash: &str) -> Option<Device> {
        self.lock()
            .query_row(
                "SELECT id, name, scopes, revoked_ms IS NOT NULL, node_id FROM devices WHERE token_hash = ?1",
                params![token_hash],
                |r| {
                    let scopes: String = r.get(2)?;
                    Ok(Device {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        scopes: scopes.split(',').filter(|x| !x.is_empty()).map(String::from).collect(),
                        revoked: r.get(3)?,
                        node_id: r.get(4)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    /// 기기에 묶인 tailnet 노드(없으면 빈 문자열).
    pub fn device_node(&self, id: &str) -> String {
        self.lock()
            .query_row(
                "SELECT node_id FROM devices WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn device_touch(&self, id: &str, now_ms: u64) {
        let _ = self.lock().execute(
            "UPDATE devices SET last_seen_ms = ?2 WHERE id = ?1",
            params![id, now_ms as i64],
        );
    }

    pub fn devices_list(&self) -> Result<Vec<Value>> {
        let c = self.lock();
        let mut st = c.prepare(
            "SELECT id, name, platform, app_version, scopes, peer, created_ms, last_seen_ms, revoked_ms, node_name \
             FROM devices ORDER BY created_ms",
        )?;
        let rows = st
            .query_map([], |r| {
                let scopes: String = r.get(4)?;
                Ok(serde_json::json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "platform": r.get::<_, String>(2)?,
                    "app_version": r.get::<_, String>(3)?,
                    "scopes": scopes.split(',').filter(|x| !x.is_empty()).collect::<Vec<_>>(),
                    "peer": r.get::<_, String>(5)?,
                    "created_ms": r.get::<_, i64>(6)?,
                    "last_seen_ms": r.get::<_, i64>(7)?,
                    "revoked_ms": r.get::<_, Option<i64>>(8)?,
                    "node": r.get::<_, String>(9)?,
                }))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn device_rename(&self, id: &str, name: &str) -> Result<bool> {
        Ok(self.lock().execute(
            "UPDATE devices SET name = ?2 WHERE id = ?1",
            params![id, name],
        )? == 1)
    }

    /// 해지한다. 이미 해지했거나 없으면 `false`.
    pub fn device_revoke(&self, id: &str, now_ms: u64) -> Result<bool> {
        Ok(self.lock().execute(
            "UPDATE devices SET revoked_ms = ?2 WHERE id = ?1 AND revoked_ms IS NULL",
            params![id, now_ms as i64],
        )? == 1)
    }

    // --- 개발 서버 미리보기 ---

    pub fn preview_put(&self, p: &crate::preview::PreviewInfo) -> Result<()> {
        self.lock().execute(
            "INSERT OR REPLACE INTO previews(name, target_port, listen_port, project, card, actor, created_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                p.name,
                p.target_port,
                p.listen_port,
                p.project,
                p.card,
                p.actor,
                p.created_ms as i64
            ],
        )?;
        Ok(())
    }

    pub fn preview_delete(&self, name: &str) -> Result<bool> {
        Ok(self
            .lock()
            .execute("DELETE FROM previews WHERE name = ?1", params![name])?
            == 1)
    }

    pub fn previews(&self) -> Result<Vec<crate::preview::PreviewInfo>> {
        let c = self.lock();
        let mut st = c.prepare(
            "SELECT name, target_port, listen_port, project, card, actor, created_ms \
             FROM previews ORDER BY created_ms",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(crate::preview::PreviewInfo {
                    name: r.get(0)?,
                    target_port: r.get(1)?,
                    listen_port: r.get(2)?,
                    project: r.get(3)?,
                    card: r.get(4)?,
                    actor: r.get(5)?,
                    created_ms: r.get::<_, i64>(6)? as u64,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }
}
