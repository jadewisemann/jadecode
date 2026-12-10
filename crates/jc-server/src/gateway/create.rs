//! 원격으로 워크스페이스를 만든다. 허용한 폴더(`roots`) 바로 아래에만 만든다.

use super::store::{self, Config, Paths};
use anyhow::{bail, Context, Result};
use jc_core::proto::body::{RemoteFrom, WorkspaceCreated};
use jc_core::NewEvent;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `git clone`을 기다리는 최대 시간.
const CLONE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// 만들기 요청.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct CreateReq {
    /// 보이는 이름.
    pub name: String,
    /// 폴더 이름(비었으면 이름에서 만든다).
    #[serde(default)]
    pub folder: String,
    /// 만들 곳(허용한 폴더 중 하나와 같아야 한다).
    pub root: String,
    /// 이 주소를 `git clone`한다.
    #[serde(default)]
    pub clone: String,
    /// 빈 git 저장소로 시작한다(clone이 없을 때).
    #[serde(default)]
    pub git_init: bool,
}

/// 폴더 이름 규칙: 영문 소문자·숫자·`-`·`_`, 64자 이내, 점으로 시작하지 않는다.
pub fn folder_name(req: &CreateReq) -> Result<String> {
    let raw = if req.folder.trim().is_empty() {
        jc_core::workspace::slugify(&req.name)
    } else {
        req.folder.trim().to_string()
    };
    if raw.is_empty() {
        bail!("폴더 이름을 영문·숫자로 정해 주세요");
    }
    let ok = raw.len() <= 64
        && !raw.starts_with('.')
        && !raw.starts_with('-')
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("폴더 이름은 영문·숫자·-·_ 64자 이내여야 합니다: {raw:?}");
    }
    Ok(raw)
}

/// 허용한 폴더 중 요청한 것(정규화한 경로). 없는 기본 폴더는 만든다.
pub fn pick_root(cfg: &Config, want: &str) -> Result<PathBuf> {
    let want = want.trim();
    if want.contains("..") {
        bail!("허용하지 않는 위치입니다");
    }
    for r in cfg.root_dirs() {
        if r.display().to_string() != want {
            continue;
        }
        if !r.exists() {
            std::fs::create_dir_all(&r)
                .with_context(|| format!("만들 수 없다: {}", r.display()))?;
        }
        return std::fs::canonicalize(&r).with_context(|| format!("없다: {}", r.display()));
    }
    bail!("허용한 폴더가 아닙니다: {want}")
}

/// clone 주소 검사: https·ssh·`git@호스트:경로`만, 자격 증명이 든 주소는 받지 않는다.
pub fn check_clone_url(url: &str) -> Result<()> {
    let u = url.trim();
    if u.starts_with('-') || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("받을 수 없는 주소입니다");
    }
    let rest = if let Some(r) = u.strip_prefix("https://") {
        r
    } else if let Some(r) = u.strip_prefix("ssh://") {
        r
    } else if let Some(r) = u.strip_prefix("git@") {
        if !r.contains(':') {
            bail!("git@호스트:경로 모양이어야 합니다");
        }
        return Ok(());
    } else {
        bail!("https://, ssh://, git@ 주소만 받습니다");
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() {
        bail!("호스트가 없습니다");
    }
    // ssh://git@host 는 사용자 이름만 있는 경우라 괜찮다. https의 사용자:비밀은 일지에 남으면 안 된다.
    if u.starts_with("https://") && host.contains('@') {
        bail!("자격 증명이 든 주소는 받지 않습니다");
    }
    if host.contains(':')
        && host
            .split_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
    {
        bail!("자격 증명이 든 주소는 받지 않습니다");
    }
    Ok(())
}

/// 워크스페이스를 만들고 목록에 넣는다. 돌려주는 값은 정규화한 경로.
pub async fn create(
    paths: &Paths,
    cfg: &Config,
    req: &CreateReq,
    remote: RemoteFrom,
) -> Result<PathBuf> {
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        bail!("이름을 80자 이내로 적어 주세요");
    }
    let folder = folder_name(req)?;
    let root = pick_root(cfg, &req.root)?;
    let target = root.join(&folder);
    if std::fs::symlink_metadata(&target).is_ok() {
        bail!("이미 있는 폴더입니다: {}", target.display());
    }
    let clone = req.clone.trim();
    if !clone.is_empty() {
        check_clone_url(clone)?;
        git_clone(clone, &target).await?;
    } else {
        // 바로 아래 한 단계만 만든다(있으면 실패한다).
        std::fs::create_dir(&target)
            .with_context(|| format!("만들 수 없다: {}", target.display()))?;
    }
    let done = finish(paths, &root, &target, name, clone, req.git_init, remote).await;
    if done.is_err() {
        // 반쯤 만든 폴더를 남기지 않는다(허용한 폴더 바로 아래, 방금 만든 것만).
        if target.parent() == Some(root.as_path()) {
            let _ = std::fs::remove_dir_all(&target);
        }
    }
    done
}

async fn finish(
    paths: &Paths,
    root: &Path,
    target: &Path,
    name: &str,
    clone: &str,
    git_init: bool,
    remote: RemoteFrom,
) -> Result<PathBuf> {
    // 심볼릭 링크로 허용한 폴더 밖을 가리키지 않는지 다시 본다.
    let real = std::fs::canonicalize(target)?;
    if real.parent() != Some(root) {
        bail!("허용한 폴더 밖입니다: {}", real.display());
    }
    let do_init = clone.is_empty() && git_init;
    if do_init {
        let out = tokio::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&real)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .context("git을 찾을 수 없다")?;
        if !out.status.success() {
            bail!(
                "git init 실패: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    let r2 = real.clone();
    let name2 = name.to_string();
    let body = WorkspaceCreated {
        name: name.to_string(),
        path: real.display().to_string(),
        clone: (!clone.is_empty()).then(|| clone.to_string()),
        git_init: do_init.then_some(true),
        remote: Some(remote),
    };
    tokio::task::spawn_blocking(move || -> Result<()> {
        let (ws, _) = jc_core::Workspace::init(&r2, &name2)?;
        let mut st = ws.store()?;
        st.append(vec![NewEvent::typed("global", &body)])?;
        if st.has_pending() {
            st.flush_sync()?;
        }
        Ok(())
    })
    .await??;
    store::register(paths, &real)?;
    Ok(real)
}

async fn git_clone(url: &str, target: &Path) -> Result<()> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args([
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.file.allow=never",
        "clone",
        "--quiet",
        "--",
        url,
    ])
    .arg(target)
    .env("GIT_TERMINAL_PROMPT", "0")
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true);
    let out = tokio::time::timeout(CLONE_TIMEOUT, cmd.output())
        .await
        .context("git clone이 너무 오래 걸렸다")?
        .context("git을 찾을 수 없다")?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(target);
        bail!(
            "git clone 실패: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(name: &str, folder: &str) -> CreateReq {
        CreateReq {
            name: name.into(),
            folder: folder.into(),
            ..Default::default()
        }
    }

    #[test]
    fn folder_names_stay_one_plain_segment() {
        assert_eq!(folder_name(&req("My App", "")).unwrap(), "my-app");
        assert_eq!(folder_name(&req("x", "api_2")).unwrap(), "api_2");
        for bad in ["..", "../x", "a/b", ".hidden", "-x", "a b"] {
            assert!(folder_name(&req("x", bad)).is_err(), "{bad}");
        }
        assert!(folder_name(&req("한글", "")).is_err());
    }

    #[test]
    fn clone_urls_are_checked() {
        for ok in [
            "https://github.com/a/b.git",
            "ssh://git@github.com/a/b",
            "git@github.com:a/b.git",
        ] {
            assert!(check_clone_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "-uhttps://x",
            "file:///etc",
            "/tmp/repo",
            "ext::sh -c x",
            "https://user:tok@github.com/a/b",
            "https://",
        ] {
            assert!(check_clone_url(bad).is_err(), "{bad}");
        }
    }
}
