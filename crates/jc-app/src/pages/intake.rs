//! 들어온 일 하나(보드 오른쪽 칸). 회신 대기면 회신 패널. GPUI `board_view.rs` `intake_pane`.
//!
//! 위(출처·제목·원문)와 아래(동작 단추)는 늘 보이고, 가운데만 넘긴다. 원문이 길면 원문 상자 안에서
//! 넘기고 아래 끝이 흐려진다. 열어 둔 항목이 사라지면(보관됨, 오케스트레이터가 처리함) 빈 안내 대신
//! 칸을 닫는다(닫히는 동안 내용은 그대로 남아 흐려진다).

use crate::pages::board::{Busy, IntakeBusy, intake_source, triage_to_card};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, st};
use jc_client_core::board::IntakeItem;
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// 이보다 긴 원문은 상자 안에서 넘기며 아래 끝을 흐린다.
const QUOTE_MAX_H: f32 = 220.;

/// 오른쪽 칸의 들어온 일 `id`. `now`는 "몇 분 전"을 새로 쓰는 보드의 시계, `busy`는 보드와 같이 보는
/// 처리 중 표시다.
pub fn panel(id: String, now: Signal<u64>, busy: IntakeBusy) -> impl IntoElement {
    let s = st();
    let item = {
        let id = id.clone();
        computed(move || s.intake.with(|v| v.iter().find(|i| i.id == id).cloned()))
    };
    // 마지막으로 본 항목: 사라진 뒤 칸이 닫히며 흐려지는 동안에도 내용이 비지 않게 한다.
    let kept: Rc<RefCell<Option<IntakeItem>>> = Rc::new(RefCell::new(None));
    let latest = computed(move || {
        if let Some(i) = item.get() {
            *kept.borrow_mut() = Some(i);
        }
        kept.borrow().clone()
    });
    {
        // 사라지면 닫는다. 내가 누른 동작(맡기기·카드로·보관) 때문이면 따로 알리지 않는다.
        let had = Cell::new(false);
        let touched = Rc::new(Cell::new(false));
        let (t1, id1, id2) = (touched.clone(), id.clone(), id);
        effect(move || {
            if busy.any(&id1) {
                t1.set(true);
            }
        });
        effect(move || {
            let here = item.with(|i| i.is_some());
            if had.replace(here) && !here {
                untracked(|| {
                    if !touched.get() && !busy.any_untracked(&id2) {
                        s.toast("처리되었습니다", false);
                    }
                    s.close_side();
                });
            }
        });
    }
    // 상태가 바뀔 때만 다시 만든다(카드가 붙는 것 같은 다른 칸의 변화는 회신 입력칸을 흔들지 않는다).
    let state = computed(move || latest.with(|i| i.as_ref().map(|i| i.state.clone())));
    dynamic(move || match state.get() {
        Some(_) => pane(s, latest, now, busy).into_element(),
        None => missing(s).into_element(),
    })
}

/// 맨 위 줄: 흐린 설명과 닫기.
fn top_row(s: AppState, sub: Text) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(sub.flex_1().min_w(px(0.)).truncate())
        .child(icon_btn(Icon::Close, "닫기").on_press(move || s.close_side()))
}

/// 열려는 항목이 목록에 없다(이미 처리됨).
fn missing(s: AppState) -> View {
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(
            view()
                .flex_none()
                .px(sp(SP_5))
                .pt(sp(SP_4))
                .pb(px(14.))
                .border_b_1()
                .border_color(rgb(LINE))
                .child(top_row(s, txt(FS_SUB, FAINT, "들어온 일"))),
        )
        .child(empty("항목이 없습니다", "이미 처리했거나 보관한 일입니다."))
}

fn pane(s: AppState, latest: Memo<Option<IntakeItem>>, now: Signal<u64>, busy: IntakeBusy) -> View {
    let it = latest.get_untracked().unwrap_or_default();
    let reply = it.state == "reply_pending";
    let src = intake_source(&it);
    let card = computed(move || latest.with(|i| i.as_ref().and_then(|i| i.card.clone())));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head(s, &it, latest, now, reply, &src))
        .child(if reply {
            reply_body(s, &it, &src, card)
        } else {
            triage_body(s, &it, card, busy)
        })
}

fn head(
    s: AppState,
    it: &IntakeItem,
    latest: Memo<Option<IntakeItem>>,
    now: Signal<u64>,
    reply: bool,
    src: &str,
) -> View {
    let sub = if reply {
        txt(
            FS_SUB,
            FAINT,
            format!("회신 · {src} · 원래 스레드에 답합니다"),
        )
    } else {
        let (src, ts) = (src.to_string(), it.ts);
        rtxt(FS_SUB, FAINT, move || {
            format!("들어온 일 · {src} · {}", format::ago(now.get(), ts))
        })
    };
    let mut v = view()
        .flex_none()
        .flex_col()
        .gap(sp(SP_3))
        .px(sp(SP_5))
        .pt(sp(SP_4))
        .pb(px(14.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(top_row(s, sub))
        .child(
            rtxt(FS_PANEL_TITLE, TEXT, move || {
                latest.with(|i| i.as_ref().map(|i| i.title.clone()).unwrap_or_default())
            })
            .font_weight(W_BOLD)
            .line_height(lh(23.)),
        );
    if !it.body.is_empty() {
        v = v.child(quote(it));
    }
    if !it.url.is_empty() {
        v = v.child(source_link(it.url.clone()));
    }
    v
}

/// 원문 상자: 보낸 사람(작게)과 본문. 길면 상자 안에서 넘기고, 끝에 닿기 전까지 아래 끝이 흐려진다.
fn quote(it: &IntakeItem) -> View {
    let body: String = it.body.chars().take(800).collect();
    let at_end = signal(false);
    let overflows = signal(false);
    let mut inner = view().flex_col().gap(sp(SP_1)).px(sp(SP_3)).py(px(10.));
    if !it.from.is_empty() {
        inner = inner.child(txt(FS_XS, MUTED, it.from.clone()).font_weight(W_SEMI));
    }
    inner = inner.child(txt(FS_SM, BODY, body).line_height(lh(20.)).selectable(true));
    let inner = inner
        .on_layout(move |r: &Bounds<Points>| overflows.set(r.size.height.0 > QUOTE_MAX_H + 1.));
    view()
        .flex_none()
        .rounded(rad(R_INPUT))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .overflow_hidden()
        .child(
            scroll()
                .max_h(px(QUOTE_MAX_H))
                .on_scroll(move |e: &ScrollEvent| {
                    at_end.set(e.offset.y.0 + e.size.height.0 >= e.content_size.height.0 - 2.)
                })
                .mask_linear(deg(180.), move || {
                    if overflows.get() && !at_end.get() {
                        vec![
                            ColorStop::from((black(), percentage(0.8))),
                            ColorStop::from((transparent_black(), percentage(1.))),
                        ]
                    } else {
                        vec![]
                    }
                })
                .child(inner),
        )
}

/// 원문 링크: "원문 열기 ↗"와 흐린 주소. 누르면 브라우저로 연다.
fn source_link(url: String) -> View {
    let open = url.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .group()
        .cursor_pointer()
        .role(AccessibilityRole::Link)
        .label("원문 열기")
        .on_press(move || {
            drop(open_url(open.clone()));
        })
        .child(
            text("원문 열기")
                .text_size(fs(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(rgb(ACCENT_SOFT))
                .group_hover(|x| x.text_color(rgb(TEXT)))
                .eased_colors(MS_FAST),
        )
        .child(
            icon(Icon::External, 12., ACCENT_SOFT)
                .opacity(0.8)
                .group_hover(|x| x.opacity(1.))
                .eased(),
        )
        .child(txt(FS_XS, FAINT, url).flex_1().min_w(px(0.)).truncate())
}

/// 아래에 붙은 단추 줄(회신·분류가 같은 모양).
fn foot() -> View {
    view()
        .flex_none()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_5))
        .pt(sp(SP_3))
        .pb(px(18.))
        .border_t_1()
        .border_color(rgb(LINE))
}

/// 큰 단추 크기의 바쁜 단추(`busy()` 동안 도는 고리와 `doing` 글, 누름 막음).
fn busy_btn(
    idle: &'static str,
    doing: &'static str,
    kind: Btn,
    busy: impl Fn() -> bool + Clone + 'static,
) -> View {
    let b2 = busy.clone();
    btn_busy(
        move || if b2() { doing } else { idle }.to_string(),
        kind,
        busy,
    )
    .h(ht(H_BTN))
    .px(px(14.))
}

/// 아직 분류하지 않은 일: 오케스트레이터에게 맡기거나 바로 카드로.
fn triage_body(s: AppState, it: &IntakeItem, card: Memo<Option<String>>, busy: IntakeBusy) -> View {
    let id = it.id.clone();
    let id_dim = id.clone();
    let content = view()
        .flex_col()
        .gap(sp(SP_2))
        .px(sp(SP_5))
        .py(sp(SP_4))
        // 처리하는 중이면 내용이 한 단 흐려진다.
        .opacity(move || if busy.any(&id_dim) { 0.7f32 } else { 1. })
        .eased_ms(MS_FAST)
        .child(section("처리 방법"))
        .child(
            txt(
                FS_XS,
                FAINT,
                "오케스트레이터에게 맡기면 내용을 읽고 카드로 만들지 판단합니다. 카드로 만들면 원문 대신 짧은 요약만 워커에게 넘어갑니다. 타일을 단계 열로 끌어 놓아도 됩니다.",
            )
            .line_height(lh(17.))
            .number_of_lines(3),
        )
        .child(when(
            move || card.with(|c| c.is_some()),
            move || {
                view().flex_row().pt(sp(SP_1)).child(
                    btn_sm("카드 열기 →", Btn::Secondary).on_press(move || {
                        if let Some(c) = card.get_untracked() {
                            s.open_card(c)
                        }
                    }),
                )
            },
        ));
    let mut v = view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(scroll().flex_1().min_h(px(0.)).child(content));
    if it.state == "new" {
        let (p1, i1, i2, i3, i4) = (
            it.project.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
        );
        let it2 = it.clone();
        v = v.child(
            foot()
                .child(
                    busy_btn(
                        "오케스트레이터에게 맡기기",
                        "맡기는 중…",
                        Btn::Primary,
                        move || busy.is(&i1, Busy::Ask),
                    )
                    .flex_1()
                    .on_press(move || {
                        busy.mark(&i2, Busy::Ask);
                        s.send(Action::AskOrchestratorTriage {
                            project: p1.clone(),
                            id: i2.clone(),
                        })
                    }),
                )
                .child(
                    busy_btn(
                        "바로 카드로",
                        "만드는 중…",
                        Btn::Secondary,
                        move || busy.is(&i3, Busy::Card),
                    )
                    .on_press(move || {
                        busy.mark(&it2.id, Busy::Card);
                        triage_to_card(s, &it2)
                    }),
                )
                .child(btn("보관", Btn::Ghost).on_press(move || {
                    busy.mark(&i4, Busy::Archive);
                    s.send(Action::Archive(i4.clone()));
                    s.toast("보관했습니다", false);
                    s.close_side();
                })),
        );
    }
    v
}

/// 카드가 끝나 출처로 회신할 일: 회신을 적어 보내거나 회신 없이 닫는다.
fn reply_body(s: AppState, it: &IntakeItem, src: &str, card: Memo<Option<String>>) -> View {
    let can_reply = s
        .connectors
        .with_untracked(|v| v.iter().any(|c| c.name == it.connector && c.can_reply));
    let draft = s.draft(format!("intake:{}", it.id));
    // 리눅스·윈도우에서는 조합 중인 음절이 on_change에 오지 않는다. 보내기 단추를 누르면
    // 그 음절이 사라지므로 따로 들고 있다가 함께 보낸다.
    let composing = signal(String::new());
    let field = element_ref();
    let sent_to = src.to_string();
    let send = move || {
        let mut t = draft.get_untracked();
        t.push_str(&composing.get_untracked());
        if t.trim().is_empty() {
            return;
        }
        batch(|| {
            draft.set(String::new());
            composing.set(String::new());
        });
        field.commit_composition();
        s.toast(format!("{sent_to}에 회신을 보냈습니다"), false);
        s.send_reply(t.trim_end().to_string());
    };

    let mut main = view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .gap(px(10.))
        .px(sp(SP_5))
        .py(sp(SP_4))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(avatar(&vm::bot_look("orchestrator"), 22.))
                .child(txt(
                    FS_SUB,
                    FAINT,
                    if can_reply {
                        "회신을 적어 보내세요 · 보내기 전에 고칠 수 있습니다"
                    } else {
                        "이 출처는 회신을 보낼 수 없습니다 · 닫기만 할 수 있습니다"
                    },
                )),
        );
    if can_reply {
        let placeholder = if shows_shortcuts() {
            "회신 내용 · Enter 보내기 · Shift-Enter 줄바꿈"
        } else {
            "회신 내용"
        };
        main = main.child(
            field_frame()
                .flex_1()
                .flex_col()
                .min_h(px(120.))
                .p(px(14.))
                .child(
                    nsh_base::input()
                        .element_ref(&field)
                        .test_id("reply")
                        .multiline(true)
                        .submit_behavior(SubmitBehavior::Submit)
                        .return_key_type(ReturnKeyType::Send)
                        .placeholder(placeholder.to_string())
                        .value(draft)
                        .on_change(move |t: &str| draft.set(t.to_string()))
                        .on_composition_change(move |c: &Composition| {
                            composing.set(if c.composing {
                                c.text.clone()
                            } else {
                                String::new()
                            })
                        })
                        .on_submit({
                            let send = send.clone();
                            move |_: &str| send()
                        })
                        .on_key_press(move |k: &str| {
                            if k == "Escape" {
                                field.blur();
                            }
                        })
                        .flex_1()
                        .min_h(px(0.))
                        .text_size(fs(FS_BODY))
                        .text_color(rgb(TEXT))
                        .placeholder_color(rgb(FAINT))
                        .caret_color(rgb(ACCENT)),
                ),
        );
    }
    main = main.child(when(
        move || card.with(|c| c.is_some()),
        move || {
            rtxt(FS_MICRO, FAINT, move || {
                let c = card.get().unwrap_or_default();
                let t = s
                    .snap
                    .with(|x| x.card_by_path(&c).map(|x| x.title.clone()))
                    .unwrap_or(c);
                format!("카드 근거: {t}")
            })
        },
    ));

    let mut f = foot();
    if can_reply {
        f = f.child(
            btn(format!("{src}에 보내기"), Btn::Primary)
                .flex_1()
                .on_press(send),
        );
    }
    f = f.child(when(
        move || card.with(|c| c.is_some()),
        move || {
            btn("카드 보기", Btn::Secondary).on_press(move || {
                if let Some(c) = card.get_untracked() {
                    s.open_card(c)
                }
            })
        },
    ));
    let id = it.id.clone();
    f = f.child(btn("회신 없이 닫기", Btn::Ghost).on_press(move || {
        s.send(Action::CloseIntake(id.clone()));
        s.toast("회신 없이 닫았습니다", false);
        s.close_side();
    }));

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(main)
        .child(f)
}
