//! 서버의 기능 깃발 손잡이.
//!
//! 깃발 값은 `.jadecode/features.json`에 있다(`jc_core::features`). 서버는 시작할 때 한 번
//! 읽어 메모리에 두고, `features.set`이 바꾸면 파일과 메모리를 같이 고친다.
//!
//! 같은 워크스페이스를 쓰는 모듈(RPC 처리, 인스턴스 관리자 등)은 [`Features::for_root`]로
//! 같은 손잡이를 받는다. 기능 코드는 이렇게 가른다:
//!
//! ```ignore
//! use jc_core::features::ids;
//! if sh.features.on(ids::FAN_OUT) { /* 새 동작 */ }
//! // Shared가 없는 곳: jc_server::features::is_on(&root, ids::FAN_OUT)
//! ```

use jc_core::features::{self as reg, FeatureSet};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// 깃발 값 손잡이. 복제해도 같은 값을 가리킨다.
#[derive(Clone, Debug)]
pub struct Features {
    root: PathBuf,
    set: Arc<RwLock<FeatureSet>>,
}

impl Features {
    /// 이 워크스페이스의 손잡이. 처음 부르면 파일에서 읽고, 그 뒤로는 같은 것을 돌려준다.
    pub fn for_root(root: &Path) -> Self {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Features>>> = OnceLock::new();
        let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let mut m = ALL
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m.entry(key.clone())
            .or_insert_with(|| Self {
                set: Arc::new(RwLock::new(reg::load(&key))),
                root: key,
            })
            .clone()
    }

    /// 깃발이 켜져 있는가. 모르는 이름은 꺼짐.
    pub fn on(&self, id: &str) -> bool {
        self.set.read().map(|s| s.on(id)).unwrap_or(false)
    }

    /// 지금 값 전부.
    pub fn get(&self) -> FeatureSet {
        self.set.read().map(|s| s.clone()).unwrap_or_default()
    }

    /// 여러 깃발을 한 번에 바꾸고 파일에 쓴다. 모르는 이름이 있으면 아무것도 바꾸지 않는다.
    /// 바뀐 뒤 값 전부를 돌려준다.
    pub fn set_many(&self, changes: &[(String, bool)]) -> anyhow::Result<FeatureSet> {
        if let Some((bad, _)) = changes.iter().find(|(id, _)| !reg::is_known(id)) {
            anyhow::bail!("unknown feature {bad:?}");
        }
        let mut g = self.set.write().unwrap_or_else(|e| e.into_inner());
        let mut next = g.clone();
        for (id, on) in changes {
            next.set(id, *on);
        }
        reg::save(&self.root, &next)?;
        *g = next.clone();
        Ok(next)
    }

    /// 깃발 하나를 바꾼다.
    pub fn set(&self, id: &str, on: bool) -> anyhow::Result<FeatureSet> {
        self.set_many(&[(id.to_string(), on)])
    }
}

/// `Shared`가 없는 곳에서 깃발을 본다.
pub fn is_on(root: &Path, id: &str) -> bool {
    Features::for_root(root).on(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jc_core::features::ids;

    #[test]
    fn same_handle_per_root_and_persists() {
        let d = jc_core::short_temp_root("jsf");
        let a = Features::for_root(&d);
        let b = Features::for_root(&d);
        assert!(!a.on(ids::FAN_OUT));
        a.set(ids::FAN_OUT, true).unwrap();
        assert!(b.on(ids::FAN_OUT));
        assert!(is_on(&d, ids::FAN_OUT));
        assert!(jc_core::features::load(&d).on(ids::FAN_OUT));
        assert!(a.set("nope", true).is_err());
        assert!(a.on(ids::FAN_OUT));
        let _ = std::fs::remove_dir_all(&d);
    }
}
