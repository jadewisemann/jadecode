//! 대화 그리기: 오케스트레이터 대화와 카드 대화가 함께 쓴다.
//!
//! - 사람 말은 오른쪽 말풍선, 봇 말은 얼굴 + 이름 + 본문(마크다운).
//! - 이어진 도구 호출은 한 줄 칩으로 접는다. 누르면 펼친다.
//! - 봇이 한 일(카드 만들기·봇 붙이기)은 행동 카드로 보이고, 누르면 그 카드를 연다.
//! - 권한 요청·질문은 대화 안에서 바로 답한다.
//! - 새 말은 살짝 떠오르며 나타나고, 봇이 일하는 동안 입력 중 점이 움직인다.

use super::*;
use jc_core::proto::InstanceState;
use parts::{btn_sm, txt, W_MEDIUM, W_SEMI};

/// 어느 대화인가.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope<'a> {
    Orchestrator(&'a str),
    Card(&'a str),
}

impl Workspace {
    /// 대화 본문. `wide`면 가운데 정렬한 읽기 폭(740px)으로 그린다.
    pub(super) fn chat_view(
        &self,
        snap: &BoardSnapshot,
        scope: Scope,
        scroll: &ScrollHandle,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending: std::collections::HashSet<u64> =
            snap.pending_permissions.iter().map(|p| p.seq).collect();
        let open_q = self.open_question_seqs();
        let now = now_ms();
        // 묶음·마크다운은 데이터가 바뀔 때만 다시 만든다(애니메이션은 매 프레임 그린다).
        let chat = self.chat_of(&match scope {
            Scope::Card(c) => vm::card_topic(c),
            Scope::Orchestrator(p) => format!("orch/{p}"),
        });
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .w_full()
            .when(wide, |d| d.max_w(px(740.)))
            .px(px(if wide { 24. } else { 20. }))
            .pt(px(24.))
            .pb(px(12.));

        for row in &chat.rows {
            col =
                match row {
                    vm::ChatRow::Human { seq, ts, text } => col.child(parts::rise_in(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(4.))
                            .child(
                                div()
                                    .max_w(relative(0.78))
                                    .px(px(14.))
                                    .py(px(10.))
                                    .rounded(px(16.))
                                    .rounded_br(px(4.))
                                    .bg(rgb(HUMAN_BUBBLE))
                                    .border_1()
                                    .border_color(rgba(alpha(ACCENT, 0.3)))
                                    .text_size(px(FS_BODY))
                                    .line_height(px(22.))
                                    .text_color(rgb(TEXT))
                                    .child(text.clone()),
                            )
                            .child(txt(11., FAINT).child(format::ago(now, *ts))),
                        ("h", *seq as usize),
                    )),
                    vm::ChatRow::System { seq, text, tone } => col.child(parts::rise_in(
                        div().flex().flex_row().justify_center().child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .max_w(relative(0.9))
                                .px(px(12.))
                                .py(px(4.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(LINE))
                                .text_size(px(12.))
                                .text_color(rgb(if *tone == "err" { 0xffadae } else { FAINT }))
                                .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(
                                    match *tone {
                                        "err" => RED,
                                        "warn" => AMBER,
                                        "ok" => GREEN,
                                        "muted" => LINE2,
                                        _ => ACCENT,
                                    },
                                )))
                                .child(div().min_w(px(0.)).truncate().child(text.clone()))
                                .children(
                                    chat.event(*seq)
                                        .map(|e| div().flex_none().child(format::ago(now, e.ts))),
                                ),
                        ),
                        ("s", *seq as usize),
                    )),
                    vm::ChatRow::Action(a) => {
                        let key = a.seq as usize;
                        col.child(parts::rise_in(
                            div()
                                .pl(px(42.))
                                .child(self.action_card(snap, a.clone(), cx)),
                            ("a", key),
                        ))
                    }
                    vm::ChatRow::Bot {
                        instance,
                        bot,
                        ts,
                        entries,
                    } => {
                        let look = vm::bot_look(bot);
                        let first = entries
                            .iter()
                            .find_map(|e| match e {
                                vm::ChatEntry::Text { seq, .. }
                                | vm::ChatEntry::Notice { seq, .. } => Some(*seq),
                                vm::ChatEntry::Tools { first_seq, .. } => Some(*first_seq),
                                vm::ChatEntry::Action(a) => Some(a.seq),
                                vm::ChatEntry::TurnEnd { .. } => None,
                            })
                            .unwrap_or(*ts);
                        let mut body =
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(8.))
                                        .child(
                                            txt(FS_SM, TEXT)
                                                .font_weight(W_SEMI)
                                                .child(look.name.clone()),
                                        )
                                        .child(txt(12., FAINT).child(format::ago(now, *ts)))
                                        .when(instance.len() > 2, |d| {
                                            d.child(txt(11., LINE2).font_family(MONO).child(
                                                instance.chars().take(6).collect::<String>(),
                                            ))
                                        }),
                                );
                        for en in entries {
                            body = body.child(
                                self.chat_entry(en, scope, &pending, &open_q, &chat, now, snap, cx),
                            );
                        }
                        col.child(parts::rise_in(
                            div()
                                .flex()
                                .flex_row()
                                .items_start()
                                .gap(px(12.))
                                .child(avatar(&look, 30.))
                                .child(body),
                            ("b", first as usize),
                        ))
                    }
                };
        }

        // 일하는 봇: 얼굴 옆에 입력 중 점.
        let busy: Vec<&crate::board::Instance> = snap
            .instances
            .iter()
            .filter(|i| i.is_active())
            .filter(|i| match scope {
                Scope::Card(c) => i.card.as_deref() == Some(c),
                Scope::Orchestrator(p) => i.is_orchestrator() && i.project == p,
            })
            .collect();
        for i in busy {
            let look = vm::bot_look(&i.bot);
            col = col.child(parts::rise_in(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(avatar_mood(&look, vm::Mood::Work, 30.))
                    .child(parts::typing_dots(&format!("typing-{}", i.id)))
                    .child(txt(12., FAINT).child(
                        if i.live_state() == Some(InstanceState::Starting) {
                            format!("{}가 들어오는 중입니다", look.name)
                        } else {
                            format!("{}가 일하는 중입니다", look.name)
                        },
                    )),
                ElementId::Name(format!("busy-{}", i.id).into()),
            ));
        }

        let id: &'static str = match scope {
            Scope::Orchestrator(_) => "orch-thread",
            Scope::Card(_) => "card-thread",
        };
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(col)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn chat_entry(
        &self,
        en: &vm::ChatEntry,
        scope: Scope,
        pending: &std::collections::HashSet<u64>,
        open_q: &std::collections::HashSet<u64>,
        chat: &ChatCache,
        now: u64,
        snap: &BoardSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match en {
            vm::ChatEntry::Text { seq, text } => match chat.md.get(seq) {
                Some(b) => md_blocks_view(b, true),
                None => md_view(text, true),
            }
            .into_any_element(),
            vm::ChatEntry::Action(a) => self.action_card(snap, a.clone(), cx).into_any_element(),
            vm::ChatEntry::Tools { first_seq, lines } => {
                let first_seq = *first_seq;
                let open = self.open_tools.contains(&first_seq);
                let n = lines.len();
                let mut b = div().flex().flex_col().gap(px(4.)).child(
                    div()
                        .id(("tools", first_seq as usize))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .max_w_full()
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(LINE))
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(SURF)).text_color(rgb(TEXT)))
                        .child(if open { "▾" } else { "▸" })
                        .child(div().flex_none().child(format!("도구 {n}개 사용")))
                        .when(!open, |d| {
                            d.child(
                                div()
                                    .min_w(px(0.))
                                    .font_family(MONO)
                                    .text_size(px(11.5))
                                    .text_color(rgb(FAINT))
                                    .truncate()
                                    .child(lines.last().cloned().unwrap_or_default()),
                            )
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                            if !this.open_tools.remove(&first_seq) {
                                this.open_tools.insert(first_seq);
                            }
                            cx.notify();
                        })),
                );
                if open {
                    let mut list = div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(BG))
                        .border_1()
                        .border_color(rgb(LINE));
                    for l in lines.iter() {
                        list = list.child(
                            txt(11.5, MUTED)
                                .font_family(MONO)
                                .truncate()
                                .child(format!("› {l}")),
                        );
                    }
                    b = b.child(parts::rise_in(list, ("tools-open", first_seq as usize)));
                }
                b.into_any_element()
            }
            vm::ChatEntry::TurnEnd { text, tone } => {
                txt(11.5, if *tone == "err" { RED } else { FAINT })
                    .child(text.clone())
                    .into_any_element()
            }
            vm::ChatEntry::Notice {
                seq,
                kind,
                head,
                text,
                tone,
            } => {
                let (seq, tone) = (*seq, *tone);
                let is_perm = kind == kind::PERMISSION_REQUESTED;
                let live =
                    (is_perm && pending.contains(&seq)) || (!is_perm && open_q.contains(&seq));
                let accent = tone_color(tone);
                let when = chat.event(seq).map(|e| format::ago(now, e.ts));
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .max_w(px(560.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .bg(rgb(if live && tone == "warn" {
                        0x1c1a14
                    } else {
                        SURF
                    }))
                    .border_1()
                    .border_color(rgba(alpha(accent, if live { 0.35 } else { 0.2 })))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .text_size(px(FS_XS))
                            .child(
                                div()
                                    .font_weight(W_SEMI)
                                    .text_color(rgb(accent))
                                    .child(head.clone()),
                            )
                            .children(when.map(|w| div().text_color(rgb(FAINT)).child(w)))
                            .when(!live && (is_perm || kind == kind::MSG_ASK), |d| {
                                d.child(div().text_color(rgb(FAINT)).child("· 처리됨"))
                            }),
                    );
                if is_perm {
                    card = card.child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(10.))
                            .bg(rgb(BG))
                            .border_1()
                            .border_color(rgb(LINE))
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(rgb(TEXT))
                            .child(text.clone()),
                    );
                } else {
                    card = card.child(match chat.md.get(&seq) {
                        Some(b) => md_blocks_view(b, true),
                        None => md_view(text, true),
                    });
                }
                if live && is_perm {
                    card = card.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(btn_sm(("allow", seq as usize), "승인", Btn::Ok).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::ResolvePermission { seq, allow: true });
                                    cx.notify();
                                }),
                            ))
                            .child(btn_sm(("deny", seq as usize), "거절", Btn::No).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::ResolvePermission { seq, allow: false });
                                    cx.notify();
                                }),
                            )),
                    );
                } else if live && kind == kind::MSG_ASK {
                    if let Some(e) = chat.event(seq) {
                        let opts = vm::ask_options(e);
                        if !opts.is_empty() {
                            let mut row = div().flex().flex_row().flex_wrap().gap(px(8.));
                            for (k, o) in opts.into_iter().enumerate() {
                                let ev = e.clone();
                                let label = o.clone();
                                row = row.child(
                                    btn_sm(("opt", seq as usize * 8 + k), o, Btn::Secondary)
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _w, cx| {
                                                this.answer(&ev, label.clone(), cx)
                                            },
                                        )),
                                );
                            }
                            card = card.child(row);
                        }
                        let hint = match scope {
                            Scope::Card(_) => "아래 칸에 적어 답할 수도 있습니다",
                            Scope::Orchestrator(_) => "아래 칸에 적어 답할 수도 있습니다",
                        };
                        card = card.child(txt(11.5, FAINT).child(hint));
                    }
                }
                card.into_any_element()
            }
        }
    }

    /// 행동 카드: 아이콘 + 한 일 + 카드 제목 + →. 누르면 그 카드를 연다.
    pub(super) fn action_card(
        &self,
        snap: &BoardSnapshot,
        a: vm::ChatAction,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (glyph, color) = match a.icon {
            "bot" => ("W", TEAL),
            "stage" => ("›", BLUE),
            "intake" => ("↘", AMBER),
            _ => ("▤", ACCENT),
        };
        let title = a
            .card
            .as_deref()
            .and_then(|c| snap.card_by_path(c))
            .map(|c| c.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                if a.title.is_empty() {
                    a.card
                        .as_deref()
                        .and_then(|c| c.rsplit('/').next())
                        .unwrap_or("")
                        .to_string()
                } else {
                    a.title.clone()
                }
            });
        let stage = a
            .card
            .as_deref()
            .and_then(|c| snap.card_by_path(c))
            .map(|c| format::stage_label(&c.stage));
        let card = a.card.clone();
        div()
            .id(("act", a.seq as usize))
            .flex()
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
            .when(card.is_some(), |d| {
                d.cursor_pointer()
                    .hover(|s| s.border_color(rgb(LINE2)).bg(rgb(RAISED)))
            })
            .child(parts::icon_box(glyph, color))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(txt(FS_XS, FAINT).child(match stage {
                        Some(s) => format!("{} · {s}", a.verb),
                        None => a.verb.clone(),
                    }))
                    .child(
                        txt(FS_UI, TEXT)
                            .font_weight(W_MEDIUM)
                            .truncate()
                            .child(title),
                    ),
            )
            .children(card.is_some().then(|| txt(FS_BODY, FAINT).child("→")))
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                if let Some(c) = card.clone() {
                    this.card_tab = CardTab::Thread;
                    this.open_card(c, cx);
                }
            }))
    }

    /// 입력 상자: 둥근 상자 안에 글칸과 보내기 단추. 초점이 있으면 강조색 고리.
    pub(super) fn composer_box(
        &self,
        input: &Entity<TextInput>,
        id: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
        on_send: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Div {
        let focused = input.focus_handle(cx).is_focused(window);
        let empty = input.read(cx).is_empty();
        div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.))
            .pl(px(16.))
            .pr(px(6.))
            .py(px(6.))
            .rounded(px(14.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(if focused {
                rgba(alpha(ACCENT, 0.6))
            } else {
                rgba(alpha(LINE2, 1.0))
            })
            .when(focused, |d| d.shadow(parts::ring(ACCENT, 0.14, 4.)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .py(px(8.))
                    .text_size(px(FS_BODY))
                    .child(input.clone()),
            )
            .child(
                div()
                    .id(id)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(36.))
                    .rounded(px(10.))
                    .bg(rgb(if empty { RAISED } else { ACCENT }))
                    .text_color(rgb(if empty { FAINT } else { ON_ACCENT }))
                    .text_size(px(16.))
                    .font_weight(W_SEMI)
                    .cursor_pointer()
                    .when(!empty, |d| d.hover(|s| s.bg(rgb(ACCENT_HOVER))))
                    .child("↑")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        on_send(this, cx);
                        cx.notify();
                    })),
            )
    }
}

/// 마크다운을 대화용으로 그린다. `compact`면 대화 글 크기와 줄 간격.
pub(super) fn md_view(md: &str, compact: bool) -> Div {
    md_blocks_view(&vm::display_blocks(md), compact)
}

/// 미리 나눈 블록(`vm::display_blocks`)을 그린다.
pub(super) fn md_blocks_view(blocks: &[MdBlock], compact: bool) -> Div {
    let body = FS_BODY;
    let lh = px(if compact { 23. } else { 24. });
    let mut col = div().flex().flex_col().gap(px(8.)).min_w(px(0.));
    for b in blocks {
        col = col.child(match b {
            MdBlock::Heading(l, t) => txt(
                match l {
                    1 => 17.,
                    2 => 15.5,
                    _ => 14.5,
                },
                TEXT,
            )
            .font_weight(W_SEMI)
            .pt(px(4.))
            .child(t.clone()),
            MdBlock::Para(t) => txt(body, BODY).line_height(lh).child(t.clone()),
            MdBlock::Bullet(ind, t) => div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .pl(px(4. + 14. * *ind as f32))
                .text_size(px(body))
                .line_height(lh)
                .text_color(rgb(BODY))
                .child(div().flex_none().text_color(rgb(FAINT)).child("•"))
                .child(div().flex_1().min_w(px(0.)).child(t.clone())),
            MdBlock::Check(done, t) => div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .text_size(px(body))
                .line_height(lh)
                .text_color(rgb(if *done { MUTED } else { BODY }))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(if *done { GREEN } else { FAINT }))
                        .child(if *done { "☑" } else { "☐" }),
                )
                .child(div().flex_1().min_w(px(0.)).child(t.clone())),
            MdBlock::Code(lines) => {
                let mut c = div()
                    .id("code")
                    .flex()
                    .flex_col()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .font_family(MONO)
                    .text_size(px(12.))
                    .text_color(rgb(TEXT))
                    .overflow_x_scroll();
                for l in lines {
                    c = c.child(div().whitespace_nowrap().child(if l.is_empty() {
                        " ".to_string()
                    } else {
                        l.clone()
                    }));
                }
                div().child(c)
            }
            MdBlock::Quote(t) => div()
                .pl(px(12.))
                .border_l_2()
                .border_color(rgb(LINE2))
                .text_size(px(body))
                .text_color(rgb(MUTED))
                .child(t.clone()),
            MdBlock::Rule => div().h(px(1.)).bg(rgb(LINE)),
        });
    }
    col
}
