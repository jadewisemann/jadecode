//! 겹쳐 뜨는 것: 새 카드·새 프로젝트 대화상자, ⌘J 빠른 입력, ⌘K 명령 팔레트, 토스트.
//! GPUI `overlay.rs`.
//!
//! 모달은 `modal`·`modal_epoch`가 바뀔 때마다 새로 그린다(첫 칸이 `auto_focus`로 초점을 받는다).
//! 입력칸의 글은 `modal_host`가 한 번 만든 시그널에 두어, 닫았다 다시 열어도 남는다(GPUI와 같다).
//! 만들기·보내기에 성공하면 비운다.
//!
//! 움직임: 막은 모달이 하나라도 열려 있는 동안 떠 있다(모달끼리 넘어갈 때는 그대로). 대화상자는
//! 열릴 때마다 위에서 살짝 내려앉고([`pop_in`]), 닫힐 때는 막과 함께 흐려진 **뒤에** 내린다([`linger`]).

use crate::parts::reduce_motion;
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, Modal, Nav, SettingsTab, Toast, project_label, st};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_core::file_dialog::OpenDialog;
use nsh_core::prelude::*;
use nsh_core::{LayoutTransition, RevealOptions, ScrollAlignment};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// 오류 토스트의 테두리.
const TOAST_ERR_LINE: u32 = RED_LINE;
/// 입력기 조합을 끝내라고 한 뒤 확정된 글이 들어올 때까지 기다리는 시간.
const COMMIT_WAIT_MS: u64 = 150;
/// 팔레트 한 줄의 높이.
const PAL_ROW_H: f32 = 38.;

// ---------- 나타나고 사라지는 겹 ----------

/// `shown()`이 참이면 `make()`를 띄우고, 거짓이 되면 `layers`의 사라지는 움직임을 **다 돈 뒤에** 내린다.
///
/// [`presence`]와 같지만 겹마다 움직임을 따로 붙일 수 있고(막은 흐려지고 판은 밀려 나간다),
/// 뿌리가 `overlay()`여도 된다. `layers`는 (움직임, 나타남, 사라짐)이고, `make()`가 각 움직임을
/// 제 자리에 `bind_motion`한다. 사라지는 중에 다시 참이 되면 그 자리에서 다시 나타난다.
/// 움직임 줄이기에서는 `Motion::play`가 곧장 끝나므로 바로 내린다.
pub(crate) fn linger(
    shown: impl Fn() -> bool + 'static,
    layers: Vec<(Motion, MotionSpec, MotionSpec)>,
    make: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    // 값이 바뀔 때만 알린다(모달끼리 넘어갈 때 막이 다시 나타나지 않게).
    let shown = computed(shown);
    let mounted = signal(shown.get_untracked());
    let layers = Rc::new(layers);
    let epoch = Rc::new(Cell::new(0u64));
    let first = Rc::new(Cell::new(true));
    let watch = layers.clone();
    effect(move || {
        let on = shown.get();
        if first.replace(false) {
            return;
        }
        let e = epoch.get() + 1;
        epoch.set(e);
        untracked(|| {
            if on {
                if !mounted.get() {
                    mounted.set(true);
                } else {
                    // 사라지던 중이었다: 그 자리에서 다시 나타난다.
                    for (m, enter, _) in watch.iter() {
                        let _ = m.play(enter.clone());
                    }
                }
            } else if mounted.get() {
                let ends: Vec<_> = watch
                    .iter()
                    .map(|(m, _, exit)| m.play(exit.clone()))
                    .collect();
                let epoch = epoch.clone();
                spawn(async move {
                    for end in ends {
                        end.await;
                    }
                    if epoch.get() == e {
                        mounted.set(false);
                    }
                });
            }
        });
    });
    when(mounted, move || {
        for (m, enter, _) in layers.iter() {
            let _ = m.entering(enter.clone());
        }
        make()
    })
    .into_element()
}

/// 제자리(아무것도 움직이지 않는 1ms): 다른 겹이 나타나는 동안 이 겹은 그대로 둔다.
fn still() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(1.))
        .values(MotionChannel::Opacity, [1., 1.])
        .values(MotionChannel::Scale, [1., 1.])
}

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
    /// 다음 테마로(외형).
    CycleTheme,
    /// 다음 데스크톱 배치로(외형 › 레이아웃).
    CycleLayout,
}

impl PaletteRun {
    /// 검색어가 없을 때 줄을 묶는 이름.
    fn group(&self) -> &'static str {
        match self {
            PaletteRun::Go(_) => "이동",
            PaletteRun::Modal(_)
            | PaletteRun::ToggleWaiting
            | PaletteRun::CycleTheme
            | PaletteRun::CycleLayout => "명령",
            PaletteRun::Settings(_) => "설정",
            PaletteRun::Project(_) => "프로젝트",
            PaletteRun::Card(_) => "카드",
        }
    }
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
        // 외형 명령은 찾을 때만 보인다(검색어 없는 목록은 그대로 둔다).
        let now = crate::appearance::get_untracked().theme;
        v.push(item(
            "테마 바꾸기",
            format!("{} → {}", now.name(), now.next().name()),
            PaletteRun::CycleTheme,
        ));
        // 데스크톱 배치는 넓은 창에서만 바꾼다.
        if horizontal_size_class() != SizeClass::Compact {
            let now = crate::appearance::layout_untracked();
            v.push(item(
                "레이아웃 바꾸기",
                format!("{} → {}", now.name(), now.next().name()),
                PaletteRun::CycleLayout,
            ));
        }
        v.push(item(
            "설정 · 외형",
            "테마 · 글자 크기",
            PaletteRun::Settings(SettingsTab::Appearance),
        ));
        // 프로젝트 맥락 파일(깃발이 켜져 있을 때, 찾을 때만 보인다).
        if self.feature(jc_proto::features::ids::PROJECT_CONTEXT) && !snap.projects.is_empty() {
            v.push(item(
                "프로젝트 맥락 파일",
                "명세 · 조사 · 규칙",
                PaletteRun::Modal(Modal::Context),
            ));
        }
        // 자동 실행·다른 프로젝트 메시지(깃발이 켜져 있을 때, 찾을 때만 보인다).
        if self.feature(jc_proto::features::ids::AUTOMATIONS) && !snap.projects.is_empty() {
            v.push(item(
                "자동 실행",
                "일정 · 조건",
                PaletteRun::Modal(Modal::Automations),
            ));
        }
        if self.feature(jc_proto::features::ids::COORDINATOR_MAIL) && !snap.projects.is_empty() {
            v.push(item(
                "다른 프로젝트 메시지",
                "오케스트레이터끼리",
                PaletteRun::Modal(Modal::Mail),
            ));
        }
        // 이슈에서 시작·사용량(깃발이 켜져 있을 때, 찾을 때만 보인다).
        if self.feature(jc_proto::features::ids::ISSUE_IMPORT) && !snap.projects.is_empty() {
            v.push(item(
                "이슈에서 카드 만들기",
                "GitHub · Linear",
                PaletteRun::Modal(Modal::Issues),
            ));
        }
        if self.feature(jc_proto::features::ids::USAGE_METER) {
            v.push(item(
                "사용량",
                "토큰 · 비용 · 시간",
                PaletteRun::Modal(Modal::Usage),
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
        // 한 번에 바꾼다: 팔레트에서 다른 모달로 넘어갈 때 막이 닫혔다 다시 열리지 않는다.
        batch(|| {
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
                PaletteRun::CycleTheme => {
                    let t = crate::appearance::cycle_theme();
                    self.toast(format!("테마: {}", t.name()), false);
                }
                PaletteRun::CycleLayout => {
                    let l = crate::appearance::cycle_layout();
                    self.toast(format!("레이아웃: {}", l.name()), false);
                }
            }
        });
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
pub(crate) struct Ime {
    pub(crate) composing: Signal<Option<ElementRef>>,
}

impl Ime {
    pub(crate) fn new() -> Self {
        Self {
            composing: signal_with(None, SignalEquals::Never),
        }
    }

    /// 단추로 보낼 때: 조합 중이면 조합을 먼저 확정하고 그 글이 들어온 뒤에 `run`한다.
    /// Linux·Windows에서는 조합 중인 글이 `on_change`에 아직 없어서, 그대로 보내면 마지막 글자가 빠진다.
    pub(crate) fn then(self, run: impl FnOnce() + 'static) {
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

/// 테두리 있는 한 줄 입력칸(공통 모양 [`input_box`]: 잡히면 강조색 테두리와 옅은 고리).
pub(crate) fn field(id: &'static str, value: Signal<String>, el: ElementRef, ime: Ime) -> Input {
    input_box(
        nsh_base::input()
            .element_ref(&el)
            .test_id(id)
            .value(value)
            .on_change(move |t: &str| value.set(t.to_string()))
            .on_composition_change(move |c: &Composition| {
                ime.composing.set(if c.composing { Some(el) } else { None })
            }),
    )
}

/// 칸 위의 작은 이름표.
pub(crate) fn field_label(t: &'static str) -> Text {
    txt(FS_XS, MUTED, t).font_weight(W_MEDIUM)
}

/// 이름표와 칸 한 묶음(사이 6).
fn field_group(label: &'static str, field: impl IntoElement) -> View {
    view()
        .flex_col()
        .gap(px(6.))
        .child(field_label(label))
        .child(field)
}

/// 비어서 보낼 수 없을 때 칸을 흔드는 움직임(칸을 감싼 틀에 붙인다).
pub(crate) fn shake(m: Motion) {
    let _ = m.play(nudge());
}

/// 대화상자 가운데(머리와 아래 줄 사이).
pub(crate) fn dialog_body() -> View {
    view()
        .flex_col()
        .gap(sp(SP_4))
        .px(sp(SP_5))
        .pt(sp(SP_2))
        .pb(sp(SP_5))
}

// ---------- 모달 ----------

/// 열린 모달. 막은 모달이 하나라도 열려 있는 동안 떠 있고, 대화상자는 (모달, 연 번호)마다 새로 뜬다.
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
    // 마지막으로 연 모달과 그 번호. 닫히는 동안에도 남아 대화상자가 흐려지며 사라질 수 있다.
    let open = computed(move || s.modal.get().map(|m| (m, s.modal_epoch.get())));
    let shown = signal(open.get_untracked());
    effect(move || {
        if let Some(k) = open.get() {
            shown.set(Some(k));
        }
    });
    let compact = horizontal_size_class() == SizeClass::Compact;
    let top = move || match shown.get().map(|x| x.0) {
        _ if compact => safe_area().top.0 + 24.,
        Some(Modal::QuickAsk | Modal::Palette) => 110.,
        _ => 96.,
    };
    let (scrim_m, box_m) = (motion(), motion());
    linger(
        move || s.modal.get().is_some(),
        vec![
            (scrim_m, opacity_in(MS_OVERLAY), opacity_out(MS_EXIT)),
            (box_m, still(), pop_out()),
        ],
        move || {
            overlay()
                .absolute()
                .inset(px(0.))
                .on_cancel(move || s.close_modal())
                .child(
                    // 막을 누르면 닫히고, 대화상자 안을 누르면 닫히지 않는다(대화상자가 받는다).
                    view()
                        .test_id("modal-backdrop")
                        .flex_1()
                        .flex_col()
                        .items_center()
                        .justify_start()
                        .pt(move || px(top()))
                        .bg(rgba_of(SCRIM, 0.6))
                        .bind_motion(&scrim_m)
                        .on_press(move || s.close_modal())
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .items_center()
                                .bind_motion(&box_m)
                                .child(dynamic(move || {
                                    let Some((m, _)) = shown.get() else {
                                        return view().into_element();
                                    };
                                    // 대화상자 안이 읽는 시그널이 이 자리를 다시 그리게 하지 않는다(입력 중인 칸을 지키려고).
                                    untracked(|| dialog(s, d, m))
                                })),
                        ),
                )
                .into_element()
        },
    )
}

/// 모달 하나의 대화상자.
fn dialog(s: AppState, d: Drafts, m: Modal) -> AnyElement {
    match m {
        Modal::QuickAsk => quick_ask(s, d).into_element(),
        Modal::Palette => palette(s, d).into_element(),
        Modal::NewProject => new_project(s, d).into_element(),
        Modal::NewCard => new_card(s, d).into_element(),
        Modal::Context => crate::projects::context_dialog(s).into_element(),
        Modal::Automations => crate::team::automations_dialog(s).into_element(),
        Modal::Mail => crate::team::mail_dialog(s).into_element(),
        Modal::Issues => crate::insight::issues_dialog(s).into_element(),
        Modal::Usage => crate::insight::usage_dialog(s).into_element(),
    }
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
        .px(sp(SP_4))
        .pt(px(14.))
        .child(dynamic(move || {
            let mood = if orch_busy() {
                vm::Mood::Work
            } else {
                vm::Mood::Talk
            };
            avatar_mood(&vm::bot_look("orchestrator"), mood, 22.)
                .bind_motion(&motion().entering(swap_in()))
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
        .px(sp(SP_5))
        .pt(px(14.))
        .pb(sp(SP_4))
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
                .text_size(fs(17.))
                .line_height(lh(27.))
                .text_color(rgb(TEXT))
                .placeholder_color(rgb(FAINT))
                .caret_color(rgb(ACCENT)),
        );
    let foot = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(sp(SP_4))
        .py(px(10.))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            rtxt(FS_MICRO, FAINT, move || {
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
        .child(txt(FS_MICRO, FAINT, "Enter 보내고 닫기"))
        .child(kbd("⇧Enter 줄바꿈"));
    dialog_surface(640.).child(head).child(body).child(foot)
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
    // 줄마다의 ref(목록을 다시 그릴 때 바뀐다). 고른 줄이 목록 밖이면 보이게 굴린다.
    let rows: Rc<RefCell<Vec<ElementRef>>> = Rc::default();
    let reveal = rows.clone();
    effect(move || {
        let i = s.palette_sel.get();
        if let Some(r) = reveal.borrow().get(i) {
            r.reveal(
                RevealOptions::default()
                    .vertical(ScrollAlignment::Nearest)
                    .animated(!reduce_motion()),
            );
        }
    });
    let list_ref = element_ref();
    let head = view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(sp(SP_4))
        .h(px(52.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(icon(Icon::Search, 16., FAINT))
        .child(
            nsh_base::input()
                .test_id("palette-input")
                .auto_focus(true)
                .placeholder("화면, 카드, 명령 찾기")
                .value(q)
                .on_change(move |t: &str| {
                    // 결과 수가 바뀌어 대화상자 높이가 바뀌면 아래 끝이 튀지 않고 미끄러진다(줄은 그대로).
                    if !reduce_motion() {
                        list_ref.animate_layout(LayoutTransition::new(
                            layout_ease_out(),
                            MS_FAST as f32,
                        ));
                    }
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
                .text_size(fs(15.))
                .text_color(rgb(TEXT))
                .placeholder_color(rgb(FAINT))
                .caret_color(rgb(ACCENT)),
        )
        .child(kbd("Esc"));
    let list = scroll()
        .element_ref(&list_ref)
        .test_id("palette-list")
        // 줄 열 개와 묶음 머리가 반쯤 잘리지 않는 높이.
        .max_h(px(10. * PAL_ROW_H + 9. * 2. + 36.))
        .child(dynamic(move || {
            let query = q.get();
            let items = s.palette_items(&query);
            // 검색어가 없으면 종류(이동·명령·설정·프로젝트)별로 묶는다.
            let grouped = query.trim().is_empty();
            let n = items.len();
            let mut refs = Vec::with_capacity(n);
            let mut col = view().flex_col().gap(px(2.)).p(px(6.));
            if items.is_empty() {
                col = col.child(view().px(sp(SP_3)).py(px(14.)).child(txt(
                    FS_SM,
                    FAINT,
                    "맞는 항목이 없습니다",
                )));
            }
            let mut group = "";
            for (i, it) in items.into_iter().enumerate() {
                let g = it.run.group();
                if grouped && g != group {
                    group = g;
                    col = col.child(
                        view()
                            .px(sp(SP_3))
                            .pt(px(if i == 0 { 4. } else { 10. }))
                            .pb(px(4.))
                            .child(section(g)),
                    );
                }
                let r = element_ref();
                refs.push(r);
                col = col.child(palette_row(s, q, it, i, n, r));
            }
            *rows.borrow_mut() = refs;
            col.into_element()
        }));
    let mut d = dialog_surface(600.).child(head).child(list);
    if shows_shortcuts() {
        let hint = |k: &'static str, t: &'static str| {
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(kbd(k))
                .child(txt(FS_XS, FAINT, t))
        };
        d = d.child(
            view()
                .flex_row()
                .gap(sp(SP_4))
                .px(sp(SP_4))
                .py(sp(SP_2))
                .border_t_1()
                .border_color(rgb(LINE))
                .child(hint("↑↓", "고르기"))
                .child(hint("Enter", "열기"))
                .child(hint("Esc", "닫기")),
        );
    }
    d
}

/// 팔레트 한 줄: 앞 아이콘(프로젝트는 색 점), 이름, 단축키(칩) 또는 종류(흐린 글).
fn palette_row(
    s: AppState,
    q: Signal<String>,
    it: PaletteItem,
    i: usize,
    n: usize,
    r: ElementRef,
) -> View {
    let on = move || s.palette_sel.get().min(n.saturating_sub(1)) == i;
    let hint = if it.hint.contains('⌘') {
        kbd(it.hint.clone())
    } else {
        view().flex_none().child(txt(FS_XS, FAINT, keys(&it.hint)))
    };
    view()
        .element_ref(&r)
        .test_id(&format!("pal:{i}"))
        .flex_row()
        .items_center()
        .gap(px(10.))
        .h(px(PAL_ROW_H))
        .px(sp(SP_3))
        .rounded(rad(R_MD + 1.))
        .bg(move || {
            if on() {
                rgb(HOVER)
            } else {
                rgba_of(OVERLAY, 0.)
            }
        })
        .eased_colors(90)
        .cursor_pointer()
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
        .child(palette_lead(&it.run))
        .child(
            text(it.label)
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(fs(FS_UI))
                .text_color(move || if on() { rgb(TEXT) } else { rgb(MUTED) })
                .eased_colors(90),
        )
        .child(hint)
}

/// 팔레트 줄 앞의 16px 표시.
fn palette_lead(run: &PaletteRun) -> View {
    let dot = |size: f32, radius: f32, color: u32| {
        view()
            .flex_none()
            .w(px(16.))
            .h(px(16.))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(size))
                    .h(px(size))
                    .rounded(px(radius))
                    .bg(rgb(color)),
            )
    };
    let kind = match run {
        PaletteRun::Go(Nav::Orchestrator) => Icon::Chat,
        PaletteRun::Go(Nav::Inbox) => Icon::Inbox,
        PaletteRun::Go(Nav::Board) => Icon::Board,
        PaletteRun::Go(Nav::Settings) | PaletteRun::Settings(_) => Icon::Settings,
        PaletteRun::Modal(Modal::QuickAsk) => Icon::Bolt,
        PaletteRun::Modal(Modal::NewCard) => Icon::Plus,
        PaletteRun::Modal(Modal::NewProject) => Icon::Folder,
        PaletteRun::Modal(Modal::Palette) => Icon::Search,
        PaletteRun::Modal(Modal::Context) => Icon::Folder,
        PaletteRun::Modal(Modal::Automations) => Icon::Clock,
        PaletteRun::Modal(Modal::Mail) => Icon::Chat,
        PaletteRun::Modal(Modal::Issues) => Icon::Link,
        PaletteRun::Modal(Modal::Usage) => Icon::Gauge,
        PaletteRun::ToggleWaiting => Icon::Check,
        PaletteRun::Project(slug) => return dot(8., 3., project_color(slug)),
        PaletteRun::Card(_) => return dot(6., 3., FAINT),
        PaletteRun::CycleTheme => return dot(10., 5., ACCENT),
        PaletteRun::CycleLayout => Icon::Board,
    };
    icon(kind, 16., FAINT)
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
    let name_m = motion();
    let submit = move || {
        let name = d.name.get_untracked();
        if name.trim().is_empty() {
            shake(name_m);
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
        .placeholder("영문·숫자 · 예: shop")
        .on_submit(move |_: &str| repo_el.focus())
        .on_key_press(esc);
    let repo = field("np-repo", d.repo, repo_el, ime)
        .placeholder("예: ~/code/myapp")
        .on_submit(move |_: &str| submit())
        .on_key_press(esc)
        .flex_1();
    dialog_surface(540.)
        .child(dialog_head(
            "새 프로젝트",
            Some("코드 레포 하나를 묶습니다. 카드와 워커가 그 레포에서 일합니다.".into()),
        ))
        .child(
            dialog_body()
                .child(field_group(
                    "이름",
                    view().flex_col().bind_motion(&name_m).child(name),
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(6.))
                        .child(field_label("코드 레포 폴더"))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(sp(SP_2))
                                .child(repo)
                                .child(btn("폴더 고르기…", Btn::Secondary).on_press(pick)),
                        )
                        .child(
                            txt(
                                FS_XS,
                                FAINT,
                                "카드마다 이 레포의 git 워크트리(브랜치 jc/<카드>)를 열어 워커가 거기서 일합니다.",
                            )
                            .line_height(lh(17.)),
                        ),
                ),
        )
        .child(dialog_foot(
            Some(view().child(txt(FS_MICRO, FAINT, "Enter 다음 칸 · Esc 닫기"))),
            vec![
                btn("취소", Btn::Ghost).on_press(move || s.close_modal()),
                primary_when(btn("만들기", Btn::Primary), move || {
                    !d.name.get().trim().is_empty()
                })
                .on_press(move || ime.then(submit)),
            ],
        ))
}

/// 보낼 수 있을 때만 또렷한 주 단추(비었으면 흐리게; 눌러도 막지는 않고 빈 칸을 흔든다).
pub(crate) fn primary_when(b: View, ready: impl Fn() -> bool + 'static) -> View {
    b.opacity(move || if ready() { 1f32 } else { 0.5 })
}

/// 새 카드: 제목·설명, 바로 워커 붙이기, 에이전트.
fn new_card(s: AppState, d: Drafts) -> impl IntoElement {
    let title_el = element_ref();
    let body_el = element_ref();
    let dialog_el = element_ref();
    let ime = Ime::new();
    let title_m = motion();
    let submit = move || {
        let title = d.title.get_untracked();
        if title.trim().is_empty() {
            shake(title_m);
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
    // 바로 워커를 붙일 때, 설치된 에이전트가 둘 이상이면 고르게 한다. 켤 때는 스며들며 나타난다
    // (대화상자가 처음 뜰 때는 대화상자와 함께 뜨므로 따로 움직이지 않는다).
    let first = Rc::new(Cell::new(true));
    let agents = dynamic(move || {
        let animate = !first.replace(false);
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
            .gap(sp(SP_2))
            .bind_motion(&appear_with(animate, fade_in()))
            .child(field_label("에이전트"))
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
    let on = move || s.new_card_start.get();
    let start = pressable(
        view()
            .test_id("nc-start")
            .flex_row()
            .items_center()
            .gap(sp(SP_3))
            .px(px(14.))
            .py(px(10.))
            .rounded(rad(R_LG))
            .bg(rgb(SURF))
            .border_1()
            .border_color(move || {
                if on() {
                    rgba_of(ACCENT, 0.35)
                } else {
                    rgb(LINE)
                }
            })
            .role(AccessibilityRole::Switch)
            .label("바로 워커 붙이기")
            .accessibility_state(move || AccessibilityState {
                checked: Some(if on() {
                    nsh_core::Checked::True
                } else {
                    nsh_core::Checked::False
                }),
                ..AccessibilityState::default()
            }),
        RAISED,
        HOVER,
    )
    .on_press(move || {
        // 에이전트 줄이 생기거나 사라져 대화상자 높이가 바뀌면 아래 단추가 튀지 않고 미끄러진다.
        if !reduce_motion() {
            dialog_el.animate_layout(LayoutTransition::new(layout_ease_out(), MS_STATE as f32));
        }
        s.new_card_start.update(|on| *on = !*on)
    })
    .child(
        view()
            .flex_1()
            .flex_col()
            .gap(px(2.))
            .child(txt(FS_UI, TEXT, "바로 워커 붙이기").font_weight(W_MEDIUM))
            .child(txt(
                FS_MICRO,
                FAINT,
                "카드 작업 공간을 열고 워커가 곧바로 일을 시작합니다",
            )),
    )
    .child(switch(on));
    dialog_surface(560.)
        .element_ref(&dialog_el)
        .child(
            view()
                .flex_row()
                .items_start()
                .child(
                    dialog_head(
                        "새 카드",
                        Some(keys(
                            "무엇을 할지 알고 있을 때 카드를 직접 만듭니다. 판단을 맡기려면 ⌘J로 오케스트레이터에게 말하세요.",
                        )),
                    )
                    .flex_1()
                    .min_w(px(0.)),
                )
                .child(view().flex_none().pt(px(16.)).pr(sp(SP_5)).child(projects)),
        )
        .child(
            dialog_body()
                .child(
                    view()
                        .flex_col()
                        .gap(sp(SP_2))
                        .child(view().flex_col().bind_motion(&title_m).child(title))
                        .child(body),
                )
                .child(start)
                .child(agents)
                .child(crate::insight::new_card_link(s)),
        )
        .child(dialog_foot(
            Some(view().child(txt(
                FS_MICRO,
                FAINT,
                "Enter 다음 칸 · 마지막 칸에서 Enter로 만들기",
            ))),
            vec![
                btn("취소", Btn::Ghost).on_press(move || s.close_modal()),
                primary_when(btn("만들기", Btn::Primary), move || {
                    !d.title.get().trim().is_empty()
                })
                .on_press(move || ime.then(submit)),
            ],
        ))
}

/// `animate`일 때만 `spec`으로 나타나는 움직임.
fn appear_with(animate: bool, spec: MotionSpec) -> Motion {
    if animate {
        motion().entering(spec)
    } else {
        motion()
    }
}

// ---------- 토스트 ----------

/// 토스트. 새 토스트는 위에서 살짝 내려오고, 내릴 때(셸의 효과가 `toast`를 비운다)는 흐려지며
/// 올라간 **뒤에** 사라진다. 떠 있는 동안 새 토스트가 오면 새 것만 들어온다.
pub fn toast_host() -> impl IntoElement {
    let s = st();
    // 사라지는 동안 보일 마지막 토스트.
    let last = signal(s.toast.get_untracked());
    effect(move || {
        if let Some(t) = s.toast.get() {
            last.set(Some(t));
        }
    });
    let compact = horizontal_size_class() == SizeClass::Compact;
    let m = motion();
    linger(
        move || s.toast.with(|t| t.is_some()),
        vec![(m, toast_in(), toast_out())],
        move || {
            let first = Rc::new(Cell::new(true));
            let inset = safe_area();
            let row = view()
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .flex_row()
                .justify_center()
                .bind_motion(&m)
                // 줄 전체가 아래 화면의 누름을 가로채지 않게 한다.
                .pointer_events(PointerEvents::BoxNone);
            // 휴대폰은 위 막대 바로 아래 양옆 12, 데스크톱은 화면 머리(60) 아래.
            let row = if compact {
                row.top(px(inset.top.0 + crate::shell::TOP_BAR_H + SP_2))
                    .px(sp(SP_3))
            } else {
                row.top(px(72.))
            };
            row.child(each(
                move || last.get().into_iter().collect::<Vec<_>>(),
                |t: &Toast| t.id,
                move |t, _| {
                    // 떠 있는 토스트를 새 토스트가 바꿀 때만 그 자리에서 들어온다.
                    let animate = !first.replace(false);
                    toast_view(s, t.get_untracked(), compact)
                        .bind_motion(&appear_with(animate, toast_in()))
                },
            ))
            .into_element()
        },
    )
}

/// 토스트가 들어올 때: 8px 위에서 내려오며 보인다. 180ms.
fn toast_in() -> MotionSpec {
    shape(
        timing(MS_ENTER, EASE_OUT),
        &[
            (MotionChannel::Opacity, &[0., 1.]),
            (MotionChannel::TranslateY, &[-8., 0.]),
        ],
    )
}

/// 토스트가 나갈 때: 4px 올라가며 흐려진다. `MS_EXIT`.
fn toast_out() -> MotionSpec {
    shape(
        timing(MS_EXIT, EASE_IN),
        &[
            (MotionChannel::Opacity, &[1., 0.]),
            (MotionChannel::TranslateY, &[0., -4.]),
        ],
    )
}

fn toast_view(s: AppState, t: Toast, compact: bool) -> View {
    let err = t.error;
    let v = view()
        .test_id("toast")
        .flex_row()
        .items_center()
        .gap(px(10.))
        .max_w(px(560.))
        .pl(px(14.))
        .pr(px(if err { 8. } else { SP_4 }))
        .py(px(10.))
        .rounded(rad(R_LG))
        .bg(rgb(POPOVER))
        .border_1()
        .border_color(rgb(if err { TOAST_ERR_LINE } else { LINE2 }))
        .shadow(shadow_lg())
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
                        .text_size(fs(11.))
                        .font_weight(W_SEMI)
                        .text_color(rgb(BG)),
                ),
        )
        .child(txt(FS_UI, TEXT, t.text).min_w(px(0.)).flex_shrink(1.));
    let v = if compact { v.flex_1() } else { v };
    if err {
        // 오류는 오래 떠 있으므로 직접 닫을 수 있다.
        v.child(icon_btn(Icon::Close, "알림 닫기").on_press(move || s.toast.set(None)))
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::{toast_in, toast_out};
    use crate::parts::drop_in;
    use jc_client_core::look::{self, Look, MotionPref};
    use nsh_core::prelude::{MotionChannel, MotionSpec};

    fn channels(m: &MotionSpec) -> Vec<MotionChannel> {
        m.tracks.iter().map(|(c, _)| *c).collect()
    }

    /// 토스트와 펼침 메뉴도 외형의 "움직임"을 따른다: 줄이기면 흐려짐만, 끄기면 시간 0.
    #[test]
    fn toasts_and_drop_menus_follow_the_motion_setting() {
        for m in [toast_in(), toast_out(), drop_in()] {
            assert!(channels(&m).contains(&MotionChannel::TranslateY));
            assert!(m.timing.duration_ms > 0.);
        }
        look::apply(Look {
            motion: MotionPref::Reduce,
            ..Look::DEFAULT
        });
        for m in [toast_in(), toast_out(), drop_in()] {
            assert_eq!(channels(&m), [MotionChannel::Opacity]);
            assert!(m.timing.duration_ms > 0.);
        }
        look::apply(Look {
            motion: MotionPref::Off,
            ..Look::DEFAULT
        });
        for m in [toast_in(), toast_out(), drop_in()] {
            assert_eq!(m.timing.duration_ms, 0.);
        }
        look::apply(Look::DEFAULT);
    }
}
