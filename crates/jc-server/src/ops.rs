//! `op` 멱등성: 바꾸는 RPC를 같은 `op`로 다시 보내면 처음 결과를 돌려준다.
//!
//! 휴대폰은 응답을 못 받으면 다시 보낸다. 중복 `instance.send`는 에이전트 턴 하나를 통째로
//! 쓰고, `intake.reply`는 바깥(Slack 등)으로 나간다. 열쇠는 `메서드:op`. 처음 요청이 아직
//! 도는 중에 같은 열쇠가 오면 끝날 때까지 기다렸다가 같은 결과를 준다. 실패한 요청은
//! 기억하지 않는다(다시 보내면 다시 돈다).
//!
//! 메모리에 24시간·최대 5000개를 두고, 끝난 결과는 `state.sqlite`의 `ops` 표에도 적어
//! 서버를 다시 띄운 뒤에 온 재전송에도 같은 결과를 준다.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const KEEP: Duration = Duration::from_secs(24 * 3600);
const MAX: usize = 5000;

enum Entry {
    Pending(watch::Sender<Option<Value>>),
    Done(Instant, Value),
}

#[derive(Default)]
pub struct Ops {
    map: Mutex<HashMap<String, Entry>>,
    db: Option<Arc<crate::state::StateDb>>,
}

/// `begin`의 판정.
pub enum Begin {
    /// 처음 보는 열쇠: 실행하고 `finish`를 부른다.
    New,
    /// 이미 끝난 요청의 결과.
    Done(Value),
    /// 같은 요청이 도는 중: 이 수신기로 결과를 기다린다(None으로 닫히면 처음 요청이 실패).
    Wait(watch::Receiver<Option<Value>>),
}

impl Ops {
    /// 끝난 결과를 `state.sqlite`에도 적는다(오래된 것은 연다 때 지운다).
    pub fn with_db(db: Arc<crate::state::StateDb>) -> Self {
        let now = jc_core::event::now_ms();
        let _ = db.prune_ops(now, KEEP.as_millis() as u64);
        Self {
            map: Mutex::default(),
            db: Some(db),
        }
    }

    pub fn begin(&self, key: &str) -> Begin {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(key) {
            Some(Entry::Done(at, v)) if at.elapsed() < KEEP => return Begin::Done(v.clone()),
            Some(Entry::Pending(tx)) => return Begin::Wait(tx.subscribe()),
            _ => {}
        }
        if let Some(db) = &self.db {
            let since = jc_core::event::now_ms().saturating_sub(KEEP.as_millis() as u64);
            if let Some(v) = db.op_get(key, since) {
                m.insert(key.to_string(), Entry::Done(Instant::now(), v.clone()));
                return Begin::Done(v);
            }
        }
        if m.len() >= MAX {
            m.retain(|_, e| matches!(e, Entry::Done(at, _) if at.elapsed() < KEEP));
            if m.len() >= MAX {
                // 가장 오래된 끝난 것부터 버린다.
                let mut done: Vec<(Instant, String)> = m
                    .iter()
                    .filter_map(|(k, e)| match e {
                        Entry::Done(at, _) => Some((*at, k.clone())),
                        _ => None,
                    })
                    .collect();
                done.sort();
                for (_, k) in done.into_iter().take(MAX / 10) {
                    m.remove(&k);
                }
            }
        }
        let (tx, _) = watch::channel(None);
        m.insert(key.to_string(), Entry::Pending(tx));
        Begin::New
    }

    /// 처음 요청이 끝났다. `result`가 None이면(실패) 잊는다.
    pub fn finish(&self, key: &str, result: Option<Value>) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let prev = m.remove(key);
        if let Some(v) = &result {
            m.insert(key.to_string(), Entry::Done(Instant::now(), v.clone()));
            if let Some(db) = &self.db {
                if let Err(e) = db.op_put(key, jc_core::event::now_ms(), v) {
                    eprintln!("op {key}를 state.sqlite에 적지 못했다: {e}");
                }
            }
        }
        if let Some(Entry::Pending(tx)) = prev {
            let _ = tx.send(result);
        }
    }
}

/// 다시 보낸 요청에 돌려줄 결과(`replayed: true`를 붙인다).
pub fn replayed(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("replayed".into(), Value::Bool(true));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn replay_and_wait() {
        let ops = Ops::default();
        assert!(matches!(ops.begin("instance.send:a"), Begin::New));
        let Begin::Wait(mut rx) = ops.begin("instance.send:a") else {
            panic!("두 번째는 기다려야 한다")
        };
        ops.finish("instance.send:a", Some(json!({"ok": 1})));
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), Some(json!({"ok": 1})));
        let Begin::Done(v) = ops.begin("instance.send:a") else {
            panic!("끝난 것은 결과를 준다")
        };
        assert_eq!(replayed(v)["replayed"], true);
        // 실패한 요청은 잊는다.
        assert!(matches!(ops.begin("intake.reply:b"), Begin::New));
        ops.finish("intake.reply:b", None);
        assert!(matches!(ops.begin("intake.reply:b"), Begin::New));
    }

    #[test]
    fn survives_restart_through_state_db() {
        let dir = jc_core::short_temp_root("jops");
        {
            let ops = Ops::with_db(Arc::new(crate::state::StateDb::open(&dir).unwrap()));
            assert!(matches!(ops.begin("card.add:x"), Begin::New));
            ops.finish("card.add:x", Some(json!({"path": "work/p/c"})));
        }
        let ops = Ops::with_db(Arc::new(crate::state::StateDb::open(&dir).unwrap()));
        let Begin::Done(v) = ops.begin("card.add:x") else {
            panic!("재시작 뒤에도 결과를 기억해야 한다")
        };
        assert_eq!(v["path"], "work/p/c");
    }
}
