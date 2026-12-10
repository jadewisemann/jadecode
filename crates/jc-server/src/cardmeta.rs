//! 카드의 사람 쪽 정보: 담당자(`task_owners`)와 PR(`pr_links`).
//!
//! 둘 다 `task.md` 앞머리의 서버 소유 묶음(`jadecode:`)에 둔다(`owner`, `pr`). 값이 없으면 칸을
//! 쓰지 않으므로 깃발이 꺼져 있던 카드 파일은 한 글자도 바뀌지 않는다.
//!
//! - **담당자**: 사람 이름 하나. 사람이 만든 카드는 만든 사람(이 서버의 사용자 이름, 짝지은 기기면
//!   기기 이름)이 담당한다. `card.set_owner`로 맡거나 메모와 함께 넘기고, 카드 주제에
//!   `card.owner_changed {from, to, note, by}`가 남는다.
//! - **PR**: 카드 주제의 이벤트 글에서 PR 주소(`…/pull/<n>`, `…/-/merge_requests/<n>`)를 찾으면
//!   붙이고(`source: detected`), 사람이 `card.set_pr`로 직접 넣을 수도 있다(`manual`, 찾은 것이
//!   덮어쓰지 않는다). `gh`가 있으면 상태(열림·초안·병합·닫힘)와 제목을 읽어 온다. 없으면 주소만
//!   둔다. 바뀔 때마다 카드 주제에 `card.pr_linked {pr, from}`이 남는다.
//!
//! 깃발이 꺼져 있으면 RPC는 `feature_off`로 거절하고, 이벤트에서 PR을 찾지도 않는다.

use crate::projects::need;
use crate::rpc::Error;
use crate::server::{blocking_err, require_str, resolve_card, set_front_cmd, Shared};
use jc_core::features::ids;
use jc_core::index;
use jc_core::taskmd::{card_state, PrLink};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

// =====================================================================
// 사람 이름
// =====================================================================

/// 이 서버 머신의 사용자 이름(`JADECODE_USER` → `USER` → `LOGNAME` → `USERNAME`, 없으면 "나").
pub fn local_user() -> String {
    ["JADECODE_USER", "USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| "나".to_string())
}

/// 요청을 낸 사람의 이름. 짝지은 기기면 기기 이름, 서버 머신이면 사용자 이름. 봇이면 `None`.
pub fn person_of(sh: &Shared, actor: Option<&str>) -> Option<String> {
    let a = actor?;
    let who = a.strip_prefix("human:")?;
    if who == "local" || who == "remote" || who.is_empty() {
        return Some(local_user());
    }
    let name = sh
        .state
        .as_ref()
        .and_then(|db| db.devices_list().ok())
        .and_then(|l| {
            l.into_iter()
                .find(|d| d["id"] == who)
                .and_then(|d| d["name"].as_str().map(String::from))
        })
        .filter(|n| !n.trim().is_empty());
    Some(name.unwrap_or_else(|| who.to_string()))
}

/// 지금 요청을 낸 사람(없으면 서버 사용자).
pub fn me(sh: &Shared) -> String {
    person_of(sh, crate::access::current_actor().as_deref()).unwrap_or_else(local_user)
}

/// 담당자 이름을 다듬는다: 앞뒤 공백을 빼고 줄바꿈을 막고 40자로 자른다.
pub fn clean_owner(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect()
}

// =====================================================================
// 읽기
// =====================================================================

/// 모든 카드의 `(경로, 담당자, PR)`.
pub fn scan(root: &Path) -> Vec<(String, Option<String>, Option<PrLink>)> {
    let Ok(layout) = index::scan_layout(root) else {
        return vec![];
    };
    let mut out = vec![];
    for rel in layout.cards {
        let Ok(content) = std::fs::read_to_string(root.join(&rel).join("task.md")) else {
            continue;
        };
        if let Ok(cs) = card_state(&content) {
            if cs.front.owner.is_some() || cs.front.pr.is_some() {
                out.push((rel, cs.front.owner, cs.front.pr));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// `cards.meta {}` → `{me, owners?: {card: 이름}, prs?: {card: PrLink}}`. 켜진 깃발의 칸만 준다.
pub async fn cards_meta(sh: &Shared, _params: &Value) -> Result<Value, Error> {
    let owners_on = sh.features.on(ids::TASK_OWNERS);
    let prs_on = sh.features.on(ids::PR_LINKS);
    if !owners_on && !prs_on {
        need(sh, ids::TASK_OWNERS)?;
    }
    let root = sh.root.clone();
    let rows = tokio::task::spawn_blocking(move || scan(&root))
        .await
        .map_err(blocking_err)?;
    let mut out = json!({"me": me(sh)});
    if owners_on {
        let m: BTreeMap<String, String> = rows
            .iter()
            .filter_map(|(c, o, _)| o.clone().map(|o| (c.clone(), o)))
            .collect();
        out["owners"] = json!(m);
    }
    if prs_on {
        let m: BTreeMap<String, PrLink> = rows
            .iter()
            .filter_map(|(c, _, p)| p.clone().map(|p| (c.clone(), p)))
            .collect();
        out["prs"] = json!(m);
    }
    Ok(out)
}

fn read_front(sh: &Shared, rel: &str) -> Result<jc_core::taskmd::Front, Error> {
    let content = std::fs::read_to_string(sh.root.join(rel).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok(card_state(&content)
        .map_err(|e| Error::internal(e.to_string()))?
        .front)
}

// =====================================================================
// 담당자
// =====================================================================

/// 담당자를 바꾸고 `card.owner_changed`를 남긴다. 같은 사람이고 메모도 없으면 아무것도 하지 않는다.
pub async fn set_owner(
    sh: &Shared,
    rel: &str,
    owner: Option<String>,
    note: &str,
) -> Result<Value, Error> {
    let mut front = read_front(sh, rel)?;
    let from = front.owner.clone();
    let note = note.trim().chars().take(2000).collect::<String>();
    if from == owner && note.is_empty() {
        return Ok(json!({"card": rel, "owner": owner, "from": from, "seqs": []}));
    }
    front.owner = owner.clone();
    let by = me(sh);
    let seqs = set_front_cmd(
        sh,
        rel,
        front,
        "card.owner_changed",
        json!({"from": from, "to": owner, "note": note, "by": by,
               "handoff": from.is_some() && owner.is_some() && from != owner}),
    )
    .await?;
    Ok(json!({"card": rel, "owner": owner, "from": from, "seqs": seqs}))
}

/// `card.set_owner {card, owner?, note?}` — `owner`가 없으면 부른 사람이 맡고, 빈 글이면 담당을 비운다.
/// 다른 사람에게 넘기면(메모와 함께) 인수인계로 남는다.
pub async fn card_set_owner(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::TASK_OWNERS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let owner = match params.get("owner").and_then(|v| v.as_str()) {
        None => Some(me(&sh)),
        Some(o) => Some(clean_owner(o)).filter(|o| !o.is_empty()),
    };
    let note = params.get("note").and_then(|v| v.as_str()).unwrap_or("");
    set_owner(&sh, &rel, owner, note).await
}

/// 새 카드의 담당자: 넘겨준 `owner`, 없으면 사람이 만든 카드는 만든 사람, 봇이 만든 하위 카드는
/// 부모 카드의 담당자. 정할 수 없으면 비워 둔다.
pub async fn on_card_added(sh: &Shared, rel: &str, params: &Value, parent: Option<&str>) {
    if !sh.features.on(ids::TASK_OWNERS) {
        return;
    }
    let given = params
        .get("owner")
        .and_then(|v| v.as_str())
        .map(clean_owner)
        .filter(|o| !o.is_empty());
    let owner = given
        .or_else(|| person_of(sh, crate::access::current_actor().as_deref()))
        .or_else(|| {
            parent
                .and_then(|p| read_front(sh, p).ok())
                .and_then(|f| f.owner)
        });
    if let Some(o) = owner {
        let _ = set_owner(sh, rel, Some(o), "").await;
    }
}

// =====================================================================
// PR
// =====================================================================

/// 글에서 찾은 PR 주소 하나: `(주소, 번호)`. GitHub(`/pull/<n>`, 엔터프라이즈 포함)와
/// GitLab(`/-/merge_requests/<n>`)을 안다.
pub fn find_pr_urls(text: &str) -> Vec<(String, u64)> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(i) = rest.find("http") {
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| {
                c.is_whitespace() || matches!(c, ')' | ']' | '>' | '<' | '"' | '\'' | '`' | '\\')
            })
            .unwrap_or(tail.len());
        let token = &tail[..end];
        rest = &tail[end.max(4)..];
        if let Some(hit) = pr_of_url(token) {
            if !out.iter().any(|(u, _)| *u == hit.0) {
                out.push(hit);
            }
        }
    }
    out
}

/// 주소 하나가 PR 주소면 `(정리한 주소, 번호)`.
pub fn pr_of_url(token: &str) -> Option<(String, u64)> {
    let t = token.trim().trim_end_matches(['.', ',', ';', ':']);
    let after = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))?;
    let segs: Vec<&str> = after.split(['/', '?', '#']).collect();
    if segs.len() < 5 || !segs[0].contains('.') {
        return None;
    }
    for (i, s) in segs.iter().enumerate().skip(3) {
        let kind_ok =
            (*s == "pull" && i == 3) || (*s == "merge_requests" && i >= 4 && segs[i - 1] == "-");
        if !kind_ok {
            continue;
        }
        let n: u64 = segs.get(i + 1)?.parse().ok()?;
        let base = segs[..=i + 1].join("/");
        let scheme = if t.starts_with("http://") {
            "http://"
        } else {
            "https://"
        };
        return Some((format!("{scheme}{base}"), n));
    }
    None
}

/// `gh`의 `state`·`isDraft`를 이 앱의 상태 글로.
pub fn state_of(gh_state: &str, draft: bool) -> String {
    match gh_state.to_ascii_uppercase().as_str() {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        "OPEN" if draft => "draft",
        "OPEN" => "open",
        _ => "",
    }
    .to_string()
}

/// 쓸 `gh` 실행 파일(`JADECODE_GH`가 있으면 그것).
pub fn gh_bin() -> String {
    std::env::var("JADECODE_GH")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gh".to_string())
}

/// `gh pr view <url> --json …`로 상태·제목을 읽는다. `gh`가 없으면 `Ok(None)`, 읽지 못하면 오류.
pub async fn gh_view(bin: &str, url: &str) -> Result<Option<(String, String)>, String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["pr", "view", url, "--json", "state,isDraft,title"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
        Err(_) => return Err("gh가 답하지 않습니다".into()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(Err(e)) => return Err(e.to_string()),
        Ok(Ok(o)) => o,
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().unwrap_or("gh 실패").to_string());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    Ok(Some((
        state_of(
            v["state"].as_str().unwrap_or(""),
            v["isDraft"].as_bool() == Some(true),
        ),
        v["title"].as_str().unwrap_or("").to_string(),
    )))
}

/// PR을 바꾸고 `card.pr_linked`를 남긴다. 같으면 아무것도 하지 않는다.
async fn write_pr(sh: &Shared, rel: &str, pr: Option<PrLink>) -> Result<Vec<u64>, Error> {
    let mut front = read_front(sh, rel)?;
    if front.pr == pr {
        return Ok(vec![]);
    }
    let from = front.pr.as_ref().map(|p| p.url.clone());
    front.pr = pr.clone();
    set_front_cmd(
        sh,
        rel,
        front,
        "card.pr_linked",
        json!({"pr": pr, "from": from}),
    )
    .await
}

/// 카드에 PR 주소를 붙인다(`git_actions`가 연 PR). 사람이 연 것으로 남기고 상태를 한 번 읽는다.
pub async fn attach_pr(sh: &Shared, rel: &str, url: &str) -> Result<(), Error> {
    let (url, number) = pr_of_url(url)
        .ok_or_else(|| Error::invalid_params(format!("PR 주소가 아닙니다: {url}")))?;
    let pr = PrLink {
        url,
        number,
        source: "manual".into(),
        ..Default::default()
    };
    write_pr(sh, rel, Some(pr)).await?;
    let _ = refresh(sh, rel).await;
    Ok(())
}

/// 상태를 다시 읽어 적는다. `(gh가 있었나, 새 PR)`.
pub async fn refresh(sh: &Shared, rel: &str) -> Result<(bool, Option<PrLink>), Error> {
    let Some(mut pr) = read_front(sh, rel)?.pr else {
        return Ok((true, None));
    };
    match gh_view(&gh_bin(), &pr.url).await {
        Ok(None) => Ok((false, Some(pr))),
        Ok(Some((state, title))) => {
            pr.state = state;
            if !title.is_empty() {
                pr.title = title;
            }
            pr.checked_ms = jc_core::event::now_ms();
            write_pr(sh, rel, Some(pr.clone())).await?;
            Ok((true, Some(pr)))
        }
        Err(e) => Err(Error::refused(
            format!("PR 상태를 읽지 못했습니다: {e}"),
            "gh",
        )),
    }
}

/// `card.set_pr {card, url}` — 빈 글이면 뗀다. 붙이면 `gh`로 상태를 한 번 읽는다(없어도 된다).
pub async fn card_set_pr(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::PR_LINKS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let url = params
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        let seqs = write_pr(&sh, &rel, None).await?;
        return Ok(json!({"card": rel, "pr": null, "seqs": seqs}));
    }
    let (url, number) = pr_of_url(&url)
        .ok_or_else(|| Error::invalid_params(format!("PR 주소가 아닙니다: {url}")))?;
    let pr = PrLink {
        url,
        number,
        source: "manual".into(),
        ..Default::default()
    };
    let seqs = write_pr(&sh, &rel, Some(pr.clone())).await?;
    let (gh, now) = refresh(&sh, &rel).await.unwrap_or((false, Some(pr)));
    Ok(json!({"card": rel, "pr": now, "gh": gh, "seqs": seqs}))
}

/// `card.pr_refresh {card}` → `{card, pr, gh}`. `gh`가 없으면 `gh: false`로 지금 값을 준다.
pub async fn card_pr_refresh(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::PR_LINKS)?;
    let rel = resolve_card(&sh, &require_str(params, "card")?)?;
    let (gh, pr) = refresh(&sh, &rel).await?;
    Ok(json!({"card": rel, "pr": pr, "gh": gh}))
}

/// `project/<p>/card/<c>/…` → `work/<p>/<c>`.
pub fn card_of_topic(topic: &str) -> Option<String> {
    let seg: Vec<&str> = topic.split('/').collect();
    match seg.as_slice() {
        ["project", p, "card", c, ..] => Some(format!("work/{p}/{c}")),
        _ => None,
    }
}

/// 본문 안의 모든 글을 모은다(PR 주소 찾기).
fn strings_of(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| strings_of(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings_of(x, out)),
        _ => {}
    }
}

/// PR 주소를 찾는 이벤트 종류: 봇이 쓴 말과 jadecode가 연 PR. 바깥 글을 옮겨 담는 이벤트(CI·리뷰
/// 되먹임, 사람 말, 수집함, 메일, 이슈)는 보지 않는다(남의 PR 주소로 카드를 돌려 붙이지 않게).
const PR_SOURCE_KINDS: &[&str] = &[
    "msg.report",
    "msg.report_done",
    "msg.reply",
    "msg.propose",
    "msg.ask",
    "msg.escalation",
    "instance.output",
    "card.git_pr",
];

/// PR 주소의 레포 부분(`https://github.com/o/r/pull/9` → `https://github.com/o/r`).
fn pr_repo(url: &str) -> &str {
    url.rsplitn(3, '/').nth(2).unwrap_or(url)
}

/// 새 이벤트에서 PR 주소를 찾아 카드에 붙인다. 사람이 넣은 PR은 덮어쓰지 않고, 이미 찾아 붙인 PR은
/// 같은 레포의 PR로만 바꾼다.
pub async fn on_event(sh: &Arc<Shared>, topic: &str, kind: &str, body: &Value) {
    if !sh.features.on(ids::PR_LINKS) || !PR_SOURCE_KINDS.contains(&kind) {
        return;
    }
    let Some(rel) = card_of_topic(topic) else {
        return;
    };
    let mut texts = vec![];
    strings_of(body, &mut texts);
    let Some((url, number)) = texts.iter().flat_map(|t| find_pr_urls(t)).last() else {
        return;
    };
    let Ok(front) = read_front(sh, &rel) else {
        return;
    };
    match &front.pr {
        Some(p) if p.url == url || p.source == "manual" => return,
        Some(p) if pr_repo(&p.url) != pr_repo(&url) => return,
        _ => {}
    }
    let pr = PrLink {
        url,
        number,
        source: "detected".into(),
        ..Default::default()
    };
    if write_pr(sh, &rel, Some(pr)).await.is_ok() {
        let sh = sh.clone();
        tokio::spawn(async move {
            let _ = refresh(&sh, &rel).await;
        });
    }
}

/// 열린 PR의 상태를 가끔 다시 읽는다(`gh`가 있을 때, 카드마다 `every` 간격으로).
pub async fn refresh_open(sh: &Arc<Shared>, every: Duration) {
    if !sh.features.on(ids::PR_LINKS) {
        return;
    }
    let root = sh.root.clone();
    let rows = tokio::task::spawn_blocking(move || scan(&root))
        .await
        .unwrap_or_default();
    let now = jc_core::event::now_ms();
    for (rel, _, pr) in rows {
        let Some(pr) = pr else { continue };
        let open = matches!(pr.state.as_str(), "" | "open" | "draft");
        if open && now.saturating_sub(pr.checked_ms) >= every.as_millis() as u64 {
            match refresh(sh, &rel).await {
                Ok((false, _)) => return, // gh가 없다: 이번에는 더 묻지 않는다.
                _ => continue,
            }
        }
    }
}

/// PR 안내(봇 브리프 덧말).
pub fn pr_brief() -> &'static str {
    "\n\n## PR 연결\n\n\
     - PR을 열었으면 주소를 `pr_link`(url)로 카드에 붙여라. 대화에 PR 주소를 쓰면 서버가 찾아 붙이기도 한다.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_repo_and_sources() {
        assert_eq!(
            pr_repo("https://github.com/acme/api/pull/42"),
            "https://github.com/acme/api"
        );
        assert_ne!(
            pr_repo("https://github.com/acme/api/pull/42"),
            pr_repo("https://github.com/other/api/pull/42")
        );
        assert!(PR_SOURCE_KINDS.contains(&"msg.report"));
        assert!(!PR_SOURCE_KINDS.contains(&"card.ci_feedback"));
        assert!(!PR_SOURCE_KINDS.contains(&"msg.human"));
    }

    #[test]
    fn finds_pr_urls() {
        let t = "PR을 열었습니다: https://github.com/acme/api/pull/42. 그리고 (https://gitlab.com/g/sub/proj/-/merge_requests/7)";
        let v = find_pr_urls(t);
        assert_eq!(
            v,
            vec![
                ("https://github.com/acme/api/pull/42".to_string(), 42),
                (
                    "https://gitlab.com/g/sub/proj/-/merge_requests/7".to_string(),
                    7
                ),
            ]
        );
        assert_eq!(
            pr_of_url("https://github.com/a/b/pull/3/files#diff"),
            Some(("https://github.com/a/b/pull/3".into(), 3))
        );
        assert_eq!(
            pr_of_url("https://ghe.corp.io/a/b/pull/9"),
            Some(("https://ghe.corp.io/a/b/pull/9".into(), 9))
        );
        for bad in [
            "https://github.com/a/b/issues/3",
            "https://github.com/a/b/pull/x",
            "https://github.com/a/b",
            "https://github.com/pull/1/x/y",
            "ftp://github.com/a/b/pull/1",
        ] {
            assert!(pr_of_url(bad).is_none(), "{bad}");
        }
        assert!(find_pr_urls("없음 http").is_empty());
    }

    #[test]
    fn gh_states() {
        assert_eq!(state_of("OPEN", false), "open");
        assert_eq!(state_of("OPEN", true), "draft");
        assert_eq!(state_of("MERGED", false), "merged");
        assert_eq!(state_of("CLOSED", false), "closed");
        assert_eq!(state_of("?", false), "");
    }

    #[test]
    fn owner_names() {
        assert_eq!(clean_owner("  민지 \n 김 "), "민지 김");
        assert_eq!(clean_owner(&"가".repeat(60)).chars().count(), 40);
    }

    #[tokio::test]
    async fn gh_missing_is_none() {
        assert_eq!(
            gh_view("/nonexistent/gh-xyz", "https://github.com/a/b/pull/1")
                .await
                .unwrap(),
            None
        );
    }
}
