//! Cursor Projects 풍 기능 네 가지의 서버 쪽.
//!
//! - **프로젝트 맥락 파일**(`project_context`): `work/<p>/context/*.md`에 명세·조사·규칙을 모은다.
//!   봇의 첫 브리프가 이 폴더를 가리키고, 봇은 MCP `context_*` 도구로 읽고 보탠다. 사람은 앱에서
//!   `context.list`·`context.get`·`context.put`으로 보고 고친다.
//! - **조정만 하는 오케스트레이터**(`strict_coordinator`): 오케스트레이터의 권한 정책에서 파일 쓰기를
//!   빼고(`deny`), 그래도 권한을 물어 오는 쓰기·명령은 사람에게 묻지 않고 거절한다.
//! - **하위 카드로 쪼개기**(`fan_out`): `card.split`이 카드 하나를 하위 카드 여럿으로 나눈다(앞머리
//!   `parent`). `cards.links`가 부모·자식 짝을 준다. 하위 카드가 모두 끝나면 부모 주제에
//!   `card.children_done`을 남겨 오케스트레이터를 깨운다.
//! - **완료 후 검토 대기**(`review_return`): 워커가 `report(status=done)`하면 사람에게 검토 질문
//!   (`msg.ask{review:true}`, 답 "받기"·"돌려보내기")을 올린다. 그동안 오케스트레이터는 그 보고로
//!   깨지 않고, 봇은 카드를 다음 단계로 옮기지 못한다. 사람이 받으면 다음 단계(끝이면 완료)로,
//!   돌려보내면 메모와 함께 워커에게 다시 맡긴다.
//!
//! 깃발이 꺼져 있으면 이 파일의 길은 하나도 지나가지 않는다(RPC는 `feature_off`로 거절한다).

use crate::rpc::Error;
use crate::server::{
    blocking_err, bot_of_instance, card_add, instance_start, require_str, resolve_card,
    set_front_cmd, Shared,
};
use jc_core::features::ids;
use jc_core::index;
use jc_core::taskmd::card_state;
use jc_core::topic::{card_topic, project_topic};
use jc_core::NewEvent;
use jc_driver::spec::PermissionPolicy;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 깃발이 꺼져 있으면 거절한다.
pub fn need(sh: &Shared, id: &str) -> Result<(), Error> {
    if sh.features.on(id) {
        Ok(())
    } else {
        Err(Error::refused(
            format!("기능이 꺼져 있습니다: {id} (설정 › 기능)"),
            "feature_off",
        ))
    }
}

/// MCP 인자 `--features`에 넘길 깃발(봇의 도구 목록을 가른다). 켜진 것만, 없으면 빈 목록.
pub fn mcp_features(root: &Path) -> Vec<&'static str> {
    let f = crate::features::Features::for_root(root);
    [
        ids::PROJECT_CONTEXT,
        ids::FAN_OUT,
        ids::COORDINATOR_MAIL,
        ids::PR_LINKS,
    ]
    .into_iter()
    .filter(|id| f.on(id))
    .collect()
}

// =====================================================================
// 프로젝트 맥락 파일
// =====================================================================

/// 프로젝트 폴더 안의 맥락 폴더 이름.
pub const CONTEXT_DIR: &str = "context";
/// 맥락 파일 하나의 크기 상한.
pub const CONTEXT_MAX: usize = 256 * 1024;

/// `work/<p>/context`.
pub fn context_dir(root: &Path, project: &str) -> PathBuf {
    root.join("work").join(project).join(CONTEXT_DIR)
}

/// 프로젝트 이름이 폴더를 벗어나지 않고 실제로 있는가.
fn project_ok(root: &Path, project: &str) -> bool {
    !project.is_empty()
        && !project.starts_with('.')
        && !project.contains(['/', '\\', '\0'])
        && root.join("work").join(project).is_dir()
}

/// 맥락 파일 이름을 고른다: 앞뒤 공백을 빼고, 빈칸은 `-`로, 끝에 `.md`를 붙인다. 폴더를
/// 벗어나거나 숨은 파일이 되는 이름은 받지 않는다.
pub fn context_name(raw: &str) -> Option<String> {
    let t = raw.trim();
    let base = t.strip_suffix(".md").unwrap_or(t).trim();
    if base.is_empty() || base.starts_with('.') || base.contains("..") {
        return None;
    }
    if base.chars().count() > 80 {
        return None;
    }
    let ok = base
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'));
    if !ok {
        return None;
    }
    let base: String = base.split_whitespace().collect::<Vec<_>>().join("-");
    Some(format!("{base}.md"))
}

/// 첫 `# ` 줄(없으면 파일 이름에서 `.md`를 뺀 것).
fn title_of(name: &str, text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| name.trim_end_matches(".md").to_string())
}

/// 맥락 파일 목록(이름 순): `{name, title, bytes, modified_ms}`.
pub fn list_context(root: &Path, project: &str) -> Vec<Value> {
    let dir = context_dir(root, project);
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return vec![];
    }
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let mut out: Vec<(String, Value)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.ends_with(".md") || name.starts_with('.') {
                return None;
            }
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            Some((
                name.clone(),
                json!({"name": name, "title": title_of(&name, &text),
                       "bytes": meta.len(), "modified_ms": modified}),
            ))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// 맥락 파일을 쓴다(임시 파일에 쓰고 바꿔 끼운다). `append`면 끝에 빈 줄을 두고 덧붙인다.
/// 쓴 뒤 크기를 돌려준다.
pub fn write_context(
    root: &Path,
    project: &str,
    name: &str,
    text: &str,
    append: bool,
) -> anyhow::Result<usize> {
    let dir = context_dir(root, project);
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(name);
    let next = if append {
        // 링크를 따라가 남의 파일을 맥락에 붙이지 않는다(쓰기는 링크 자리를 보통 파일로 바꾼다).
        let old = crate::files::read_regular(&dir, name).unwrap_or_default();
        if old.trim().is_empty() {
            text.to_string()
        } else {
            format!("{}\n\n{}", old.trim_end(), text)
        }
    } else {
        text.to_string()
    };
    if next.len() > CONTEXT_MAX {
        anyhow::bail!("맥락 파일이 너무 큽니다({}바이트 넘음)", CONTEXT_MAX);
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, &next)?;
    std::fs::rename(&tmp, &p)?;
    Ok(next.len())
}

fn project_param(sh: &Shared, params: &Value) -> Result<String, Error> {
    let p = require_str(params, "project")?;
    if !project_ok(&sh.root, &p) {
        return Err(Error::invalid_params(format!("no such project: {p}")));
    }
    Ok(p)
}

fn name_param(params: &Value) -> Result<String, Error> {
    let raw = require_str(params, "name")?;
    context_name(&raw).ok_or_else(|| Error::invalid_params(format!("bad context name {raw:?}")))
}

/// `context.list {project}` → `{project, dir, files}`.
pub fn context_list(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::PROJECT_CONTEXT)?;
    let p = project_param(sh, params)?;
    Ok(json!({
        "project": p,
        "dir": format!("work/{p}/{CONTEXT_DIR}"),
        "files": list_context(&sh.root, &p),
    }))
}

/// `context.get {project, name}` → `{project, name, title, text}`.
pub fn context_get(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::PROJECT_CONTEXT)?;
    let p = project_param(sh, params)?;
    let name = name_param(params)?;
    let text = crate::files::read_regular(&context_dir(&sh.root, &p), &name)
        .map_err(|_| Error::invalid_params(format!("no context file {name}")))?;
    Ok(json!({"project": p, "name": name, "title": title_of(&name, &text), "text": text}))
}

/// `context.put {project, name, text, append?}` → `{project, name, bytes, seqs}`. 프로젝트 주제에
/// `context.changed`를 남긴다(다른 기기가 목록을 다시 읽는다).
pub async fn context_put(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::PROJECT_CONTEXT)?;
    let p = project_param(&sh, params)?;
    let name = name_param(params)?;
    let text = params
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::invalid_params("text required"))?
        .to_string();
    let append = params.get("append").and_then(|v| v.as_bool()) == Some(true);
    let root = sh.root.clone();
    let (p2, n2) = (p.clone(), name.clone());
    let bytes = tokio::task::spawn_blocking(move || write_context(&root, &p2, &n2, &text, append))
        .await
        .map_err(blocking_err)?
        .map_err(|e| Error::invalid_params(format!("{e:#}")))?;
    let seqs = sh
        .append(vec![NewEvent::new(
            project_topic(&format!("work/{p}")),
            "context.changed",
            json!({"name": name, "bytes": bytes, "append": append}),
        )])
        .await?;
    Ok(json!({"project": p, "name": name, "bytes": bytes, "seqs": seqs}))
}

/// 봇 첫 브리프에 붙이는 맥락 안내. 파일 목록과 쓰는 법을 담는다.
pub fn context_brief(root: &Path, project: &str) -> String {
    let dir = context_dir(root, project);
    let files = list_context(root, project);
    let mut s = String::from("\n\n## 프로젝트 맥락\n\n");
    s.push_str(&format!(
        "이 프로젝트의 공유 맥락(명세·조사·규칙)은 `{}`에 있다. 일을 시작하기 전에 관련 파일을 \
         `context_read`로 읽어라. 새로 알게 된 규칙·조사 결과·결정은 `context_write`(append=true)로 \
         짧게 보태라. 다음 봇이 다시 알아내지 않아도 되게 하는 것이 목적이다.\n",
        dir.display()
    ));
    if files.is_empty() {
        s.push_str("- (아직 파일이 없다. 필요하면 `conventions.md` 같은 이름으로 만든다)\n");
    } else {
        for f in &files {
            s.push_str(&format!(
                "- `{}` — {}\n",
                f["name"].as_str().unwrap_or(""),
                f["title"].as_str().unwrap_or("")
            ));
        }
    }
    s
}

// =====================================================================
// 조정만 하는 오케스트레이터
// =====================================================================

/// 오케스트레이터가 쓰지 못하는 파일 쓰기 도구(Claude Code 이름).
pub const EDIT_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];
/// 같은 뜻의 ACP 도구 종류.
const ACP_WRITE_KINDS: &[&str] = &["edit", "delete", "move", "execute"];

/// 조정만 하는 오케스트레이터가 거절당할 때 받는 말.
pub const COORDINATOR_DENY: &str =
    "조정만 하는 오케스트레이터는 파일을 고치거나 명령을 돌리지 않는다. \
카드를 만들고(필요하면 하위 카드로 쪼개고) 워커에게 맡겨라.";

/// 오케스트레이터 권한 정책에서 파일 쓰기를 뺀다: 허용 목록에서 지우고 막는 목록에 넣고,
/// 편집 자동 승인(`acceptEdits`)도 끈다.
pub fn coordinator_policy(mut p: PermissionPolicy) -> PermissionPolicy {
    p.allow.retain(|a| {
        let name = a.split('(').next().unwrap_or(a);
        !EDIT_TOOLS.contains(&name)
            && !a.starts_with("Bash(git commit")
            && !a.starts_with("Bash(git add")
    });
    for t in EDIT_TOOLS.iter().map(|s| s.to_string()).chain([
        "Bash(git commit:*)".to_string(),
        "Bash(git add:*)".to_string(),
    ]) {
        if !p.deny.contains(&t) {
            p.deny.push(t);
        }
    }
    p.default_mode = Some("default".into());
    p
}

/// 권한 요청이 조정만 하는 오케스트레이터에게 막히는 도구인가(쓰기·명령).
pub fn coordinator_denies(tool: &str) -> bool {
    EDIT_TOOLS.contains(&tool) || tool == "Bash" || ACP_WRITE_KINDS.contains(&tool)
}

/// 조정만 하는 오케스트레이터의 브리프 덧말.
pub fn coordinator_brief() -> &'static str {
    "\n\n## 조정만 한다\n\n\
     - 너는 코드를 직접 고치지 않는다. 파일 쓰기·편집과 명령 실행은 막혀 있다.\n\
     - 일을 계획하고, 카드로 나누고, 워커를 붙이고, 끝난 일을 사람에게 가져가는 것이 네 일이다.\n\
     - 읽기(Read·Glob·Grep, `git status`·`git diff`)는 할 수 있다. 바꿀 것은 워커에게 `send`로 맡긴다.\n"
}

// =====================================================================
// 하위 카드
// =====================================================================

/// 모든 카드의 `(자식, 부모)` 짝(부모는 카드 경로로 맞춘다). 부모를 찾지 못한 짝은 뺀다.
pub fn links(root: &Path) -> Vec<(String, String)> {
    let Ok(layout) = index::scan_layout(root) else {
        return vec![];
    };
    let mut fronts = vec![];
    for rel in &layout.cards {
        let Ok(content) = std::fs::read_to_string(root.join(rel).join("task.md")) else {
            continue;
        };
        if let Ok(cs) = card_state(&content) {
            fronts.push((rel.clone(), cs.front));
        }
    }
    let find = |needle: &str| -> Option<String> {
        let needle = needle.trim_end_matches('/');
        fronts
            .iter()
            .find(|(rel, f)| {
                rel == needle
                    || rel.rsplit('/').next() == Some(needle)
                    || (!needle.is_empty() && f.id == needle)
            })
            .or_else(|| {
                fronts
                    .iter()
                    .find(|(_, f)| needle.len() >= 6 && f.id.starts_with(needle))
            })
            .map(|(rel, _)| rel.clone())
    };
    let mut out = vec![];
    for (rel, f) in &fronts {
        if let Some(p) = f.parent.as_deref().filter(|p| !p.trim().is_empty()) {
            if let Some(prel) = find(p).filter(|x| x != rel) {
                out.push((rel.clone(), prel));
            }
        }
    }
    out.sort();
    out
}

/// `cards.links {project?}` → `{links: [{card, parent}]}`.
pub async fn cards_links(sh: &Shared, params: &Value) -> Result<Value, Error> {
    need(sh, ids::FAN_OUT)?;
    let project = params
        .get("project")
        .and_then(|v| v.as_str())
        .map(String::from);
    let root = sh.root.clone();
    let all = tokio::task::spawn_blocking(move || links(&root))
        .await
        .map_err(blocking_err)?;
    let rows: Vec<Value> = all
        .into_iter()
        .filter(|(c, _)| {
            project
                .as_deref()
                .is_none_or(|p| c.starts_with(&format!("work/{p}/")))
        })
        .map(|(c, p)| json!({"card": c, "parent": p}))
        .collect();
    Ok(json!({"links": rows}))
}

/// `card.add`의 `parent`를 카드 경로로 맞춘다(하위 카드 기능이 켜져 있을 때).
pub fn normalize_parent(sh: &Shared, params: &Value) -> Result<Option<String>, Error> {
    match params.get("parent").and_then(|v| v.as_str()) {
        Some(p) if !p.trim().is_empty() => resolve_card(sh, p).map(Some),
        _ => Ok(None),
    }
}

/// `card.split {card, children: [{title, body?} | "제목"]}` → `{parent, cards}`. 하위 카드는
/// 부모와 같은 프로젝트·단계 경로로 만든다. 부모 주제에 `card.split`을 남긴다.
pub async fn card_split(sh: Arc<Shared>, params: &Value) -> Result<Value, Error> {
    need(&sh, ids::FAN_OUT)?;
    let parent = resolve_card(&sh, &require_str(params, "card")?)?;
    let content = std::fs::read_to_string(sh.root.join(&parent).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let front = card_state(&content)
        .map_err(|e| Error::internal(e.to_string()))?
        .front;
    let kids: Vec<(String, Option<String>)> = params
        .get("children")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|c| match c {
                    Value::String(t) => Some((t.trim().to_string(), None)),
                    Value::Object(_) => c["title"]
                        .as_str()
                        .map(|t| (t.trim().to_string(), c["body"].as_str().map(String::from))),
                    _ => None,
                })
                .filter(|(t, _)| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if kids.is_empty() {
        return Err(Error::invalid_params("children (titles) required"));
    }
    if kids.len() > 20 {
        return Err(Error::invalid_params("at most 20 children at once"));
    }
    let mut made = vec![];
    for (title, body) in kids {
        let mut p = json!({
            "project": front.project,
            "title": title,
            "parent": parent,
        });
        if !front.path.is_empty() {
            p["path"] = json!(front.path);
        }
        if let Some(b) = body {
            p["body"] = json!(b);
        }
        let v = card_add(sh.clone(), &p).await?;
        made.push(v["path"].as_str().unwrap_or_default().to_string());
    }
    let seqs = sh
        .append(vec![NewEvent::new(
            card_topic(&parent),
            "card.split",
            json!({"children": made}),
        )])
        .await?;
    Ok(json!({"parent": parent, "cards": made, "seqs": seqs}))
}

/// 카드가 끝났을 때: 형제가 모두 끝났으면 부모 주제에 `card.children_done`을 남긴다.
pub async fn after_status(sh: &Shared, card: &str, status: &str) {
    if status != "done" || !sh.features.on(ids::FAN_OUT) {
        return;
    }
    let root = sh.root.clone();
    let card = card.to_string();
    let found = tokio::task::spawn_blocking(move || {
        let all = links(&root);
        let parent = all.iter().find(|(c, _)| *c == card)?.1.clone();
        let kids: Vec<String> = all
            .iter()
            .filter(|(_, p)| *p == parent)
            .map(|(c, _)| c.clone())
            .collect();
        let done = kids.iter().all(|k| {
            std::fs::read_to_string(root.join(k).join("task.md"))
                .ok()
                .and_then(|t| card_state(&t).ok())
                .is_some_and(|cs| cs.front.status == "done")
        });
        done.then_some((parent, kids))
    })
    .await
    .ok()
    .flatten();
    if let Some((parent, kids)) = found {
        let _ = sh
            .append(vec![NewEvent::new(
                card_topic(&parent),
                "card.children_done",
                json!({"children": kids}),
            )])
            .await;
    }
}

/// 하위 카드 안내(오케스트레이터 브리프 덧말).
pub fn fan_out_brief() -> &'static str {
    "\n\n## 하위 카드\n\n\
     - 큰 카드는 `card_split`(card, children=[제목…])으로 하위 카드 여럿으로 쪼갠다. 하위 카드는 부모와 같은 단계 경로로 시작한다.\n\
     - 하위 카드마다 `instance_start`로 워커를 붙인다. 하위 카드가 모두 끝나면 `card.children_done`이 온다. 그때 부모 카드를 정리한다.\n"
}

// =====================================================================
// 완료 후 검토 대기
// =====================================================================

/// 검토 질문의 답: 받기.
pub const ACCEPT: &str = jc_core::features::review::ACCEPT;
/// 검토 질문의 답: 돌려보내기.
pub const RETURN: &str = jc_core::features::review::RETURN;

/// 이 이벤트가 검토 질문인가.
pub fn is_review(ev: &Value) -> bool {
    ev["kind"].as_str() == Some("msg.ask") && ev["body"]["review"].as_bool() == Some(true)
}

/// 답 글을 받기/돌려보내기로 가른다. 돌려보내면 메모(없으면 빈 글)를 준다.
pub fn review_verdict(text: &str) -> Result<(), String> {
    let t = text.trim();
    if [ACCEPT, "수락", "accept", "ok", "승인"]
        .iter()
        .any(|a| t.eq_ignore_ascii_case(a))
    {
        return Ok(());
    }
    let note = t
        .strip_prefix(RETURN)
        .unwrap_or(t)
        .trim_start_matches([':', ' ', '·', '-'])
        .trim();
    Err(note.to_string())
}

/// 워커가 일을 끝냈다고 보고했다: 사람에게 검토 질문을 올린다.
pub async fn on_report_done(sh: &Shared, topic: &str, body: &Value) {
    if !sh.features.on(ids::REVIEW_RETURN) || !topic.contains("/card/") {
        return;
    }
    // 여러 에이전트 비교의 시도는 사람이 비교 화면에서 고른다(시도마다 검토를 열지 않는다).
    if body["actor"]["instance"]
        .as_str()
        .is_some_and(crate::bestof::is_attempt)
    {
        return;
    }
    let summary = body["summary"].as_str().unwrap_or("").trim();
    let question = if summary.is_empty() {
        "워커가 이 단계를 끝냈습니다. 검토하고 받거나 돌려보내 주세요.".to_string()
    } else {
        format!("검토해 주세요: {summary}")
    };
    let _ = sh
        .append(vec![NewEvent::new(
            topic.to_string(),
            "msg.ask",
            json!({
                "question": question,
                "options": [ACCEPT, RETURN],
                "review": true,
                "summary": summary,
                "instance": body["actor"]["instance"],
                "actor": {"role": "system", "instance": body["actor"]["instance"], "card": body["actor"]["card"]},
            }),
        )
        .with_actor("system:review")])
        .await;
}

/// 이 카드에 열린 검토 질문이 있으면 그 seq.
pub async fn open_review(sh: &Shared, card: &str) -> Option<u64> {
    let root = sh.root.clone();
    let topic = card_topic(card);
    let project = card.split('/').nth(1).map(String::from);
    tokio::task::spawn_blocking(move || {
        let (items, _) = crate::inbox::list(&root, project.as_deref()).ok()?;
        items
            .iter()
            .find(|i| i["topic"] == topic.as_str() && i["review"] == true)
            .and_then(|i| i["seq"].as_u64())
    })
    .await
    .ok()
    .flatten()
}

/// 봇(인스턴스)이 부른 요청인가.
pub fn called_by_agent() -> bool {
    crate::access::current_actor().is_some_and(|a| a.starts_with("instance:"))
}

/// 검토 질문에 답한다(`inbox.answer`가 검토 질문이면 여기로 온다).
pub async fn answer_review(sh: Arc<Shared>, q: &Value, text: &str) -> Result<Value, Error> {
    let reply_to = q["seq"].as_u64().unwrap_or(0);
    let topic = q["topic"].as_str().unwrap_or("").to_string();
    let seg: Vec<&str> = topic.split('/').collect();
    let (project, card) = match seg.as_slice() {
        ["project", p, "card", c, ..] => (p.to_string(), format!("work/{p}/{c}")),
        _ => return Err(Error::refused("review has no card", "no_target")),
    };
    let content = std::fs::read_to_string(sh.root.join(&card).join("task.md"))
        .map_err(|e| Error::internal(e.to_string()))?;
    let cs = card_state(&content).map_err(|e| Error::internal(e.to_string()))?;
    match review_verdict(text) {
        Ok(()) => {
            let mut seqs = sh
                .append(vec![NewEvent::new(
                    topic.clone(),
                    "msg.human",
                    json!({"text": ACCEPT, "from": "human", "reply_to": reply_to, "review": "accepted"}),
                )])
                .await?;
            let mut front = cs.front.clone();
            let from = front.stage.clone();
            let to = match front.next_stage().map(String::from) {
                Some(next) => {
                    front.path_index += 1;
                    front.stage = next.clone();
                    front.status = "idle".into();
                    seqs.extend(
                        set_front_cmd(
                            &sh,
                            &card,
                            front,
                            "card.stage_changed",
                            json!({"from": from, "to": next, "source": "review"}),
                        )
                        .await?,
                    );
                    next
                }
                None => {
                    let st = front.status.clone();
                    front.status = "done".into();
                    seqs.extend(
                        set_front_cmd(
                            &sh,
                            &card,
                            front,
                            "card.status_changed",
                            json!({"from": st, "to": "done", "source": "review"}),
                        )
                        .await?,
                    );
                    after_status(&sh, &card, "done").await;
                    String::new()
                }
            };
            seqs.extend(
                sh.append(vec![NewEvent::new(
                    topic,
                    "card.review_accepted",
                    json!({"reply_to": reply_to, "from": from, "to": to}),
                )])
                .await?,
            );
            Ok(
                json!({"reply_to": reply_to, "review": "accepted", "card": card,
                      "stage": if to.is_empty() { from } else { to.clone() },
                      "done": to.is_empty(), "seq": seqs.last()}),
            )
        }
        Err(note) => {
            let msg = if note.is_empty() {
                "[검토] 사람이 이 단계의 결과를 돌려보냈다. 다시 확인하고 고쳐서 `report`(status=done)로 알려라."
                    .to_string()
            } else {
                format!(
                    "[검토] 사람이 이 단계의 결과를 돌려보냈다: {note}\n고쳐서 다시 `report`(status=done)로 알려라."
                )
            };
            // 카드의 봇에게 전한다. 쉬고 있으면 깨운다. 깨우지 못해도 돌려보낸 것은 남긴다.
            let speaker = q["body"]["actor"]["instance"]
                .as_str()
                .or_else(|| q["body"]["instance"].as_str())
                .map(String::from);
            let (inst, delivered) = deliver_to_card(&sh, &project, &card, speaker, &msg).await;
            let shown = if note.is_empty() {
                RETURN.to_string()
            } else {
                format!("{RETURN}: {note}")
            };
            let mut seqs = sh
                .append(vec![NewEvent::new(
                    topic.clone(),
                    "msg.human",
                    json!({"text": shown, "from": "human", "reply_to": reply_to,
                           "review": "returned", "to": inst}),
                )])
                .await?;
            let mut front = cs.front.clone();
            let st = front.status.clone();
            front.status = if delivered { "working" } else { "idle" }.into();
            let to = front.status.clone();
            seqs.extend(
                set_front_cmd(
                    &sh,
                    &card,
                    front,
                    "card.status_changed",
                    json!({"from": st, "to": to, "source": "review"}),
                )
                .await?,
            );
            seqs.extend(
                sh.append(vec![NewEvent::new(
                    topic,
                    "card.review_returned",
                    json!({"reply_to": reply_to, "note": note, "delivered": delivered}),
                )])
                .await?,
            );
            Ok(
                json!({"reply_to": reply_to, "review": "returned", "card": card,
                      "instance": inst, "delivered": delivered, "seq": seqs.last()}),
            )
        }
    }
}

/// 카드의 봇에게 글을 전한다. `speaker`(그 말을 낸 인스턴스)가 떠 있으면 그것, 아니면 카드에 떠 있는
/// 첫 인스턴스(여러 에이전트 비교의 시도 `bo-`는 빼고), 없으면 워커를 새로 띄운다(봇은 `speaker`의 봇,
/// 모르면 `worker`). `(인스턴스, 전했는가)`.
pub async fn deliver_to_card(
    sh: &Arc<Shared>,
    project: &str,
    card: &str,
    speaker: Option<String>,
    msg: &str,
) -> (Option<String>, bool) {
    let live = sh.instances.list().await;
    let found = live
        .iter()
        .find(|i| Some(&i.id) == speaker.as_ref() && i.state != "exited")
        .or_else(|| {
            live.iter().find(|i| {
                i.card.as_deref() == Some(card)
                    && i.state != "exited"
                    && !crate::bestof::is_attempt(&i.id)
            })
        })
        .map(|i| i.id.clone());
    let inst = match found {
        Some(i) => Some(i),
        None => {
            let root = sh.root.clone();
            let sp = speaker.clone();
            let bot =
                tokio::task::spawn_blocking(move || sp.and_then(|s| bot_of_instance(&root, &s)))
                    .await
                    .ok()
                    .flatten()
                    .filter(|b| b != "orchestrator")
                    .unwrap_or_else(|| "worker".to_string());
            let p = json!({"role": "worker", "project": project, "card": card, "bot": bot});
            instance_start(sh.clone(), &p)
                .await
                .ok()
                .and_then(|v| v["instance"]["id"].as_str().map(String::from))
        }
    };
    let delivered = match &inst {
        Some(i) => sh.instances.send(i, msg).await.is_ok(),
        None => false,
    };
    (inst, delivered)
}

/// 검토 대기 안내(워커·오케스트레이터 브리프 덧말).
pub fn review_brief(orchestrator: bool) -> &'static str {
    if orchestrator {
        "\n\n## 완료 후 검토\n\n\
         - 워커가 단계를 끝내면(`report` done) 사람이 먼저 검토한다. 그 보고로는 깨지 않고, 사람이 받기 전에는 `card_advance`가 거절된다.\n\
         - 사람이 받으면 카드가 다음 단계로 옮겨지고(`card.stage_changed`) 그때 깬다. 다음 단계의 워커를 붙여라.\n"
    } else {
        "\n\n## 완료 후 검토\n\n\
         - `report`(status=done)를 하면 사람이 검토한다. 돌려보내면 메모가 새 메시지로 온다. 고쳐서 다시 done으로 알려라.\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_names() {
        assert_eq!(
            context_name("conventions").as_deref(),
            Some("conventions.md")
        );
        assert_eq!(
            context_name(" api spec.md ").as_deref(),
            Some("api-spec.md")
        );
        assert_eq!(context_name("결정 기록").as_deref(), Some("결정-기록.md"));
        for bad in ["", ".md", "../x", "a/b", ".hidden", "a\\b", "x..y", "a*b"] {
            assert!(context_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn titles() {
        assert_eq!(title_of("a.md", "\n# 규칙\n본문"), "규칙");
        assert_eq!(title_of("a.md", "본문"), "a");
    }

    #[test]
    fn write_and_list_context() {
        let d = jc_core::short_temp_root("jcx");
        std::fs::create_dir_all(d.join("work/p1")).unwrap();
        assert!(list_context(&d, "p1").is_empty());
        write_context(&d, "p1", "b.md", "# 둘\n", false).unwrap();
        write_context(&d, "p1", "a.md", "# 하나\n첫 줄", false).unwrap();
        let n = write_context(&d, "p1", "a.md", "둘째 줄", true).unwrap();
        let text = std::fs::read_to_string(context_dir(&d, "p1").join("a.md")).unwrap();
        assert_eq!(text, "# 하나\n첫 줄\n\n둘째 줄");
        assert_eq!(n, text.len());
        let l = list_context(&d, "p1");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["name"], "a.md");
        assert_eq!(l[0]["title"], "하나");
        assert!(write_context(&d, "p1", "big.md", &"x".repeat(CONTEXT_MAX + 1), false).is_err());
        let brief = context_brief(&d, "p1");
        assert!(brief.contains("`a.md` — 하나"), "{brief}");
        assert!(brief.contains("context_write"));
    }

    #[test]
    fn coordinator_policy_removes_writes() {
        let p = coordinator_policy(PermissionPolicy::default_policy());
        for t in EDIT_TOOLS {
            assert!(!p.allow.iter().any(|a| a == t), "{t} still allowed");
            assert!(p.deny.iter().any(|a| a == t), "{t} not denied");
        }
        assert!(!p.allow.iter().any(|a| a.starts_with("Bash(git commit")));
        assert!(p.allow.iter().any(|a| a == "Read"));
        assert_eq!(p.default_mode.as_deref(), Some("default"));
        // 두 번 적용해도 같은 모양.
        let q = coordinator_policy(p.clone());
        assert_eq!(p.deny, q.deny);
        assert!(coordinator_denies("Edit"));
        assert!(coordinator_denies("Bash"));
        assert!(coordinator_denies("edit"));
        assert!(!coordinator_denies("Read"));
        assert!(!coordinator_denies("WebFetch"));
    }

    #[test]
    fn verdicts() {
        assert_eq!(review_verdict("받기"), Ok(()));
        assert_eq!(review_verdict(" accept "), Ok(()));
        assert_eq!(review_verdict("돌려보내기"), Err(String::new()));
        assert_eq!(
            review_verdict("돌려보내기: 테스트가 빠졌다"),
            Err("테스트가 빠졌다".into())
        );
        assert_eq!(
            review_verdict("로그를 더 남겨"),
            Err("로그를 더 남겨".into())
        );
        assert!(is_review(
            &json!({"kind": "msg.ask", "body": {"review": true}})
        ));
        assert!(!is_review(&json!({"kind": "msg.ask", "body": {}})));
    }

    #[test]
    fn links_resolve_parent_by_path_or_id() {
        let d = jc_core::short_temp_root("jcl");
        let (mut ws, _) = jc_core::Workspace::init(&d, "t").unwrap();
        ws.add_project("p1", None).unwrap();
        let parent = ws
            .add_card(jc_core::NewCard {
                project: "p1".into(),
                title: "parent".into(),
                ..Default::default()
            })
            .unwrap();
        let prel = format!("work/p1/{}", parent.file_name().unwrap().to_string_lossy());
        let pid = ws.find_card(&prel).unwrap().state.front.id;
        ws.add_card(jc_core::NewCard {
            project: "p1".into(),
            title: "by path".into(),
            parent: Some(prel.clone()),
            ..Default::default()
        })
        .unwrap();
        ws.add_card(jc_core::NewCard {
            project: "p1".into(),
            title: "by id".into(),
            parent: Some(pid),
            ..Default::default()
        })
        .unwrap();
        ws.add_card(jc_core::NewCard {
            project: "p1".into(),
            title: "orphan".into(),
            parent: Some("nope".into()),
            ..Default::default()
        })
        .unwrap();
        let l = links(&d);
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l.iter().all(|(_, p)| *p == prel));
    }
}
