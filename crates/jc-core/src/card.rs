//! 카드 생성·조회.

use crate::event::NewEvent;
use crate::proto::body::{CardAdded, CardCreated};
use crate::taskmd::{self, Front, RepoRef, DEFAULT_BODY};
use crate::topic::{card_topic, project_topic};
use crate::ulid;
use crate::workspace::Workspace;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct NewCard {
    pub project: String,
    pub title: String,
    pub path: Vec<String>,
    pub repos: Vec<RepoRef>,
    pub depends_on: Vec<String>,
    pub parent: Option<String>,
    /// 본문을 직접 줄 때(없으면 기본 양식).
    pub body: Option<String>,
}

/// 폴더 이름: `<slug>-<ulid 뒤 6자>`. slug가 없으면 ULID 전체(소문자).
pub fn card_dir_name(title: &str, id: &str) -> String {
    let slug: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c.is_whitespace() || c == '-' || c == '_' {
                '-'
            } else {
                '\u{0}' // CJK 등은 slug에 넣지 않는다
            }
        })
        .filter(|c| *c != '\u{0}')
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = slug.chars().take(40).collect::<String>();
    let tail = &id[id.len() - 6..];
    if slug.is_empty() {
        // 제목이 비-ASCII(한글 등)면 slug 없이 만든다.
        format!("card-{}", tail.to_lowercase())
    } else {
        format!("{slug}-{}", tail.to_lowercase())
    }
}

/// 카드 폴더와 `task.md`만 만든다(이벤트는 호출자가 일지에 넣는다).
/// 서버의 쓰기 스레드와 CLI가 같은 코드를 쓰게 하려고 분리했다.
pub fn materialize(ws_root: &std::path::Path, c: &NewCard) -> Result<(String, String, Front)> {
    let project_rel = project_dir(ws_root, &c.project)?;
    let id = ulid::new_id();
    let dir = card_dir_name(&c.title, &id);
    let rel = format!("{project_rel}/{dir}");
    let abs = ws_root.join(&rel);
    if abs.exists() {
        bail!("card dir exists: {}", abs.display());
    }
    let front = Front {
        id: id.clone(),
        title: c.title.clone(),
        project: c.project.clone(),
        created: crate::ulid::date_from_ms(crate::event::now_ms()),
        repos: c.repos.clone(),
        path: c.path.clone(),
        stage: c.path.first().cloned().unwrap_or_default(),
        status: "idle".into(),
        path_index: 0,
        depends_on: c.depends_on.clone(),
        parent: c.parent.clone(),
    };
    let body = c.body.clone().unwrap_or_else(|| DEFAULT_BODY.to_string());
    let doc = taskmd::render_new_card(&front, &body)?;
    write_new_card(&abs, &doc)?;
    Ok((rel, id, front))
}

/// 프로젝트 이름은 slug(`names::is_project`)여야 한다. instance.start와 같은 규칙이라
/// `..`·`/`로 워크스페이스 밖에 쓰지 못하고, 손으로 만든 `my.proj` 같은 폴더도 받지 않는다.
pub fn valid_project_name(p: &str) -> bool {
    crate::names::is_project(p)
}

/// 프로젝트 이름을 검사하고 `work/<p>`를 돌려준다.
fn project_dir(ws_root: &std::path::Path, project: &str) -> Result<String> {
    if project.is_empty() {
        bail!("project required");
    }
    crate::names::check_project(project)?;
    let project_rel = format!("work/{project}");
    let abs = ws_root.join(&project_rel);
    if !abs.is_dir() {
        bail!("no such project: {project}");
    }
    // 심볼릭 링크로 밖을 가리켜도 막는다.
    let work = ws_root.join("work").canonicalize()?;
    if !abs.canonicalize()?.starts_with(&work) {
        bail!("project outside workspace: {project}");
    }
    Ok(project_rel)
}

/// 카드 폴더와 `task.md`를 만들고 디렉터리 항목까지 내린다.
fn write_new_card(abs: &std::path::Path, doc: &str) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(abs).with_context(|| format!("create {}", abs.display()))?;
    let mut f = std::fs::File::create(abs.join("task.md"))?;
    f.write_all(doc.as_bytes())?;
    f.sync_data()?;
    std::fs::File::open(abs)?.sync_all()?;
    if let Some(p) = abs.parent() {
        std::fs::File::open(p)?.sync_all()?;
    }
    Ok(())
}

impl Workspace {
    /// 카드를 만든다. 폴더·`task.md`를 쓰고 `card.created` 이벤트를 남긴다.
    /// **서버가 돌고 있으면 쓰지 않는다** — 그때는 RPC(`card.add`)를 써야 seq가 어긋나지 않는다.
    pub fn add_card(&mut self, c: NewCard) -> Result<PathBuf> {
        let (rel, id, front) = materialize(&self.root, &c)?;
        let project_rel = format!("work/{}", front.project);
        let mut store = self.store()?;
        store.append(vec![NewEvent::typed(
            card_topic(&rel),
            &CardCreated {
                id: id.clone(),
                title: front.title.clone(),
                project: front.project.clone(),
                path: front.path.clone(),
                repos: front.repos.clone(),
                depends_on: front.depends_on.clone(),
                parent: front.parent.clone(),
            },
        )])?;
        store.append(vec![NewEvent::typed(
            project_topic(&project_rel),
            &CardAdded {
                card: rel.clone(),
                id,
                title: front.title,
                remote: None,
            },
        )])?;
        Ok(self.root.join(&rel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        let id = "01S5CARD00000000000000AB";
        assert_eq!(card_dir_name("로그인 rate limit", id), "rate-limit-0000ab");
        assert_eq!(card_dir_name("", id), "card-0000ab");
        assert_eq!(card_dir_name("a  b__c", id), "a-b-c-0000ab");
    }

    #[test]
    fn project_name_cannot_escape_workspace() {
        let d = crate::short_temp_root("jcp");
        let (mut ws, _) = Workspace::init(&d, "t").unwrap();
        ws.add_project("p1", None).unwrap();
        for bad in [
            "../..",
            "../../outside",
            "..",
            ".",
            "/etc",
            "p1/../..",
            ".jadecode",
        ] {
            let nc = NewCard {
                project: bad.into(),
                title: "pwn".into(),
                ..Default::default()
            };
            assert!(materialize(&d, &nc).is_err(), "{bad}");
            assert!(ws.add_card(nc).is_err(), "{bad}");
        }
        // 워크스페이스 밖에 아무것도 생기지 않았다.
        let parent = d.parent().unwrap();
        let leaked = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("pwn-"));
        assert!(!leaked);
        // 정상 이름은 된다.
        let ok = NewCard {
            project: "p1".into(),
            title: "fine".into(),
            ..Default::default()
        };
        assert!(materialize(&d, &ok).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 일지 파일에서 `kind` 줄의 본문 글자를 그대로 꺼낸다(다시 직렬화하지 않는다).
    fn body_text(journal: &std::path::Path, kind: &str) -> String {
        let j = std::fs::read_to_string(journal).unwrap();
        let line = j
            .lines()
            .rfind(|l| l.contains(&format!("\"kind\":\"{kind}\"")))
            .unwrap_or_else(|| panic!("no {kind}: {j}"));
        let at = line.find("\"body\":").unwrap() + "\"body\":".len();
        let mut it =
            serde_json::Deserializer::from_str(&line[at..]).into_iter::<serde::de::IgnoredAny>();
        it.next().unwrap().unwrap();
        line[at..at + it.byte_offset()].to_string()
    }

    /// add_card가 쓰는 card.created·card.added 줄은 예전 `json!` 글자와 바이트가 같다(두 모드 모두).
    #[test]
    fn add_card_writes_old_event_bytes() {
        let tmp = crate::testkit::TempRoot::new("jcac");
        let (mut ws, _) = Workspace::init(tmp.path(), "t").unwrap();
        ws.add_project("p1", None).unwrap();
        let repos = vec![RepoRef {
            repo: "api".into(),
            branch: "feat/x".into(),
            base: "main".into(),
        }];
        let abs = ws
            .add_card(NewCard {
                project: "p1".into(),
                title: "로그인 rate limit".into(),
                path: vec!["refine".into(), "implement".into()],
                repos: repos.clone(),
                depends_on: vec!["work/p1/other".into()],
                parent: None,
                body: None,
            })
            .unwrap();
        let rel = abs
            .strip_prefix(&ws.root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let cs = crate::taskmd::read_card(&ws.root, &rel).unwrap();
        let id = cs.id().to_string();
        let (title, project) = ("로그인 rate limit", "p1");
        let path = vec!["refine".to_string(), "implement".to_string()];
        let depends_on = vec!["work/p1/other".to_string()];
        let parent: Option<String> = None;
        assert_eq!(
            body_text(&abs.join("events.jsonl"), "card.created"),
            serde_json::json!({"id":id,"title":title,"project":project,"path":path,
                "repos":repos,"depends_on":depends_on,"parent":parent})
            .to_string()
        );
        assert_eq!(
            body_text(&ws.root.join("work/p1/events.jsonl"), "card.added"),
            serde_json::json!({"card":rel,"id":id,"title":title}).to_string()
        );
    }

    /// 손으로 만든 `work/my.proj`도 카드 프로젝트로 받지 않는다(instance.start와 같은 slug 규칙).
    #[test]
    fn hand_made_dotted_project_is_refused() {
        let tmp = crate::testkit::TempRoot::new("jcpd");
        let (mut ws, _) = Workspace::init(tmp.path(), "t").unwrap();
        std::fs::create_dir_all(ws.root.join("work/my.proj")).unwrap();
        let nc = NewCard {
            project: "my.proj".into(),
            title: "x".into(),
            ..Default::default()
        };
        let e = materialize(&ws.root, &nc).unwrap_err().to_string();
        assert!(e.contains("my.proj"), "{e}");
        assert!(ws.add_card(nc).is_err());
        assert!(!valid_project_name("my.proj"));
        assert!(valid_project_name("rate-limit"));
        // 아무 카드 폴더도 생기지 않았다.
        let n = std::fs::read_dir(ws.root.join("work/my.proj"))
            .unwrap()
            .count();
        assert_eq!(n, 0);
    }
}
