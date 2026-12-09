//! 보드(칸반)와 오른쪽 패널(카드 · 들어온 일 · 회신), 첫 실행 화면.

use super::chat::{md_view, Scope};
use super::pages::{head_title, page_head};
use super::*;
use jc_core::proto::{CardStatus, InstanceState};
use parts::{btn, btn_sm, pill, seg, seg_item, txt, W_BOLD, W_MEDIUM, W_SEMI};

/// 종료 조건 줄들: 상태 표시 · 종류 · 값 · 상태 설명(카드 패널·확인 요청).
/// `approve`가 있으면 기다리는 사람 승인 줄 끝에 붙인다.
pub(super) fn gate_list(rows: &[vm::GateRow], mut approve: Option<AnyElement>) -> Div {
    let mut list = div().flex().flex_col().gap(px(2.));
    let human = vm::gate_label("human");
    for r in rows {
        let act = (r.label == human && r.state == vm::GateState::Unmet)
            .then(|| approve.take())
            .flatten();
        // (표시 글자, 표시 색, 설명 색)
        let (glyph, mark, fg) = match r.state {
            vm::GateState::Met => ("✓", GREEN, 0x86e2b6),
            vm::GateState::Failed => ("✕", RED, 0xffadae),
            vm::GateState::Unmet => ("", AMBER, 0xffd08a),
            vm::GateState::NotRun => ("", FAINT, FAINT),
        };
        let filled = matches!(r.state, vm::GateState::Met | vm::GateState::Failed);
        let dot = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(15.))
            .rounded_full()
            .text_size(px(9.5))
            .font_weight(W_BOLD)
            .text_color(rgb(mark))
            .when(filled, |d| d.bg(rgba(alpha(mark, 0.2))))
            .when(!filled, |d| {
                d.border_1()
                    .border_color(rgba(alpha(mark, 0.85)))
                    .when(r.state == vm::GateState::NotRun, |d| d.border_dashed())
            })
            .child(glyph);
        let is_cmd = r.label == vm::gate_label("command");
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .h(px(22.))
            .child(dot)
            .child(
                txt(FS_SM, if filled { MUTED } else { TEXT })
                    .flex_none()
                    .child(r.label.clone()),
            )
            .children((!r.arg.is_empty()).then(|| {
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(rgb(FAINT))
                    .when(is_cmd, |d| d.font_family(MONO).text_size(px(12.)))
                    .when(!is_cmd, |d| d.text_size(px(FS_SM)))
                    .child(r.arg.clone())
            }))
            .child(div().flex_1().min_w(px(8.)))
            .child(
                txt(FS_XS, fg)
                    .flex_none()
                    .whitespace_nowrap()
                    .child(r.detail.clone()),
            )
            .children(act);
        list = list.child(row);
        // 실패한 명령은 왜 실패했는지 한 줄(출력 마지막 줄).
        if !r.output.is_empty() {
            list = list.child(
                div()
                    .pl(px(23.))
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .text_color(rgb(FAINT))
                    .child(r.output.clone()),
            );
        }
    }
    list
}

/// 채운 조건을 접은 한 줄(`✓ 명령 · 완료 보고`). 조건 줄과 같은 들여쓰기.
fn gate_folded(summary: String) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .h(px(22.))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(15.))
                .rounded_full()
                .text_size(px(9.5))
                .font_weight(W_BOLD)
                .text_color(rgb(GREEN))
                .bg(rgba(alpha(GREEN, 0.2)))
                .child("✓"),
        )
        .child(txt(FS_SM, MUTED).min_w(px(0.)).truncate().child(summary))
        .child(div().flex_1().min_w(px(8.)))
        .child(txt(FS_XS, 0x86e2b6).flex_none().child("채움"))
}

/// 조건 줄 안에 들어가는 작은 승인 단추. 보내고 답을 기다리는 동안은 누를 수 없다.
fn gate_approve_btn(id: &'static str, busy: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .h(px(22.))
        .px(px(9.))
        .rounded(px(7.))
        .bg(rgba(alpha(GREEN, 0.16)))
        .border_1()
        .border_color(rgba(alpha(GREEN, 0.35)))
        .text_size(px(FS_XS))
        .font_weight(W_MEDIUM)
        .text_color(rgb(0x7fe0b2))
        .whitespace_nowrap()
        .when(busy, |d| d.opacity(0.6))
        .when(!busy, |d| {
            d.cursor_pointer().hover(|s| s.bg(rgba(alpha(GREEN, 0.26))))
        })
        .child(if busy {
            "승인 중…"
        } else {
            "승인하기"
        })
}

/// 남은 조건이 있는 '다음 단계' 단추: 흐리게 그리고 남은 수를 붙인다.
/// 눌러도 되며, 그러면 서버가 다시 확인하고 거절하면 무엇이 남았는지 알려 준다.
fn btn_gated(id: &'static str, left: usize) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(11.))
        .rounded(px(9.))
        .border_1()
        .border_color(rgb(LINE))
        .text_size(px(FS_SUB))
        .font_weight(W_MEDIUM)
        .text_color(rgb(FAINT))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(LINE2)).text_color(rgb(MUTED)))
        .child("다음 단계")
        .child(
            div()
                .text_size(px(FS_XS))
                .text_color(rgb(0xffd08a))
                .child(format!("{left}개 남음")),
        )
}

/// 열 머리: 이름 · 개수 · (바깥 루프면) 꼬리표.
fn col_head(label: impl Into<SharedString>, n: usize, zone: Option<&'static str>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .px(px(4.))
        .child(txt(FS_SM, TEXT).font_weight(W_SEMI).child(label.into()))
        .child(txt(12., FAINT).child(n.to_string()))
        .children(zone.map(|z| {
            div()
                .ml_auto()
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(rgba(alpha(ACCENT, 0.14)))
                .text_size(px(11.))
                .font_weight(W_SEMI)
                .text_color(rgb(ACCENT_SOFT))
                .child(z)
        }))
}

/// 열 바탕. 바깥 루프는 점선 테두리.
fn col_body(outer: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(8.))
        .min_h(px(120.))
        .rounded(px(14.))
        .bg(rgba(alpha(SURF, 0.55)))
        .border_1()
        .border_color(rgb(if outer { 0x3a3560 } else { LINE }))
        .when(outer, |d| d.border_dashed())
}

/// 칸반 카드 바탕.
fn tile(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(11.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { LINE }))
        .when(selected, |d| d.shadow(parts::ring(ACCENT, 0.22, 3.)))
        .when(!selected, |d| {
            d.hover(|s| s.border_color(rgb(LINE2)).bg(rgb(RAISED)))
        })
        .cursor_pointer()
}

impl Workspace {
    /// 카드 하나의 얼굴들: 붙어 있는 봇(없으면 마지막에 말한 봇)과 그 표정.
    fn card_faces(
        &self,
        snap: &BoardSnapshot,
        c: &CardData,
        needs: bool,
    ) -> Vec<(vm::BotLook, vm::Mood)> {
        let mut v: Vec<(vm::BotLook, vm::Mood)> = snap
            .instances_of(&c.path)
            .into_iter()
            .filter(|i| !i.is_orchestrator())
            .map(|i| {
                (
                    vm::bot_look(&i.bot),
                    vm::mood_of(&c.status, needs, Some(&i.state)),
                )
            })
            .collect();
        if v.is_empty() {
            // 마지막 말에는 보통 `bot`이 없다: 말한 인스턴스로 찾는다(오케스트레이터는 카드 얼굴이 아니다).
            if let Some(b) = c
                .last
                .as_ref()
                .and_then(|l| vm::speaker_bot(l, &snap.instances))
                .filter(|b| b != "orchestrator")
            {
                v.push((vm::bot_look(&b), vm::mood_of(&c.status, needs, None)));
            }
        }
        v
    }

    pub(super) fn board_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let att = self.attention_map();
        let project = self.project.as_deref();
        let in_scope = |c: &&CardData| project.is_none_or(|p| c.project == p);
        let total = snap.cards.iter().filter(in_scope).count();
        let working = snap
            .cards
            .iter()
            .filter(in_scope)
            .filter(|c| att.get(&c.path) == Some(&Attention::Running))
            .count();
        let waiting = snap
            .cards
            .iter()
            .filter(in_scope)
            .filter(|c| att.get(&c.path) == Some(&Attention::NeedsYou))
            .count();
        let title = match project {
            Some(p) => project_label(&snap, p),
            None => "모든 프로젝트".to_string(),
        };
        let on = self.only_waiting;
        let head = page_head()
            .child(head_title(
                title,
                Some(format!("카드 {total}장 · 진행 중 {working}")),
            ))
            .child(div().flex_1())
            .child(
                div()
                    .id("only-waiting")
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px(px(11.))
                    .rounded(px(9.))
                    .border_1()
                    .text_size(px(FS_SUB))
                    .font_weight(W_MEDIUM)
                    .cursor_pointer()
                    .when(on, |d| {
                        d.bg(rgba(alpha(AMBER, 0.14)))
                            .border_color(rgba(alpha(AMBER, 0.6)))
                            .text_color(rgb(0xffd08a))
                    })
                    .when(!on && waiting > 0, |d| {
                        d.border_color(rgba(alpha(AMBER, 0.5)))
                            .text_color(rgb(AMBER))
                            .hover(|s| s.bg(rgba(alpha(AMBER, 0.08))))
                    })
                    .when(!on && waiting == 0, |d| {
                        d.border_color(rgb(LINE)).text_color(rgb(FAINT))
                    })
                    .child(if on {
                        "모든 카드 보기".to_string()
                    } else if waiting > 0 {
                        format!("나를 기다리는 일 {waiting}")
                    } else {
                        "나를 기다리는 일 없음".to_string()
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.only_waiting = !this.only_waiting;
                        cx.notify();
                    })),
            )
            .child(
                btn_sm("board-new", "+ 카드", Btn::Secondary).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.open_modal(Modal::NewCard, window, cx),
                )),
            );

        let side: Option<AnyElement> = match &self.side {
            Side::Card
                if self
                    .selected_card
                    .as_ref()
                    .is_some_and(|p| snap.card_by_path(p).is_some()) =>
            {
                Some(self.card_pane(cx))
            }
            Side::Intake(id) => Some(self.intake_pane(id, cx)),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(self.kanban_view(cx)),
                    )
                    .children(side.map(|p| {
                        parts::slide_in(
                            div()
                                .flex_none()
                                .w(px(440.))
                                .h_full()
                                .bg(rgb(PANEL))
                                .border_l_1()
                                .border_color(rgb(LINE))
                                .child(p),
                            ("panel", self.side_epoch as usize),
                        )
                    })),
            )
            .into_any_element()
    }

    fn kanban_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let att = self.attention_map();
        let stages = vm::ordered_stages(&snap, self.project.as_deref());
        let project = self.project.as_deref();
        let pick = |state: &str| -> Vec<IntakeItem> {
            self.intake
                .iter()
                .filter(|i| i.state == state && project.is_none_or(|p| i.project == p))
                .cloned()
                .collect()
        };
        let mut row = div()
            .id("kanban")
            .flex()
            .flex_row()
            .items_start()
            .gap(px(12.))
            .px(px(20.))
            .py(px(18.))
            .size_full()
            .overflow_x_scroll();

        row = row.child(self.intake_column(true, pick("new"), cx));

        for (si, stage) in stages.iter().enumerate() {
            let cards: Vec<CardData> = snap
                .stage_cards(project, stage)
                .into_iter()
                .filter(|c| !self.only_waiting || att.get(&c.path) == Some(&Attention::NeedsYou))
                .cloned()
                .collect();
            let target = stage.clone();
            let mut body = col_body(false);
            if cards.is_empty() {
                body = body.child(txt(12., LINE2).px(px(6.)).py(px(8.)).child("비어 있습니다"));
            }
            for c in cards.iter() {
                body = body.child(self.card_tile(&snap, c, &att, cx));
            }
            row = row.child(
                div()
                    .id(("col", si))
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(8.))
                    .w(px(236.))
                    .rounded(px(14.))
                    .drag_over::<DragCard>(|st, _, _, _| st.bg(rgba(alpha(ACCENT, 0.06))))
                    .drag_over::<DragIntake>(|st, _, _, _| st.bg(rgba(alpha(ACCENT, 0.06))))
                    .on_drop(cx.listener(move |this, d: &DragCard, _w, cx| {
                        if d.stage != target {
                            this.send(Action::MoveStage {
                                card: d.path.clone(),
                                from: d.stage.clone(),
                                stage: target.clone(),
                            });
                        }
                        cx.notify();
                    }))
                    .on_drop(cx.listener(|this, d: &DragIntake, _w, cx| {
                        // 들어온 일을 안쪽 루프로: 짧은 요약만 담은 카드를 만들고 워커를 붙인다.
                        this.send(Action::TriageToCard {
                            id: d.id.clone(),
                            title: d.title.clone(),
                            brief: d.brief.clone(),
                            start: true,
                            project: d.project.clone(),
                            agent: this.agent_choice.clone(),
                        });
                        this.toast("카드로 만들고 워커를 붙였습니다", false);
                        cx.notify();
                    }))
                    .child(col_head(format::stage_label(stage), cards.len(), None))
                    .child(body),
            );
        }

        row = row.child(self.intake_column(false, pick("reply_pending"), cx));
        row.into_any_element()
    }

    fn card_tile(
        &self,
        snap: &BoardSnapshot,
        c: &CardData,
        att: &HashMap<String, Attention>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected_card.as_deref() == Some(&c.path);
        let needs = att.get(&c.path) == Some(&Attention::NeedsYou);
        let running = att.get(&c.path) == Some(&Attention::Running);
        let faces = self.card_faces(snap, c, needs);
        let path = c.path.clone();
        let drag = DragCard {
            path: c.path.clone(),
            title: c.title.clone(),
            stage: c.stage.clone(),
        };
        let mut foot = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(rgb(FAINT));
        for (look, m) in faces.iter().take(3) {
            foot = foot.child(avatar_mood(look, *m, 22.));
        }
        foot = foot.child(if running {
            parts::pill_live(
                ElementId::Name(format!("live-{}", c.path).into()),
                "일하는 중",
            )
        } else {
            status_pill(&c.status, needs)
        });
        if let Some(pr) = &c.pr {
            foot = foot.child(pr_badge(pr, format!("tile-pr-{}", c.path)));
        }
        foot = foot.child(div().flex_1()).children(
            c.last
                .as_ref()
                .map(|l| div().flex_none().child(format::ago(now_ms(), l.ts))),
        );
        let key: SharedString = format!("tile-{}", c.path).into();
        parts::rise_in(
            div().flex().flex_col().w_full().child(
                tile(ElementId::Name(key), selected)
                    .on_drag(drag, |d, _offset, _w, cx| {
                        let t = d.title.clone();
                        cx.new(|_| DragPreview(t))
                    })
                    .child(
                        txt(FS_UI, TEXT)
                            .font_weight(W_MEDIUM)
                            .line_height(px(19.))
                            .child(c.title.clone()),
                    )
                    .children(c.last.as_ref().map(|l| {
                        let (w, t) = vm::chat_preview(l);
                        txt(FS_SUB, MUTED)
                            .line_height(px(18.))
                            .line_clamp(2)
                            .child(format!("{w} · {t}"))
                    }))
                    .child(foot)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.open_card(path.clone(), cx)
                    })),
            ),
            ElementId::Name(format!("tile-in-{}", c.path).into()),
        )
        .into_any_element()
    }

    /// 바깥 루프 열: 들어온 일(위에 메모 칸) 또는 회신 대기.
    fn intake_column(
        &self,
        incoming: bool,
        items: Vec<IntakeItem>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = col_body(true);
        if incoming {
            body = body.child(
                div()
                    .flex()
                    .flex_none()
                    .w_full()
                    .child(self.memo_input.clone()),
            );
        }
        if items.is_empty() {
            body = body.child(
                txt(12., FAINT)
                    .px(px(6.))
                    .py(px(6.))
                    .line_height(px(18.))
                    .child(if !incoming {
                        "카드가 끝나 출처로 회신할 일이 생기면 여기에 옵니다."
                    } else if self.connectors.is_empty() {
                        "메모를 적거나 설정에서 Slack을 연결하면 새 일이 여기에 쌓입니다."
                    } else {
                        "새로 들어온 일이 없습니다."
                    }),
            );
        }
        let snap = self.snap();
        for (i, it) in items.iter().enumerate() {
            let src = if it.connector.is_empty() {
                it.source.clone()
            } else {
                it.connector.clone()
            };
            let src = if it.from.is_empty() {
                src
            } else {
                format!("{src} · {}", it.from)
            };
            let iid = it.id.clone();
            let open = self.side == Side::Intake(it.id.clone());
            let drag = DragIntake {
                id: it.id.clone(),
                title: it.title.clone(),
                brief: vm::default_brief(&it.body, &it.title),
                project: it.project.clone(),
            };
            // 오케스트레이터가 이 항목을 분류하는 중인가(맡긴 뒤 일하는 중).
            let triaging = snap.instances.iter().any(|x| {
                x.is_orchestrator()
                    && x.project == it.project
                    && x.live_state() == Some(InstanceState::Busy)
            });
            let mut t = tile((if incoming { "kc-new" } else { "kc-reply" }, i), open)
                .when(incoming, |d| {
                    d.on_drag(drag, |d, _offset, _w, cx| {
                        let t = d.title.clone();
                        cx.new(|_| DragPreview(t))
                    })
                })
                .child(
                    txt(FS_XS, if incoming { ACCENT_SOFT } else { AMBER })
                        .font_weight(W_SEMI)
                        .truncate()
                        .child(if incoming {
                            src
                        } else {
                            format!("{src} 로 회신")
                        }),
                )
                .child(
                    txt(FS_UI, TEXT)
                        .font_weight(W_MEDIUM)
                        .line_height(px(19.))
                        .line_clamp(2)
                        .child(it.title.clone()),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.open_intake(iid.clone());
                    cx.notify();
                }));
            if incoming {
                let (i1, p1) = (it.id.clone(), it.project.clone());
                let (i2, p2, t2, b2) = (
                    it.id.clone(),
                    it.project.clone(),
                    it.title.clone(),
                    vm::default_brief(&it.body, &it.title),
                );
                let i3 = it.id.clone();
                t =
                    t.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.))
                            .child(btn_sm(("ik-orch", i), "맡기기", Btn::Primary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.send(Action::AskOrchestratorTriage {
                                        project: p1.clone(),
                                        id: i1.clone(),
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(btn_sm(("ik-card", i), "카드로", Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.send(Action::TriageToCard {
                                        id: i2.clone(),
                                        title: t2.clone(),
                                        brief: b2.clone(),
                                        start: true,
                                        project: p2.clone(),
                                        agent: this.agent_choice.clone(),
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(btn_sm(("ik-arch", i), "보관", Btn::Ghost).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.send(Action::Archive(i3.clone()));
                                    cx.notify();
                                }),
                            )),
                    );
                let _ = triaging;
            } else {
                t = t.child(div().flex().flex_row().child(pill("회신 대기", Tone::Wait)));
            }
            body = body.child(parts::rise_in(
                div().flex().flex_col().w_full().child(t),
                ElementId::Name(format!("ik-in-{}", it.id).into()),
            ));
        }
        if incoming {
            body = body.child(
                div()
                    .id("ik-sync")
                    .px(px(6.))
                    .pt(px(2.))
                    .text_size(px(12.))
                    .text_color(rgb(FAINT))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .cursor_pointer()
                    .child("지금 동기화")
                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.send(Action::SyncConnectors(None));
                        this.send(Action::LoadIntake);
                        this.toast("연결된 출처를 동기화하는 중입니다", false);
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .w(px(248.))
            .child(col_head(
                if incoming {
                    "들어온 일"
                } else {
                    "회신 대기"
                },
                items.len(),
                None,
            ))
            .child(body)
            .into_any_element()
    }

    fn close_btn(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("side-close")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(8.))
            .text_size(px(16.))
            .text_color(rgb(FAINT))
            .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            .cursor_pointer()
            .child("×")
            .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                this.close_side();
                cx.notify();
            }))
    }

    /// 오른쪽 칸: 들어온 일 하나 또는 회신 초안.
    fn intake_pane(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(it) = self.intake.iter().find(|i| i.id == id).cloned() else {
            return parts::empty("항목이 없습니다", "이미 처리했거나 보관한 일입니다.")
                .into_any_element();
        };
        let reply = it.state == "reply_pending";
        let src = if it.connector.is_empty() {
            it.source.clone()
        } else {
            it.connector.clone()
        };
        let head = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(20.))
            .pt(px(16.))
            .pb(px(14.))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(txt(FS_SUB, FAINT).flex_1().child(if reply {
                        format!("회신 · {src} · 원래 스레드에 답합니다")
                    } else {
                        format!("들어온 일 · {src} · {}", format::ago(now_ms(), it.ts))
                    }))
                    .child(self.close_btn(cx)),
            )
            .child(
                txt(FS_PANEL_TITLE, TEXT)
                    .font_weight(W_BOLD)
                    .line_height(px(23.))
                    .child(it.title.clone()),
            )
            .children((!it.body.is_empty()).then(|| {
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(BG))
                    .border_1()
                    .border_color(rgb(LINE))
                    .text_size(px(FS_SM))
                    .text_color(rgb(MUTED))
                    .line_height(px(20.))
                    .children(
                        (!it.from.is_empty())
                            .then(|| txt(FS_SM, TEXT).font_weight(W_SEMI).child(it.from.clone())),
                    )
                    .child(it.body.chars().take(800).collect::<String>())
            }))
            .children(
                (!it.url.is_empty()).then(|| txt(12., FAINT).truncate().child(it.url.clone())),
            );

        let id1 = it.id.clone();
        let body: AnyElement = if reply {
            let can_reply = self
                .connectors
                .iter()
                .any(|c| c.name == it.connector && c.can_reply);
            let card = it.card.clone();
            let i2 = it.id.clone();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(10.))
                        .px(px(20.))
                        .py(px(16.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .child(avatar(&vm::bot_look("orchestrator"), 22.))
                                .child(txt(FS_SUB, FAINT).child(if can_reply {
                                    "회신을 적어 보내세요 · 보내기 전에 고칠 수 있습니다"
                                } else {
                                    "이 출처는 회신을 보낼 수 없습니다 · 닫기만 할 수 있습니다"
                                })),
                        )
                        .when(can_reply, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_h(px(120.))
                                    .p(px(14.))
                                    .rounded(px(12.))
                                    .bg(rgb(SURF))
                                    .border_1()
                                    .border_color(rgba(alpha(ACCENT, 0.6)))
                                    .shadow(parts::ring(ACCENT, 0.12, 4.))
                                    .text_size(px(FS_BODY))
                                    .child(self.reply_input.clone()),
                            )
                        })
                        .children(card.clone().map(|c| {
                            let t = self
                                .snap()
                                .card_by_path(&c)
                                .map(|x| x.title.clone())
                                .unwrap_or(c.clone());
                            txt(12.5, FAINT).child(format!("카드 근거: {t}"))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.))
                        .px(px(20.))
                        .pt(px(12.))
                        .pb(px(18.))
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .when(can_reply, |d| {
                            d.child(
                                btn("reply-send", format!("{src}에 보내기"), Btn::Primary)
                                    .flex_1()
                                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                                        let text = this.reply_input.read(cx).text();
                                        if !text.trim().is_empty() {
                                            this.send_reply(text, cx);
                                        }
                                    })),
                            )
                        })
                        .children(card.map(|c| {
                            btn("reply-card", "카드 보기", Btn::Secondary).on_click(cx.listener(
                                move |this, _: &ClickEvent, _w, cx| this.open_card(c.clone(), cx),
                            ))
                        }))
                        .child(btn("reply-close", "회신 없이 닫기", Btn::Ghost).on_click(
                            cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                this.send(Action::CloseIntake(i2.clone()));
                                this.close_side();
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element()
        } else {
            let (p1, i1) = (it.project.clone(), id1.clone());
            let (i2, p2, t2, b2) = (
                it.id.clone(),
                it.project.clone(),
                it.title.clone(),
                vm::default_brief(&it.body, &it.title),
            );
            let i3 = it.id.clone();
            let card = it.card.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .child(txt(FS_SUB, FAINT).line_height(px(19.)).child(
                    "오케스트레이터에게 맡기면 내용을 읽고 카드로 만들지 판단합니다. 카드로 만들면 원문 대신 짧은 요약만 워커에게 넘어갑니다. 타일을 단계 열로 끌어 놓아도 됩니다.",
                ))
                .when(it.state == "new", |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(
                                btn("ip-orch", "오케스트레이터에게 맡기기", Btn::Primary).on_click(
                                    cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                        this.send(Action::AskOrchestratorTriage {
                                            project: p1.clone(),
                                            id: i1.clone(),
                                        });
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(btn("ip-card", "바로 카드로", Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::TriageToCard {
                                        id: i2.clone(),
                                        title: t2.clone(),
                                        brief: b2.clone(),
                                        start: true,
                                        project: p2.clone(),
                                        agent: this.agent_choice.clone(),
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(btn("ip-arch", "보관", Btn::Ghost).on_click(cx.listener(
                                move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::Archive(i3.clone()));
                                    this.close_side();
                                    cx.notify();
                                },
                            ))),
                    )
                })
                .children(card.map(|c| {
                    btn("ip-open", "카드 열기 →", Btn::Secondary).on_click(cx.listener(
                        move |this, _: &ClickEvent, _w, cx| this.open_card(c.clone(), cx),
                    ))
                }))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(body)
            .into_any_element()
    }

    // ---------- 카드 패널 ----------

    /// 단계 진행선 아래 종료 조건 상자. 조건이 없으면 그리지 않는다.
    /// 모두 채웠으면 한 줄로 접는다. 사람 승인이 남았으면 그 줄에 승인 단추를 붙인다.
    fn gate_box(
        &self,
        g: &CardExitStatusResult,
        card: &CardData,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let frame = || {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(10.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
        };
        if let Some(err) = &g.error {
            return Some(
                frame().child(
                    txt(FS_XS, 0xffadae)
                        .line_clamp(2)
                        .child(format!("종료 조건 파일을 읽지 못했습니다 · {err}")),
                ),
            );
        }
        if g.conditions.is_empty() {
            return None;
        }
        let (met, total) = vm::gate_count(&g.conditions);
        if met == total {
            return Some(
                frame().child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .h(px(20.))
                        .child(txt(FS_XS, 0x86e2b6).font_weight(W_BOLD).child("✓"))
                        .child(
                            txt(FS_XS, MUTED)
                                .child(format!("종료 조건 {total}개를 모두 채웠습니다")),
                        ),
                ),
            );
        }
        let approve = (vm::needs_approval(&g.conditions)
            && card.status != CardStatus::Done.as_str())
        .then(|| {
            let c = card.path.clone();
            let busy = self.approving.as_deref() == Some(card.path.as_str());
            gate_approve_btn("approve-stage", busy)
                .when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.approve_card(c.clone(), None, cx);
                    }))
                })
                .into_any_element()
        });
        let (folded, rows) = vm::gate_lines(&g.conditions);
        Some(
            frame()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(FS_XS))
                        .child(
                            div()
                                .text_color(rgb(MUTED))
                                .font_weight(W_SEMI)
                                .child("종료 조건"),
                        )
                        .child(div().text_color(rgb(FAINT)).child(format!(
                            "· {} 단계를 넘기려면",
                            format::stage_label(&g.stage)
                        )))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_color(rgb(0xffd08a))
                                .child(format!("{met}/{total} 채움")),
                        ),
                )
                .children(folded.map(gate_folded))
                .child(gate_list(&rows, approve)),
        )
    }

    fn card_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let Some(path) = self.selected_card.clone() else {
            return div().into_any_element();
        };
        let Some(card) = snap.card_by_path(&path).cloned() else {
            return parts::empty("카드를 찾을 수 없습니다", path).into_any_element();
        };
        let detail = self.details.get(&path);
        let att = self.attention_map();
        let needs = att.get(&path) == Some(&Attention::NeedsYou);
        let running = att.get(&path) == Some(&Attention::Running);
        let stages = detail
            .map(|d| d.stages.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| vm::ordered_stages(&snap, Some(&card.project)));
        let slug = path.rsplit('/').next().unwrap_or("").to_string();
        let members = vm::card_members(&self.card_events(&path), &snap.instances, &path);
        let live: Vec<String> = members
            .iter()
            .filter_map(|(_, i)| i.as_ref().map(|i| i.id.clone()))
            .collect();

        // 행동 줄
        let (c1, c2, c3) = (path.clone(), path.clone(), path.clone());
        let mut acts = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.));
        if let Some(first) = live.first().cloned() {
            acts = acts.child(btn_sm("stop-bot", "봇 멈추기", Btn::Secondary).on_click(
                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.send(Action::StopInstance(first.clone()));
                    cx.notify();
                }),
            ));
        }
        // 지금 단계의 종료 조건(읽은 것이 이 카드·이 단계 것일 때만).
        let gate = self
            .gate
            .as_ref()
            .filter(|g| g.path == path && g.stage == card.stage);
        let advance = gate
            .map(|g| vm::advance_gate(&g.conditions))
            .unwrap_or(vm::AdvanceGate::Open);
        if card.status != CardStatus::Done.as_str() {
            let from = card.stage.clone();
            // 명령 말고도 남은 조건이 있으면 흐리게 그리고 남은 수를 붙인다. 읽어 둔 목록이 낡았을
            // 수 있으므로 누르는 것은 막지 않는다(서버가 다시 확인하고, 거절하면 남은 조건을 알린다).
            let b = match advance {
                vm::AdvanceGate::Blocked(n) => btn_gated("advance", n),
                _ => btn_sm("advance", "다음 단계", Btn::Secondary),
            };
            acts = acts.child(b.on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                this.send(Action::Advance {
                    card: c1.clone(),
                    from: from.clone(),
                });
                cx.notify();
            })));
        }
        let gate_box = gate.and_then(|g| self.gate_box(g, &card, cx));
        if self.extra_bots {
            acts = acts.child(
                btn_sm(
                    "invite-bot",
                    if self.bot_menu {
                        "닫기"
                    } else {
                        "+ 봇 부르기"
                    },
                    Btn::Ghost,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                    this.bot_menu = !this.bot_menu;
                    cx.notify();
                })),
            );
        }
        acts = acts.child(div().flex_1());
        let pr_busy = self.pr_busy.as_deref() == Some(path.as_str());
        if pr_busy {
            acts = acts.child(btn_sm("make-pr", "PR 여는 중…", Btn::Ghost));
        } else if vm::can_open_pr(card.pr.as_ref()) {
            let (c4, title) = (path.clone(), card.title.clone());
            acts = acts.child(btn_sm("make-pr", "PR", Btn::Ghost).on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| {
                    if this.pr_confirm.as_deref() == Some(c4.as_str()) {
                        this.pr_confirm = None;
                        cx.notify();
                    } else {
                        this.ask_pr(c4.clone(), &title, window, cx);
                    }
                },
            )));
        }
        acts = acts
            .child(
                btn_sm("open-folder", "폴더", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, cx| {
                        this.send(Action::OpenFolder {
                            card: Some(c2.clone()),
                            terminal: false,
                        });
                        cx.notify();
                    },
                )),
            )
            .child(
                btn_sm("open-term", "터미널", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, cx| {
                        this.send(Action::OpenFolder {
                            card: Some(c3.clone()),
                            terminal: true,
                        });
                        cx.notify();
                    },
                )),
            );
        if card.status != CardStatus::Done.as_str() {
            let c5 = path.clone();
            acts = acts.child(
                btn_sm("mark-done", "끝내기", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, cx| {
                        this.send(Action::SetStatus {
                            card: c5.clone(),
                            status: CardStatus::Done.as_str().into(),
                        });
                        cx.notify();
                    },
                )),
            );
        }

        // PR 확인 줄: 미리 채운 제목을 고치고 한 번 더 누르면 연다.
        let pr_confirm =
            (self.pr_confirm.as_deref() == Some(path.as_str()) && !pr_busy).then(|| {
                let c = path.clone();
                let buttons =
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            txt(FS_XS, FAINT)
                                .flex_1()
                                .child("브랜치를 올리고 PR을 엽니다 · Esc 취소"),
                        )
                        .child(
                            btn_sm("pr-cancel", "취소", Btn::Ghost).on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.pr_confirm = None;
                                    window.focus(&this.focus);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(btn_sm("pr-confirm", "PR 열기", Btn::Primary).on_click(
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let t = this.pr_title.read(cx).text();
                                this.open_pr(c.clone(), t, cx);
                                window.focus(&this.focus);
                            }),
                        ));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(SURF))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(txt(FS_XS, MUTED).child("PR 제목"))
                    .child(div().w_full().child(self.pr_title.clone()))
                    .child(buttons)
            });

        // 참여 봇: 누르면 그 봇에게 말한다.
        let (target_bot, _) = self.talk_target(&path);
        let mut members_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.));
        for (ii, (bot, inst)) in members.iter().enumerate() {
            let look = vm::bot_look(bot);
            let on = &target_bot == bot && members.len() > 1;
            let pick = bot.clone();
            let mood = vm::mood_of(&card.status, needs, inst.as_ref().map(|i| i.state.as_str()));
            members_row = members_row.child(
                div()
                    .id(("member", ii))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(3.))
                    .pr(px(10.))
                    .h(px(28.))
                    .rounded_full()
                    .border_1()
                    .border_color(if on {
                        rgba(alpha(look.color, 0.8))
                    } else {
                        rgba(alpha(LINE, 1.0))
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(avatar_mood(&look, mood, 22.))
                    .child(txt(12., TEXT).child(look.name.clone()))
                    .children((mood == vm::Mood::Work).then(|| txt(11., BLUE).child("일하는 중")))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.talk_to = Some(pick.clone());
                        cx.notify();
                    })),
            );
        }
        let mut invite_row: Option<Div> = None;
        if self.extra_bots && self.bot_menu {
            let mut r = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(10.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE));
            let mut names: Vec<String> = self
                .bots
                .iter()
                .map(|b| b.name.clone())
                .filter(|n| n != "orchestrator")
                .collect();
            if names.is_empty() {
                names = vec!["worker".into(), "reviewer".into(), "researcher".into()];
            }
            for (bi, name) in names.into_iter().enumerate() {
                let look = vm::bot_look(&name);
                let (p1, c1) = (card.project.clone(), path.clone());
                r = r.child(
                    div()
                        .id(("invite", bi))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(3.))
                        .pr(px(10.))
                        .h(px(28.))
                        .rounded_full()
                        .bg(rgb(RAISED))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(avatar(&look, 22.))
                        .child(txt(12., TEXT).child(look.name))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                            this.bot_menu = false;
                            this.send(Action::StartWorker {
                                project: p1.clone(),
                                card: c1.clone(),
                                bot: name.clone(),
                                agent: this.agent_choice.clone(),
                                then_send: None,
                            });
                            cx.notify();
                        })),
                );
            }
            invite_row = Some(r);
        }

        let head = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(20.))
            .pt(px(16.))
            .pb(px(14.))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        txt(FS_PANEL_TITLE, TEXT)
                            .flex_1()
                            .font_weight(W_BOLD)
                            .line_height(px(23.))
                            .child(card.title.clone()),
                    )
                    .child(self.close_btn(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(FS_SUB))
                    .text_color(rgb(FAINT))
                    .child(if running {
                        parts::pill_live("panel-live", "일하는 중")
                    } else {
                        status_pill(&card.status, needs)
                    })
                    .child(project_label(&snap, &card.project))
                    .child("·")
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .child(format!("jc/{slug}")),
                    ),
            )
            // PR 줄: 번호·체크 알약(누르면 브라우저)과 체크·리뷰 설명.
            .children(card.pr.as_ref().map(|pr| {
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(FS_SUB))
                    .text_color(rgb(FAINT))
                    .child(pr_badge(pr, "panel-pr".to_string()))
                    .child(vm::pr_hint(pr))
            }))
            .child(parts::stage_path(&stages, &card.stage, format::stage_label))
            .children(gate_box)
            .child(acts)
            .children(pr_confirm)
            .when(!members.is_empty(), |d| d.child(members_row))
            .children(invite_row);

        // 탭
        let tab = self.card_tab;
        let diff_stat = self.diffs.get(&path).map(|d| (d.stat.1, d.stat.2));
        let mut tabs = div()
            .flex()
            .flex_row()
            .gap(px(4.))
            .px(px(20.))
            .border_b_1()
            .border_color(rgb(LINE));
        for (t, label, key) in [
            (CardTab::Thread, "대화", "tab-thread"),
            (CardTab::Changes, "변경사항", "tab-changes"),
            (CardTab::Goal, "목표", "tab-goal"),
        ] {
            let active = tab == t;
            let p = path.clone();
            tabs = tabs.child(
                div()
                    .id(key)
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .h(px(40.))
                    .px(px(10.))
                    .text_size(px(FS_SM))
                    .text_color(rgb(if active { TEXT } else { MUTED }))
                    .when(active, |d| d.font_weight(W_SEMI))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child(label)
                    .children(
                        (t == CardTab::Changes)
                            .then_some(diff_stat)
                            .flatten()
                            .filter(|(a, d)| a + d > 0)
                            .map(|(a, d)| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(4.))
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::NORMAL)
                                    .child(div().text_color(rgb(GREEN)).child(format!("+{a}")))
                                    .child(div().text_color(rgb(RED)).child(format!("−{d}")))
                            }),
                    )
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(8.))
                                .right(px(8.))
                                .bottom(px(-1.))
                                .h(px(2.))
                                .rounded(px(2.))
                                .bg(rgb(ACCENT)),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.card_tab = t;
                        match t {
                            CardTab::Changes => this.send(Action::LoadDiff(p.clone())),
                            CardTab::Thread => this.thread_scroll.scroll_to_bottom(),
                            CardTab::Goal => this.send(Action::LoadCard(p.clone())),
                        }
                        cx.notify();
                    })),
            );
        }

        let body: AnyElement = match tab {
            CardTab::Thread => {
                let events = self.card_events(&path);
                if events.is_empty() {
                    parts::empty(
                        "아직 대화가 없습니다",
                        "아래 칸에 할 일을 적어 보내면 워커가 이 카드의 작업 공간에서 일을 시작합니다.",
                    )
                    .into_any_element()
                } else {
                    self.chat_view(&snap, Scope::Card(&path), &self.thread_scroll, false, cx)
                }
            }
            CardTab::Changes => self.diff_body(&path, cx),
            CardTab::Goal => match detail {
                Some(d) => div()
                    .id("goal")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .px(px(20.))
                            .py(px(16.))
                            .child(md_view(&d.markdown, false)),
                    )
                    .into_any_element(),
                None => parts::empty("목표를 불러오는 중입니다", "").into_any_element(),
            },
        };

        let composer: Option<AnyElement> = (tab == CardTab::Thread).then(|| {
            let (tb, inst) = self.talk_target(&path);
            let name = vm::bot_look(&tb).name;
            let placeholder = if inst.is_some() {
                format!("{name}에게 말하기")
            } else {
                format!("{name}에게 말하기 · 쉬고 있으면 깨워서 전합니다")
            };
            self.composer
                .update(cx, |i, cx| i.set_placeholder(placeholder, cx));
            div()
                .flex_none()
                .px(px(16.))
                .pt(px(8.))
                .pb(px(16.))
                .child(
                    self.composer_box_plain(&self.composer, "send-card", cx, |this, cx| {
                        let text = this.composer.read(cx).text();
                        if !text.trim().is_empty() {
                            this.composer.update(cx, |i, cx| i.clear(cx));
                            this.send_from_composer(text, cx);
                        }
                    }),
                )
                .into_any_element()
        });

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(tabs)
            .child(div().flex_1().min_h(px(0.)).child(body))
            .children(composer)
            .into_any_element()
    }

    /// 창 정보 없이 그리는 입력 상자(카드 패널). 초점 고리 대신 테두리만 쓴다.
    fn composer_box_plain(
        &self,
        input: &Entity<TextInput>,
        id: &'static str,
        cx: &mut Context<Self>,
        on_send: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Div {
        let empty = input.read(cx).is_empty();
        div()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(6.))
            .py(px(6.))
            .rounded(px(14.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE2))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .py(px(6.))
                    .text_size(px(FS_SM))
                    .child(input.clone()),
            )
            .child(
                div()
                    .id(id)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(9.))
                    .bg(rgb(if empty { RAISED } else { ACCENT }))
                    .text_color(rgb(if empty { FAINT } else { ON_ACCENT }))
                    .font_weight(W_SEMI)
                    .cursor_pointer()
                    .child("↑")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        on_send(this, cx);
                        cx.notify();
                    })),
            )
    }

    fn diff_body(&self, card: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(diff) = self.diffs.get(card).cloned() else {
            return parts::empty("변경사항을 읽는 중입니다", "").into_any_element();
        };
        let lines = &diff.lines;
        let (files, add, del) = diff.stat;
        let c = card.to_string();
        let c2 = card.to_string();
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .px(px(20.))
            .py(px(8.))
            .border_b_1()
            .border_color(rgb(LINE))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child(format!("파일 {files}개"))
            .child(div().text_color(rgb(GREEN)).child(format!("+{add}")))
            .child(div().text_color(rgb(RED)).child(format!("−{del}")))
            .child(div().flex_1())
            .child(
                btn_sm("diff-term", "터미널", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, _cx| {
                        this.send(Action::OpenFolder {
                            card: Some(c2.clone()),
                            terminal: true,
                        })
                    },
                )),
            )
            .child(
                btn_sm("diff-refresh", "새로고침", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, _cx| this.send(Action::LoadDiff(c.clone())),
                )),
            );
        if lines.is_empty() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(bar)
                .child(parts::empty(
                    "바뀐 것이 없습니다",
                    "카드 작업 공간(git 워크트리)에서 바뀐 파일이 여기에 보입니다.",
                ))
                .into_any_element();
        }
        let mut body = div()
            .id("diff")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .px(px(12.))
            .py(px(10.))
            .overflow_y_scroll()
            .font_family(MONO)
            .text_size(px(12.));
        let mut file_box: Option<Div> = None;
        for (k, l) in lines.iter().cloned() {
            if k == DiffKind::File {
                if let Some(f) = file_box.take() {
                    body = body.child(f);
                }
                file_box = Some(
                    div()
                        .flex()
                        .flex_col()
                        .mb(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(LINE))
                        .overflow_hidden()
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(6.))
                                .bg(rgb(SURF))
                                .border_b_1()
                                .border_color(rgb(LINE))
                                .text_color(rgb(TEXT))
                                .font_weight(W_MEDIUM)
                                .child(l),
                        ),
                );
                continue;
            }
            let (fg, bg) = match k {
                DiffKind::Hunk => (MUTED, alpha(ACCENT, 0.06)),
                DiffKind::Add => (0x9be6c0, alpha(GREEN, 0.10)),
                DiffKind::Del => (0xffadae, alpha(RED, 0.10)),
                DiffKind::Meta => (FAINT, alpha(BG, 0.0)),
                _ => (MUTED, alpha(BG, 0.0)),
            };
            let line = div()
                .px(px(12.))
                .py(px(1.))
                .bg(rgba(bg))
                .text_color(rgb(fg))
                .whitespace_nowrap()
                .child(if l.is_empty() {
                    SharedString::from(" ")
                } else {
                    l
                });
            match file_box.as_mut() {
                Some(f) => {
                    let taken = std::mem::replace(f, div());
                    *f = taken.child(line);
                }
                None => body = body.child(line),
            }
        }
        if let Some(f) = file_box.take() {
            body = body.child(f);
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(body)
            .into_any_element()
    }

    // ---------- 첫 실행 ----------

    pub(super) fn welcome(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // 사이드바를 뺀 폭이 두 칸을 나란히 두기에 좁으면 위아래로 쌓는다.
        let narrow = window.viewport_size().width < px(1260.);
        let claude = self.agents.iter().find(|a| a.name == "claude");
        let any_agent = self.agents.iter().any(|a| a.installed);
        let step = |n: &str, color: u32, title: &str, sub: &str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(22.))
                        .rounded_full()
                        .bg(rgb(color))
                        .text_color(rgb(BG))
                        .text_size(px(11.))
                        .font_weight(W_BOLD)
                        .child(n.to_string()),
                )
                .child(txt(FS_BODY, TEXT).child(title.to_string()))
                .child(txt(FS_SM, FAINT).child(sub.to_string()))
        };
        let (agent_ok, agent_text) = match (claude, any_agent) {
            (Some(c), _) if c.installed => (true, format!("Claude Code {} 확인됨", c.version)),
            (_, true) => (true, "에이전트 확인됨".to_string()),
            _ if self.agents.is_empty() => (false, "에이전트를 확인하는 중입니다".to_string()),
            _ => (
                false,
                "설치된 에이전트가 없습니다 · npm i -g @anthropic-ai/claude-code".to_string(),
            ),
        };
        let mut start = seg();
        for (s, label) in [
            (prefs::StartScreen::Orchestrator, "오케스트레이터"),
            (prefs::StartScreen::Inbox, "확인 요청"),
            (prefs::StartScreen::Board, "보드"),
            (prefs::StartScreen::Last, "마지막 화면"),
        ] {
            start = start.child(
                seg_item(
                    SharedString::from(format!("w-start-{}", s.key())),
                    label,
                    self.start_screen == s,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.start_screen = s;
                    prefs::save_start_screen(s);
                    cx.notify();
                })),
            );
        }
        let left = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(if narrow { 520. } else { 400. }))
            .gap(px(22.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(44.))
                    .rounded(px(12.))
                    .bg(rgb(ACCENT))
                    .text_color(rgb(BG))
                    .text_size(px(22.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("j"),
            )
            .child(
                txt(32., TEXT)
                    .font_weight(gpui::FontWeight::BOLD)
                    .line_height(px(40.))
                    .child("말 한마디로 일을 맡기세요"),
            )
            .child(txt(15., MUTED).line_height(px(25.)).child(
                "오케스트레이터가 카드를 만들고 워커를 붙입니다. 사람은 승인과 질문에만 답하면 됩니다.",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .pt(px(4.))
                    .child(step("1", ACCENT, "말한다", "⌘J 어디서든"))
                    .child(step("2", TEAL, "봇이 일한다", "카드 · 워크트리 · 워커"))
                    .child(step("3", AMBER, "막히면 묻는다", "확인 요청 · 데스크톱 알림")),
            );
        let right = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(520.))
            .gap(px(18.))
            .p(px(24.))
            .rounded(px(18.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded_full()
                            .bg(rgb(if agent_ok { GREEN } else { AMBER }))
                            .text_color(rgb(BG))
                            .text_size(px(11.))
                            .child(if agent_ok { "✓" } else { "!" }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child(agent_text))
                            .child(txt(FS_SUB, FAINT).truncate().child(self.backend_label.clone())),
                    ),
            )
            .child(div().h(px(1.)).bg(rgb(LINE)))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("첫 프로젝트"))
            .child(self.project_name.clone())
            .child(self.repo_row("welcome-pick", cx))
            .child(txt(FS_SUB, FAINT).line_height(px(19.)).child(
                "카드마다 이 레포의 git 워크트리를 따로 열어 워커가 그 안에서 일합니다. 원본 작업 폴더는 건드리지 않습니다.",
            ))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("앱을 열면 먼저 볼 화면"))
            .child(div().flex().flex_row().child(start))
            .child(
                btn("welcome-create", "시작하기", Btn::Primary)
                    .h(px(42.))
                    .text_size(px(14.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.submit_project(window, cx)
                    })),
            );
        if narrow {
            return div()
                .id("welcome-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(36.))
                        .py(px(56.))
                        .px(px(32.))
                        .child(parts::rise_in(left, "welcome-left"))
                        .child(parts::rise_in(right, "welcome-right")),
                )
                .into_any_element();
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(64.))
            .size_full()
            .px(px(48.))
            .child(parts::rise_in(left, "welcome-left"))
            .child(parts::rise_in(right, "welcome-right"))
            .into_any_element()
    }
}

/// PR 번호와 체크 알약. 누르면 브라우저로 PR을 연다(카드 칸을 여는 클릭은 막는다).
fn pr_badge(pr: &jc_core::proto::params::PrInfo, id: String) -> AnyElement {
    let kind = vm::pr_pill(pr);
    let tone = match kind {
        vm::PrPill::Passing | vm::PrPill::Merged => Tone::Done,
        vm::PrPill::Failing => Tone::Err,
        vm::PrPill::Pending => Tone::Wait,
        vm::PrPill::Closed => Tone::Idle,
    };
    let url = vm::pr_link(pr).map(str::to_string);
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(div().font_family(MONO).child(vm::pr_number(pr)))
        .child(pill(kind.label(), tone))
        .on_click(move |_: &ClickEvent, _w, cx| {
            cx.stop_propagation();
            if let Some(u) = &url {
                open_path(u);
            }
        })
        .into_any_element()
}
