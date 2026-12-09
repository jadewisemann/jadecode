//! 시험 도우미. 기능 플래그 없이 늘 컴파일한다.
//!
//! 통합 시험(`tests/`)은 `cfg(test)`를 보지 못하고 `cargo test --workspace`는 기능을 켜지 않으므로,
//! 다른 크레이트가 Cargo.toml을 건드리지 않고 쓸 수 있게 공개 모듈로 둔다. 제품 코드는 쓰지 않는다.

use crate::workspace::{short_temp_root, CardEntry, Workspace};
use crate::NewCard;
use std::path::{Path, PathBuf};

/// 짧은 임시 폴더. 버려지면 **자기 폴더만** 지운다(다른 시험의 폴더는 건드리지 않는다).
#[derive(Debug)]
pub struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    /// `short_temp_root(prefix)`로 새 폴더를 만든다(이미 있는 이름은 피한다).
    pub fn new(prefix: &str) -> Self {
        Self {
            path: short_temp_root(prefix),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 경로 사본(지우기는 여전히 이 값이 버려질 때 한다).
    pub fn to_path_buf(&self) -> PathBuf {
        self.path.clone()
    }
}

impl AsRef<Path> for TempRoot {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 워크스페이스 + 프로젝트 `p1` + 카드 `n`장(경로 `refine → implement`).
pub fn workspace_with_cards(n: usize) -> (Workspace, TempRoot, Vec<CardEntry>) {
    workspace_with_cards_on(&["refine", "implement"], n)
}

/// `workspace_with_cards`와 같되 카드 경로를 정한다.
pub fn workspace_with_cards_on(path: &[&str], n: usize) -> (Workspace, TempRoot, Vec<CardEntry>) {
    let tmp = TempRoot::new("jct");
    let (mut ws, _) = Workspace::init(tmp.path(), "test").expect("init workspace");
    ws.add_project("p1", None).expect("add project");
    for i in 0..n {
        ws.add_card(NewCard {
            project: "p1".into(),
            title: format!("card {i}"),
            path: path.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
        .expect("add card");
    }
    let cards = ws.cards().expect("list cards");
    (ws, tmp, cards)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_removes_only_own_dir() {
        let a = TempRoot::new("jck");
        let b = TempRoot::new("jck");
        std::fs::write(a.path().join("x"), "1").unwrap();
        std::fs::write(b.path().join("y"), "2").unwrap();
        let (pa, pb) = (a.to_path_buf(), b.to_path_buf());
        assert_ne!(pa, pb);
        drop(a);
        assert!(!pa.exists(), "자기 폴더는 지운다");
        assert!(pb.join("y").exists(), "남의 폴더는 그대로");
        drop(b);
        assert!(!pb.exists());
    }

    #[test]
    fn cards_are_made() {
        let (ws, tmp, cards) = workspace_with_cards(2);
        assert_eq!(cards.len(), 2);
        assert!(ws
            .root
            .starts_with(std::fs::canonicalize(tmp.path()).unwrap()));
        assert_eq!(cards[0].state.front.path, vec!["refine", "implement"]);
    }
}
