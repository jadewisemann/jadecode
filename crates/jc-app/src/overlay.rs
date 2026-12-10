//! 겹쳐 뜨는 것: 새 카드·새 프로젝트 대화상자, ⌘J 빠른 입력, ⌘K 명령 팔레트, 토스트.
//! GPUI `overlay.rs`.
//!
//! 모달은 `modal`·`modal_epoch`가 바뀔 때마다 새로 그린다(첫 칸이 `auto_focus`로 초점을 받는다).
//! 입력칸의 글은 `modal_host`가 한 번 만든 시그널에 두어, 닫았다 다시 열어도 남는다(GPUI와 같다).
//! 만들기·보내기에 성공하면 비운다.

use crate::parts::*;
use crate::state::{AppState, CardTab, Modal, Nav, SettingsTab, project_label, st};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_core::file_dialog::OpenDialog;
use nsh_core::prelude::*;
use std::time::Duration;

/// 대화상자 바탕색.
const DIALOG_BG: u32 = 0x17191e;
/// 모달 뒤를 덮는 막.
pub const SCRIM: u32 = 0x050608;
/// 토스트 바탕과 오류 테두리.
const TOAST_BG: u32 = 0x22252c;
const TOAST_ERR_LINE: u32 = 0x5a2a2c;
/// 입력기 조합을 끝내라고 한 뒤 확정된 글이 들어올 때까지 기다리는 시간.
const COMMIT_WAIT_MS: u64 = 150;

// ---------- 명령 팔레트 ----------

/// 명령 팔레트 한 줄.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteItem {
    pub label: String,
    /// 오른쪽 흐린 글(종류나 단축키).
    pub hint: String,
    pub run: PaletteRun,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PaletteRun {
    Go(Nav),
    Modal(Modal),
    Project(String),
    Card(String),
    Settings(SettingsTab),
    ToggleWaiting,
}

fn item(label: impl Into<String>, hint: impl Into<String>, run: PaletteRun) -> PaletteItem {
    PaletteItem {
        label: label.into(),
        hint: hint.into(),
        run,
    }
}

impl AppState {
    /// 검색어 `q`에 맞는 팔레트 항목. 스냅숏을 구독하며 읽는다.
    pub fn palette_items(&self, q: &str) -> Vec<PaletteItem> {
        let q = q.to_lowercase();
        let snap = self.snap.get();
        let mut v = vec![
            item(
                "오케스트레이터와 대화",
                "⌘1",
                PaletteRun::Go(Nav::Orchestrator),
            ),
            item("확인 요청", "⌘2", PaletteRun::Go(Nav::Inbox)),
            item("보드", "⌘3", PaletteRun::Go(Nav::Board)),
            item(
                "오케스트레이터에게 일 맡기기",
                "⌘J",
                PaletteRun::Modal(Modal::QuickAsk),
            ),
            item(
                "새 카드 직접 만들기",
                "⌘N",
                PaletteRun::Modal(Modal::NewCard),
            ),
            item("새 프로젝트", "⇧⌘N", PaletteRun::Modal(Modal::NewProject)),
            item(
                "나를 기다리는 카드만 보기",
                "⇧⌘W",
                PaletteRun::ToggleWaiting,
            ),
            item(
                "설정 · 일반",
                "⌘,",
                PaletteRun::Settings(SettingsTab::General),
            ),
            item(
                "설정 · 연결",
                "설정",
                PaletteRun::Settings(SettingsTab::Connectors),
            ),
            item(
                "설정 · 에이전트와 봇",
                "설정",
                PaletteRun::Settings(SettingsTab::Agents),
            ),
        ];
        for p in &snap.projects {
            v.push(item(
                format!("프로젝트 {}", project_label(&snap, &p.slug)),
                "프로젝트",
                PaletteRun::Project(p.slug.clone()),
            ));
        }
        for c in &snap.cards {
            v.push(item(
                c.title.clone(),
                format!("카드 · {}", format::stage_label(&c.stage)),
                PaletteRun::Card(c.path.clone()),
            ));
        }
        if q.trim().is_empty() {
            v.truncate(10 + snap.projects.len().min(4));
            return v;
        }
        let words: Vec<&str> = q.split_whitespace().collect();
        v.retain(|it| {
            let hay = format!("{} {}", it.label, it.hint).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        });
        v.truncate(12);
        v
    }

    /// 팔레트에서 고른 줄(`palette_sel`)을 실행한다.
    pub fn palette_run(&self, q: &str) {
        let items = untracked(|| self.palette_items(q));
        let Some(it) = items.get(self.palette_sel.get_untracked()).cloned() else {
            return;
        };
        self.close_modal();
        match it.run {
            PaletteRun::Go(n) => self.go(n),
            PaletteRun::Modal(m) => self.open_modal(m),
            PaletteRun::Project(p) => {
                self.set_project(Some(p));
                if self.nav.get_untracked() != Nav::Orchestrator {
                    self.go(Nav::Board);
                }
            }
            PaletteRun::Card(c) => {
                self.card_tab.set(CardTab::Thread);
                self.open_card(c);
            }
            PaletteRun::Settings(t) => {
                self.settings_tab.set(t);
                self.go(Nav::Settings);
            }
            PaletteRun::ToggleWaiting => self.toggle_waiting(),
        }
    }

    /// 팔레트 고른 줄을 `d`만큼 옮긴다(끝에서 돌아 나온다).
    pub fn palette_move(&self, q: &str, d: i64) {
        let n = untracked(|| self.palette_items(q)).len().max(1) as i64;
        let cur = self.palette_sel.get_untracked() as i64;
        self.palette_sel.set((cur + d).rem_euclid(n) as usize);
    }

    /// 지금 보거나 첫 프로젝트(구독하며 읽는다).
    fn target_project(&self) -> String {
        self.project
            .get()
            .or_else(|| {
                self.snap
                    .with(|s| s.projects.first().map(|p| p.slug.clone()))
            })
            .unwrap_or_default()
    }
}

// ---------- 입력칸 ----------

/// 모달들의 입력칸 글. `modal_host`가 한 번 만든다.
#[derive(Clone, Copy)]
struct Drafts {
    quick: Signal<String>,
    query: Signal<String>,
    name: Signal<String>,
    repo: Signal<String>,
    title: Signal<String>,
    body: Signal<String>,
}

/// 대화상자 하나의 입력기 조합 상태. 조합 중인 칸이 있으면 그 칸의 ref.
#[derive(Clone, Copy)]
struct Ime {
    composing: Signal<Option<ElementRef>>,
}

impl Ime {
    fn new() -> Self {
        Self {
            composing: signal_with(None, SignalEquals::Never),
        }
    }

    /// 단추로 보낼 때: 조합 중이면 조합을 먼저 확정하고 그 글이 들어온 뒤에 `run`한다.
    /// Linux·Windows에서는 조합 중인 글이 `on_change`에 아직 없어서, 그대로 보내면 마지막 글자가 빠진다.
    fn then(self, run: impl FnOnce() + 'static) {
        match self.composing.get_untracked() {
            Some(field) => {
                field.commit_composition();
                self.composing.set(None);
                set_timeout(Duration::from_millis(COMMIT_WAIT_MS), run);
            }
            None => run(),
        }
    }
}

/// 테두리 있는 한 줄 입력칸(GPUI `TextInput` 기본 모양).
fn field(id: &'static str, value: Signal<String>, el: ElementRef, ime: Ime) -> Input {
    nsh_base::input()
        .element_ref(&el)
        .test_id(id)
        .value(value)
        .on_change(move |t: &str| value.set(t.to_string()))
        .on_composition_change(move |c: &Composition| {
            ime.composing.set(if c.composing { Some(el) } else { None })
        })
        .min_w(px(0.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(rgb(INPUT))
        .border_1()
        .border_color(rgb(LINE2))
        .focus(|x| x.border_color(rgba_of(ACCENT, 0.6)))
        .text_size(px(FS_SM))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT))
}

// ---------- 모달 ----------

/// 열린 모달(없으면 아무것도 그리지 않는다).
pub fn modal_host() -> impl IntoElement {
    let s = st();
    let d = Drafts {
        quick: signal(String::new()),
        query: signal(String::new()),
        name: signal(String::new()),
        repo: signal(String::new()),
        title: signal(String::new()),
        body: signal(String::new()),
    };
    // 팔레트는 열 때마다 검색어를 비운다(고른 줄은 `open_modal`이 0으로 돌린다).
    effect(move || {
        s.modal_epoch.get();
        if s.modal.get_untracked() == Some(Modal::Palette) {
            d.query.set(String::new());
        }
    });
    dynamic(move || {
        let Some(m) = s.modal.get() else {
            return view().into_element();
        };
        s.modal_epoch.get();
        // 대화상자 안이 읽는 시그널이 이 자리를 다시 그리게 하지 않는다(입력 중인 칸을 지키려고).
        untracked(|| modal_view(s, d, m)).into_element()
    })
}

/// 모달 하나: 뒤를 덮는 막 + 대화상자. 막을 누르면 닫히고, 대화상자 안을 누르면 닫히지 않는다.
fn modal_view(s: AppState, d: Drafts, m: Modal) -> impl IntoElement {
    let dialog = match m {
        Modal::QuickAsk => quick_ask(s, d).into_element(),
        Modal::Palette => palette(s, d).into_element(),
        Modal::NewProject => new_project(s, d).into_element(),
        Modal::NewCard => new_card(s, d).into_element(),
    };
    let top = match m {
        Modal::QuickAsk | Modal::Palette => 110.,
        _ => 96.,
    };
    overlay()
        .absolute()
        .inset(px(0.))
        .on_cancel(move || s.close_modal())
        .child(
            view()
                .test_id("modal-backdrop")
                .flex_1()
                .flex_col()
                .items_center()
                .justify_start()
                .pt(px(top))
                .bg(rgba_of(SCRIM, 0.6))
                .on_press(move || s.close_modal())
                .child(dialog),
        )
}

/// 대화상자 틀.
fn dialog_base(w: f32) -> View {
    view()
        .test_id("dialog")
        .flex_none()
        .flex_col()
        .w(px(w))
        .max_w(relative(0.92))
        .rounded(px(18.))
        .bg(rgb(DIALOG_BG))
        .border_1()
        .border_color(rgb(LINE2))
        .shadow([
            BoxShadow {
                offset_x: px(0.),
                offset_y: px(18.),
                blur: px(48.),
                spread: px(0.),
                color: rgba_of(0x000000, 0.55).into(),
                inset: false,
            },
            BoxShadow {
                offset_x: px(0.),
                offset_y: px(2.),
                blur: px(6.),
                spread: px(0.),
                color: rgba_of(0x000000, 0.35).into(),
                inset: false,
            },
        ])
        .overflow_hidden()
        // 대화상자 안을 눌러도 막까지 가지 않게 여기서 받는다.
        .on_press(|| {})
}

/// 대화상자 아래 줄(Enter·Esc 안내와 단추).
fn footer_row() -> View {
    view().flex_row().items_center().gap(px(8.)).pt(px(6.))
}

/// ⌘J: 오케스트레이터에게 한마디.
fn quick_ask(s: AppState, d: Drafts) -> impl IntoElement {
    let input = element_ref();
    let ime = Ime::new();
    let orch_busy = move || {
        let target = s.target_project();
        s.snap.with(|x| {
            x.instances
                .iter()
                .any(|i| i.role == "orchestrator" && i.project == target && i.state == "busy")
        })
    };
    let send = move |t: String| {
        if t.trim().is_empty() {
            return;
        }
        s.send_to_orchestrator(t.trim().to_string());
        s.toast("오케스트레이터에게 맡겼습니다", false);
        d.quick.set(String::new());
        input.commit_composition();
        s.close_modal();
    };
    let head = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(16.))
        .pt(px(14.))
        .child(dynamic(move || {
            let mood = if orch_busy() {
                vm::Mood::Work
            } else {
                vm::Mood::Talk
            };
            avatar_mood(&vm::bot_look("orchestrator"), mood, 22.)
        }))
        .child(txt(FS_SM, MUTED, "오케스트레이터에게"))
        .child(dynamic(move || {
            let projects = s.snap.with(|x| {
                x.projects
                    .iter()
                    .map(|p| (p.slug.clone(), project_label(x, &p.slug)))
                    .collect::<Vec<_>>()
            });
            if projects.len() <= 1 {
                let label = s.project_label(&s.target_project());
                return txt(FS_SM, TEXT, label).font_weight(W_MEDIUM).into_element();
            }
            let mut row = seg();
            for (slug, label) in projects {
                let me = slug.clone();
                row = row.child(
                    seg_item(label, move || s.target_project() == me)
                        .test_id(&format!("qa-proj:{slug}"))
                        .on_press(move || {
                            s.set_project(Some(slug.clone()));
                            input.focus();
                        }),
                );
            }
            row.into_element()
        }))
        .child(view().flex_1())
        .child(kbd("Esc"));
    let body = view()
        .px(px(18.))
        .pt(px(14.))
        .pb(px(16.))
        .min_h(px(88.))
        .child(
            nsh_base::input()
                .element_ref(&input)
                .test_id("qa-input")
                .multiline(true)
                .submit_behavior(SubmitBehavior::Submit)
                .return_key_type(ReturnKeyType::Send)
                .auto_focus(true)
                .placeholder("무엇을 맡길까요? 예: 결제 쿠폰 중복 버그, 카드 만들고 워커 붙여줘")
                .value(d.quick)
                .on_change(move |t: &str| d.quick.set(t.to_string()))
                .on_composition_change(move |c: &Composition| {
                    ime.composing
                        .set(if c.composing { Some(input) } else { None })
                })
                .on_submit(move |t: &str| send(t.to_string()))
                .on_key_press(move |k: &str| {
                    if k == "Escape" {
                        s.close_modal();
                    }
                })
                .min_w(px(0.))
                .max_h(px(6. * 27.))
                .text_size(px(17.))
                .line_height(px(27.))
                .text_color(rgb(TEXT))
                .placeholder_color(rgb(FAINT))
                .caret_color(rgb(ACCENT)),
        );
    let foot = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(16.))
        .py(px(10.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            rtxt(12., FAINT, move || {
                if orch_busy() {
                    "오케스트레이터가 일하는 중입니다 · 끝나면 이어서 처리합니다".into()
                } else {
                    "카드를 만들고 워커를 붙이는 일까지 맡길 수 있습니다".into()
                }
            })
            .flex_1()
            .min_w(px(0.))
            .truncate(),
        )
        .child(txt(12., FAINT, "Enter 보내고 닫기"))
        .child(kbd("⇧Enter 줄바꿈"));
    dialog_base(640.).child(head).child(body).child(foot)
}

/// ⌘K: 찾기와 명령.
fn palette(s: AppState, d: Drafts) -> impl IntoElement {
    let q = d.query;
    // ↑↓는 검색 칸에 초점이 있어도 줄을 옮긴다(팔레트가 떠 있는 동안만 묶인다).
    let arrows = KeyOptions {
        when: nsh_core::keymap::When::Always,
        repeat: true,
        ..KeyOptions::default()
    };
    on_key_with("up", arrows, move |_| {
        s.palette_move(&q.get_untracked(), -1)
    });
    on_key_with("down", arrows, move |_| {
        s.palette_move(&q.get_untracked(), 1)
    });
    let head = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(16.))
        .h(px(52.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(txt(15., FAINT, "⌕"))
        .child(
            nsh_base::input()
                .test_id("palette-input")
                .auto_focus(true)
                .placeholder("화면, 카드, 명령 찾기")
                .value(q)
                .on_change(move |t: &str| {
                    batch(|| {
                        q.set(t.to_string());
                        s.palette_sel.set(0);
                    })
                })
                .on_submit(move |_: &str| s.palette_run(&q.get_untracked()))
                .on_key_press(move |k: &str| {
                    if k == "Escape" {
                        s.close_modal();
                    }
                })
                .flex_1()
                .min_w(px(0.))
                .text_size(px(15.))
                .text_color(rgb(TEXT))
                .placeholder_color(rgb(FAINT))
                .caret_color(rgb(ACCENT)),
        )
        .child(kbd("Esc"));
    let list = scroll()
        .test_id("palette-list")
        .max_h(px(380.))
        .child(dynamic(move || {
            let items = s.palette_items(&q.get());
            let n = items.len();
            let mut col = view().flex_col().gap(px(2.)).p(px(6.));
            if items.is_empty() {
                col = col.child(view().px(px(12.)).py(px(14.)).child(txt(
                    FS_SM,
                    FAINT,
                    "맞는 항목이 없습니다",
                )));
            }
            for (i, it) in items.into_iter().enumerate() {
                let on = move || s.palette_sel.get().min(n.saturating_sub(1)) == i;
                col = col.child(
                    view()
                        .test_id(&format!("pal:{i}"))
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .h(px(38.))
                        .px(px(12.))
                        .rounded(px(9.))
                        .bg(move || if on() { rgb(HOVER) } else { rgb(DIALOG_BG) })
                        .role(AccessibilityRole::Button)
                        .label(it.label.clone())
                        .on_mouse_move(move |_: &MouseEvent| {
                            if s.palette_sel.get_untracked() != i {
                                s.palette_sel.set(i);
                            }
                        })
                        .on_press(move || {
                            s.palette_sel.set(i);
                            s.palette_run(&q.get_untracked());
                        })
                        .child(
                            text(it.label)
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_size(px(FS_UI))
                                .text_color(move || if on() { rgb(TEXT) } else { rgb(MUTED) }),
                        )
                        .child(txt(12., FAINT, keys(&it.hint)).flex_none()),
                );
            }
            col.into_element()
        }));
    let foot = view()
        .flex_row()
        .gap(px(14.))
        .px(px(16.))
        .py(px(8.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(txt(11.5, FAINT, "↑↓ 고르기"))
        .child(txt(11.5, FAINT, "Enter 열기"))
        .child(txt(11.5, FAINT, "Esc 닫기"));
    dialog_base(600.).child(head).child(list).child(foot)
}

/// 홈 폴더를 `~`로 줄여 보인다.
fn tilde(p: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p.to_string(),
    }
}

/// 새 프로젝트: 이름 + 레포 폴더.
fn new_project(s: AppState, d: Drafts) -> impl IntoElement {
    let name_el = element_ref();
    let repo_el = element_ref();
    let ime = Ime::new();
    let submit = move || {
        let name = d.name.get_untracked();
        if name.trim().is_empty() {
            name_el.focus();
            return;
        }
        if s.submit_project(&name, &d.repo.get_untracked()) {
            batch(|| {
                d.name.set(String::new());
                d.repo.set(String::new());
            });
        }
    };
    // 운영체제 폴더 선택 창으로 레포 폴더를 고른다. 이름 칸이 비어 있으면 폴더 이름을 넣는다.
    let pick = move || {
        spawn(async move {
            let dialog = OpenDialog::folders().button_label("이 레포 사용");
            let p = match pick_paths(dialog).await {
                Ok(Some(paths)) => match paths.into_iter().next() {
                    Some(p) => p,
                    None => return,
                },
                Ok(None) => return,
                Err(e) => {
                    s.toast(format!("폴더 선택 창을 열지 못했습니다: {e}"), true);
                    return;
                }
            };
            batch(|| {
                d.repo.set(tilde(&p.display().to_string()));
                if d.name.get_untracked().trim().is_empty() {
                    let leaf = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    d.name.set(leaf);
                }
            });
        });
    };
    let esc = move |k: &str| {
        if k == "Escape" {
            s.close_modal();
        }
    };
    let name = field("np-name", d.name, name_el, ime)
        .auto_focus(true)
        .placeholder("프로젝트 이름 (영문·숫자)")
        .on_submit(move |_: &str| repo_el.focus())
        .on_key_press(esc);
    let repo = field("np-repo", d.repo, repo_el, ime)
        .placeholder("코드 레포 폴더 · 예: ~/code/myapp")
        .on_submit(move |_: &str| submit())
        .on_key_press(esc)
        .flex_1();
    dialog_base(540.).child(
        view()
            .flex_col()
            .gap(px(12.))
            .p(px(22.))
            .child(txt(17., TEXT, "새 프로젝트").font_weight(W_SEMI))
            .child(name)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(repo)
                    .child(btn("폴더 고르기…", Btn::Secondary).on_press(pick)),
            )
            .child(
                txt(
                    FS_SUB,
                    FAINT,
                    "레포를 고르면 카드마다 그 레포의 git 워크트리(브랜치 jc/<카드>)를 열어 워커가 거기서 일합니다.",
                )
                .line_height(px(19.)),
            )
            .child(
                footer_row()
                    .child(txt(12., FAINT, "Enter 다음 칸 · Esc 닫기"))
                    .child(view().flex_1())
                    .child(btn("취소", Btn::Ghost).on_press(move || s.close_modal()))
                    .child(btn("만들기", Btn::Primary).on_press(move || ime.then(submit))),
            ),
    )
}

/// 새 카드: 제목·설명, 바로 워커 붙이기, 에이전트.
fn new_card(s: AppState, d: Drafts) -> impl IntoElement {
    let title_el = element_ref();
    let body_el = element_ref();
    let ime = Ime::new();
    let submit = move || {
        let title = d.title.get_untracked();
        if title.trim().is_empty() {
            title_el.focus();
            return;
        }
        if s.submit_card(&title, &d.body.get_untracked()) {
            batch(|| {
                d.title.set(String::new());
                d.body.set(String::new());
            });
        }
    };
    let esc = move |k: &str| {
        if k == "Escape" {
            s.close_modal();
        }
    };
    let projects = dynamic(move || {
        let projects = s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), project_label(x, &p.slug)))
                .collect::<Vec<_>>()
        });
        if projects.len() <= 1 {
            return view().into_element();
        }
        let mut row = seg();
        for (slug, label) in projects {
            let me = slug.clone();
            row = row.child(
                seg_item(label, move || s.target_project() == me)
                    .test_id(&format!("nc-proj:{slug}"))
                    .on_press(move || s.project.set(Some(slug.clone()))),
            );
        }
        row.into_element()
    });
    // 바로 워커를 붙일 때, 설치된 에이전트가 둘 이상이면 고르게 한다.
    let agents = dynamic(move || {
        if !s.new_card_start.get() {
            return view().into_element();
        }
        let installed: Vec<String> = s.agents.with(|a| {
            a.iter()
                .filter(|a| a.installed)
                .map(|a| a.name.clone())
                .collect()
        });
        if installed.len() <= 1 {
            return view().into_element();
        }
        let mut row = seg().child(
            seg_item("기본", move || s.agent_choice.get().is_none())
                .on_press(move || s.agent_choice.set(None)),
        );
        for name in installed {
            let me = name.clone();
            row = row.child(
                seg_item(format::agent_label(&name), move || {
                    s.agent_choice.get().as_deref() == Some(me.as_str())
                })
                .on_press(move || s.agent_choice.set(Some(name.clone()))),
            );
        }
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(txt(FS_SUB, FAINT, "에이전트"))
            .child(row)
            .into_element()
    });
    let title = field("nc-title", d.title, title_el, ime)
        .auto_focus(true)
        .placeholder("무엇을 할까요?")
        .on_submit(move |_: &str| body_el.focus())
        .on_key_press(esc);
    let body = field("nc-body", d.body, body_el, ime)
        .multiline(true)
        .submit_behavior(SubmitBehavior::Submit)
        .placeholder("자세한 설명 (선택) · Shift-Enter 줄바꿈")
        .on_submit(move |_: &str| submit())
        .on_key_press(esc)
        .min_h(px(64.))
        .max_h(px(6. * 20. + 16.));
    let start = view()
        .test_id("nc-start")
        .flex_row()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .role(AccessibilityRole::Switch)
        .label("바로 워커 붙이기")
        .on_press(move || s.new_card_start.update(|on| *on = !*on))
        .child(
            view()
                .flex_1()
                .flex_col()
                .child(txt(FS_UI, TEXT, "바로 워커 붙이기").font_weight(W_MEDIUM))
                .child(txt(
                    12.,
                    FAINT,
                    "카드 작업 공간을 열고 워커가 곧바로 일을 시작합니다",
                )),
        )
        .child(switch(move || s.new_card_start.get()));
    dialog_base(560.).child(
        view()
            .flex_col()
            .gap(px(12.))
            .p(px(22.))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(txt(17., TEXT, "새 카드").font_weight(W_SEMI))
                    .child(view().flex_1())
                    .child(projects),
            )
            .child(txt(
                FS_SUB,
                FAINT,
                keys("무엇을 할지 알고 있을 때 카드를 직접 만듭니다. 판단을 맡기려면 ⌘J로 오케스트레이터에게 말하세요."),
            ))
            .child(title)
            .child(body)
            .child(start)
            .child(agents)
            .child(
                footer_row()
                    .child(txt(
                        12.,
                        FAINT,
                        "Enter 다음 칸 · 마지막 칸에서 Enter로 만들기",
                    ))
                    .child(view().flex_1())
                    .child(btn("취소", Btn::Ghost).on_press(move || s.close_modal()))
                    .child(btn("만들기", Btn::Primary).on_press(move || ime.then(submit))),
            ),
    )
}

// ---------- 토스트 ----------

/// 토스트(창 위쪽 가운데). 내리는 것은 셸의 효과가 한다.
pub fn toast_host() -> impl IntoElement {
    let s = st();
    dynamic(move || match s.toast.get() {
        Some(t) => toast_view(t.text, t.error).into_element(),
        None => view().into_element(),
    })
}

fn toast_view(msg: String, err: bool) -> impl IntoElement {
    view()
        .absolute()
        .top(px(64.))
        .left(px(0.))
        .right(px(0.))
        .flex_row()
        .justify_center()
        // 줄 전체가 아래 화면의 누름을 가로채지 않게 한다.
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .test_id("toast")
                .flex_row()
                .items_center()
                .gap(px(10.))
                .max_w(px(560.))
                .px(px(16.))
                .py(px(10.))
                .rounded(px(12.))
                .bg(rgb(TOAST_BG))
                .border_1()
                .border_color(rgb(if err { TOAST_ERR_LINE } else { LINE2 }))
                .shadow([BoxShadow {
                    offset_x: px(0.),
                    offset_y: px(18.),
                    blur: px(48.),
                    spread: px(0.),
                    color: rgba_of(0x000000, 0.55).into(),
                    inset: false,
                }])
                .child(
                    view()
                        .flex_none()
                        .w(px(18.))
                        .h(px(18.))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(rgb(if err { RED } else { GREEN }))
                        .child(
                            text(if err { "!" } else { "✓" })
                                .text_size(px(11.))
                                .font_weight(W_SEMI)
                                .text_color(rgb(BG)),
                        ),
                )
                .child(txt(FS_UI, TEXT, msg).min_w(px(0.))),
        )
}
