//! 에이전트를 부리는 일 다섯의 클라이언트 쪽 모양과 RPC: 자동 승인(`auto_approve`), 실행
//! 프로필(`launch_profiles`), 일시정지·재개(`pause_resume`), 에이전트 바꿔 넘기기(`agent_switch`),
//! 준비·실행 스크립트(`run_scripts`). 서버는 `jc_server::agentops`.

use crate::board::Board;
use crate::controller::{Action, Outcome};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// 카드에 떠 있는 봇.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LiveAgent {
    pub instance: String,
    pub agent: String,
    pub bot: String,
    pub model: Option<String>,
    pub state: String,
}

/// 일시정지 기록.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PausedInfo {
    pub ms: u64,
    pub bot: String,
    pub agent: String,
    pub model: Option<String>,
    /// 남긴 작업 중 커밋 `{repo, sha, files}`.
    pub commits: Vec<Value>,
    pub note: String,
}

/// 카드의 자동 승인 값.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AutoState {
    /// 프로젝트가 켰는가.
    pub project: bool,
    /// 카드가 덮어쓴 값(없으면 프로젝트를 따른다).
    pub card: Option<bool>,
    /// 지금 이 카드에 쓰이는 값.
    pub on: bool,
}

/// 실행 스크립트 상태.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RunInfo {
    pub running: bool,
    pub pid: u32,
    pub port: u16,
    pub started_ms: u64,
    pub preview: Option<String>,
    pub code: Option<i32>,
    /// 지금까지 나온 줄 수.
    pub lines: u64,
}

/// 준비 스크립트 한 레포의 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SetupResult {
    pub repo: String,
    pub ok: bool,
    pub code: Option<i32>,
    pub ms: u64,
}

/// 마지막 준비 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SetupInfo {
    pub ok: bool,
    pub results: Vec<SetupResult>,
    pub tail: Vec<String>,
    pub ts: u64,
}

/// 프로젝트에 어떤 스크립트가 있는가.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ScriptFlags {
    pub setup: bool,
    pub run: bool,
}

/// `card.ops`: 켜진 깃발의 것만 차 있다.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CardOps {
    pub live: Option<LiveAgent>,
    pub paused: Option<PausedInfo>,
    pub auto_approve: Option<AutoState>,
    pub scripts: Option<ScriptFlags>,
    pub run: Option<RunInfo>,
    pub setup: Option<SetupInfo>,
}

impl CardOps {
    pub fn running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.running)
    }
}

/// 실행 프로필(목록에서 받은 모양: 환경 변수는 이름만).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub agent: String,
    pub model: String,
    pub bot: String,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
}

impl Profile {
    /// 한 줄 설명(에이전트 · 모델 · 인자 n개).
    pub fn summary(&self) -> String {
        let mut parts = vec![if self.agent.is_empty() {
            "기본 에이전트".to_string()
        } else {
            crate::format::agent_label(&self.agent)
        }];
        if !self.model.is_empty() {
            parts.push(self.model.clone());
        }
        if !self.bot.is_empty() {
            parts.push(format!("봇 {}", self.bot));
        }
        if !self.args.is_empty() {
            parts.push(self.args.join(" "));
        }
        if !self.env_keys.is_empty() {
            parts.push(format!("환경 {}", self.env_keys.join(", ")));
        }
        parts.join(" · ")
    }
}

/// 저장할 프로필. 환경 변수 값이 비어 있으면 서버가 원래 값을 둔다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProfileEdit {
    pub name: String,
    pub agent: String,
    pub model: String,
    pub bot: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// 자동 승인 설정 전부.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AutoApprove {
    pub projects: BTreeMap<String, bool>,
    pub cards: BTreeMap<String, bool>,
    pub deny: Vec<String>,
    pub default_deny: Vec<String>,
    /// 막을 목록을 사람이 고쳤는가.
    pub custom: bool,
}

/// 프로젝트의 준비·실행 스크립트.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Scripts {
    pub setup: String,
    pub run: String,
}

/// 인자 글을 나눈다(빈칸으로, 작은따옴표·큰따옴표 안은 한 덩어리).
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// 인자를 다시 한 줄로(빈칸이 있는 것은 따옴표로 감싼다).
pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `KEY=VALUE` 줄들을 읽는다(`KEY=`나 `KEY`만 쓰면 값이 비어 원래 값을 둔다).
pub fn parse_env_lines(s: &str) -> BTreeMap<String, String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.split_once('=') {
            Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
            None => (l.to_string(), String::new()),
        })
        .collect()
}

/// 막을 목록 글(한 줄에 하나)을 목록으로.
pub fn parse_deny_lines(s: &str) -> Vec<String> {
    s.lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect()
}

// =====================================================================
// RPC
// =====================================================================

impl Board {
    pub async fn card_ops(&mut self, card: &str) -> Result<CardOps> {
        let v = self.call("card.ops", json!({"card": card})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    /// 일시정지. 남긴 커밋 수.
    pub async fn pause_card(&mut self, card: &str, note: &str) -> Result<usize> {
        let v = self
            .call("card.pause", json!({"card": card, "note": note}))
            .await?;
        Ok(v["commits"]
            .as_array()
            .map(|a| a.iter().filter(|c| c.get("sha").is_some()).count())
            .unwrap_or(0))
    }

    pub async fn resume_card(&mut self, card: &str) -> Result<()> {
        self.call("card.resume", json!({"card": card})).await?;
        Ok(())
    }

    /// 에이전트(또는 프로필)를 바꿔 넘긴다. 넘긴 요약 줄 수.
    pub async fn switch_agent(
        &mut self,
        card: &str,
        agent: Option<&str>,
        profile: Option<&str>,
        note: &str,
    ) -> Result<u64> {
        let mut p = json!({"card": card, "note": note});
        if let Some(a) = agent {
            p["agent"] = json!(a);
        }
        if let Some(pr) = profile {
            p["profile"] = json!(pr);
        }
        let v = self.call("card.switch_agent", p).await?;
        Ok(v["summary_lines"].as_u64().unwrap_or(0))
    }

    pub async fn auto_approve(&mut self) -> Result<AutoApprove> {
        let v = self.call("autoapprove.get", json!({})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn set_card_auto_approve(&mut self, card: &str, on: Option<bool>) -> Result<()> {
        self.call("autoapprove.set", json!({"card": card, "on": on}))
            .await?;
        Ok(())
    }

    pub async fn set_project_auto_approve(
        &mut self,
        project: &str,
        on: bool,
    ) -> Result<AutoApprove> {
        let v = self
            .call("autoapprove.set", json!({"project": project, "on": on}))
            .await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn set_deny_list(&mut self, deny: Option<&[String]>) -> Result<AutoApprove> {
        let v = self.call("autoapprove.deny", json!({"deny": deny})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn profiles(&mut self) -> Result<Vec<Profile>> {
        let v = self.call("profiles.list", json!({})).await?;
        Ok(serde_json::from_value(v["profiles"].clone()).unwrap_or_default())
    }

    pub async fn save_profile(&mut self, p: &ProfileEdit) -> Result<Vec<Profile>> {
        let v = self.call("profiles.save", json!({"profile": p})).await?;
        Ok(serde_json::from_value(v["profiles"].clone()).unwrap_or_default())
    }

    pub async fn remove_profile(&mut self, name: &str) -> Result<Vec<Profile>> {
        let v = self.call("profiles.remove", json!({"name": name})).await?;
        Ok(serde_json::from_value(v["profiles"].clone()).unwrap_or_default())
    }

    pub async fn scripts(&mut self, project: &str) -> Result<Scripts> {
        let v = self
            .call("scripts.get", json!({"project": project}))
            .await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn save_scripts(&mut self, project: &str, setup: &str, run: &str) -> Result<Scripts> {
        let v = self
            .call(
                "scripts.save",
                json!({"project": project, "setup": setup, "run": run}),
            )
            .await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn rerun_setup(&mut self, card: &str) -> Result<()> {
        self.call("scripts.setup", json!({"card": card})).await?;
        Ok(())
    }

    /// 실행 스크립트를 띄운다. 받은 포트.
    pub async fn start_run(&mut self, card: &str) -> Result<u16> {
        let v = self.call("run.start", json!({"card": card})).await?;
        Ok(v["run"]["port"].as_u64().unwrap_or(0) as u16)
    }

    pub async fn stop_run(&mut self, card: &str) -> Result<()> {
        self.call("run.stop", json!({"card": card})).await?;
        Ok(())
    }

    /// 실행 로그 `(줄들, 다음 번호, 첫 줄 번호, 실행 중인가)`.
    pub async fn run_log(
        &mut self,
        card: &str,
        after: u64,
    ) -> Result<(Vec<String>, u64, u64, bool)> {
        let v = self
            .call("run.log", json!({"card": card, "after": after}))
            .await?;
        Ok((
            serde_json::from_value(v["lines"].clone()).unwrap_or_default(),
            v["next"].as_u64().unwrap_or(0),
            v["first"].as_u64().unwrap_or(0),
            v["running"].as_bool() == Some(true),
        ))
    }

    /// 실행 프로필로 워커를 띄운다.
    pub async fn start_bot_profile(
        &mut self,
        project: &str,
        card: &str,
        bot: &str,
        agent: Option<&str>,
        profile: &str,
    ) -> Result<String> {
        let mut p = json!({"role":"worker","project":project,"card":card,"profile":profile});
        // 봇은 부르는 쪽이 고른 것이 `worker`(기본)면 프로필이 정한 봇을 쓰게 비운다.
        if bot != "worker" {
            p["bot"] = json!(bot);
        }
        if let Some(a) = agent {
            p["agent"] = json!(a);
        }
        let v = self.call("instance.start", p).await?;
        Ok(v["instance"]["id"].as_str().unwrap_or("").to_string())
    }
}

// =====================================================================
// 동작
// =====================================================================

/// 이 다섯 기능의 동작을 서버에 보내고 결과를 만든다(컨트롤러가 부른다).
pub(crate) fn run(rt: &tokio::runtime::Runtime, b: &mut Board, a: Action) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| Outcome::Error(format!("{what}: {e:#}"));
    // 바꾼 뒤 카드 모양을 다시 읽어 알림과 함께 돌려준다.
    let ops = |rt: &tokio::runtime::Runtime, b: &mut Board, card: String, note: String| match rt
        .block_on(b.card_ops(&card))
    {
        Ok(ops) => Outcome::CardOps {
            card,
            ops: Box::new(ops),
            note: Some(note),
        },
        Err(_) => Outcome::Info(note),
    };
    match a {
        Action::LoadCardOps(card) => match rt.block_on(b.card_ops(&card)) {
            Ok(ops) => Outcome::CardOps {
                card,
                ops: Box::new(ops),
                note: None,
            },
            Err(e) => fail("카드 상태 읽기 실패", e),
        },
        Action::PauseCard { card, note } => match rt.block_on(b.pause_card(&card, &note)) {
            Ok(0) => ops(rt, b, card, "일시정지했습니다".into()),
            Ok(n) => ops(
                rt,
                b,
                card,
                format!("일시정지했습니다 · 하던 변경을 커밋 {n}개로 남겼습니다"),
            ),
            Err(e) => fail("일시정지 실패", e),
        },
        Action::ResumeCard(card) => match rt.block_on(b.resume_card(&card)) {
            Ok(()) => ops(rt, b, card, "이어서 합니다 · 지난 대화를 넘겼습니다".into()),
            Err(e) => fail("재개 실패", e),
        },
        Action::SwitchAgent {
            card,
            agent,
            profile,
            note,
        } => {
            let to = profile
                .clone()
                .or_else(|| agent.as_deref().map(crate::format::agent_label))
                .unwrap_or_default();
            match rt.block_on(b.switch_agent(&card, agent.as_deref(), profile.as_deref(), &note)) {
                Ok(_) => ops(rt, b, card, format!("{to}에게 넘겼습니다")),
                Err(e) => fail("에이전트 바꾸기 실패", e),
            }
        }
        Action::SetCardAutoApprove { card, on } => {
            match rt.block_on(b.set_card_auto_approve(&card, on)) {
                Ok(()) => {
                    let note = match on {
                        Some(true) => "이 카드는 권한 요청을 자동으로 승인합니다",
                        Some(false) => "이 카드는 권한 요청을 사람에게 묻습니다",
                        None => "이 카드는 프로젝트 설정을 따릅니다",
                    };
                    ops(rt, b, card, note.into())
                }
                Err(e) => fail("자동 승인 바꾸기 실패", e),
            }
        }
        Action::LoadAutoApprove => match rt.block_on(b.auto_approve()) {
            Ok(cfg) => Outcome::AutoApprove { cfg, note: None },
            Err(e) => fail("자동 승인 읽기 실패", e),
        },
        Action::SetProjectAutoApprove { project, on } => {
            match rt.block_on(b.set_project_auto_approve(&project, on)) {
                Ok(cfg) => Outcome::AutoApprove {
                    cfg,
                    note: Some(if on {
                        "이 프로젝트의 권한 요청을 자동으로 승인합니다".into()
                    } else {
                        "자동 승인을 껐습니다".into()
                    }),
                },
                Err(e) => fail("자동 승인 바꾸기 실패", e),
            }
        }
        Action::SetDenyList(deny) => match rt.block_on(b.set_deny_list(deny.as_deref())) {
            Ok(cfg) => Outcome::AutoApprove {
                note: Some(if deny.is_some() {
                    "막을 목록을 저장했습니다".into()
                } else {
                    "막을 목록을 기본값으로 돌렸습니다".into()
                }),
                cfg,
            },
            Err(e) => fail("막을 목록 저장 실패", e),
        },
        Action::LoadProfiles => match rt.block_on(b.profiles()) {
            Ok(list) => Outcome::Profiles { list, note: None },
            Err(e) => fail("실행 프로필 읽기 실패", e),
        },
        Action::SaveProfile(p) => match rt.block_on(b.save_profile(&p)) {
            Ok(list) => Outcome::Profiles {
                list,
                note: Some(format!("프로필 {}을 저장했습니다", p.name)),
            },
            Err(e) => fail("프로필 저장 실패", e),
        },
        Action::RemoveProfile(name) => match rt.block_on(b.remove_profile(&name)) {
            Ok(list) => Outcome::Profiles {
                list,
                note: Some(format!("프로필 {name}을 지웠습니다")),
            },
            Err(e) => fail("프로필 지우기 실패", e),
        },
        Action::LoadScripts(project) => match rt.block_on(b.scripts(&project)) {
            Ok(scripts) => Outcome::Scripts {
                project,
                scripts,
                note: None,
            },
            Err(e) => fail("스크립트 읽기 실패", e),
        },
        Action::SaveScripts {
            project,
            setup,
            run,
        } => match rt.block_on(b.save_scripts(&project, &setup, &run)) {
            Ok(scripts) => Outcome::Scripts {
                project,
                scripts,
                note: Some("스크립트를 저장했습니다".into()),
            },
            Err(e) => fail("스크립트 저장 실패", e),
        },
        Action::RerunSetup(card) => match rt.block_on(b.rerun_setup(&card)) {
            Ok(()) => Outcome::Info("준비 스크립트를 다시 돌립니다".into()),
            Err(e) => fail("준비 스크립트 실패", e),
        },
        Action::StartRun(card) => match rt.block_on(b.start_run(&card)) {
            Ok(port) => ops(rt, b, card, format!("실행했습니다 · 포트 {port}")),
            Err(e) => fail("실행 실패", e),
        },
        Action::StopRun(card) => match rt.block_on(b.stop_run(&card)) {
            Ok(()) => ops(rt, b, card, "멈췄습니다".into()),
            Err(e) => fail("멈추기 실패", e),
        },
        Action::LoadRunLog { card, after } => match rt.block_on(b.run_log(&card, after)) {
            Ok((lines, next, first, running)) => Outcome::RunLog {
                card,
                lines,
                next,
                first,
                running,
            },
            Err(e) => fail("실행 로그 읽기 실패", e),
        },
        Action::StartWorkerProfile {
            project,
            card,
            bot,
            agent,
            profile,
            then_send,
        } => match rt.block_on(b.start_bot_profile(
            &project,
            &card,
            &bot,
            agent.as_deref(),
            &profile,
        )) {
            Ok(id) => {
                if let Some(text) = then_send {
                    if let Err(e) = rt.block_on(b.send_to_instance(&id, &text)) {
                        return fail("보내기 실패", e);
                    }
                }
                Outcome::Info(format!("프로필 {profile}로 불렀습니다"))
            }
            Err(e) => fail("부르기 실패", e),
        },
        _ => Outcome::Error("알 수 없는 동작".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_split_and_join() {
        assert_eq!(
            split_args(r#"--model x  --append "a b" '' -v"#),
            vec!["--model", "x", "--append", "a b", "", "-v"]
        );
        assert!(split_args("   ").is_empty());
        let a = split_args(r#"--x "a b""#);
        assert_eq!(join_args(&a), r#"--x "a b""#);
    }

    #[test]
    fn env_and_deny_lines() {
        let e = parse_env_lines("A=1\n# c\n\nB = two \nC=\nD");
        assert_eq!(e["A"], "1");
        assert_eq!(e["B"], "two");
        assert_eq!(e["C"], "");
        assert_eq!(e["D"], "");
        assert_eq!(
            parse_deny_lines("rm -rf\n\n sudo \r\n"),
            vec!["rm -rf", " sudo "]
        );
    }

    #[test]
    fn card_ops_reads_only_what_is_there() {
        let v = json!({"card": "work/p/c", "auto_approve": {"project": true, "card": null, "on": true},
                       "run": {"running": true, "port": 4100, "preview": "run-c"}});
        let o: CardOps = serde_json::from_value(v).unwrap();
        assert!(o.paused.is_none() && o.live.is_none());
        assert!(o.auto_approve.unwrap().on);
        assert!(o.running());
        assert_eq!(o.run.unwrap().preview.as_deref(), Some("run-c"));
        let p = Profile {
            name: "a".into(),
            agent: "claude".into(),
            model: "m".into(),
            args: vec!["--x".into()],
            env_keys: vec!["K".into()],
            ..Default::default()
        };
        assert_eq!(p.summary(), "Claude Code · m · --x · 환경 K");
    }
}
