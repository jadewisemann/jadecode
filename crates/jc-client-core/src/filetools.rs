//! 파일을 다루는 기능 다섯의 클라이언트 쪽 모양과 RPC: 편집기로 열기(`open_in_editor`), 워크트리
//! 정리(`worktree_cleanup`), 파일 보기(`file_browser`), 파일 첨부(`attachments`), 봇 기억 파일
//! (`bot_memory`). 서버는 `jc_server::files`·`jc_server::wtclean`.
//!
//! 편집기로 열기만 서버를 거치지 않는다: 폴더 열기처럼 이 컴퓨터의 [`crate::controller::Host`]가
//! 명령 틀(기본 `code {path}`)로 편집기를 띄운다.

use crate::board::Board;
use crate::controller::{Action, Outcome};
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

/// 편집기 명령 틀의 기본값. `{path}`가 카드 워크트리로 바뀐다.
pub const DEFAULT_EDITOR: &str = "code {path}";
/// 첨부 하나의 가장 큰 크기(서버 `jc_server::files::ATTACH_MAX`와 같다).
pub const ATTACH_MAX: usize = 10 * 1024 * 1024;
/// prefs.json의 키.
pub const EDITOR_PREF: &str = "editor_cmd";

/// 명령 틀을 실행할 인자 목록으로. `{path}`가 없으면 끝에 경로를 붙인다. 빈 틀이면 기본값.
pub fn editor_argv(template: &str, path: &str) -> Vec<String> {
    let t = if template.trim().is_empty() {
        DEFAULT_EDITOR
    } else {
        template
    };
    let mut args = crate::agentops::split_args(t);
    if args.iter().any(|a| a.contains("{path}")) {
        for a in &mut args {
            *a = a.replace("{path}", path);
        }
    } else {
        args.push(path.to_string());
    }
    args
}

/// 바이트 수를 읽기 좋게(1.2 MB).
pub fn bytes_label(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.0} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / K / K)
    } else {
        format!("{:.1} GB", f / K / K / K)
    }
}

/// 지난 시간을 날 단위로(오늘 · 3일).
pub fn age_label(ms: u64) -> String {
    let days = ms / 86_400_000;
    match days {
        0 => "오늘".into(),
        d => format!("{d}일 지남"),
    }
}

// =====================================================================
// 모양
// =====================================================================

/// 폴더의 한 항목.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FileEntry {
    pub name: String,
    /// 카드 폴더 기준 경로.
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

/// 미리 볼 파일 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FileBody {
    pub path: String,
    /// markdown | text | image | binary | too_large
    pub kind: String,
    pub mime: String,
    pub size: u64,
    pub text: Option<String>,
    /// 그림 바이트(base64).
    pub data: Option<String>,
    pub truncated: bool,
}

impl FileBody {
    /// 그림이면 `data:` 주소.
    pub fn data_uri(&self) -> Option<String> {
        self.data
            .as_ref()
            .filter(|_| self.kind == "image")
            .map(|d| format!("data:{};base64,{d}", self.mime))
    }
}

/// 서버에 올린 첨부.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AttachedFile {
    pub name: String,
    /// 서버 머신의 절대 경로(봇이 읽는다).
    pub path: String,
    pub rel: String,
    pub size: u64,
    pub mime: String,
}

/// 말 끝에 첨부 경로를 붙인다. 첨부가 없으면 그대로.
pub fn with_attachments(text: &str, files: &[AttachedFile]) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    let mut s = text.trim_end().to_string();
    s.push_str("\n\n첨부:\n");
    for f in files {
        s.push_str(&format!(
            "- {} ({}, {})\n",
            f.path,
            f.mime,
            bytes_label(f.size)
        ));
    }
    s.trim_end().to_string()
}

/// 정리할 수 있는 워크트리.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WorktreeEntry {
    pub path: String,
    pub rel: String,
    pub card: String,
    pub repo: String,
    /// done | missing | gone
    pub reason: String,
    pub branch: String,
    pub bytes: u64,
    pub age_ms: u64,
    pub dirty: bool,
    pub source: Option<String>,
}

impl WorktreeEntry {
    pub fn reason_label(&self) -> &'static str {
        match self.reason.as_str() {
            "done" => "끝난 카드",
            "missing" => "카드 없음",
            "gone" => "폴더 없음",
            _ => "정리 대상",
        }
    }
}

/// `worktrees.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WorktreeReport {
    pub entries: Vec<WorktreeEntry>,
    pub total_bytes: u64,
    pub auto_days: Option<u32>,
}

/// 기억 파일 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MemFile {
    pub name: String,
    pub size: u64,
    pub mtime_ms: u64,
}

/// 봇 하나의 기억 폴더.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BotMemory {
    pub bot: String,
    pub dir: String,
    pub files: Vec<MemFile>,
}

// =====================================================================
// RPC
// =====================================================================

impl Board {
    /// 카드 폴더의 한 폴더. `(항목, 잘렸는가)`.
    pub async fn files_list(&mut self, card: &str, dir: &str) -> Result<(Vec<FileEntry>, bool)> {
        let v = self
            .call("files.list", json!({"card": card, "dir": dir}))
            .await?;
        Ok((
            serde_json::from_value(v["entries"].clone()).unwrap_or_default(),
            v["truncated"].as_bool() == Some(true),
        ))
    }

    pub async fn files_read(&mut self, card: &str, path: &str) -> Result<FileBody> {
        let v = self
            .call("files.read", json!({"card": card, "path": path}))
            .await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    /// 첨부를 올린다(카드가 없으면 프로젝트 폴더에).
    pub async fn attach_put(
        &mut self,
        card: Option<&str>,
        project: &str,
        name: &str,
        data: &[u8],
    ) -> Result<AttachedFile> {
        let mut p = json!({"project": project, "name": name, "data": jc_proto::b64::encode(data)});
        if let Some(c) = card {
            p["card"] = json!(c);
        }
        let v = self.call("attach.put", p).await?;
        Ok(serde_json::from_value(v["file"].clone()).unwrap_or_default())
    }

    pub async fn worktrees(&mut self) -> Result<WorktreeReport> {
        let v = self.call("worktrees.list", json!({})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    /// 지운다. `(목록, 지운 수, 건너뛴 수, 늘어난 바이트)`.
    pub async fn worktrees_clean(
        &mut self,
        paths: &[String],
        force: bool,
    ) -> Result<(WorktreeReport, usize, usize, u64)> {
        let v = self
            .call("worktrees.clean", json!({"paths": paths, "force": force}))
            .await?;
        let removed = v["removed"].as_array().map(Vec::len).unwrap_or(0);
        let skipped = v["skipped"].as_array().map(Vec::len).unwrap_or(0);
        let freed = v["freed"].as_u64().unwrap_or(0);
        Ok((
            serde_json::from_value(v).unwrap_or_default(),
            removed,
            skipped,
            freed,
        ))
    }

    /// 자동 정리 날수. `(목록, 바로 지운 수)`.
    pub async fn worktrees_auto(&mut self, days: Option<u32>) -> Result<(WorktreeReport, usize)> {
        let v = self.call("worktrees.auto", json!({"days": days})).await?;
        let removed = v["removed"].as_array().map(Vec::len).unwrap_or(0);
        Ok((serde_json::from_value(v).unwrap_or_default(), removed))
    }

    pub async fn memory(&mut self) -> Result<Vec<BotMemory>> {
        let v = self.call("memory.list", json!({})).await?;
        Ok(serde_json::from_value(v["bots"].clone()).unwrap_or_default())
    }

    pub async fn memory_get(&mut self, bot: &str, file: &str) -> Result<String> {
        let v = self
            .call("memory.get", json!({"bot": bot, "file": file}))
            .await?;
        Ok(v["text"].as_str().unwrap_or("").to_string())
    }

    pub async fn memory_put(&mut self, bot: &str, file: &str, text: &str) -> Result<()> {
        self.call(
            "memory.put",
            json!({"bot": bot, "file": file, "text": text}),
        )
        .await?;
        Ok(())
    }
}

// =====================================================================
// 동작
// =====================================================================

/// 이 기능들의 동작을 서버에 보내고 결과를 만든다(컨트롤러가 부른다). 편집기는 컨트롤러가 호스트로 연다.
pub(crate) fn run(rt: &tokio::runtime::Runtime, b: &mut Board, a: Action) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| Outcome::Error(format!("{what}: {e:#}"));
    match a {
        Action::LoadDir { card, dir } => match rt.block_on(b.files_list(&card, &dir)) {
            Ok((entries, truncated)) => Outcome::FileDir {
                card,
                dir,
                entries,
                truncated,
            },
            Err(e) => fail("폴더 읽기 실패", e),
        },
        Action::ReadFile { card, path } => match rt.block_on(b.files_read(&card, &path)) {
            Ok(body) => Outcome::FileBody {
                card,
                body: Box::new(body),
            },
            Err(e) => fail("파일 읽기 실패", e),
        },
        Action::Attach {
            key,
            card,
            project,
            name,
            data,
        } => {
            let r = rt
                .block_on(b.attach_put(card.as_deref(), &project, &name, &data))
                .map_err(|e| format!("{e:#}"));
            Outcome::Attached {
                key,
                name,
                result: r,
            }
        }
        Action::LoadWorktrees => match rt.block_on(b.worktrees()) {
            Ok(report) => Outcome::Worktrees { report, note: None },
            Err(e) => fail("워크트리 읽기 실패", e),
        },
        Action::CleanWorktrees { paths, force } => {
            match rt.block_on(b.worktrees_clean(&paths, force)) {
                Ok((report, removed, skipped, freed)) => {
                    let note = match (removed, skipped) {
                        (0, 0) => "지울 것이 없습니다".to_string(),
                        (0, s) => format!("{s}개는 커밋하지 않은 변경이 있어 남겼습니다"),
                        (r, 0) => format!("워크트리 {r}개를 지웠습니다 · {}", bytes_label(freed)),
                        (r, s) => format!(
                            "워크트리 {r}개를 지웠습니다 · {} · {s}개는 남겼습니다",
                            bytes_label(freed)
                        ),
                    };
                    Outcome::Worktrees {
                        report,
                        note: Some(note),
                    }
                }
                Err(e) => fail("워크트리 지우기 실패", e),
            }
        }
        Action::SetWorktreeAuto(days) => match rt.block_on(b.worktrees_auto(days)) {
            Ok((report, removed)) => {
                let note = match (days, removed) {
                    (None, _) => "자동 정리를 껐습니다".to_string(),
                    (Some(d), 0) => format!("{d}일 지난 워크트리를 자동으로 지웁니다"),
                    (Some(d), r) => {
                        format!("{d}일 지난 워크트리를 자동으로 지웁니다 · 지금 {r}개를 지웠습니다")
                    }
                };
                Outcome::Worktrees {
                    report,
                    note: Some(note),
                }
            }
            Err(e) => fail("자동 정리 바꾸기 실패", e),
        },
        Action::LoadMemory => match rt.block_on(b.memory()) {
            Ok(bots) => Outcome::Memory { bots, note: None },
            Err(e) => fail("기억 파일 읽기 실패", e),
        },
        Action::ReadMemory { bot, file } => match rt.block_on(b.memory_get(&bot, &file)) {
            Ok(text) => Outcome::MemoryFile {
                bot,
                file,
                text,
                note: None,
            },
            Err(e) => fail("기억 파일 읽기 실패", e),
        },
        Action::SaveMemory { bot, file, text } => {
            match rt.block_on(b.memory_put(&bot, &file, &text)) {
                Ok(()) => Outcome::MemoryFile {
                    note: Some(format!("{file}을 저장했습니다")),
                    bot,
                    file,
                    text,
                },
                Err(e) => fail("기억 파일 저장 실패", e),
            }
        }
        _ => Outcome::Error("알 수 없는 동작".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_template_expands() {
        assert_eq!(editor_argv("code {path}", "/w/a b"), vec!["code", "/w/a b"]);
        assert_eq!(
            editor_argv(r#"zed --new "{path}""#, "/w/x"),
            vec!["zed", "--new", "/w/x"]
        );
        assert_eq!(editor_argv("subl", "/w/x"), vec!["subl", "/w/x"]);
        assert_eq!(editor_argv("  ", "/w/x"), vec!["code", "/w/x"]);
        assert_eq!(
            editor_argv("idea --line 1 {path}/src", "/w"),
            vec!["idea", "--line", "1", "/w/src"]
        );
    }

    #[test]
    fn labels_and_attachments() {
        assert_eq!(bytes_label(10), "10 B");
        assert_eq!(bytes_label(2048), "2 KB");
        assert_eq!(bytes_label(3 * 1024 * 1024 / 2), "1.5 MB");
        assert_eq!(age_label(1000), "오늘");
        assert_eq!(age_label(3 * 86_400_000 + 5), "3일 지남");
        assert_eq!(with_attachments("고쳐 줘", &[]), "고쳐 줘");
        let f = AttachedFile {
            name: "a.png".into(),
            path: "/ws/work/p/c/attachments/x-a.png".into(),
            size: 2048,
            mime: "image/png".into(),
            ..Default::default()
        };
        assert_eq!(
            with_attachments("이 화면 봐 줘\n", &[f]),
            "이 화면 봐 줘\n\n첨부:\n- /ws/work/p/c/attachments/x-a.png (image/png, 2 KB)"
        );
        let b = FileBody {
            kind: "image".into(),
            mime: "image/png".into(),
            data: Some("AAAA".into()),
            ..Default::default()
        };
        assert_eq!(b.data_uri().unwrap(), "data:image/png;base64,AAAA");
        let w: WorktreeReport = serde_json::from_value(json!({
            "entries": [{"rel": "work/p/c/api", "reason": "missing", "bytes": 5, "dirty": true}],
            "total_bytes": 5, "auto_days": null}))
        .unwrap();
        assert_eq!(w.entries[0].reason_label(), "카드 없음");
        assert!(w.auto_days.is_none());
    }
}
