//! 명령줄 인자 읽기(`--이름 값` 꼴).

use anyhow::{anyhow, Result};

/// `--name 값`의 값. 없으면 `None`.
pub fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// `--name 값`을 읽어 바꾼다. 없으면 `None`, 못 바꾸면 오류.
pub fn flag_parse<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>> {
    match flag(args, name) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| anyhow!("{name}: 잘못된 값 {v:?}")),
    }
}

/// 스위치(`--name`)가 있는가.
pub fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// 여러 번 쓴 `--name 값`의 값들(순서대로).
pub fn all_values(args: &[String], name: &str) -> Vec<String> {
    let mut out = vec![];
    for (i, a) in args.iter().enumerate() {
        if a == name {
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn reads_flags() {
        let args = a(&["x", "--repo", "api", "--n", "3", "--repo", "web", "--dry"]);
        assert_eq!(flag(&args, "--repo").as_deref(), Some("api"));
        assert_eq!(flag(&args, "--none"), None);
        assert_eq!(all_values(&args, "--repo"), vec!["api", "web"]);
        assert!(has_flag(&args, "--dry"));
        assert!(!has_flag(&args, "--wet"));
        assert_eq!(flag_parse::<u64>(&args, "--n").unwrap(), Some(3));
        assert_eq!(flag_parse::<u64>(&args, "--m").unwrap(), None);
        assert!(flag_parse::<u64>(&args, "--repo").is_err());
        // 값 없이 끝나면 없음
        assert_eq!(flag(&a(&["--repo"]), "--repo"), None);
    }
}
