//! 대화 목록과 컴포저. 오케스트레이터 화면과 카드 패널·확인 요청이 같이 쓴다. GPUI `chat.rs`.
//!
//! 공개하는 것:
//! - [`Scope`]: 어느 대화인가(오케스트레이터 · 카드). 오케스트레이터는 가운데 정렬한 읽기 폭(740px).
//! - [`chat_view`]`(events, scope)`: 거꾸로 쌓는 가상 목록(새 말이 아래, 아래에 붙어 있는다).
//!   사람 말은 오른쪽 말풍선, 봇 말은 얼굴 + 이름 + 본문(markdown), 이어진 도구 호출은 한 줄 칩
//!   (누르면 펼친다, `AppState.open_tools`), 봇이 한 일은 행동 카드(누르면 그 카드를 연다),
//!   권한 요청·질문은 대화 안에서 바로 답한다. 봇이 일하는 동안 입력 중 점이 움직인다.
//! - [`composer`]`(placeholder, focus_signal, on_send)`: 여러 줄 입력 + 보내기 단추.
//!   Enter 보내기, Shift+Enter 줄바꿈, Esc 초점 놓기. `focus_signal`이 오르면 스스로 초점을 잡는다.
//!   [`composer_with`]는 입력 글을 밖에서 쥔다(예시 칩이 글을 채운다)·작은 모양(카드 패널)을 고른다.
//! - [`md`]`(text)`: 대화 글 크기·색의 markdown 본문.
//! - [`action_card`]`(a)`: 행동 카드 하나.
//!
//! 입력기(IME) 우회: Linux·Windows에서 `on_change`는 확정된 글만 싣고, 조합 중에 앱이 값을
//! 넣으면 그 값이 조합을 덮는다. 그래서 조합 중에 보내기 단추를 누르면 조합하던 음절이
//! 사라진다. 여기서는 조합 중이면 먼저 `commit_composition()`으로 조합을 끝내고, 확정된 글이
//! `on_change`로 들어온 뒤(조합 끝 알림) 보낸다. 알림이 오지 않으면 잠시 뒤 있는 글로 보낸다.

use crate::parts::*;
use crate::state::{CardTab, now_ms, st};
use jc_client_core::board::{BoardSnapshot, EventRow, Instance};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_base::{TextViewClasses, text_view};
use nsh_core::prelude::*;
use std::cell::RefCell;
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

/// 목록의 한 칸: 대화 칸이거나 일하는 봇.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Row(vm::ChatRow),
    Busy {
        id: String,
        bot: String,
        starting: bool,
    },
}

impl Item {
    /// 칸이 처음 생긴 이벤트(일하는 봇은 없음).
    fn seq(&self) -> Option<u64> {
        match self {
            Item::Row(vm::ChatRow::Human { seq, .. })
            | Item::Row(vm::ChatRow::System { seq, .. }) => Some(*seq),
            Item::Row(vm::ChatRow::Action(a)) => Some(a.seq),
            Item::Row(vm::ChatRow::Bot { entries, ts, .. }) => {
                Some(entries.iter().find_map(entry_seq).unwrap_or(*ts))
            }
            Item::Busy { .. } => None,
        }
    }

    /// 목록 키. 같은 봇 묶음은 말이 늘어도 키가 같다.
    fn key(&self) -> String {
        match self {
            Item::Row(vm::ChatRow::Human { seq, .. }) => format!("h{seq}"),
            Item::Row(vm::ChatRow::System { seq, .. }) => format!("s{seq}"),
            Item::Row(vm::ChatRow::Action(a)) => format!("a{}", a.seq),
            Item::Row(vm::ChatRow::Bot { .. }) => format!("b{}", self.seq().unwrap_or(0)),
            Item::Busy { id, .. } => format!("busy-{id}"),
        }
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

    fn ago(&self, ts: u64) -> impl Fn() -> String + 'static {
        let clock = self.clock;
        move || format::ago(clock.get(), ts)
    }
}

/// 대화 본문: 거꾸로 쌓는 가상 목록(0번이 가장 새 칸, 아래에 붙어 있는다).
/// `events`는 구독하며 읽는다(`AppState::orch_events`·`card_events`).
pub fn chat_view(
    events: impl Fn() -> Vec<EventRow> + Clone + 'static,
    scope: Scope,
) -> impl IntoElement {
    let s = st();
    let clock = signal(now_ms());
    set_interval(Duration::from_secs(30), move || clock.set(now_ms()));
    let evs = computed(move || Arc::new(events()));
    let busy_scope = scope.clone();
    let items = computed(move || {
        let ev = evs.get();
        let snap = s.snap.get();
        let map = vm::bot_map(&ev, &snap.instances);
        let mut v: Vec<Item> = vm::chat_rows(&ev, &map)
            .into_iter()
            .map(Item::Row)
            .collect();
        for i in snap.instances.iter().filter(|i| busy_scope.busy_here(i)) {
            v.push(Item::Busy {
                id: i.id.clone(),
                bot: i.bot.clone(),
                starting: i.state == "starting",
            });
        }
        v
    });
    // 처음 보인 칸들은 그대로, 그 뒤에 생긴 칸만 떠오르며 나타난다.
    let top = signal(untracked(|| {
        items.with(|v| v.iter().filter_map(Item::seq).max().unwrap_or(0))
    }));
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

    list(
        move || items.with(|v| v.len()),
        move |pos| {
            let item = computed(move || at(pos.index()));
            let fresh = move |it: &Option<Item>| match it.as_ref().map(Item::seq) {
                Some(Some(q)) => q > top.get_untracked(),
                Some(None) => true,
                None => false,
            };
            let first = untracked(|| item.get());
            let m = if fresh(&first) {
                if let Some(Some(q)) = first.as_ref().map(Item::seq) {
                    top.set(q);
                }
                motion().entering(rise_in())
            } else {
                motion()
            };
            // 칸이 다른 줄을 보이게 되었을 때(재활용)도 새 칸이면 떠오른다.
            let last_key = signal(first.as_ref().map(Item::key));
            effect(move || {
                let it = item.get();
                let key = it.as_ref().map(Item::key);
                if key == last_key.get_untracked() {
                    return;
                }
                last_key.set(key);
                if fresh(&it) {
                    if let Some(Some(q)) = it.as_ref().map(Item::seq) {
                        top.set(q);
                    }
                    m.play(rise_in());
                }
            });
            let mut body = view().flex_col().flex_1().min_w(px(0.));
            if wide {
                // 오케스트레이터: 가운데 정렬한 읽기 폭.
                body = body.max_w(px(740.));
            }
            let body = body
                .px(px(if wide { 24. } else { 20. }))
                .bind_motion(&m)
                .child(dynamic(move || match item.get() {
                    Some(Item::Row(r)) => chat_row(r, &cx),
                    Some(Item::Busy { bot, starting, .. }) => busy_row(&bot, starting),
                    None => view().into_element(),
                }));
            view().flex_row().justify_center().child(body)
        },
    )
    .inverted()
    .element_ref(&lref)
    .keys(move || items.with(|v| v.iter().rev().map(Item::key).collect::<Vec<_>>()))
    .estimated_item_size(px(72.))
    .row_gap(px(18.))
    .content_padding_top(px(24.))
    .content_padding_bottom(px(12.))
    .flex_1()
    .min_h(px(0.))
}

/// 새로 나타나는 칸: 살짝 아래에서 떠오르며 보인다(GPUI `parts::rise_in`).
fn rise_in() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::default())
        .timing(|mut t| {
            t.duration_ms = MS_ENTER as f32;
            t.easing = Easing::EaseOut;
            t
        })
        .values(MotionChannel::Opacity, [0., 1.])
        .values(MotionChannel::TranslateY, [6., 0.])
}

fn chat_row(row: vm::ChatRow, cx: &Ctx) -> AnyElement {
    match row {
        vm::ChatRow::Human { ts, text: t, .. } => human_row(t, cx.ago(ts)).into_element(),
        vm::ChatRow::System { seq, text: t, tone } => {
            let ts = cx.event(seq).map(|e| e.ts);
            system_row(t, tone, ts.map(|ts| cx.ago(ts))).into_element()
        }
        vm::ChatRow::Action(a) => view().pl(px(42.)).child(action_card(a)).into_element(),
        vm::ChatRow::Bot {
            instance,
            bot,
            ts,
            entries,
        } => bot_row(&instance, &bot, ts, entries, cx).into_element(),
    }
}

/// 사람 말: 오른쪽 말풍선 + 언제.
fn human_row(t: String, ago: impl Fn() -> String + 'static) -> View {
    view()
        .flex_col()
        .items_end()
        .gap(px(4.))
        .child(
            view()
                .max_w(relative(0.78))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(16.))
                .rounded_br(px(4.))
                .bg(rgb(HUMAN_BUBBLE))
                .border_1()
                .border_color(rgba_of(ACCENT, 0.3))
                .child(
                    text(t)
                        .text_size(px(FS_BODY))
                        .line_height(px(22.))
                        .text_color(rgb(TEXT))
                        .selectable(true),
                ),
        )
        .child(rtxt(11., FAINT, ago))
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
    let fg = if tone == "err" { 0xffadae } else { FAINT };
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
        .child(txt(12., fg, t).truncate().min_w(px(0.)));
    if let Some(ago) = ago {
        pill = pill.child(rtxt(12., fg, ago).flex_none());
    }
    view().flex_row().justify_center().child(pill)
}

/// 봇 말 묶음: 얼굴 + (이름 · 언제 · 인스턴스) + 말들.
fn bot_row(instance: &str, bot: &str, ts: u64, entries: Vec<vm::ChatEntry>, cx: &Ctx) -> View {
    let look = vm::bot_look(bot);
    let mut head = view()
        .flex_row()
        .items_baseline()
        .gap(px(8.))
        .child(txt(FS_SM, TEXT, look.name.clone()).font_weight(W_SEMI))
        .child(rtxt(12., FAINT, cx.ago(ts)));
    if instance.chars().count() > 2 {
        head = head.child(
            txt(11., LINE2, instance.chars().take(6).collect::<String>()).font_family(MONO_FAMILY),
        );
    }
    let mut body = view()
        .flex_col()
        .gap(px(8.))
        .flex_1()
        .min_w(px(0.))
        .child(head);
    for en in entries {
        body = body.child(chat_entry(en, cx));
    }
    view()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .child(avatar(&look, 30.))
        .child(body)
}

/// 일하는 봇: 일하는 얼굴 + 입력 중 점 + 한 줄.
fn busy_row(bot: &str, starting: bool) -> AnyElement {
    let look = vm::bot_look(bot);
    let line = if starting {
        format!("{}가 들어오는 중입니다", look.name)
    } else {
        format!("{}가 일하는 중입니다", look.name)
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .child(avatar_mood(&look, vm::Mood::Work, 30.))
        .child(typing_dots())
        .child(txt(12., FAINT, line))
        .into_element()
}

/// 입력 중 점 세 개. 차례로 밝아진다.
fn typing_dots() -> View {
    let mut row = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE));
    for i in 0..3 {
        let spec = MotionSpec::new(KeyframeTiming::default())
            .timing(|mut t| {
                t.duration_ms = 1100.;
                t.delay_ms = i as f32 * 1100. / 3.;
                t.easing = Easing::Linear;
                t.iterations = None;
                t
            })
            .values(MotionChannel::Opacity, [0.25, 1., 0.25]);
        let m = motion().entering(spec);
        row = row.child(
            view()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(rgb(MUTED))
                .bind_motion(&m),
        );
    }
    row
}

/// 봇 말 묶음 안의 한 줄.
fn chat_entry(en: vm::ChatEntry, cx: &Ctx) -> AnyElement {
    match en {
        vm::ChatEntry::Text { text: t, .. } => md(t).into_element(),
        vm::ChatEntry::Action(a) => action_card(a).into_element(),
        vm::ChatEntry::Tools { first_seq, lines } => tools(first_seq, lines).into_element(),
        vm::ChatEntry::TurnEnd { text: t, tone } => {
            txt(11.5, if tone == "err" { RED } else { FAINT }, t).into_element()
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

/// 이어진 도구 호출: 접힌 칩(마지막 줄 미리보기). 누르면 펼친다.
fn tools(first_seq: u64, lines: Vec<String>) -> View {
    let s = st();
    let open = computed(move || s.open_tools.with(|o| o.contains(&first_seq)));
    let n = lines.len();
    let last = lines.last().cloned().unwrap_or_default();
    let label = format!("도구 {n}개 사용");
    let chip = view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .max_w(relative(1.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(LINE))
        .hover(|x| x.bg(rgb(SURF)))
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .on_press(move || {
            s.open_tools.update(|o| {
                if !o.remove(&first_seq) {
                    o.insert(first_seq);
                }
            })
        })
        .child(rtxt(12., MUTED, move || {
            if open.get() { "▾" } else { "▸" }.to_string()
        }))
        .child(txt(12., MUTED, label).flex_none())
        .child(when(
            move || !open.get(),
            move || {
                txt(11.5, FAINT, last.clone())
                    .font_family(MONO_FAMILY)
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
                let mut list = view()
                    .self_stretch()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .bind_motion(&motion().entering(rise_in()));
                for l in &lines {
                    list = list.child(
                        txt(11.5, MUTED, format!("› {l}"))
                            .font_family(MONO_FAMILY)
                            .truncate(),
                    );
                }
                list
            },
        ))
}

/// 권한 요청·질문·보고 같은 구조화 메시지. 아직 답을 기다리면 대화 안에서 바로 답한다.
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

    let mut head_row = view()
        .flex_row()
        .gap(px(8.))
        .child(txt(FS_XS, accent, head).font_weight(W_SEMI));
    if let Some(ago) = ago {
        head_row = head_row.child(rtxt(FS_XS, FAINT, ago));
    }
    head_row = head_row.child(when(
        move || !live.get() && (is_perm || asks),
        || txt(FS_XS, FAINT, "· 처리됨"),
    ));

    let body: AnyElement = if is_perm {
        view()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(txt(12., TEXT, t).font_family(MONO_FAMILY).selectable(true))
            .into_element()
    } else {
        md(t).into_element()
    };

    let answers = dynamic(move || {
        if !live.get() {
            return view().into_element();
        }
        if is_perm {
            return view()
                .flex_row()
                .gap(px(8.))
                .child(
                    btn_sm("승인", Btn::Ok)
                        .on_press(move || s.send(Action::ResolvePermission { seq, allow: true })),
                )
                .child(
                    btn_sm("거절", Btn::No)
                        .on_press(move || s.send(Action::ResolvePermission { seq, allow: false })),
                )
                .into_element();
        }
        let Some(e) = ev.clone().filter(|_| asks) else {
            return view().into_element();
        };
        let mut col = view().flex_col().gap(px(10.));
        let opts = vm::ask_options(&e);
        if !opts.is_empty() {
            let mut row = view().flex_row().flex_wrap().gap(px(8.));
            for o in opts {
                let e = e.clone();
                let label = o.clone();
                row = row
                    .child(btn_sm(o, Btn::Secondary).on_press(move || s.answer(&e, label.clone())));
            }
            col = col.child(row);
        }
        col.child(txt(11.5, FAINT, "아래 칸에 적어 답할 수도 있습니다"))
            .into_element()
    });

    view()
        .flex_col()
        .gap(px(10.))
        .max_w(px(560.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(move || {
            if live.get() && tone == "warn" {
                rgb(0x1c1a14)
            } else {
                rgb(SURF)
            }
        })
        .border_1()
        .border_color(move || rgba_of(accent, if live.get() { 0.35 } else { 0.2 }))
        .child(head_row)
        .child(body)
        .child(answers)
}

/// 행동 아이콘 칸(30px 둥근 사각형 + 글자).
fn icon_box(glyph: &'static str, color: u32) -> View {
    view()
        .flex_none()
        .w(px(30.))
        .h(px(30.))
        .rounded(px(8.))
        .items_center()
        .justify_center()
        .bg(rgba_of(color, 0.16))
        .child(txt(FS_SM, color, glyph).font_weight(W_SEMI))
}

/// 행동 카드: 아이콘 + 한 일 + 카드 제목 + →. 누르면 그 카드를 대화 탭으로 연다.
pub fn action_card(a: vm::ChatAction) -> View {
    let s = st();
    let (glyph, color) = match a.icon {
        "bot" => ("W", TEAL),
        "stage" => ("›", BLUE),
        "intake" => ("↘", AMBER),
        _ => ("▤", ACCENT),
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
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(icon_box(glyph, color))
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
            .hover(|x| x.border_color(rgb(LINE2)).bg(rgb(RAISED)))
            .role(AccessibilityRole::Button)
            .on_press(move || {
                if let Some(c) = card.clone() {
                    s.card_tab.set(CardTab::Thread);
                    s.open_card(c);
                }
            })
            .child(txt(FS_BODY, FAINT, "→"));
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

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

/// markdown 부분별 모양(테마와 상관없이 어두운 대화 색).
fn md_classes() -> TextViewClasses {
    let c = |s: String| Some(SharedString::from(s));
    TextViewClasses {
        root: c(format!(
            "text-[{}px] leading-[23px] text-[{}]",
            FS_BODY,
            hex(BODY)
        )),
        paragraph: c(format!("text-[{}]", hex(BODY))),
        heading: c(format!("font-semibold text-[{}] pt-1", hex(TEXT))),
        heading1: c("text-[17px]".into()),
        heading2: c("text-[15.5px]".into()),
        heading3: c("text-[14.5px]".into()),
        strong: c(format!("font-semibold text-[{}]", hex(TEXT))),
        list_marker: c(format!("text-[{}]", hex(FAINT))),
        blockquote: c(format!("text-[{}] border-[{}]", hex(MUTED), hex(LINE2))),
        code: c(format!(
            "text-[12.5px] text-[{}] bg-[{}] rounded-[4px]",
            hex(TEXT),
            hex(RAISED)
        )),
        code_block: c(format!(
            "bg-[{}] border border-[{}] rounded-[10px]",
            hex(BG),
            hex(LINE)
        )),
        code_block_code: c(format!("text-[12px] text-[{}]", hex(TEXT))),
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
    let field = element_ref();
    // 입력기가 조합 중인가, 조합이 끝나면 보낼 것인가.
    let composing = signal(false);
    let send_after = signal(false);

    let send = move || {
        let t = draft.get_untracked();
        if t.trim().is_empty() {
            return;
        }
        on_send(t.trim().to_string());
        draft.set(String::new());
        // 끝나지 않은 조합이 빈 값에 붙들려 다음 말에 섞이지 않게 끝낸다.
        field.commit_composition();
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

    let (pl, py_in, fs, btn_size, btn_r) = if compact {
        (14., 6., FS_SM, 32., 9.)
    } else {
        (16., 8., FS_BODY, 36., 10.)
    };
    let empty = move || draft.with(|d| d.trim().is_empty());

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
        .text_size(px(fs))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT));

    let button = view()
        .flex_none()
        .w(px(btn_size))
        .h(px(btn_size))
        .rounded(px(btn_r))
        .items_center()
        .justify_center()
        .bg(move || if empty() { rgb(RAISED) } else { rgb(ACCENT) })
        .role(AccessibilityRole::Button)
        .label("보내기")
        .on_press(press_send)
        .child(
            text("↑")
                .text_size(px(16.))
                .font_weight(W_SEMI)
                .text_color(move || if empty() { rgb(FAINT) } else { rgb(ON_ACCENT) }),
        );

    view()
        .flex_row()
        .items_end()
        .gap(px(8.))
        .pl(px(pl))
        .pr(px(6.))
        .py(px(6.))
        .rounded(px(14.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE2))
        .focus_within(|x| {
            x.border_color(rgba_of(ACCENT, 0.6)).shadow([BoxShadow {
                offset_x: px(0.),
                offset_y: px(0.),
                blur: px(0.),
                spread: px(4.),
                color: rgba_of(ACCENT, 0.14).into(),
                inset: false,
            }])
        })
        .child(input)
        .child(button)
}
