//! 카드 패널의 변경사항 탭: 파일 목록, 파일·hunk 접기, 구문 강조, 줄 코멘트.
//!
//! 나누기·칠하기·코멘트 글 만들기는 `crate::diff`·`crate::syntax`의 순수 함수가 한다.
//! 여기서는 그리기와 누름만 다룬다.

use super::*;
use crate::diff::{self, FileStatus, LineKind, LineRef};
use crate::syntax::{Span, Tok};
use gpui::{FontStyle, HighlightStyle, StyledText};
use parts::{btn_sm, hsla, txt, W_MEDIUM, W_SEMI};
use std::collections::HashSet;

/// 그릴 줄: (글, 강조 구간).
pub(super) type DrawLine = (SharedString, Vec<Span>);

/// 읽어 둔 변경사항. 동작 스레드에서 한 번만 나누고 칠한다(프레임마다 하지 않는다).
pub(super) struct ParsedDiff {
    pub diff: diff::Diff,
    /// 파일마다 기본으로 접는가.
    pub fold: Vec<bool>,
    /// (파일, 더한 줄, 뺀 줄)
    pub stat: (usize, usize, usize),
    pub multi_repo: bool,
    /// 파일 → hunk → 줄.
    pub lines: Vec<Vec<Vec<DrawLine>>>,
}

impl ParsedDiff {
    pub fn new(text: &str) -> Self {
        let diff = diff::parse(text);
        let fold = diff::folded_by_default(&diff.files);
        let lines = diff
            .files
            .iter()
            .map(|f| {
                let hl = diff::highlight(f);
                f.hunks
                    .iter()
                    .zip(hl)
                    .map(|(h, spans)| {
                        h.lines
                            .iter()
                            .zip(spans)
                            .map(|(l, s)| (SharedString::from(diff::display_line(&l.text)), s))
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Self {
            stat: diff.stat(),
            multi_repo: diff.multi_repo(),
            fold,
            lines,
            diff,
        }
    }
}

/// 변경사항 탭의 카드별 화면 상태.
#[derive(Default)]
pub(super) struct ReviewState {
    /// 기본 접기를 뒤집은 파일(열쇠).
    pub toggled: HashSet<String>,
    /// 접은 hunk(파일 열쇠, 번호).
    pub closed_hunks: HashSet<(String, usize)>,
    /// 보내기 전 코멘트.
    pub drafts: Vec<diff::Draft>,
    /// 코멘트를 쓰는 중인 줄.
    pub editing: Option<LineRef>,
    /// 목록에서 고른 파일.
    pub focus: Option<usize>,
}

impl ReviewState {
    fn folded(&self, p: &ParsedDiff, i: usize) -> bool {
        p.fold[i] ^ self.toggled.contains(&p.diff.files[i].key())
    }
}

/// 파일로 굴리기를 되풀이할 프레임 수.
const SCROLL_FRAMES: u8 = 6;

/// 줄 번호 칸 너비.
const GUTTER_W: f32 = 44.;
const LINE_H: f32 = 20.;

fn tok_color(t: Tok) -> u32 {
    match t {
        Tok::Keyword => SYN_KEYWORD,
        Tok::Str => SYN_STR,
        Tok::Comment => SYN_COMMENT,
        Tok::Num => SYN_NUM,
        Tok::Type => SYN_TYPE,
        Tok::Func => SYN_FUNC,
        Tok::Key => SYN_KEY,
        Tok::Punct => MUTED,
    }
}

fn status_color(f: &diff::FileDiff) -> u32 {
    if f.binary {
        return AMBER;
    }
    match f.status {
        FileStatus::Added => GREEN,
        FileStatus::Deleted => RED,
        FileStatus::Renamed | FileStatus::Copied => BLUE,
        FileStatus::Modified => AMBER,
    }
}

/// 파일 목록의 한 글자 상태 표시.
fn status_letter(f: &diff::FileDiff) -> Div {
    let c = status_color(f);
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(4.))
        .bg(rgba(alpha(c, 0.16)))
        .text_color(rgb(c))
        .text_size(px(10.))
        .font_weight(W_SEMI)
        .child(f.status.letter())
}

/// 파일 머리의 상태 알약.
fn status_pill(label: &str, c: u32) -> Div {
    div()
        .flex_none()
        .h(px(20.))
        .px(px(7.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgba(alpha(c, 0.14)))
        .text_color(rgb(c))
        .text_size(px(11.))
        .font_weight(W_MEDIUM)
        .whitespace_nowrap()
        .child(label.to_string())
}

/// `+3 −1`
fn counts(add: usize, del: usize, size: f32) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .gap(px(5.))
        .text_size(px(size))
        .font_family(MONO)
        .when(add > 0, |d| {
            d.child(div().text_color(rgb(GREEN)).child(format!("+{add}")))
        })
        .when(del > 0, |d| {
            d.child(div().text_color(rgb(RED)).child(format!("−{del}")))
        })
}

/// 흐린 폴더 + 밝은 파일 이름.
fn path_label(path: &str, name_color: u32, semi: bool) -> Div {
    let (dir, name) = diff::split_dir(path);
    div()
        .flex()
        .flex_row()
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .when(!dir.is_empty(), |d| {
            d.child(
                div()
                    .flex_shrink()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(rgb(FAINT))
                    .child(dir.to_string()),
            )
        })
        .child(
            div()
                .flex_shrink()
                .min_w(px(24.))
                .overflow_hidden()
                .text_ellipsis()
                .text_color(rgb(name_color))
                .when(semi, |d| d.font_weight(W_SEMI))
                .child(name.to_string()),
        )
}

impl Workspace {
    /// 변경사항 탭을 열 때 카드 패널 너비. 다른 탭은 기본 너비.
    pub(super) fn side_width(&self) -> f32 {
        if self.side == Side::Card && self.card_tab == CardTab::Changes {
            diff::review_panel_width(self.win_w - 232.)
        } else {
            440.
        }
    }

    fn review_mut(&mut self, card: &str) -> &mut ReviewState {
        self.review.entry(card.to_string()).or_default()
    }

    /// 줄에 코멘트를 쓰기 시작한다.
    fn start_comment(&mut self, card: &str, at: LineRef, window: &mut Window, cx: &mut App) {
        self.review_mut(card).editing = Some(at);
        self.review_input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.review_input.focus_handle(cx));
    }

    /// 쓰던 코멘트를 목록에 넣는다.
    pub(super) fn add_comment(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(card) = self.selected_card.clone() else {
            return;
        };
        let st = self.review_mut(&card);
        if let Some(at) = st.editing.take() {
            diff::add_draft(&mut st.drafts, at, &text);
        }
        self.review_input.update(cx, |i, cx| i.clear(cx));
        cx.notify();
    }

    pub(super) fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = self.selected_card.clone() {
            self.review_mut(&card).editing = None;
        }
        self.review_input.update(cx, |i, cx| i.clear(cx));
        cx.notify();
    }

    /// 모은 코멘트를 카드 봇에게 한 메시지로 보낸다(카드 대화 입력과 같은 길).
    fn send_review(&mut self, card: &str, cx: &mut Context<Self>) {
        let drafts = std::mem::take(&mut self.review_mut(card).drafts);
        if drafts.is_empty() {
            return;
        }
        let text = diff::format_review(&drafts);
        let name = vm::bot_look(&self.talk_target(card).0).name;
        self.say_to_card(card, None, text);
        self.toast(
            format!("코멘트 {}개를 {name}에게 보냈습니다", drafts.len()),
            false,
        );
        cx.notify();
    }

    /// 스크린샷 투어: 데모 카드의 `src/login.ts`로 굴리고 보내기 전 코멘트 하나를 둔다.
    pub(super) fn shot_review(&mut self, card: &str) {
        let at = |line| LineRef {
            path: "src/login.ts".into(),
            line,
            old: false,
        };
        let idx = self
            .diffs
            .get(card)
            .and_then(|p| p.diff.files.iter().position(|f| f.path() == "src/login.ts"));
        let st = self.review_mut(card);
        if st.drafts.is_empty() {
            diff::add_draft(
                &mut st.drafts,
                at(10),
                "모듈 전역 상태라 한 화면에 폼이 둘이면 두 번째 폼에서는 안 불립니다. 폼마다 WeakSet으로 기억해 주세요.",
            );
            diff::add_draft(
                &mut st.drafts,
                at(34),
                "UA 판별 대신 기능 검사로 바꿀 수 있을까요?",
            );
        }
        if let Some(i) = idx {
            st.focus = Some(i);
            self.diff_scroll_to = Some((i, SCROLL_FRAMES));
        }
    }

    /// 파일로 굴리기를 몇 프레임 되풀이한다. 처음 그린 프레임의 자리값은 낡았을 수 있다.
    pub(super) fn apply_diff_scroll(&mut self, window: &mut Window) {
        let Some((i, n)) = self.diff_scroll_to else {
            return;
        };
        self.diff_scroll.scroll_to_top_of_item(i);
        self.diff_scroll_to = n.checked_sub(1).map(|n| (i, n));
        window.request_animation_frame();
    }

    /// 스크린샷 투어: 맨 위로 굴리고 README 줄에 코멘트를 쓰는 중인 모습.
    pub(super) fn shot_compose(&mut self, card: &str, window: &mut Window, cx: &mut App) {
        let at = LineRef {
            path: "README.md".into(),
            line: 7,
            old: false,
        };
        self.review_mut(card).focus = Some(0);
        self.diff_scroll_to = Some((0, SCROLL_FRAMES));
        self.start_comment(card, at, window, cx);
        self.review_input.update(cx, |i, cx| {
            i.set_text("15에서 폴리필 없이 되는지도 확인해 주세요", cx)
        });
    }

    pub(super) fn diff_body(&self, card: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(parsed) = self.diffs.get(card).cloned() else {
            return parts::empty("변경사항을 읽는 중입니다", "").into_any_element();
        };
        let empty = ReviewState::default();
        let st = self.review.get(card).unwrap_or(&empty);
        let (files, add, del) = parsed.stat;
        let c = card.to_string();
        let c2 = card.to_string();
        let c3 = card.to_string();
        let any_open = (0..files).any(|i| !st.folded(&parsed, i));
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .px(px(20.))
            .py(px(8.))
            .border_b_1()
            .border_color(rgb(LINE))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(format!("파일 {files}개"))
            .child(counts(add, del, 12.))
            .when(!st.drafts.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(rgb(ACCENT_SOFT))
                        .child(format!("· 코멘트 {}개", st.drafts.len())),
                )
            })
            .child(div().flex_1())
            .when(files > 0, |d| {
                d.child(
                    btn_sm(
                        "diff-fold-all",
                        if any_open {
                            "모두 접기"
                        } else {
                            "모두 펼치기"
                        },
                        Btn::Ghost,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _w, cx| {
                            let Some(p) = this.diffs.get(&c3).cloned() else {
                                return;
                            };
                            let st = this.review_mut(&c3);
                            st.toggled.clear();
                            st.closed_hunks.clear();
                            for (i, f) in p.diff.files.iter().enumerate() {
                                // 모두 접기: 기본으로 펼친 파일을 뒤집는다. 모두 펼치기: 기본으로 접은 파일을 뒤집는다.
                                if p.fold[i] != any_open {
                                    st.toggled.insert(f.key());
                                }
                            }
                            cx.notify();
                        },
                    )),
                )
            })
            .child(
                btn_sm("diff-term", "터미널", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, _cx| {
                        this.send(Action::OpenFolder {
                            card: Some(c2.clone()),
                            terminal: true,
                        })
                    },
                )),
            )
            .child(
                btn_sm("diff-refresh", "새로고침", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, _cx| this.send(Action::LoadDiff(c.clone())),
                )),
            );
        if parsed.diff.is_empty() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .child(parts::empty(
                    "바뀐 것이 없습니다",
                    "카드 작업 공간(git 워크트리)에서 바뀐 파일이 여기에 보입니다.",
                ))
                .into_any_element();
        }

        let beside = self.side_width() >= diff::FILE_LIST_BESIDE_MIN;
        let list = self.diff_file_list(card, &parsed, st, beside, cx);

        let mut scroll = div()
            .id("diff")
            .track_scroll(&self.diff_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .gap(px(12.))
            .px(px(14.))
            .py(px(12.))
            .overflow_y_scroll();
        let mut list_beside = None;
        if beside {
            list_beside = Some(list);
        } else {
            scroll = scroll.child(list);
        }
        let mut line_seq = 0usize;
        for i in 0..parsed.diff.files.len() {
            scroll = scroll.child(self.diff_file(card, &parsed, st, i, &mut line_seq, cx));
        }
        if let Some(n) = &parsed.diff.note {
            scroll = scroll.child(txt(12., FAINT).px(px(4.)).child(format!("… {n}")));
        }
        let main = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.))
            .children(list_beside)
            .child(scroll);

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(main)
            .children(self.review_tray(card, st, cx))
            .into_any_element()
    }

    /// 바뀐 파일 목록. 누르면 그 파일로 굴린다.
    fn diff_file_list(
        &self,
        card: &str,
        parsed: &Rc<ParsedDiff>,
        st: &ReviewState,
        beside: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut col = div()
            .id("diff-files")
            .flex()
            .flex_col()
            .gap(px(1.))
            .py(px(8.))
            .px(px(6.))
            .text_size(px(12.5));
        // 목록이 위에 쌓이면 파일 상자의 순번이 하나 밀린다.
        let base = usize::from(!beside);
        let mut repo: Option<&str> = None;
        for (i, f) in parsed.diff.files.iter().enumerate() {
            if parsed.multi_repo && repo != Some(f.repo.as_str()) {
                repo = Some(f.repo.as_str());
                col = col.child(
                    txt(11., FAINT)
                        .px(px(8.))
                        .pt(px(if i == 0 { 2. } else { 10. }))
                        .pb(px(4.))
                        .font_weight(W_SEMI)
                        .child(f.repo.clone()),
                );
            }
            let on = st.focus == Some(i);
            let card = card.to_string();
            let key = f.key();
            let folded_default = parsed.fold[i];
            col = col.child(
                div()
                    .id(("diff-file", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgb(SELECTED)))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(status_letter(f))
                    .child(div().flex_1().min_w(px(0.)).child(path_label(
                        f.path(),
                        if f.status == FileStatus::Deleted {
                            MUTED
                        } else {
                            TEXT
                        },
                        false,
                    )))
                    // 바이너리는 글자 대신 작은 표로 알린다.
                    .when(f.binary, |d| {
                        d.child(txt(10., AMBER).flex_none().child("바이너리"))
                    })
                    .child(counts(f.adds, f.dels, 11.))
                    .tooltip({
                        let tip = match (f.status.label(), f.binary) {
                            (l, true) => format!("{l} · 바이너리 파일"),
                            (l, false) => l.to_string(),
                        };
                        move |_w, cx| cx.new(|_| Tip(tip.clone())).into()
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        let st = this.review_mut(&card);
                        st.focus = Some(i);
                        // 접혀 있으면 펼친다.
                        if folded_default ^ st.toggled.contains(&key) {
                            if folded_default {
                                st.toggled.insert(key.clone());
                            } else {
                                st.toggled.remove(&key);
                            }
                        }
                        this.diff_scroll_to = Some((base + i, SCROLL_FRAMES));
                        cx.notify();
                    })),
            );
        }
        if beside {
            div()
                .flex_none()
                .w(px(236.))
                .h_full()
                .border_r_1()
                .border_color(rgb(LINE))
                .child(col.size_full().overflow_y_scroll())
        } else {
            div()
                .flex_none()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(LINE))
                .bg(rgb(SURF))
                .child(col)
        }
    }

    /// 파일 하나: 머리(상태·경로·줄 수)와 hunk들.
    fn diff_file(
        &self,
        card: &str,
        parsed: &Rc<ParsedDiff>,
        st: &ReviewState,
        i: usize,
        line_seq: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let f = &parsed.diff.files[i];
        let folded = st.folded(parsed, i);
        let key = f.key();
        let card_s = card.to_string();
        let k2 = key.clone();
        let mut head = div()
            .id(("diff-head", i))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .min_h(px(40.))
            .px(px(12.))
            .bg(rgb(RAISED))
            .when(!folded, |d| d.border_b_1().border_color(rgb(LINE)))
            .cursor_pointer()
            .text_size(px(12.5))
            .font_family(MONO)
            .child(
                div()
                    .flex_none()
                    .w(px(10.))
                    .text_color(rgb(FAINT))
                    .child(if folded { "▸" } else { "▾" }),
            );
        if let (FileStatus::Renamed | FileStatus::Copied, Some(old)) =
            (f.status, f.old_path.as_deref())
        {
            head = head
                .child(path_label(old, MUTED, false))
                .child(div().flex_none().text_color(rgb(FAINT)).child("→"));
        }
        head = head
            .child(div().flex_shrink().min_w(px(0.)).child(path_label(
                f.path(),
                if f.status == FileStatus::Deleted {
                    MUTED
                } else {
                    TEXT
                },
                true,
            )))
            .child(div().flex_1());
        let pill_color = status_color(f);
        if f.status != FileStatus::Modified {
            let label = match (f.status, f.similarity) {
                (FileStatus::Renamed, Some(s)) if s < 100 => format!("이름 바꿈 {s}%"),
                (s, _) => s.label().to_string(),
            };
            head = head.child(status_pill(&label, pill_color));
        }
        if f.binary {
            head = head.child(status_pill("바이너리", AMBER));
        }
        if let Some((a, b)) = f.mode_change() {
            head = head.child(status_pill(&format!("권한 {a} → {b}"), MUTED));
        }
        head = head
            .child(counts(f.adds, f.dels, 12.))
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                let st = this.review_mut(&card_s);
                if !st.toggled.remove(&k2) {
                    st.toggled.insert(k2.clone());
                }
                cx.notify();
            }));

        let mut boxd = div()
            .flex()
            .flex_col()
            .flex_none()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(SURF))
            .overflow_hidden()
            .child(head);
        if folded {
            if parsed.fold[i] {
                let why = if f.generated() {
                    "생성된 파일이라 접어 두었습니다".to_string()
                } else {
                    format!("{}줄 바뀐 큰 파일이라 접어 두었습니다", f.line_count())
                };
                let card_s = card.to_string();
                let k3 = key.clone();
                boxd = boxd.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .px(px(14.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .text_size(px(12.))
                        .text_color(rgb(FAINT))
                        .child(why)
                        .child(
                            btn_sm(("diff-unfold", i), "펼치기", Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.review_mut(&card_s).toggled.insert(k3.clone());
                                    cx.notify();
                                }),
                            ),
                        ),
                );
            }
            return boxd.into_any_element();
        }
        let note = |t: String| {
            div()
                .px(px(14.))
                .py(px(10.))
                .text_size(px(12.))
                .text_color(rgb(FAINT))
                .child(t)
        };
        if f.hunks.is_empty() {
            let t = if f.binary {
                "바이너리 파일이라 내용을 보이지 않습니다".to_string()
            } else if f.untracked {
                "새 파일입니다. 크거나 많아서 내용은 생략했습니다 · 터미널에서 보세요".to_string()
            } else if let Some((a, b)) = f.mode_change() {
                format!("권한만 바뀌었습니다 ({a} → {b})")
            } else if f.status == FileStatus::Renamed {
                "내용은 그대로이고 이름만 바뀌었습니다".to_string()
            } else {
                "빈 파일입니다".to_string()
            };
            return boxd.child(note(t)).into_any_element();
        }
        for (hi, h) in f.hunks.iter().enumerate() {
            let closed = st.closed_hunks.contains(&(key.clone(), hi));
            let card_s = card.to_string();
            let k4 = key.clone();
            boxd = boxd.child(
                div()
                    .id(("diff-hunk", i * 10_000 + hi))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(12.))
                    .bg(rgba(alpha(ACCENT, 0.07)))
                    .when(hi > 0, |d| d.border_t_1().border_color(rgb(LINE)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(alpha(ACCENT, 0.12))))
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(
                        div()
                            .flex_none()
                            .w(px(10.))
                            .text_color(rgb(FAINT))
                            .child(if closed { "▸" } else { "▾" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(h.header()),
                    )
                    .when(closed, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(rgb(FAINT))
                                .child(format!("{}줄 접힘", h.lines.len())),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        let st = this.review_mut(&card_s);
                        let k = (k4.clone(), hi);
                        if !st.closed_hunks.remove(&k) {
                            st.closed_hunks.insert(k);
                        }
                        cx.notify();
                    })),
            );
            if closed {
                continue;
            }
            for (li, l) in h.lines.iter().enumerate() {
                let (text, spans) = &parsed.lines[i][hi][li];
                let at = diff::line_ref(f, l, parsed.multi_repo);
                *line_seq += 1;
                boxd = boxd.child(self.diff_line(card, l, text, spans, at.clone(), *line_seq, cx));
                if let Some(at) = at {
                    for (di, d) in st.drafts.iter().enumerate() {
                        if d.at == at {
                            boxd = boxd.child(self.draft_bubble(card, di, &d.text, cx));
                        }
                    }
                    if st.editing.as_ref() == Some(&at) {
                        boxd = boxd.child(self.comment_box(&at, cx));
                    }
                }
            }
        }
        boxd.into_any_element()
    }

    /// 한 줄: 옛 번호 · 새 번호 · 기호 · 칠한 코드. 번호 칸을 누르면 코멘트를 쓴다.
    #[allow(clippy::too_many_arguments)]
    fn diff_line(
        &self,
        card: &str,
        l: &diff::DiffLine,
        text: &SharedString,
        spans: &[Span],
        at: Option<LineRef>,
        seq: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let (bg, gutter, sign, sign_color) = match l.kind {
            LineKind::Add => (Some(DIFF_ADD_BG), Some(DIFF_ADD_GUTTER), "+", GREEN),
            LineKind::Del => (Some(DIFF_DEL_BG), Some(DIFF_DEL_GUTTER), "−", RED),
            LineKind::Context => (None, None, "", FAINT),
        };
        let num = |n: Option<u32>| {
            div()
                .flex_none()
                .w(px(GUTTER_W))
                .pr(px(8.))
                .flex()
                .justify_end()
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        let mut nums = div()
            .id(("diff-line", seq))
            .relative()
            .flex_none()
            .flex()
            .flex_row()
            .text_size(px(11.5))
            .text_color(rgb(FAINT))
            .when_some(gutter, |d, g| d.bg(rgba(g)))
            .child(num(l.old_no))
            .child(num(l.new_no));
        if let Some(at) = at {
            let card = card.to_string();
            nums = nums
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(ACCENT_SOFT)))
                .child(
                    // 마우스를 올리면 보이는 코멘트 단추.
                    div()
                        .absolute()
                        .right(px(-9.))
                        .top(px(2.))
                        .size(px(16.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(ACCENT))
                        .text_color(rgb(ON_ACCENT))
                        .text_size(px(12.))
                        .font_weight(W_SEMI)
                        .invisible()
                        .group_hover("diff-line", |s| s.visible())
                        .child("+"),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.start_comment(&card, at.clone(), window, cx);
                    cx.notify();
                }));
        }
        let highlights = spans.iter().map(|(r, t)| {
            (
                r.clone(),
                HighlightStyle {
                    color: Some(hsla(tok_color(*t), 1.0)),
                    font_style: (*t == Tok::Comment).then_some(FontStyle::Italic),
                    ..Default::default()
                },
            )
        });
        div()
            .group("diff-line")
            .flex()
            .flex_row()
            .min_h(px(LINE_H))
            .font_family(MONO)
            .line_height(px(LINE_H))
            .when_some(bg, |d, b| d.bg(rgba(b)))
            .child(nums)
            .child(
                div()
                    .flex_none()
                    .w(px(20.))
                    .pl(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(sign_color))
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .pr(px(12.))
                    .text_size(px(12.))
                    .text_color(rgb(CODE))
                    .child(StyledText::new(text.clone()).with_highlights(highlights))
                    .when(l.no_newline, |d| {
                        d.child(
                            txt(11., FAINT)
                                .font_family(MONO)
                                .child("⏎ 파일 끝에 줄바꿈 없음"),
                        )
                    }),
            )
    }

    /// 줄 아래 붙는 보내기 전 코멘트.
    fn draft_bubble(&self, card: &str, di: usize, text: &str, cx: &mut Context<Self>) -> Div {
        let card = card.to_string();
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(10.))
            .ml(px(GUTTER_W * 2. + 20.))
            .mr(px(14.))
            .my(px(6.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(9.))
            .bg(rgb(HUMAN_BUBBLE))
            .border_1()
            .border_color(rgba(alpha(ACCENT, 0.35)))
            .child(
                div()
                    .flex_none()
                    .mt(px(1.))
                    .px(px(6.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .bg(rgba(alpha(ACCENT, 0.22)))
                    .text_color(rgb(ACCENT_SOFT))
                    .text_size(px(10.5))
                    .font_weight(W_SEMI)
                    .child("보내기 전"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(FS_SM))
                    .line_height(px(19.))
                    .text_color(rgb(BODY))
                    .child(text.to_string()),
            )
            .child(
                div()
                    .id(("draft-del", di))
                    .flex_none()
                    .px(px(4.))
                    .rounded(px(4.))
                    .text_color(rgb(FAINT))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)).bg(rgb(HOVER)))
                    .child("✕")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        let st = this.review_mut(&card);
                        if di < st.drafts.len() {
                            st.drafts.remove(di);
                        }
                        cx.notify();
                    })),
            )
    }

    /// 줄 아래에서 코멘트를 쓰는 칸.
    fn comment_box(&self, at: &LineRef, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .ml(px(GUTTER_W * 2. + 20.))
            .mr(px(14.))
            .my(px(6.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgba(alpha(ACCENT, 0.55)))
            .child(
                txt(11.5, MUTED)
                    .font_family(MONO)
                    .child(format!("{}에 코멘트", diff::ref_label(at))),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(rgb(INPUT))
                    .border_1()
                    .border_color(rgb(LINE2))
                    .text_size(px(FS_SM))
                    .child(self.review_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(txt(11.5, FAINT).child("Enter 추가 · ⇧Enter 줄바꿈 · Esc 취소"))
                    .child(div().flex_1())
                    .child(btn_sm("comment-cancel", "취소", Btn::Ghost).on_click(
                        cx.listener(|this, _: &ClickEvent, _w, cx| this.cancel_comment(cx)),
                    ))
                    .child(btn_sm("comment-add", "코멘트 추가", Btn::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _w, cx| {
                            let t = this.review_input.read(cx).text();
                            this.add_comment(t, cx);
                        }),
                    )),
            )
    }

    /// 아래에 붙는 코멘트 모음과 보내기 단추. 코멘트가 없으면 없다.
    fn review_tray(
        &self,
        card: &str,
        st: &ReviewState,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if st.drafts.is_empty() {
            return None;
        }
        let name = vm::bot_look(&self.talk_target(card).0).name;
        let mut list = div()
            .id("review-list")
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_h(px(120.))
            .overflow_y_scroll();
        let mut order: Vec<usize> = (0..st.drafts.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&st.drafts[a].at, &st.drafts[b].at);
            (x.path.as_str(), x.line).cmp(&(y.path.as_str(), y.line))
        });
        for di in order {
            let d = &st.drafts[di];
            let c = card.to_string();
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(11.5))
                            .text_color(rgb(ACCENT_SOFT))
                            .child(diff::ref_label(&d.at)),
                    )
                    .child(div().flex_none().text_color(rgb(FAINT)).child("—"))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(BODY))
                            .child(d.text.lines().next().unwrap_or("").to_string()),
                    )
                    .child(
                        div()
                            .id(("tray-del", di))
                            .flex_none()
                            .px(px(4.))
                            .rounded(px(4.))
                            .text_color(rgb(FAINT))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(TEXT)).bg(rgb(RAISED)))
                            .child("✕")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                let st = this.review_mut(&c);
                                if di < st.drafts.len() {
                                    st.drafts.remove(di);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let c1 = card.to_string();
        let c2 = card.to_string();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(14.))
                .pt(px(10.))
                .pb(px(12.))
                .border_t_1()
                .border_color(rgb(LINE))
                .bg(rgb(PANEL))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .px(px(6.))
                        .child(
                            div()
                                .text_color(rgb(TEXT))
                                .font_weight(W_SEMI)
                                .child(format!("코멘트 {}개", st.drafts.len())),
                        )
                        .child(txt(12., FAINT).child("한 메시지로 묶어 보냅니다"))
                        .child(div().flex_1())
                        .child(btn_sm("review-clear", "모두 지우기", Btn::Ghost).on_click(
                            cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                this.review_mut(&c1).drafts.clear();
                                cx.notify();
                            }),
                        ))
                        .child(
                            btn_sm("review-send", format!("{name}에게 보내기"), Btn::Primary)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send_review(&c2, cx)
                                })),
                        ),
                )
                .child(list)
                .into_any_element(),
        )
    }
}
