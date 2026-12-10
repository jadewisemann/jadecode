//! 오케스트레이터 · 확인 요청 · 설정 화면.

use super::chat::{md_view, Scope};
use super::*;
use jc_core::proto::InstanceState;
use parts::{btn, btn_sm, kbd, pill, seg, seg_item, txt, W_BOLD, W_MEDIUM, W_SEMI};

/// 오케스트레이터에게 처음 말할 때 보여 줄 예시.
const EXAMPLES: [&str; 3] = [
    "지금 막힌 카드 정리해줘",
    "오늘 들어온 일 분류해줘",
    "검증 단계 카드에 리뷰어 붙여줘",
];

/// 화면 머리(높이 60).
pub(super) fn page_head() -> Div {
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .h(px(60.))
        .px(px(24.))
        .border_b_1()
        .border_color(rgb(LINE))
}

pub(super) fn head_title(title: impl Into<SharedString>, sub: Option<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .child(
            txt(FS_TITLE, TEXT)
                .font_weight(W_BOLD)
                .truncate()
                .child(title.into()),
        )
        .children(sub.map(|s| txt(FS_SUB, FAINT).truncate().child(s)))
}

/// 도움말 여러 줄. 긴 문단은 감싸기가 어긋나 상자 밖으로 나가므로 문장마다 줄을 나눈다.
/// 연결 QR(흰 바탕, 둘레 여백 4칸).
fn qr_view(m: &[Vec<bool>]) -> Div {
    let cell = 4.;
    div()
        .flex_none()
        .flex()
        .flex_col()
        .p(px(cell * 4.))
        .bg(rgb(0xffffff))
        .rounded(px(8.))
        .children(m.iter().map(|row| {
            div().flex().flex_row().children(row.iter().map(|&on| {
                div()
                    .size(px(cell))
                    .bg(rgb(if on { 0x000000 } else { 0xffffff }))
            }))
        }))
}

fn help_lines(color: u32, lines: &[&'static str]) -> Div {
    div().flex().flex_col().gap(px(2.)).min_w(px(0.)).children(
        lines
            .iter()
            .map(|l| txt(FS_SUB, color).w_full().min_w(px(0.)).child(*l)),
    )
}

impl Workspace {
    // ---------- 오케스트레이터 ----------

    pub(super) fn orchestrator_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap = self.snap();
        let Some(project) = self.current_or_first_project() else {
            return parts::empty(
                "프로젝트가 먼저 필요합니다",
                "왼쪽의 + 를 눌러 프로젝트를 만들면 그 프로젝트의 오케스트레이터와 대화할 수 있습니다.",
            )
            .into_any_element();
        };
        let orch = snap
            .instances
            .iter()
            .find(|i| i.is_orchestrator() && i.project == project)
            .cloned();
        let busy = orch.as_ref().is_some_and(|o| o.is_active());
        let mood = vm::mood_of("", false, orch.as_ref().map(|o| o.state.as_str()));
        let events = self.orch_events(&project);
        let empty = events.is_empty();

        // 머리: 얼굴 · 이름 · 상태 · 프로젝트 전환
        let mut switch = seg();
        for (i, p) in snap.projects.iter().enumerate() {
            let slug = p.slug.clone();
            switch = switch.child(
                seg_item(
                    ("orch-proj", i),
                    project_label(&snap, &p.slug),
                    p.slug == project,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_project(Some(slug.clone()), cx);
                    window.focus(&this.orch_input.focus_handle(cx));
                })),
            );
        }
        let status = match orch.as_ref().map(|o| o.live_state()) {
            Some(Some(InstanceState::Busy)) => "일하는 중".to_string(),
            Some(Some(InstanceState::Starting)) => "깨어나는 중".to_string(),
            Some(_) => "기다리는 중 · 말을 보내면 바로 답합니다".to_string(),
            None => "쉬는 중 · 말을 보내면 깨어납니다".to_string(),
        };
        let head = page_head()
            .child(avatar_mood(&vm::bot_look("orchestrator"), mood, 36.))
            .child(head_title(
                "오케스트레이터",
                Some(format!("{} · {status}", project_label(&snap, &project))),
            ))
            .child(div().flex_1())
            .when(snap.projects.len() > 1, |d| d.child(switch))
            .children(orch.map(|o| {
                let id = o.id.clone();
                btn_sm("orch-stop", "멈추기", Btn::Ghost).on_click(cx.listener(
                    move |this, _: &ClickEvent, _w, cx| {
                        this.send(Action::StopInstance(id.clone()));
                        this.toast("오케스트레이터를 쉬게 했습니다", false);
                        cx.notify();
                    },
                ))
            }));

        let body: AnyElement = if empty && !busy {
            self.orch_hero(&project, &snap)
        } else {
            self.chat_view(
                &snap,
                Scope::Orchestrator(&project),
                &self.orch_scroll,
                true,
                cx,
            )
        };

        // 입력: 예시 칩 · 상자 · 안내
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(8.));
        for (i, ex) in EXAMPLES.iter().enumerate() {
            let t = ex.to_string();
            chips = chips.child(
                div()
                    .id(("ex", i))
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px(px(12.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(LINE))
                    .text_size(px(FS_SUB))
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| {
                        s.border_color(rgb(LINE2))
                            .text_color(rgb(TEXT))
                            .bg(rgb(SURF))
                    })
                    .child(t.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.orch_input
                            .update(cx, |i, cx| i.set_text(t.clone(), cx));
                        window.focus(&this.orch_input.focus_handle(cx));
                        cx.notify();
                    })),
            );
        }
        self.orch_input.update(cx, |i, cx| {
            i.set_placeholder(
                format!(
                    "{} 오케스트레이터에게 할 일을 말하세요",
                    project_label(&snap, &project)
                ),
                cx,
            )
        });
        let input_box = self.composer_box(&self.orch_input, "send-orch", window, cx, |this, cx| {
            let text = this.orch_input.read(cx).text();
            if !text.trim().is_empty() {
                this.orch_input.update(cx, |i, cx| i.clear(cx));
                this.send_to_orchestrator(text, cx);
            }
        });
        let composer = div()
            .flex()
            .flex_none()
            .flex_row()
            .justify_center()
            .px(px(24.))
            .pt(px(8.))
            .pb(px(18.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .w_full()
                    .max_w(px(740.))
                    .when(empty || !busy, |d| d.child(chips))
                    .child(input_box)
                    .child(
                        txt(11.5, FAINT)
                            .text_center()
                            .child("Enter 보내기 · ⇧Enter 줄바꿈 · ⌘J 어디서든 부르기"),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(head)
            .child(div().flex_1().min_h(px(0.)).child(body))
            .child(composer)
            .into_any_element()
    }

    /// 아직 대화가 없을 때: 무엇을 맡길 수 있는지 보여 준다.
    fn orch_hero(&self, project: &str, snap: &BoardSnapshot) -> AnyElement {
        let waiting = self.inbox().len();
        let cards = snap.cards.iter().filter(|c| c.project == project).count();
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
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .size_full()
            .child(parts::rise_in(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .w(px(460.))
                    .child(avatar_mood(&vm::bot_look("orchestrator"), vm::Mood::Rest, 48.))
                    .child(
                        txt(26., TEXT)
                            .font_weight(W_BOLD)
                            .line_height(px(34.))
                            .child("무엇을 맡길까요?"),
                    )
                    .child(txt(15., MUTED).line_height(px(25.)).child(
                        "말 한마디면 오케스트레이터가 카드를 만들고 워커를 붙입니다. 사람은 승인과 질문에만 답하면 됩니다.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .pt(px(4.))
                            .child(step("1", ACCENT, "말한다", "아래 칸 또는 ⌘J 어디서든"))
                            .child(step("2", TEAL, "봇이 일한다", "카드 · 워크트리 · 워커"))
                            .child(step("3", AMBER, "막히면 묻는다", "확인 요청 · 데스크톱 알림")),
                    )
                    .child(txt(FS_SUB, FAINT).child(format!(
                        "이 프로젝트의 카드 {cards}장 · 기다리는 확인 요청 {waiting}건"
                    ))),
                "orch-hero",
            ))
            .into_any_element()
    }

    // ---------- 확인 요청 ----------

    pub(super) fn inbox_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let items = self.inbox_items();
        let now = now_ms();
        let head = page_head()
            .child(head_title(
                "확인 요청",
                Some(if items.is_empty() {
                    "봇이 사람을 기다리는 일이 없습니다".to_string()
                } else {
                    format!("봇이 사람을 기다리는 일 {}건 · 오래 기다린 순", items.len())
                }),
            ))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(FS_SUB))
                    .text_color(rgb(FAINT))
                    .child(kbd("J"))
                    .child(kbd("K"))
                    .child("이동")
                    .child(div().w(px(6.)))
                    .child(kbd("A"))
                    .child("승인")
                    .child(div().w(px(6.)))
                    .child(kbd("D"))
                    .child("거절"),
            );

        if items.is_empty() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(head)
                .child(
                    div()
                        .id("inbox-empty")
                        .key_context("Inbox")
                        .track_focus(&self.inbox_focus)
                        .flex_1()
                        .child(parts::rise_in(
                            div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(44.))
                                        .rounded_full()
                                        .bg(rgba(alpha(GREEN, 0.14)))
                                        .text_color(rgb(GREEN))
                                        .text_size(px(20.))
                                        .child("✓"),
                                )
                                .child(
                                    txt(FS_TITLE, TEXT)
                                        .font_weight(W_SEMI)
                                        .child("기다리는 일이 없습니다"),
                                )
                                .child(txt(FS_SM, MUTED).max_w(px(400.)).text_center().child(
                                    "봇이 승인이나 답을 기다리면 여기에 모이고, 데스크톱 알림과 창 제목의 숫자로도 알려 드립니다.",
                                )),
                            "inbox-empty-anim",
                        )),
                )
                .into_any_element();
        }

        let sel = self.inbox_sel.min(items.len() - 1);
        let mut list = div()
            .id("inbox-list")
            .track_scroll(&self.inbox_scroll)
            .key_context("Inbox")
            .track_focus(&self.inbox_focus)
            .on_action(cx.listener(|this, _: &InboxNext, _w, cx| {
                let n = this.inbox_items().len();
                if n > 0 {
                    this.inbox_sel = (this.inbox_sel + 1).min(n - 1);
                    this.inbox_scroll.scroll_to_item(this.inbox_sel);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InboxPrev, _w, cx| {
                this.inbox_sel = this.inbox_sel.saturating_sub(1);
                this.inbox_scroll.scroll_to_item(this.inbox_sel);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &InboxAllow, window, cx| {
                match this.inbox_items().get(this.inbox_sel) {
                    Some(InboxItem::Permission(_)) => this.resolve_selected(true, cx),
                    Some(InboxItem::Gate(_)) => this.approve_selected(cx),
                    Some(InboxItem::Question(_)) => {
                        window.focus(&this.answer_input.focus_handle(cx))
                    }
                    None => {}
                }
            }))
            .on_action(cx.listener(|this, _: &InboxDeny, window, cx| {
                match this.inbox_items().get(this.inbox_sel) {
                    // 단계 승인은 거절이 따로 없다: 승인하지 않고 봇에게 말하는 칸으로 간다.
                    Some(InboxItem::Gate(_)) => window.focus(&this.answer_input.focus_handle(cx)),
                    _ => this.resolve_selected(false, cx),
                }
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(12.))
            .p(px(24.))
            .overflow_y_scroll();
        // 끝난 인스턴스의 봇 이름도 최근 일지에서 찾는다(떠 있는 인스턴스만 보면 모두 워커로 보인다).
        let bots = vm::bot_map(&snap.recent, &snap.instances);
        for (n, it) in items.iter().enumerate() {
            let e = it.event().clone();
            let on = n == sel;
            let card_path = vm::card_of_topic(&e.topic);
            let card = card_path.as_deref().and_then(|p| snap.card_by_path(p));
            let card_title = card
                .map(|c| c.title.clone())
                .unwrap_or_else(|| "오케스트레이터".to_string());
            let project = card
                .map(|c| c.project.clone())
                .or_else(|| vm::project_of_topic(&e.topic))
                .unwrap_or_default();
            let who = match it {
                // 단계 확인은 봇이 아니라 서버가 남긴다.
                InboxItem::Gate(_) => vm::gate_wait_line(&e),
                _ => vm::bot_look(&vm::bot_of(&e, &bots)).name,
            };
            let (kind_label, text) = match it {
                InboxItem::Permission(_) => ("권한 요청".to_string(), format::permission_line(&e)),
                InboxItem::Gate(_) => ("단계 승인".to_string(), vm::gate_wait_line(&e)),
                InboxItem::Question(_) => {
                    let it = vm::thread_item(&e);
                    (
                        it.head.split(" · ").next().unwrap_or("질문").to_string(),
                        it.text,
                    )
                }
            };
            let waited = format::ago(now, e.ts).replace(" 전", "째 기다림");
            let mut row = div()
                .id(("ib", n))
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(16.))
                .rounded(px(14.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(if on {
                    rgba(alpha(ACCENT, 1.0))
                } else {
                    rgba(alpha(LINE, 1.0))
                })
                .when(on, |d| d.shadow(parts::ring(ACCENT, 0.18, 3.)))
                .when(!on, |d| d.hover(|s| s.border_color(rgb(LINE2))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.inbox_sel = n;
                    window.focus(&this.inbox_focus);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(FS_SUB))
                        .text_color(rgb(FAINT))
                        .child(pill(kind_label, Tone::Wait))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .child(format!("{who} · {project}")),
                        )
                        .child(div().flex_none().child(waited)),
                )
                .child(
                    div()
                        .line_clamp(2)
                        .line_height(px(20.))
                        .text_size(px(FS_BODY))
                        .text_color(rgb(TEXT))
                        .font_weight(W_SEMI)
                        .child(card_title),
                );
            match it {
                InboxItem::Permission(_) => {
                    let seq = e.seq;
                    row = row
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(px(10.))
                                .bg(rgb(BG))
                                .border_1()
                                .border_color(rgb(LINE))
                                .font_family(MONO)
                                .text_size(px(13.))
                                .text_color(rgb(TEXT))
                                .child(text),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.))
                                .child(
                                    btn_sm(("ib-ok", n), "승인", Btn::Ok)
                                        .child(kbd("A").text_color(rgb(0x7fe0b2)))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _w, cx| {
                                                cx.stop_propagation();
                                                this.send(Action::ResolvePermission {
                                                    seq,
                                                    allow: true,
                                                });
                                                this.toast("승인했습니다", false);
                                                cx.notify();
                                            },
                                        )),
                                )
                                .child(
                                    btn_sm(("ib-no", n), "거절", Btn::No)
                                        .child(kbd("D"))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _w, cx| {
                                                cx.stop_propagation();
                                                this.send(Action::ResolvePermission {
                                                    seq,
                                                    allow: false,
                                                });
                                                this.toast("거절했습니다", false);
                                                cx.notify();
                                            },
                                        )),
                                ),
                        );
                }
                InboxItem::Gate(_) => {
                    let card = card_path.clone().unwrap_or_default();
                    let open = card.clone();
                    // 카드 패널이 같은 카드·단계의 목록을 읽어 두었으면 그것(지금 상태)을,
                    // 아니면 마지막 확인 결과를 그때 기준이라고 적어 보인다.
                    let live = self.gate.as_ref().filter(|g| {
                        g.path == card && Some(g.stage.as_str()) == e.body["stage"].as_str()
                    });
                    let (rows, when) = match live {
                        Some(g) => (vm::gate_rows(&g.conditions), None),
                        None => (
                            vm::gate_rows(&vm::checked_rows(&e)),
                            Some(format!("{} 확인한 결과", format::ago(now, e.ts))),
                        ),
                    };
                    let busy = self.approving.as_deref() == Some(card.as_str());
                    row = row
                        .children(when.map(|w| txt(FS_XS, FAINT).child(w)))
                        .child(super::board_view::gate_list(&rows, None))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.))
                                .child(if busy {
                                    btn_sm(("ib-approve", n), "승인 중…", Btn::Ok).opacity(0.6)
                                } else {
                                    btn_sm(("ib-approve", n), "승인", Btn::Ok)
                                        .child(kbd("A").text_color(rgb(0x7fe0b2)))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _w, cx| {
                                                cx.stop_propagation();
                                                this.inbox_sel = n;
                                                this.approve_selected(cx);
                                            },
                                        ))
                                })
                                .child(
                                    btn_sm(("ib-gate-open", n), "카드 열기", Btn::Ghost).on_click(
                                        cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                            cx.stop_propagation();
                                            this.card_tab = CardTab::Thread;
                                            this.open_card(open.clone(), cx);
                                        }),
                                    ),
                                ),
                        );
                }
                InboxItem::Question(_) => {
                    row = row.child(md_view(&text, true));
                    let mut btns = div().flex().flex_row().flex_wrap().gap(px(8.));
                    for (k, o) in vm::ask_options(&e).into_iter().enumerate() {
                        let ev = e.clone();
                        let label = o.clone();
                        btns =
                            btns.child(btn_sm(("ib-opt", n * 8 + k), o, Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.answer(&ev, label.clone(), cx)
                                }),
                            ));
                    }
                    btns = btns.child(btn_sm(("ib-reply", n), "직접 답하기", Btn::Ghost).on_click(
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.inbox_sel = n;
                            window.focus(&this.answer_input.focus_handle(cx));
                            cx.notify();
                        }),
                    ));
                    row = row.child(btns);
                }
            }
            list = list.child(parts::rise_in(
                div().child(row),
                ("ib-anim", e.seq as usize),
            ));
        }

        let context = self.inbox_context(&snap, &items[sel], cx);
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
                    .child(list)
                    .child(context),
            )
            .into_any_element()
    }

    /// 확인 요청 오른쪽: 고른 요청의 카드 맥락과 직접 답하기.
    fn inbox_context(
        &self,
        snap: &BoardSnapshot,
        it: &InboxItem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let e = it.event();
        let card_path = vm::card_of_topic(&e.topic);
        let card = card_path
            .as_deref()
            .and_then(|p| snap.card_by_path(p))
            .cloned();
        let mut head = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(20.))
            .py(px(16.))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(txt(FS_SUB, FAINT).child("맥락 · 선택한 요청의 카드"))
            .child(
                txt(15., TEXT).font_weight(W_BOLD).child(
                    card.as_ref()
                        .map(|c| c.title.clone())
                        .unwrap_or_else(|| "오케스트레이터 대화".to_string()),
                ),
            );
        if let Some(c) = &card {
            let stages = vm::ordered_stages(snap, Some(&c.project));
            head = head.child(div().pt(px(6.)).child(parts::stage_path(
                &stages,
                &c.stage,
                format::stage_label,
            )));
        }
        // 최근 대화 몇 줄
        let events = match &card_path {
            Some(p) => self.card_events(p),
            None => e
                .topic
                .split('/')
                .nth(1)
                .map(|p| self.orch_events(p))
                .unwrap_or_default(),
        };
        let mut recent = div().flex().flex_col().gap(px(10.));
        let map = vm::bot_map(&events, &snap.instances);
        let rows = vm::chat_rows(&events, &map);
        let tail: Vec<_> = rows.into_iter().rev().take(4).collect();
        for r in tail.into_iter().rev() {
            let (who, text) = match r {
                vm::ChatRow::Human { text, .. } => ("나".to_string(), text),
                vm::ChatRow::System { text, .. } => (String::new(), text),
                vm::ChatRow::Action(a) => (String::new(), format!("{} · {}", a.verb, a.title)),
                vm::ChatRow::Bot { bot, entries, .. } => {
                    let t = entries
                        .iter()
                        .rev()
                        .find_map(|en| match en {
                            vm::ChatEntry::Text { text, .. } => Some(text.clone()),
                            vm::ChatEntry::Notice { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    (vm::bot_look(&bot).name, t)
                }
            };
            if text.trim().is_empty() {
                continue;
            }
            recent = recent.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(
                        (!who.is_empty())
                            .then(|| txt(FS_XS, FAINT).font_weight(W_SEMI).child(who.clone())),
                    )
                    .child(txt(FS_SM, MUTED).line_clamp(4).child(text)),
            );
        }
        let answer = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(txt(FS_SUB, FAINT).child(match it {
                InboxItem::Permission(_) => "거절하고 다른 방법 알려 주기",
                InboxItem::Question(_) => "직접 답하기",
                InboxItem::Gate(_) => "봇에게 말하기 · 승인을 누르면 승인 메모로 남깁니다",
            }))
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(12.))
                    .bg(rgb(SURF))
                    .border_1()
                    .border_color(rgb(LINE2))
                    .text_size(px(FS_SM))
                    .child(self.answer_input.clone()),
            );
        let open = card_path.clone();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(380.))
            .h_full()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(head)
            .child(
                div()
                    .id("inbox-ctx")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(16.))
                    .px(px(20.))
                    .py(px(16.))
                    .overflow_y_scroll()
                    .child(txt(FS_SUB, FAINT).child("최근 대화"))
                    .child(recent)
                    .child(answer)
                    .children(open.map(|p| {
                        btn_sm("ib-open", "카드 열기 →", Btn::Secondary).on_click(cx.listener(
                            move |this, _: &ClickEvent, _w, cx| {
                                this.card_tab = CardTab::Thread;
                                this.open_card(p.clone(), cx);
                            },
                        ))
                    })),
            )
            .into_any_element()
    }

    // ---------- 설정 ----------

    pub(super) fn settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.settings_tab;
        let mut tabs = seg();
        for (t, label, key) in [
            (SettingsTab::General, "일반", "set-general"),
            (SettingsTab::Connectors, "연결", "set-conn"),
            (SettingsTab::Agents, "에이전트·봇", "set-agents"),
            (SettingsTab::Remote, "원격 접속", "set-remote"),
        ] {
            tabs = tabs.child(seg_item(key, label, tab == t).on_click(cx.listener(
                move |this, _: &ClickEvent, _w, cx| {
                    this.settings_tab = t;
                    match t {
                        SettingsTab::Connectors => this.send(Action::LoadConnectors),
                        SettingsTab::Agents => this.send(Action::LoadAgents),
                        SettingsTab::Remote => this.send(Action::LoadRemote),
                        SettingsTab::General => {}
                    }
                    cx.notify();
                },
            )));
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                page_head()
                    .child(head_title("설정", None))
                    .child(div().flex_1())
                    .child(tabs),
            )
            .child(div().flex_1().min_h(px(0.)).child(match tab {
                SettingsTab::General => self.general_page(cx),
                SettingsTab::Connectors => self.connectors_page(cx),
                SettingsTab::Agents => self.agents_page(cx),
                SettingsTab::Remote => self.remote_page(cx),
            }))
            .into_any_element()
    }

    fn general_page(&self, cx: &mut Context<Self>) -> AnyElement {
        use prefs::StartScreen as S;
        let mut left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(10.))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("앱을 열면 먼저 볼 화면"))
            .child(txt(FS_SUB, FAINT).child(
                "자주 하는 일에 맞춰 고르세요. 어느 화면에서든 사이드바와 ⌘1~3으로 바로 옮겨 갑니다.",
            ));
        for (s, title, sub, key) in [
            (
                S::Orchestrator,
                "오케스트레이터 대화",
                "일을 맡기는 일이 많을 때",
                Some("⌘1"),
            ),
            (
                S::Inbox,
                "확인 요청",
                "승인과 질문을 먼저 처리하고 싶을 때",
                Some("⌘2"),
            ),
            (
                S::Board,
                "보드",
                "전체 진행을 먼저 훑고 싶을 때",
                Some("⌘3"),
            ),
            (S::Last, "마지막으로 본 화면", "닫기 전 화면을 그대로", None),
        ] {
            let on = self.start_screen == s;
            left = left.child(
                div()
                    .id(SharedString::from(format!("start-{}", s.key())))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if on {
                        rgba(alpha(ACCENT, 0.6))
                    } else {
                        rgba(alpha(LINE, 1.0))
                    })
                    .when(on, |d| d.bg(rgba(alpha(ACCENT, 0.07))))
                    .when(!on, |d| d.hover(|s| s.bg(rgb(SURF))))
                    .cursor_pointer()
                    .child(parts::radio_dot(on))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(title))
                            .child(txt(FS_SUB, FAINT).child(sub)),
                    )
                    .children(key.map(kbd))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                        this.start_screen = s;
                        prefs::save_start_screen(s);
                        this.toast(format!("시작 화면을 {title}(으)로 정했습니다"), false);
                        cx.notify();
                    })),
            );
        }
        left = left
            .child(self.switch_tile(
                "inbox-first",
                "기다리는 일이 있으면 확인 요청부터",
                "위 선택보다 먼저 적용합니다",
                self.inbox_first,
                None,
                cx,
                |this| {
                    this.inbox_first = !this.inbox_first;
                    prefs::set_bool("inbox_first", this.inbox_first);
                },
            ))
            .child(self.backend_section(cx));

        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(10.))
            .child(
                txt(FS_BODY, TEXT)
                    .font_weight(W_SEMI)
                    .child("진입점과 알림"),
            )
            .child(txt(FS_SUB, FAINT).child(
                "보던 화면을 떠나지 않고 일을 맡기고, 봇이 기다리면 바로 알 수 있게 합니다.",
            ))
            .child(self.info_tile(
                "빠른 입력",
                "어느 화면에서든 오케스트레이터에게 한마디로 일을 맡깁니다",
                "⌘J",
            ))
            .child(self.info_tile(
                "찾기와 명령",
                "화면 · 카드 · 프로젝트 · 명령을 이름으로 찾아 바로 엽니다",
                "⌘K",
            ))
            .child(self.switch_tile(
                "notify-inbox",
                "확인 요청 알림",
                "승인·질문이 생기거나 새 일이 들어오면 데스크톱 알림을 띄웁니다",
                self.notify_inbox,
                None,
                cx,
                |this| {
                    this.notify_inbox = !this.notify_inbox;
                    prefs::set_bool("notify_inbox", this.notify_inbox);
                },
            ))
            .child(self.switch_tile(
                "notify-done",
                "완료 알림",
                "카드가 끝나면 알립니다",
                self.notify_done,
                None,
                cx,
                |this| {
                    this.notify_done = !this.notify_done;
                    prefs::set_bool("notify_done", this.notify_done);
                },
            ))
            .child(self.switch_tile(
                "extra-bots",
                "리뷰어와 리서처 쓰기",
                "카드 패널에서 \"+ 봇 부르기\"로 다른 봇을 대화에 부릅니다",
                self.extra_bots,
                None,
                cx,
                |this| {
                    this.extra_bots = !this.extra_bots;
                    prefs::save_extra_bots(this.extra_bots);
                },
            ));

        div()
            .id("general")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(28.))
                    .px(px(32.))
                    .py(px(24.))
                    .max_w(px(1080.))
                    .child(left)
                    .child(right),
            )
            .into_any_element()
    }

    /// 백엔드: 지금 무엇에 붙었는지(서비스·따로 띄운 서버·로컬 백엔드)와 서비스 설치·제거.
    fn backend_section(&self, cx: &mut Context<Self>) -> Div {
        use crate::local::BackendKind as K;
        let (title, sub) = vm::backend_text(self.backend_kind);
        let dot = match self.backend_kind {
            K::Service => GREEN,
            K::External => BLUE,
            K::Embedded => AMBER,
        };
        let mut tile = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(12.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .bg(rgb(dot))
                            .shadow(parts::ring(dot, 0.2, 3.)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(title))
                            .child(txt(FS_SUB, FAINT).child(sub)),
                    ),
            );
        tile = match &self.service {
            None => tile.child(txt(FS_SUB, FAINT).child("서비스 상태를 읽는 중…")),
            Some(Err(e)) => tile.child(txt(FS_SUB, MUTED).child(e.clone())),
            Some(Ok(v)) => {
                let installed = v.status.installed;
                let button = if self.service_busy {
                    btn_sm(
                        "svc-btn",
                        if installed {
                            "제거하는 중…"
                        } else {
                            "설치하는 중…"
                        },
                        Btn::Secondary,
                    )
                    .opacity(0.6)
                } else if installed {
                    btn_sm("svc-btn", "서비스 제거", Btn::Ghost).on_click(cx.listener(
                        |this, _: &ClickEvent, _w, cx| {
                            this.service_busy = true;
                            this.send(Action::UninstallService);
                            cx.notify();
                        },
                    ))
                } else {
                    btn_sm("svc-btn", "서비스로 설치", Btn::Primary).on_click(cx.listener(
                        |this, _: &ClickEvent, _w, cx| {
                            this.service_busy = true;
                            this.send(Action::InstallService);
                            cx.notify();
                        },
                    ))
                };
                tile.child(div().h(px(1.)).bg(rgb(LINE)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(
                                        txt(FS_SM, BODY)
                                            .font_weight(W_MEDIUM)
                                            .child(vm::service_line(v)),
                                    )
                                    .child(txt(FS_XS, FAINT).child(vm::service_detail(v))),
                            )
                            .child(button),
                    )
                    .children(vm::service_hint(v).map(|h| txt(FS_SUB, MUTED).child(h)))
                    // 경로는 설치된 뒤에만, 더 흐리게.
                    .when(v.status.installed, |d| {
                        d.child(
                            txt(11., FAINT)
                                .font_family(MONO)
                                .truncate()
                                .child(format!("로그 {}", tilde(&v.log.display().to_string()))),
                        )
                    })
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .mt(px(18.))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("백엔드"))
            .child(txt(FS_SUB, FAINT).child(
                "앱을 닫아도 워커가 계속 돌게 하려면 서비스로 설치하세요. 로그인하면 함께 뜹니다.",
            ))
            .child(tile)
    }

    /// 설정 → 원격 접속: 이 컴퓨터 하나의 게이트웨이(켜기·주소·폴더·휴대폰 연결·기기).
    fn remote_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let tile = || {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
        };
        let head = |t: &'static str| txt(FS_BODY, TEXT).font_weight(W_SEMI).child(t);
        let v = match &self.remote {
            None => {
                return div()
                    .p(px(32.))
                    .child(txt(FS_SUB, FAINT).child("원격 접속 상태를 읽는 중…"))
                    .into_any_element()
            }
            Some(Err(e)) => {
                return div()
                    .p(px(32.))
                    .child(txt(FS_SUB, MUTED).child(e.clone()))
                    .into_any_element()
            }
            Some(Ok(v)) => v.clone(),
        };
        // 켜짐·꺼짐
        let (dot, title, sub) = match (v.enabled, v.running) {
            (true, true) => (GREEN, "켜짐 · 받는 중", v.base_url.clone()),
            (true, false) => (
                AMBER,
                "켜짐 · 게이트웨이가 멈춰 있음",
                "서비스가 곧 띄웁니다. 오래 멈춰 있으면 터미널에서 jadecode remote serve"
                    .to_string(),
            ),
            _ => (
                FAINT,
                "꺼짐",
                "켜면 이 컴퓨터에 게이트웨이를 상주 서비스로 띄웁니다".to_string(),
            ),
        };
        let toggle = if self.remote_busy {
            btn_sm("rm-toggle", "바꾸는 중…", Btn::Secondary).opacity(0.6)
        } else if v.enabled {
            btn_sm("rm-toggle", "끄기", Btn::Ghost).on_click(cx.listener(
                |this, _: &ClickEvent, _w, cx| {
                    this.remote_busy = true;
                    this.send(Action::RemoteEnable(false));
                    cx.notify();
                },
            ))
        } else {
            btn_sm("rm-toggle", "켜기", Btn::Primary).on_click(cx.listener(
                |this, _: &ClickEvent, _w, cx| {
                    this.remote_busy = true;
                    this.send(Action::RemoteEnable(true));
                    cx.notify();
                },
            ))
        };
        let status = tile().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(dot))
                        .shadow(parts::ring(dot, 0.2, 3.)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(title))
                        .child(txt(FS_SUB, FAINT).truncate().child(sub)),
                )
                .child(toggle),
        );
        // 주소
        let addr = tile()
            .child(txt(FS_SUB, FAINT).child("받을 주소는 기본으로 이 컴퓨터 안(127.0.0.1)입니다."))
            .child(self.remote_addr.clone())
            .child(self.remote_url.clone())
            .when(v.exposed, |d| {
                d.child(txt(FS_SUB, AMBER).child(
                    "이 컴퓨터 밖에서도 닿는 주소입니다. 같은 망의 누구나 이 페이지에 닿고, 내용은 암호화되지 않습니다.",
                ))
            })
            .child(help_lines(
                MUTED,
                &[
                    "휴대폰에서 열려면 Tailscale Serve를 권합니다: tailscale serve --bg 7391",
                    "그 https 주소를 휴대폰 주소에 적으면 연결 QR에 들어갑니다. ssh 터널도 됩니다.",
                ],
            ))
            .child(
                div().flex().flex_row().child(
                    btn_sm("rm-addr", "주소 저장", Btn::Secondary).on_click(cx.listener(
                        |this, _: &ClickEvent, _w, cx| {
                            let addr = this.remote_addr.read(cx).text();
                            let url = this.remote_url.read(cx).text();
                            this.send(Action::RemoteAddr { addr, url });
                        },
                    )),
                ),
            );
        // 만들 수 있는 폴더
        let mut roots = tile().child(txt(FS_SUB, FAINT).child(
            "휴대폰에서 새 워크스페이스를 만들 때 고를 수 있는 폴더입니다. 이 폴더 바로 아래에만 만듭니다.",
        ));
        for (i, r) in v.roots.iter().enumerate() {
            let dir = r.clone();
            roots = roots.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        txt(FS_SM, BODY)
                            .font_family(MONO)
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child(tilde(r)),
                    )
                    .when(v.roots.len() > 1, |d| {
                        d.child(
                            btn_sm(
                                SharedString::from(format!("rm-root-{i}")),
                                "빼기",
                                Btn::Ghost,
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _w, _cx| {
                                    this.send(Action::RemoteRoot {
                                        dir: dir.clone(),
                                        add: false,
                                    });
                                },
                            )),
                        )
                    }),
            );
        }
        roots = roots.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(self.remote_root.clone())
                .child(
                    btn_sm("rm-root-add", "더하기", Btn::Secondary).on_click(cx.listener(
                        |this, _: &ClickEvent, _w, cx| {
                            let dir = this.remote_root.read(cx).text();
                            this.remote_root.update(cx, |i, cx| i.clear(cx));
                            this.send(Action::RemoteRoot { dir, add: true });
                        },
                    )),
                ),
        );
        let left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(10.))
            .child(head("원격 접속"))
            .child(txt(FS_SUB, FAINT).child(
                "휴대폰 브라우저에서 이 컴퓨터의 모든 워크스페이스를 보고 권한·질문·단계 승인에 답합니다. 이 컴퓨터에 하나만 둡니다.",
            ))
            .child(status)
            .child(head("주소").pt(px(8.)))
            .child(addr)
            .child(head("새 워크스페이스를 만들 수 있는 곳").pt(px(8.)))
            .child(roots);

        // 휴대폰 연결
        let mut pair = tile();
        match &self.remote_pair {
            Some(p) if v.enabled => {
                pair = pair
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(16.))
                            .child(qr_view(&p.qr))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(6.))
                                    .child(txt(FS_SUB, FAINT).child("휴대폰 카메라로 찍거나 코드를 입력하세요"))
                                    .child(
                                        txt(18., TEXT)
                                            .font_family(MONO)
                                            .font_weight(W_SEMI)
                                            .child(p.code.clone()),
                                    )
                                    .child(
                                        txt(FS_XS, FAINT)
                                            .font_family(MONO)
                                            .truncate()
                                            .child(v.base_url.clone()),
                                    )
                                    .child(txt(FS_SUB, MUTED).child(
                                        "10분 동안 한 번만 쓸 수 있습니다. 코드는 화면에만 보이고 해시로만 저장합니다.",
                                    )),
                            ),
                    )
                    .child(
                        div().flex().flex_row().child(
                            btn_sm("rm-pair", "새 코드", Btn::Secondary).on_click(cx.listener(
                                |this, _: &ClickEvent, _w, _cx| this.send(Action::RemotePair),
                            )),
                        ),
                    );
            }
            _ => {
                pair = pair
                    .child(txt(FS_SUB, MUTED).child(if v.enabled {
                        "QR을 만들어 휴대폰 카메라로 찍으세요. 기기마다 한 번 연결하면 됩니다."
                    } else {
                        "원격 접속을 켜면 휴대폰을 연결할 수 있습니다."
                    }))
                    .child(div().flex().flex_row().child(if v.enabled {
                        btn_sm("rm-pair", "QR 만들기", Btn::Primary).on_click(cx.listener(
                            |this, _: &ClickEvent, _w, _cx| this.send(Action::RemotePair),
                        ))
                    } else {
                        btn_sm("rm-pair", "QR 만들기", Btn::Secondary).opacity(0.5)
                    }));
            }
        }
        // 연결한 기기
        let now = jc_core::event::now_ms();
        let mut devices = tile();
        if v.devices.is_empty() {
            devices = devices.child(txt(FS_SUB, FAINT).child("아직 연결한 기기가 없습니다"));
        }
        for d in &v.devices {
            let id = d.id.clone();
            devices = devices.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                txt(FS_BODY, TEXT)
                                    .font_weight(W_MEDIUM)
                                    .child(d.name.clone()),
                            )
                            .child(txt(FS_XS, FAINT).child(format!(
                                "마지막 접속 {}",
                                crate::format::ago(now, d.last_seen)
                            ))),
                    )
                    .child(
                        btn_sm(
                            SharedString::from(format!("rm-dev-{}", d.id)),
                            "연결 끊기",
                            Btn::Ghost,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _w, _cx| {
                                this.send(Action::RemoteRevoke(id.clone()));
                            },
                        )),
                    ),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(10.))
            .child(head("휴대폰 연결"))
            .child(txt(FS_SUB, FAINT).child(format!(
                "워크스페이스 {}개를 휴대폰에서 봅니다. 에이전트는 이 접속을 쓸 수 없습니다.",
                v.workspaces
            )))
            .child(pair)
            .child(head("연결한 기기").pt(px(8.)))
            .child(devices);
        div()
            .id("remote")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(28.))
                    .px(px(32.))
                    .py(px(24.))
                    .max_w(px(1080.))
                    .child(left)
                    .child(right),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_tile(
        &self,
        id: &'static str,
        title: &'static str,
        sub: &'static str,
        on: bool,
        key: Option<&'static str>,
        cx: &mut Context<Self>,
        toggle: fn(&mut Self),
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(12.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(LINE2)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(title))
                    .child(txt(FS_SUB, FAINT).child(sub)),
            )
            .children(key.map(kbd))
            .child(parts::switch(id, on))
            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                toggle(this);
                cx.notify();
            }))
    }

    fn info_tile(&self, title: &'static str, sub: &'static str, key: &'static str) -> Div {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(12.))
            .bg(rgb(SURF))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(title))
                    .child(txt(FS_SUB, FAINT).child(sub)),
            )
            .child(kbd(key))
    }

    fn agents_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let tile = || {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(14.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(12.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(32.))
            .py(px(24.))
            .max_w(px(860.))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("에이전트"))
            .child(
                txt(FS_SUB, FAINT)
                    .child("봇이 일할 때 쓰는 코딩 에이전트입니다. 설치된 것만 고를 수 있습니다."),
            );
        if self.agents.is_empty() {
            col = col.child(txt(FS_SM, FAINT).child("확인하는 중…"));
        }
        for a in &self.agents {
            col = col.child(
                tile()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                txt(FS_BODY, TEXT)
                                    .font_weight(W_MEDIUM)
                                    .child(format::bot_agent_label(&a.name, &a.title)),
                            )
                            .child(txt(FS_SUB, FAINT).truncate().child(if !a.bot.is_empty() {
                                // 일반 ACP 봇: 버전 대신 어느 봇이 어떤 명령으로 띄우는지.
                                format::acp_row_detail(&a.bot, &a.command, a.installed)
                            } else if a.installed {
                                match format::agent_version(&a.version) {
                                    v if v.is_empty() => "버전을 읽지 못했습니다".to_string(),
                                    v => format!("버전 {v}"),
                                }
                            } else {
                                format::agent_install_hint(&a.name)
                            }))
                            // 실행 파일 경로는 흐린 줄로 따로.
                            .when(a.installed && !a.detail.is_empty(), |d| {
                                d.child(
                                    txt(11., FAINT)
                                        .font_family(MONO)
                                        .truncate()
                                        .child(tilde(&a.detail)),
                                )
                            }),
                    )
                    .child(if a.installed {
                        pill("설치됨", Tone::Done)
                    } else {
                        pill("설치되지 않음", Tone::Idle)
                    }),
            );
        }
        col = col
            .child(txt(FS_SUB, FAINT).child(
                "다른 ACP 에이전트는 봇 정의에 agent = \"acp\"와 command = [\"실행 파일\", …]를 적어 붙입니다.",
            ))
            .child(
                txt(FS_BODY, TEXT)
                    .font_weight(W_SEMI)
                    .pt(px(16.))
                    .child("봇"),
            )
            .child(txt(FS_SUB, FAINT).child(
                "봇마다 맡는 일과 쓰는 에이전트·모델입니다. 바꾸려면 워크스페이스의 bots/<봇>/bot.toml을 고치세요.",
            ));
        for b in &self.bots {
            let look = vm::bot_look(&b.name);
            col = col.child(
                tile().child(avatar(&look, 28.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(txt(FS_BODY, TEXT).font_weight(W_MEDIUM).child(look.name))
                        .child(txt(FS_SUB, FAINT).child(format!(
                            "{}{}",
                            format::bot_agent_label(&b.agent, &b.agent_name),
                            if b.model.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", format::model_label(&b.model))
                            }
                        ))),
                ),
            );
        }
        col = col.child(
            txt(FS_BODY, TEXT)
                .font_weight(W_SEMI)
                .pt(px(16.))
                .child(format!("실행 중인 봇 {}", snap.instances.len())),
        );
        if snap.instances.is_empty() {
            col = col.child(txt(FS_SM, FAINT).child("지금 일하는 봇이 없습니다."));
        }
        for (n, i) in snap.instances.iter().enumerate() {
            let id = i.id.clone();
            let card = i.card.clone();
            let title = card
                .as_ref()
                .and_then(|c| snap.card_by_path(c))
                .map(|c| c.title.clone())
                .unwrap_or_else(|| format!("{} 오케스트레이터", i.project));
            let look = vm::bot_look(&i.bot);
            let mood = vm::mood_of("", false, Some(&i.state));
            col =
                col.child(
                    tile()
                        .child(avatar_mood(&look, mood, 28.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    txt(FS_BODY, TEXT)
                                        .font_weight(W_MEDIUM)
                                        .truncate()
                                        .child(title),
                                )
                                .child(txt(FS_SUB, FAINT).child(format!(
                                    "{} · {} · {} · {}턴",
                                    look.name,
                                    format::agent_label(&i.agent),
                                    format::instance_state_label(&i.state),
                                    i.turns
                                ))),
                        )
                        .children(card.map(|c| {
                            btn_sm(("inst-open", n), "열기", Btn::Secondary).on_click(cx.listener(
                                move |this, _: &ClickEvent, _w, cx| {
                                    this.open_card(c.clone(), cx);
                                },
                            ))
                        }))
                        .child(btn_sm(("inst-stop", n), "멈추기", Btn::Danger).on_click(
                            cx.listener(move |this, _: &ClickEvent, _w, _cx| {
                                this.send(Action::StopInstance(id.clone()))
                            }),
                        )),
                );
        }
        div()
            .id("agents")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }

    fn connectors_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.snap();
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(32.))
            .py(px(24.))
            .max_w(px(860.))
            .child(txt(FS_BODY, TEXT).font_weight(W_SEMI).child("연결된 출처"))
            .child(help_lines(
                FAINT,
                &[
                    "Slack 같은 바깥 출처의 새 메시지를 보드의 들어온 일 열로 가져옵니다. 회신은 사람이 승인한 것만 보냅니다.",
                    "토큰은 이 컴퓨터에만 저장합니다(.jadecode/connectors.toml, 권한 0600).",
                ],
            ));
        if self.connectors.is_empty() {
            col = col.child(
                div()
                    .px(px(16.))
                    .py(px(14.))
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(rgb(LINE2))
                    .text_size(px(FS_SM))
                    .text_color(rgb(FAINT))
                    .child("아직 연결이 없습니다. 아래에서 Slack 채널을 연결하세요."),
            );
        }
        for (n, c) in self.connectors.iter().enumerate() {
            let (tone, stext) = match &c.status {
                Some((true, s)) => (Tone::Done, s.clone()),
                Some((false, s)) => (Tone::Err, s.clone()),
                None => (Tone::Idle, "아직 동기화하지 않았습니다".to_string()),
            };
            let (n1, n2, n3) = (c.name.clone(), c.name.clone(), c.name.clone());
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(14.))
                    .rounded(px(12.))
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
                                txt(FS_BODY, TEXT)
                                    .font_weight(W_MEDIUM)
                                    .child(c.name.clone()),
                            )
                            .child(pill(
                                if c.enabled {
                                    match tone {
                                        Tone::Done => "정상",
                                        Tone::Err => "오류",
                                        _ => "대기",
                                    }
                                } else {
                                    "꺼짐"
                                },
                                if c.enabled { tone } else { Tone::Idle },
                            ))
                            .child(txt(FS_SUB, FAINT).child(format!(
                                "{} · {}{}",
                                format::preset_label(&c.preset, &self.presets),
                                c.project,
                                if c.can_reply { " · 회신 가능" } else { "" }
                            )))
                            .child(div().flex_1())
                            .child(btn_sm(("cn-sync", n), "동기화", Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::SyncConnectors(Some(n1.clone())));
                                    this.send(Action::LoadConnectors);
                                    cx.notify();
                                }),
                            ))
                            .child(btn_sm(("cn-test", n), "시험", Btn::Ghost).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::TestConnector(n2.clone()));
                                    this.send(Action::LoadConnectors);
                                    cx.notify();
                                }),
                            ))
                            .child(btn_sm(("cn-del", n), "지우기", Btn::Danger).on_click(
                                cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.send(Action::RemoveConnector(n3.clone()));
                                    this.send(Action::LoadConnectors);
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(txt(FS_SUB, MUTED).child(stext)),
            );
        }

        // Slack 추가 양식
        let target = self
            .conn_project
            .clone()
            .or_else(|| self.current_or_first_project())
            .unwrap_or_default();
        let mut projects = seg();
        for (i, p) in snap.projects.iter().enumerate() {
            let slug = p.slug.clone();
            projects = projects.child(
                seg_item(
                    ("cn-proj", i),
                    project_label(&snap, &p.slug),
                    p.slug == target,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.conn_project = Some(slug.clone());
                    cx.notify();
                })),
            );
        }
        col = col
            .child(
                txt(FS_BODY, TEXT)
                    .font_weight(W_SEMI)
                    .pt(px(16.))
                    .child("Slack 채널 연결"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(rgb(SURF))
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(help_lines(
                        MUTED,
                        &[
                            "Slack에서 앱을 만들어 봇 권한(channels:history, chat:write, users:read)을 주고, 연결할 채널에 봇을 초대하세요.",
                            "이 컴퓨터에 Node.js(npx)가 있어야 합니다.",
                        ],
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .child(txt(FS_SUB, FAINT).child("보낼 프로젝트"))
                            .child(projects),
                    )
                    .child(self.conn_token.clone())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.))
                            .child(self.conn_team.clone())
                            .child(self.conn_channel.clone()),
                    )
                    .child(
                        div().flex().flex_row().child(
                            btn("cn-save", "저장하고 연결", Btn::Primary).on_click(
                                cx.listener(|this, _: &ClickEvent, _w, cx| this.save_slack(cx)),
                            ),
                        ),
                    ),
            )
            .child(
                txt(FS_BODY, TEXT)
                    .font_weight(W_SEMI)
                    .pt(px(16.))
                    .child("다른 MCP 서버"),
            )
            .child(help_lines(
                FAINT,
                &[
                    "이메일·Linear·Notion 같은 다른 출처도 MCP 서버로 연결합니다.",
                    ".jadecode/connectors.toml에 preset = \"custom\", 실행 명령(command·args), 가져오기 도구와 필드 경로(fetch)를 적으세요.",
                    "자세한 형식은 docs/implementation.md의 커넥터 절에 있습니다.",
                ],
            ));
        div()
            .id("connectors")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .into_any_element()
    }
}
