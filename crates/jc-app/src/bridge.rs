//! 서버 쪽 스레드와 엔진 스레드를 잇는다.
//!
//! - `Live`의 스냅숏이 바뀌면 깨우는 함수가 tokio 채널에 `Msg::Snapshot`을 넣는다.
//! - 동작 스레드의 `Outcome`은 별도 std 스레드가 받아 `Msg::Outcome`으로 넘긴다.
//! - 루트 컴포넌트가 `spawn`한 작업이 채널을 비우며 `AppState`에 반영한다.
//!
//! 루트 컴포넌트는 인자가 없으므로, 시작 데이터(`Boot`)는 `install`로 전역 칸에 넣어 두고
//! 루트가 처음 만들어질 때 꺼낸다. 칸이 비어 있으면 빈 보드로 뜬다(시험·첫 화면).

use crate::state::{AppState, BackendInfo};
use jc_client_core::board::BoardSnapshot;
use jc_client_core::controller::{Action, Client, Live, Outcome};
use nsh_core::prelude::*;
use std::sync::{Arc, Mutex, mpsc};

/// 앱이 뜰 때 넘겨받는 것.
pub struct Boot {
    pub live: Arc<Live>,
    pub tx: Option<mpsc::Sender<Action>>,
    pub results: Option<mpsc::Receiver<Outcome>>,
    pub backend: BackendInfo,
}

impl Boot {
    /// 서버 클라이언트에서 만든다.
    pub fn from_client(client: Client, backend: BackendInfo) -> Self {
        let (live, tx, results) = client.into_parts();
        Self {
            live,
            tx: Some(tx),
            results: Some(results),
            backend,
        }
    }

    /// 서버 없이 고정된 스냅숏으로(시험·미리보기). 보낸 동작은 `actions`로 받는다.
    pub fn offline(snap: BoardSnapshot) -> (Self, mpsc::Receiver<Action>, mpsc::Sender<Outcome>) {
        let (tx, actions) = mpsc::channel();
        let (out_tx, results) = mpsc::channel();
        let boot = Self {
            live: Arc::new(Live::new(snap)),
            tx: Some(tx),
            results: Some(results),
            backend: BackendInfo {
                label: "오프라인".into(),
                embedded: false,
                paired: false,
                listening: None,
            },
        };
        (boot, actions, out_tx)
    }
}

static BOOT: Mutex<Option<Boot>> = Mutex::new(None);

/// 다음에 만들어질 루트가 쓸 시작 데이터를 넣는다(`run_app` 전에 부른다).
pub fn install(boot: Boot) {
    if let Ok(mut g) = BOOT.lock() {
        *g = Some(boot);
    }
}

fn take() -> Boot {
    BOOT.lock()
        .ok()
        .and_then(|mut g| g.take())
        .unwrap_or_else(|| Boot {
            live: Arc::new(Live::new(BoardSnapshot::default())),
            tx: None,
            results: None,
            backend: BackendInfo::default(),
        })
}

enum Msg {
    Snapshot,
    Outcome(Outcome),
}

/// 루트 컴포넌트 안에서 부른다: 상태를 만들어 `provide_context`로 내려 주고, 다리를 놓는다.
pub fn mount() -> AppState {
    let boot = take();
    let live = boot.live.clone();
    let state = AppState::new(live.snapshot(), boot.tx.clone(), boot.backend.clone());
    provide_context(state);

    let (wtx, mut wrx) = tokio::sync::mpsc::unbounded_channel::<Msg>();
    {
        let w = wtx.clone();
        live.set_waker(Arc::new(move || {
            let _ = w.send(Msg::Snapshot);
        }));
    }
    if let Some(results) = boot.results {
        let w = wtx.clone();
        std::thread::Builder::new()
            .name("jc-app-outcomes".into())
            .spawn(move || {
                while let Ok(o) = results.recv() {
                    if w.send(Msg::Outcome(o)).is_err() {
                        break;
                    }
                }
            })
            .ok();
    }
    let _ = wtx.send(Msg::Snapshot);

    spawn(async move {
        while let Some(first) = wrx.recv().await {
            // 한 번 깨어날 때 쌓인 것을 모두 처리하고, 스냅숏은 끝에 한 번만 반영한다.
            let mut snap = false;
            let mut next = Some(first);
            while let Some(m) = next {
                match m {
                    Msg::Snapshot => snap = true,
                    Msg::Outcome(o) => state.apply_outcome(o),
                }
                next = wrx.try_recv().ok();
            }
            if snap {
                state.on_snapshot(
                    live.version(),
                    live.snapshot(),
                    live.is_connected(),
                    &crate::desktop::notify,
                );
            }
        }
    });
    state
}
