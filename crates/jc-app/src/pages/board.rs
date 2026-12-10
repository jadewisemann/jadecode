//! 보드: 들어온 일 · 단계 열 · 회신 대기 칸반, 오른쪽 패널. GPUI `board_view.rs`.
//!
//! nsh에는 끌어 놓기 목록이 없어서 팬 제스처로 옮긴다: 타일이 `pan_values`로 손가락(마우스)을
//! 따라가고, 칸반 줄의 `on_touch`가 지금 손가락 아래의 단계 열을 밝히며, 놓을 때(`on_pan_end`)
//! 떨어진 자리의 열을 계산해 `MoveStage`·`TriageToCard`를 보낸다. 열의 자리는 `on_layout`으로
//! 받은 줄 안 좌표와, 끌기를 시작할 때 잰 줄의 화면 좌표(`measure`)로 구한다.

use crate::parts::*;
use crate::state::{AppState, Modal, Side, now_ms, st};
use jc_client_core::board::{BoardSnapshot, Card, IntakeItem};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_core::prelude::*;
use std::collections::HashMap;

/// 단계 열 폭.
const COL_W: f32 = 236.;
/// 바깥 루프(들어온 일·회신 대기) 열 폭.
const OUTER_W: f32 = 248.;
/// 오른쪽 칸 폭.
const SIDE_W: f32 = 440.;

/// GPUI `ease_out_quint`.
const EASE_OUT_QUINT: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);

// ---------- 움직임 ----------

/// 새로 나타나는 것: 살짝 아래에서 떠오르며 보인다(GPUI `rise_in`).
pub fn rise_in() -> Motion {
    motion().entering(
        MotionSpec::new(KeyframeTiming::new(MS_ENTER as f32).easing(EASE_OUT_QUINT))
            .values(MotionChannel::Opacity, [0., 1.])
            .values(MotionChannel::TranslateY, [6., 0.]),
    )
}

/// 옆에서 밀려 들어오는 패널(GPUI `slide_in`).
pub fn slide_in() -> Motion {
    motion().entering(
        MotionSpec::new(KeyframeTiming::new(MS_PANEL as f32).easing(EASE_OUT_QUINT))
            .values(MotionChannel::Opacity, [0.4, 1.])
            .values(MotionChannel::TranslateX, [24., 0.]),
    )
}

/// 숨 쉬는 점(일하는 중).
fn breathing_dot(color: u32, size: f32) -> View {
    let m = motion();
    let _ = m.play(
        MotionSpec::new(
            KeyframeTiming::new(900.)
                .easing(Easing::EaseInOut)
                .infinite()
                .direction(PlaybackDirection::Alternate),
        )
        .values(MotionChannel::Opacity, [1., 0.35]),
    );
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(rgb(color))
        .bind_motion(&m)
}

/// 일하는 중을 알리는 알약. 점이 천천히 숨 쉰다(GPUI `pill_live`).
pub fn pill_live(label: impl Into<SharedString>) -> View {
    let (bg, fg, dot) = Tone::Work.colors();
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(rgba(bg))
        .child(breathing_dot(dot, 6.))
        .child(
            text(label.into())
                .text_size(px(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(rgb(fg)),
        )
}

// ---------- 끌어 놓기 ----------

/// 끌고 있는 것.
#[derive(Debug, Clone, PartialEq)]
enum Drag {
    /// 칸반의 카드(경로, 지금 단계).
    Card { path: String, stage: String },
    /// 들어온 일(단계 열에 놓으면 카드로 만든다).
    Intake {
        id: String,
        title: String,
        brief: String,
        project: String,
    },
}

/// 끌기 상태. 시그널 묶음이라 복사해서 클로저에 담는다.
#[derive(Clone, Copy)]
struct Dnd {
    drag: Signal<Option<Drag>>,
    /// 지금 손가락 아래의 단계 열.
    over: Signal<Option<String>>,
    /// 단계 열의 줄 안 가로 자리(단계, x, 폭).
    cols: Signal<Vec<(String, f32, f32)>>,
    /// 칸반 줄(가로 스크롤 안쪽).
    row: ElementRef,
    /// 줄의 화면 x(스크롤 반영). 끌기를 시작할 때 잰다.
    row_x: Signal<f32>,
}

impl Dnd {
    fn new() -> Self {
        Self {
            drag: signal(None),
            over: signal(None),
            cols: signal(vec![]),
            row: element_ref(),
            row_x: signal(0.),
        }
    }

    /// 화면 x 아래의 단계 열.
    fn stage_at(&self, page_x: f32) -> Option<String> {
        let x = page_x - self.row_x.get_untracked();
        self.cols.with_untracked(|v| {
            v.iter()
                .find(|(_, x0, w)| x >= *x0 && x <= x0 + w)
                .map(|(s, ..)| s.clone())
        })
    }

    fn start(&self, d: Drag) {
        let (row, row_x) = (self.row, self.row_x);
        spawn(async move {
            if let Some(m) = row.measure().await {
                row_x.set(m.page.x.0);
            }
        });
        batch(|| {
            self.drag.set(Some(d));
            self.over.set(None);
        });
    }

    /// 손을 뗐다: 떨어진 자리의 열에 맞는 동작을 보낸다. 무엇을 보냈으면 true.
    fn finish(&self, s: AppState, e: &PanEvent) -> bool {
        let d = self.drag.get_untracked();
        let target = (!e.cancelled)
            .then(|| self.stage_at(e.origin.x.0 + e.translation.x.0))
            .flatten();
        batch(|| {
            self.drag.set(None);
            self.over.set(None);
        });
        let (Some(d), Some(stage)) = (d, target) else {
            return false;
        };
        match d {
            Drag::Card { path, stage: from } => {
                if from == stage {
                    return false;
                }
                s.send(Action::MoveStage { card: path, stage });
            }
            Drag::Intake {
                id,
                title,
                brief,
                project,
            } => {
                // 들어온 일을 안쪽 루프로: 짧은 요약만 담은 카드를 만들고 워커를 붙인다.
                s.send(Action::TriageToCard {
                    id,
                    title,
                    brief,
                    start: true,
                    project,
                    agent: s.agent_choice.get_untracked(),
                });
                s.toast("카드로 만들고 워커를 붙였습니다", false);
            }
        }
        true
    }
}

/// 타일이 손가락을 따라가게 한다. 놓으면 제자리로 돌아온다(옮겼으면 바로, 아니면 용수철로).
/// 끄는 동안 켜지는 `lifted`는 감싼 칸이 형제 위로 올라오는 데 쓴다.
fn draggable(
    tile: View,
    s: AppState,
    dnd: Dnd,
    lifted: Signal<bool>,
    what: impl Fn() -> Drag + 'static,
) -> View {
    let x = animated_value(0.);
    let y = animated_value(0.);
    // 휴대폰 폭에서는 끌지 않는다: 손가락으로 밀면 보드가 옆으로 넘어가야 하고, 놓을 열은 대개
    // 화면 밖에 있다. 단계는 카드 패널의 단계 경로를 눌러 옮긴다.
    let touch_board = computed(|| horizontal_size_class() == SizeClass::Compact);
    tile.pan_enabled(move || !touch_board.get())
        .pan_values(Some(&x), Some(&y))
        .bind_translate_x(&x)
        .bind_translate_y(&y)
        .on_pan_start(move |_: &PanEvent| {
            lifted.set(true);
            dnd.start(what());
        })
        .on_pan_end(move |e: &PanEvent| {
            lifted.set(false);
            if dnd.finish(s, e) {
                x.set(0.);
                y.set(0.);
            } else {
                x.spring(0., Spring::default());
                y.spring(0., Spring::default());
            }
        })
}

/// 타일을 감싸는 칸: 나타날 때 떠오르고, 끄는 동안 형제 타일 위로 올라온다.
fn lift_wrap(m: Motion, lifted: Signal<bool>) -> View {
    view()
        .flex_col()
        .w(relative(1.))
        .bind_motion(&m)
        .z_index(move || if lifted.get() { 10 } else { 0 })
}

// ---------- 부품 ----------

/// 열 머리: 이름 · 개수.
fn col_head(label: impl Into<SharedString>, n: impl Fn() -> usize + 'static) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .px(px(4.))
        .child(txt(FS_SM, TEXT, label.into()).font_weight(W_SEMI))
        .child(rtxt(12., FAINT, move || n().to_string()))
}

/// 열 바탕. 바깥 루프는 점선 테두리.
fn col_body(outer: bool) -> View {
    let v = view()
        .flex_col()
        .gap(px(8.))
        .p(px(8.))
        .min_h(px(120.))
        .rounded(px(14.))
        .bg(rgba_of(SURF, 0.55))
        .border_1()
        .border_color(rgb(if outer { 0x3a3560 } else { LINE }));
    if outer { v.border_dashed() } else { v }
}

/// 칸반 카드 바탕. 선택되면 강조색 테두리와 고리, 끄는 동안은 한 단 올린 면에 강조색 테두리.
fn tile(selected: impl Fn() -> bool + Clone + 'static, lifted: Signal<bool>) -> View {
    let sel2 = selected.clone();
    let sel3 = selected.clone();
    view()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(11.))
        .bg(move || if lifted.get() { rgb(RAISED) } else { rgb(SURF) })
        .border_1()
        .border_color(move || {
            if selected() || lifted.get() {
                rgb(ACCENT)
            } else {
                rgb(LINE)
            }
        })
        .ring(move || if sel2() { px(3.) } else { px(0.) })
        .ring_color(move || {
            if sel3() {
                rgba_of(ACCENT, 0.22)
            } else {
                rgba_of(ACCENT, 0.)
            }
        })
        .hover(|x| x.bg(rgb(RAISED)))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
}

/// 오른쪽 칸을 닫는 ×.
pub fn close_btn() -> View {
    let s = st();
    let hot = signal(false);
    view()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(8.))
        .bg(move || {
            if hot.get() {
                rgb(HOVER)
            } else {
                rgba_of(HOVER, 0.)
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| hot.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hot.set(false))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label("닫기")
        .on_press(move || s.close_side())
        .child(
            text("×")
                .text_size(px(16.))
                .text_color(move || if hot.get() { rgb(TEXT) } else { rgb(FAINT) }),
        )
}

/// 카드 하나의 얼굴들: 붙어 있는 봇(없으면 마지막에 말한 봇)과 그 표정.
pub fn card_faces(snap: &BoardSnapshot, c: &Card, needs: bool) -> Vec<(vm::BotLook, vm::Mood)> {
    let mut v: Vec<(vm::BotLook, vm::Mood)> = snap
        .instances_of(&c.path)
        .into_iter()
        .filter(|i| i.role != "orchestrator")
        .map(|i| {
            (
                vm::bot_look(&i.bot),
                vm::mood_of(&c.status, needs, Some(&i.state)),
            )
        })
        .collect();
    if v.is_empty()
        && let Some(b) = c
            .last
            .as_ref()
            .and_then(|l| l.body["bot"].as_str())
            .filter(|b| !b.is_empty())
    {
        v.push((vm::bot_look(b), vm::mood_of(&c.status, needs, None)));
    }
    v
}

/// 들어온 일의 출처(커넥터 이름, 없으면 출처 종류).
pub fn intake_source(it: &IntakeItem) -> String {
    if it.connector.is_empty() {
        it.source.clone()
    } else {
        it.connector.clone()
    }
}

/// 수집함 항목을 바로 카드로(워커를 붙인다).
pub fn triage_to_card(s: AppState, it: &IntakeItem) {
    s.send(Action::TriageToCard {
        id: it.id.clone(),
        title: it.title.clone(),
        brief: vm::default_brief(&it.body, &it.title),
        start: true,
        project: it.project.clone(),
        agent: s.agent_choice.get_untracked(),
    });
}

// ---------- 화면 ----------

/// 보드에서 같이 쓰는 파생값.
#[derive(Clone, Copy)]
struct Board {
    s: AppState,
    dnd: Dnd,
    att: Memo<HashMap<String, Attention>>,
    /// "몇 분 전"을 새로 쓰는 시계.
    now: Signal<u64>,
}

pub fn page() -> impl IntoElement {
    let s = st();
    let now = signal(now_ms());
    let _tick = set_interval(std::time::Duration::from_secs(30), move || {
        now.set(now_ms())
    });
    let b = Board {
        s,
        dnd: Dnd::new(),
        att: computed(move || vm::attention_map(&s.snap.get())),
        now,
    };
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(head(b))
        .child(
            view()
                .flex_1()
                .flex_row()
                .min_h(px(0.))
                .child(view().flex_1().min_w(px(0.)).child(kanban(b)))
                .child(side(s)),
        )
}

fn head(b: Board) -> View {
    let s = b.s;
    // 고른 프로젝트 안의 카드 수: (전체, 진행 중, 나를 기다림)
    let counts = computed(move || {
        let snap = s.snap.get();
        let project = s.project.get();
        b.att.with(|att| {
            let mine: Vec<&Card> = snap
                .cards
                .iter()
                .filter(|c| project.as_deref().is_none_or(|p| c.project == p))
                .collect();
            let n = |a: Attention| mine.iter().filter(|c| att.get(&c.path) == Some(&a)).count();
            (mine.len(), n(Attention::Running), n(Attention::NeedsYou))
        })
    });
    let title = computed(move || match s.project.get() {
        Some(p) => s.project_label(&p),
        None => "모든 프로젝트".to_string(),
    });
    let on = s.only_waiting;
    let waiting = move || counts.with(|c| c.2);
    // 휴대폰 폭에서는 오른쪽 단추 둘을 짧게 써서 제목 줄에 들어가게 한다.
    let compact = computed(|| horizontal_size_class() == SizeClass::Compact);
    page_head()
        .child(
            view()
                .flex_col()
                .min_w(px(0.))
                .child(
                    rtxt(FS_TITLE, TEXT, move || title.get())
                        .font_weight(W_BOLD)
                        .truncate(),
                )
                .child(
                    rtxt(FS_SUB, FAINT, move || {
                        let (total, working, _) = counts.get();
                        format!("카드 {total}장 · 진행 중 {working}")
                    })
                    .truncate(),
                ),
        )
        .child(view().flex_1())
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .h(px(30.))
                .px(px(11.))
                .rounded(px(9.))
                .border_1()
                .bg(move || {
                    if on.get() {
                        rgba_of(AMBER, 0.14)
                    } else {
                        rgba_of(AMBER, 0.)
                    }
                })
                .border_color(move || {
                    if on.get() {
                        rgba_of(AMBER, 0.6)
                    } else if waiting() > 0 {
                        rgba_of(AMBER, 0.5)
                    } else {
                        rgba_of(LINE, 1.)
                    }
                })
                .hover(|x| x.bg(rgba_of(AMBER, 0.08)))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .test_id("only-waiting")
                .on_press(move || on.update(|w| *w = !*w))
                .child(
                    text(move || {
                        let n = waiting();
                        match (on.get(), compact.get()) {
                            (true, false) => "모든 카드 보기".to_string(),
                            (true, true) => "모든 카드".to_string(),
                            (false, false) if n > 0 => format!("나를 기다리는 일 {n}"),
                            (false, false) => "나를 기다리는 일 없음".to_string(),
                            (false, true) => format!("기다림 {n}"),
                        }
                    })
                    .text_size(px(FS_SUB))
                    .font_weight(W_MEDIUM)
                    .text_color(move || {
                        if on.get() {
                            rgb(0xffd08a)
                        } else if waiting() > 0 {
                            rgb(AMBER)
                        } else {
                            rgb(FAINT)
                        }
                    }),
                ),
        )
        .child(dynamic(move || {
            let button = if compact.get() {
                btn_sm("+", Btn::Secondary).label("카드 추가")
            } else {
                btn_sm("+ 카드", Btn::Secondary)
            };
            button
                .test_id("new-card")
                .on_press(move || s.open_modal(Modal::NewCard))
                .into_element()
        }))
}

/// 오른쪽 칸: 카드 패널 또는 들어온 일. 열릴 때마다 옆에서 밀려 들어온다.
fn side(s: AppState) -> impl IntoElement {
    let card_here = computed(move || {
        let sel = s.selected_card.get();
        s.snap
            .with(|x| sel.is_some_and(|p| x.card_by_path(&p).is_some()))
    });
    dynamic(move || {
        let _epoch = s.side_epoch.get();
        let body = match s.side.get() {
            Side::Card if card_here.get() => crate::pages::card::panel().into_element(),
            Side::Intake(id) => crate::pages::intake::panel(id).into_element(),
            _ => return view().into_element(),
        };
        let m = slide_in();
        // 휴대폰(좁은 화면)에서는 보드 위를 통째로 덮는다.
        let narrow = horizontal_size_class() == SizeClass::Compact;
        let panel = view().flex_none().flex_col();
        let panel = if narrow {
            panel.absolute().inset(px(0.))
        } else {
            panel.w(px(SIDE_W)).h(relative(1.))
        };
        panel
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .test_id("side")
            .bind_motion(&m)
            .child(body)
            .into_element()
    })
}

fn kanban(b: Board) -> impl IntoElement {
    let (s, dnd) = (b.s, b.dnd);
    let stages = computed(move || vm::ordered_stages(&s.snap.get(), s.project.get().as_deref()));
    scroll().horizontal().flex_1().h(relative(1.)).child(
        view()
            .element_ref(&dnd.row)
            .flex_row()
            .items_start()
            .gap(px(12.))
            .px(px(20.))
            .py(px(18.))
            .test_id("kanban")
            // 끄는 동안 손가락 아래의 단계 열을 밝힌다.
            .on_touch(move |e: &nsh_core::TouchEvent| {
                if dnd.drag.with_untracked(|d| d.is_none()) {
                    return;
                }
                if let Some(p) = e.points.iter().find(|p| p.changed) {
                    let over = dnd.stage_at(p.page.x.0);
                    if dnd.over.get_untracked() != over {
                        dnd.over.set(over);
                    }
                }
            })
            .child(intake_column(b, true))
            .child(each(
                move || stages.get(),
                |st: &String| st.clone(),
                move |stage, _| stage_column(b, stage.get_untracked()),
            ))
            .child(intake_column(b, false)),
    )
}

fn stage_column(b: Board, stage: String) -> View {
    let (s, dnd) = (b.s, b.dnd);
    let cards = {
        let stage = stage.clone();
        computed(move || {
            let snap = s.snap.get();
            let project = s.project.get();
            let only = s.only_waiting.get();
            b.att.with(|att| {
                snap.stage_cards(project.as_deref(), &stage)
                    .into_iter()
                    .filter(|c| !only || att.get(&c.path) == Some(&Attention::NeedsYou))
                    .cloned()
                    .collect::<Vec<Card>>()
            })
        })
    };
    let (st_over, st_from, st_layout, st_gone) =
        (stage.clone(), stage.clone(), stage.clone(), stage.clone());
    // 보드 화면 전체가 내려갈 때는 `dnd`의 주인이 먼저 사라질 수 있다(그때는 지울 것도 없다).
    cleanup(move || {
        if let Some(mut v) = dnd.cols.try_get() {
            v.retain(|(x, ..)| x != &st_gone);
            dnd.cols.try_set(v);
        }
    });
    view()
        .flex_none()
        .flex_col()
        .gap(px(8.))
        .w(px(COL_W))
        .rounded(px(14.))
        .test_id(&format!("col:{stage}"))
        .bg(move || {
            let on = dnd.drag.with(|d| d.is_some())
                && dnd.over.with(|o| o.as_deref() == Some(st_over.as_str()));
            if on {
                rgba_of(ACCENT, 0.06)
            } else {
                rgba_of(ACCENT, 0.)
            }
        })
        // 끌고 있는 타일이 다른 열 위로 보이게 한다.
        .z_index(move || {
            let here = dnd
                .drag
                .with(|d| matches!(d, Some(Drag::Card { stage, .. }) if stage == &st_from));
            if here { 10 } else { 0 }
        })
        .on_layout(move |r: &Bounds<Points>| {
            let (x, w) = (r.origin.x.0, r.size.width.0);
            dnd.cols.update(|v| {
                v.retain(|(st, ..)| st != &st_layout);
                v.push((st_layout.clone(), x, w));
            });
        })
        .child(col_head(format::stage_label(&stage), move || {
            cards.with(|c| c.len())
        }))
        .child(
            col_body(false)
                .child(when(
                    move || cards.with(|c| c.is_empty()),
                    || txt(12., LINE2, "비어 있습니다").px(px(6.)).py(px(8.)),
                ))
                .child(each(
                    move || cards.get(),
                    |c: &Card| c.path.clone(),
                    move |c, _| card_tile(b, c),
                )),
        )
}

fn card_tile(b: Board, card: ReadSignal<Card>) -> View {
    let (s, dnd) = (b.s, b.dnd);
    let path = card.with_untracked(|c| c.path.clone());
    let p_sel = path.clone();
    let p_att = path.clone();
    let p_open = path.clone();
    let att = move || b.att.with(|m| m.get(&p_att).copied());
    let m = rise_in();
    let lifted = signal(false);
    let t = tile(
        move || {
            s.selected_card
                .with(|c| c.as_deref() == Some(p_sel.as_str()))
        },
        lifted,
    )
    .test_id(&format!("tile:{path}"))
    .label(card.with_untracked(|c| c.title.clone()))
    .on_press(move || s.open_card(p_open.clone()))
    .child(
        text(move || card.with(|c| c.title.clone()))
            .text_size(px(FS_UI))
            .font_weight(W_MEDIUM)
            .text_color(rgb(TEXT))
            .line_height(px(19.)),
    )
    .child(when(
        move || card.with(|c| c.last.is_some()),
        move || {
            text(move || {
                card.with(|c| {
                    c.last
                        .as_ref()
                        .map(|l| {
                            let (w, t) = vm::chat_preview(l);
                            format!("{w} · {t}")
                        })
                        .unwrap_or_default()
                })
            })
            .text_size(px(FS_SUB))
            .text_color(rgb(MUTED))
            .line_height(px(18.))
            .number_of_lines(2)
        },
    ))
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(dynamic(move || {
                let needs = att() == Some(Attention::NeedsYou);
                let running = att() == Some(Attention::Running);
                let snap = s.snap.get();
                let c = card.get();
                let mut row = view().flex_row().items_center().gap(px(8.));
                for (look, mood) in card_faces(&snap, &c, needs).iter().take(3) {
                    row = row.child(avatar_mood(look, *mood, 22.));
                }
                row.child(if running {
                    pill_live("일하는 중")
                } else {
                    status_pill(&c.status, needs)
                })
                .into_element()
            }))
            .child(view().flex_1())
            .child(rtxt(12., FAINT, move || {
                let now = b.now.get();
                card.with(|c| {
                    c.last
                        .as_ref()
                        .map(|l| format::ago(now, l.ts))
                        .unwrap_or_default()
                })
            })),
    );
    let t = draggable(t, s, dnd, lifted, move || {
        card.with_untracked(|c| Drag::Card {
            path: c.path.clone(),
            stage: c.stage.clone(),
        })
    });
    lift_wrap(m, lifted).child(t)
}

/// 바깥 루프 열: 들어온 일(위에 메모 칸) 또는 회신 대기.
fn intake_column(b: Board, incoming: bool) -> View {
    let s = b.s;
    let dnd = b.dnd;
    let state = if incoming { "new" } else { "reply_pending" };
    let items = computed(move || {
        let project = s.project.get();
        s.intake.with(|v| {
            v.iter()
                .filter(|i| i.state == state && project.as_deref().is_none_or(|p| i.project == p))
                .cloned()
                .collect::<Vec<IntakeItem>>()
        })
    });
    let mut body = col_body(true);
    if incoming {
        body = body.child(memo_input(s));
    }
    body = body
        .child(when(
            move || items.with(|v| v.is_empty()),
            move || {
                rtxt(12., FAINT, move || {
                    if !incoming {
                        "카드가 끝나 출처로 회신할 일이 생기면 여기에 옵니다."
                    } else if s.connectors.with(|c| c.is_empty()) {
                        "메모를 적거나 설정에서 Slack을 연결하면 새 일이 여기에 쌓입니다."
                    } else {
                        "새로 들어온 일이 없습니다."
                    }
                    .to_string()
                })
                .px(px(6.))
                .py(px(6.))
                .line_height(px(18.))
            },
        ))
        .child(each(
            move || items.get(),
            |it: &IntakeItem| it.id.clone(),
            move |it, _| intake_tile(b, it, incoming),
        ));
    if incoming {
        // 동기화는 커넥터(관리자 범위)를 부르므로 원격 기기에서는 숨긴다.
        body = body.child(dynamic(move || {
            if !s.is_admin() {
                return view().into_element();
            }
            let hot = signal(false);
            view()
                .px(px(6.))
                .pt(px(2.))
                .on_mouse_enter(move |_: &MouseEvent| hot.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hot.set(false))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label("지금 동기화")
                .on_press(move || {
                    s.send(Action::SyncConnectors(None));
                    s.send(Action::LoadIntake);
                    s.toast("연결된 출처를 동기화하는 중입니다", false);
                })
                .child(
                    text("지금 동기화")
                        .text_size(px(12.))
                        .text_color(move || if hot.get() { rgb(TEXT) } else { rgb(FAINT) }),
                )
                .into_element()
        }));
    }
    view()
        .flex_none()
        .flex_col()
        .gap(px(8.))
        .w(px(OUTER_W))
        .test_id(if incoming { "col:new" } else { "col:reply" })
        // 끌고 있는 들어온 일이 단계 열 위로 보이게 한다.
        .z_index(move || {
            let here = incoming && dnd.drag.with(|d| matches!(d, Some(Drag::Intake { .. })));
            if here { 10 } else { 0 }
        })
        .child(col_head(
            if incoming {
                "들어온 일"
            } else {
                "회신 대기"
            },
            move || items.with(|v| v.len()),
        ))
        .child(body)
}

/// 들어온 일 칸 위의 메모 입력. Enter로 일을 더한다.
fn memo_input(s: AppState) -> View {
    let draft = signal(String::new());
    let field = element_ref();
    let add = move |t: &str| {
        let t = t.trim().to_string();
        if t.is_empty() {
            return;
        }
        s.add_memo(t);
        draft.set(String::new());
        // 조합 중인 음절이 다음 메모에 다시 붙지 않게 끝낸다.
        field.commit_composition();
    };
    view().flex_none().w(relative(1.)).child(
        view()
            .flex_1()
            .flex_row()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(rgb(INPUT))
            .border_1()
            .border_color(rgb(LINE2))
            .focus_within(|x| x.border_color(rgba_of(ACCENT, 0.6)))
            .child(
                nsh_base::input()
                    .element_ref(&field)
                    .test_id("memo")
                    .placeholder("메모로 일 추가 · Enter".to_string())
                    .value(draft)
                    .submit_behavior(SubmitBehavior::Submit)
                    .on_change(move |t: &str| draft.set(t.to_string()))
                    .on_submit(move |t: &str| add(t))
                    .on_key_press(move |k: &str| {
                        if k == "Escape" {
                            field.blur();
                        }
                    })
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT))
                    .placeholder_color(rgb(FAINT))
                    .caret_color(rgb(ACCENT)),
            ),
    )
}

fn intake_tile(b: Board, it: ReadSignal<IntakeItem>, incoming: bool) -> View {
    let (s, dnd) = (b.s, b.dnd);
    let id = it.with_untracked(|i| i.id.clone());
    let (id_open, id_press) = (id.clone(), id.clone());
    let m = rise_in();
    let lifted = signal(false);
    let mut t = tile(
        move || {
            s.side
                .with(|x| matches!(x, Side::Intake(i) if i == &id_open))
        },
        lifted,
    )
    .test_id(&format!("intake:{id}"))
    .label(it.with_untracked(|i| i.title.clone()))
    .on_press(move || s.open_intake(id_press.clone()))
    .child(
        text(move || {
            it.with(|i| {
                let src = intake_source(i);
                let src = if i.from.is_empty() {
                    src
                } else {
                    format!("{src} · {}", i.from)
                };
                if incoming {
                    src
                } else {
                    format!("{src} 로 회신")
                }
            })
        })
        .text_size(px(FS_XS))
        .font_weight(W_SEMI)
        .text_color(rgb(if incoming { ACCENT_SOFT } else { AMBER }))
        .truncate(),
    )
    .child(
        text(move || it.with(|i| i.title.clone()))
            .text_size(px(FS_UI))
            .font_weight(W_MEDIUM)
            .text_color(rgb(TEXT))
            .line_height(px(19.))
            .number_of_lines(2),
    );
    if incoming {
        t = t.child(
            view()
                .flex_row()
                .gap(px(6.))
                .child(btn_sm("맡기기", Btn::Primary).on_press(move || {
                    it.with_untracked(|i| {
                        s.send(Action::AskOrchestratorTriage {
                            project: i.project.clone(),
                            id: i.id.clone(),
                        })
                    })
                }))
                .child(
                    btn_sm("카드로", Btn::Secondary)
                        .on_press(move || it.with_untracked(|i| triage_to_card(s, i))),
                )
                .child(btn_sm("보관", Btn::Ghost).on_press(move || {
                    s.send(Action::Archive(it.with_untracked(|i| i.id.clone())))
                })),
        );
        t = draggable(t, s, dnd, lifted, move || {
            it.with_untracked(|i| Drag::Intake {
                id: i.id.clone(),
                title: i.title.clone(),
                brief: vm::default_brief(&i.body, &i.title),
                project: i.project.clone(),
            })
        });
    } else {
        t = t.child(view().flex_row().child(pill("회신 대기", Tone::Wait)));
    }
    lift_wrap(m, lifted).child(t)
}
