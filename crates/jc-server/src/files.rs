//! 파일을 다루는 기능 셋(다른 ADE에서 온 기능).
//!
//! - **파일 보기**(`file_browser`): 카드 폴더(레포 워크트리와 `task.md`) 안을 한 폴더씩 읽는다
//!   (`files.list`, 펼칠 때마다 부른다). `files.read`는 파일 하나를 미리 보기 좋게 준다: 마크다운·글은
//!   글로(앞 256KB), 그림은 base64로, 그 밖에는 "이진 파일"이라고만. 카드 폴더 밖(`..`, 밖을 가리키는
//!   링크)은 읽지 않고 `.git`은 보이지 않는다.
//! - **파일 첨부**(`attachments`): `attach.put`이 받은 바이트를 카드 폴더의 `attachments/`(카드가
//!   없으면 프로젝트 폴더의 `attachments/`)에 쓰고 절대 경로를 돌려준다. 앱은 그 경로를 말 끝에
//!   "첨부:" 아래에 붙여 보낸다. 워커는 카드 폴더를, 오케스트레이터는 프로젝트 폴더를 읽을 수 있으니
//!   권한을 더 묻지 않고 읽는다.
//! - **봇 기억 파일**(`bot_memory`): `bots/<봇>/memory/*.md`를 보고 고친다(`memory.list`·`get`·`put`).
//!   깃발이 켜져 있으면 봇을 띄울 때 기억 폴더를 함께 열고 브리프에 `MEMORY.md`를 붙여, 봇이 읽고
//!   배운 것을 덧붙이게 한다.
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고 브리프·폴더도 예전 그대로다.

use crate::projects::need;
use crate::rpc::Error;
use crate::server::{require_str, resolve_card, Shared};
use jc_core::features::ids;
use jc_core::NewEvent;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// 한 폴더에서 돌려주는 가장 많은 항목 수.
const MAX_ENTRIES: usize = 1000;
/// 글로 보여 주는 앞부분.
const TEXT_MAX: usize = 256 * 1024;
/// 미리 보는 그림의 가장 큰 크기.
const IMAGE_MAX: u64 = 8 * 1024 * 1024;
/// 첨부 하나의 가장 큰 크기.
pub const ATTACH_MAX: usize = 10 * 1024 * 1024;
/// 기억 파일 하나의 가장 큰 크기.
const MEMORY_MAX: usize = 256 * 1024;
/// 브리프에 붙이는 `MEMORY.md` 앞부분(글자 수).
const MEMORY_BRIEF_CHARS: usize = 4000;

// =====================================================================
// 공용
// =====================================================================

/// `base` 안의 상대 경로 `rel`을 실제 경로로. `..`·절대 경로·밖을 가리키는 링크는 거절한다.
fn inside(base: &Path, rel: &str) -> Result<PathBuf, Error> {
    let rel = rel.trim_matches('/');
    if rel.contains('\\') || rel.contains('\0') {
        return Err(Error::invalid_params("잘못된 경로"));
    }
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) if n != ".git" => {}
            Component::CurDir => {}
            _ => return Err(Error::invalid_params("카드 폴더 밖은 볼 수 없습니다")),
        }
    }
    let base_c = base
        .canonicalize()
        .map_err(|_| Error::invalid_params("폴더가 없습니다"))?;
    let full = base_c.join(rel);
    let canon = full
        .canonicalize()
        .map_err(|_| Error::invalid_params(format!("없는 파일: {rel}")))?;
    if !canon.starts_with(&base_c) {
        return Err(Error::invalid_params("카드 폴더 밖은 볼 수 없습니다"));
    }
    Ok(canon)
}

/// 이름으로 본 미리보기 종류와 MIME.
fn kind_of(name: &str) -> (&'static str, &'static str) {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => ("markdown", "text/markdown"),
        "png" => ("image", "image/png"),
        "jpg" | "jpeg" => ("image", "image/jpeg"),
        "gif" => ("image", "image/gif"),
        "webp" => ("image", "image/webp"),
        "bmp" => ("image", "image/bmp"),
        "svg" => ("image", "image/svg+xml"),
        "ico" => ("image", "image/x-icon"),
        "pdf" => ("binary", "application/pdf"),
        _ => ("text", "text/plain"),
    }
}

fn mtime_ms(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// =====================================================================
// 파일 보기
// =====================================================================

/// `files.list {card, dir=""}` → `{card, dir, entries: [{name, path, dir, size}], truncated}`.
pub async fn rpc_list(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::FILE_BROWSER)?;
    let card = resolve_card(&sh, &require_str(params, "card")?)?;
    let dir = params["dir"].as_str().unwrap_or("").to_string();
    let base = sh.root.join(&card);
    tokio::task::spawn_blocking(move || list_dir(&base, &card, &dir))
        .await
        .map_err(crate::server::blocking_err)?
}

fn list_dir(base: &Path, card: &str, dir: &str) -> Result<Value, Error> {
    let at = inside(base, dir)?;
    if !at.is_dir() {
        return Err(Error::invalid_params(format!("폴더가 아닙니다: {dir}")));
    }
    let rd = std::fs::read_dir(&at).map_err(|e| Error::internal(e.to_string()))?;
    let mut items: Vec<(bool, String, u64)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name == ".git" {
                return None;
            }
            // 링크는 따라가서 본다(밖을 가리키면 펼치거나 읽을 때 거절된다).
            let meta = std::fs::metadata(e.path()).ok()?;
            Some((
                meta.is_dir(),
                name,
                if meta.is_dir() { 0 } else { meta.len() },
            ))
        })
        .collect();
    // 폴더 먼저, 그다음 이름 순(대소문자 무시).
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    let truncated = items.len() > MAX_ENTRIES;
    items.truncate(MAX_ENTRIES);
    let prefix = dir.trim_matches('/');
    let entries: Vec<Value> = items
        .into_iter()
        .map(|(is_dir, name, size)| {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            json!({"name": name, "path": path, "dir": is_dir, "size": size})
        })
        .collect();
    Ok(json!({"card": card, "dir": prefix, "entries": entries, "truncated": truncated}))
}

/// `files.read {card, path}` → `{card, path, kind, mime, size, text?, data?, truncated}`.
/// `kind`: markdown | text | image | binary | too_large.
pub async fn rpc_read(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::FILE_BROWSER)?;
    let card = resolve_card(&sh, &require_str(params, "card")?)?;
    let rel = require_str(params, "path")?;
    let base = sh.root.join(&card);
    tokio::task::spawn_blocking(move || read_file(&base, &card, &rel))
        .await
        .map_err(crate::server::blocking_err)?
}

fn read_file(base: &Path, card: &str, rel: &str) -> Result<Value, Error> {
    let p = inside(base, rel)?;
    let meta = std::fs::metadata(&p).map_err(|e| Error::internal(e.to_string()))?;
    if meta.is_dir() {
        return Err(Error::invalid_params(format!("폴더입니다: {rel}")));
    }
    let size = meta.len();
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let (kind, mime) = kind_of(&name);
    let rel = rel.trim_matches('/');
    let mut out = json!({"card": card, "path": rel, "kind": kind, "mime": mime, "size": size,
                         "truncated": false});
    match kind {
        "image" => {
            if size > IMAGE_MAX {
                out["kind"] = json!("too_large");
            } else {
                let bytes = std::fs::read(&p).map_err(|e| Error::internal(e.to_string()))?;
                out["data"] = json!(jc_proto::b64::encode(&bytes));
            }
        }
        "binary" => {}
        _ => {
            use std::io::Read;
            let mut f = std::fs::File::open(&p).map_err(|e| Error::internal(e.to_string()))?;
            let mut buf = Vec::with_capacity(TEXT_MAX.min(size as usize) + 1);
            f.by_ref()
                .take(TEXT_MAX as u64)
                .read_to_end(&mut buf)
                .map_err(|e| Error::internal(e.to_string()))?;
            if buf[..buf.len().min(8192)].contains(&0) {
                out["kind"] = json!("binary");
                out["mime"] = json!("application/octet-stream");
            } else {
                // 잘린 자리에서 글자가 깨지지 않게 끝의 덜 온 UTF-8을 버린다.
                let text = match String::from_utf8(buf) {
                    Ok(t) => t,
                    Err(e) => {
                        let valid = e.utf8_error().valid_up_to();
                        let mut b = e.into_bytes();
                        if b.len() - valid < 4 {
                            b.truncate(valid);
                        }
                        String::from_utf8_lossy(&b).to_string()
                    }
                };
                out["text"] = json!(text);
                out["truncated"] = json!(size > TEXT_MAX as u64);
            }
        }
    }
    Ok(out)
}

// =====================================================================
// 파일 첨부
// =====================================================================

/// 파일 이름을 쓸 수 있게 다듬는다(폴더 조각·조절 문자·앞의 점을 뺀다).
pub fn safe_name(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let t: String = leaf
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = t.trim().trim_start_matches('.').to_string();
    let t: String = t
        .chars()
        .rev()
        .take(80)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if t.is_empty() {
        "file".into()
    } else {
        t
    }
}

/// `attach.put {card? | project, name, data(base64)}` → `{file: {name, path, rel, size, mime}}`.
pub async fn rpc_attach(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::ATTACHMENTS)?;
    let name = safe_name(&require_str(params, "name")?);
    let data = params["data"]
        .as_str()
        .ok_or_else(|| Error::invalid_params("params.data required"))?;
    if data.len() > ATTACH_MAX / 3 * 4 + 8 {
        return Err(Error::refused(
            format!("파일이 너무 큽니다(최대 {}MB)", ATTACH_MAX / 1024 / 1024),
            "too_large",
        ));
    }
    let bytes = jc_proto::b64::decode(data).ok_or_else(|| Error::invalid_params("bad base64"))?;
    if bytes.len() > ATTACH_MAX {
        return Err(Error::refused(
            format!("파일이 너무 큽니다(최대 {}MB)", ATTACH_MAX / 1024 / 1024),
            "too_large",
        ));
    }
    let dir_rel = match params["card"].as_str().filter(|s| !s.is_empty()) {
        Some(c) => format!("{}/attachments", resolve_card(&sh, c)?),
        None => {
            let p = require_str(params, "project")?;
            if p.is_empty() || p.contains('/') || p == "." || p == ".." {
                return Err(Error::invalid_params("bad project"));
            }
            if !sh.root.join("work").join(&p).is_dir() {
                return Err(Error::invalid_params(format!("no such project: {p}")));
            }
            format!("work/{p}/attachments")
        }
    };
    let id = jc_core::ulid::new_id().to_lowercase();
    let file = format!("{}-{name}", &id[id.len() - 6..]);
    let rel = format!("{dir_rel}/{file}");
    let abs = sh.root.join(&rel);
    let size = bytes.len();
    let (_, mime) = kind_of(&name);
    let mime = jc_core_mime(&bytes).unwrap_or(mime);
    let target = abs.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        if let Some(d) = target.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&target, bytes)
    })
    .await
    .map_err(crate::server::blocking_err)?
    .map_err(|e| Error::internal(e.to_string()))?;
    Ok(
        json!({"file": {"name": name, "path": abs.display().to_string(), "rel": rel,
                       "size": size, "mime": mime}}),
    )
}

/// 바이트 머리로 본 그림 MIME(이름이 틀려도 그림이면 그림이라고 알린다).
fn jc_core_mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// 첨부를 켰을 때 봇 브리프 덧말.
pub fn attach_brief() -> &'static str {
    "\n\n## 첨부 파일\n\n사람이 파일이나 그림을 붙이면 말 끝의 `첨부:` 아래에 절대 경로가 온다. \
     일을 시작하기 전에 Read 도구로 읽어라(그림도 읽을 수 있다).\n"
}

// =====================================================================
// 봇 기억 파일
// =====================================================================

/// 기억 파일 이름으로 쓸 수 있는가(`MEMORY.md`, `soul.md` 같은 것).
pub fn valid_memory_name(n: &str) -> bool {
    n.len() <= 80
        && n.ends_with(".md")
        && n.len() > 3
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn bot_dir(root: &Path, bot: &str) -> Result<PathBuf, Error> {
    if !crate::access::valid_bot_name(bot) {
        return Err(Error::invalid_params(format!("no such bot: {bot}")));
    }
    let d = root.join("bots").join(bot);
    if !d.is_dir() {
        return Err(Error::invalid_params(format!("no such bot: {bot}")));
    }
    Ok(d)
}

/// 봇 기억 폴더의 `.md` 파일(이름 순).
pub fn memory_files(dir: &Path) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<(String, u64, u64)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let m = e.metadata().ok()?;
            (m.is_file() && valid_memory_name(&name)).then(|| (name, m.len(), mtime_ms(&m)))
        })
        .collect();
    v.sort();
    v.into_iter()
        .map(|(name, size, ms)| json!({"name": name, "size": size, "mtime_ms": ms}))
        .collect()
}

/// `memory.list` → `{bots: [{bot, dir, files: [{name, size, mtime_ms}]}]}`.
pub async fn rpc_memory_list(sh: Arc<Shared>) -> Result<Value, Error> {
    need(&sh, ids::BOT_MEMORY)?;
    let root = sh.root.clone();
    let bots = tokio::task::spawn_blocking(move || {
        let Ok(rd) = std::fs::read_dir(root.join("bots")) else {
            return vec![];
        };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .filter(|e| e.path().join("bot.toml").is_file())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| crate::access::valid_bot_name(n))
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|b| {
                let dir = root.join("bots").join(&b).join("memory");
                json!({"bot": b, "dir": dir.display().to_string(), "files": memory_files(&dir)})
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(crate::server::blocking_err)?;
    Ok(json!({"bots": bots}))
}

/// `memory.get {bot, file}` → `{bot, file, text, exists}`. 없는 파일은 빈 글(`exists: false`).
pub async fn rpc_memory_get(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::BOT_MEMORY)?;
    let bot = require_str(params, "bot")?;
    let file = require_str(params, "file")?;
    if !valid_memory_name(&file) {
        return Err(Error::invalid_params(format!("bad file name: {file}")));
    }
    let dir = bot_dir(&sh.root, &bot)?.join("memory");
    let (text, exists) = match read_regular(&dir, &file) {
        Ok(t) => (t, true),
        Err(_) => (String::new(), false),
    };
    Ok(json!({"bot": bot, "file": file, "text": text, "exists": exists}))
}

/// `memory.put {bot, file, text}` → `{bot, file, size}`. `memory.saved`(global)를 남긴다.
pub async fn rpc_memory_put(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::BOT_MEMORY)?;
    let bot = require_str(params, "bot")?;
    let file = require_str(params, "file")?;
    if !valid_memory_name(&file) {
        return Err(Error::invalid_params(format!(
            "파일 이름은 영문·숫자로 된 .md여야 합니다: {file}"
        )));
    }
    let text = params["text"]
        .as_str()
        .ok_or_else(|| Error::invalid_params("params.text required"))?
        .to_string();
    if text.len() > MEMORY_MAX {
        return Err(Error::refused(
            "기억 파일이 너무 깁니다(최대 256KB)",
            "too_large",
        ));
    }
    let dir = bot_dir(&sh.root, &bot)?.join("memory");
    std::fs::create_dir_all(&dir).map_err(|e| Error::internal(e.to_string()))?;
    let p = dir.join(&file);
    let tmp = dir.join(format!(".{file}.tmp-{}", jc_core::ulid::new_id()));
    std::fs::write(&tmp, &text).map_err(|e| Error::internal(e.to_string()))?;
    std::fs::rename(&tmp, &p).map_err(|e| Error::internal(e.to_string()))?;
    let size = text.len();
    sh.append(vec![NewEvent::new(
        "global",
        "memory.saved",
        json!({"bot": bot, "file": file, "size": size}),
    )])
    .await?;
    Ok(json!({"bot": bot, "file": file, "size": size}))
}

/// 폴더 `dir` 안의 보통 파일 `name`만 읽는다. 파일이나 폴더가 심볼릭 링크면 거절한다(봇이 쓸 수
/// 있는 폴더에 링크를 심어 서버의 다른 파일을 읽게 하지 못하게).
pub fn read_regular(dir: &Path, name: &str) -> std::io::Result<String> {
    let refuse = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file");
    if std::fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(refuse());
    }
    let p = dir.join(name);
    if !std::fs::symlink_metadata(&p)?.is_file() {
        return Err(refuse());
    }
    std::fs::read_to_string(p)
}

/// 기억을 켰을 때 봇 브리프 덧말: 기억 폴더와 `MEMORY.md` 앞부분.
pub fn memory_brief(bot_dir: &Path) -> String {
    let dir = bot_dir.join("memory");
    let mut s = String::from("\n\n## 기억 파일\n\n");
    s.push_str(&format!(
        "너의 기억 폴더는 `{}`다. 일을 시작할 때 읽고, 다음에도 쓸 만한 것(이 저장소의 규칙, 사람이 \
         좋아하는 방식, 자주 틀리는 곳)을 배우면 `MEMORY.md`에 한두 줄로 덧붙여라. 길게 쓰지 않는다. \
         사람도 이 파일을 보고 고친다.\n",
        dir.display()
    ));
    let files = memory_files(&dir);
    let others: Vec<&str> = files
        .iter()
        .filter_map(|f| f["name"].as_str())
        .filter(|n| *n != "MEMORY.md")
        .collect();
    if !others.is_empty() {
        s.push_str(&format!("다른 기억 파일: {}\n", others.join(", ")));
    }
    match read_regular(&dir, "MEMORY.md") {
        Ok(t) if !t.trim().is_empty() => {
            let cut: String = t.chars().take(MEMORY_BRIEF_CHARS).collect();
            s.push_str("\n### 지금 MEMORY.md\n\n");
            s.push_str(cut.trim_end());
            if t.chars().count() > MEMORY_BRIEF_CHARS {
                s.push_str("\n…(뒤는 파일에서 읽어라)");
            }
            s.push('\n');
        }
        _ => s.push_str("(아직 `MEMORY.md`가 없다. 배운 것이 생기면 만든다)\n"),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kinds() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\x\\shot 1.png"), "shot 1.png");
        assert_eq!(safe_name(".env"), "env");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("a\nb?.txt"), "a_b_.txt");
        assert!(valid_memory_name("MEMORY.md"));
        assert!(valid_memory_name("soul-2.md"));
        assert!(!valid_memory_name("../x.md"));
        assert!(!valid_memory_name(".hidden.md"));
        assert!(!valid_memory_name("a.txt"));
        assert!(!valid_memory_name(".md"));
        assert_eq!(kind_of("README.md").0, "markdown");
        assert_eq!(kind_of("a.PNG"), ("image", "image/png"));
        assert_eq!(kind_of("main.rs").0, "text");
    }

    #[test]
    fn read_regular_refuses_links() {
        let d = jc_core::short_temp_root("jcreg");
        let mem = d.join("memory");
        std::fs::create_dir_all(&mem).unwrap();
        std::fs::write(mem.join("a.md"), "ok").unwrap();
        std::fs::write(d.join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(d.join("secret.txt"), mem.join("b.md")).unwrap();
        std::os::unix::fs::symlink(&mem, d.join("linked")).unwrap();
        assert_eq!(read_regular(&mem, "a.md").unwrap(), "ok");
        assert!(read_regular(&mem, "b.md").is_err());
        assert!(read_regular(&d.join("linked"), "a.md").is_err());
        assert!(read_regular(&mem, "none.md").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inside_refuses_escape() {
        let d = jc_core::short_temp_root("jcfiles");
        let card = d.join("card");
        std::fs::create_dir_all(card.join("api/src")).unwrap();
        std::fs::write(card.join("api/src/a.rs"), "fn a() {}").unwrap();
        std::fs::write(d.join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(d.join("secret.txt"), card.join("link.txt")).unwrap();
        assert!(inside(&card, "api/src/a.rs").is_ok());
        assert!(inside(&card, "").is_ok());
        assert!(inside(&card, "../secret.txt").is_err());
        assert!(inside(&card, "/etc/passwd").is_err());
        assert!(inside(&card, "link.txt").is_err());
        assert!(inside(&card, "api/.git").is_err());
        let v = list_dir(&card, "work/p/c", "").unwrap();
        let names: Vec<&str> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["api", "link.txt"]);
        let r = read_file(&card, "work/p/c", "api/src/a.rs").unwrap();
        assert_eq!(r["kind"], "text");
        assert_eq!(r["text"], "fn a() {}");
    }
}
