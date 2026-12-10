//! 들어온 일 하나(보드 오른쪽 칸). 회신 대기면 회신 패널. GPUI `board_view.rs` `intake_pane`.

use crate::pages::board::{close_btn, intake_source, triage_to_card};
use crate::parts::*;
use crate::state::{AppState, now_ms, st};
use jc_client_core::board::IntakeItem;
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;

pub fn panel(id: String) -> impl IntoElement {
    let s = st();
    let item = computed(move || s.intake.with(|v| v.iter().find(|i| i.id == id).cloned()));
    dynamic(move || match item.get() {
        Some(it) => pane(s, it).into_element(),
        None => empty("항목이 없습니다", "이미 처리했거나 보관한 일입니다.").into_element(),
    })
}

fn pane(s: AppState, it: IntakeItem) -> View {
    let reply = it.state == "reply_pending";
    let src = intake_source(&it);
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head(&it, reply, &src))
        .child(if reply {
            reply_body(s, &it, &src)
        } else {
            triage_body(s, &it)
        })
}

fn head(it: &IntakeItem, reply: bool, src: &str) -> View {
    let sub = if reply {
        format!("회신 · {src} · 원래 스레드에 답합니다")
    } else {
        format!("들어온 일 · {src} · {}", format::ago(now_ms(), it.ts))
    };
    let mut v = view()
        .flex_none()
        .flex_col()
        .gap(px(12.))
        .px(px(20.))
        .pt(px(16.))
        .pb(px(14.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(txt(FS_SUB, FAINT, sub).flex_1())
                .child(close_btn()),
        )
        .child(
            txt(FS_PANEL_TITLE, TEXT, it.title.clone())
                .font_weight(W_BOLD)
                .line_height(px(23.)),
        );
    if !it.body.is_empty() {
        let mut quote = view()
            .flex_col()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(LINE));
        if !it.from.is_empty() {
            quote = quote.child(txt(FS_SM, TEXT, it.from.clone()).font_weight(W_SEMI));
        }
        quote = quote.child(
            txt(FS_SM, MUTED, it.body.chars().take(800).collect::<String>())
                .line_height(px(20.))
                .selectable(true),
        );
        v = v.child(quote);
    }
    if !it.url.is_empty() {
        v = v.child(txt(12., FAINT, it.url.clone()).truncate());
    }
    v
}

/// 아직 분류하지 않은 일: 오케스트레이터에게 맡기거나 바로 카드로.
fn triage_body(s: AppState, it: &IntakeItem) -> View {
    let mut v = view()
        .flex_col()
        .gap(px(12.))
        .px(px(20.))
        .py(px(16.))
        .child(
            txt(
                FS_SUB,
                FAINT,
                "오케스트레이터에게 맡기면 내용을 읽고 카드로 만들지 판단합니다. 카드로 만들면 원문 대신 짧은 요약만 워커에게 넘어갑니다. 타일을 단계 열로 끌어 놓아도 됩니다.",
            )
            .line_height(px(19.)),
        );
    if it.state == "new" {
        let (p1, i1) = (it.project.clone(), it.id.clone());
        let it2 = it.clone();
        let i3 = it.id.clone();
        v = v.child(
            view()
                .flex_row()
                .gap(px(8.))
                .child(
                    btn("오케스트레이터에게 맡기기", Btn::Primary).on_press(move || {
                        s.send(Action::AskOrchestratorTriage {
                            project: p1.clone(),
                            id: i1.clone(),
                        })
                    }),
                )
                .child(btn("바로 카드로", Btn::Secondary).on_press(move || triage_to_card(s, &it2)))
                .child(btn("보관", Btn::Ghost).on_press(move || {
                    s.send(Action::Archive(i3.clone()));
                    s.close_side();
                })),
        );
    }
    if let Some(c) = it.card.clone() {
        v =
            v.child(view().flex_row().child(
                btn("카드 열기 →", Btn::Secondary).on_press(move || s.open_card(c.clone())),
            ));
    }
    v
}

/// 카드가 끝나 출처로 회신할 일: 회신을 적어 보내거나 회신 없이 닫는다.
fn reply_body(s: AppState, it: &IntakeItem, src: &str) -> View {
    let can_reply = s
        .connectors
        .with_untracked(|v| v.iter().any(|c| c.name == it.connector && c.can_reply));
    let draft = s.draft(format!("intake:{}", it.id));
    // 리눅스·윈도우에서는 조합 중인 음절이 on_change에 오지 않는다. 보내기 단추를 누르면
    // 그 음절이 사라지므로 따로 들고 있다가 함께 보낸다.
    let composing = signal(String::new());
    let field = element_ref();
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
        s.send_reply(t.trim_end().to_string());
    };

    let mut main = view()
        .flex_1()
        .flex_col()
        .gap(px(10.))
        .px(px(20.))
        .py(px(16.))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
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
        main = main.child(
            view()
                .flex_1()
                .flex_col()
                .min_h(px(120.))
                .p(px(14.))
                .rounded(px(12.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgba_of(ACCENT, 0.6))
                .ring(px(4.))
                .ring_color(rgba_of(ACCENT, 0.12))
                .child(
                    nsh_base::input()
                        .element_ref(&field)
                        .test_id("reply")
                        .multiline(true)
                        .submit_behavior(SubmitBehavior::Submit)
                        .return_key_type(ReturnKeyType::Send)
                        .placeholder("회신 내용 · Enter 보내기 · Shift-Enter 줄바꿈".to_string())
                        .value(draft)
                        .on_change(move |t: &str| draft.set(t.to_string()))
                        .on_composition_change(move |c: &Composition| {
                            composing.set(if c.composing {
                                c.text.clone()
                            } else {
                                String::new()
                            })
                        })
                        .on_submit(move |_: &str| send())
                        .on_key_press(move |k: &str| {
                            if k == "Escape" {
                                field.blur();
                            }
                        })
                        .flex_1()
                        .min_h(px(0.))
                        .text_size(px(FS_BODY))
                        .text_color(rgb(TEXT))
                        .placeholder_color(rgb(FAINT))
                        .caret_color(rgb(ACCENT)),
                ),
        );
    }
    if let Some(c) = &it.card {
        let t = s
            .snap
            .with_untracked(|x| x.card_by_path(c).map(|x| x.title.clone()))
            .unwrap_or_else(|| c.clone());
        main = main.child(txt(12.5, FAINT, format!("카드 근거: {t}")));
    }

    let mut foot = view()
        .flex_none()
        .flex_row()
        .gap(px(8.))
        .px(px(20.))
        .pt(px(12.))
        .pb(px(18.))
        .border_t_1()
        .border_color(rgb(LINE));
    if can_reply {
        foot = foot.child(
            btn(format!("{src}에 보내기"), Btn::Primary)
                .flex_1()
                .on_press(send),
        );
    }
    if let Some(c) = it.card.clone() {
        foot =
            foot.child(btn("카드 보기", Btn::Secondary).on_press(move || s.open_card(c.clone())));
    }
    let id = it.id.clone();
    foot = foot.child(btn("회신 없이 닫기", Btn::Ghost).on_press(move || {
        s.send(Action::CloseIntake(id.clone()));
        s.close_side();
    }));

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(main)
        .child(foot)
}
