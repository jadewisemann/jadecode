//! 기능 깃발 파일: `.jadecode/features.json`.
//!
//! 깃발 목록과 켠 상태 모음은 `jc_proto::features`에 있다. 여기서는 워크스페이스 파일로 읽고
//! 쓰기만 한다. 파일이 없거나 깨졌으면 모두 꺼짐(기본값)이다.
//!
//! ```json
//! {"features": {"fan_out": true, "pr_links": false, ...}}
//! ```

pub use jc_proto::features::*;

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// 깃발 파일 경로.
pub fn path(root: &Path) -> PathBuf {
    root.join(".jadecode/features.json")
}

/// 깃발을 읽는다. 파일이 없거나 읽지 못하면 기본값(모두 꺼짐).
pub fn load(root: &Path) -> FeatureSet {
    let Ok(text) = std::fs::read_to_string(path(root)) else {
        return FeatureSet::new();
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(v) => FeatureSet::from_json(v.get("features").unwrap_or(&v)),
        Err(_) => FeatureSet::new(),
    }
}

/// 깃발을 쓴다(임시 파일에 쓰고 바꿔 끼운다).
pub fn save(root: &Path, set: &FeatureSet) -> Result<()> {
    let p = path(root);
    let dir = p.parent().expect("features.json has a parent");
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let tmp = p.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(&serde_json::json!({"features": set.to_json()}))?;
    std::fs::write(&tmp, body + "\n").with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &p).with_context(|| format!("rename to {}", p.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_broken_file_is_all_off() {
        let d = crate::short_temp_root("jcf");
        assert!(!load(&d).any());
        std::fs::create_dir_all(d.join(".jadecode")).unwrap();
        std::fs::write(path(&d), "{not json").unwrap();
        assert!(!load(&d).any());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn save_then_load() {
        let d = crate::short_temp_root("jcf");
        let mut s = FeatureSet::new();
        s.set(ids::CHECKPOINTS, true);
        save(&d, &s).unwrap();
        assert_eq!(load(&d), s);
        assert!(load(&d).on(ids::CHECKPOINTS));
        let _ = std::fs::remove_dir_all(&d);
    }
}
