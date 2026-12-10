//! 같은 컴퓨터의 카드 폴더에서 `git`으로 변경사항을 모은다(데스크톱 전용).
//!
//! 휴대폰·원격 클라이언트는 서버의 `card.diff` RPC로 받는다. 이 모듈은 그 RPC가 생기기 전까지
//! 로컬 백엔드에 붙은 데스크톱 앱만 쓴다.

use std::path::Path;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// 카드 폴더 안의 git 저장소(워크트리)를 찾아 바뀐 내용을 모은다.
/// 카드 폴더 자체가 저장소 안에 있으면 그 폴더 범위만 본다.
pub fn collect_diff(card_dir: &Path, max_lines: usize) -> String {
    let mut repos: Vec<std::path::PathBuf> = vec![];
    if let Ok(rd) = std::fs::read_dir(card_dir) {
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() && p.join(".git").exists() {
                repos.push(p);
            }
        }
    }
    let mut out = String::new();
    let mut push_repo = |label: &str, dir: &Path, scope: Option<&str>| {
        let mut args_status = vec!["status", "--porcelain"];
        let mut args_diff = vec!["diff", "HEAD", "--no-color"];
        if let Some(s) = scope {
            args_status.extend(["--", s]);
            args_diff.extend(["--", s]);
        }
        let status = git(dir, &args_status).unwrap_or_default();
        let diff = git(dir, &args_diff)
            .or_else(|| git(dir, &["diff", "--no-color"]))
            .unwrap_or_default();
        if status.trim().is_empty() && diff.trim().is_empty() {
            return;
        }
        out.push_str(&format!("## {label}\n"));
        for l in status.lines().filter(|l| l.starts_with("??")) {
            out.push_str(l);
            out.push('\n');
        }
        out.push_str(&diff);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    };
    for r in &repos {
        let label = r
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        push_repo(&label, r, None);
    }
    if repos.is_empty() && git(card_dir, &["rev-parse", "--is-inside-work-tree"]).is_some() {
        push_repo("카드 폴더", card_dir, Some("."));
    }
    let lines: Vec<&str> = out.lines().collect();
    if lines.len() > max_lines {
        let mut t = lines[..max_lines].join("\n");
        t.push_str(&format!(
            "\n… {}줄 더 있음 (터미널에서 git diff로 보세요)\n",
            lines.len() - max_lines
        ));
        return t;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_diff_in_card_repo() {
        let root = std::env::temp_dir().join(format!("jc-vm-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap()
        };
        if g(&["init", "-q"]).status.success() {
            std::fs::write(repo.join("a.txt"), "one\n").unwrap();
            g(&["add", "."]);
            g(&[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "init",
            ]);
            std::fs::write(repo.join("a.txt"), "two\n").unwrap();
            std::fs::write(repo.join("b.txt"), "new\n").unwrap();
            let d = collect_diff(&root, 1000);
            assert!(d.contains("## repo"), "{d}");
            assert!(d.contains("+two"), "{d}");
            assert!(d.contains("?? b.txt"), "{d}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
