//! 확인 요청: 봇이 사람을 기다리는 승인·질문. GPUI `pages.rs` `inbox_page`·`inbox_context`.
//!
//! 머리(제목 · 몇 건 · J/K/A/D 안내), 왼쪽 목록(오래 기다린 순, 누르면 고른다), 오른쪽 맥락
//! (고른 요청의 카드 제목 · 단계 · 최근 대화 · 직접 답하기 · 카드 열기). 기다리는 일이 없으면
//! 빈 화면 안내. 휴대폰처럼 좁으면 맥락 칸 없이 고른 줄이 펼쳐져 답 칸과 카드 열기를 보인다.
//!
//! J/K/A/D 키는 셸이 건다(`AppState::inbox_move`·`resolve_selected`). 여기서는 고른 줄이 질문일
//! 때만 A를 받아 답 칸에 초점을 준다(GPUI `InboxAllow`). 답 칸에서 Esc를 누르면 목록으로
//! 초점이 돌아가 다시 J/K로 옮겨 다닌다.
//!
//! 움직임: 화면을 열 때 이미 있던 줄은 그대로 보이고, 그 뒤 들어온 줄만 떠오른다. 단추로 처리한
//! 줄은 왼쪽으로 밀리며 사라지고(서버 답을 기다리지 않는다), 줄이 빠지면 남은 줄이 미끄러져
//! 올라온다. 고른 요청이 바뀌면 맥락 칸이 살짝 떠오르며 갈아 끼워진다.

use crate::chat::md;
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, now_ms, st};
use jc_client_core::board::BoardSnapshot;
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, InboxItem};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

/// 목록 줄의 가장 넓은 폭(아주 넓은 창에서 줄이 끝없이 늘어나지 않게).
const LIST_W: f32 = 760.;
/// 오른쪽 맥락 칸의 폭.
const CONTEXT_W: f32 = 380.;

pub fn page() -> impl IntoElement {
    let s = st();
    let items = computed(move || s.inbox_items());
    let n = computed(move || items.with(|v| v.len()));
    // 화면을 처음 그릴 때는 그대로 보이고, 그 뒤 빈 화면↔목록이 바뀔 때만 스며든다.
    let first = Rc::new(Cell::new(true));
    let f2 = first.clone();
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(head(n))
        .child(
            when(
                move || n.get() == 0,
                move || {
                    first.set(false);
                    calm()
                },
            )
            .otherwise(move || body(s, items, !f2.replace(false))),
        )
}

/// 머리: 제목 · 몇 건 · 키 안내(처리할 것이 있을 때만, 목록과 함께 스며들고 사라진다).
fn head(n: Memo<usize>) -> View {
    let hints = || {
        view()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(kbd("J"))
            .child(kbd("K"))
            .child(txt(FS_SUB, FAINT, "이동"))
            .child(view().w(px(6.)))
            .child(kbd("A"))
            .child(txt(FS_SUB, FAINT, "승인"))
            .child(view().w(px(6.)))
            .child(kbd("D"))
            .child(txt(FS_SUB, FAINT, "거절"))
    };
    page_head()
        .child(dynamic(move || {
            let n = n.get();
            head_title(
                "확인 요청",
                Some(if n == 0 {
                    "봇이 사람을 기다리는 일이 없습니다".to_string()
                } else {
                    format!("봇이 사람을 기다리는 일 {n}건 · 오래 기다린 순")
                }),
            )
        }))
        .child(view().flex_1())
        .child(presence(
            move || n.get() > 0 && shows_shortcuts(),
            fade_in(),
            fade_out(),
            hints,
        ))
}

/// 기다리는 일이 없을 때.
fn calm() -> View {
    view().flex_1().flex_col().child(empty_state(
        Icon::Check,
        GREEN,
        "기다리는 일이 없습니다",
        "봇이 승인이나 답을 기다리면 여기에 모이고, 데스크톱 알림과 창 제목의 숫자로도 알려 드립니다.",
        None,
    ))
}

/// 목록과 맥락에서 같이 쓰는 것.
#[derive(Clone, Copy)]
struct Inbox {
    s: AppState,
    /// 고른 줄(목록 길이 안으로 줄인 것).
    sel: Memo<usize>,
    /// 고른 요청.
    current: Memo<Option<InboxItem>>,
    /// 지금 시각(30초마다 오른다: "3분째 기다림"이 따라 바뀐다).
    clock: Signal<u64>,
    /// 목록(Esc로 돌아올 초점 자리).
    list: ElementRef,
    /// 직접 답하기 칸.
    answer: ElementRef,
    /// 단추로 처리해 사라지는 중인 줄(서버 답이 오면 목록에서 빠진다).
    leaving: Signal<Option<u64>>,
    /// 좁은 화면(휴대폰): 맥락 칸 없이 고른 줄이 펼쳐진다.
    compact: Memo<bool>,
}

impl Inbox {
    /// `seq` 줄을 사라지게 하고 `act`를 보낸다. 줄은 서버 답을 기다리지 않고 밀려 나간다.
    fn settle(self, seq: u64, act: impl FnOnce()) {
        self.leaving.set(Some(seq));
        act();
    }

    /// 고른 줄을 사라지게 하고 `act`를 보낸다(답 칸에서 보낼 때).
    fn settle_selected(self, act: impl FnOnce()) {
        let seq = self
            .current
            .with_untracked(|c| c.as_ref().map(|i| i.event().seq));
        if let Some(seq) = seq {
            self.leaving.set(Some(seq));
        }
        act();
    }
}

/// 기다리는 일이 있을 때: 왼쪽 목록 + 오른쪽 맥락. `animate`면 빈 화면에서 넘어온 것이라 스며든다.
fn body(s: AppState, items: Memo<Vec<InboxItem>>, animate: bool) -> View {
    let clock = signal(now_ms());
    set_interval(Duration::from_secs(30), move || clock.set(now_ms()));
    let sel = computed(move || {
        let n = items.with(|v| v.len());
        s.inbox_sel.get().min(n.saturating_sub(1))
    });
    let current = computed(move || items.with(|v| v.get(sel.get()).cloned()));
    let compact = computed(|| horizontal_size_class() == SizeClass::Compact);
    let ib = Inbox {
        s,
        sel,
        current,
        clock,
        list: element_ref(),
        answer: element_ref(),
        leaving: signal(None),
        compact,
    };

    // 고른 줄이 질문이면 A는 승인 대신 답 칸으로 간다(권한 요청의 A는 셸이 받는다).
    effect(move || {
        if matches!(current.get(), Some(InboxItem::Question(_))) {
            on_key_with(
                "a",
                KeyOptions {
                    when: When::NotEditing,
                    ..KeyOptions::default()
                },
                move |_| ib.answer.focus(),
            );
        }
    });

    // 처음 그릴 때 이미 있던 줄은 그대로 보이고, 그 뒤 들어온 줄만 떠오른다.
    let top = untracked(|| items.with(|v| v.iter().map(|i| i.event().seq).max().unwrap_or(0)));
    // 줄이 빠지거나 들어오면(키보드로 처리한 줄 포함) 남은 줄이 뚝 끊기지 않고 미끄러진다.
    let seqs =
        computed(move || items.with(|v| v.iter().map(|i| i.event().seq).collect::<Vec<_>>()));
    let first = Cell::new(true);
    effect(move || {
        seqs.with(|_| ());
        if !first.replace(false) {
            animate_list_change();
        }
    });

    let rows = each(
        move || items.get(),
        |it: &InboxItem| it.event().seq,
        move |it, at| row(ib, it.get_untracked(), at, top),
    );
    let list = scroll()
        .element_ref(&ib.list)
        .focusable(true)
        .test_id("inbox-list")
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(
            view()
                .flex_col()
                .self_center()
                .w_full()
                .max_w(px(LIST_W))
                .gap(sp(SP_3))
                .p(sp(SP_5))
                .child(rows),
        );
    view()
        .flex_1()
        .flex_row()
        .min_h(px(0.))
        .bind_motion(&if animate {
            motion().entering(fade_in())
        } else {
            motion()
        })
        .child(list)
        .child(when(move || !compact.get(), move || context(ib)))
}

/// 요청을 보낸 카드(없으면 오케스트레이터).
fn card_title(snap: &BoardSnapshot, topic: &str) -> String {
    vm::card_of_topic(topic)
        .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
        .unwrap_or_else(|| "오케스트레이터".to_string())
}

/// 종류 알약의 색: 권한 요청은 기다림(호박), 오류는 빨강, 그 밖의 질문은 파랑.
fn kind_tone(it: &InboxItem, label: &str) -> Tone {
    match (it, label) {
        (InboxItem::Permission(_), _) => Tone::Wait,
        (_, "오류") => Tone::Err,
        _ => Tone::Work,
    }
}

/// 목록의 한 줄: 종류 · 누가 · 프로젝트 · 얼마나 기다렸나, 카드 제목, 내용과 답하는 단추.
fn row(ib: Inbox, it: InboxItem, at: ReadSignal<usize>, top: u64) -> View {
    let s = ib.s;
    let e = it.event().clone();
    let seq = e.seq;
    let on = computed(move || ib.sel.get() == at.get());
    let me = element_ref();
    // J/K로 고른 줄이 가려져 있으면 보이게 옮긴다.
    effect(move || {
        if on.get() {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
        }
    });
    // 화면을 연 뒤 들어온 줄만 떠오른다.
    let m = rise_if_new(seq, top);
    // 단추로 처리하면 왼쪽으로 밀리며 사라진다. 서버가 받지 못해 줄이 남으면 잠시 뒤 다시 보인다.
    effect(move || {
        if ib.leaving.get() == Some(seq) {
            let _ = m.play(slide_away());
            set_timeout(Duration::from_secs(4), move || {
                if ib.leaving.get_untracked() == Some(seq) {
                    ib.leaving.set(None);
                }
                let _ = m.play(fade_in());
            });
        }
    });

    let (kind_label, body) = match &it {
        InboxItem::Permission(_) => ("권한 요청".to_string(), format::permission_line(&e)),
        InboxItem::Question(_) => {
            let t = vm::thread_item(&e);
            (
                t.head.split(" · ").next().unwrap_or("질문").to_string(),
                t.text,
            )
        }
    };
    let tone = kind_tone(&it, &kind_label);
    let e2 = e.clone();
    let meta = move || {
        let snap = s.snap.get();
        let card = vm::card_of_topic(&e2.topic).and_then(|p| snap.card_by_path(&p).cloned());
        let project = card
            .map(|c| c.project)
            .or_else(|| e2.topic.split('/').nth(1).map(String::from))
            .unwrap_or_default();
        let who = vm::bot_look(&vm::bot_of(&e2, &vm::bot_map(&[], &snap.instances))).name;
        format!("{who} · {project}")
    };
    let ts = e.ts;
    let waited = move || format::ago(ib.clock.get(), ts).replace(" 전", "째 기다림");
    let topic = e.topic.clone();
    let title = move || card_title(&s.snap.get(), &topic);

    // 무엇에 대한 요청인가: 카드 제목(굵게)과 그 아래 내용.
    let mut what = view().flex_col().pt(sp(SP_2)).child(
        rtxt(FS_BODY + 1., TEXT, title)
            .font_weight(W_SEMI)
            .line_height(px(21.))
            .number_of_lines(2u32),
    );
    let actions = match it {
        InboxItem::Permission(_) => {
            what = what.gap(sp(SP_2)).child(
                view()
                    .px(sp(SP_3))
                    .py(px(10.))
                    .rounded(rad(R_INPUT))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(
                        txt(FS_SM, BODY, body)
                            .font_family(MONO_FAMILY)
                            .selectable(true),
                    ),
            );
            view()
                .flex_row()
                .gap(sp(SP_2))
                .child(
                    btn_sm("승인", Btn::Ok)
                        .test_id(&format!("inbox-ok-{seq}"))
                        .child(kbd_on("A", ON_ACCENT, ON_ACCENT).opacity(0.7))
                        .on_press(move || ib.settle(seq, || s.resolve(seq, true))),
                )
                .child(
                    btn_sm("거절", Btn::No)
                        .test_id(&format!("inbox-no-{seq}"))
                        .child(kbd_on("D", RED_SOFT, RED).opacity(0.7))
                        .on_press(move || ib.settle(seq, || s.resolve(seq, false))),
                )
        }
        InboxItem::Question(_) => {
            // 본문은 제목보다 한 단계 옅게.
            what = what
                .gap(sp(SP_1))
                .child(view().opacity(0.88).child(md(body)));
            let mut btns = view().flex_row().flex_wrap().gap(sp(SP_2));
            for o in vm::ask_options(&e) {
                let ev = e.clone();
                let label = o.clone();
                btns = btns.child(btn_sm(o, Btn::Secondary).on_press(move || {
                    let (ev, label) = (ev.clone(), label.clone());
                    ib.settle(seq, move || s.answer(&ev, label));
                }));
            }
            btns = btns.child(
                btn_sm("직접 답하기", Btn::Ghost)
                    .test_id(&format!("inbox-reply-{seq}"))
                    .on_press(move || {
                        pick(ib, at.get_untracked());
                        ib.answer.focus();
                    }),
            );
            // 답이 필요 없어진 질문을 닫는다(서버가 `msg.dismissed`를 남겨 다른 기기에서도 닫힌다).
            btns.child(
                btn_sm("답 없이 닫기", Btn::Ghost)
                    .test_id(&format!("inbox-dismiss-{seq}"))
                    .on_press(move || ib.settle(seq, || s.dismiss(seq))),
            )
        }
    };

    card_frame(move || on.get())
        .p(sp(SP_4))
        .active(|x| x.bg(rgb(RAISED)))
        .element_ref(&me)
        .test_id(&format!("inbox-{seq}"))
        .role(AccessibilityRole::Button)
        .accessibility_state(move || AccessibilityState {
            selected: on.get(),
            ..AccessibilityState::default()
        })
        .on_press(move || {
            pick(ib, at.get_untracked());
            ib.list.focus();
        })
        .bind_motion(&m)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(pill(kind_label, tone))
                .child(rtxt(FS_SUB, FAINT, meta).flex_1().min_w(px(0.)).truncate())
                .child(rtxt(FS_SUB, FAINT, waited).flex_none()),
        )
        .child(what)
        .child(view().pt(sp(SP_3)).child(actions))
        // 좁은 화면: 고른 줄이 펼쳐져 답 칸과 카드 열기를 보인다(맥락 칸 대신).
        .child(when(
            move || ib.compact.get() && on.get(),
            move || inline_context(ib),
        ))
}

/// 줄을 고른다. 좁은 화면에서는 고른 줄이 펼쳐지므로 자리 옮김을 부드럽게 한다.
fn pick(ib: Inbox, at: usize) {
    if ib.compact.get_untracked() && ib.s.inbox_sel.get_untracked() != at {
        layout_ease(MS_ENTER as f32);
    }
    ib.s.inbox_sel.set(at);
}

/// 좁은 화면에서 고른 줄 아래에 펼쳐지는 것: 직접 답하기, 카드 열기.
fn inline_context(ib: Inbox) -> View {
    view()
        .flex_col()
        .gap(sp(SP_2))
        .mt(sp(SP_3))
        .pt(sp(SP_3))
        .border_t_1()
        .border_color(rgb(LINE))
        .bind_motion(&rising())
        .child(answer_label(ib))
        .child(answer_box(ib))
        .child(open_card(ib))
}

/// 맥락 머리에 보일 카드(없으면 오케스트레이터 대화).
#[derive(Debug, Clone, PartialEq)]
struct CardInfo {
    title: String,
    stages: Vec<String>,
    stage: String,
}

/// 최근 대화 한 줄: 누가(색 점과 이름), 무엇을. 시스템 줄은 이름 없이 흐리게.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    key: String,
    who: String,
    color: u32,
    text: String,
    system: bool,
}

/// 고른 요청이 나온 카드 경로(오케스트레이터 대화면 없음).
fn card_path_of(ib: Inbox) -> Memo<Option<String>> {
    let current = ib.current;
    computed(move || {
        current.with(|c| {
            c.as_ref()
                .and_then(|it| vm::card_of_topic(&it.event().topic))
        })
    })
}

/// 답 칸 위의 이름: 권한 요청이면 거절 사유, 질문이면 직접 답하기.
fn answer_label(ib: Inbox) -> Text {
    let current = ib.current;
    text(move || {
        match current.get() {
            Some(InboxItem::Permission(_)) => "거절하며 다르게 하라고 말하기",
            _ => "직접 답하기",
        }
        .to_string()
    })
    .text_size(fs(FS_XS))
    .font_weight(W_SEMI)
    .text_color(rgb(FAINT))
}

/// 카드 열기(오케스트레이터 대화면 빈 자리).
fn open_card(ib: Inbox) -> AnyElement {
    let s = ib.s;
    let card_path = card_path_of(ib);
    dynamic(move || match card_path.get() {
        Some(p) => view()
            .flex_row()
            .child(btn_sm("카드 열기 →", Btn::Secondary).on_press(move || {
                s.card_tab.set(CardTab::Thread);
                s.open_card(p.clone());
            }))
            .into_element(),
        None => view().into_element(),
    })
    .into_element()
}

/// 오른쪽 맥락: 고른 요청의 카드, 최근 대화, 직접 답하기, 카드 열기.
///
/// 고른 요청이 바뀌면 카드 머리와 최근 대화가 [`keyed`]로 갈아 끼워진다. 답 칸은 그대로 두어
/// 쓰던 글과 초점이 남는다.
fn context(ib: Inbox) -> View {
    let s = ib.s;
    let current = ib.current;
    let key = computed(move || current.with(|c| c.as_ref().map(|i| i.event().seq)));
    let card_path = card_path_of(ib);
    let info = computed(move || {
        let path = card_path.get()?;
        let snap = s.snap.get();
        let c = snap.card_by_path(&path)?;
        Some(CardInfo {
            title: c.title.clone(),
            stages: vm::ordered_stages(&snap, Some(&c.project)),
            stage: c.stage.clone(),
        })
    });
    let head = view()
        .flex_none()
        .flex_col()
        .gap(sp(SP_2))
        .px(sp(SP_5))
        .py(sp(SP_4))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(section("맥락 · 선택한 요청의 카드"))
        .child(keyed(
            move || key.get(),
            move || {
                dynamic(move || match info.get() {
                    Some(c) => view()
                        .flex_col()
                        .gap(sp(SP_3))
                        .child(
                            txt(15., TEXT, c.title)
                                .font_weight(W_BOLD)
                                .line_height(px(21.)),
                        )
                        .child(stage_path(&c.stages, &c.stage))
                        .into_element(),
                    None => txt(15., TEXT, "오케스트레이터 대화")
                        .font_weight(W_BOLD)
                        .into_element(),
                })
            },
        ));

    // 최근 대화 몇 줄(누가, 무엇을).
    let recent = computed(move || {
        let Some(it) = current.get() else {
            return vec![];
        };
        let e = it.event();
        let events = match vm::card_of_topic(&e.topic) {
            Some(p) => s.card_events(&p),
            None => e
                .topic
                .split('/')
                .nth(1)
                .map(|p| s.orch_events(p))
                .unwrap_or_default(),
        };
        let map = vm::bot_map(&events, &s.snap.get().instances);
        let rows: Vec<Line> = vm::chat_rows(&events, &map)
            .into_iter()
            .filter_map(recent_line)
            .collect();
        let skip = rows.len().saturating_sub(4);
        rows.into_iter().skip(skip).collect::<Vec<_>>()
    });
    let recent_list = keyed(
        move || key.get(),
        move || {
            // 갈아 끼울 때 이미 있던 줄은 그대로, 그 뒤 새로 온 줄만 떠오른다.
            let known: Rc<HashSet<String>> =
                Rc::new(recent.with_untracked(|v| v.iter().map(|l| l.key.clone()).collect()));
            view().flex_col().gap(sp(SP_3)).child(each(
                move || recent.get(),
                |l: &Line| l.key.clone(),
                move |l, _| {
                    let fresh = l.with_untracked(|l| !known.contains(&l.key));
                    recent_row(l).bind_motion(&appear(fresh))
                },
            ))
        },
    );

    view()
        .flex_none()
        .flex_col()
        .w(px(CONTEXT_W))
        .bg(rgb(PANEL))
        .border_l_1()
        .border_color(rgb(LINE))
        .child(head)
        .child(
            scroll().flex_1().min_h(px(0.)).child(
                view()
                    .flex_col()
                    .gap(sp(SP_4))
                    .px(sp(SP_5))
                    .py(sp(SP_4))
                    .child(
                        view()
                            .flex_col()
                            .gap(sp(SP_3))
                            .child(section("최근 대화"))
                            .child(recent_list),
                    )
                    .child(
                        view()
                            .flex_col()
                            .gap(sp(SP_2))
                            .child(answer_label(ib))
                            .child(answer_box(ib)),
                    )
                    .child(open_card(ib)),
            ),
        )
}

/// 최근 대화 한 줄을 그린다: 색 점 · 이름(굵게, 흐리게) · 내용. 시스템 줄은 흐린 점과 작은 글.
fn recent_row(l: ReadSignal<Line>) -> View {
    let (who, color, system) = l.with_untracked(|l| (l.who.clone(), l.color, l.system));
    let mut col = view().flex_col().flex_1().min_w(px(0.)).gap(px(2.));
    if !who.is_empty() {
        col = col.child(txt(FS_XS, MUTED, who).font_weight(W_SEMI));
    }
    let (size, fg) = if system {
        (FS_SUB, FAINT)
    } else {
        (FS_SM, MUTED)
    };
    col = col.child(rtxt(size, fg, move || l.with(|l| l.text.clone())).number_of_lines(4u32));
    view()
        .flex_row()
        .items_start()
        .gap(sp(SP_2))
        .child(
            view()
                .flex_none()
                .w(px(6.))
                .h(px(6.))
                .mt(px(6.))
                .rounded_full()
                .bg(rgb(color)),
        )
        .child(col)
}

/// 대화 칸 하나를 맥락의 한 줄로(누가, 무엇을). 빈 줄은 뺀다.
fn recent_line(r: vm::ChatRow) -> Option<Line> {
    let line = |key: String, who: String, color: u32, text: String, system: bool| Line {
        key,
        who,
        color,
        text,
        system,
    };
    let l = match r {
        vm::ChatRow::Human { seq, text, .. } => {
            line(format!("h{seq}"), "나".into(), ACCENT, text, false)
        }
        vm::ChatRow::System { seq, text, .. } => {
            line(format!("s{seq}"), String::new(), FAINT, text, true)
        }
        vm::ChatRow::Action(a) => line(
            format!("a{}", a.seq),
            String::new(),
            FAINT,
            format!("{} · {}", a.verb, a.title),
            true,
        ),
        vm::ChatRow::Bot {
            instance,
            bot,
            ts,
            entries,
        } => {
            let t = entries
                .iter()
                .rev()
                .find_map(|en| match en {
                    vm::ChatEntry::Text { text, .. } | vm::ChatEntry::Notice { text, .. } => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .unwrap_or_default();
            let look = vm::bot_look(&bot);
            line(format!("b{instance}:{ts}"), look.name, look.color, t, false)
        }
    };
    (!l.text.trim().is_empty()).then_some(l)
}

/// 직접 답하기 칸: 여러 줄, Enter 보내기 · Shift+Enter 줄바꿈 · Esc 목록으로.
///
/// 보내기 단추가 없어 입력기 조합 우회는 Enter 한 길만 챙긴다: 보낸 뒤 칸을 비우고
/// 남은 조합을 끝내 다음 말에 섞이지 않게 한다.
fn answer_box(ib: Inbox) -> View {
    let s = ib.s;
    let field = ib.answer;
    let draft = signal(String::new());
    let composing = signal(false);
    let input = nsh_base::input()
        .element_ref(&field)
        .test_id("inbox-answer")
        .multiline(true)
        .submit_behavior(SubmitBehavior::Submit)
        .return_key_type(ReturnKeyType::Send)
        .placeholder(if shows_shortcuts() {
            "답을 적고 Enter"
        } else {
            "답을 적으세요"
        })
        .value(draft)
        .on_change(move |t: &str| draft.set(t.to_string()))
        .on_submit(move |t: &str| {
            let t = t.trim().to_string();
            if t.is_empty() {
                return;
            }
            ib.settle_selected(|| s.answer_selected(t));
            draft.set(String::new());
            field.commit_composition();
        })
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
        .on_key_press(move |k: &str| {
            if k == "Escape" && !composing.get_untracked() {
                ib.list.focus();
            }
        })
        .flex_1()
        .min_w(px(0.))
        // 다섯 줄까지 늘고 그 뒤로는 칸 안에서 넘긴다.
        .max_h(px(5. * 20.))
        .text_size(fs(FS_SM))
        .line_height(px(20.))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT));
    field_frame()
        .flex_row()
        .px(sp(SP_3))
        .py(px(10.))
        // 상자의 여백을 눌러도 입력칸에 초점이 간다.
        .on_press(move || field.focus())
        .focusable(false)
        .child(input)
}
