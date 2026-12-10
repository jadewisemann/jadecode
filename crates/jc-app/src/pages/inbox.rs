//! 확인 요청: 봇이 사람을 기다리는 승인·질문. GPUI `pages.rs` `inbox_page`·`inbox_context`.
//!
//! 머리(제목 · 몇 건 · J/K/A/D 안내), 왼쪽 목록(오래 기다린 순, 누르면 고른다), 오른쪽 맥락
//! (고른 요청의 카드 제목 · 단계 · 최근 대화 · 직접 답하기 · 카드 열기). 기다리는 일이 없으면
//! 빈 화면 안내.
//!
//! J/K/A/D 키는 셸이 건다(`AppState::inbox_move`·`resolve_selected`). 여기서는 고른 줄이 질문일
//! 때만 A를 받아 답 칸에 초점을 준다(GPUI `InboxAllow`). 답 칸에서 Esc를 누르면 목록으로
//! 초점이 돌아가 다시 J/K로 옮겨 다닌다.

use crate::chat::md;
use crate::parts::*;
use crate::state::{AppState, CardTab, now_ms, st};
use jc_client_core::board::BoardSnapshot;
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, InboxItem};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use std::time::Duration;

pub fn page() -> impl IntoElement {
    let s = st();
    let items = computed(move || s.inbox_items());
    let n = computed(move || items.with(|v| v.len()));
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(head(n))
        .child(when(move || n.get() == 0, empty_state).otherwise(move || body(s, items)))
}

/// 머리: 제목 · 몇 건 · 키 안내.
fn head(n: Memo<usize>) -> View {
    let hints = view()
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
        .child(txt(FS_SUB, FAINT, "거절"));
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
        .child(hints)
}

/// 기다리는 일이 없을 때.
fn empty_state() -> View {
    view().flex_1().flex_col().child(
        view()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .bind_motion(&motion().entering(rise_in()))
            .child(
                view()
                    .w(px(44.))
                    .h(px(44.))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(rgba_of(GREEN, 0.14))
                    .child(txt(20., GREEN, "✓")),
            )
            .child(txt(FS_TITLE, TEXT, "기다리는 일이 없습니다").font_weight(W_SEMI))
            .child(
                txt(
                    FS_SM,
                    MUTED,
                    "봇이 승인이나 답을 기다리면 여기에 모이고, 데스크톱 알림과 창 제목의 숫자로도 알려 드립니다.",
                )
                .max_w(px(400.))
                .text_center(),
            ),
    )
}

/// 새로 나타나는 것: 살짝 아래에서 떠오르며 보인다(GPUI `parts::rise_in`).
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
}

/// 기다리는 일이 있을 때: 왼쪽 목록 + 오른쪽 맥락.
fn body(s: AppState, items: Memo<Vec<InboxItem>>) -> View {
    let clock = signal(now_ms());
    set_interval(Duration::from_secs(30), move || clock.set(now_ms()));
    let sel = computed(move || {
        let n = items.with(|v| v.len());
        s.inbox_sel.get().min(n.saturating_sub(1))
    });
    let current = computed(move || items.with(|v| v.get(sel.get()).cloned()));
    let ib = Inbox {
        s,
        sel,
        current,
        clock,
        list: element_ref(),
        answer: element_ref(),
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

    let rows = each(
        move || items.get(),
        |it: &InboxItem| it.event().seq,
        move |it, at| row(ib, it.get_untracked(), at),
    );
    let list = scroll()
        .element_ref(&ib.list)
        .focusable(true)
        .test_id("inbox-list")
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(view().flex_col().gap(px(12.)).p(px(24.)).child(rows));
    view()
        .flex_1()
        .flex_row()
        .min_h(px(0.))
        .child(list)
        .child(context(ib))
}

/// 요청을 보낸 카드(없으면 오케스트레이터).
fn card_title(snap: &BoardSnapshot, topic: &str) -> String {
    vm::card_of_topic(topic)
        .and_then(|p| snap.card_by_path(&p).map(|c| c.title.clone()))
        .unwrap_or_else(|| "오케스트레이터".to_string())
}

/// 목록의 한 줄: 종류 · 누가 · 프로젝트 · 얼마나 기다렸나, 카드 제목, 내용과 답하는 단추.
fn row(ib: Inbox, it: InboxItem, at: ReadSignal<usize>) -> View {
    let s = ib.s;
    let e = it.event().clone();
    let seq = e.seq;
    let on = computed(move || ib.sel.get() == at.get());
    let hovered = signal(false);
    let me = element_ref();
    // J/K로 고른 줄이 가려져 있으면 보이게 옮긴다.
    effect(move || {
        if on.get() {
            me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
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

    let mut v = view()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
        .rounded(px(14.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(move || {
            if on.get() {
                rgb(ACCENT)
            } else if hovered.get() {
                rgb(LINE2)
            } else {
                rgb(LINE)
            }
        })
        // 고른 줄의 강조색 고리(선택 상태는 아래 accessibility_state가 준다).
        .selected(|x| {
            x.shadow([BoxShadow {
                offset_x: px(0.),
                offset_y: px(0.),
                blur: px(0.),
                spread: px(3.),
                color: rgba_of(ACCENT, 0.18).into(),
                inset: false,
            }])
        })
        .element_ref(&me)
        .test_id(&format!("inbox-{seq}"))
        .role(AccessibilityRole::Button)
        .accessibility_state(move || AccessibilityState {
            selected: on.get(),
            ..AccessibilityState::default()
        })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || {
            s.inbox_sel.set(at.get_untracked());
            ib.list.focus();
        })
        .bind_motion(&motion().entering(rise_in()))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(pill(kind_label, Tone::Wait))
                .child(rtxt(FS_SUB, FAINT, meta).flex_1().min_w(px(0.)).truncate())
                .child(rtxt(FS_SUB, FAINT, waited).flex_none()),
        )
        .child(
            rtxt(FS_BODY, TEXT, title)
                .font_weight(W_SEMI)
                .line_height(px(20.))
                .number_of_lines(2u32),
        );

    match it {
        InboxItem::Permission(_) => {
            v = v
                .child(
                    view()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(BG))
                        .border_1()
                        .border_color(rgb(LINE))
                        .child(
                            txt(13., TEXT, body)
                                .font_family(MONO_FAMILY)
                                .selectable(true),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(8.))
                        .child(
                            btn_sm("승인", Btn::Ok)
                                .gap(px(6.))
                                .test_id(&format!("inbox-ok-{seq}"))
                                .child(key_hint("A", 0x7fe0b2))
                                .on_press(move || s.resolve(seq, true)),
                        )
                        .child(
                            btn_sm("거절", Btn::No)
                                .gap(px(6.))
                                .test_id(&format!("inbox-no-{seq}"))
                                .child(kbd("D"))
                                .on_press(move || s.resolve(seq, false)),
                        ),
                );
        }
        InboxItem::Question(_) => {
            let mut btns = view().flex_row().flex_wrap().gap(px(8.));
            for o in vm::ask_options(&e) {
                let ev = e.clone();
                let label = o.clone();
                btns = btns.child(
                    btn_sm(o, Btn::Secondary).on_press(move || s.answer(&ev, label.clone())),
                );
            }
            btns = btns.child(
                btn_sm("직접 답하기", Btn::Ghost)
                    .test_id(&format!("inbox-reply-{seq}"))
                    .on_press(move || {
                        s.inbox_sel.set(at.get_untracked());
                        ib.answer.focus();
                    }),
            );
            // 답이 필요 없어진 질문을 닫는다(서버가 `msg.dismissed`를 남겨 다른 기기에서도 닫힌다).
            btns = btns.child(
                btn_sm("답 없이 닫기", Btn::Ghost)
                    .test_id(&format!("inbox-dismiss-{seq}"))
                    .on_press(move || s.dismiss(seq)),
            );
            v = v.child(md(body)).child(btns);
        }
    }
    v
}

/// 강조색 단추 안의 단축키 표시(글자색을 고른 [`kbd`]).
fn key_hint(label: &'static str, color: u32) -> View {
    view()
        .flex_none()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgba_of(WHITE, 0.25))
        .child(txt(FS_XS, color, label))
}

/// 단계 진행선: 지난 단계는 흐린 보라, 지금 단계는 강조색(GPUI `parts::stage_path`).
fn stage_path(stages: &[String], current: &str) -> View {
    let cur = stages.iter().position(|s| s == current);
    let mut row = view().flex_row().gap(px(4.));
    for (i, s) in stages.iter().enumerate() {
        let (bar, fg, w) = match cur {
            Some(c) if i < c => (ACCENT_DIM, FAINT, None),
            Some(c) if i == c => (ACCENT, TEXT, Some(W_SEMI)),
            _ => (LINE2, FAINT, None),
        };
        let mut label = txt(FS_XS, fg, format::stage_label(s)).truncate();
        if let Some(w) = w {
            label = label.font_weight(w);
        }
        row = row.child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(6.))
                .child(view().h(px(4.)).rounded(px(2.)).bg(rgb(bar)))
                .child(label),
        );
    }
    row
}

/// 맥락 머리에 보일 카드(없으면 오케스트레이터 대화).
#[derive(Debug, Clone, PartialEq)]
struct CardInfo {
    title: String,
    stages: Vec<String>,
    stage: String,
}

/// 오른쪽 맥락: 고른 요청의 카드, 최근 대화, 직접 답하기, 카드 열기.
fn context(ib: Inbox) -> View {
    let s = ib.s;
    let current = ib.current;
    let card_path = computed(move || {
        current.with(|c| {
            c.as_ref()
                .and_then(|it| vm::card_of_topic(&it.event().topic))
        })
    });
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
        .gap(px(6.))
        .px(px(20.))
        .py(px(16.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(txt(FS_SUB, FAINT, "맥락 · 선택한 요청의 카드"))
        .child(dynamic(move || match info.get() {
            Some(c) => view()
                .flex_col()
                .gap(px(6.))
                .child(txt(15., TEXT, c.title).font_weight(W_BOLD))
                .child(view().pt(px(6.)).child(stage_path(&c.stages, &c.stage)))
                .into_element(),
            None => txt(15., TEXT, "오케스트레이터 대화")
                .font_weight(W_BOLD)
                .into_element(),
        }));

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
        let rows: Vec<(String, String)> = vm::chat_rows(&events, &map)
            .into_iter()
            .filter_map(recent_line)
            .collect();
        let skip = rows.len().saturating_sub(4);
        rows.into_iter().skip(skip).collect::<Vec<_>>()
    });
    let recent_list = dynamic(move || {
        let mut col = view().flex_col().gap(px(10.));
        for (who, t) in recent.get() {
            let mut line = view().flex_col().gap(px(2.));
            if !who.is_empty() {
                line = line.child(txt(FS_XS, FAINT, who).font_weight(W_SEMI));
            }
            col = col.child(line.child(txt(FS_SM, MUTED, t).number_of_lines(4u32)));
        }
        col
    });

    let answer_label = move || {
        match current.get() {
            Some(InboxItem::Permission(_)) => "거절하며 다르게 하라고 말하기",
            _ => "직접 답하기",
        }
        .to_string()
    };
    let answer = view()
        .flex_col()
        .gap(px(8.))
        .child(rtxt(FS_SUB, FAINT, answer_label))
        .child(answer_box(ib));

    let open = dynamic(move || match card_path.get() {
        Some(p) => view()
            .flex_row()
            .child(btn_sm("카드 열기 →", Btn::Secondary).on_press(move || {
                s.card_tab.set(CardTab::Thread);
                s.open_card(p.clone());
            }))
            .into_element(),
        None => view().into_element(),
    });

    view()
        .flex_none()
        .flex_col()
        .w(px(380.))
        .bg(rgb(PANEL))
        .border_l_1()
        .border_color(rgb(LINE))
        .child(head)
        .child(
            scroll().flex_1().min_h(px(0.)).child(
                view()
                    .flex_col()
                    .gap(px(16.))
                    .px(px(20.))
                    .py(px(16.))
                    .child(txt(FS_SUB, FAINT, "최근 대화"))
                    .child(recent_list)
                    .child(answer)
                    .child(open),
            ),
        )
}

/// 대화 칸 하나를 맥락의 한 줄로(누가, 무엇을). 빈 줄은 뺀다.
fn recent_line(r: vm::ChatRow) -> Option<(String, String)> {
    let (who, t) = match r {
        vm::ChatRow::Human { text, .. } => ("나".to_string(), text),
        vm::ChatRow::System { text, .. } => (String::new(), text),
        vm::ChatRow::Action(a) => (String::new(), format!("{} · {}", a.verb, a.title)),
        vm::ChatRow::Bot { bot, entries, .. } => {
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
            (vm::bot_look(&bot).name, t)
        }
    };
    (!t.trim().is_empty()).then_some((who, t))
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
        .placeholder("직접 답하기 · Enter로 보내기")
        .value(draft)
        .on_change(move |t: &str| draft.set(t.to_string()))
        .on_submit(move |t: &str| {
            let t = t.trim();
            if t.is_empty() {
                return;
            }
            s.answer_selected(t.to_string());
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
        .text_size(px(FS_SM))
        .line_height(px(20.))
        .text_color(rgb(TEXT))
        .placeholder_color(rgb(FAINT))
        .caret_color(rgb(ACCENT));
    view()
        .flex_row()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE2))
        .focus_within(|x| x.border_color(rgba_of(ACCENT, 0.6)))
        // 상자의 여백을 눌러도 입력칸에 초점이 간다.
        .on_press(move || field.focus())
        .focusable(false)
        .child(input)
}
