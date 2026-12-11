//! 대화 목록과 컴포저. 오케스트레이터 화면과 카드 패널·확인 요청이 같이 쓴다. GPUI `chat.rs`.
//!
//! 공개하는 것:
//! - [`Scope`]: 어느 대화인가(오케스트레이터 · 카드). 오케스트레이터는 가운데 정렬한 읽기 폭(740px).
//! - [`chat_view`]`(events, scope)`: 거꾸로 쌓는 가상 목록(새 말이 아래, 아래에 붙어 있는다).
//!   사람 말은 오른쪽 말풍선, 봇 말은 얼굴 + 이름 + 본문(markdown), 이어진 도구 호출은 한 줄 칩
//!   (누르면 펼친다, `AppState.open_tools`), 봇이 한 일은 행동 카드(누르면 그 카드를 연다),
//!   권한 요청·질문은 대화 안에서 바로 답한다. 봇이 일하는 동안 목록 아래 띠에서 입력 중 점이 움직인다.
//!   [`chat_view_or`]는 말이 하나도 없을 때 보일 안내를 더한다(첫 말이 떠오르며 들어온다).
//! - [`composer`]`(placeholder, focus_signal, on_send)`: 여러 줄 입력 + 보내기 단추.
//!   Enter 보내기, Shift+Enter 줄바꿈, Esc 초점 놓기. `focus_signal`이 오르면 스스로 초점을 잡는다.
//!   [`composer_with`]는 입력 글을 밖에서 쥔다(예시 칩이 글을 채운다)·작은 모양(카드 패널)을 고른다.
//! - [`md`]`(text)`: 대화 글 크기·색의 markdown 본문.
//! - [`action_card`]`(a)`: 행동 카드 하나.
//!
//! 움직임: 처음 보인 칸은 그대로, 그 뒤에 생긴 칸만 떠오른다. 한 번에 여러 칸이 오면(사람 말 +
//! 시스템 줄, 카드 다섯 장) 모두 떠오르고 위에서부터 30ms씩 늦게 시작한다. 봇 묶음은 말이 늘어도
//! 다시 그리지 않고 새 말만 떠오른다.
//!
//! 입력기(IME) 우회: Linux·Windows에서 `on_change`는 확정된 글만 싣고, 조합 중에 앱이 값을
//! 넣으면 그 값이 조합을 덮는다. 그래서 조합 중에 보내기 단추를 누르면 조합하던 음절이
//! 사라진다. 여기서는 조합 중이면 먼저 `commit_composition()`으로 조합을 끝내고, 확정된 글이
//! `on_change`로 들어온 뒤(조합 끝 알림) 보낸다. 알림이 오지 않으면 잠시 뒤 있는 글로 보낸다.

use crate::parts::rgb;
use crate::parts::*;
use crate::state::{CardTab, now_ms, st};
use jc_client_core::board::{BoardSnapshot, EventRow, Instance};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_base::{TextViewClasses, text_view};
use nsh_core::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// 어느 대화인가.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// 프로젝트 slug.
    Orchestrator(String),
    /// 카드 경로(`work/p/c`).
    Card(String),
}

impl Scope {
    /// 가운데 정렬한 읽기 폭으로 그리는가.
    fn wide(&self) -> bool {
        matches!(self, Scope::Orchestrator(_))
    }

    /// 이 대화에서 일하는 봇인가(입력 중 점).
    fn busy_here(&self, i: &Instance) -> bool {
        if i.state != "busy" && i.state != "starting" {
            return false;
        }
        match self {
            Scope::Card(c) => i.card.as_deref() == Some(c.as_str()),
            Scope::Orchestrator(p) => i.role == "orchestrator" && &i.project == p,
        }
    }
}

/// 이 대화에서 일하는 봇. 목록 밖, 목록 바로 아래 띠에 보인다(답이 오며 사라질 때 목록이 튀지 않게).
#[derive(Debug, Clone, PartialEq)]
struct Busy {
    id: String,
    bot: String,
    starting: bool,
}

/// 칸이 처음 생긴 이벤트 번호.
fn row_seq(r: &vm::ChatRow) -> u64 {
    match r {
        vm::ChatRow::Human { seq, .. } | vm::ChatRow::System { seq, .. } => *seq,
        vm::ChatRow::Action(a) => a.seq,
        vm::ChatRow::Bot { entries, ts, .. } => entries.iter().find_map(entry_seq).unwrap_or(*ts),
    }
}

/// 목록 키. 같은 봇 묶음은 말이 늘어도 키가 같다.
fn row_key(r: &vm::ChatRow) -> String {
    match r {
        vm::ChatRow::Human { seq, .. } => format!("h{seq}"),
        vm::ChatRow::System { seq, .. } => format!("s{seq}"),
        vm::ChatRow::Action(a) => format!("a{}", a.seq),
        vm::ChatRow::Bot { .. } => format!("b{}", row_seq(r)),
    }
}

fn entry_seq(e: &vm::ChatEntry) -> Option<u64> {
    match e {
        vm::ChatEntry::Text { seq, .. } | vm::ChatEntry::Notice { seq, .. } => Some(*seq),
        vm::ChatEntry::Tools { first_seq, .. } => Some(*first_seq),
        vm::ChatEntry::Action(a) => Some(a.seq),
        vm::ChatEntry::TurnEnd { .. } => None,
    }
}

/// 봇 묶음 안 줄마다 키를 붙인다: 이벤트 번호, 턴 끝은 바로 앞 줄 번호 뒤에 `e`와 차례.
fn keyed_entries(entries: &[vm::ChatEntry]) -> Vec<(String, vm::ChatEntry)> {
    let (mut last, mut ends) = (0u64, 0usize);
    entries
        .iter()
        .map(|e| {
            let key = match entry_seq(e) {
                Some(q) => {
                    (last, ends) = (q, 0);
                    q.to_string()
                }
                None => {
                    ends += 1;
                    format!("{last}e{ends}")
                }
            };
            (key, e.clone())
        })
        .collect()
}

/// 대화 칸을 그릴 때 함께 쓰는 것.
#[derive(Clone, Copy)]
struct Ctx {
    /// 지금 시각(30초마다 오른다: "3분 전" 같은 글이 따라 바뀐다).
    clock: Signal<u64>,
    events: Memo<Arc<Vec<EventRow>>>,
}

impl Ctx {
    fn event(&self, seq: u64) -> Option<EventRow> {
        self.events
            .with_untracked(|v| v.iter().find(|e| e.seq == seq).cloned())
    }

    fn ago(&self, ts: u64) -> impl Fn() -> String + Clone + 'static {
        let clock = self.clock;
        move || format::ago(clock.get(), ts)
    }
}

/// 떠오르는 칸이 `delay_ms` 늦게 시작한다(한 번에 온 칸들이 위에서부터 차례로).
fn rise_after(delay_ms: f32) -> MotionSpec {
    rise_in().timing(|t| t.delay(delay_ms))
}

/// 칸이 새로 생겨 떠오를 것이면 늦게 시작할 시간(ms), 아니면 `None`.
type Fresh = Rc<dyn Fn(&vm::ChatRow) -> Option<f32>>;

/// `i`번 칸(0이 가장 새 칸)의 바로 앞(더 오래된) 칸, 그 칸, 바로 뒤(더 새) 칸.
fn neighbors(
    v: &[vm::ChatRow],
    i: usize,
) -> (
    Option<&vm::ChatRow>,
    Option<&vm::ChatRow>,
    Option<&vm::ChatRow>,
) {
    let idx = v.len().wrapping_sub(1 + i);
    (
        idx.checked_sub(1).and_then(|p| v.get(p)),
        v.get(idx),
        idx.checked_add(1).and_then(|n| v.get(n)),
    )
}

/// 같은 사람이 이어 말한 칸 사이(이보다 가까우면 앞 칸의 "언제"를 숨긴다).
const SAME_RUN_MS: u64 = 2 * 60 * 1000;

/// 칸 사이 간격. 이어진 행동 카드끼리는 한 묶음으로 보이게 좁다.
const ROW_GAP: f32 = 18.;
const ACTION_GAP: f32 = 6.;

/// 대화 본문: 거꾸로 쌓는 가상 목록(0번이 가장 새 칸, 아래에 붙어 있는다).
/// `events`는 구독하며 읽는다(`AppState::orch_events`·`card_events`).
pub fn chat_view(
    events: impl Fn() -> Vec<EventRow> + Clone + 'static,
    scope: Scope,
) -> impl IntoElement {
    thread(events, scope, None)
}

/// [`chat_view`]에 빈 대화 안내를 더한다. 말이 하나도 없으면 `empty()`가 보이고, 첫 말이 오면
/// 안내는 흐려져 사라지고 그 말은 떠오르며 들어온다(목록을 미리 만들어 두므로).
pub fn chat_view_or(
    events: impl Fn() -> Vec<EventRow> + Clone + 'static,
    scope: Scope,
    empty: impl Fn() -> View + 'static,
) -> impl IntoElement {
    thread(events, scope, Some(Rc::new(empty)))
}

fn thread(
    events: impl Fn() -> Vec<EventRow> + Clone + 'static,
    scope: Scope,
    empty: Option<Rc<dyn Fn() -> View>>,
) -> View {
    let s = st();
    let clock = signal(now_ms());
    set_interval(Duration::from_secs(30), move || clock.set(now_ms()));
    let evs = computed(move || Arc::new(events()));
    let items = computed(move || {
        let ev = evs.get();
        let map = s.snap.with(|snap| vm::bot_map(&ev, &snap.instances));
        vm::chat_rows(&ev, &map)
    });
    let busy_scope = scope.clone();
    let busy = computed(move || {
        s.snap.with(|snap| {
            snap.instances
                .iter()
                .filter(|i| busy_scope.busy_here(i))
                .map(|i| Busy {
                    id: i.id.clone(),
                    bot: i.bot.clone(),
                    starting: i.state == "starting",
                })
                .collect::<Vec<_>>()
        })
    });

    // 처음 보인 칸들은 그대로, 그 뒤에 생긴 칸만 떠오른다. 새 칸이 들어올 때마다 목록 쪽에서
    // 한 번 물마루(`top`)를 올리고, 그 전 물마루(`prev_top`)보다 새 칸이면 떠오른다.
    // (칸마다 올리면 한 번에 온 여러 칸 중 먼저 그려진 칸만 떠오른다.)
    let max_seq = move || items.with(|v| v.iter().map(row_seq).max().unwrap_or(0));
    let start = untracked(max_seq);
    let top = signal(start);
    let prev_top = signal(start);
    effect(move || {
        let m = max_seq();
        let t = top.get_untracked();
        if m > t {
            prev_top.set(t);
            top.set(m);
        }
    });
    // 이미 떠오른 칸(스크롤해 다시 보여도 또 떠오르지 않게).
    let risen: Rc<RefCell<HashSet<String>>> = Rc::default();
    let fresh: Fresh = Rc::new(move |r| {
        let (q, prev) = (row_seq(r), prev_top.get_untracked());
        if q <= prev || !risen.borrow_mut().insert(row_key(r)) {
            return None;
        }
        // 같은 때 온 칸 가운데 몇 번째인가(위에서부터, 넷째부터는 같이).
        let rank =
            items.with_untracked(|v| v.iter().map(row_seq).filter(|&x| x > prev && x < q).count());
        Some(rank.min(3) as f32 * 30.)
    });

    let wide = scope.wide();
    let cx = Ctx { clock, events: evs };
    let at = move |i: usize| items.with(|v| v.get(v.len().wrapping_sub(1 + i)).cloned());
    // 말을 보내면 위로 올려 읽던 중이어도 맨 아래(방금 보낸 말)로 내려간다.
    let lref = element_ref();
    let sent = s.chat_to_end;
    let seen = signal(untracked(|| sent.get()));
    effect(move || {
        let n = sent.get();
        if n != seen.get_untracked() {
            seen.set(n);
            lref.scroll_to_end(true);
        }
    });

    let rows = list(
        move || items.with(|v| v.len()),
        move |pos| {
            let item = computed(move || at(pos.index()));
            let key = computed(move || item.with(|it| it.as_ref().map(row_key)));
            let first = untracked(|| item.get());
            let m = match first.as_ref().and_then(|r| fresh(r)) {
                Some(d) => motion().entering(rise_after(d)),
                None => motion(),
            };
            // 칸이 다른 줄을 보이게 되었을 때(재활용)도 새 칸이면 떠오른다.
            let last_key = RefCell::new(untracked(|| key.get()));
            let fresh = fresh.clone();
            effect(move || {
                let k = key.get();
                if *last_key.borrow() == k {
                    return;
                }
                *last_key.borrow_mut() = k;
                if let Some(d) = untracked(|| item.with(|it| it.as_ref().and_then(|r| fresh(r)))) {
                    let _ = m.play(rise_after(d));
                }
            });
            // 이어진 행동 카드는 붙여서, 이어진 사람 말은 마지막 칸에만 "언제".
            let gap = computed(move || {
                items.with(|v| match neighbors(v, pos.index()) {
                    (Some(vm::ChatRow::Action(_)), Some(vm::ChatRow::Action(_)), _) => ACTION_GAP,
                    _ => ROW_GAP,
                })
            });
            let show_time = computed(move || {
                items.with(|v| match neighbors(v, pos.index()) {
                    (
                        _,
                        Some(vm::ChatRow::Human { ts, .. }),
                        Some(vm::ChatRow::Human { ts: next, .. }),
                    ) => next.saturating_sub(*ts) >= SAME_RUN_MS,
                    _ => true,
                })
            });
            let mut body = view().flex_col().flex_1().min_w(px(0.));
            if wide {
                // 오케스트레이터: 가운데 정렬한 읽기 폭.
                body = body.max_w(px(READ_W));
            }
            let body = body
                .px(px(if wide { 24. } else { 20. }))
                .pt(move || px(gap.get()))
                .child(view().flex_col().bind_motion(&m).child(dynamic(move || {
                    key.get();
                    untracked(|| row_view(item, &cx, show_time))
                })));
            view().flex_row().justify_center().child(body)
        },
    )
    .inverted()
    .element_ref(&lref)
    .keys(move || items.with(|v| v.iter().rev().map(row_key).collect::<Vec<_>>()))
    .estimated_item_size(px(72.))
    .content_padding_top(px(24. - ROW_GAP))
    .content_padding_bottom(px(12.))
    .flex_1()
    .min_h(px(0.));

    let mut area = view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .relative()
        .child(rows);
    if let Some(empty) = empty {
        area = area.child(presence(
            move || items.with(|v| v.is_empty()),
            opacity_in(MS_STATE),
            fade_out(),
            move || view().absolute().inset(px(0.)).flex_col().child(empty()),
        ));
    }
    // 위 가장자리: 목록이 탭 밑에서 뚝 잘리지 않고 바탕으로 흐려진다.
    let edge = if wide { BG } else { PANEL };
    area = area.child(
        view()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .right(px(0.))
            .h(px(16.))
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .bg_linear_to_b()
            .gradient_from(rgba_of(edge, 1.))
            .gradient_to(rgba_of(edge, 0.)),
    );

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(area)
        .child(busy_strip(busy, wide))
}

/// 목록 아래 띠: 이 대화에서 일하는 봇. 새로 일하기 시작하면 흐려진 데서 나타나고, 끝나면
/// 레이아웃 움직임으로 흐려지며 빠진다(목록은 그만큼 부드럽게 내려간다).
fn busy_strip(busy: Memo<Vec<Busy>>, wide: bool) -> View {
    let initial: HashSet<String> =
        busy.with_untracked(|b| b.iter().map(|b| b.id.clone()).collect());
    let first = Cell::new(true);
    effect(move || {
        busy.with(|b| b.len());
        if !first.replace(false) {
            layout_ease(MS_STATE as f32);
        }
    });
    let rows = each(
        move || busy.get(),
        |b: &Busy| b.id.clone(),
        move |b, _| {
            let animate = !b.with_untracked(|b| initial.contains(&b.id));
            busy_row(b).bind_motion(&if animate {
                motion().entering(fade_in())
            } else {
                motion()
            })
        },
    );
    let mut inner = view()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .px(px(if wide { 24. } else { 20. }));
    if wide {
        inner = inner.max_w(px(READ_W));
    }
    view()
        .flex_none()
        .flex_row()
        .justify_center()
        .child(inner.child(rows))
}

/// 한 칸: 칸 종류는 키마다 한 번 정한다. 봇 묶음은 그 안에서 새 말만 더한다.
fn row_view(item: Memo<Option<vm::ChatRow>>, cx: &Ctx, show_time: Memo<bool>) -> AnyElement {
    match item.get_untracked() {
        None => view().into_element(),
        Some(vm::ChatRow::Human { ts, text: t, .. }) => {
            human_row(t, cx.ago(ts), show_time).into_element()
        }
        Some(vm::ChatRow::System { seq, text: t, tone }) => {
            let ts = cx.event(seq).map(|e| e.ts);
            system_row(t, tone, ts.map(|ts| cx.ago(ts))).into_element()
        }
        Some(vm::ChatRow::Action(a)) => view().pl(px(42.)).child(action_card(a)).into_element(),
        Some(vm::ChatRow::Bot {
            instance, bot, ts, ..
        }) => bot_row(item, &instance, &bot, ts, cx).into_element(),
    }
}

/// 사람 말: 오른쪽 말풍선 + 언제(이어 말한 칸들은 마지막 칸에만).
fn human_row(t: String, ago: impl Fn() -> String + Clone + 'static, show_time: Memo<bool>) -> View {
    view()
        .flex_col()
        .items_end()
        .gap(px(4.))
        .child(
            view()
                .max_w(relative(0.78))
                .px(px(14.))
                .py(px(10.))
                .rounded(rad(R_XL))
                .rounded_br(px(4.))
                .bg(rgb(HUMAN_BUBBLE))
                .border_1()
                .border_color(rgba_of(ACCENT, 0.18))
                .child(
                    text(t)
                        .text_size(fs(FS_BODY))
                        .line_height(lh(22.))
                        .text_color(rgb(TEXT))
                        .selectable(true),
                ),
        )
        .child(when(
            move || show_time.get(),
            move || rtxt(11., FAINT, ago.clone()),
        ))
}

/// 시스템 줄: 가운데 작은 알약(점 + 글 + 언제).
fn system_row(t: String, tone: &str, ago: Option<impl Fn() -> String + 'static>) -> View {
    let dot = match tone {
        "err" => RED,
        "warn" => AMBER,
        "ok" => GREEN,
        "muted" => LINE2,
        _ => ACCENT,
    };
    let fg = if tone == "err" { RED_SOFT } else { FAINT };
    let mut pill = view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .max_w(relative(0.9))
        .px(px(12.))
        .py(px(4.))
        .rounded_full()
        .border_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_none()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(rgb(dot)),
        )
        .child(txt(FS_MICRO, fg, t).truncate().min_w(px(0.)));
    if let Some(ago) = ago {
        pill = pill.child(rtxt(FS_MICRO, fg, ago).flex_none());
    }
    view().flex_row().justify_center().child(pill)
}

/// 봇 말 묶음: 얼굴 + (이름 · 언제 · 인스턴스) + 말들. 말이 늘면 새 말만 더하고 떠오른다
/// (묶음 전체를 다시 그리면 고르던 글이 풀리고 펼친 도구가 다시 떠오른다).
fn bot_row(item: Memo<Option<vm::ChatRow>>, instance: &str, bot: &str, ts: u64, cx: &Ctx) -> View {
    let look = vm::bot_look(bot);
    let mut head = view()
        .flex_row()
        .items_baseline()
        .gap(px(8.))
        .child(txt(FS_SM, TEXT, look.name.clone()).font_weight(W_SEMI))
        .child(rtxt(FS_MICRO, FAINT, cx.ago(ts)));
    if instance.chars().count() > 2 {
        head = head.child(
            text(instance.chars().take(6).collect::<String>())
                .text_size(fs(11.))
                .text_color(rgba_of(FAINT, 0.6))
                .code_inline(11.),
        );
    }
    let mine = untracked(|| item.with(|it| it.as_ref().map(row_key)));
    let entries = computed(move || {
        item.with(|it| match it {
            Some(r @ vm::ChatRow::Bot { entries, .. }) if Some(row_key(r)) == mine => {
                keyed_entries(entries)
            }
            _ => Vec::new(),
        })
    });
    let initial: HashSet<String> =
        entries.with_untracked(|v| v.iter().map(|(k, _)| k.clone()).collect());
    let cx = *cx;
    let lines = each(
        entries,
        |(k, _): &(String, vm::ChatEntry)| k.clone(),
        move |e, _| {
            let animate = !e.with_untracked(|(k, _)| initial.contains(k));
            view()
                .flex_col()
                .min_w(px(0.))
                .bind_motion(&appear(animate))
                .child(chat_entry(e, &cx))
        },
    );
    view()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .child(avatar(&look, 30.))
        .child(
            // 이름 줄의 가운데를 얼굴의 가운데에 맞춘다.
            view()
                .flex_col()
                .gap(px(8.))
                .flex_1()
                .min_w(px(0.))
                .pt(px(5.))
                .child(head)
                .child(view().flex_col().gap(px(8.)).min_w(px(0.)).child(lines)),
        )
}

/// 일하는 봇: 일하는 얼굴 + 입력 중 점 + 한 줄.
fn busy_row(b: ReadSignal<Busy>) -> View {
    let look = vm::bot_look(&b.with_untracked(|b| b.bot.clone()));
    let name = look.name.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .pb(px(10.))
        .child(avatar_mood(&look, vm::Mood::Work, 30.))
        .child(
            view()
                .flex_none()
                .px(px(12.))
                .py(px(10.))
                .rounded(rad(R_LG))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
                .child(typing_dots()),
        )
        .child(rtxt(FS_MICRO, FAINT, move || {
            if b.with(|b| b.starting) {
                format!("{name}가 들어오는 중입니다")
            } else {
                format!("{name}가 일하는 중입니다")
            }
        }))
}

/// 봇 말 묶음 안의 한 줄. 종류는 키마다 같다(도구 묶음만 줄이 는다).
fn chat_entry(e: ReadSignal<(String, vm::ChatEntry)>, cx: &Ctx) -> AnyElement {
    match e.with_untracked(|(_, en)| en.clone()) {
        vm::ChatEntry::Text { text: t, .. } => md(t).into_element(),
        vm::ChatEntry::Action(a) => action_card(a).into_element(),
        vm::ChatEntry::Tools { first_seq, .. } => tools(first_seq, move || {
            e.with(|(_, en)| match en {
                vm::ChatEntry::Tools { lines, .. } => lines.clone(),
                _ => Vec::new(),
            })
        })
        .into_element(),
        vm::ChatEntry::TurnEnd { text: t, tone } => {
            txt(FS_XS, if tone == "err" { RED } else { FAINT }, t).into_element()
        }
        vm::ChatEntry::Notice {
            seq,
            kind,
            head,
            text: t,
            tone,
        } => notice(seq, kind, head, t, tone, cx).into_element(),
    }
}

/// 이어진 도구 호출: 접힌 칩(마지막 줄 미리보기). 누르면 펼친다. › 표시가 돌고, 펼친 목록은
/// 누른 때만 흐려진 데서 나타나며, 접을 때는 아래 대화가 부드럽게 올라온다.
fn tools(first_seq: u64, lines: impl Fn() -> Vec<String> + 'static) -> View {
    let s = st();
    let open = computed(move || s.open_tools.with(|o| o.contains(&first_seq)));
    let lines = computed(lines);
    let label = move || format!("도구 {}개 사용", lines.with(|l| l.len()));
    // 사용자가 눌러 펼쳤는가(다시 그려진 칸에서 펼친 목록이 또 나타나지 않게).
    let pressed = Rc::new(Cell::new(false));
    let p = pressed.clone();
    let chip = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .max_w(relative(1.))
        .h(px(26.))
        .pl(px(6.))
        .pr(px(10.))
        .rounded(rad(R_MD))
        .border_1()
        .border_color(rgb(LINE))
        .cursor_pointer()
        .hover(|x| x.bg(rgb(SURF)).border_color(rgb(LINE2)))
        .active(|x| x.bg(rgb(RAISED)))
        .eased()
        .role(AccessibilityRole::Button)
        .label(move || SharedString::from(label()))
        .accessibility_state(move || AccessibilityState {
            expanded: Some(open.get()),
            ..AccessibilityState::default()
        })
        .on_press(move || {
            p.set(true);
            layout_ease(MS_STATE as f32);
            s.open_tools.update(|o| {
                if !o.remove(&first_seq) {
                    o.insert(first_seq);
                }
            })
        })
        .child(chevron(move || open.get()))
        .child(rtxt(FS_MICRO, MUTED, label).flex_none())
        .child(when(
            move || !open.get(),
            move || {
                rtxt(11.5, FAINT, move || {
                    lines.with(|l| l.last().cloned().unwrap_or_default())
                })
                .code(11.5)
                .truncate()
                .min_w(px(0.))
            },
        ));
    view()
        .flex_col()
        .items_start()
        .gap(px(4.))
        .child(chip)
        .child(when(
            move || open.get(),
            move || {
                let m = if pressed.replace(false) {
                    motion().entering(fade_in())
                } else {
                    motion()
                };
                view()
                    .self_stretch()
                    .flex_col()
                    .p(px(10.))
                    .rounded(rad(R_INPUT))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .bind_motion(&m)
                    .child(dynamic(move || {
                        let mut col = view().flex_col().gap(px(2.));
                        for l in lines.get() {
                            col =
                                col.child(txt(11.5, MUTED, format!("› {l}")).code(11.5).truncate());
                        }
                        col
                    }))
            },
        ))
}

/// 답을 보낸 뒤 서버가 받아 닫을 때까지 기다리는 가장 긴 시간(그 뒤에는 다시 누를 수 있다).
const ANSWER_WAIT: Duration = Duration::from_secs(4);

/// 권한 요청·질문·보고 같은 구조화 메시지. 아직 답을 기다리면 대화 안에서 바로 답한다.
/// 답을 누르면 단추가 흐려지고 "보내는 중"이 보이며(두 번 눌리지 않게), 서버가 닫으면
/// 단추 줄이 흐려지며 빠지고 바탕·테두리 색이 넘어간다.
fn notice(seq: u64, kind: String, head: String, t: String, tone: &'static str, cx: &Ctx) -> View {
    let s = st();
    let is_perm = kind == "permission.requested";
    let live = computed(move || {
        s.snap.with(|snap: &Arc<BoardSnapshot>| {
            if is_perm {
                snap.pending_permissions.iter().any(|p| p.seq == seq)
            } else {
                vm::open_questions(snap).iter().any(|e| e.seq == seq)
            }
        })
    });
    let accent = tone_color(tone);
    let when_ts = cx.event(seq).map(|e| e.ts);
    let ago = when_ts.map(|ts| cx.ago(ts));
    let asks = kind == "msg.ask";
    let ev = cx.event(seq);
    // 답을 보냈고 아직 서버가 닫지 않았다.
    let sent = signal(false);
    let answer = move |act: Box<dyn Fn()>| {
        if sent.get_untracked() {
            return;
        }
        sent.set(true);
        act();
        set_timeout(ANSWER_WAIT, move || {
            sent.try_set(false);
        });
    };
    // 처리되어 단추 줄이 빠지면 카드가 부드럽게 줄어든다.
    let was_live = live.get_untracked();
    {
        let first = Cell::new(true);
        effect(move || {
            let on = live.get();
            if !first.replace(false) && !on {
                layout_ease(MS_ENTER as f32);
            }
        });
    }

    let mut head_row = view()
        .flex_row()
        .gap(px(8.))
        .child(txt(FS_XS, accent, head).font_weight(W_SEMI));
    if let Some(ago) = ago {
        head_row = head_row.child(rtxt(FS_XS, FAINT, ago));
    }
    head_row = head_row.child(when(
        move || !live.get() && (is_perm || asks),
        move || {
            view()
                .bind_motion(&appear_soft(was_live))
                .child(txt(FS_XS, FAINT, "· 처리됨"))
        },
    ));

    let body: AnyElement = if is_perm {
        view()
            .px(px(12.))
            .py(px(8.))
            .rounded(rad(R_INPUT))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(txt(FS_MICRO, TEXT, t).code(FS_MICRO).selectable(true))
            .into_element()
    } else {
        md(t).into_element()
    };

    let dim = move || if sent.get() { 0.5f32 } else { 1. };
    let pending = move || {
        when(
            move || sent.get(),
            || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .bind_motion(&motion().entering(fade_in()))
                    .child(live_dot(MUTED, 6.))
                    .child(txt(FS_XS, FAINT, "보내는 중"))
            },
        )
    };
    let answers = when(
        move || live.get(),
        move || {
            if is_perm {
                return view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        btn_sm("승인", Btn::Ok)
                            .disabled(move || sent.get())
                            .opacity(dim)
                            .on_press(move || {
                                answer(Box::new(move || {
                                    s.send(Action::ResolvePermission { seq, allow: true })
                                }))
                            }),
                    )
                    .child(
                        btn_sm("거절", Btn::No)
                            .disabled(move || sent.get())
                            .opacity(dim)
                            .on_press(move || {
                                answer(Box::new(move || {
                                    s.send(Action::ResolvePermission { seq, allow: false })
                                }))
                            }),
                    )
                    .child(pending());
            }
            let Some(e) = ev.clone().filter(|_| asks) else {
                return view();
            };
            let mut col = view().flex_col().gap(px(10.));
            let opts = vm::ask_options(&e);
            if !opts.is_empty() {
                let mut row = view().flex_row().flex_wrap().items_center().gap(px(8.));
                for o in opts {
                    let e = e.clone();
                    let label = o.clone();
                    row = row.child(
                        btn_sm(o, Btn::Secondary)
                            .disabled(move || sent.get())
                            .opacity(dim)
                            .on_press(move || {
                                let (e, label) = (e.clone(), label.clone());
                                answer(Box::new(move || s.answer(&e, label.clone())))
                            }),
                    );
                }
                col = col.child(row.child(pending()));
            }
            col.child(txt(11.5, FAINT, "아래 칸에 적어 답할 수도 있습니다"))
        },
    );

    view()
        .flex_col()
        .gap(px(10.))
        .max_w(px(560.))
        .px(px(14.))
        .py(px(12.))
        .rounded(rad(R_LG))
        .bg(move || {
            if live.get() && tone == "warn" {
                rgb(AMBER_TINT)
            } else {
                rgb(SURF)
            }
        })
        .border_1()
        .border_color(move || rgba_of(accent, if live.get() { 0.35 } else { 0.2 }))
        .eased_colors(200)
        .child(head_row)
        .child(body)
        .child(answers)
}

/// 상태가 바뀌어 새로 생긴 것만 [`fade_in`]으로 나타난다(`animate`가 거짓이면 그대로).
fn appear_soft(animate: bool) -> Motion {
    if animate {
        motion().entering(fade_in())
    } else {
        motion()
    }
}

/// 행동 아이콘 칸(30px 둥근 사각형 + 선 아이콘).
fn icon_box(kind: Icon, color: u32) -> View {
    view()
        .flex_none()
        .w(px(30.))
        .h(px(30.))
        .rounded(rad(R_MD))
        .items_center()
        .justify_center()
        .bg(rgba_of(color, 0.14))
        .child(icon(kind, 16., color))
}

/// 행동 카드: 아이콘 + 한 일 + 카드 제목 + ›. 누르면 그 카드를 대화 탭으로 연다.
/// 올리면 면이 밝아지고 ›가 살짝 오른쪽으로 간다.
pub fn action_card(a: vm::ChatAction) -> View {
    let s = st();
    let (kind, color) = match a.icon {
        "bot" => (Icon::Bot, TEAL),
        "stage" => (Icon::ArrowRight, BLUE),
        "intake" => (Icon::Inbox, AMBER),
        _ => (Icon::Board, ACCENT),
    };
    let card = a.card.clone();
    let has_card = card.is_some();
    let (c1, c2) = (card.clone(), card.clone());
    let (title0, verb) = (a.title.clone(), a.verb.clone());
    let title = move || {
        let snap = s.snap.get();
        c1.as_deref()
            .and_then(|c| snap.card_by_path(c))
            .map(|c| c.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                if title0.is_empty() {
                    c1.as_deref()
                        .and_then(|c| c.rsplit('/').next())
                        .unwrap_or("")
                        .to_string()
                } else {
                    title0.clone()
                }
            })
    };
    let sub = move || {
        let snap = s.snap.get();
        match c2
            .as_deref()
            .and_then(|c| snap.card_by_path(c))
            .map(|c| format::stage_label(&c.stage))
        {
            Some(st) => format!("{verb} · {st}"),
            None => verb.clone(),
        }
    };
    let mut v = view()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .max_w(px(540.))
        .px(px(12.))
        .py(px(10.))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(icon_box(kind, color))
        .child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .child(rtxt(FS_XS, FAINT, sub))
                .child(rtxt(FS_UI, TEXT, title).font_weight(W_MEDIUM).truncate()),
        );
    if has_card {
        v = v
            .group()
            .cursor_pointer()
            .hover(|x| x.border_color(rgb(LINE2)).bg(rgb(RAISED)))
            .active(|x| x.bg(rgb(HOVER)))
            .eased()
            .role(AccessibilityRole::Button)
            .on_press(move || {
                if let Some(c) = card.clone() {
                    s.card_tab.set(CardTab::Thread);
                    s.open_card(c);
                }
            })
            .child(
                icon(Icon::ChevronRight, 16., FAINT)
                    .group_hover(|x| x.translate_x(px(2.)))
                    .eased(),
            );
    }
    v
}

/// 대화 글 크기·색으로 그린 markdown 본문.
pub fn md(text: impl Into<SharedString>) -> impl IntoElement {
    view().flex_col().min_w(px(0.)).child(
        text_view()
            .markdown(Some(text.into()))
            .selectable(true)
            .classes(md_classes()),
    )
}

/// markdown 부분별 모양(지금 테마의 대화 색, 글자 크기·코드 글꼴·줄 간격 설정).
fn md_classes() -> TextViewClasses {
    use jc_client_core::look::{self, MonoFont};
    let c = |s: String| Some(SharedString::from(s));
    // 글자 크기 설정을 따른 크기(px, 0.1 단위).
    let n = |v: f32| (look::text_px(v) * 10.).round() / 10.;
    let code_n = |v: f32| (look::code_px(v) * 10.).round() / 10.;
    // 코드 글꼴을 골랐을 때만 코드 글꼴 클래스를 단다(기본이면 nsh의 고정폭 글꼴 그대로).
    let mono = look::current().mono;
    let code_font = if mono == MonoFont::Default {
        String::new()
    } else {
        let fam: String = mono
            .family()
            .chars()
            .filter(|c| !matches!(c, '"' | '\'' | '[' | ']'))
            .map(|c| if c == ' ' { '_' } else { c })
            .collect();
        format!(" font-[family-name:{fam}]")
    };
    TextViewClasses {
        root: c(format!(
            "text-[{}px] leading-[{}px] text-[{}]",
            n(FS_BODY),
            look::line_px(23.),
            hex(BODY)
        )),
        paragraph: c(format!("text-[{}]", hex(BODY))),
        heading: c(format!("font-semibold text-[{}] pt-1", hex(TEXT))),
        heading1: c(format!("text-[{}px]", n(17.))),
        heading2: c(format!("text-[{}px]", n(15.5))),
        heading3: c(format!("text-[{}px]", n(14.5))),
        strong: c(format!("font-semibold text-[{}]", hex(TEXT))),
        list_marker: c(format!("text-[{}]", hex(FAINT))),
        blockquote: c(format!("text-[{}] border-[{}]", hex(MUTED), hex(LINE2))),
        code: c(format!(
            "text-[{}px] text-[{}] bg-[{}] rounded-[4px]{code_font}",
            code_n(12.5),
            hex(TEXT),
            hex(RAISED)
        )),
        code_block: c(format!(
            "bg-[{}] border border-[{}] rounded-[10px]",
            hex(BG),
            hex(LINE)
        )),
        code_block_code: c(format!(
            "text-[{}px] text-[{}]{code_font}",
            code_n(12.),
            hex(TEXT)
        )),
        link: c(format!("text-[{}]", hex(ACCENT_SOFT))),
        rule: c(format!("bg-[{}]", hex(LINE))),
        ..Default::default()
    }
}

// ---------- 컴포저 ----------

thread_local! {
    /// 초점 요청 시그널마다 이미 받아 쓴 값. 요청 하나는 컴포저 하나가 한 번만 받는다
    /// (화면을 옮기며 오른 요청은 새로 뜬 화면의 컴포저가 받는다).
    static FOCUS_TAKEN: RefCell<Vec<(Signal<u64>, u64)>> = const { RefCell::new(Vec::new()) };
}

/// `sig`의 `n`번째 요청을 아직 아무도 받지 않았으면 받고 true.
fn take_focus(sig: Signal<u64>, n: u64) -> bool {
    FOCUS_TAKEN.with_borrow_mut(|v| match v.iter_mut().find(|(s, _)| *s == sig) {
        Some((_, seen)) if *seen >= n => false,
        Some((_, seen)) => {
            *seen = n;
            true
        }
        None => {
            v.push((sig, n));
            n > 0
        }
    })
}

/// 입력 상자: 둥근 상자 안에 여러 줄 입력과 보내기 단추. 초점이 있으면 강조색 고리.
pub fn composer(
    placeholder: impl IntoReactive<String>,
    focus_signal: Signal<u64>,
    on_send: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    composer_with(
        signal(String::new()),
        placeholder,
        focus_signal,
        false,
        on_send,
    )
}

/// [`composer`]에 입력 글 시그널(`draft`)을 밖에서 준다. `compact`면 카드 패널의 작은 모양.
pub fn composer_with(
    draft: Signal<String>,
    placeholder: impl IntoReactive<String>,
    focus_signal: Signal<u64>,
    compact: bool,
    on_send: impl Fn(String) + Clone + 'static,
) -> View {
    composer_full(draft, placeholder, focus_signal, compact, None, on_send)
}

/// 컴포저에 더 붙는 것(파일 첨부, `attachments`). 없으면 컴포저는 예전 모양 그대로다.
pub struct ComposerExtra {
    /// 입력칸 왼쪽(첨부 단추).
    pub leading: AnyElement,
    /// 입력 상자 위(붙인 파일 줄).
    pub top: AnyElement,
    /// 글이 비어도 보낼 것이 있는가(다 올린 첨부).
    pub ready: Rc<dyn Fn() -> bool>,
    /// 지금은 보내지 않는다(올리는 중). 참이면 글을 남긴 채 보내지 않는다.
    pub hold: Rc<dyn Fn() -> bool>,
    /// 파일을 끌어다 놓았다(데스크톱).
    pub on_drop: Rc<dyn Fn(&FileDropEvent)>,
}

/// [`composer_with`]에 `extra`(첨부 단추·줄·끌어다 놓기)를 더한 것.
pub fn composer_full(
    draft: Signal<String>,
    placeholder: impl IntoReactive<String>,
    focus_signal: Signal<u64>,
    compact: bool,
    extra: Option<ComposerExtra>,
    on_send: impl Fn(String) + Clone + 'static,
) -> View {
    let field = element_ref();
    // 입력기가 조합 중인가, 조합이 끝나면 보낼 것인가.
    let composing = signal(false);
    let send_after = signal(false);
    let ready = extra.as_ref().map(|x| x.ready.clone());
    let hold = extra.as_ref().map(|x| x.hold.clone());
    // 메모라서 복사된다(보내기 단추의 여러 곳이 읽는다).
    let extra_ready = computed(move || ready.as_ref().is_some_and(|r| r()));
    let has_extra = move || extra_ready.get();

    let send = {
        move || {
            let t = draft.get_untracked();
            if t.trim().is_empty() && !has_extra() {
                return;
            }
            if hold.as_ref().is_some_and(|h| h()) {
                return;
            }
            on_send(t.trim().to_string());
            draft.set(String::new());
            // 끝나지 않은 조합이 빈 값에 붙들려 다음 말에 섞이지 않게 끝낸다.
            field.commit_composition();
        }
    };
    let press_send = {
        let send = send.clone();
        move || {
            if composing.get_untracked() {
                // 조합 중: 조합을 먼저 확정하고, 그 글이 들어온 뒤(on_composition_change) 보낸다.
                send_after.set(true);
                field.commit_composition();
                let send = send.clone();
                set_timeout(Duration::from_millis(150), move || {
                    if send_after.get_untracked() {
                        send_after.set(false);
                        send();
                    }
                });
            } else {
                send();
            }
        }
    };
    let on_composition = {
        let send = send.clone();
        move |c: &Composition| {
            composing.set(c.composing);
            if !c.composing && send_after.get_untracked() {
                send_after.set(false);
                send();
            }
        }
    };
    let submit = {
        let send = send.clone();
        move |t: &str| {
            draft.set(t.to_string());
            send();
        }
    };

    // 화면이 옮겨지며 이미 오른 요청은 뜨자마자 받고, 그 뒤로는 오를 때마다 초점을 잡는다.
    let fresh = take_focus(focus_signal, focus_signal.get_untracked());
    if fresh {
        // auto_focus는 화면이 처음 열릴 때만 듣는 플랫폼이 있다(데스크톱). 그려진 뒤 직접 잡는다.
        nsh_core::element::after_render(move || field.focus());
    }
    effect(move || {
        let n = focus_signal.get();
        if take_focus(focus_signal, n) {
            field.focus();
        }
    });

    let (pl, py_in, size, btn_size, btn_r) = if compact {
        (14., 6., FS_SM, 32., 9.)
    } else {
        (16., 8., FS_BODY, 36., 10.)
    };
    let empty = move || draft.with(|d| d.trim().is_empty()) && !has_extra();

    let input = nsh_base::input()
        .element_ref(&field)
        .test_id("composer")
        .multiline(true)
        .submit_behavior(SubmitBehavior::Submit)
        .return_key_type(ReturnKeyType::Send)
        .auto_focus(fresh)
        .placeholder(placeholder)
        .value(draft)
        .on_change(move |t: &str| draft.set(t.to_string()))
        .on_submit(submit)
        .on_composition_change(on_composition)
        .on_key_press(move |k: &str| {
            if k == "Escape" && !composing.get_untracked() {
                field.blur();
            }
        })
        .flex_1()
        .min_w(px(0.))
        .max_h(px(160.))
        .py(px(py_in))
        .text_size(fs(size))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT));

    // 보내기 단추: 글이 있으면 강조색으로 넘어가고(화살표도 함께), 올리면 살짝 밝아지고, 누르면 눌린다.
    let arrow = move |color: u32, when_empty: bool| {
        icon(Icon::ArrowUp, 16., color)
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .opacity(move || if empty() == when_empty { 1f32 } else { 0. })
            .eased()
    };
    let button = view()
        .flex_none()
        .relative()
        .w(px(btn_size))
        .h(px(btn_size))
        .rounded(px(btn_r))
        .items_center()
        .justify_center()
        .bg(move || if empty() { rgb(RAISED) } else { rgb(ACCENT) })
        .group()
        .cursor_pointer()
        .active(|x| x.scale(0.94))
        .focus_visible(|x| x.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
        .eased()
        .role(AccessibilityRole::Button)
        .label("보내기")
        .on_press(press_send)
        .child(
            view()
                .absolute()
                .inset(px(0.))
                .rounded(px(btn_r))
                .bg(rgba_of(TINT, 0.))
                .group_hover(|x| x.bg(rgba_of(TINT, 0.08)))
                .pointer_events(PointerEvents::None)
                .eased(),
        )
        .child(
            view()
                .relative()
                .w(px(16.))
                .h(px(16.))
                .pointer_events(PointerEvents::None)
                .child(arrow(FAINT, true))
                .child(arrow(ON_ACCENT, false)),
        );

    let row = view()
        .flex_row()
        .items_end()
        .gap(px(8.))
        .pl(px(pl))
        .pr(px(6.))
        .py(px(6.))
        .rounded(rad(R_CARD))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE2))
        .focus_within(|x| {
            x.border_color(rgba_of(ACCENT, 0.6))
                .ring(px(3.))
                .ring_color(rgba_of(ACCENT, 0.12))
        })
        .eased_ms(MS_STATE);
    match extra {
        None => row.child(input).child(button),
        Some(x) => {
            let on_drop = x.on_drop.clone();
            view()
                .flex_col()
                .gap(px(6.))
                .on_file_drop(move |e: &FileDropEvent| on_drop(e))
                .child(x.top)
                .child(row.pl(px(6.)).child(x.leading).child(input).child(button))
        }
    }
}
