//! 데스크톱(같은 컴퓨터에 워크스페이스가 있는 앱)의 플랫폼 동작.
//!
//! 폴더 열기, 로컬 git diff, 업데이트 확인·설치는 서버가 아니라 이 컴퓨터에서 한다.
//! 휴대폰·원격 클라이언트는 [`jc_client_core::NoHost`]를 쓴다.

use jc_client_core::controller::{Host, Outcome};
use std::path::Path;

/// GPUI·nsh 데스크톱 앱이 쓰는 호스트.
pub struct DesktopHost;

impl Host for DesktopHost {
    fn load_diff(&self, ws: Option<&Path>, card: &str) -> Outcome {
        let Some(ws) = ws else {
            return Outcome::Error("워크스페이스 위치를 몰라 변경사항을 읽지 못했습니다".into());
        };
        let text = crate::local_diff::collect_diff(&ws.join(card), 4000);
        Outcome::Diff {
            card: card.to_string(),
            text,
        }
    }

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
