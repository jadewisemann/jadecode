//! 보고 고르는 기능 다섯의 클라이언트 쪽 모양과 RPC: 원본 출력 보기(`raw_output`), 사용량
//! (`usage_meter`), 이슈에서 시작(`issue_import`). 키보드 탐색(`keyboard_nav`)과 나란히 보기
//! (`split_view`)는 화면만 바꾸므로 서버를 부르지 않는다. 서버는 `jc_server::insight`.

use crate::board::Board;
use crate::controller::{Action, Outcome};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

// =====================================================================
// 모양
// =====================================================================

/// 원본 이벤트 하나(카드 주제).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RawEvent {
    pub seq: u64,
    pub ts: u64,
    pub kind: String,
    pub actor: Value,
    pub body: Value,
}

impl RawEvent {
    /// 한 줄 로그: `kind actor {몸통}`(시각은 화면이 붙인다).
    pub fn line(&self) -> String {
        let actor = self.actor.as_str().unwrap_or("");
        let body = serde_json::to_string(&self.body).unwrap_or_default();
        if actor.is_empty() {
            format!("{} {body}", self.kind)
        } else {
            format!("{} [{actor}] {body}", self.kind)
        }
    }
}

/// 카드에 떴던 봇 하나의 원본 출력.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RawInstance {
    pub instance: String,
    pub bot: Option<String>,
    pub agent: Option<String>,
    pub started_ms: u64,
    /// stdout을 기록했는가(깃발을 켜기 전에 뜬 봇은 기록이 없다).
    pub recorded: bool,
    /// `(시각 ms, 줄)`.
    pub stdout: Vec<(u64, String)>,
    pub stderr: Vec<String>,
    pub truncated: bool,
}

/// 카드 하나의 원본 출력.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RawLog {
    pub card: String,
    pub events: Vec<RawEvent>,
    pub instances: Vec<RawInstance>,
}

/// 토큰 · 비용 · 시간 묶음.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tally {
    pub turns: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_create: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    pub active_ms: u64,
    pub wall_ms: u64,
    pub instances: u64,
}

impl Tally {
    /// 짧게: `12.3k 토큰 · $0.42 · 3분`(없는 것은 뺀다).
    pub fn short(&self) -> String {
        let mut parts = vec![format!("{} 토큰", tokens_label(self.tokens))];
        if self.cost_usd > 0.0 {
            parts.push(cost_label(self.cost_usd));
        }
        let ms = self.time_ms();
        if ms > 0 {
            parts.push(duration_label(ms));
        }
        parts.join(" · ")
    }

    /// 보일 시간: 턴에 걸린 시간을 알면 그것, 아니면 떠 있던 시간.
    pub fn time_ms(&self) -> u64 {
        if self.active_ms > 0 {
            self.active_ms
        } else {
            self.wall_ms
        }
    }
}

/// 인스턴스 하나의 사용량.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct InstanceUsage {
    pub instance: String,
    pub project: String,
    pub card: Option<String>,
    pub bot: String,
    pub agent: String,
    pub model: Option<String>,
    pub live: bool,
    pub started_ms: u64,
    #[serde(flatten)]
    pub t: Tally,
}

/// 사용량 전부.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UsageReport {
    pub total: Tally,
    pub projects: BTreeMap<String, Tally>,
    pub cards: BTreeMap<String, Tally>,
    pub instances: Vec<InstanceUsage>,
}

/// 열린 이슈 하나.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Issue {
    /// `github:owner/name#7`, `<커넥터>:<id>`.
    pub key: String,
    /// github · linear · connector.
    pub source: String,
    /// 레포 이름이나 커넥터 이름.
    #[serde(rename = "where")]
    pub place: String,
    pub number: Option<u64>,
    pub title: String,
    pub body: String,
    pub url: String,
    pub from: String,
    pub labels: Vec<String>,
    pub updated: String,
    /// 이미 이 이슈로 만든 카드.
    pub card: Option<String>,
}

impl Issue {
    /// 줄 앞에 붙이는 짧은 이름(`#7`, `ENG-12`).
    pub fn tag(&self) -> String {
        match self.number {
            Some(n) => format!("#{n}"),
            None => self
                .key
                .split_once(':')
                .map(|x| x.1.to_string())
                .unwrap_or_default(),
        }
    }
}

/// 이슈를 가져온 곳 하나의 결과.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct IssueSource {
    pub source: String,
    #[serde(rename = "where")]
    pub place: String,
    pub ok: bool,
    pub count: u64,
    pub error: Option<String>,
}

/// 토큰 수를 짧게(950 · 12.3k · 1.2M).
pub fn tokens_label(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// 비용(공시 단가 환산).
pub fn cost_label(c: f64) -> String {
    if c < 0.01 && c > 0.0 {
        "<$0.01".into()
    } else {
        format!("${c:.2}")
    }
}

/// 걸린 시간(12초 · 3분 · 1시간 5분).
pub fn duration_label(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}초")
    } else if s < 3600 {
        format!("{}분", s / 60)
    } else {
        let m = (s % 3600) / 60;
        if m == 0 {
            format!("{}시간", s / 3600)
        } else {
            format!("{}시간 {m}분", s / 3600)
        }
    }
}

// =====================================================================
// RPC
// =====================================================================

impl Board {
    pub async fn card_raw(&mut self, card: &str) -> Result<RawLog> {
        let v = self.call("card.raw", json!({"card": card})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn usage(&mut self) -> Result<UsageReport> {
        let v = self.call("usage.get", json!({})).await?;
        Ok(serde_json::from_value(v).unwrap_or_default())
    }

    pub async fn issues(&mut self, project: &str) -> Result<(Vec<Issue>, Vec<IssueSource>)> {
        let v = self
            .call("issues.list", json!({"project": project}))
            .await?;
        Ok((
            serde_json::from_value(v["issues"].clone()).unwrap_or_default(),
            serde_json::from_value(v["sources"].clone()).unwrap_or_default(),
        ))
    }

    /// 이슈로 카드를 만든다. `(카드, 이미 있던 카드인가)`.
    pub async fn issue_start(
        &mut self,
        project: &str,
        issue: &Issue,
        title: &str,
        body: &str,
    ) -> Result<(String, bool)> {
        let v = self
            .call(
                "issues.start",
                json!({"project": project, "key": issue.key, "title": title, "body": body,
                       "url": issue.url, "source": issue.source, "number": issue.number}),
            )
            .await?;
        Ok((
            v["card"].as_str().unwrap_or("").to_string(),
            v["duplicate"].as_bool() == Some(true),
        ))
    }
}

/// 이 기능들의 동작을 서버에 보내고 결과를 만든다(컨트롤러가 부른다).
pub(crate) fn run(rt: &tokio::runtime::Runtime, b: &mut Board, a: Action) -> Outcome {
    let fail = |what: &str, e: anyhow::Error| Outcome::Error(format!("{what}: {e:#}"));
    match a {
        Action::LoadRaw(card) => match rt.block_on(b.card_raw(&card)) {
            Ok(log) => Outcome::Raw {
                card,
                log: Box::new(log),
            },
            Err(e) => fail("원본 출력 읽기 실패", e),
        },
        Action::LoadUsage => match rt.block_on(b.usage()) {
            Ok(r) => Outcome::Usage(Box::new(r)),
            Err(e) => fail("사용량 읽기 실패", e),
        },
        Action::LoadIssues(project) => match rt.block_on(b.issues(&project)) {
            Ok((issues, sources)) => Outcome::Issues {
                project,
                issues,
                sources,
            },
            Err(e) => Outcome::Issues {
                project,
                issues: vec![],
                sources: vec![IssueSource {
                    source: "error".into(),
                    error: Some(format!("{e:#}")),
                    ..Default::default()
                }],
            },
        },
        Action::StartFromIssue {
            project,
            issue,
            title,
            body,
            start,
            agent,
        } => match rt.block_on(b.issue_start(&project, &issue, &title, &body)) {
            Ok((card, true)) => Outcome::IssueCard {
                card,
                note: "이미 이 이슈로 만든 카드가 있습니다".into(),
            },
            Ok((card, false)) => {
                if start {
                    if let Err(e) = rt.block_on(b.start_worker(&project, &card, agent.as_deref())) {
                        return fail("카드는 만들었지만 워커 시작 실패", e);
                    }
                }
                Outcome::IssueCard {
                    card,
                    note: "이슈로 카드를 만들었습니다".into(),
                }
            }
            Err(e) => fail("이슈로 카드 만들기 실패", e),
        },
        _ => Outcome::Error("알 수 없는 동작".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(tokens_label(950), "950");
        assert_eq!(tokens_label(12_345), "12.3k");
        assert_eq!(tokens_label(1_250_000), "1.2M");
        assert_eq!(cost_label(0.004), "<$0.01");
        assert_eq!(cost_label(1.5), "$1.50");
        assert_eq!(duration_label(12_000), "12초");
        assert_eq!(duration_label(185_000), "3분");
        assert_eq!(duration_label(3_900_000), "1시간 5분");
        assert_eq!(duration_label(7_200_000), "2시간");
        let t = Tally {
            tokens: 12_345,
            cost_usd: 0.42,
            wall_ms: 200_000,
            ..Default::default()
        };
        assert_eq!(t.short(), "12.3k 토큰 · $0.42 · 3분");
        let t = Tally {
            tokens: 10,
            active_ms: 5_000,
            wall_ms: 900_000,
            ..Default::default()
        };
        assert_eq!(t.short(), "10 토큰 · 5초");
    }

    #[test]
    fn shapes_parse_server_json() {
        let u: UsageReport = serde_json::from_value(json!({
            "total": {"turns": 2, "tokens": 240, "cost_usd": 0.5, "active_ms": 10, "wall_ms": 99, "instances": 1},
            "projects": {"p1": {"turns": 2}},
            "cards": {"work/p1/c1": {"tokens": 240}},
            "instances": [{"instance": "w-1", "project": "p1", "card": "work/p1/c1", "bot": "worker",
                           "agent": "claude", "model": null, "live": true, "started_ms": 5,
                           "turns": 2, "tokens": 240, "cost_usd": 0.5}],
        }))
        .unwrap();
        assert_eq!(u.cards["work/p1/c1"].tokens, 240);
        assert_eq!(u.instances[0].t.turns, 2);
        assert!(u.instances[0].live);
        let r: RawLog = serde_json::from_value(json!({
            "card": "work/p1/c1",
            "events": [{"seq": 3, "ts": 9, "kind": "instance.output", "actor": "instance:w-1", "body": {"text": "hi"}}],
            "instances": [{"instance": "w-1", "recorded": true, "stdout": [[7, "{\"type\":\"system\"}"]], "stderr": ["warn"]}],
        }))
        .unwrap();
        assert_eq!(
            r.events[0].line(),
            "instance.output [instance:w-1] {\"text\":\"hi\"}"
        );
        assert_eq!(
            r.instances[0].stdout[0],
            (7, "{\"type\":\"system\"}".to_string())
        );
        let i: Issue = serde_json::from_value(json!({
            "key": "github:a/b#7", "source": "github", "where": "a/b", "number": 7,
            "title": "버그", "labels": ["bug"]}))
        .unwrap();
        assert_eq!(i.tag(), "#7");
        assert_eq!(i.place, "a/b");
        let j = Issue {
            key: "linear:ENG-12".into(),
            ..Default::default()
        };
        assert_eq!(j.tag(), "ENG-12");
    }
}
