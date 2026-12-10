//! 오케스트레이터: 프로젝트의 오케스트레이터와 나누는 대화. GPUI `pages.rs` `orchestrator_page`.
//!
//! 머리(얼굴 · 이름 · 상태 · 프로젝트 전환 · 멈추기), 본문(대화가 없으면 무엇을 맡길 수 있는지
//! 보여 주는 첫 화면, 있으면 대화), 아래 입력(예시 칩 · 컴포저 · 안내).
//!
//! 움직임: 머리는 프로젝트가 바뀌어도 그대로 있고(전환 표시가 미끄러지고 얼굴이 바뀐다), 본문과
//! 입력만 [`keyed`]로 갈아 끼워진다. 첫 화면↔대화도 같은 식으로 스며든다. 예시 칩이 빠지면
//! 컴포저가 뚝 끊기지 않고 내려앉는다.

use crate::chat::{Scope, chat_view};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, Modal, project_label, st};
use jc_client_core::board::Instance;
use jc_client_core::controller::Action;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// 오케스트레이터에게 처음 말할 때 보여 줄 예시.
pub const EXAMPLES: [&str; 3] = [
    "지금 막힌 카드 정리해줘",
    "오늘 들어온 일 분류해줘",
    "검증 단계 카드에 리뷰어 붙여줘",
];

pub fn page() -> impl IntoElement {
    let s = st();
    // 고른 프로젝트, 없으면 첫 프로젝트(GPUI `current_or_first_project`).
    let project = computed(move || {
        s.project
            .get()
            .or_else(|| s.snap.with(|x| x.projects.first().map(|p| p.slug.clone())))
    });
    let has = computed(move || project.with(|p| p.is_some()));
    let slug = computed(move || project.get().unwrap_or_default());
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(when(has, move || orchestrator(s, slug)).otherwise(move || {
            empty_state(
                Icon::Folder,
                ACCENT,
                "프로젝트가 먼저 필요합니다",
                "프로젝트를 만들면 그 프로젝트의 오케스트레이터와 대화할 수 있습니다.",
                Some(
                    btn("새 프로젝트", Btn::Primary)
                        .on_press(move || s.open_modal(Modal::NewProject)),
                ),
            )
        }))
}

/// 이 프로젝트의 오케스트레이터 인스턴스.
fn orch_of(s: AppState, project: &str) -> Option<Instance> {
    s.snap.with(|x| {
        x.instances
            .iter()
            .find(|i| i.role == "orchestrator" && i.project == project)
            .cloned()
    })
}

/// 머리는 그대로 두고, 프로젝트가 바뀌면 본문과 입력만 스며들며 갈아 끼운다.
fn orchestrator(s: AppState, project: Memo<String>) -> View {
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head(s, project))
        .child(keyed(
            move || project.get(),
            move || thread(s, project.get_untracked()),
        ))
}

/// 본문(첫 화면 또는 대화)과 입력.
fn thread(s: AppState, project: String) -> View {
    let p = project.clone();
    let events = move || s.orch_events(&p);
    let ev2 = events.clone();
    let empty_thread = computed(move || ev2().is_empty());
    let draft = s.draft(format!("orch:{project}"));

    // 본문: 대화가 없으면 첫 화면, 있으면 대화. 오케스트레이터가 깨어나는 동안에도 첫 화면은 남는다
    // (머리의 상태 점이 일하는 것을 알린다). 바뀔 때는 스며든다.
    let p = project.clone();
    let body = view().flex_1().flex_col().min_h(px(0.)).child(keyed(
        move || empty_thread.get(),
        move || {
            if empty_thread.get_untracked() {
                hero(s, p.clone()).into_element()
            } else {
                chat_view(events.clone(), Scope::Orchestrator(p.clone())).into_element()
            }
        },
    ));

    // 첫 말이 들어가 예시 칩이 빠지면 컴포저가 부드럽게 내려앉는다.
    let first = Cell::new(true);
    effect(move || {
        empty_thread.with(|_| ());
        if !first.replace(false) {
            layout_ease(MS_ENTER as f32);
        }
    });

    // 입력: 예시 칩(대화가 없을 때만) · 상자 · 안내
    let mut chips = view().flex_row().flex_wrap().gap(sp(SP_2));
    for ex in EXAMPLES {
        chips = chips.child(chip(ex).on_press(move || {
            draft.set(ex.to_string());
            s.request_composer_focus();
        }));
    }
    let p = project.clone();
    let placeholder = move || {
        format!(
            "{} 오케스트레이터에게 할 일을 말하세요",
            s.project_label(&p)
        )
    };
    let proj = project.clone();
    let input_box = crate::filetools::composer_slot(
        s,
        format!("orch:{project}"),
        None,
        Rc::new(move || Some(proj.clone())),
        draft,
        Rc::new(placeholder),
        false,
        Rc::new(move |t| s.send_to_orchestrator(t)),
    );
    let composer = view()
        .flex_none()
        .flex_row()
        .justify_center()
        .px(sp(SP_6))
        .pt(sp(SP_2))
        .pb(sp(SP_4))
        .child(
            view()
                .flex_col()
                .gap(px(10.))
                .flex_1()
                .max_w(px(READ_W))
                .child(when(move || empty_thread.get(), move || chips.clone()))
                .child(input_box)
                .child(when(shows_shortcuts, || {
                    txt(
                        FS_XS,
                        FAINT,
                        keys("Enter 보내기 · ⇧Enter 줄바꿈 · ⌘J 어디서든 부르기"),
                    )
                    .text_center()
                })),
        );

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(body)
        .child(composer)
}

/// 오케스트레이터 상태를 짧게: 머리 글, 상태 점 색, 점이 숨 쉬는가.
fn status_of(o: Option<&Instance>) -> (&'static str, u32, bool) {
    match o.map(|o| o.state.as_str()) {
        Some("busy") => ("일하는 중", instance_color("busy"), true),
        Some("starting") => ("깨어나는 중", instance_color("starting"), true),
        Some(_) => (
            "기다리는 중 · 말을 보내면 바로 답합니다",
            instance_color("idle"),
            false,
        ),
        None => ("쉬는 중 · 말을 보내면 깨어납니다", FAINT, false),
    }
}

/// 머리: 얼굴 · 이름 · 상태 · 프로젝트 전환 · 멈추기. 프로젝트가 바뀌어도 그대로 있다.
fn head(s: AppState, project: Memo<String>) -> View {
    let orch = computed(move || orch_of(s, &project.get()));
    let mood = computed(move || {
        orch.with(|o| vm::mood_of("", false, o.as_ref().map(|o| o.state.as_str())))
    });
    let status = computed(move || orch.with(|o| status_of(o.as_ref())));
    let sub = computed(move || {
        let label = s.project_label(&project.get());
        format!("{label} · {}", status.get().0)
    });

    // 얼굴: 기분이 바뀌면 같은 자리에서 살짝 작고 흐린 데서 제자리로 돌아온다.
    let look = vm::bot_look("orchestrator");
    let face = motion();
    let first = Cell::new(true);
    effect(move || {
        mood.with(|_| ());
        if !first.replace(false) {
            let _ = face.play(swap_in());
        }
    });
    let avatar = view()
        .flex_none()
        .bind_motion(&face)
        .child(dynamic(move || avatar_mood(&look, mood.get(), 36.)));

    // 상태 점: 일하거나 깨어나는 중이면 숨 쉬고, 기다리면 가만히 있다. 상태가 바뀔 때만 새로 그린다.
    let dot = dynamic(move || {
        let (_, color, live) = status.get();
        if live {
            live_dot(color, 6.)
        } else {
            view()
                .flex_none()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(rgb(color))
        }
    });
    let title = view()
        .flex_col()
        .min_w(px(0.))
        .gap(px(1.))
        .child(
            txt(FS_TITLE, TEXT, "오케스트레이터")
                .font_weight(W_BOLD)
                .truncate(),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .child(dot)
                .child(
                    rtxt(FS_SUB, FAINT, move || sub.get())
                        .text_color(move || {
                            if status.get().2 {
                                rgb(MUTED)
                            } else {
                                rgb(FAINT)
                            }
                        })
                        .eased_colors(MS_STATE)
                        .truncate(),
                ),
        );

    // 프로젝트가 둘 이상이면 전환 묶음 단추(고른 칸 뒤 바탕이 미끄러진다).
    let projects = computed(move || {
        s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), project_label(x, &p.slug)))
                .collect::<Vec<_>>()
        })
    });
    let switch = dynamic(move || {
        let list = projects.get();
        if list.len() < 2 {
            return view().into_element();
        }
        let items = list
            .into_iter()
            .map(|(slug, label)| (slug, SharedString::from(label)))
            .collect();
        seg_tabs(
            items,
            move || project.get(),
            move |slug: String| {
                // 한 번에: 새 프로젝트의 컴포저가 뜨면서 초점 요청을 받는다.
                batch(|| {
                    s.set_project(Some(slug));
                    s.request_composer_focus();
                })
            },
        )
        .test_id("orch-projects")
        .into_element()
    });

    // 멈추기: 자리는 늘 두고(전환 단추가 옆으로 밀리지 않게) 인스턴스가 없으면 흐려져 숨는다.
    // 누른 뒤 상태가 바뀔 때까지 "멈추는 중"으로 막아 두 번 보내지 않는다.
    let has = computed(move || orch.with(|o| o.is_some()));
    let stopping = signal(false);
    let state = computed(move || orch.with(|o| o.as_ref().map(|o| o.state.clone())));
    effect(move || {
        state.with(|_| ());
        untracked(|| stopping.set(false));
    });
    let stop = view()
        .flex_none()
        .opacity(move || if has.get() { 1f32 } else { 0. })
        .eased_ms(MS_EXIT)
        .pointer_events(move || {
            if has.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .accessibility_elements_hidden(move || !has.get())
        .child(
            btn_busy(
                move || {
                    if stopping.get() {
                        "멈추는 중"
                    } else {
                        "멈추기"
                    }
                    .to_string()
                },
                Btn::Ghost,
                move || stopping.get() || !has.get(),
            )
            .on_press(move || {
                let Some(id) = orch.with_untracked(|o| o.as_ref().map(|o| o.id.clone())) else {
                    return;
                };
                if stopping.get_untracked() {
                    return;
                }
                stopping.set(true);
                // 상태가 끝내 바뀌지 않아도 단추가 영영 막히지 않게.
                set_timeout(Duration::from_secs(5), move || stopping.set(false));
                s.send(Action::StopInstance(id));
                s.toast("오케스트레이터를 쉬게 했습니다", false);
            }),
        );

    page_head()
        .child(avatar)
        .child(title)
        .child(view().flex_1())
        .child(crate::projects::orch_extras(s))
        .child(crate::team::orch_extras(s))
        .child(switch)
        .child(stop)
}

/// 아직 대화가 없을 때: 무엇을 맡길 수 있는지 보여 준다.
fn hero(s: AppState, project: String) -> View {
    // 세 단계는 같은 모양: 옅은 보라 동그라미 속 번호, 제목과 그 아래 흐린 설명.
    let step = |n: &'static str, title: &'static str, sub: String| {
        view()
            .flex_row()
            .items_start()
            .gap(sp(SP_3))
            .child(
                view()
                    .flex_none()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(rgba_of(ACCENT, 0.14))
                    .child(txt(FS_XS, ACCENT_SOFT, n).font_weight(W_SEMI)),
            )
            .child(
                view()
                    .flex_col()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM))
                    .child(txt(FS_SUB, FAINT, sub)),
            )
    };
    let counts = move || {
        let snap = s.snap.get();
        let waiting = vm::inbox(&snap).len();
        let cards = snap.cards.iter().filter(|c| c.project == project).count();
        format!("이 프로젝트의 카드 {cards}장 · 기다리는 확인 요청 {waiting}건")
    };
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .px(sp(SP_6))
        .py(sp(SP_6))
        .child(
                view()
                    .flex_col()
                    .items_center()
                    .gap(sp(SP_5))
                    .w_full()
                    .max_w(px(460.))
                    .child(hero_head(
                        avatar_mood(&vm::bot_look("orchestrator"), vm::Mood::Rest, 48.),
                        "무엇을 맡길까요?",
                        "말 한마디면 오케스트레이터가 카드를 만들고 워커를 붙입니다. 사람은 승인과 질문에만 답하면 됩니다.",
                    ))
                    .child(
                        view()
                            .flex_col()
                            .gap(sp(SP_3))
                            .w_full()
                            .pt(sp(SP_4))
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .bind_motion(&rising())
                            .child(step("1", "말한다", keys("아래 칸 또는 ⌘J 어디서든")))
                            .child(step("2", "봇이 일한다", "카드 · 워크트리 · 워커".into()))
                            .child(step(
                                "3",
                                "막히면 묻는다",
                                "확인 요청 · 데스크톱 알림".into(),
                            )),
                    )
                    .child(rtxt(FS_SUB, FAINT, counts).text_center()),
            )
}
