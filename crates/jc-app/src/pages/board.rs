//! 보드: 들어온 일 · 단계 열 · 회신 대기 칸반, 오른쪽 패널. GPUI `board_view.rs`.
//!
//! nsh에는 끌어 놓기 목록이 없어서 팬 제스처로 옮긴다: 타일이 `pan_values`로 손가락(마우스)을
//! 따라가고, 칸반 줄의 `on_touch`가 지금 손가락 아래의 단계 열을 밝히며, 놓을 때(`on_pan_end`)
//! 떨어진 자리의 열을 계산해 `MoveStage`·`TriageToCard`를 보낸다. 열의 자리는 `on_layout`으로
//! 받은 줄 안 좌표와, 끌기를 시작할 때 잰 줄의 화면 좌표(`measure`)로 구한다.
//!
//! # 움직임
//!
//! - 타일은 처음 그릴 때 떠오르지 않는다. 열의 줄이 바뀌면(새 일, 거르기, 옮김, 처리) 그 그림에
//!   [`animate_list_change`]를 걸어 새 타일은 스며들고, 남은 타일은 미끄러지고, 빠진 타일은 흐려진다.
//! - 카드를 다른 열에 놓으면 스냅숏을 기다리지 않고 바로 그 열로 옮겨 그린다(낙관적 이동). 스냅숏이
//!   따라오면 표시를 지우고, `PENDING_MS` 안에 따라오지 않으면 제자리로 돌리고 알린다.
//! - 프로젝트를 바꾸면 칸반 전체를 [`keyed`]로 갈아 끼운다.
//! - 오른쪽 칸은 열릴 때 옆에서 밀려 들어오고, 열린 채 내용만 바뀌면 내용만 갈아 끼운다. 열고 닫을
//!   때 [`animate_panel_change`]로 칸반 폭이 함께 움직이고, 닫힐 때 패널이 흐려진다.

use crate::parts::reduce_motion;
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, Modal, Side, now_ms, st};
use jc_client_core::board::{BoardSnapshot, Card, IntakeItem};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_core::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// 열 폭(단계 열·바깥 루프 열 모두).
const COL_W: f32 = 244.;
/// 오른쪽 칸 폭.
const SIDE_W: f32 = 440.;
/// 칸반 줄의 위아래 여백.
const ROW_PAD_Y: f32 = 18.;
/// 옮긴 카드를 스냅숏이 따라오기를 기다리는 시간.
const PENDING_MS: u64 = 4000;
/// 누른 동작의 바쁨 표시를 지우는 시간(답이 오지 않을 때).
const BUSY_MS: u64 = 8000;
/// 동기화 고리가 번쩍이지 않게 적어도 이만큼은 돈다.
const SYNC_MIN_MS: u64 = 600;
/// 동기화 고리가 도는 가장 긴 시간.
const SYNC_MAX_MS: u64 = 4000;

/// 움직임 줄이기를 따라 값을 `to`로 `ms` 동안 옮긴다(줄이기면 바로 놓는다).
fn ease_to(v: &AnimatedValue, to: f32, ms: u64) {
    if reduce_motion() {
        v.set(to);
    } else {
        let _ = v.timing(to, ms as f32, EASE_OUT);
    }
}

/// `keys()`가 처음 값에서 바뀔 때마다 그 그림에 목록 움직임을 건다(첫 그림은 그대로).
///
/// effect는 같은 갱신 안에서 다시 그린 뒤, 그 그림을 내보내기 전에 돌므로 바뀐 그림에 걸린다.
fn animate_on_change<K: PartialEq + 'static>(keys: impl Fn() -> K + 'static) {
    let prev: RefCell<Option<K>> = RefCell::new(None);
    effect(move || {
        let k = keys();
        let mut p = prev.borrow_mut();
        if p.as_ref().is_some_and(|old| *old != k) {
            animate_list_change();
        }
        *p = Some(k);
    });
}

/// 처음 그린 뒤로만 참이 되는 깃발: 그 뒤에 새로 생긴 것만 움직이게 한다.
fn after_first_paint() -> Rc<Cell<bool>> {
    let ready = Rc::new(Cell::new(false));
    let r = ready.clone();
    effect(move || r.set(true));
    ready
}

/// 두 단계 이름이 같은 열인가.
fn same_stage(a: &str, b: &str) -> bool {
    format::stage_key(a) == format::stage_key(b)
}

// ---------- 들어온 일의 바쁨 ----------

/// 들어온 일에 누른 동작(답이 올 때까지 단추가 바쁘다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// 오케스트레이터에게 맡김.
    Ask,
    /// 카드로 만듦.
    Card,
    /// 보관.
    Archive,
}

/// 처리하는 중인 들어온 일(id → 누른 동작). 타일과 오른쪽 칸이 같이 본다.
#[derive(Clone, Copy)]
pub struct IntakeBusy {
    map: Signal<HashMap<String, (Busy, u64)>>,
    /// 시간 제한 타이머를 매는 주인(보드 화면). 눌린 타일이 먼저 사라져도 타이머는 산다.
    owner: Owner,
}

impl IntakeBusy {
    fn new() -> Self {
        Self {
            map: signal(HashMap::new()),
            owner: Owner::current(),
        }
    }

    /// `id`에 `what`을 눌렀다. 답이 오지 않으면 `BUSY_MS` 뒤에 풀린다.
    pub fn mark(&self, id: &str, what: Busy) {
        let token = now_ms();
        let (map, id) = (self.map, id.to_string());
        map.update(|m| {
            m.insert(id.clone(), (what, token));
        });
        self.owner.run(|| {
            set_timeout(Duration::from_millis(BUSY_MS), move || {
                if map.with_untracked(|m| m.get(&id).is_some_and(|(_, t)| *t == token)) {
                    map.update(|m| {
                        m.remove(&id);
                    });
                }
            })
        });
    }

    /// `id`가 `what`으로 바쁜가(반응한다).
    pub fn is(&self, id: &str, what: Busy) -> bool {
        self.map
            .with(|m| m.get(id).is_some_and(|(w, _)| *w == what))
    }

    /// `id`가 무엇으로든 바쁜가(반응한다).
    pub fn any(&self, id: &str) -> bool {
        self.map.with(|m| m.contains_key(id))
    }

    /// 바쁜 표시 없이 반응하지 않고 본다.
    pub fn any_untracked(&self, id: &str) -> bool {
        self.map.with_untracked(|m| m.contains_key(id))
    }

    /// 목록에서 사라졌거나 상태가 바뀐(새 일이 아닌) 항목의 표시를 지운다.
    fn forget_settled(&self, items: &[IntakeItem]) {
        let gone: Vec<String> = self.map.with_untracked(|m| {
            m.keys()
                .filter(|id| !items.iter().any(|i| &i.id == *id && i.state == "new"))
                .cloned()
                .collect()
        });
        if !gone.is_empty() {
            self.map.update(|m| {
                for id in &gone {
                    m.remove(id);
                }
            });
        }
    }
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

    /// 지금 `stage` 열이 놓을 자리로 밝혀졌는가(끌어 온 열 자신은 아니다). 반응한다.
    fn targets(&self, stage: &str) -> bool {
        let from_elsewhere = self.drag.with(|d| match d {
            Some(Drag::Card { stage: from, .. }) => !same_stage(from, stage),
            Some(Drag::Intake { .. }) => true,
            None => false,
        });
        from_elsewhere && self.over.with(|o| o.as_deref() == Some(stage))
    }
}

/// 손을 뗀 뒤 타일이 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dropped {
    /// 아무 일도 없었다: 제자리로 미끄러져 돌아간다.
    Back,
    /// 카드를 다른 열로 옮겼다: 이 타일은 지워지고 새 열에 새로 그려진다.
    Moved,
    /// 들어온 일을 카드로 보냈다: 제자리로 돌아가 바쁜 표시를 단다.
    Sent,
}

/// 손을 뗐다: 떨어진 자리의 열에 맞는 동작을 보낸다.
fn finish(b: Board, e: &PanEvent) -> Dropped {
    let (s, dnd) = (b.s, b.dnd);
    let d = dnd.drag.get_untracked();
    let target = (!e.cancelled)
        .then(|| dnd.stage_at(e.origin.x.0 + e.translation.x.0))
        .flatten();
    batch(|| {
        dnd.drag.set(None);
        dnd.over.set(None);
    });
    let (Some(d), Some(stage)) = (d, target) else {
        return Dropped::Back;
    };
    match d {
        Drag::Card { path, stage: from } => {
            if same_stage(&from, &stage) {
                return Dropped::Back;
            }
            s.send(Action::MoveStage {
                card: path.clone(),
                stage: stage.clone(),
            });
            b.move_card(path, stage);
            Dropped::Moved
        }
        Drag::Intake {
            id,
            title,
            brief,
            project,
        } => {
            // 들어온 일을 안쪽 루프로: 짧은 요약만 담은 카드를 만들고 워커를 붙인다.
            b.busy.mark(&id, Busy::Card);
            s.send(Action::TriageToCard {
                id,
                title,
                brief,
                start: true,
                project,
                agent: s.agent_choice.get_untracked(),
            });
            s.toast("카드로 만들고 워커를 붙였습니다", false);
            Dropped::Sent
        }
    }
}

/// 타일이 손가락을 따라가게 한다. 들면 살짝 커지며 그림자가 생기고, 놓으면 제자리로 미끄러져
/// 돌아온다(다른 열로 옮겼으면 그 열에 새로 그려지므로 그대로 둔다).
/// 끄는 동안 켜지는 `lifted`는 감싼 칸이 형제 위로 올라오는 데 쓴다.
fn draggable(
    tile: View,
    b: Board,
    lifted: Signal<bool>,
    what: impl Fn() -> Drag + 'static,
) -> View {
    let x = animated_value(0.);
    let y = animated_value(0.);
    let lift = animated_value(1.);
    let shadow = animated_value(0.);
    // 휴대폰 폭에서는 끌지 않는다: 손가락으로 밀면 보드가 옆으로 넘어가야 하고, 놓을 열은 대개
    // 화면 밖에 있다. 단계는 카드 패널의 단계 경로를 눌러 옮긴다.
    let touch_board = computed(|| horizontal_size_class() == SizeClass::Compact);
    tile.child(
        // 그림자는 반응하는 값이 아니라서, 늘 붙은 그림자 층의 투명도로 켜고 끈다.
        view()
            .absolute()
            .inset(px(0.))
            .rounded(rad(R_LG))
            .shadow(shadow_lg())
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .bind_opacity(&shadow),
    )
    .pan_enabled(move || !touch_board.get())
    .pan_values(Some(&x), Some(&y))
    .bind_translate_x(&x)
    .bind_translate_y(&y)
    .bind_scale(&lift)
    .cursor(move || {
        if lifted.get() {
            Cursor::Grabbing
        } else {
            Cursor::Pointer
        }
    })
    .on_pan_start(move |_: &PanEvent| {
        lifted.set(true);
        b.dnd.start(what());
        ease_to(&lift, 1.03, MS_FAST);
        ease_to(&shadow, 1., MS_FAST);
    })
    .on_pan_end(move |e: &PanEvent| {
        lifted.set(false);
        ease_to(&lift, 1., MS_EXIT);
        ease_to(&shadow, 0., MS_EXIT);
        if finish(b, e) != Dropped::Moved {
            ease_to(&x, 0., MS_ENTER);
            ease_to(&y, 0., MS_ENTER);
        }
    })
}

/// 타일을 감싸는 칸: 끄는 동안 형제 타일 위로 올라온다.
fn lift_wrap(lifted: Signal<bool>) -> View {
    view()
        .flex_col()
        .w(relative(1.))
        .z_index(move || if lifted.get() { 10 } else { 0 })
}

// ---------- 부품 ----------

/// 열 머리: 이름 · 개수, 오른쪽에 작은 단추(있으면).
fn col_head(
    label: impl Into<SharedString>,
    n: impl Fn() -> usize + 'static,
    extra: Option<AnyElement>,
) -> View {
    let v = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .h(px(28.))
        .px(sp(SP_1))
        .child(txt(FS_SM, TEXT, label.into()).font_weight(W_SEMI))
        .child(rtxt(FS_MICRO, FAINT, move || n().to_string()))
        .child(view().flex_1());
    match extra {
        Some(e) => v.child(e),
        None => v,
    }
}

/// 열 바탕(열 높이를 채운다). 바깥 루프는 점선 테두리. 놓을 자리가 되면 테두리가 강조색이 된다.
fn col_body(outer: bool, target: impl Fn() -> bool + 'static) -> View {
    let base = if outer { LINE_ACCENT } else { LINE };
    let v = view()
        .flex_1()
        .flex_col()
        .gap(sp(SP_2))
        .p(sp(SP_2))
        .min_h(px(120.))
        .rounded(rad(R_CARD))
        .bg(rgba_of(SURF, 0.55))
        .border_1()
        .border_color(move || {
            if target() {
                rgba_of(ACCENT, 0.55)
            } else {
                rgb(base)
            }
        })
        .eased_colors(MS_FAST);
    if outer { v.border_dashed() } else { v }
}

/// 끄는 동안 놓을 열 끝에 보이는 빈 자리.
fn drop_slot() -> View {
    view()
        .flex_none()
        .h(px(44.))
        .items_center()
        .justify_center()
        .rounded(rad(R_LG))
        .border_1()
        .border_dashed()
        .border_color(rgba_of(ACCENT, 0.55))
        .bg(rgba_of(ACCENT, 0.06))
        .pointer_events(PointerEvents::None)
        .bind_motion(&motion().entering(opacity_in(MS_FAST)))
        .child(txt(FS_SM, ACCENT_SOFT, "여기에 놓기"))
}

/// 칸반 카드 바탕. 올리면 한 단 밝아지고, 누르면 더 밝아진다. 고르면 강조색 면·테두리·옅은 고리,
/// 끄는 동안은 한 단 올린 면에 강조색 테두리. 고리 굵기는 그대로 두고 색만 넘어간다.
fn tile(selected: impl Fn() -> bool + Clone + 'static, lifted: Signal<bool>) -> View {
    let (s1, s2, s3) = (selected.clone(), selected.clone(), selected);
    view()
        .relative()
        .flex_col()
        .gap(sp(SP_2))
        .p(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(move || {
            if lifted.get() {
                rgb(RAISED)
            } else if s1() {
                rgb(ACCENT_SURF)
            } else {
                rgb(SURF)
            }
        })
        .border_1()
        .border_color(move || {
            if s2() {
                rgba_of(ACCENT, 0.75)
            } else if lifted.get() {
                rgba_of(ACCENT, 0.6)
            } else {
                rgb(LINE)
            }
        })
        .ring(px(3.))
        .ring_color(move || {
            if s3() {
                rgba_of(ACCENT, 0.12)
            } else {
                rgba_of(ACCENT, 0.)
            }
        })
        .hover(|x| x.bg(rgb(RAISED)))
        .active(|x| x.bg(rgb(HOVER)))
        .eased()
        .cursor_pointer()
        .role(AccessibilityRole::Button)
}

/// 동기화 아이콘(둥근 화살표).
fn sync_icon(size: f32, color: u32, spinning: bool) -> View {
    let markup = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{}" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12a7 7 0 1 1-2.05-4.95"/><path d="M19 4.5V8.5h-4"/></svg>"##,
        hex(color)
    );
    let s = svg(nsh_core::element::ImageSrc::svg_markup(&markup))
        .w(px(size))
        .h(px(size));
    let s = if spinning && !reduce_motion() {
        s.animate_spin()
    } else {
        s
    };
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .accessibility_elements_hidden(true)
        .child(s)
}

/// 들어온 일 열 머리의 "지금 동기화" 단추. 누르면 수집함이 다시 올 때까지(길어야 4초) 돌고 막힌다.
fn sync_btn(s: AppState) -> View {
    let syncing = signal(false);
    let started = Rc::new(Cell::new(0u64));
    let owner = Owner::current();
    {
        // 수집함이 새로 오면 멈춘다(너무 빨리 오면 번쩍이지 않게 조금 더 돈다).
        let started = started.clone();
        let first = Cell::new(true);
        effect(move || {
            s.intake.with(|_| ());
            if first.replace(false) || !syncing.get_untracked() {
                return;
            }
            let left = SYNC_MIN_MS.saturating_sub(now_ms().saturating_sub(started.get()));
            let token = started.get();
            let started = started.clone();
            owner.run(|| {
                set_timeout(Duration::from_millis(left), move || {
                    if started.get() == token {
                        syncing.set(false);
                    }
                })
            });
        });
    }
    view()
        .flex_none()
        .w(px(28.))
        .h(px(28.))
        .items_center()
        .justify_center()
        .rounded(rad(R_MD))
        .group()
        .cursor_pointer()
        .hover(|x| x.bg(rgb(HOVER)))
        .active(|x| x.bg(rgb(RAISED)).scale(0.94))
        .focus_visible(|x| x.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label("지금 동기화")
        .disabled(move || syncing.get())
        .on_press(move || {
            if syncing.get_untracked() {
                return;
            }
            let token = now_ms();
            started.set(token);
            syncing.set(true);
            s.send(Action::SyncConnectors(None));
            s.send(Action::LoadIntake);
            s.toast("연결된 출처를 동기화하는 중입니다", false);
            let started = started.clone();
            set_timeout(Duration::from_millis(SYNC_MAX_MS), move || {
                if started.get() == token {
                    syncing.set(false);
                }
            });
        })
        .child(
            view()
                .opacity(0.6)
                .group_hover(|x| x.opacity(1.))
                .eased()
                .child(
                    when(move || syncing.get(), || sync_icon(15., MUTED, true))
                        .otherwise(|| sync_icon(15., TEXT, false)),
                ),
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
    /// 옮겼지만 스냅숏이 아직 따라오지 않은 카드: 경로 → (단계, 번호).
    moved: Signal<HashMap<String, (String, u64)>>,
    /// 처리하는 중인 들어온 일.
    busy: IntakeBusy,
    /// 보드 화면(타이머를 맨다).
    owner: Owner,
    /// 오른쪽 칸을 칸반 위에 겹쳐 여는가(집중형 배치).
    sheet: bool,
}

impl Board {
    /// 카드를 `stage` 열로 바로 옮겨 그린다. 스냅숏이 따라오지 않으면 되돌리고 알린다.
    fn move_card(&self, path: String, stage: String) {
        let (s, moved) = (self.s, self.moved);
        let token = now_ms();
        moved.update(|m| {
            m.insert(path.clone(), (stage, token));
        });
        self.owner.run(|| {
            set_timeout(Duration::from_millis(PENDING_MS), move || {
                if moved.with_untracked(|m| m.get(&path).is_some_and(|(_, t)| *t == token)) {
                    moved.update(|m| {
                        m.remove(&path);
                    });
                    s.toast("단계를 옮기지 못했습니다", true);
                }
            })
        });
    }
}

pub fn page() -> impl IntoElement {
    page_with(false)
}

/// 집중형 배치의 보드: 칸반이 폭을 다 쓰고, 카드 패널은 오른쪽 위에 겹쳐 연다(시트).
pub fn page_sheet() -> impl IntoElement {
    page_with(true)
}

fn page_with(sheet: bool) -> impl IntoElement {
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
        moved: signal(HashMap::new()),
        busy: IntakeBusy::new(),
        owner: Owner::current(),
        sheet,
    };
    // 스냅숏이 옮긴 단계를 따라오면(또는 카드가 사라지면) 낙관적 표시를 지운다.
    effect(move || {
        let snap = s.snap.get();
        let done: Vec<String> = b.moved.with_untracked(|m| {
            m.iter()
                .filter(|(p, (stage, _))| {
                    snap.card_by_path(p)
                        .is_none_or(|c| same_stage(&c.stage, stage))
                })
                .map(|(p, _)| p.clone())
                .collect()
        });
        if !done.is_empty() {
            b.moved.update(|m| {
                for p in &done {
                    m.remove(p);
                }
            });
        }
    });
    // 수집함이 새로 오면 처리된 항목의 바쁨 표시를 지운다.
    effect(move || s.intake.with(|v| b.busy.forget_settled(v)));
    // 나란히 보기(`split_view`)의 고정 칸: 기본 배치는 칸반과 카드 패널 사이, 집중형은 왼쪽.
    // 워크트리형은 배치가 따로 둔다(보드 화면에는 두지 않는다).
    let split = matches!(
        crate::appearance::layout_untracked(),
        jc_client_core::look::Layout::Classic | jc_client_core::look::Layout::Focus
    );
    let mut row = view().flex_1().flex_row().min_h(px(0.));
    if split && sheet {
        row = row.child(crate::insight::split_slot(s, true));
    }
    row = row.child(
        view()
            .flex_1()
            .min_w(px(0.))
            .child(keyed(move || s.project.get(), move || kanban(b))),
    );
    if split && !sheet {
        row = row.child(crate::insight::split_slot(s, false));
    }
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(head(b))
        .child(row.child(side(b)))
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
    // 휴대폰 폭에서는 오른쪽 단추 둘을 짧게 써서 제목 줄에 들어가게 한다.
    let compact = computed(|| horizontal_size_class() == SizeClass::Compact);
    page_head()
        .child(
            view()
                .flex_col()
                .min_w(px(0.))
                .gap(px(1.))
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
        .child(crate::team::mine_toggle(s))
        .child(crate::insight::issues_button(s))
        .child(waiting_toggle(
            s.only_waiting,
            move || counts.with(|c| c.2),
            compact,
        ))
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

/// "나를 기다리는 일" 거름 칩. 글은 늘 상태(기다리는 수)를 말하고, 켜면 호박색으로 채워지며
/// 앞에 체크가 나타난다. 올리면 지금보다 한 단 진해진다(켜져 있어도).
fn waiting_toggle(
    on: Signal<bool>,
    waiting: impl Fn() -> usize + Clone + 'static,
    compact: Memo<bool>,
) -> View {
    let (w1, w2, w3, w4) = (waiting.clone(), waiting.clone(), waiting.clone(), waiting);
    let label = move || {
        let n = w1();
        match (compact.get(), n) {
            (true, n) => format!("기다림 {n}"),
            (false, 0) => "나를 기다리는 일 없음".to_string(),
            (false, n) => format!("나를 기다리는 일 {n}"),
        }
    };
    let l2 = label.clone();
    let (soft, strong) = (Tone::Wait.colors().1, AMBER);
    view()
        .flex_none()
        .relative()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(ht(H_BTN_SM))
        .pl(px(8.))
        .pr(px(11.))
        .rounded_full()
        .border_1()
        .border_color(move || {
            if on.get() {
                rgba_of(strong, 0.6)
            } else if w2() > 0 {
                rgba_of(strong, 0.45)
            } else {
                rgb(LINE2)
            }
        })
        // 마우스를 올리면 아래 바탕이 한 단 진해진다. 켠 상태의 채움은 그 위의 층이라 함께 더해진다.
        .bg(rgba_of(strong, 0.))
        .hover(move |x| x.bg(rgba_of(strong, 0.06)))
        .active(|x| x.scale(0.98))
        .eased()
        .cursor_pointer()
        .role(AccessibilityRole::Switch)
        .label(move || SharedString::from(l2()))
        .accessibility_state(move || AccessibilityState {
            checked: Some(if on.get() {
                nsh_core::Checked::True
            } else {
                nsh_core::Checked::False
            }),
            ..AccessibilityState::default()
        })
        .test_id("only-waiting")
        .on_press(move || on.update(|w| *w = !*w))
        .child(
            view()
                .absolute()
                .inset(px(0.))
                .rounded_full()
                .bg(rgba_of(strong, 0.16))
                .pointer_events(PointerEvents::None)
                .opacity(move || if on.get() { 1f32 } else { 0. })
                .eased_ms(MS_STATE),
        )
        // 앞 표시: 꺼지면 작은 점, 켜면 체크. 같은 자리에서 겹쳐 넘어간다.
        .child(
            view()
                .relative()
                .flex_none()
                .w(px(14.))
                .h(px(14.))
                .items_center()
                .justify_center()
                .child(
                    view()
                        .w(px(6.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(move || if w3() > 0 { rgb(strong) } else { rgb(FAINT) })
                        .opacity(move || if on.get() { 0f32 } else { 1. })
                        .scale(move || if on.get() { 0.4f32 } else { 1. })
                        .eased_ms(MS_STATE),
                )
                .child(
                    icon(Icon::Check, 14., soft)
                        .absolute()
                        .inset(px(0.))
                        .opacity(move || if on.get() { 1f32 } else { 0. })
                        .scale(move || if on.get() { 1f32 } else { 0.6 })
                        .eased_ms(MS_STATE),
                ),
        )
        .child(
            text(label)
                .text_size(fs(FS_SUB))
                .font_weight(W_MEDIUM)
                .text_color(move || {
                    if on.get() {
                        rgb(soft)
                    } else if w4() > 0 {
                        rgb(strong)
                    } else {
                        rgb(FAINT)
                    }
                })
                .eased_colors(MS_STATE),
        )
}

/// 오른쪽 칸에 무엇이 열렸나.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SideKind {
    Card,
    Intake(String),
}

/// 오른쪽 칸: 카드 패널 또는 들어온 일.
///
/// 닫혀 있다가 열리면 옆에서 밀려 들어오고, 열린 채 다른 것을 고르면 틀은 그대로 두고 내용만
/// 갈아 끼운다. 열고 닫을 때 칸반 폭이 패널과 함께 움직이고, 닫힐 때 패널이 흐려진다.
fn side(b: Board) -> impl IntoElement {
    let s = b.s;
    let card_here = computed(move || {
        let sel = s.selected_card.get();
        s.snap
            .with(|x| sel.is_some_and(|p| x.card_by_path(&p).is_some()))
    });
    let kind = computed(move || match s.side.get() {
        Side::Card if card_here.get() => Some(SideKind::Card),
        Side::Intake(id) => Some(SideKind::Intake(id)),
        _ => None,
    });
    let shown = computed(move || kind.with(|k| k.is_some()));
    // 크기 부류는 따로 읽어, 창 크기가 바뀌어도 패널이 다시 밀려 들어오지 않게 한다.
    let narrow = computed(|| horizontal_size_class() == SizeClass::Compact);
    // 겹쳐 여는 시트는 칸반 폭을 바꾸지 않으므로 비켜 서는 움직임이 없다.
    if !b.sheet {
        // 열고 닫는 바로 그 그림에 패널 움직임을 건다(어디서 닫든: ×, Esc, 보내기, 보관).
        let first = Cell::new(true);
        effect(move || {
            shown.get();
            if !first.replace(false) {
                animate_panel_change();
            }
        });
    }
    let was_open = Rc::new(Cell::new(false));
    // 닫히는 동안에도 내용이 비지 않게 마지막으로 연 것을 기억한다.
    let last: Rc<RefCell<(u64, Option<SideKind>)>> = Rc::new(RefCell::new((0, None)));
    dynamic(move || {
        let narrow = narrow.get();
        if !shown.get() {
            was_open.set(false);
            return view().into_element();
        }
        let slide = !was_open.replace(true);
        let panel = view().flex_none().flex_col();
        let panel = if narrow {
            panel.absolute().inset(px(0.))
        } else if b.sheet {
            panel
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .right(px(0.))
                .w(px(SIDE_W + 40.))
                .shadow(shadow_lg())
        } else {
            panel.w(px(SIDE_W)).h(relative(1.))
        };
        let m = if slide {
            motion().entering(slide_in_x(if narrow || b.sheet { 48. } else { 16. }))
        } else {
            motion()
        };
        let last = last.clone();
        let panel = panel
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .test_id("side")
            .bind_motion(&m)
            .child(keyed(
                move || {
                    let key = (s.side_epoch.get(), kind.get());
                    let mut l = last.borrow_mut();
                    if key.1.is_some() {
                        *l = key;
                    }
                    l.clone()
                },
                move || match s.side.get_untracked() {
                    Side::Card => crate::pages::card::panel().into_element(),
                    Side::Intake(id) => {
                        crate::pages::intake::panel(id, b.now, b.busy).into_element()
                    }
                    _ => view().into_element(),
                },
            ));
        if !b.sheet || narrow {
            return panel.into_element();
        }
        // 시트: 칸반 위에 옅은 막을 깔고(누르면 닫힌다) 그 위에 패널을 띄운다.
        view()
            .absolute()
            .inset(px(0.))
            .child(
                view()
                    .test_id("sheet-scrim")
                    .absolute()
                    .inset(px(0.))
                    .bg(rgba_of(SCRIM, 0.25))
                    .bind_motion(&if slide {
                        motion().entering(opacity_in(MS_OVERLAY))
                    } else {
                        motion()
                    })
                    .on_press(move || s.close_side()),
            )
            .child(panel)
            .into_element()
    })
}

/// 칸반: 세로로 넘기는 바깥 칸 안에 가로로 넘기는 열 줄. 열은 적어도 보이는 높이만큼 늘어난다.
/// 오른쪽에 더 볼 열이 있으면 가장자리가 흐려진다.
fn kanban(b: Board) -> impl IntoElement {
    let (s, dnd) = (b.s, b.dnd);
    let stages = computed(move || vm::ordered_stages(&s.snap.get(), s.project.get().as_deref()));
    let view_h = signal(0f32);
    let view_w = signal(0f32);
    let content_w = signal(0f32);
    let off_x = signal(0f32);
    let more_right = computed(move || {
        let w = view_w.get();
        w > 0. && off_x.get() + w < content_w.get() - 2.
    });
    scroll()
        .flex_1()
        .h(relative(1.))
        .on_layout(move |r: &Bounds<Points>| view_h.set(r.size.height.0))
        .child(
            scroll()
                .horizontal()
                .on_layout(move |r: &Bounds<Points>| view_w.set(r.size.width.0))
                .on_scroll(move |e: &ScrollEvent| off_x.set(e.offset.x.0))
                .mask_linear(deg(90.), move || {
                    if more_right.get() {
                        let w = view_w.get();
                        vec![
                            ColorStop::from((black(), px((w - 40.).max(0.)))),
                            ColorStop::from((transparent_black(), px(w))),
                        ]
                    } else {
                        vec![]
                    }
                })
                .child(
                    view()
                        .element_ref(&dnd.row)
                        .flex_row()
                        .items_stretch()
                        .gap(sp(SP_3))
                        .px(sp(SP_5))
                        .py(px(ROW_PAD_Y))
                        .min_h(move || px(view_h.get()))
                        .test_id("kanban")
                        .on_layout(move |r: &Bounds<Points>| content_w.set(r.size.width.0))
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
                ),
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
            b.moved.with(|moved| {
                b.att.with(|att| {
                    let mut v: Vec<Card> = snap
                        .cards
                        .iter()
                        .filter(|c| project.as_deref().is_none_or(|p| c.project == p))
                        .filter(|c| !only || att.get(&c.path) == Some(&Attention::NeedsYou))
                        .filter(|c| s.card_visible(&c.path))
                        // 옮겼지만 스냅숏이 아직 따라오지 않은 카드는 옮긴 열에 그린다.
                        .filter_map(|c| {
                            let at = moved.get(&c.path).map_or(c.stage.as_str(), |(st, _)| st);
                            same_stage(at, &stage).then(|| Card {
                                stage: at.to_string(),
                                ..c.clone()
                            })
                        })
                        .collect();
                    v.sort_by(|a, b| a.id.cmp(&b.id));
                    v
                })
            })
        })
    };
    animate_on_change(move || cards.with(|v| v.iter().map(|c| c.path.clone()).collect::<Vec<_>>()));
    let (st_over, st_from, st_layout, st_gone) =
        (stage.clone(), stage.clone(), stage.clone(), stage.clone());
    let target = computed(move || dnd.targets(&st_over));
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
        .gap(sp(SP_2))
        .w(px(COL_W))
        .rounded(rad(R_CARD))
        .test_id(&format!("col:{stage}"))
        .bg(move || {
            if target.get() {
                rgba_of(ACCENT, 0.08)
            } else {
                rgba_of(ACCENT, 0.)
            }
        })
        .eased_colors(MS_FAST)
        // 끌고 있는 타일이 다른 열 위로 보이게 한다.
        .z_index(move || {
            let here = dnd.drag.with(
                |d| matches!(d, Some(Drag::Card { stage, .. }) if same_stage(stage, &st_from)),
            );
            if here { 10 } else { 0 }
        })
        .on_layout(move |r: &Bounds<Points>| {
            let (x, w) = (r.origin.x.0, r.size.width.0);
            dnd.cols.update(|v| {
                v.retain(|(st, ..)| st != &st_layout);
                v.push((st_layout.clone(), x, w));
            });
        })
        .child(col_head(
            format::stage_label(&stage),
            move || cards.with(|c| c.len()),
            None,
        ))
        .child(
            col_body(false, move || target.get())
                .child(when(
                    move || cards.with(|c| c.is_empty()) && !target.get(),
                    || col_empty("비어 있습니다"),
                ))
                .child(each(
                    move || cards.get(),
                    |c: &Card| c.path.clone(),
                    move |c, _| card_tile(b, c),
                ))
                .child(when(move || target.get(), drop_slot)),
        )
}

fn card_tile(b: Board, card: ReadSignal<Card>) -> View {
    let s = b.s;
    let path = card.with_untracked(|c| c.path.clone());
    let p_sel = path.clone();
    let p_att = path.clone();
    let p_open = path.clone();
    let att = computed(move || b.att.with(|m| m.get(&p_att).copied()));
    // 얼굴은 표정이 바뀔 때만, 알약은 상태가 바뀔 때만 다시 만든다(숨 쉬는 점이 스냅숏마다
    // 처음부터 다시 돌지 않게).
    let faces = computed(move || {
        let snap = s.snap.get();
        let needs = att.get() == Some(Attention::NeedsYou);
        card.with(|c| {
            card_faces(&snap, c, needs)
                .into_iter()
                .take(3)
                .enumerate()
                .map(|(i, (look, mood))| (i, look, mood))
                .collect::<Vec<_>>()
        })
    });
    let status = computed(move || (card.with(|c| c.status.clone()), att.get()));
    let ready = after_first_paint();
    let pill_ready = Cell::new(false);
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
            .text_size(fs(FS_UI))
            .font_weight(W_MEDIUM)
            .text_color(rgb(TEXT))
            .line_height(lh(19.)),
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
            .text_size(fs(FS_SUB))
            .text_color(rgb(MUTED))
            .line_height(lh(18.))
            .number_of_lines(2)
        },
    ))
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(sp(SP_2))
            .child(each(
                move || faces.get(),
                |(i, look, mood): &(usize, vm::BotLook, vm::Mood)| (*i, look.key.clone(), *mood),
                move |f, _| {
                    let (_, look, mood) = f.get_untracked();
                    // 표정이 바뀐 얼굴은 같은 자리에서 살짝 커지며 갈아 끼워진다.
                    let m = if ready.get() {
                        motion().entering(swap_in())
                    } else {
                        motion()
                    };
                    avatar_mood(&look, mood, 22.).bind_motion(&m)
                },
            ))
            .child(dynamic(move || {
                let (st, a) = status.get();
                let p = if a == Some(Attention::Running) {
                    pill_live("일하는 중")
                } else {
                    status_pill(&st, a == Some(Attention::NeedsYou))
                };
                let m = if pill_ready.replace(true) {
                    motion().entering(swap_in())
                } else {
                    motion()
                };
                p.bind_motion(&m).into_element()
            }))
            .child(crate::projects::card_chips(s, path.clone()))
            .child(crate::team::card_chips(s, path.clone()))
            .child(view().flex_1())
            .child(rtxt(FS_MICRO, FAINT, move || {
                let now = b.now.get();
                card.with(|c| {
                    c.last
                        .as_ref()
                        .map(|l| format::ago(now, l.ts))
                        .unwrap_or_default()
                })
            })),
    );
    // 키보드 탐색(`keyboard_nav`)으로 고른 타일의 고리.
    let t = t.child(crate::insight::kb_ring(s, path.clone(), R_LG + 1.));
    let t = draggable(t, b, lifted, move || {
        card.with_untracked(|c| Drag::Card {
            path: c.path.clone(),
            stage: c.stage.clone(),
        })
    });
    lift_wrap(lifted).child(t)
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
    animate_on_change(move || items.with(|v| v.iter().map(|i| i.id.clone()).collect::<Vec<_>>()));
    let mut body = col_body(true, || false);
    if incoming {
        body = body.child(memo_input(s));
    }
    body = body
        .child(when(
            move || items.with(|v| v.is_empty()),
            move || {
                rtxt(FS_SM, FAINT, move || {
                    if !incoming {
                        "카드가 끝나 출처로 회신할 일이 생기면 여기에 옵니다."
                    } else if s.connectors.with(|c| c.is_empty()) {
                        "메모를 적거나 설정에서 Slack을 연결하면 새 일이 여기에 쌓입니다."
                    } else {
                        "새로 들어온 일이 없습니다."
                    }
                    .to_string()
                })
                .px(sp(SP_2))
                .py(sp(SP_3))
                .line_height(lh(19.))
            },
        ))
        .child(each(
            move || items.get(),
            |it: &IntakeItem| it.id.clone(),
            move |it, _| intake_tile(b, it, incoming),
        ));
    // 동기화는 커넥터(관리자 범위)를 부르므로 원격 기기에서는 숨긴다.
    let extra = incoming.then(|| when(move || s.is_admin(), move || sync_btn(s)).into_element());
    view()
        .flex_none()
        .flex_col()
        .gap(sp(SP_2))
        .w(px(COL_W))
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
            extra,
        ))
        .child(body)
}

/// 들어온 일 칸 위의 메모 입력. Enter로 일을 더한다(새 타일이 스며드는 것이 확인이다).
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
        field_frame()
            .flex_1()
            .flex_row()
            .px(sp(SP_3))
            .py(sp(SP_2))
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
                    .text_size(fs(FS_SM))
                    .text_color(rgb(TEXT))
                    .placeholder_color(rgb(FAINT))
                    .caret_color(rgb(ACCENT)),
            ),
    )
}

fn intake_tile(b: Board, it: ReadSignal<IntakeItem>, incoming: bool) -> View {
    let s = b.s;
    let id = it.with_untracked(|i| i.id.clone());
    let (id_open, id_press, id_dim) = (id.clone(), id.clone(), id.clone());
    let lifted = signal(false);
    let busy = b.busy;
    let mut t = tile(
        move || {
            s.side
                .with(|x| matches!(x, Side::Intake(i) if i == &id_open))
        },
        lifted,
    )
    .test_id(&format!("intake:{id}"))
    .label(it.with_untracked(|i| i.title.clone()))
    // 처리하는 중이면 흐려진다(단추 하나가 "…중"으로 바뀐다).
    .opacity(move || if busy.any(&id_dim) { 0.7f32 } else { 1. })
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
                    format!("{src} · 회신 대기")
                }
            })
        })
        .text_size(fs(FS_XS))
        .font_weight(W_SEMI)
        .text_color(rgb(if incoming { ACCENT_SOFT } else { AMBER }))
        .truncate(),
    )
    .child(
        text(move || it.with(|i| i.title.clone()))
            .text_size(fs(FS_UI))
            .font_weight(W_MEDIUM)
            .text_color(rgb(TEXT))
            .line_height(lh(19.))
            .number_of_lines(2),
    );
    if incoming {
        let busy_btn = move |what: Busy, idle: &'static str, doing: &'static str, kind: Btn| {
            let (i1, i2) = (id.clone(), id.clone());
            btn_busy(
                move || if busy.is(&i1, what) { doing } else { idle }.to_string(),
                kind,
                move || busy.is(&i2, what),
            )
        };
        t = t.child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    busy_btn(Busy::Ask, "맡기기", "맡기는 중…", Btn::Primary).on_press(move || {
                        it.with_untracked(|i| {
                            busy.mark(&i.id, Busy::Ask);
                            s.send(Action::AskOrchestratorTriage {
                                project: i.project.clone(),
                                id: i.id.clone(),
                            })
                        })
                    }),
                )
                .child(
                    busy_btn(Busy::Card, "카드로", "만드는 중…", Btn::Secondary).on_press(
                        move || {
                            it.with_untracked(|i| {
                                busy.mark(&i.id, Busy::Card);
                                triage_to_card(s, i)
                            })
                        },
                    ),
                )
                .child(
                    busy_btn(Busy::Archive, "보관", "보관하는 중…", Btn::Ghost).on_press(
                        move || {
                            it.with_untracked(|i| {
                                busy.mark(&i.id, Busy::Archive);
                                s.send(Action::Archive(i.id.clone()))
                            })
                        },
                    ),
                ),
        );
        t = draggable(t, b, lifted, move || {
            it.with_untracked(|i| Drag::Intake {
                id: i.id.clone(),
                title: i.title.clone(),
                brief: vm::default_brief(&i.body, &i.title),
                project: i.project.clone(),
            })
        });
    }
    lift_wrap(lifted).child(t)
}
