//! 데스크톱(같은 컴퓨터에 워크스페이스가 있는 앱)의 플랫폼 동작.
//!
//! 폴더 열기, 업데이트 확인·설치는 서버가 아니라 이 컴퓨터에서 한다.
//! 휴대폰·원격 클라이언트는 [`jc_client_core::NoHost`]를 쓴다.

use jc_client_core::controller::{Host, Outcome};
use std::path::Path;

/// nsh 데스크톱 앱이 쓰는 호스트.
pub struct DesktopHost;

impl Host for DesktopHost {
    fn open_folder(&self, ws: Option<&Path>, card: Option<&str>, terminal: bool) -> Outcome {
        let Some(ws) = ws else {
            return Outcome::Error("워크스페이스 위치를 알 수 없습니다".into());
        };
        let dir = match card {
            Some(c) => ws.join(c),
            None => ws.to_path_buf(),
        };
        let r = if cfg!(target_os = "macos") {
            let mut c = std::process::Command::new("open");
            if terminal {
                c.args(["-a", "Terminal"]);
            }
            c.arg(&dir).spawn()
        } else {
            std::process::Command::new("xdg-open").arg(&dir).spawn()
        };
        match r {
            Ok(_) => Outcome::Info(format!("열었습니다: {}", tilde(&dir.display().to_string()))),
            Err(e) => Outcome::Error(format!("열기 실패: {e}")),
        }
    }

    fn open_editor(&self, ws: Option<&Path>, card: &str, template: &str) -> Outcome {
        let Some(ws) = ws else {
            return Outcome::Error("워크스페이스 위치를 알 수 없습니다".into());
        };
        let dir = editor_target(&ws.join(card));
        let argv = jc_client_core::filetools::editor_argv(template, &dir.display().to_string());
        let Some((prog, args)) = argv.split_first() else {
            return Outcome::Error("편집기 명령이 비어 있습니다".into());
        };
        match std::process::Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                // 편집기 실행기는 곧 끝난다. 좀비가 남지 않게 기다려 준다.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                Outcome::Info(format!(
                    "편집기로 열었습니다: {}",
                    tilde(&dir.display().to_string())
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outcome::Error(format!(
                "편집기 {prog}를 찾지 못했습니다(설정 › 일반에서 명령을 바꾸세요)"
            )),
            Err(e) => Outcome::Error(format!("편집기 열기 실패: {e}")),
        }
    }

    fn latest_release_tag(&self) -> anyhow::Result<String> {
        latest_release_tag()
    }

    fn run_update(&self) -> Outcome {
        let exe = std::env::current_exe().ok();
        let cli = exe
            .as_ref()
            .and_then(|e| e.parent())
            .map(|d| d.join("jadecode"))
            .filter(|p| p.exists())
            .unwrap_or_else(|| std::path::PathBuf::from("jadecode"));
        let mut cmd = std::process::Command::new(&cli);
        cmd.arg("update");
        // 지금 실행 중인 앱 번들을 갈아 끼우게 한다(/Applications 밖에 둔 경우 포함).
        if let Some(app) = exe.as_ref().and_then(|e| {
            e.ancestors()
                .find(|a| a.extension().is_some_and(|x| x == "app"))
        }) {
            cmd.env("JADECODE_APP", app);
        }
        match cmd.output() {
            Ok(o) if o.status.success() => {
                Outcome::Info("업데이트를 설치했습니다. 앱을 다시 시작하면 적용됩니다".into())
            }
            Ok(o) => Outcome::Error(format!(
                "업데이트 실패: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            )),
            Err(e) => Outcome::Error(format!("업데이트 실패: {e}")),
        }
    }
}

/// 편집기로 열 폴더: 카드에 레포 워크트리가 하나면 그 워크트리, 아니면 카드 폴더.
pub fn editor_target(card_dir: &Path) -> std::path::PathBuf {
    let trees: Vec<std::path::PathBuf> = std::fs::read_dir(card_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join(".git").exists())
                .collect()
        })
        .unwrap_or_default();
    match trees.as_slice() {
        [one] => one.clone(),
        _ => card_dir.to_path_buf(),
    }
}

/// 홈 폴더를 `~`로 줄인다.
pub fn tilde(p: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p.to_string(),
    }
}

/// GitHub에서 초안이 아닌 최신 릴리즈 태그를 읽는다(curl 사용, 10초 제한).
fn latest_release_tag() -> anyhow::Result<String> {
    let out = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            "User-Agent: jadecode-app",
            "https://api.github.com/repos/jadewisemann/jadecode/releases?per_page=5",
        ])
        .output()?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .find_map(|r| r["tag_name"].as_str().map(String::from))
        .ok_or_else(|| anyhow::anyhow!("릴리즈를 찾지 못했습니다"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_the_single_worktree_with_the_template() {
        let d = std::env::temp_dir().join(format!("jc-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let card = d.join("work/p/c1");
        std::fs::create_dir_all(card.join("api")).unwrap();
        std::fs::write(card.join("api/.git"), "gitdir: x").unwrap();
        std::fs::create_dir_all(d.join("work/p/c2/a")).unwrap();
        std::fs::create_dir_all(d.join("work/p/c2/b")).unwrap();
        std::fs::write(d.join("work/p/c2/a/.git"), "gitdir: x").unwrap();
        std::fs::write(d.join("work/p/c2/b/.git"), "gitdir: x").unwrap();
        assert_eq!(editor_target(&card), card.join("api"));
        assert_eq!(editor_target(&d.join("work/p/c2")), d.join("work/p/c2"));
        // 받은 인자를 파일에 쓰는 가짜 편집기.
        let fake = d.join("fake-editor");
        let out = d.join("opened.txt");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\necho \"$@\" > {}\n", out.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let r = DesktopHost.open_editor(
            Some(&d),
            "work/p/c1",
            &format!("{} --wait {{path}}", fake.display()),
        );
        assert!(matches!(r, Outcome::Info(_)), "{r:?}");
        let mut got = String::new();
        for _ in 0..100 {
            got = std::fs::read_to_string(&out).unwrap_or_default();
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(got.trim(), format!("--wait {}", card.join("api").display()));
        let r = DesktopHost.open_editor(Some(&d), "work/p/c1", "no-such-editor-xyz {path}");
        assert!(
            matches!(&r, Outcome::Error(e) if e.contains("찾지 못했습니다")),
            "{r:?}"
        );
        assert!(matches!(
            DesktopHost.open_editor(None, "work/p/c1", "code"),
            Outcome::Error(_)
        ));
    }
}
