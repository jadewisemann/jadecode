//! 파일 다루기(filetools.rs): 편집기로 열기, 워크트리 정리, 파일 탭, 파일 첨부, 봇 기억 파일.
//! 깃발이 모두 꺼져 있으면 카드 패널·컴포저·설정에 새 것이 보이지 않고 새 동작도 보내지 않는다.
mod common;
use common::*;
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::filetools::{
    AttachedFile, BotMemory, FileBody, FileEntry, MemFile, WorktreeEntry, WorktreeReport,
};
use jc_client_core::look::Layout;
use jc_client_core::prefs;
use jc_proto::features::{FeatureSet, ids};
use nsh_core::picker::PickedFile;
use std::time::Duration;

const C1: &str = "work/p1/c1";

fn feed(app: &mut App, o: Outcome) {
    app.outcomes.send(o).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    app.ui.settle();
}

fn flags(on: &[&str]) -> Outcome {
    let mut f = FeatureSet::new();
    for id in on {
        f.set(id, true);
    }
    Outcome::Features(f)
}

fn all_flags() -> Outcome {
    flags(&[
        ids::OPEN_IN_EDITOR,
        ids::WORKTREE_CLEANUP,
        ids::FILE_BROWSER,
        ids::ATTACHMENTS,
        ids::BOT_MEMORY,
    ])
}

fn press(app: &mut App, sel: &str) {
    app.ui.press(sel).unwrap_or_else(|e| panic!("{sel}: {e}"));
    app.ui.settle();
}

fn shows_id(app: &App, id: &str) -> bool {
    app.ui.screen().matches(&format!("id:{id}")).unwrap()
}

fn open(app: &mut App, card: &str) {
    press(app, "label:보드");
    app.ui.wait_for("id:kanban").unwrap();
    app.ui.settle();
    press(app, &format!("id:tile:{card}"));
    app.ui.wait_for("id:side").unwrap();
    app.ui.settle();
}

fn settings(app: &mut App, tab: &str) {
    press(app, "label:설정");
    press(app, &format!("id:settings-tab-{tab}"));
    app.ui.settle();
}

/// 이 기능들의 동작만 보인다.
fn new_kinds(sent: &[Action]) -> Vec<String> {
    sent.iter()
        .filter(|a| {
            matches!(
                a,
                Action::OpenEditor { .. }
                    | Action::LoadDir { .. }
                    | Action::ReadFile { .. }
                    | Action::Attach { .. }
                    | Action::LoadWorktrees
                    | Action::CleanWorktrees { .. }
                    | Action::SetWorktreeAuto(_)
                    | Action::LoadMemory
                    | Action::ReadMemory { .. }
                    | Action::SaveMemory { .. }
            )
        })
        .map(|a| format!("{a:?}"))
        .collect()
}

fn entry(name: &str, path: &str, dir: bool) -> FileEntry {
    FileEntry {
        name: name.into(),
        path: path.into(),
        dir,
        size: if dir { 0 } else { 120 },
    }
}

fn dir(card: &str, dir: &str, entries: Vec<FileEntry>) -> Outcome {
    Outcome::FileDir {
        card: card.into(),
        dir: dir.into(),
        entries,
        truncated: false,
    }
}

fn body(card: &str, b: FileBody) -> Outcome {
    Outcome::FileBody {
        card: card.into(),
        body: Box::new(b),
    }
}

const CARD_IDS: [&str; 3] = ["card-open-editor", "attach-button", "files-tab"];

#[test]
fn flags_off_nothing_changes() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[]));
    open(&mut app, C1);
    for id in CARD_IDS {
        assert!(!shows_id(&app, id), "{id}");
    }
    assert!(!app.ui.screen().matches("label:파일").unwrap());
    // 서버가 잘못 보내 와도 담지 않는다.
    feed(
        &mut app,
        dir(C1, "", vec![entry("task.md", "task.md", false)]),
    );
    feed(
        &mut app,
        Outcome::Worktrees {
            report: WorktreeReport::default(),
            note: None,
        },
    );
    settings(&mut app, "general");
    for id in ["editor-block", "worktrees-block"] {
        assert!(!shows_id(&app, id), "{id}");
    }
    settings(&mut app, "agents");
    app.ui.wait_for("id:agents").unwrap();
    assert!(!shows_id(&app, "memory-block"));
    // 오케스트레이터 컴포저에도 첨부 단추가 없다.
    press(&mut app, "label:오케스트레이터");
    assert!(!shows_id(&app, "attach-button"));
    assert!(new_kinds(&app.sent()).is_empty());
}

#[test]
fn editor_button_opens_with_the_template() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::OPEN_IN_EDITOR]));
    open(&mut app, C1);
    app.sent();
    press(&mut app, "id:card-open-editor");
    assert_eq!(
        new_kinds(&app.sent()),
        vec![format!(
            "{:?}",
            Action::OpenEditor {
                card: C1.into(),
                template: "code {path}".into(),
            }
        )]
    );
    // 설정 › 일반에서 명령을 바꾸면 그 명령으로 연다.
    settings(&mut app, "general");
    app.ui.wait_for("id:editor-block").unwrap();
    assert!(!shows_id(&app, "worktrees-block"));
    app.ui.type_text("id:editor-cmd", "zed {path}").unwrap();
    app.ui.settle();
    open(&mut app, C1);
    app.sent();
    press(&mut app, "id:card-open-editor");
    let sent = app.sent();
    assert!(
        sent.iter()
            .any(|a| matches!(a, Action::OpenEditor { template, .. } if template == "zed {path}")),
        "{sent:?}"
    );
}

#[test]
fn files_tab_lists_lazily_and_previews() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::FILE_BROWSER]));
    open(&mut app, C1);
    app.sent();
    press(&mut app, "label:파일");
    app.ui.wait_for("id:files-tab").unwrap();
    let sent = new_kinds(&app.sent());
    assert_eq!(
        sent,
        vec![format!(
            "{:?}",
            Action::LoadDir {
                card: C1.into(),
                dir: String::new()
            }
        )]
    );
    feed(
        &mut app,
        dir(
            C1,
            "",
            vec![
                entry("api", "api", true),
                entry("task.md", "task.md", false),
            ],
        ),
    );
    app.ui.wait_for("id:file:api").unwrap();
    assert!(!shows_id(&app, "file:api/main.rs"));
    // 폴더를 펼치면 그때 읽는다.
    press(&mut app, "id:file:api");
    let sent = new_kinds(&app.sent());
    assert_eq!(
        sent,
        vec![format!(
            "{:?}",
            Action::LoadDir {
                card: C1.into(),
                dir: "api".into()
            }
        )]
    );
    feed(
        &mut app,
        dir(
            C1,
            "api",
            vec![
                entry("logo.png", "api/logo.png", false),
                entry("main.rs", "api/main.rs", false),
            ],
        ),
    );
    app.ui.wait_for("id:file:api/main.rs").unwrap();

    // 글 파일은 고정폭으로.
    press(&mut app, "id:file:api/main.rs");
    assert!(
        new_kinds(&app.sent())
            .iter()
            .any(|a| a.contains("ReadFile") && a.contains("api/main.rs"))
    );
    feed(
        &mut app,
        body(
            C1,
            FileBody {
                path: "api/main.rs".into(),
                kind: "text".into(),
                mime: "text/plain".into(),
                size: 12,
                text: Some("fn main() {}".into()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:file-text").unwrap();
    app.ui.wait_for("text:fn main() {}").unwrap();

    // 마크다운은 간단히 그린다.
    press(&mut app, "id:file:task.md");
    feed(
        &mut app,
        body(
            C1,
            FileBody {
                path: "task.md".into(),
                kind: "markdown".into(),
                mime: "text/markdown".into(),
                size: 20,
                text: Some("---\nstage: a\n---\n# 쿠폰 버그\n\n고칠 것".into()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:file-markdown").unwrap();
    app.ui.wait_for("text:쿠폰 버그").unwrap();

    // 그림은 그림으로.
    press(&mut app, "id:file:api/logo.png");
    feed(
        &mut app,
        body(
            C1,
            FileBody {
                path: "api/logo.png".into(),
                kind: "image".into(),
                mime: "image/png".into(),
                size: 4,
                data: Some(jc_proto::b64::encode(b"\x89PNG")),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:file-image").unwrap();

    // 다시 고르면 읽어 둔 것을 쓴다.
    app.sent();
    press(&mut app, "id:file:api/main.rs");
    assert!(new_kinds(&app.sent()).is_empty());
    app.ui.wait_for("id:file-text").unwrap();

    // 깃발을 끄면 탭이 사라지고 대화 탭으로 돌아간다.
    feed(&mut app, flags(&[]));
    app.ui
        .wait_for_gone("id:files-tab", Duration::from_secs(5))
        .unwrap();
    assert!(!app.ui.screen().matches("label:파일").unwrap());
}

#[test]
fn files_tab_in_worktree_layout_and_on_phone() {
    let mut app = start_with(fixture(), |_| prefs::save_layout(Layout::Worktree));
    app.ui.wait_for("id:desk-worktree").unwrap();
    feed(&mut app, flags(&[ids::FILE_BROWSER, ids::OPEN_IN_EDITOR]));
    press(&mut app, &format!("id:tree-card:{C1}"));
    app.ui.wait_for("id:card-open-editor").unwrap();
    press(&mut app, "id:review-files");
    app.ui.wait_for("id:files-tab").unwrap();
    feed(
        &mut app,
        dir(C1, "", vec![entry("task.md", "task.md", false)]),
    );
    app.ui.wait_for("id:file:task.md").unwrap();
    press(&mut app, "id:review-changes");
    app.ui
        .wait_for_gone("id:files-tab", Duration::from_secs(5))
        .unwrap();

    // 휴대폰: 목록 → 고르면 미리보기 → ‹ 로 돌아온다.
    let mut app = start(fixture());
    app.ui
        .set_viewport(nsh_core::geometry::Size::new(
            nsh_core::geometry::px(390.),
            nsh_core::geometry::px(844.),
        ))
        .unwrap();
    app.ui.wait_for("id:tabs").unwrap();
    feed(&mut app, flags(&[ids::FILE_BROWSER]));
    press(&mut app, "id:tabs >> label:보드");
    press(&mut app, &format!("id:tile:{C1}"));
    press(&mut app, "label:파일");
    app.ui.wait_for("id:files-tab").unwrap();
    feed(
        &mut app,
        dir(C1, "", vec![entry("notes.txt", "notes.txt", false)]),
    );
    press(&mut app, "id:file:notes.txt");
    feed(
        &mut app,
        body(
            C1,
            FileBody {
                path: "notes.txt".into(),
                kind: "text".into(),
                mime: "text/plain".into(),
                size: 5,
                text: Some("hello".into()),
                ..Default::default()
            },
        ),
    );
    app.ui.wait_for("id:file-text").unwrap();
    assert!(!shows_id(&app, "files-tree"));
    press(&mut app, "id:files-back");
    app.ui.wait_for("id:files-tree").unwrap();
}

fn attached(key: &str, name: &str, path: &str) -> Outcome {
    Outcome::Attached {
        key: key.into(),
        name: name.into(),
        result: Ok(AttachedFile {
            name: name.into(),
            path: path.into(),
            rel: format!("attachments/{name}"),
            size: 3,
            mime: "image/png".into(),
        }),
    }
}

#[test]
fn attachments_pick_upload_and_send() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::ATTACHMENTS]));
    open(&mut app, C1);
    app.ui.wait_for("id:attach-button").unwrap();
    app.ui.on_pick(|_| {
        vec![PickedFile::new(
            "shot.png",
            "image/png",
            nsh_core::ImageData::new(b"\x89PNG".to_vec()),
        )]
    });
    app.sent();
    press(&mut app, "id:attach-button");
    app.ui.wait_for("id:attach:shot.png").unwrap();
    let sent = app.sent();
    let key = sent
        .iter()
        .find_map(|a| match a {
            Action::Attach {
                key,
                card,
                project,
                name,
                data,
            } => {
                assert_eq!(card.as_deref(), Some(C1));
                assert_eq!(project, "p1");
                assert_eq!(name, "shot.png");
                assert_eq!(data, b"\x89PNG");
                Some(key.clone())
            }
            _ => None,
        })
        .expect("Attach");
    assert!(key.starts_with(&format!("card:{C1}#")), "{key}");
    app.ui.wait_for("text:올리는 중…").unwrap();

    // 올리는 중에는 보내지 않는다.
    app.ui.type_text("id:composer", "이 화면 봐 줘").unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    assert!(
        !app.sent()
            .iter()
            .any(|a| matches!(a, Action::SendInstance { .. }))
    );

    feed(
        &mut app,
        attached(&key, "shot.png", "/srv/work/p1/c1/attachments/ab-shot.png"),
    );
    app.ui
        .wait_for_gone("text:올리는 중…", Duration::from_secs(5))
        .unwrap();
    app.ui.submit("id:composer").unwrap();
    app.ui.settle();
    let sent = app.sent();
    let text = sent
        .iter()
        .find_map(|a| match a {
            Action::SendInstance { text, .. } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert!(text.starts_with("이 화면 봐 줘"), "{text}");
    assert!(
        text.contains("첨부:\n- /srv/work/p1/c1/attachments/ab-shot.png"),
        "{text}"
    );
    // 보내면 첨부 줄이 비워진다.
    app.ui
        .wait_for_gone("id:attach:shot.png", Duration::from_secs(5))
        .unwrap();
}

#[test]
fn attachments_drop_and_remove_on_the_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log one.txt");
    std::fs::write(&file, "boom").unwrap();
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::ATTACHMENTS]));
    press(&mut app, "label:오케스트레이터");
    app.ui.wait_for("id:attach-button").unwrap();
    app.sent();
    let uri = format!("file://{}", file.display()).replace(' ', "%20");
    app.ui.drop_files("id:composer", vec![uri]).unwrap();
    app.ui.settle();
    app.ui.wait_for("id:attach:log one.txt").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::Attach { card: None, project, name, data, .. }
                if project == "p1" && name == "log one.txt" && data == b"boom"
        )),
        "{sent:?}"
    );
    press(&mut app, "id:attach-remove:log one.txt");
    app.ui
        .wait_for_gone("id:attach:log one.txt", Duration::from_secs(5))
        .unwrap();
}

fn report() -> WorktreeReport {
    WorktreeReport {
        entries: vec![
            WorktreeEntry {
                path: "/srv/work/p1/c9/api".into(),
                rel: "work/p1/c9/api".into(),
                card: "work/p1/c9".into(),
                repo: "api".into(),
                reason: "done".into(),
                branch: "jc/c9".into(),
                bytes: 2048,
                age_ms: 3 * 86_400_000,
                dirty: false,
                source: None,
            },
            WorktreeEntry {
                path: "/srv/work/p1/c8/web".into(),
                rel: "work/p1/c8/web".into(),
                card: "work/p1/c8".into(),
                repo: "web".into(),
                reason: "missing".into(),
                branch: "jc/c8".into(),
                bytes: 1024,
                age_ms: 86_400_000,
                dirty: true,
                source: None,
            },
        ],
        total_bytes: 3072,
        auto_days: None,
    }
}

#[test]
fn worktree_cleanup_lists_picks_and_cleans() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::WORKTREE_CLEANUP]));
    app.sent();
    settings(&mut app, "general");
    app.ui.wait_for("id:worktrees-block").unwrap();
    assert!(!shows_id(&app, "editor-block"));
    assert!(new_kinds(&app.sent()).contains(&"LoadWorktrees".to_string()));
    feed(
        &mut app,
        Outcome::Worktrees {
            report: report(),
            note: None,
        },
    );
    app.ui.wait_for("id:worktree:work/p1/c9/api").unwrap();
    app.ui.wait_for("text:2개 · 3 KB").unwrap();
    assert!(!shows_id(&app, "worktrees-clean"));
    press(&mut app, "id:worktree:work/p1/c9/api");
    press(&mut app, "id:worktree:work/p1/c8/web");
    press(&mut app, "id:worktrees-force");
    // 한 번 더 눌러야 지운다.
    press(&mut app, "id:worktrees-clean");
    assert!(new_kinds(&app.sent()).is_empty());
    press(&mut app, "id:worktrees-clean");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::CleanWorktrees { paths, force: true }
                if paths == &vec!["work/p1/c8/web".to_string(), "work/p1/c9/api".to_string()]
        )),
        "{sent:?}"
    );
    // 지운 뒤 목록이 비면 고른 것과 지우기 단추도 사라진다.
    feed(
        &mut app,
        Outcome::Worktrees {
            report: WorktreeReport::default(),
            note: Some("워크트리 2개를 지웠습니다".into()),
        },
    );
    app.ui.wait_for("text:정리할 워크트리가 없습니다").unwrap();
    assert!(!shows_id(&app, "worktrees-clean"));

    // 자동 정리(관리자).
    press(&mut app, "id:worktrees-auto:14");
    assert!(
        app.sent()
            .iter()
            .any(|a| matches!(a, Action::SetWorktreeAuto(Some(14))))
    );
}

#[test]
fn worktree_list_reloads_when_a_card_finishes() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::WORKTREE_CLEANUP]));
    settings(&mut app, "general");
    app.ui.wait_for("id:worktrees-block").unwrap();
    feed(
        &mut app,
        Outcome::Worktrees {
            report: report(),
            note: None,
        },
    );
    app.sent();
    let mut snap = fixture();
    snap.head_seq = 9;
    snap.recent.push(ev(
        9,
        "project/p1/card/c3",
        "card.status_changed",
        serde_json::json!({"from": "idle", "to": "done"}),
    ));
    app.live.replace(snap);
    std::thread::sleep(Duration::from_millis(100));
    app.ui.settle();
    let sent = new_kinds(&app.sent());
    assert_eq!(sent, vec!["LoadWorktrees".to_string()]);
}

fn memory() -> Vec<BotMemory> {
    vec![
        BotMemory {
            bot: "orchestrator".into(),
            dir: "/srv/.jadecode/bots/orchestrator/memory".into(),
            files: vec![],
        },
        BotMemory {
            bot: "worker".into(),
            dir: "/srv/.jadecode/bots/worker/memory".into(),
            files: vec![
                MemFile {
                    name: "MEMORY.md".into(),
                    size: 10,
                    mtime_ms: 0,
                },
                MemFile {
                    name: "repo-notes.md".into(),
                    size: 5,
                    mtime_ms: 0,
                },
            ],
        },
    ]
}

#[test]
fn bot_memory_view_edit_and_save() {
    let mut app = start(fixture());
    feed(&mut app, flags(&[ids::BOT_MEMORY]));
    app.sent();
    settings(&mut app, "agents");
    app.ui.wait_for("id:memory-block").unwrap();
    assert!(new_kinds(&app.sent()).contains(&"LoadMemory".to_string()));
    feed(
        &mut app,
        Outcome::Memory {
            bots: memory(),
            note: None,
        },
    );
    // 개발 봇의 MEMORY.md를 먼저 연다.
    app.ui.wait_for("id:memory:worker/MEMORY.md").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ReadMemory { bot, file } if bot == "worker" && file == "MEMORY.md"
        )),
        "{sent:?}"
    );
    feed(
        &mut app,
        Outcome::MemoryFile {
            bot: "worker".into(),
            file: "MEMORY.md".into(),
            text: "- 시험은 cargo test로 돌린다".into(),
            note: None,
        },
    );
    app.ui.wait_for("text:시험은 cargo test로 돌린다").unwrap();

    // 고치고 저장한다.
    press(&mut app, "id:memory-edit");
    app.ui.wait_for("id:memory-text").unwrap();
    app.ui
        .type_text("id:memory-text", "\n- 린트도 본다")
        .unwrap();
    press(&mut app, "id:memory-save");
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::SaveMemory { bot, file, text }
                if bot == "worker" && file == "MEMORY.md"
                    && text == "- 시험은 cargo test로 돌린다\n- 린트도 본다"
        )),
        "{sent:?}"
    );
    app.ui.wait_for("id:memory-view").unwrap();

    // 다른 파일·다른 봇.
    press(&mut app, "id:memory-file:repo-notes.md");
    app.ui.wait_for("id:memory:worker/repo-notes.md").unwrap();
    press(&mut app, "id:memory-bot:orchestrator");
    app.ui.wait_for("id:memory:orchestrator/MEMORY.md").unwrap();
    let sent = app.sent();
    assert!(
        sent.iter().any(|a| matches!(
            a,
            Action::ReadMemory { bot, file } if bot == "orchestrator" && file == "MEMORY.md"
        )),
        "{sent:?}"
    );
}

#[test]
fn every_flag_on_shows_everything() {
    let mut app = start(fixture());
    feed(&mut app, all_flags());
    open(&mut app, C1);
    for id in ["card-open-editor", "attach-button"] {
        app.ui.wait_for(&format!("id:{id}")).unwrap();
    }
    assert!(app.ui.screen().matches("label:파일").unwrap());
    settings(&mut app, "general");
    app.ui.wait_for("id:editor-block").unwrap();
    app.ui.wait_for("id:worktrees-block").unwrap();
    settings(&mut app, "agents");
    app.ui.wait_for("id:memory-block").unwrap();
}
