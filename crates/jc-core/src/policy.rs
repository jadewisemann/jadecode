//! 사람이 정하는 값(`policy/policy.toml`). 봇 정의와 나눈다(C1).
//!
//! 기본값은 여기 한 곳에 둔다. `jadecode init`이 쓰는 파일(scaffold)과
//! 서버 `policy.get`의 `defaults`가 이 값을 쓴다.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const POLICY_FILE: &str = "policy/policy.toml";

/// 사람이 답하지 않으면 권한 요청을 거절하는 시간(분). CLI 무응답 중단(1800초)보다 짧아야 한다.
pub const PERMISSION_TIMEOUT_MIN: u64 = 25;

/// 봇 수 상한(아직 강제하지 않는다).
pub const BOTS_MAX: u64 = 10;

/// 사람 절차 기본값. 봇은 이 일을 직접 하지 않고 propose로 올린다.
pub const HUMAN_PROCEDURES: &[&str] = &[
    "merge_protected_branch",
    "deploy",
    "external_message",
    "budget_exceeded",
    "project_delete",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub permission_timeout_min: u64,
    pub bots_max: u64,
    pub human_procedures: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            permission_timeout_min: PERMISSION_TIMEOUT_MIN,
            bots_max: BOTS_MAX,
            human_procedures: HUMAN_PROCEDURES.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl Policy {
    /// 워크스페이스의 정책을 읽는다. 파일이 없거나 깨졌으면 칸마다 기본값.
    /// 권한 시간은 1..=25분으로 묶는다(CLI 무응답 중단보다 길면 안 된다).
    pub fn load(root: &Path) -> Self {
        let text = std::fs::read_to_string(root.join(POLICY_FILE)).unwrap_or_default();
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Self {
        let t: toml::Table = text.parse().unwrap_or_default();
        let d = Self::default();
        let int = |k: &str| {
            t.get(k)
                .and_then(|v| v.as_integer())
                .map(|x| x.max(0) as u64)
        };
        Self {
            permission_timeout_min: int("permission_timeout_min")
                .map(|x| x.clamp(1, PERMISSION_TIMEOUT_MIN))
                .unwrap_or(d.permission_timeout_min),
            bots_max: int("bots_max").unwrap_or(d.bots_max),
            human_procedures: t
                .get("human_procedures")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or(d.human_procedures),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_broken_gives_defaults() {
        assert_eq!(Policy::parse(""), Policy::default());
        assert_eq!(Policy::parse("not = [toml"), Policy::default());
        let d = crate::short_temp_root("jcpol");
        assert_eq!(Policy::load(&d), Policy::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn timeout_is_clamped() {
        assert_eq!(
            Policy::parse("permission_timeout_min = 90").permission_timeout_min,
            25
        );
        assert_eq!(
            Policy::parse("permission_timeout_min = 0").permission_timeout_min,
            1
        );
        assert_eq!(
            Policy::parse("permission_timeout_min = 5").permission_timeout_min,
            5
        );
    }

    #[test]
    fn scaffold_file_matches_defaults() {
        assert_eq!(
            Policy::parse(&crate::scaffold::policy_toml()),
            Policy::default()
        );
    }
}
