//! 단계 종료 조건(기준 C1).
//!
//! 조건은 사람만 고치는 `policy/stages.toml`에 둔다. 프로젝트 폴더(`work/`)에 두면 봇이 파일을 고쳐
//! 관문을 풀 수 있으므로 거기에 두지 않는다.
//!
//! ```toml
//! [stage.verify]                     # 모든 프로젝트
//! exit = [ { command = "cargo test", timeout_sec = 600 } ]
//! env = ["DATABASE_URL"]             # 명령에 더 넘길 서버 환경변수(선택)
//! [stage.pr]
//! exit = [ { human = true } ]
//! [project.api.stage.implement]      # 프로젝트 api에서는 stage.implement 대신 이것
//! exit = [ { report = "done" }, { review = "reviewer" } ]
//! ```
//!
//! 조건 종류:
//! - `command`: 카드 작업 폴더(첫 레포 워크트리, 없으면 카드 폴더)에서 `sh -c`로 돌려 종료 코드 0이면 통과.
//!   환경은 도구 환경(화이트리스트·빌드 도구·프록시·`LC_*`)과 그 단계의 `env` 목록만 넘긴다.
//!   API 키는 `env`에 적지 않으면 없고, 부모 세션 변수(`CLAUDECODE*`·`CLAUDE_CODE_*`, 인증 변수는 빼고)는
//!   적을 수 없다. stdin은 비어 있다.
//! - `report`: 지금 단계에 들어온 뒤 카드 주제에 그 상태의 보고(`done`이면 `msg.report_done`)가 있으면 통과.
//! - `review`: 지금 단계에 들어온 뒤 이 카드에서 그 이름의 봇으로 띄운 인스턴스가 `msg.report_done`을 남겼으면 통과.
//!   다른 카드나 앞 단계에서 띄운 리뷰 봇은 세지 않는다.
//! - `human`: 지금 단계에 들어온 뒤 그 단계의 `card.approved`가 있으면 통과. `card.approved`는
//!   사람만 부를 수 있는 `card.approve`로만 생긴다(`events.append`로는 넣을 수 없다).
//!
//! `review`는 보고 본문의 `actor`로 리뷰 봇을 찾는다. 에이전트 연결이 넣는 `actor`는 부른 인스턴스여야 한다
//! (`server::check_actor`). `report`는 누가 보고했는지 보지 않는다.

use jc_core::proto::kind::{self as k, Writer};
use jc_core::proto::params::ExitCondition;
use jc_core::proto::ReportStatus;
use jc_driver::sys;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

pub const STAGES_FILE: &str = "policy/stages.toml";
pub const DEFAULT_TIMEOUT_SEC: u64 = 600;
/// 명령 출력은 끝부분만 남긴다.
pub const OUTPUT_TAIL: usize = 2048;

/// 서버만 쓰는 이벤트 종류인가(등록부의 `ServerOnly`). `events.append`·`card.append_event`로는
/// 누구도 넣을 수 없다.
pub fn is_reserved(kind: &str) -> bool {
    k::writer(kind) == Writer::ServerOnly
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cond {
    /// `env`: 단계의 `env` 목록(서버 환경에서 더 넘길 변수 이름).
    Command {
        command: String,
        timeout_sec: u64,
        env: Vec<String>,
    },
    Report {
        status: String,
    },
    Review {
        bot: String,
    },
    Human,
}

impl Cond {
    pub fn kind(&self) -> &'static str {
        match self {
            Cond::Command { .. } => "command",
            Cond::Report { .. } => "report",
            Cond::Review { .. } => "review",
            Cond::Human => "human",
        }
    }

    /// 결과 줄에 함께 넣는 조건 칸.
    pub fn fields(&self) -> Value {
        match self {
            Cond::Command {
                command,
                timeout_sec,
                ..
            } => json!({"kind": "command", "command": command, "timeout_sec": timeout_sec}),
            Cond::Report { status } => json!({"kind": "report", "report": status}),
            Cond::Review { bot } => json!({"kind": "review", "review": bot}),
            Cond::Human => json!({"kind": "human", "human": true}),
        }
    }

    /// 조건 칸만 채운 결과 줄(`fields`와 같은 칸).
    pub fn row(&self) -> ExitCondition {
        let mut r = ExitCondition {
            kind: self.kind().to_string(),
            ..Default::default()
        };
        match self {
            Cond::Command {
                command,
                timeout_sec,
                ..
            } => {
                r.command = Some(command.clone());
                r.timeout_sec = Some(*timeout_sec);
            }
            Cond::Report { status } => r.report = Some(status.clone()),
            Cond::Review { bot } => r.review = Some(bot.clone()),
            Cond::Human => r.human = Some(true),
        }
        r
    }

    /// 사람이 읽는 한 줄.
    pub fn describe(&self) -> String {
        match self {
            Cond::Command { command, .. } => format!("command `{command}`"),
            Cond::Report { status } => format!("report {status}"),
            Cond::Review { bot } => format!("review by {bot}"),
            Cond::Human => "human approval".to_string(),
        }
    }
}

/// `policy/stages.toml`에서 `project`의 `stage` 종료 조건을 읽는다. 파일이 없으면 조건 없음.
pub fn load(root: &Path, project: &str, stage: &str) -> Result<Vec<Cond>, String> {
    match std::fs::read_to_string(root.join(STAGES_FILE)) {
        Ok(text) => parse(&text, project, stage),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{STAGES_FILE}을 읽지 못했습니다: {e}")),
    }
}

/// 프로젝트 항목(`project.<p>.stage.<s>.exit`)이 있으면 그것만, 없으면 `stage.<s>.exit`.
/// 프로젝트 항목의 `exit = []`는 "이 프로젝트에서는 조건 없음"이다.
pub fn parse(text: &str, project: &str, stage: &str) -> Result<Vec<Cond>, String> {
    // 설정 오류 글은 사람이 읽는다(앱의 조건 칸·거절 알림). 파서 글은 그대로 붙인다.
    let t: toml::Table = text
        .parse()
        .map_err(|e| format!("{STAGES_FILE} TOML 오류: {e}"))?;
    // `exit`이 있는 단계 항목. `env`도 같은 항목에서 읽는다.
    let entry_of = |v: Option<&toml::Value>| -> Option<toml::Value> {
        let e = v?.get("stage")?.get(stage)?;
        e.get("exit").is_some().then(|| e.clone())
    };
    let entry = entry_of(t.get("project").and_then(|p| p.get(project)))
        .or_else(|| entry_of(Some(&toml::Value::Table(t.clone()))));
    let Some(entry) = entry else {
        return Ok(vec![]);
    };
    let exit = &entry["exit"];
    let bad = |what: String| format!("{STAGES_FILE} · {stage} 단계 · {what}");
    let env = parse_env(entry.get("env")).map_err(bad)?;
    let items = exit
        .as_array()
        .ok_or_else(|| bad("exit: 표의 배열이어야 합니다".into()))?;
    let mut out = vec![];
    for it in items {
        let tb = it
            .as_table()
            .ok_or_else(|| bad(format!("exit 항목은 표여야 합니다: {it}")))?;
        if let Some(c) = tb.get("command") {
            let command = c
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| bad("command: 비어 있지 않은 글이어야 합니다".into()))?;
            let timeout_sec = match tb.get("timeout_sec") {
                None => DEFAULT_TIMEOUT_SEC,
                Some(v) => v
                    .as_integer()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| bad("timeout_sec: 1 이상의 정수여야 합니다".into()))?
                    as u64,
            };
            out.push(Cond::Command {
                command: command.to_string(),
                timeout_sec,
                env: env.clone(),
            });
        } else if let Some(r) = tb.get("report") {
            let status = r
                .as_str()
                .filter(|s| ReportStatus::parse(s).is_some())
                .ok_or_else(|| bad("report: done·progress·blocked 중 하나여야 합니다".into()))?;
            out.push(Cond::Report {
                status: status.to_string(),
            });
        } else if let Some(r) = tb.get("review") {
            let bot = r
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| bad("review: 봇 이름이어야 합니다".into()))?;
            out.push(Cond::Review {
                bot: bot.to_string(),
            });
        } else if let Some(h) = tb.get("human") {
            match h.as_bool() {
                Some(true) => out.push(Cond::Human),
                Some(false) => {}
                None => return Err(bad("human: true나 false여야 합니다".into())),
            }
        } else {
            return Err(bad(format!(
                "모르는 종료 조건입니다: {it} (command·report·review·human 중 하나)"
            )));
        }
    }
    Ok(out)
}

/// 단계의 `env` 목록: 변수 이름 배열. 부모 세션 변수는 넘길 수 없다.
fn parse_env(v: Option<&toml::Value>) -> Result<Vec<String>, String> {
    let Some(v) = v else {
        return Ok(vec![]);
    };
    let items = v
        .as_array()
        .ok_or_else(|| "env: 변수 이름의 배열이어야 합니다".to_string())?;
    let mut out = vec![];
    for it in items {
        let name = it
            .as_str()
            .filter(|n| !n.is_empty() && !n.contains('=') && !n.contains('\0'))
            .ok_or_else(|| format!("env 항목은 변수 이름이어야 합니다: {it}"))?;
        if sys::is_session_var(name) {
            return Err(format!("env: 세션 변수 {name}는 넘길 수 없습니다"));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

/// 명령을 돌릴 폴더: 카드의 첫 레포 워크트리, 없으면 카드 폴더.
pub fn work_dir(root: &Path, card_rel: &str) -> PathBuf {
    let card = root.join(card_rel);
    let first = jc_core::taskmd::read_card(root, card_rel)
        .ok()
        .and_then(|cs| cs.front.repos.first().map(|r| r.repo.clone()));
    match first {
        Some(repo) if crate::worktree::validate_name("repo", &repo).is_ok() => {
            let wt = card.join(repo);
            if crate::worktree::is_git_repo(&wt) {
                wt
            } else {
                card
            }
        }
        _ => card,
    }
}

/// 카드가 지금 단계에 들어온 seq: 마지막 `card.stage_changed`(없으면 `card.created`). 둘 다 없으면 0.
pub fn stage_entry_seq(conn: &Connection, topic: &str) -> rusqlite::Result<u64> {
    let v: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM events
         WHERE topic = ?1 AND kind IN (?2, ?3)",
        rusqlite::params![topic, k::CARD_STAGE_CHANGED, k::CARD_CREATED],
        |r| r.get(0),
    )?;
    Ok(v.max(0) as u64)
}

/// 명령이 아닌 조건 하나를 일지(색인)로 본다. (통과 여부, 설명)
pub fn check_event(
    conn: &Connection,
    topic: &str,
    since: u64,
    stage: &str,
    cond: &Cond,
) -> rusqlite::Result<(bool, String)> {
    let since = since as i64;
    Ok(match cond {
        Cond::Report { status } => {
            // 완료 보고는 따로 센다(`msg.report_done`).
            let hit: Option<i64> = if status == ReportStatus::Done.as_str() {
                conn.query_row(
                    "SELECT seq FROM events WHERE topic = ?1 AND seq > ?2 AND kind = ?3
                     ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![topic, since, k::MSG_REPORT_DONE],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                conn.query_row(
                    "SELECT seq FROM events WHERE topic = ?1 AND seq > ?2 AND kind = ?4
                       AND json_extract(line, '$.body.status') = ?3
                     ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![topic, since, status, k::MSG_REPORT],
                    |r| r.get(0),
                )
                .optional()?
            };
            match hit {
                Some(s) => (true, format!("{status} report #{s}")),
                None => (false, format!("no {status} report since entering {stage}")),
            }
        }
        Cond::Review { bot } => {
            // 보고한 인스턴스의 봇 이름은 그 인스턴스의 `instance.started`에 있다.
            // 같은 id를 다시 띄울 수 있으므로 보고 바로 앞의 마지막 `instance.started`(어느 주제든)를 본다.
            // 그것이 이 카드 주제에서, 이 단계에 들어온 뒤 그 봇으로 띄운 것이어야 한다
            // (다른 카드·앞 단계의 리뷰 봇, 보고 뒤에 같은 id로 띄운 리뷰 봇은 안 된다).
            let hit: Option<i64> = conn
                .query_row(
                    "SELECT r.seq FROM events r
                     WHERE r.topic = ?1 AND r.seq > ?2 AND r.kind = ?4
                       AND EXISTS (
                         SELECT 1 FROM events s
                         WHERE s.seq = (
                             SELECT MAX(l.seq) FROM events l
                             WHERE l.kind = ?5 AND l.seq < r.seq
                               AND json_extract(l.line, '$.body.instance') = json_extract(r.line, '$.body.actor.instance'))
                           AND s.topic = ?1 AND s.seq > ?2
                           AND json_extract(s.line, '$.body.bot') = ?3)
                     ORDER BY r.seq DESC LIMIT 1",
                    rusqlite::params![topic, since, bot, k::MSG_REPORT_DONE, k::INSTANCE_STARTED],
                    |r| r.get(0),
                )
                .optional()?;
            match hit {
                Some(s) => (true, format!("done report from {bot} #{s}")),
                None => (
                    false,
                    format!("no done report from bot {bot} since entering {stage}"),
                ),
            }
        }
        Cond::Human => {
            let hit: Option<i64> = conn
                .query_row(
                    "SELECT seq FROM events WHERE topic = ?1 AND seq > ?2 AND kind = ?4
                       AND json_extract(line, '$.body.stage') = ?3
                     ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![topic, since, stage, k::CARD_APPROVED],
                    |r| r.get(0),
                )
                .optional()?;
            match hit {
                Some(s) => (true, format!("approved #{s}")),
                None => (
                    false,
                    "waiting for human approval (card.approve)".to_string(),
                ),
            }
        }
        Cond::Command { .. } => (false, "not run".to_string()),
    })
}

/// 단계 명령 환경: 도구 환경([`sys::tool_env`]) + 부모 변수 중 `pass`(단계의 `env` 목록)에 있는 것.
/// 서버의 인증 변수는 `pass`에 없으면 넘기지 않고, 부모 세션 변수는 늘 뺀다.
pub fn command_env<I, K, V>(parent: I, pass: &[String]) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    let parent: Vec<(K, V)> = parent.into_iter().collect();
    let extra: BTreeMap<String, String> = parent
        .iter()
        .filter_map(|(k, v)| {
            let k = k.as_ref().to_str()?;
            if !pass.iter().any(|p| p == k) || sys::is_session_var(k) {
                return None;
            }
            Some((k.to_string(), v.as_ref().to_str()?.to_string()))
        })
        .collect();
    sys::tool_env(parent, &extra)
}

/// 명령 조건 하나를 `env`만 둔 환경에서 돌린다. stdin은 비운다. 시간을 넘기면 프로세스 그룹째 죽인다.
pub async fn run_command(
    command: &str,
    dir: &Path,
    timeout_sec: u64,
    env: &BTreeMap<String, String>,
) -> Value {
    let mut base = Cond::Command {
        command: command.to_string(),
        timeout_sec,
        env: vec![],
    }
    .fields();
    let mut cmd = tokio::process::Command::from(sys::isolated_command(
        "sh",
        ["-c", command],
        Some(dir),
        env,
        Stdio::null(),
    ));
    cmd.kill_on_drop(true);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            base["ok"] = json!(false);
            base["detail"] = json!(format!("failed to start: {e}"));
            base["error_kind"] = json!(jc_core::text::io_kind(&e));
            return base;
        }
    };
    let pid = child.id();
    let r = tokio::time::timeout(Duration::from_secs(timeout_sec), child.wait_with_output()).await;
    match r {
        Ok(Ok(out)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let code = out.status.code();
            base["ok"] = json!(out.status.success());
            base["exit_code"] = json!(code);
            base["detail"] = json!(match code {
                Some(c) => format!("exit {c}"),
                None => "killed by signal".to_string(),
            });
            base["output"] = json!(jc_core::text::tail_bytes(&text, OUTPUT_TAIL));
        }
        Ok(Err(e)) => {
            base["ok"] = json!(false);
            base["detail"] = json!(format!("wait failed: {e}"));
            base["error_kind"] = json!(jc_core::text::io_kind(&e));
        }
        Err(_) => {
            // 셸은 kill_on_drop으로 죽지만 손자 프로세스가 남을 수 있어 그룹째 죽인다.
            if let Some(p) = pid {
                sys::kill_group(p as i32, libc::SIGKILL);
            }
            base["ok"] = json!(false);
            base["detail"] = json!(format!("timed out after {timeout_sec}s"));
        }
    }
    base
}

/// 조건을 모두 확인한다(명령은 실제로 돌린다). 결과 줄: `{kind, ok, detail, ...조건 칸}`.
pub async fn evaluate(
    root: &Path,
    card_rel: &str,
    stage: &str,
    conds: &[Cond],
) -> Result<Vec<Value>, String> {
    let topic = jc_core::topic::card_topic(card_rel);
    let (r, t, s, c) = (
        root.to_path_buf(),
        topic.clone(),
        stage.to_string(),
        conds.to_vec(),
    );
    // 일지 조건을 먼저 본다(명령은 오래 걸릴 수 있다).
    let mut out: Vec<Option<Value>> = tokio::task::spawn_blocking(move || {
        let conn = jc_core::index::open_index_ro(&r).map_err(|e| e.to_string())?;
        let since = stage_entry_seq(&conn, &t).map_err(|e| e.to_string())?;
        c.iter()
            .map(|cond| {
                if matches!(cond, Cond::Command { .. }) {
                    return Ok(None);
                }
                let (ok, detail) =
                    check_event(&conn, &t, since, &s, cond).map_err(|e| e.to_string())?;
                let mut v = cond.fields();
                v["ok"] = json!(ok);
                v["detail"] = json!(detail);
                Ok(Some(v))
            })
            .collect::<Result<Vec<_>, String>>()
    })
    .await
    .map_err(|e| e.to_string())??;
    let dir = work_dir(root, card_rel);
    for (i, cond) in conds.iter().enumerate() {
        if let Cond::Command {
            command,
            timeout_sec,
            env,
        } = cond
        {
            let env = command_env(sys::parent_env(), env);
            out[i] = Some(run_command(command, &dir, *timeout_sec, &env).await);
        }
    }
    Ok(out.into_iter().flatten().collect())
}

/// 명령을 돌리지 않고 지금 상태를 본다(카드 화면의 조건 목록용).
/// 명령은 이 단계에 들어온 뒤 마지막 `card.exit_checked`의 결과를 보여 준다. 없으면 `ok: null`, "not run".
pub fn status(
    conn: &Connection,
    card_rel: &str,
    stage: &str,
    conds: &[Cond],
) -> rusqlite::Result<Vec<ExitCondition>> {
    let topic = jc_core::topic::card_topic(card_rel);
    let since = stage_entry_seq(conn, &topic)?;
    let last: Option<(i64, String)> = conn
        .query_row(
            "SELECT seq, line FROM events WHERE topic = ?1 AND seq > ?2 AND kind = ?4
               AND json_extract(line, '$.body.stage') = ?3
             ORDER BY seq DESC LIMIT 1",
            rusqlite::params![topic, since as i64, stage, k::CARD_EXIT_CHECKED],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let last_results: Vec<Value> = last
        .as_ref()
        .and_then(|(_, l)| serde_json::from_str::<Value>(l).ok())
        .and_then(|v| v["body"]["results"].as_array().cloned())
        .unwrap_or_default();
    let mut out = vec![];
    for cond in conds {
        let mut v = cond.row();
        match cond {
            Cond::Command { command, .. } => {
                let hit = last_results
                    .iter()
                    .find(|r| r["kind"] == "command" && r["command"] == json!(command));
                match hit {
                    Some(r) => {
                        v.ok = r["ok"].as_bool();
                        v.detail = r["detail"].as_str().unwrap_or_default().to_string();
                        v.exit_code = Some(r["exit_code"].as_i64());
                        v.output = Some(r["output"].as_str().map(String::from));
                        v.checked_seq = Some(last.as_ref().map(|l| l.0.max(0) as u64));
                    }
                    None => {
                        v.ok = None;
                        v.detail = "not run".to_string();
                    }
                }
            }
            _ => {
                let (ok, detail) = check_event(conn, &topic, since, stage, cond)?;
                v.ok = Some(ok);
                v.detail = detail;
            }
        }
        out.push(v);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[stage.verify]
exit = [ { command = "cargo test", timeout_sec = 30 } ]
[stage.pr]
exit = [ { human = true } ]
[stage.implement]
exit = [ { report = "done" } ]
[project.api.stage.implement]
exit = [ { report = "done" }, { review = "reviewer" } ]
[project.web.stage.verify]
exit = []
"#;

    #[test]
    fn parse_global_and_project_override() {
        assert_eq!(
            parse(SAMPLE, "x", "verify").unwrap(),
            vec![Cond::Command {
                command: "cargo test".into(),
                timeout_sec: 30,
                env: vec![]
            }]
        );
        assert_eq!(parse(SAMPLE, "x", "pr").unwrap(), vec![Cond::Human]);
        assert_eq!(
            parse(SAMPLE, "x", "implement").unwrap(),
            vec![Cond::Report {
                status: "done".into()
            }]
        );
        // 프로젝트 항목이 전역 항목을 대신한다
        assert_eq!(
            parse(SAMPLE, "api", "implement").unwrap(),
            vec![
                Cond::Report {
                    status: "done".into()
                },
                Cond::Review {
                    bot: "reviewer".into()
                }
            ]
        );
        // 프로젝트 항목에 없는 단계는 전역을 쓴다
        assert_eq!(parse(SAMPLE, "api", "pr").unwrap(), vec![Cond::Human]);
        // 프로젝트의 빈 목록은 조건 없음
        assert!(parse(SAMPLE, "web", "verify").unwrap().is_empty());
        // 없는 단계
        assert!(parse(SAMPLE, "x", "refine").unwrap().is_empty());
        assert!(parse("", "x", "refine").unwrap().is_empty());
    }

    #[test]
    fn parse_defaults_and_errors() {
        let c = parse("[stage.a]\nexit = [{ command = \"true\" }]", "p", "a").unwrap();
        assert_eq!(
            c,
            vec![Cond::Command {
                command: "true".into(),
                timeout_sec: DEFAULT_TIMEOUT_SEC,
                env: vec![]
            }]
        );
        assert!(parse("[stage.a]\nexit = [{ human = false }]", "p", "a")
            .unwrap()
            .is_empty());
        for bad in [
            "[stage.a]\nexit = [{ nope = 1 }]",
            "[stage.a]\nexit = [{ command = \"\" }]",
            "[stage.a]\nexit = [{ command = \"x\", timeout_sec = 0 }]",
            "[stage.a]\nexit = [{ report = \"finished\" }]",
            "[stage.a]\nexit = [{ review = \"\" }]",
            "[stage.a]\nexit = [{ human = \"yes\" }]",
            "[stage.a]\nexit = \"x\"",
            "[stage.a]\nexit = [1]",
            "[stage.a]\nexit = []\nenv = \"X\"",
            "[stage.a]\nexit = []\nenv = [1]",
            "[stage.a]\nexit = []\nenv = [\"A=B\"]",
            "[stage.a]\nexit = []\nenv = [\"CLAUDECODE\"]",
            "[stage.a]\nexit = []\nenv = [\"CLAUDE_CODE_ENTRYPOINT\"]",
            "[stage.a]\nexit = []\nenv = [\"CLAUDECODE_X\"]",
            "not toml [",
        ] {
            assert!(parse(bad, "p", "a").is_err(), "{bad}");
        }
        // 사람이 읽는 글: 파일 · 단계 · 칸.
        assert_eq!(
            parse("[stage.verify]\nexit = [{ review = \"\" }]", "p", "verify").unwrap_err(),
            "policy/stages.toml · verify 단계 · review: 봇 이름이어야 합니다"
        );
        assert!(parse("not toml [", "p", "a")
            .unwrap_err()
            .starts_with("policy/stages.toml TOML 오류: "));
    }

    #[test]
    fn reserved_kinds_are_the_server_only_tier() {
        for kind in ["card.approved", "card.exit_checked", "security.refused"] {
            assert!(is_reserved(kind), "{kind}");
        }
        for kind in [
            "msg.report_done",
            "card.note",
            "msg",
            "instance.started",
            "x.y",
        ] {
            assert!(!is_reserved(kind), "{kind}");
        }
    }

    /// 시험용 부모 환경: 실제 PATH(셸을 찾게) + 넘기면 안 되는 변수들.
    fn fake_parent(more: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut v = vec![
            (
                "PATH".to_string(),
                std::env::var("PATH").unwrap_or_default(),
            ),
            ("CARGO_HOME".to_string(), "/opt/cargo-x".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "sk-secret".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
        ];
        v.extend(more.iter().map(|(k, x)| (k.to_string(), x.to_string())));
        v
    }

    #[tokio::test]
    async fn command_exit_code_output_and_timeout() {
        let d = std::env::temp_dir();
        let env = command_env(sys::parent_env(), &[]);
        let ok = run_command("echo hi; echo err >&2", &d, 10, &env).await;
        assert_eq!(ok["ok"], true, "{ok}");
        assert_eq!(ok["exit_code"], 0);
        assert!(ok["output"].as_str().unwrap().contains("hi"));
        assert!(ok["output"].as_str().unwrap().contains("err"));
        let fail = run_command("exit 3", &d, 10, &env).await;
        assert_eq!(fail["ok"], false);
        assert_eq!(fail["exit_code"], 3);
        assert_eq!(fail["detail"], "exit 3");
        let t0 = std::time::Instant::now();
        let slow = run_command("sleep 30", &d, 1, &env).await;
        assert_eq!(slow["ok"], false);
        assert!(slow["detail"].as_str().unwrap().contains("timed out"));
        assert!(t0.elapsed() < Duration::from_secs(10));
        // 긴 출력은 끝부분만
        let long = run_command("yes x | head -c 10000", &d, 10, &env).await;
        assert!(long["output"].as_str().unwrap().len() <= OUTPUT_TAIL);
        assert!(long.get("error_kind").is_none(), "{long}");
        // 작업 폴더가 없으면 시작하지 못하고 io 종류를 싣는다.
        let gone = run_command("true", &d.join("jc-no-such-dir-x"), 10, &env).await;
        assert_eq!(gone["ok"], false, "{gone}");
        assert!(gone["detail"]
            .as_str()
            .unwrap()
            .starts_with("failed to start"));
        assert_eq!(gone["error_kind"], "not_found", "{gone}");
    }

    /// 단계 명령은 빌드 도구 변수는 받고, 서버의 API 키·부모 세션 변수는 받지 않는다.
    #[tokio::test]
    async fn command_env_keeps_toolchain_and_drops_keys() {
        let d = std::env::temp_dir();
        let env = command_env(fake_parent(&[]), &[]);
        let r = run_command("printenv CARGO_HOME", &d, 10, &env).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["output"].as_str().unwrap().trim(), "/opt/cargo-x");
        for var in ["ANTHROPIC_API_KEY", "CLAUDECODE"] {
            let r = run_command(&format!("printenv {var}"), &d, 10, &env).await;
            // printenv는 없는 변수에 1로 끝나고 아무것도 찍지 않는다
            assert_eq!(r["exit_code"], 1, "{var}: {r}");
            assert_eq!(r["output"].as_str().unwrap(), "", "{var}: {r}");
        }
    }

    #[test]
    fn parse_env_pass_list_follows_the_chosen_entry() {
        let text = r#"
[stage.verify]
exit = [ { command = "make check" } ]
env = ["MY_TOKEN"]
[project.api.stage.verify]
exit = [ { command = "make check" } ]
"#;
        let env_of = |p: &str| match &parse(text, p, "verify").unwrap()[0] {
            Cond::Command { env, .. } => env.clone(),
            c => panic!("{c:?}"),
        };
        assert_eq!(env_of("x"), vec!["MY_TOKEN".to_string()]);
        // 프로젝트 항목이 전역 항목을 대신하므로 `env`도 그 항목의 것이다
        assert!(env_of("api").is_empty());
    }

    /// 단계의 `env` 목록에 적은 변수는 넘어간다. 적어도 부모 세션 변수는 넘기지 않는다.
    #[tokio::test]
    async fn stage_env_passes_listed_variables() {
        let d = std::env::temp_dir();
        let conds = parse(
            "[stage.s]\nexit = [ { command = \"printenv MY_TOKEN\" } ]\nenv = [\"MY_TOKEN\"]",
            "p",
            "s",
        )
        .unwrap();
        let Cond::Command { command, env, .. } = &conds[0] else {
            panic!("{conds:?}");
        };
        let parent = fake_parent(&[("MY_TOKEN", "t-123"), ("OTHER_TOKEN", "o")]);
        let env = command_env(parent.clone(), env);
        let r = run_command(command, &d, 10, &env).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["output"].as_str().unwrap().trim(), "t-123");
        assert!(!env.contains_key("OTHER_TOKEN"));
        let env = command_env(parent, &["CLAUDECODE".to_string()]);
        assert!(!env.contains_key("CLAUDECODE"));
        // 접두사로 잡는 세션 변수도 목록에 있어도 넘기지 않는다
        let parent = fake_parent(&[("CLAUDE_CODE_ENTRYPOINT", "cli")]);
        let env = command_env(parent, &["CLAUDE_CODE_ENTRYPOINT".to_string()]);
        assert!(!env.contains_key("CLAUDE_CODE_ENTRYPOINT"));
    }

    /// 명령은 이 프로세스의 환경을 물려받지 않는다. cargo가 시험 프로세스에 넣는
    /// `CARGO_PKG_NAME`은 도구 환경 목록에 없으니 명령에서 보이면 환경을 안 비운 것이다.
    #[tokio::test]
    async fn command_does_not_inherit_the_real_parent_env() {
        assert!(
            std::env::var_os("CARGO_PKG_NAME").is_some(),
            "cargo test sets CARGO_PKG_NAME"
        );
        let d = std::env::temp_dir();
        let env = command_env(sys::parent_env(), &[]);
        assert!(!env.contains_key("CARGO_PKG_NAME"));
        let r = run_command("printenv CARGO_PKG_NAME", &d, 10, &env).await;
        assert_eq!(r["exit_code"], 1, "{r}");
        assert_eq!(r["output"].as_str().unwrap(), "", "{r}");
    }

    /// stdin을 읽는 명령도 멈추지 않는다(stdin은 비어 있다).
    #[tokio::test]
    async fn command_reading_stdin_finishes() {
        let d = std::env::temp_dir();
        let env = command_env(fake_parent(&[]), &[]);
        let t0 = std::time::Instant::now();
        let r = run_command("cat; read x; echo done", &d, 5, &env).await;
        assert_eq!(r["ok"], true, "{r}");
        assert!(r["output"].as_str().unwrap().contains("done"));
        assert!(t0.elapsed() < Duration::from_secs(4));
    }
}
