//! 이름 검사. 경로 칸·git 인자·프로젝트 이름에 쓰는 값.

use anyhow::{bail, Result};

/// 경로 한 칸으로 쓸 이름인지 검사한다(봇·레포·카드 폴더 이름).
/// `.`·`..`·절대 경로·구분자·앞 `-`·NUL을 막아 워크스페이스 밖으로 나가지 못하게 한다.
pub fn check_segment(what: &str, s: &str) -> Result<()> {
    use std::path::{Component, Path};
    let mut comps = Path::new(s).components();
    let one_normal = matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none();
    if s.is_empty()
        || s.len() > 128
        || !one_normal
        || s.contains(['/', '\\', '\0'])
        || s.starts_with('-')
    {
        bail!("잘못된 {what} 이름: {s:?}");
    }
    Ok(())
}

/// git 인자로 넘길 브랜치·기준 이름 검사(옵션으로 읽히는 `-` 시작, NUL·줄바꿈을 막는다).
pub fn check_git_ref(what: &str, s: &str) -> Result<()> {
    if s.trim_start().starts_with('-') || s.contains(['\0', '\n', '\r']) {
        bail!("잘못된 {what}: {s:?}");
    }
    Ok(())
}

/// 프로젝트 이름(slug) 규칙: 영문·숫자로 시작하고 영문·숫자·`_`·`-`, 128자 이내.
pub fn is_project(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

/// 프로젝트 이름 검사. 주제·환경 변수·프롬프트로 흘러가므로 경로 칸보다 좁다.
pub fn check_project(s: &str) -> Result<()> {
    if !is_project(s) {
        bail!("잘못된 project 이름: {s:?} (영문·숫자·_·- 128자 이내)");
    }
    Ok(())
}

/// `work/<p>` 또는 `work/<p>/<c>` 모양의 카드 경로인가(`..` 등은 아니다).
pub fn is_card_rel(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    (parts.len() == 2 || parts.len() == 3)
        && parts[0] == "work"
        && parts[1..].iter().all(|p| check_segment("card", p).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        for ok in ["api", "w-01", "레포", "a b"] {
            assert!(check_segment("x", ok).is_ok(), "{ok}");
        }
        let long = "x".repeat(129);
        for bad in ["", ".", "..", "/etc", "a/b", "a\\b", "-x", "a\0b", &long] {
            assert!(check_segment("x", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn git_refs() {
        assert!(check_git_ref("branch", "feat/x").is_ok());
        assert!(check_git_ref("branch", "").is_ok());
        for bad in ["a\nb", "x\0", "-x", " -x", "a\rb"] {
            assert!(check_git_ref("branch", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn projects() {
        assert!(check_project(&"a".repeat(65)).is_ok());
        assert!(check_project(&"a".repeat(128)).is_ok());
        assert!(check_project(&"a".repeat(129)).is_err());
        for bad in ["my.proj", "", "-x", "_x", "a b", "a/b", "가"] {
            assert!(check_project(bad).is_err(), "{bad:?}");
        }
        for ok in ["p1", "rate-limit", "o_1", "P1"] {
            assert!(check_project(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn card_rels() {
        assert!(is_card_rel("work/p1/01ABC"));
        assert!(is_card_rel("work/p1"));
        assert!(!is_card_rel("work/../x"));
        assert!(!is_card_rel("work/p1/c/d"));
        assert!(!is_card_rel("cards/p1/c"));
    }
}
