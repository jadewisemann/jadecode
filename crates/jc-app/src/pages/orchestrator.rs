//! 오케스트레이터: 프로젝트의 오케스트레이터와 나누는 대화. GPUI `pages.rs` `orchestrator_page`.
//!
//! 머리(얼굴 · 이름 · 상태 · 프로젝트 전환 · 멈추기), 본문(대화가 없으면 무엇을 맡길 수 있는지
//! 보여 주는 첫 화면, 있으면 대화), 아래 입력(예시 칩 · 컴포저 · 안내).

use crate::chat::{Scope, chat_view, composer_with};
use crate::parts::*;
use crate::state::{AppState, project_label, st};
use jc_client_core::board::Instance;
use jc_client_core::controller::Action;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;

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
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(dynamic(move || match project.get() {
            None => empty(
                "프로젝트가 먼저 필요합니다",
                "왼쪽의 + 를 눌러 프로젝트를 만들면 그 프로젝트의 오케스트레이터와 대화할 수 있습니다.",
            )
            .into_element(),
            Some(p) => orchestrator(s, p).into_element(),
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

fn orchestrator(s: AppState, project: String) -> View {
    let p = project.clone();
    let orch = computed(move || orch_of(s, &p));
    let busy = computed(move || {
        orch.with(|o| {
            o.as_ref()
                .is_some_and(|o| o.state == "busy" || o.state == "starting")
        })
    });
    let p = project.clone();
    let events = move || s.orch_events(&p);
    let ev2 = events.clone();
    let empty_thread = computed(move || ev2().is_empty());
    let draft = s.draft(format!("orch:{project}"));

    // 본문: 대화가 없고 오케스트레이터가 쉬면 첫 화면, 아니면 대화.
    let p = project.clone();
    let body = view().flex_1().flex_col().min_h(px(0.)).child(
        when(
            move || empty_thread.get() && !busy.get(),
            move || hero(s, p.clone()),
        )
        .otherwise({
            let p = project.clone();
            move || chat_view(events.clone(), Scope::Orchestrator(p.clone()))
        }),
    );

    // 입력: 예시 칩 · 상자 · 안내
    let mut chips = view().flex_row().flex_wrap().gap(px(8.));
    for ex in EXAMPLES {
        chips = chips.child(
            view()
                .flex_row()
                .items_center()
                .h(px(30.))
                .px(px(12.))
                .rounded_full()
                .border_1()
                .border_color(rgb(LINE))
                .hover(|x| x.border_color(rgb(LINE2)).bg(rgb(SURF)))
                .role(AccessibilityRole::Button)
                .label(ex)
                .on_press(move || {
                    draft.set(ex.to_string());
                    s.request_composer_focus();
                })
                .child(txt(FS_SUB, MUTED, ex)),
        );
    }
    let p = project.clone();
    let placeholder = move || {
        format!(
            "{} 오케스트레이터에게 할 일을 말하세요",
            s.project_label(&p)
        )
    };
    let input_box = composer_with(draft, placeholder, s.focus_composer, false, move |t| {
        s.send_to_orchestrator(t)
    });
    let composer = view()
        .flex_none()
        .flex_row()
        .justify_center()
        .px(px(24.))
        .pt(px(8.))
        .pb(px(18.))
        .child(
            view()
                .flex_col()
                .gap(px(10.))
                .flex_1()
                .max_w(px(740.))
                .child(when(
                    move || empty_thread.get() || !busy.get(),
                    move || chips.clone(),
                ))
                .child(input_box)
                .child(when(shows_shortcuts, || {
                    txt(
                        11.5,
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
        .child(head(s, project))
        .child(body)
        .child(composer)
}

/// 머리: 얼굴 · 이름 · 상태 · 프로젝트 전환 · 멈추기.
fn head(s: AppState, project: String) -> View {
    let p = project.clone();
    let orch = computed(move || orch_of(s, &p));
    let mood = computed(move || {
        orch.with(|o| vm::mood_of("", false, o.as_ref().map(|o| o.state.as_str())))
    });
    let p = project.clone();
    let sub = computed(move || {
        let status = orch.with(|o| match o {
            Some(o) if o.state == "busy" => "일하는 중",
            Some(o) if o.state == "starting" => "깨어나는 중",
            Some(_) => "기다리는 중 · 말을 보내면 바로 답합니다",
            None => "쉬는 중 · 말을 보내면 깨어납니다",
        });
        format!("{} · {status}", s.project_label(&p))
    });
    // 프로젝트가 둘 이상이면 전환 묶음 단추.
    let projects = computed(move || {
        s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), project_label(x, &p.slug)))
                .collect::<Vec<_>>()
        })
    });
    let me = project.clone();
    let switch = dynamic(move || {
        let list = projects.get();
        if list.len() < 2 {
            return view().into_element();
        }
        let mut seg_row = seg();
        for (slug, label) in list {
            let on = slug == me;
            seg_row = seg_row.child(seg_item(label, move || on).on_press(move || {
                // 한 번에: 새 프로젝트의 컴포저가 뜨면서 초점 요청을 받는다.
                batch(|| {
                    s.set_project(Some(slug.clone()));
                    s.request_composer_focus();
                })
            }));
        }
        seg_row.test_id("orch-projects").into_element()
    });
    let stop = dynamic(
        move || match orch.with(|o| o.as_ref().map(|o| o.id.clone())) {
            Some(id) => btn_sm("멈추기", Btn::Ghost)
                .on_press(move || {
                    s.send(Action::StopInstance(id.clone()));
                    s.toast("오케스트레이터를 쉬게 했습니다", false);
                })
                .into_element(),
            None => view().into_element(),
        },
    );
    let look = vm::bot_look("orchestrator");
    page_head()
        .child(dynamic(move || avatar_mood(&look, mood.get(), 36.)))
        .child(dynamic(move || {
            head_title("오케스트레이터", Some(sub.get()))
        }))
        .child(view().flex_1())
        .child(switch)
        .child(stop)
}

/// 아직 대화가 없을 때: 무엇을 맡길 수 있는지 보여 준다.
fn hero(s: AppState, project: String) -> View {
    let step = |n: &'static str, color: u32, title: &'static str, sub: String| {
        view()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .child(
                view()
                    .flex_none()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(rgb(color))
                    .child(txt(11., BG, n).font_weight(W_BOLD)),
            )
            .child(txt(FS_BODY, TEXT, title))
            .child(txt(FS_SM, FAINT, sub))
    };
    let counts = move || {
        let snap = s.snap.get();
        let waiting = vm::inbox(&snap).len();
        let cards = snap.cards.iter().filter(|c| c.project == project).count();
        format!("이 프로젝트의 카드 {cards}장 · 기다리는 확인 요청 {waiting}건")
    };
    let rise = motion().entering(
        MotionSpec::new(KeyframeTiming::default())
            .timing(|mut t| {
                t.duration_ms = MS_ENTER as f32;
                t.easing = Easing::EaseOut;
                t
            })
            .values(MotionChannel::Opacity, [0., 1.])
            .values(MotionChannel::TranslateY, [6., 0.]),
    );
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            view()
                .flex_col()
                .gap(px(20.))
                .w(px(460.))
                .bind_motion(&rise)
                .child(avatar_mood(
                    &vm::bot_look("orchestrator"),
                    vm::Mood::Rest,
                    48.,
                ))
                .child(
                    txt(26., TEXT, "무엇을 맡길까요?")
                        .font_weight(W_BOLD)
                        .line_height(px(34.)),
                )
                .child(
                    txt(
                        15.,
                        MUTED,
                        "말 한마디면 오케스트레이터가 카드를 만들고 워커를 붙입니다. 사람은 승인과 질문에만 답하면 됩니다.",
                    )
                    .line_height(px(25.)),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(px(12.))
                        .pt(px(4.))
                        .child(step("1", ACCENT, "말한다", keys("아래 칸 또는 ⌘J 어디서든")))
                        .child(step("2", TEAL, "봇이 일한다", "카드 · 워크트리 · 워커".into()))
                        .child(step(
                            "3",
                            AMBER,
                            "막히면 묻는다",
                            "확인 요청 · 데스크톱 알림".into(),
                        )),
                )
                .child(rtxt(FS_SUB, FAINT, counts)),
        )
}
