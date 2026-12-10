//! 파일을 다루는 기능 다섯의 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈
//! 자리이고 새 동작도 보내지 않는다).
//!
//! - 편집기로 열기(`open_in_editor`): 카드 머리의 "편집기" 단추와 설정 › 일반의 명령 틀
//!   (기본 `code {path}`, 이 기기의 prefs). 여는 일은 이 컴퓨터의 호스트가 한다.
//! - 워크트리 정리(`worktree_cleanup`): 설정 › 일반의 "워크트리 정리" 구역. 끝난 카드·주인 없는
//!   워크트리를 크기·나이와 함께 보이고, 골라 지우며, 자동 정리 날수를 정한다.
//! - 파일 보기(`file_browser`): 카드 패널의 "파일" 탭(워크트리형 배치는 오른쪽 칸의 "파일").
//!   왼쪽은 펼칠 때마다 읽는 나무, 오른쪽은 미리보기(마크다운 · 그림 · 고정폭 글). 휴대폰은 한 칸씩.
//! - 파일 첨부(`attachments`): 컴포저 왼쪽의 클립 단추(파일 고르기)와 끌어다 놓기(데스크톱).
//!   올린 파일은 입력 상자 위에 칩으로 보이고, 보내면 말 끝에 "첨부:" 경로로 붙는다.
//! - 봇 기억 파일(`bot_memory`): 설정 › 에이전트·봇의 "봇 기억 파일" 구역. 봇과 파일을 골라 읽고
//!   고쳐 저장한다.
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `when`·`presence`·`keyed`, 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::chat::{ComposerExtra, composer_full, composer_with, md};
use crate::overlay::{Ime, field};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab};
use jc_client_core::board::{BoardSnapshot, EventRow};
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::filetools::{
    self as ft, AttachedFile, BotMemory, FileBody, FileEntry, WorktreeEntry, WorktreeReport,
};
use jc_client_core::prefs;
use jc_proto::features::{FeatureSet, ids};
use nsh_core::picker::{FilePickRequest, PickedStatus};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked, ResizeMode};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// 미리보기 칩에 그림을 붙이는 가장 큰 크기.
const THUMB_MAX: usize = 2 * 1024 * 1024;
/// 파일 나무의 한 단 들여쓰기.
const INDENT: f32 = 14.;

/// 첨부 하나(올리는 중이거나 올린 것).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Att {
    pub id: u64,
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// 그림이면 작은 미리보기(`data:` 주소).
    pub thumb: Option<String>,
    /// 서버에 올린 것(올리는 중이면 없다).
    pub file: Option<AttachedFile>,
    pub error: Option<String>,
}

impl Att {
    fn uploading(&self) -> bool {
        self.file.is_none() && self.error.is_none()
    }
}

/// 이 기능들의 시그널 묶음(`AppState::files`).
#[derive(Clone, Copy)]
pub struct FileSignals {
    /// 읽은 폴더: `카드\n폴더` → 항목.
    pub dirs: Signal<HashMap<String, Vec<FileEntry>>>,
    /// 펼친 폴더(`카드\n폴더`).
    pub open: Signal<HashSet<String>>,
    /// 카드마다 고른 파일.
    pub sel: Signal<HashMap<String, String>>,
    /// 읽은 파일: `카드\n경로` → 내용.
    pub bodies: Signal<HashMap<String, FileBody>>,
    /// 컴포저(입력 글 보관 키)마다 붙인 파일.
    pub atts: Signal<HashMap<String, Vec<Att>>>,
    pub att_seq: Signal<u64>,
    /// 정리할 수 있는 워크트리. 읽기 전이면 `None`.
    pub worktrees: Signal<Option<WorktreeReport>>,
    /// 봇 기억 폴더들. 읽기 전이면 `None`.
    pub memory: Signal<Option<Vec<BotMemory>>>,
    /// 읽은 기억 파일: `봇/파일` → 글.
    pub memory_text: Signal<HashMap<String, String>>,
    /// 목록을 다시 읽게 한 마지막 이벤트 seq.
    seq: Signal<u64>,
}

impl FileSignals {
    pub(crate) fn new(head: u64) -> Self {
        Self {
            dirs: signal(HashMap::new()),
            open: signal(HashSet::new()),
            sel: signal(HashMap::new()),
            bodies: signal(HashMap::new()),
            atts: signal(HashMap::new()),
            att_seq: signal(0),
            worktrees: signal(None),
            memory: signal(None),
            memory_text: signal(HashMap::new()),
            seq: signal(head),
        }
    }
}

/// 카드 안의 경로 키.
fn dkey(card: &str, path: &str) -> String {
    format!("{card}\n{path}")
}

/// 좁은 화면(휴대폰)인가.
fn compact() -> bool {
    horizontal_size_class() == SizeClass::Compact
}

// =====================================================================
// 상태
// =====================================================================

impl AppState {
    /// 이 기능들의 서버 결과를 반영한다. 깃발이 꺼졌으면(늦게 온 답) 담지 않는다.
    pub(crate) fn apply_files(&self, o: Outcome) {
        let f = self.features.get_untracked();
        match o {
            Outcome::FileDir {
                card,
                dir,
                entries,
                truncated,
            } => {
                if f.on(ids::FILE_BROWSER) {
                    self.files.dirs.update(|m| {
                        m.insert(dkey(&card, &dir), entries);
                    });
                    if truncated {
                        self.toast("항목이 많아 앞 1000개만 보입니다", false);
                    }
                }
            }
            Outcome::FileBody { card, body } => {
                if f.on(ids::FILE_BROWSER) {
                    self.files.bodies.update(|m| {
                        m.insert(dkey(&card, &body.path), *body);
                    });
                }
            }
            Outcome::Attached { key, name, result } => {
                let Some((k, id)) = key.rsplit_once('#') else {
                    return;
                };
                let id: u64 = id.parse().unwrap_or(0);
                if !f.on(ids::ATTACHMENTS) {
                    return;
                }
                if let Err(e) = &result {
                    self.toast(format!("{name} 올리기 실패: {e}"), true);
                }
                self.files.atts.update(|m| {
                    if let Some(a) = m.get_mut(k).and_then(|v| v.iter_mut().find(|a| a.id == id)) {
                        match result {
                            Ok(file) => a.file = Some(file),
                            Err(e) => a.error = Some(e),
                        }
                    }
                });
            }
            Outcome::Worktrees { report, note } => {
                if f.on(ids::WORKTREE_CLEANUP) {
                    self.files.worktrees.set(Some(report));
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Memory { bots, note } => {
                if f.on(ids::BOT_MEMORY) {
                    self.files.memory.set(Some(bots));
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::MemoryFile {
                bot,
                file,
                text,
                note,
            } => {
                if f.on(ids::BOT_MEMORY) {
                    self.files.memory_text.update(|m| {
                        m.insert(format!("{bot}/{file}"), text);
                    });
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            _ => {}
        }
    }

    /// 관련 이벤트가 새로 오면 읽어 둔 목록만 다시 읽는다(깃발이 켜져 있을 때만).
    pub(crate) fn follow_files(&self, snap: &BoardSnapshot) {
        let last = self.files.seq.get_untracked();
        let fresh: Vec<&EventRow> = snap.recent.iter().filter(|e| e.seq > last).collect();
        let Some(top) = fresh.iter().map(|e| e.seq).max() else {
            return;
        };
        self.files.seq.set(top);
        let f = self.features.get_untracked();
        let (mut wt, mut mem) = (false, false);
        for e in fresh {
            match e.kind.as_str() {
                "worktrees.cleaned" => wt = true,
                "card.status_changed" if e.body["to"] == "done" => wt = true,
                "memory.saved" => mem = true,
                _ => {}
            }
        }
        if wt && f.on(ids::WORKTREE_CLEANUP) && self.files.worktrees.with_untracked(Option::is_some)
        {
            self.send(Action::LoadWorktrees);
        }
        if mem && f.on(ids::BOT_MEMORY) && self.files.memory.with_untracked(Option::is_some) {
            self.send(Action::LoadMemory);
        }
    }

    /// 깃발이 바뀌기 직전에 부른다: 꺼지는 기능의 것은 비운다.
    pub(crate) fn files_flags_changed(&self, f: &FeatureSet) {
        let before = self.features.get_untracked();
        let off = |id: &str| before.on(id) && !f.on(id);
        if off(ids::FILE_BROWSER) {
            batch(|| {
                self.files.dirs.set(HashMap::new());
                self.files.open.set(HashSet::new());
                self.files.sel.set(HashMap::new());
                self.files.bodies.set(HashMap::new());
                if self.card_tab.get_untracked() == CardTab::Files {
                    self.card_tab.set(CardTab::Thread);
                }
            });
        }
        if off(ids::ATTACHMENTS) {
            self.files.atts.set(HashMap::new());
        }
        if off(ids::WORKTREE_CLEANUP) {
            self.files.worktrees.set(None);
        }
        if off(ids::BOT_MEMORY) {
            batch(|| {
                self.files.memory.set(None);
                self.files.memory_text.set(HashMap::new());
            });
        }
    }

    /// 파일 탭을 열 때: 카드 폴더 맨 위를 아직 읽지 않았으면 읽는다.
    pub(crate) fn load_file_root(&self, card: &str) {
        if !self.features.with_untracked(|f| f.on(ids::FILE_BROWSER)) {
            return;
        }
        if !self
            .files
            .dirs
            .with_untracked(|m| m.contains_key(&dkey(card, "")))
        {
            self.send(Action::LoadDir {
                card: card.to_string(),
                dir: String::new(),
            });
        }
    }
}

// =====================================================================
// 편집기로 열기
// =====================================================================

thread_local! {
    /// 설정에서 고친 명령 틀(앱을 띄운 뒤 고쳤으면 prefs.json을 다시 읽지 않는다).
    static EDITOR_CMD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 저장한 명령 틀 그대로(빈 글이면 기본값을 쓴다).
fn editor_saved() -> String {
    EDITOR_CMD
        .with(|c| c.borrow().clone())
        .or_else(|| prefs::get_str(ft::EDITOR_PREF))
        .unwrap_or_default()
}

/// 이 기기에 저장한 편집기 명령 틀(없으면 기본값).
pub fn editor_template() -> String {
    Some(editor_saved())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| ft::DEFAULT_EDITOR.to_string())
}

/// 카드 머리의 "편집기" 단추(깃발이 켜져 있을 때 카드 패널이 붙인다).
pub fn editor_button(s: AppState, card: String) -> View {
    btn_sm("편집기", Btn::Ghost)
        .test_id("card-open-editor")
        .tooltip(tip("카드 워크트리를 편집기로 엽니다"))
        .on_press(move || {
            s.send(Action::OpenEditor {
                card: card.clone(),
                template: editor_template(),
            })
        })
}

/// 설정 › 일반의 "편집기" 구역: 명령 틀.
fn editor_block() -> View {
    let value = signal(editor_saved());
    let el = element_ref();
    let ime = Ime::new();
    block(
        "편집기",
        "카드의 \"편집기\" 단추가 이 명령으로 워크트리를 엽니다. {path}가 워크트리 경로로 바뀝니다.",
    )
    .test_id("editor-block")
    .child(
        tile()
            .flex_col()
            .items_stretch()
            .gap(sp(SP_2))
            .child(
                field("editor-cmd", value, el, ime)
                    .placeholder(ft::DEFAULT_EDITOR)
                    .font_family(MONO_FAMILY)
                    .on_change(move |t: &str| {
                        value.set(t.to_string());
                        EDITOR_CMD.with(|c| *c.borrow_mut() = Some(t.trim().to_string()));
                        prefs::set_str(ft::EDITOR_PREF, t.trim());
                    }),
            )
            .child(txt(
                FS_XS,
                FAINT,
                "예: code {path} · cursor {path} · zed {path} · idea {path}. 이 기기에만 저장합니다.",
            )),
    )
}

// =====================================================================
// 파일 보기
// =====================================================================

/// 나무 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    path: String,
    name: String,
    dir: bool,
    size: u64,
    depth: usize,
}

/// 읽은 폴더와 펼친 폴더로 보이는 줄을 만든다.
fn rows(dirs: &HashMap<String, Vec<FileEntry>>, open: &HashSet<String>, card: &str) -> Vec<Row> {
    fn walk(
        dirs: &HashMap<String, Vec<FileEntry>>,
        open: &HashSet<String>,
        card: &str,
        dir: &str,
        depth: usize,
        out: &mut Vec<Row>,
    ) {
        let Some(list) = dirs.get(&dkey(card, dir)) else {
            return;
        };
        for e in list {
            out.push(Row {
                path: e.path.clone(),
                name: e.name.clone(),
                dir: e.dir,
                size: e.size,
                depth,
            });
            if e.dir && open.contains(&dkey(card, &e.path)) {
                walk(dirs, open, card, &e.path, depth + 1, out);
            }
        }
    }
    let mut out = vec![];
    walk(dirs, open, card, "", 0, &mut out);
    out
}

/// "파일" 탭 본문. 넓으면 나무 | 미리보기, 좁으면 한 칸씩(고르면 미리보기, ‹ 로 돌아간다).
pub fn files_body(s: AppState, card: String) -> View {
    s.load_file_root(&card);
    if compact() {
        let c = card.clone();
        let picked = computed(move || s.files.sel.with(|m| m.contains_key(&c)));
        view()
            .flex_1()
            .flex_col()
            .min_h(px(0.))
            .test_id("files-tab")
            .child(keyed(
                move || picked.get(),
                move || {
                    if picked.get_untracked() {
                        let c = card.clone();
                        view()
                            .flex_1()
                            .flex_col()
                            .min_h(px(0.))
                            .child(
                                view()
                                    .flex_none()
                                    .flex_row()
                                    .items_center()
                                    .px(sp(SP_3))
                                    .pt(sp(SP_2))
                                    .child(
                                        btn_sm("‹ 파일 목록", Btn::Ghost)
                                            .test_id("files-back")
                                            .on_press(move || {
                                                s.files.sel.update(|m| {
                                                    m.remove(&c);
                                                })
                                            }),
                                    ),
                            )
                            .child(preview(s, card.clone()))
                            .into_element()
                    } else {
                        tree(s, card.clone()).into_element()
                    }
                },
            ))
    } else {
        view()
            .flex_1()
            .flex_row()
            .min_h(px(0.))
            .test_id("files-tab")
            .child(
                view()
                    .flex_none()
                    .w(px(220.))
                    .flex_col()
                    .min_h(px(0.))
                    .border_r_1()
                    .border_color(rgb(LINE))
                    .child(tree(s, card.clone())),
            )
            .child(preview(s, card))
    }
}

fn tree(s: AppState, card: String) -> AnyElement {
    let c = card.clone();
    let list = computed(move || {
        let open = s.files.open.get();
        s.files.dirs.with(|d| rows(d, &open, &c))
    });
    let c = card.clone();
    let loaded = computed(move || s.files.dirs.with(|m| m.contains_key(&dkey(&c, ""))));
    // 처음 그린 줄은 그대로 두고, 펼쳐서 새로 생긴 줄만 떠오른다.
    let live = Rc::new(Cell::new(false));
    let after = live.clone();
    nsh_core::element::after_render(move || after.set(true));
    scroll()
        .test_id("files-tree")
        .flex_1()
        .min_h(px(0.))
        .child(
            view()
                .flex_col()
                .py(sp(SP_2))
                .child(when(move || !loaded.get(), || loading("파일을 읽는 중…")))
                .child(when(
                    move || loaded.get() && list.with(Vec::is_empty),
                    || {
                        view()
                            .p(sp(SP_4))
                            .child(txt(FS_SM, FAINT, "아직 파일이 없습니다."))
                    },
                ))
                .child(each(
                    move || list.get(),
                    |r: &Row| r.path.clone(),
                    move |r, _| tree_row(s, card.clone(), r.get_untracked(), live.get()),
                )),
        )
        .into_element()
}

fn tree_row(s: AppState, card: String, r: Row, animate: bool) -> View {
    let open_key = dkey(&card, &r.path);
    let ok = open_key.clone();
    let is_open = move || s.files.open.with(|o| o.contains(&ok));
    let (c, p) = (card.clone(), r.path.clone());
    let selected = move || s.files.sel.with(|m| m.get(&c) == Some(&p));
    let lead = if r.dir {
        chevron(is_open.clone())
    } else {
        icon(Icon::File, 14., FAINT)
    };
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .mx(sp(SP_2))
        .pl(px(6. + r.depth as f32 * INDENT))
        .pr(sp(SP_2))
        .rounded(rad(R_SM))
        .bg(selectable_bg(selected.clone(), SELECTED, rgba_of(SURF, 0.)))
        .hover(|x| x.bg(rgb(HOVER)))
        .cursor_pointer()
        .eased()
        .test_id(&format!("file:{}", r.path))
        .role(AccessibilityRole::Button)
        .label(r.name.clone())
        .accessibility_state(move || AccessibilityState {
            selected: selected(),
            ..AccessibilityState::default()
        })
        .bind_motion(&appear(animate))
        .child(lead)
        .child(
            txt(FS_SM, if r.dir { TEXT } else { BODY }, r.name.clone())
                .truncate()
                .flex_1()
                .min_w(px(0.)),
        );
    if !r.dir {
        row = row.child(txt(FS_XS, FAINT, ft::bytes_label(r.size)).flex_none());
    }
    let path = r.path.clone();
    let dir = r.dir;
    row.on_press(move || {
        if dir {
            let opening = s.files.open.with_untracked(|o| !o.contains(&open_key));
            if opening && !s.files.dirs.with_untracked(|m| m.contains_key(&open_key)) {
                s.send(Action::LoadDir {
                    card: card.clone(),
                    dir: path.clone(),
                });
            }
            animate_list_change();
            s.files.open.update(|o| {
                if !o.remove(&open_key) {
                    o.insert(open_key.clone());
                }
            });
        } else {
            s.files.sel.update(|m| {
                m.insert(card.clone(), path.clone());
            });
            if !s.files.bodies.with_untracked(|m| m.contains_key(&open_key)) {
                s.send(Action::ReadFile {
                    card: card.clone(),
                    path: path.clone(),
                });
            }
        }
    })
}

fn preview(s: AppState, card: String) -> View {
    let c = card.clone();
    let sel = computed(move || s.files.sel.with(|m| m.get(&c).cloned()));
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .test_id("file-preview")
        .child(keyed(
            move || sel.get(),
            move || match sel.get_untracked() {
                None => empty(
                    "파일을 고르세요",
                    "왼쪽 목록에서 파일을 누르면 여기에 보입니다.",
                )
                .into_element(),
                Some(p) => preview_of(s, card.clone(), p).into_element(),
            },
        ))
}

fn preview_of(s: AppState, card: String, path: String) -> View {
    let k = dkey(&card, &path);
    let body = computed(move || s.files.bodies.with(|m| m.get(&k).cloned()));
    let size = move || body.with(|b| b.as_ref().map(|b| ft::bytes_label(b.size)));
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_4))
        .h(px(36.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            txt(FS_XS, MUTED, path.clone())
                .font_family(MONO_FAMILY)
                .truncate()
                .flex_1()
                .min_w(px(0.)),
        )
        .child(rtxt(FS_XS, FAINT, move || size().unwrap_or_default()));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head)
        .child(keyed(
            move || body.with(Option::is_some),
            move || match body.get_untracked() {
                None => loading("읽는 중…").into_element(),
                Some(b) => body_view(b).into_element(),
            },
        ))
}

fn body_view(b: FileBody) -> View {
    let note = b.truncated.then(|| {
        txt(
            FS_XS,
            FAINT,
            "앞 256KB만 보입니다. 나머지는 편집기에서 여세요.",
        )
    });
    let inner = match b.kind.as_str() {
        "markdown" => view()
            .flex_col()
            .gap(sp(SP_2))
            .p(sp(SP_5))
            .test_id("file-markdown")
            .child(md(crate::pages::card::strip_front_matter(
                b.text.as_deref().unwrap_or(""),
            )
            .to_string())),
        "text" => view().p(sp(SP_4)).test_id("file-text").child(
            txt(FS_SM, BODY, b.text.clone().unwrap_or_default())
                .font_family(MONO_FAMILY)
                .line_height(px(19.))
                .selectable(true),
        ),
        "image" => match b.data_uri() {
            Some(uri) => view()
                .p(sp(SP_4))
                .items_center()
                .test_id("file-image")
                .child(
                    image(uri)
                        .max_w(px(1200.))
                        .w_full()
                        .h(px(360.))
                        .object_fit(ResizeMode::Contain)
                        .rounded(rad(R_MD)),
                ),
            None => unknown(&b),
        },
        _ => unknown(&b),
    };
    let mut inner = inner;
    if let Some(n) = note {
        inner = inner.child(view().px(sp(SP_4)).pb(sp(SP_4)).child(n));
    }
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(scroll().flex_1().min_h(px(0.)).child(inner))
}

fn unknown(b: &FileBody) -> View {
    let why = if b.kind == "too_large" {
        "그림이 너무 커서 미리 보지 않습니다."
    } else {
        "글이 아닌 파일이라 미리 볼 수 없습니다."
    };
    view().test_id("file-binary").child(empty(
        format!("{} · {}", b.mime, ft::bytes_label(b.size)),
        why,
    ))
}

/// 워크트리형 배치의 오른쪽 칸 탭에 붙는 "파일"(깃발이 켜져 있을 때만).
pub fn review_tab(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::FILE_BROWSER),
        move || {
            seg_item("파일", move || s.card_tab.get() == CardTab::Files)
                .test_id("review-files")
                .on_press(move || s.set_card_tab(CardTab::Files))
        },
    )
    .into_element()
}

// =====================================================================
// 파일 첨부
// =====================================================================

/// `file:` 주소를 경로로(퍼센트 인코딩을 푼다).
fn uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file://host/path`의 호스트는 버린다(빈 호스트가 흔하다).
    let path = match rest.find('/') {
        Some(0) => rest,
        Some(i) => &rest[i..],
        None => return None,
    };
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(std::path::PathBuf::from(
        String::from_utf8_lossy(&out).to_string(),
    ))
}

fn guess_mime(name: &str) -> String {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "md" => "text/markdown",
        "txt" | "log" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// 파일 하나를 붙이고 서버에 올린다.
fn add_file(
    s: AppState,
    key: &str,
    card: Option<String>,
    project: Option<String>,
    name: String,
    mime: String,
    data: Vec<u8>,
) {
    if data.len() > ft::ATTACH_MAX {
        s.toast(
            format!(
                "{name}: 파일이 너무 큽니다(최대 {})",
                ft::bytes_label(ft::ATTACH_MAX as u64)
            ),
            true,
        );
        return;
    }
    let Some(project) = project.or_else(|| {
        card.as_deref()
            .and_then(|c| c.split('/').nth(1))
            .map(String::from)
    }) else {
        s.toast("먼저 프로젝트를 만드세요", true);
        return;
    };
    let mime = if mime.is_empty() {
        guess_mime(&name)
    } else {
        mime
    };
    let id = s.files.att_seq.get_untracked() + 1;
    s.files.att_seq.set(id);
    let thumb = (mime.starts_with("image/") && data.len() <= THUMB_MAX)
        .then(|| format!("data:{mime};base64,{}", jc_proto::b64::encode(&data)));
    let att = Att {
        id,
        name: name.clone(),
        mime,
        size: data.len() as u64,
        thumb,
        file: None,
        error: None,
    };
    animate_list_change();
    s.files
        .atts
        .update(|m| m.entry(key.to_string()).or_default().push(att));
    s.send(Action::Attach {
        key: format!("{key}#{id}"),
        card,
        project,
        name,
        data,
    });
}

/// 보낼 때: 다 올린 첨부의 경로를 말 끝에 붙이고 이 컴포저의 첨부를 비운다.
pub fn take_attachments(s: AppState, key: &str, text: String) -> String {
    let files: Vec<AttachedFile> = s
        .files
        .atts
        .with_untracked(|m| m.get(key).cloned().unwrap_or_default())
        .into_iter()
        .filter_map(|a| a.file)
        .collect();
    s.files.atts.update(|m| {
        m.remove(key);
    });
    let text = if text.trim().is_empty() && !files.is_empty() {
        "붙인 파일을 봐 주세요.".to_string()
    } else {
        text
    };
    ft::with_attachments(&text, &files)
}

/// 컴포저에 붙일 첨부 단추·줄·끌어다 놓기.
pub fn attach_extra(
    s: AppState,
    key: String,
    card: Option<String>,
    project: Rc<dyn Fn() -> Option<String>>,
) -> ComposerExtra {
    let k = key.clone();
    let list = computed(move || {
        s.files
            .atts
            .with(|m| m.get(&k).cloned().unwrap_or_default())
    });
    let (k1, c1, p1) = (key.clone(), card.clone(), project.clone());
    let pick = move || {
        let (k, c, p) = (k1.clone(), c1.clone(), p1.clone());
        spawn(async move {
            let req = FilePickRequest::new(true, 10).max_size(ft::ATTACH_MAX as u64);
            for f in pick_files(req).await {
                if f.status == PickedStatus::TooLarge {
                    s.toast(format!("{}: 파일이 너무 큽니다", f.name), true);
                    continue;
                }
                add_file(
                    s,
                    &k,
                    c.clone(),
                    p(),
                    f.name.clone(),
                    f.mime.clone(),
                    f.data.bytes().to_vec(),
                );
            }
        });
    };
    let leading = view()
        .flex_none()
        .w(px(32.))
        .h(px(32.))
        .items_center()
        .justify_center()
        .rounded(px(9.))
        .group()
        .cursor_pointer()
        .hover(|x| x.bg(rgb(HOVER)))
        .active(|x| x.bg(rgb(RAISED)).scale(0.94))
        .eased()
        .test_id("attach-button")
        .role(AccessibilityRole::Button)
        .label("파일 첨부")
        .tooltip(tip("파일 첨부 · 끌어다 놓아도 됩니다"))
        .on_press(pick)
        .child(
            icon(Icon::Clip, 17., MUTED)
                .opacity(0.75)
                .group_hover(|x| x.opacity(1.))
                .eased(),
        )
        .into_element();
    let k2 = key.clone();
    let top = when(
        move || list.with(|l| !l.is_empty()),
        move || {
            let k = k2.clone();
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.))
                .test_id("attach-tray")
                .bind_motion(&motion().entering(rise_in()))
                .child(each(
                    move || list.get(),
                    |a: &Att| a.id,
                    move |a, _| att_chip(s, k.clone(), a),
                ))
        },
    )
    .into_element();
    let k3 = key.clone();
    let ready = Rc::new(move || {
        s.files.atts.with(|m| {
            m.get(&k3)
                .is_some_and(|v| v.iter().any(|a| a.file.is_some()))
        })
    });
    let k4 = key.clone();
    let hold = Rc::new(move || {
        let up = s
            .files
            .atts
            .with_untracked(|m| m.get(&k4).is_some_and(|v| v.iter().any(Att::uploading)));
        if up {
            s.toast("파일을 올리는 중입니다. 끝나면 보내세요", false);
        }
        up
    });
    let on_drop = Rc::new(move |e: &FileDropEvent| {
        if !s.features.with_untracked(|f| f.on(ids::ATTACHMENTS)) {
            return;
        }
        for uri in &e.uris {
            let Some(p) = uri_path(uri) else { continue };
            if !p.is_file() {
                continue;
            }
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            match std::fs::read(&p) {
                Ok(data) => add_file(
                    s,
                    &key,
                    card.clone(),
                    project(),
                    name.clone(),
                    guess_mime(&name),
                    data,
                ),
                Err(err) => s.toast(format!("{name}: 읽지 못했습니다({err})"), true),
            }
        }
        for f in &e.files {
            add_file(
                s,
                &key,
                card.clone(),
                project(),
                f.name.clone(),
                f.mime.clone(),
                f.data.bytes().to_vec(),
            );
        }
    });
    ComposerExtra {
        leading,
        top,
        ready,
        hold,
        on_drop,
    }
}

fn att_chip(s: AppState, key: String, a: ReadSignal<Att>) -> View {
    let first = a.get_untracked();
    let id = first.id;
    let lead = match &first.thumb {
        Some(uri) => image(uri.clone())
            .w(px(22.))
            .h(px(22.))
            .object_fit(ResizeMode::Cover)
            .rounded(px(5.))
            .into_element(),
        None => icon(Icon::File, 15., MUTED).into_element(),
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .pl(px(4.))
        .pr(px(2.))
        .max_w(px(260.))
        .rounded(rad(R_MD))
        .bg(rgb(SURF))
        .border_1()
        .border_color(move || {
            if a.with(|x| x.error.is_some()) {
                rgba_of(RED, 0.55)
            } else {
                rgb(LINE2)
            }
        })
        .eased_ms(MS_STATE)
        .test_id(&format!("attach:{}", first.name))
        .bind_motion(&motion().entering(pop_in()))
        .child(lead)
        .child(
            txt(FS_SUB, TEXT, first.name.clone())
                .truncate()
                .min_w(px(0.))
                .flex_1(),
        )
        .child(rtxt(FS_XS, FAINT, move || {
            a.with(|x| {
                if x.error.is_some() {
                    "실패".to_string()
                } else if x.uploading() {
                    "올리는 중…".to_string()
                } else {
                    ft::bytes_label(x.size)
                }
            })
        }))
        .child(
            icon_btn(Icon::Close, "첨부 빼기")
                .w(px(24.))
                .h(px(24.))
                .test_id(&format!("attach-remove:{}", first.name))
                .on_press(move || {
                    animate_list_change();
                    s.files.atts.update(|m| {
                        if let Some(v) = m.get_mut(&key) {
                            v.retain(|x| x.id != id);
                        }
                    });
                }),
        )
}

/// 컴포저 자리: 첨부 깃발이 켜져 있으면 첨부를 단 컴포저, 아니면 예전 컴포저 그대로.
/// 깃발이 바뀔 때만 다시 만든다(입력 글은 `draft`에 남는다).
#[allow(clippy::too_many_arguments)]
pub fn composer_slot(
    s: AppState,
    key: String,
    card: Option<String>,
    project: Rc<dyn Fn() -> Option<String>>,
    draft: Signal<String>,
    placeholder: Rc<dyn Fn() -> String>,
    compact: bool,
    on_send: Rc<dyn Fn(String)>,
) -> AnyElement {
    composer_slot_focus(
        s,
        key,
        card,
        project,
        draft,
        placeholder,
        compact,
        on_send,
        s.focus_composer,
    )
}

/// [`composer_slot`]과 같되, 포커스 요청 시그널을 따로 받는다(나란히 보기의 고정 칸).
#[allow(clippy::too_many_arguments)]
pub fn composer_slot_focus(
    s: AppState,
    key: String,
    card: Option<String>,
    project: Rc<dyn Fn() -> Option<String>>,
    draft: Signal<String>,
    placeholder: Rc<dyn Fn() -> String>,
    compact: bool,
    on_send: Rc<dyn Fn(String)>,
    focus: Signal<u64>,
) -> AnyElement {
    let on = computed(move || s.feature(ids::ATTACHMENTS));
    dynamic(move || {
        let attach = on.get();
        let (ph, send) = (placeholder.clone(), on_send.clone());
        let (key, card, project) = (key.clone(), card.clone(), project.clone());
        untracked(move || {
            if attach {
                let extra = attach_extra(s, key.clone(), card, project);
                composer_full(
                    draft,
                    move || ph(),
                    focus,
                    compact,
                    Some(extra),
                    move |t| send(take_attachments(s, &key, t)),
                )
                .into_element()
            } else {
                composer_with(draft, move || ph(), focus, compact, move |t| send(t)).into_element()
            }
        })
    })
    .into_element()
}

// =====================================================================
// 설정: 일반(편집기 · 워크트리 정리)
// =====================================================================

fn block(title: &'static str, note: &'static str) -> View {
    view()
        .flex_col()
        .gap(px(10.))
        .child(section_head(title, Some(note.into())))
}

/// 설정 › 일반에 붙일 구역이 있는가(구독하며 읽는다).
pub fn general_shown(s: AppState) -> bool {
    s.feature(ids::OPEN_IN_EDITOR) || s.feature(ids::WORKTREE_CLEANUP)
}

/// 설정 › 일반의 구역들(깃발이 꺼져 있으면 빈 자리).
pub fn general_blocks(s: AppState) -> View {
    view()
        .flex_col()
        .gap(px(32.))
        .child(when(move || s.feature(ids::OPEN_IN_EDITOR), editor_block))
        .child(when(
            move || s.feature(ids::WORKTREE_CLEANUP),
            move || worktree_block(s),
        ))
}

/// 고른 표시(네모 칸): 고르면 강조색으로 차고 ✓가 보인다.
fn check_box(on: impl Fn() -> bool + Clone + 'static) -> View {
    let (o1, o2, o3) = (on.clone(), on.clone(), on);
    view()
        .flex_none()
        .w(px(18.))
        .h(px(18.))
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(move || if o1() { rgb(ACCENT) } else { rgb(LINE2) })
        .bg(move || {
            if o2() {
                rgb(ACCENT)
            } else {
                rgba_of(ACCENT, 0.)
            }
        })
        .eased_ms(MS_STATE)
        .child(
            view()
                .opacity(move || if o3() { 1f32 } else { 0. })
                .eased_ms(MS_STATE)
                .child(icon(Icon::Check, 13., ON_ACCENT)),
        )
}

fn worktree_block(s: AppState) -> View {
    s.send(Action::LoadWorktrees);
    let admin = untracked(|| s.is_admin());
    let report = computed(move || s.files.worktrees.get());
    let entries = computed(move || {
        report.with(|r| r.as_ref().map(|r| r.entries.clone()).unwrap_or_default())
    });
    let picked: Signal<HashSet<String>> = signal(HashSet::new());
    let force = signal(false);
    // 목록에서 빠진 것은 고른 것에서도 뺀다.
    effect(move || {
        let now: HashSet<String> = entries.with(|v| v.iter().map(|e| e.rel.clone()).collect());
        picked.update(|p| p.retain(|r| now.contains(r)));
    });
    let summary = rtxt(FS_SUB, MUTED, move || {
        report.with(|r| match r {
            None => "찾는 중…".to_string(),
            Some(r) if r.entries.is_empty() => "정리할 워크트리가 없습니다".to_string(),
            Some(r) => format!("{}개 · {}", r.entries.len(), ft::bytes_label(r.total_bytes)),
        })
    });
    let head_row = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(summary.flex_1())
        .child(
            btn_sm("다시 찾기", Btn::Ghost)
                .test_id("worktrees-refresh")
                .on_press(move || s.send(Action::LoadWorktrees)),
        );
    let live = Rc::new(Cell::new(false));
    let after = live.clone();
    nsh_core::element::after_render(move || after.set(true));
    let list = view().flex_col().gap(px(8.)).child(each(
        move || entries.get(),
        |e: &WorktreeEntry| e.rel.clone(),
        move |e, _| worktree_row(e.get_untracked(), picked, live.get()),
    ));
    let auto = auto_row(s, admin, report);
    block(
        "워크트리 정리",
        "끝난 카드와 카드가 사라진 워크트리입니다. 지워도 브랜치는 남아서 커밋한 일은 잃지 않습니다.",
    )
    .test_id("worktrees-block")
    .child(head_row)
    .child(list)
    .child(when(
        move || entries.with(|v| !v.is_empty()),
        move || worktree_actions(s, picked, force, admin),
    ))
    .child(auto)
}

fn worktree_actions(
    s: AppState,
    picked: Signal<HashSet<String>>,
    force: Signal<bool>,
    admin: bool,
) -> View {
    let n_picked = move || picked.with(HashSet::len);
    // 커밋하지 않은 변경까지 지우기는 관리자 연결(서버 머신의 앱)만 한다.
    let force_chip = admin.then(|| {
        toggle_chip("커밋하지 않은 변경도 지우기", move || force.get(), RED)
            .test_id("worktrees-force")
            .on_press(move || force.update(|f| *f = !*f))
    });
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(sp(SP_2))
        .children(force_chip)
        .child(view().flex_1())
        .child(when(
            move || n_picked() > 0,
            move || {
                confirm_btn(
                    "고른 것 지우기",
                    "한 번 더 누르면 지웁니다",
                    move || {
                        let paths: Vec<String> = picked.with_untracked(|p| {
                            let mut v: Vec<String> = p.iter().cloned().collect();
                            v.sort();
                            v
                        });
                        s.send(Action::CleanWorktrees {
                            paths,
                            force: admin && force.get_untracked(),
                        });
                    },
                )
                .test_id("worktrees-clean")
            },
        ))
}

fn worktree_row(e: WorktreeEntry, picked: Signal<HashSet<String>>, animate: bool) -> View {
    let rel = e.rel.clone();
    let r1 = rel.clone();
    let on = move || picked.with(|p| p.contains(&r1));
    let card = e.card.rsplit('/').next().unwrap_or(&e.card).to_string();
    let mut sub = vec![e.reason_label().to_string(), ft::bytes_label(e.bytes)];
    if e.reason != "gone" {
        sub.push(ft::age_label(e.age_ms));
    }
    if !e.branch.is_empty() {
        sub.push(format!("브랜치 {}", e.branch));
    }
    let on2 = on.clone();
    let mut t = pressable(
        tile()
            .gap(sp(SP_3))
            .test_id(&format!("worktree:{rel}"))
            .role(AccessibilityRole::Checkbox)
            .label(format!("{card}/{}", e.repo))
            .accessibility_state(move || AccessibilityState {
                checked: Some(if on2() { Checked::True } else { Checked::False }),
                ..AccessibilityState::default()
            })
            .bind_motion(&appear(animate)),
        HOVER,
        RAISED,
    )
    .on_press(move || {
        picked.update(|p| {
            if !p.remove(&rel) {
                p.insert(rel.clone());
            }
        })
    })
    .child(check_box(on))
    .child(
        view()
            .flex_1()
            .flex_col()
            .min_w(px(0.))
            .gap(px(2.))
            .child(
                txt(FS_SM, TEXT, format!("{card} / {}", e.repo))
                    .font_weight(W_MEDIUM)
                    .truncate(),
            )
            .child(txt(FS_XS, FAINT, sub.join(" · ")).truncate()),
    );
    if e.dirty {
        t = t.child(pill("변경 있음", Tone::Wait));
    }
    t
}

fn auto_row(s: AppState, admin: bool, report: Memo<Option<WorktreeReport>>) -> View {
    let days = move || report.with(|r| r.as_ref().and_then(|r| r.auto_days));
    let mut sg = seg();
    for (label, d) in [
        ("끄기", None),
        ("7일", Some(7u32)),
        ("14일", Some(14)),
        ("30일", Some(30)),
    ] {
        let key = d.map(|x| x.to_string()).unwrap_or_else(|| "off".into());
        let mut item =
            seg_item(label, move || days() == d).test_id(&format!("worktrees-auto:{key}"));
        if admin {
            item = item.on_press(move || {
                if days() != d {
                    s.send(Action::SetWorktreeAuto(d));
                }
            });
        }
        sg = sg.child(item);
    }
    let mut v = view()
        .flex_col()
        .gap(px(6.))
        .child(txt(FS_XS, MUTED, "자동 정리").font_weight(W_MEDIUM))
        .child(view().flex_row().child(sg));
    v = v.child(txt(
        FS_XS,
        FAINT,
        if admin {
            "정한 날수가 지난 깨끗한 워크트리를 한 시간마다 지웁니다. 커밋하지 않은 변경이 있으면 남깁니다."
        } else {
            "자동 정리는 서버 머신의 앱에서 정합니다."
        },
    ));
    v
}

// =====================================================================
// 설정: 봇 기억 파일
// =====================================================================

/// 설정 › 에이전트·봇의 "봇 기억 파일" 구역(깃발이 켜져 있을 때 붙인다).
pub fn memory_block(s: AppState) -> View {
    s.send(Action::LoadMemory);
    let bots = computed(move || s.files.memory.get().unwrap_or_default());
    let bot: Signal<Option<String>> = signal(None);
    let file: Signal<Option<String>> = signal(None);
    // 처음 오면 개발 봇(없으면 첫 봇)을 고른다.
    effect(move || {
        let list = bots.get();
        if bot.get_untracked().is_none()
            && let Some(b) = list
                .iter()
                .find(|b| b.bot == "worker")
                .or_else(|| list.first())
        {
            bot.set(Some(b.bot.clone()));
        }
    });
    // 봇을 바꾸면 첫 파일(없으면 MEMORY.md)을 고른다.
    effect(move || {
        let b = bot.get();
        let files = untracked(|| {
            bots.with(|l| {
                l.iter()
                    .find(|x| Some(&x.bot) == b.as_ref())
                    .map(|x| x.files.clone())
            })
        });
        let pick = files
            .and_then(|f| {
                f.iter()
                    .find(|x| x.name == "MEMORY.md")
                    .or_else(|| f.first())
                    .map(|x| x.name.clone())
            })
            .unwrap_or_else(|| "MEMORY.md".to_string());
        if b.is_some() {
            file.set(Some(pick));
        }
    });
    let bot_names =
        computed(move || bots.with(|l| l.iter().map(|b| b.bot.clone()).collect::<Vec<_>>()));
    block(
        "봇 기억 파일",
        "봇마다 기억 폴더의 마크다운입니다. 봇이 일을 시작할 때 읽고, 배운 것을 MEMORY.md에 덧붙입니다.",
    )
    .test_id("memory-block")
    .child(when(
        move || s.files.memory.with(Option::is_none),
        || loading("읽는 중…"),
    ))
    .child(when(
        move || !bot_names.with(Vec::is_empty),
        move || memory_pickers(bots, bot_names, bot, file),
    ))
    .child(keyed(
        move || (bot.get(), file.get()),
        move || match (bot.get_untracked(), file.get_untracked()) {
            (Some(b), Some(f)) => memory_editor(s, b, f).into_element(),
            _ => view().into_element(),
        },
    ))
}

/// 봇 고르기 · 파일 고르기 · 폴더 경로.
fn memory_pickers(
    bots: Memo<Vec<BotMemory>>,
    bot_names: Memo<Vec<String>>,
    bot: Signal<Option<String>>,
    file: Signal<Option<String>>,
) -> View {
    let bot_row = dynamic(move || {
        let mut row = seg();
        for name in bot_names.get() {
            let look = jc_client_core::view_model::bot_look(&name);
            let (a, b) = (name.clone(), name.clone());
            row = row.child(
                seg_item(look.name, move || {
                    bot.with(|x| x.as_deref() == Some(a.as_str()))
                })
                .test_id(&format!("memory-bot:{name}"))
                .on_press(move || bot.set(Some(b.clone()))),
            );
        }
        row
    });
    let files_of = computed(move || {
        let b = bot.get();
        let mut names: Vec<String> = bots.with(|l| {
            l.iter()
                .find(|x| Some(&x.bot) == b.as_ref())
                .map(|x| x.files.iter().map(|f| f.name.clone()).collect())
                .unwrap_or_default()
        });
        if !names.iter().any(|n| n == "MEMORY.md") {
            names.insert(0, "MEMORY.md".into());
        }
        names
    });
    let file_row = view().flex_row().flex_wrap().gap(px(6.)).child(each(
        move || files_of.get(),
        |n: &String| n.clone(),
        move |n, _| {
            let name = n.get_untracked();
            let (a, b) = (name.clone(), name.clone());
            toggle_chip(
                name.clone(),
                move || file.with(|f| f.as_deref() == Some(a.as_str())),
                ACCENT,
            )
            .test_id(&format!("memory-file:{name}"))
            .on_press(move || file.set(Some(b.clone())))
        },
    ));
    let dir = computed(move || {
        let b = bot.get();
        bots.with(|l| {
            l.iter()
                .find(|x| Some(&x.bot) == b.as_ref())
                .map(|x| x.dir.clone())
                .unwrap_or_default()
        })
    });
    view()
        .flex_col()
        .gap(px(10.))
        .child(view().flex_row().flex_wrap().child(bot_row))
        .child(file_row)
        .child(
            rtxt(FS_XS, FAINT, move || dir.get())
                .font_family(MONO_FAMILY)
                .truncate(),
        )
}

fn memory_editor(s: AppState, bot: String, file: String) -> View {
    let k = format!("{bot}/{file}");
    s.send(Action::ReadMemory {
        bot: bot.clone(),
        file: file.clone(),
    });
    let k1 = k.clone();
    let text = computed(move || s.files.memory_text.with(|m| m.get(&k1).cloned()));
    let editing = signal(false);
    let draft = signal(String::new());
    let el = element_ref();
    let ime = Ime::new();
    let (b2, f2) = (bot.clone(), file.clone());
    let save = move || {
        s.send(Action::SaveMemory {
            bot: b2.clone(),
            file: f2.clone(),
            text: draft.get_untracked(),
        });
        // 바로 보이게 한다(서버 답이 오면 그 값으로 덮인다).
        let t = draft.get_untracked();
        let k = k.clone();
        s.files.memory_text.update(|m| {
            m.insert(k, t);
        });
        layout_ease(MS_STATE as f32);
        editing.set(false);
    };
    let editor = move || {
        let save = save.clone();
        view()
            .flex_col()
            .gap(sp(SP_2))
            .child(
                field("memory-text", draft, el, ime)
                    .multiline(true)
                    .min_h(px(220.))
                    .font_family(MONO_FAMILY)
                    .placeholder("- 배운 것을 한 줄씩 적습니다"),
            )
            .child(
                view()
                    .flex_row()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        btn_sm("취소", Btn::Ghost)
                            .test_id("memory-cancel")
                            .on_press(move || {
                                layout_ease(MS_STATE as f32);
                                editing.set(false);
                            }),
                    )
                    .child(
                        btn_sm("저장", Btn::Primary)
                            .test_id("memory-save")
                            .on_press(move || ime.then(save.clone())),
                    ),
            )
    };
    let viewer = move || {
        view()
            .flex_col()
            .gap(sp(SP_2))
            .test_id("memory-view")
            .child(keyed(
                move || text.with(|t| t.as_ref().map(|t| t.trim().is_empty())),
                move || match text.get_untracked() {
                    None => loading("읽는 중…").into_element(),
                    Some(t) if t.trim().is_empty() => txt(
                        FS_SM,
                        FAINT,
                        "아직 비어 있습니다. 고치기를 눌러 적거나 봇이 배운 것을 적을 때까지 기다리세요.",
                    )
                    .into_element(),
                    Some(_) => dynamic(move || md(text.get().unwrap_or_default())).into_element(),
                },
            ))
            .child(
                view().flex_row().justify_end().child(
                    btn_sm("고치기", Btn::Secondary)
                        .test_id("memory-edit")
                        .on_press(move || {
                            draft.set(text.get_untracked().unwrap_or_default());
                            layout_ease(MS_STATE as f32);
                            editing.set(true);
                        }),
                ),
            )
    };
    tile()
        .test_id(&format!("memory:{bot}/{file}"))
        .flex_col()
        .items_stretch()
        .gap(sp(SP_3))
        .child(when(move || editing.get(), editor).otherwise(viewer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_become_paths() {
        assert_eq!(
            uri_path("file:///home/a/My%20Shot.png").unwrap(),
            std::path::PathBuf::from("/home/a/My Shot.png")
        );
        assert_eq!(
            uri_path("file://localhost/tmp/x").unwrap(),
            std::path::PathBuf::from("/tmp/x")
        );
        assert!(uri_path("https://x/y").is_none());
        assert_eq!(guess_mime("a.PNG"), "image/png");
    }

    #[test]
    fn tree_rows_follow_open_dirs() {
        let e = |n: &str, p: &str, d: bool| FileEntry {
            name: n.into(),
            path: p.into(),
            dir: d,
            size: 1,
        };
        let mut dirs = HashMap::new();
        dirs.insert(
            dkey("c", ""),
            vec![e("api", "api", true), e("task.md", "task.md", false)],
        );
        dirs.insert(
            dkey("c", "api"),
            vec![e("src", "api/src", true), e("a.rs", "api/a.rs", false)],
        );
        let mut open = HashSet::new();
        let r = rows(&dirs, &open, "c");
        assert_eq!(
            r.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            ["api", "task.md"]
        );
        open.insert(dkey("c", "api"));
        open.insert(dkey("c", "api/src"));
        let r = rows(&dirs, &open, "c");
        assert_eq!(
            r.iter()
                .map(|r| (r.path.as_str(), r.depth))
                .collect::<Vec<_>>(),
            [("api", 0), ("api/src", 1), ("api/a.rs", 1), ("task.md", 0)]
        );
    }
}
