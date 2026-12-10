//! 다른 ADE에서 온 기능 다섯의 클라이언트 쪽 모양과 RPC: 변경 줄 메모(`diff_notes`),
//! 커밋·푸시·PR(`git_actions`), CI·리뷰 되먹임(`ci_feedback`), 체크포인트(`checkpoints`),
//! 여러 에이전트로 비교(`best_of_n`). 서버는 `jc_server::gitwork`·`jc_server::bestof`.

use crate::board::Board;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 변경사항의 줄 하나에 단 메모(사람이 모아 두었다가 한 번에 봇에게 보낸다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffNote {
    /// 화면 안에서만 쓰는 번호(지우기).
    #[serde(skip)]
    pub id: u64,
    /// 파일 경로(레포가 여럿이면 `레포/경로`).
    pub file: String,
    /// 파일 안의 줄 번호(1부터).
    pub line: u64,
    /// `new`(바뀐 뒤 줄) 또는 `old`(지운 줄).
    pub side: String,
    /// 그 줄의 코드.
    pub code: String,
    pub text: String,
}

/// 카드 워크트리 하나의 git 상태(`git.status`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRepo {
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
    /// 커밋하지 않은 파일 수.
    #[serde(default)]
    pub changes: u64,
    /// `origin`이 있는가.
    #[serde(default)]
    pub remote: bool,
    #[serde(default)]
    pub compare_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub repos: Vec<GitRepo>,
    /// 서버 머신에 `gh`가 있는가(없으면 PR은 브라우저의 비교 화면으로 연다).
    pub gh: bool,
}

impl GitStatus {
    pub fn changes(&self) -> u64 {
        self.repos.iter().map(|r| r.changes).sum()
    }
    /// 푸시할 커밋 수(올린 적 없는 브랜치는 커밋 전부).
    pub fn ahead(&self) -> u64 {
        self.repos.iter().map(|r| r.ahead).sum()
    }
    pub fn has_remote(&self) -> bool {
        self.repos.iter().any(|r| r.remote)
    }
}

/// CI 검사 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiCheck {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub link: String,
}

impl CiCheck {
    pub fn failed(&self) -> bool {
        if self.bucket.is_empty() {
            matches!(
                self.state.to_ascii_uppercase().as_str(),
                "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            )
        } else {
            self.bucket == "fail" || self.bucket == "cancel"
        }
    }
    pub fn pending(&self) -> bool {
        self.bucket == "pending"
    }
}

/// 리뷰 글 하나(바꿔 달라는 리뷰, 줄 댓글).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiComment {
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
}

/// 카드 PR의 검사·리뷰를 본 결과(`ci.check`·`ci.status`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiReport {
    pub checks: Vec<CiCheck>,
    pub comments: Vec<CiComment>,
    pub checked_ms: u64,
    /// 아직 봇에게 보내지 않은 것.
    pub fresh: u64,
}

impl CiReport {
    pub fn failed(&self) -> usize {
        self.checks.iter().filter(|c| c.failed()).count()
    }
    pub fn pending(&self) -> usize {
        self.checks.iter().filter(|c| c.pending()).count()
    }

    fn from_json(v: &Value) -> Self {
        Self {
            checks: serde_json::from_value(v["checks"].clone()).unwrap_or_default(),
            comments: serde_json::from_value(v["comments"].clone()).unwrap_or_default(),
            checked_ms: v["checked_ms"].as_u64().unwrap_or(0),
            fresh: v["new"].as_u64().unwrap_or(0),
        }
    }
}

/// 체크포인트 하나(`checkpoints.list`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointInfo {
    pub n: u64,
    pub ms: u64,
    pub label: String,
    pub repos: Vec<String>,
}

/// 여러 에이전트 비교의 시도 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BestOfAttempt {
    pub k: u32,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub diff: String,
    #[serde(default)]
    pub add: u64,
    #[serde(default)]
    pub del: u64,
    #[serde(default)]
    pub files: u64,
    /// 봇 상태(`busy`·`idle`·`exited` …).
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub turns: u64,
}

/// 여러 에이전트 비교 하나(`bestof.get`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BestOfRun {
    /// `running`·`picked`·`cancelled`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub winner: Option<u32>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub attempts: Vec<BestOfAttempt>,
}

impl BestOfRun {
    pub fn running(&self) -> bool {
        self.status == "running"
    }
}

// =====================================================================
// diff 줄 찾기
// =====================================================================

/// diff 보기(`DiffView`)가 패치의 파일들을 이어 붙인 한쪽 글에서 `index`번째 줄(0부터)이 무엇인가:
/// `(파일, 파일 안 줄 번호, 코드)`. `new`면 바뀐 뒤 쪽(문맥·더한 줄), 아니면 바뀌기 전 쪽(문맥·지운 줄).
pub fn patch_line_at(patch: &str, new: bool, index: u32) -> Option<(String, u64, String)> {
    side_lines(patch, new).into_iter().nth(index as usize)
}

/// [`patch_line_at`]의 반대: 그 파일·줄이 한쪽 글에서 몇 번째 줄인가.
pub fn patch_index(patch: &str, new: bool, file: &str, line: u64) -> Option<u32> {
    side_lines(patch, new)
        .iter()
        .position(|(f, n, _)| f == file && *n == line)
        .map(|i| i as u32)
}

/// 한쪽 글의 줄들 `(파일, 줄 번호, 코드)`(DiffView가 보이는 차례 그대로).
fn side_lines(patch: &str, new: bool) -> Vec<(String, u64, String)> {
    let mut out = vec![];
    let mut file = String::new();
    let mut in_hunk = false;
    let (mut old_n, mut new_n) = (0u64, 0u64);
    for l in patch.split('\n') {
        if l.starts_with("diff --git ") {
            in_hunk = false;
            file = l
                .split_once(" b/")
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            continue;
        }
        if !in_hunk {
            if let Some(p) = l.strip_prefix("+++ b/") {
                file = p.to_string();
                continue;
            }
            if l.starts_with("+++ /dev/null") {
                continue;
            }
            if let Some(p) = l.strip_prefix("--- a/") {
                if file.is_empty() {
                    file = p.to_string();
                }
                continue;
            }
        }
        if let Some(rest) = l.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@
            let mut it = rest.split_whitespace();
            let o = it.next().unwrap_or("-1");
            let n = it.next().unwrap_or("+1");
            let start = |s: &str| -> u64 {
                s[1..]
                    .split(',')
                    .next()
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(1)
            };
            old_n = start(o);
            new_n = start(n);
            // 0줄 덩어리(`-0,0`)는 그 앞줄 번호다: 다음 줄이 1이 되도록 맞춘다.
            if o.ends_with(",0") {
                old_n += 1;
            }
            if n.ends_with(",0") {
                new_n += 1;
            }
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(c) = l.strip_prefix(' ') {
            if new {
                out.push((file.clone(), new_n, c.to_string()));
            } else {
                out.push((file.clone(), old_n, c.to_string()));
            }
            old_n += 1;
            new_n += 1;
        } else if let Some(c) = l.strip_prefix('+') {
            if new {
                out.push((file.clone(), new_n, c.to_string()));
            }
            new_n += 1;
        } else if let Some(c) = l.strip_prefix('-') {
            if !new {
                out.push((file.clone(), old_n, c.to_string()));
            }
            old_n += 1;
        } else if l.starts_with('\\') {
            // "\ No newline at end of file"
        } else if l.is_empty() {
            // 빈 문맥 줄이 공백 없이 온 경우(드물다)는 무시한다.
        } else {
            in_hunk = false;
        }
    }
    out
}

// =====================================================================
// RPC
// =====================================================================

impl Board {
    /// 메모를 한 메시지로 보낸다. `(전했는가, 인스턴스)`.
    pub async fn notes_send(&mut self, card: &str, notes: &[DiffNote]) -> Result<(bool, String)> {
        let v = self
            .call("card.notes_send", json!({"card": card, "notes": notes}))
            .await?;
        Ok((
            v["delivered"].as_bool() == Some(true),
            v["instance"].as_str().unwrap_or("").to_string(),
        ))
    }

    pub async fn git_status(&mut self, card: &str) -> Result<GitStatus> {
        let v = self.call("git.status", json!({"card": card})).await?;
        Ok(GitStatus {
            repos: serde_json::from_value(v["repos"].clone()).unwrap_or_default(),
            gh: v["gh"].as_bool() == Some(true),
        })
    }

    /// 커밋 메시지 초안. `ask_agent`면 떠 있는 봇에게도 부탁한다. `(초안, 부탁했는가)`.
    pub async fn git_draft(&mut self, card: &str, ask_agent: bool) -> Result<(String, bool)> {
        let v = self
            .call("git.draft", json!({"card": card, "ask_agent": ask_agent}))
            .await?;
        Ok((
            v["message"].as_str().unwrap_or("").to_string(),
            v["asked"].as_bool() == Some(true),
        ))
    }

    /// 커밋한다. 커밋한 레포 수.
    pub async fn git_commit(&mut self, card: &str, message: &str) -> Result<usize> {
        let v = self
            .call("git.commit", json!({"card": card, "message": message}))
            .await?;
        Ok(v["commits"].as_array().map(|a| a.len()).unwrap_or(0))
    }

    /// 푸시한다. 푸시한 브랜치들.
    pub async fn git_push(&mut self, card: &str) -> Result<Vec<String>> {
        let v = self.call("git.push", json!({"card": card})).await?;
        Ok(v["pushed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["ok"] == true)
            .filter_map(|r| r["branch"].as_str().map(String::from))
            .collect())
    }

    /// PR을 연다. `(주소, gh로 만들었는가)`.
    pub async fn git_pr(&mut self, card: &str) -> Result<(String, bool)> {
        let v = self.call("git.pr", json!({"card": card})).await?;
        Ok((
            v["url"].as_str().unwrap_or("").to_string(),
            v["created"].as_bool() == Some(true),
        ))
    }

    /// PR 검사·리뷰를 본다(`send`면 새것을 봇에게 보낸다). `(결과, gh가 있었나, 보냈나)`.
    pub async fn ci_check(&mut self, card: &str, send: bool) -> Result<(CiReport, bool, bool)> {
        let v = self
            .call("ci.check", json!({"card": card, "send": send}))
            .await?;
        Ok((
            CiReport::from_json(&v),
            v["gh"].as_bool() != Some(false),
            v["sent"].as_bool() == Some(true),
        ))
    }

    /// 마지막으로 본 결과(없으면 `None`).
    pub async fn ci_status(&mut self, card: &str) -> Result<Option<CiReport>> {
        let v = self.call("ci.status", json!({"card": card})).await?;
        Ok(v["last"]
            .is_object()
            .then(|| CiReport::from_json(&v["last"])))
    }

    pub async fn checkpoints(&mut self, card: &str) -> Result<Vec<CheckpointInfo>> {
        let v = self.call("checkpoints.list", json!({"card": card})).await?;
        Ok(v["checkpoints"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| CheckpointInfo {
                n: c["n"].as_u64().unwrap_or(0),
                ms: c["ms"].as_u64().unwrap_or(0),
                label: c["label"].as_str().unwrap_or("").to_string(),
                repos: c["repos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["repo"].as_str().map(String::from))
                    .collect(),
            })
            .collect())
    }

    /// 지금 모습을 찍는다. 찍었으면 번호.
    pub async fn checkpoint_create(&mut self, card: &str) -> Result<Option<u64>> {
        let v = self
            .call("checkpoints.create", json!({"card": card}))
            .await?;
        Ok(v["checkpoint"]["n"].as_u64())
    }

    pub async fn checkpoint_restore(&mut self, card: &str, n: u64) -> Result<()> {
        self.call("checkpoints.restore", json!({"card": card, "n": n}))
            .await?;
        Ok(())
    }

    pub async fn bestof_get(&mut self, card: &str) -> Result<Option<BestOfRun>> {
        let v = self.call("bestof.get", json!({"card": card})).await?;
        Ok(serde_json::from_value(v["run"].clone()).ok().flatten())
    }

    /// 에이전트 이름마다 시도 하나(빈 이름은 봇이 정한 에이전트).
    pub async fn bestof_start(
        &mut self,
        card: &str,
        agents: &[String],
        prompt: &str,
    ) -> Result<()> {
        let attempts: Vec<Value> = agents
            .iter()
            .map(|a| {
                if a.is_empty() {
                    json!({})
                } else {
                    json!({"agent": a})
                }
            })
            .collect();
        self.call(
            "bestof.start",
            json!({"card": card, "attempts": attempts, "prompt": prompt}),
        )
        .await?;
        Ok(())
    }

    pub async fn bestof_pick(&mut self, card: &str, k: u32) -> Result<()> {
        self.call("bestof.pick", json!({"card": card, "k": k}))
            .await?;
        Ok(())
    }

    pub async fn bestof_cancel(&mut self, card: &str) -> Result<()> {
        self.call("bestof.cancel", json!({"card": card})).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\ndiff --git a/new.rs b/new.rs\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1,2 @@\n+x\n+y\n";

    #[test]
    fn finds_lines_on_each_side() {
        assert_eq!(
            patch_line_at(PATCH, true, 1),
            Some(("a.rs".into(), 2, "TWO".into()))
        );
        assert_eq!(
            patch_line_at(PATCH, false, 1),
            Some(("a.rs".into(), 2, "two".into()))
        );
        // 둘째 파일은 첫 파일 뒤에 이어진다.
        assert_eq!(
            patch_line_at(PATCH, true, 4),
            Some(("new.rs".into(), 2, "y".into()))
        );
        assert_eq!(patch_line_at(PATCH, false, 3), None);
        assert_eq!(patch_index(PATCH, true, "new.rs", 1), Some(3));
        assert_eq!(patch_index(PATCH, false, "a.rs", 3), Some(2));
        assert_eq!(patch_index(PATCH, true, "gone.rs", 1), None);
    }

    #[test]
    fn ci_counts() {
        let r = CiReport {
            checks: vec![
                CiCheck {
                    name: "t".into(),
                    bucket: "fail".into(),
                    ..Default::default()
                },
                CiCheck {
                    name: "l".into(),
                    state: "FAILURE".into(),
                    ..Default::default()
                },
                CiCheck {
                    name: "b".into(),
                    bucket: "pending".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!((r.failed(), r.pending()), (2, 1));
        let g = GitStatus {
            repos: vec![
                GitRepo {
                    changes: 2,
                    ahead: 1,
                    ..Default::default()
                },
                GitRepo {
                    changes: 1,
                    remote: true,
                    ..Default::default()
                },
            ],
            gh: false,
        };
        assert_eq!((g.changes(), g.ahead(), g.has_remote()), (3, 1, true));
    }
}
