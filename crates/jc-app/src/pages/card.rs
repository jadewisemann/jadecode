//! 카드 패널: 대화·바뀐 내용·목표 탭. 보드 오른쪽 칸에 열린다. GPUI `board_view.rs` `card_pane`.
//!
//! 머리(제목 · 닫기, 상태 · 프로젝트 · 브랜치, 단계 진행선, 행동 단추, 참여 봇, 봇 부르기 메뉴),
//! 탭(대화 · 변경사항 · 목표), 본문, 대화 탭이면 아래에 컴포저.
//!
//! 패널 폭·바탕·밀려 들어오는 움직임은 보드가 정한다. 여기서는 받은 칸을 꽉 채운다.

use crate::chat::{Scope, chat_view, composer_with, md};
use crate::parts::*;
use crate::state::{AppState, CardTab, project_label, st};
use jc_client_core::board::{Card, Instance};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_base::{
    DiffFile, DiffFileStatus, DiffIndicators, DiffLayout, DiffView, DiffViewApi, DiffViewClasses,
    diff_view,
};
use nsh_core::prelude::*;

/// PR 단추가 카드의 봇에게 보내는 말(GPUI `mod.rs` `PR_PROMPT`).
pub const PR_PROMPT: &str = "지금까지 바꾼 내용을 확인하고 커밋한 뒤 브랜치를 푸시해서 Draft PR을 열어 주세요. \
보호 브랜치에 직접 병합하지는 마세요. 끝나면 PR 링크를 report로 알려 주세요.";

/// 봇 부르기 메뉴의 기본 봇(서버가 봇 목록을 아직 주지 않았을 때).
const DEFAULT_BOTS: [&str; 3] = ["worker", "reviewer", "researcher"];

/// 카드 패널. 고른 카드(`selected_card`)가 바뀌면 새로 그린다.
pub fn panel() -> impl IntoElement {
    let s = st();
    view()
        .flex_1()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(dynamic(move || match s.selected_card.get() {
            Some(path) => card_pane(s, path).into_element(),
            None => view().into_element(),
        }))
}

/// 카드 하나의 패널. 카드가 스냅숏에서 사라지면 안내만 보인다.
fn card_pane(s: AppState, path: String) -> View {
    let p = path.clone();
    let exists = computed(move || s.snap.with(|x| x.card_by_path(&p).is_some()));
    let missing = path.clone();
    view().flex_1().flex_col().min_h(px(0.)).child(
        when(move || exists.get(), {
            let path = path.clone();
            move || pane(s, path.clone())
        })
        .otherwise(move || empty("카드를 찾을 수 없습니다", missing.clone())),
    )
}

/// 패널이 함께 쓰는 반응 값.
#[derive(Clone, Copy)]
struct Pane {
    s: AppState,
    card: Memo<Card>,
    /// 사람이 볼 일이 있는가, 봇이 일하는 중인가.
    att: Memo<Option<Attention>>,
    /// 참여 봇(떠 있는 봇이 앞).
    members: Memo<Vec<(String, Option<Instance>)>>,
    /// 말을 받을 봇과 그 봇이 떠 있는가.
    target: Memo<(String, bool)>,
}

impl Pane {
    fn needs(&self) -> bool {
        self.att.get() == Some(Attention::NeedsYou)
    }
}

fn pane(s: AppState, path: String) -> View {
    let p = path.clone();
    let card = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).cloned())
            .unwrap_or_default()
    });
    let p = path.clone();
    let att = computed(move || s.snap.with(|x| vm::attention_map(x).get(&p).copied()));
    let p = path.clone();
    let members = computed(move || {
        let events = s.card_events(&p);
        s.snap.with(|x| vm::card_members(&events, &x.instances, &p))
    });
    // 고른 봇 → 첫 참여 봇 → 워커(`AppState::talk_target`과 같은 순서).
    let target = computed(move || {
        members.with(|m| {
            let bot = s
                .talk_to
                .get()
                .filter(|t| m.iter().any(|(b, _)| b == t))
                .or_else(|| m.first().map(|(b, _)| b.clone()))
                .unwrap_or_else(|| "worker".to_string());
            let live = m.iter().any(|(b, i)| b == &bot && i.is_some());
            (bot, live)
        })
    });
    let pn = Pane {
        s,
        card,
        att,
        members,
        target,
    };
    // 입력 중인 글은 탭·카드·화면을 옮겨도 남는다(GPUI는 컴포저 하나를 계속 썼다).
    let draft = s.draft(format!("card:{path}"));

    let body_path = path.clone();
    let body = view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(dynamic(move || match s.card_tab.get() {
            CardTab::Thread => thread_body(pn, body_path.clone()).into_element(),
            CardTab::Changes => diff_body(s, body_path.clone()).into_element(),
            CardTab::Goal => goal_body(s, body_path.clone()).into_element(),
        }));

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head(pn, path.clone()))
        .child(tabs(s, path))
        .child(body)
        .child(when(
            move || s.card_tab.get() == CardTab::Thread,
            move || card_composer(pn, draft),
        ))
}

// ---------- 머리 ----------

fn head(pn: Pane, path: String) -> View {
    let s = pn.s;
    let card = pn.card;
    let slug = path.rsplit('/').next().unwrap_or("").to_string();

    let title_row = view()
        .flex_row()
        .items_start()
        .gap(px(10.))
        .child(
            rtxt(FS_PANEL_TITLE, TEXT, move || card.with(|c| c.title.clone()))
                .flex_1()
                .min_w(px(0.))
                .font_weight(W_BOLD)
                .line_height(px(23.)),
        )
        .child(close_btn(s));

    let meta = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(dynamic(move || {
            let (status, a) = (card.with(|c| c.status.clone()), pn.att.get());
            if a == Some(Attention::Running) {
                pill_live("일하는 중").into_element()
            } else {
                status_pill(&status, a == Some(Attention::NeedsYou)).into_element()
            }
        }))
        .child(rtxt(FS_SUB, FAINT, move || {
            let project = card.with(|c| c.project.clone());
            project_label(&s.snap.get(), &project)
        }))
        .child(txt(FS_SUB, FAINT, "·"))
        .child(txt(12., FAINT, format!("jc/{slug}")).font_family(MONO_FAMILY));

    // 단계: 카드가 정한 경로, 없으면 프로젝트의 열 순서.
    let p = path.clone();
    let stages = computed(move || {
        let own = s.details.with(|d| {
            d.get(&p)
                .map(|d| d.stages.clone())
                .filter(|v| !v.is_empty())
        });
        let project = card.with(|c| c.project.clone());
        let stages = own.unwrap_or_else(|| s.snap.with(|x| vm::ordered_stages(x, Some(&project))));
        (stages, card.with(|c| c.stage.clone()))
    });
    let p = path.clone();
    let stage_row = dynamic(move || {
        let (stages, cur) = stages.get();
        stage_path(s, &p, &stages, &cur)
    });

    view()
        .flex_none()
        .flex_col()
        .gap(px(12.))
        .px(px(20.))
        .pt(px(16.))
        .pb(px(14.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(title_row)
        .child(meta)
        .child(stage_row)
        .child(actions(pn, path.clone()))
        .child(members_row(pn))
        .child(when(
            move || s.extra_bots.get() && s.bot_menu.get(),
            move || invite_menu(s, path.clone()),
        ))
}

/// 오른쪽 칸 닫기(×).
fn close_btn(s: AppState) -> View {
    view()
        .flex_none()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(8.))
        .items_center()
        .justify_center()
        .hover(|x| x.bg(rgb(HOVER)))
        .role(AccessibilityRole::Button)
        .label("카드 닫기")
        .on_press(move || s.close_side())
        .child(txt(16., FAINT, "×"))
}

/// 일하는 중을 알리는 알약. 점이 천천히 숨 쉰다(GPUI `parts::pill_live`).
fn pill_live(label: &'static str) -> View {
    let (bg, fg, dot) = Tone::Work.colors();
    let breathe = MotionSpec::new(KeyframeTiming::default())
        .timing(|mut t| {
            t.duration_ms = 1800.;
            t.easing = Easing::EaseInOut;
            t.iterations = None;
            t
        })
        .values(MotionChannel::Opacity, [0.35, 1., 0.35]);
    let m = motion().entering(breathe);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(22.))
        .px(px(8.))
        .rounded_full()
        .bg(rgba(bg))
        .child(
            view()
                .w(px(6.))
                .h(px(6.))
                .rounded_full()
                .bg(rgb(dot))
                .bind_motion(&m),
        )
        .child(
            text(label)
                .text_size(px(FS_XS))
                .font_weight(W_MEDIUM)
                .text_color(rgb(fg)),
        )
}

/// 단계 진행선: 지난 단계는 흐린 보라, 지금 단계는 강조색(GPUI `parts::stage_path`).
/// 단계 경로. 지금 단계가 아닌 칸을 누르면 카드를 그 단계로 옮긴다: 보드에서 끌어 놓기와
/// 같은 일을 휴대폰(끌기 대신 밀어서 보드를 넘긴다)과 키보드에서도 할 수 있게 한다.
fn stage_path(s: AppState, path: &str, stages: &[String], current: &str) -> View {
    let cur = stages.iter().position(|s| s == current);
    let mut row = view().flex_row().gap(px(4.)).w_full().test_id("stage-path");
    for (i, st) in stages.iter().enumerate() {
        let (bar, fg, w) = match cur {
            Some(c) if i < c => (ACCENT_DIM, FAINT, W_MEDIUM),
            Some(c) if i == c => (ACCENT, TEXT, W_SEMI),
            _ => (LINE2, FAINT, W_MEDIUM),
        };
        let label = format::stage_label(st);
        let mut step = view()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(6.))
            .py(px(4.))
            .child(view().h(px(4.)).rounded(px(2.)).bg(rgb(bar)))
            .child(txt(FS_XS, fg, label.clone()).font_weight(w).truncate());
        if cur != Some(i) {
            let (card, stage) = (path.to_string(), st.clone());
            step = step
                .rounded(px(4.))
                .hover(|x| x.bg(rgb(HOVER)))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label(format!("{label} 단계로 옮기기"))
                .on_press(move || {
                    s.send(Action::MoveStage {
                        card: card.clone(),
                        stage: stage.clone(),
                    })
                });
        }
        row = row.child(step);
    }
    row
}

/// 행동 줄: 봇 멈추기 · 다음 단계 · 봇 부르기 | PR · 폴더 · 터미널 · 끝내기.
fn actions(pn: Pane, path: String) -> impl IntoElement {
    let s = pn.s;
    let card = pn.card;
    // 첫 떠 있는 봇, 끝났는가, 추가 봇을 쓰는가, 메뉴가 열렸는가.
    let key = computed(move || {
        let live = pn
            .members
            .with(|m| m.iter().find_map(|(_, i)| i.as_ref().map(|i| i.id.clone())));
        (
            live,
            card.with(|c| c.status == "done"),
            s.extra_bots.get(),
            s.bot_menu.get(),
        )
    });
    // 이 카드의 개발 서버 미리보기(카드 상세가 들고 온다).
    let p = path.clone();
    let previews = computed(move || {
        s.details.with(|d| {
            d.get(&p)
                .map(|d| {
                    d.previews
                        .iter()
                        .map(|x| x.name.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    // 에이전트가 미리보기를 등록·삭제하면 카드 상세를 다시 읽는다.
    let p = path.clone();
    let preview_events = computed(move || {
        s.card_events(&p)
            .iter()
            .filter(|e| e.kind.starts_with("preview."))
            .count()
    });
    let p = path.clone();
    let seen = std::cell::Cell::new(None::<usize>);
    effect(move || {
        let n = preview_events.get();
        if seen.replace(Some(n)).is_some_and(|old| old != n) {
            s.send(Action::LoadCard(p.clone()));
        }
    });
    dynamic(move || {
        let (live, done, extra, menu) = key.get();
        let mut row = view().flex_row().flex_wrap().items_center().gap(px(6.));
        if let Some(first) = live {
            row = row.child(
                btn_sm("봇 멈추기", Btn::Secondary)
                    .on_press(move || s.send(Action::StopInstance(first.clone()))),
            );
        }
        if !done {
            let c = path.clone();
            row = row.child(
                btn_sm("다음 단계", Btn::Secondary)
                    .on_press(move || s.send(Action::Advance(c.clone()))),
            );
        }
        if extra {
            row = row.child(
                btn_sm(if menu { "닫기" } else { "+ 봇 부르기" }, Btn::Ghost)
                    .on_press(move || s.bot_menu.update(|m| *m = !*m)),
            );
        }
        let (c_pr, c_dir, c_term) = (path.clone(), path.clone(), path.clone());
        row = row.child(view().flex_1());
        // 미리보기: 서버가 1회용 주소를 주고 시스템 브라우저가 연다(휴대폰도 같다).
        for name in previews.get() {
            let n = name.clone();
            row = row.child(
                btn_sm(format!("미리보기 · {name}"), Btn::Secondary)
                    .test_id(&format!("preview:{name}"))
                    .on_press(move || s.send(Action::OpenPreview(n.clone()))),
            );
        }
        row = row
            .child(btn_sm("PR", Btn::Ghost).on_press(move || {
                s.card_tab.set(CardTab::Thread);
                s.say_to_card(&c_pr, None, PR_PROMPT.to_string());
                s.toast("PR을 만들어 달라고 전했습니다", false);
            }))
            .child(btn_sm("폴더", Btn::Ghost).on_press(move || {
                s.send(Action::OpenFolder {
                    card: Some(c_dir.clone()),
                    terminal: false,
                })
            }))
            .child(btn_sm("터미널", Btn::Ghost).on_press(move || {
                s.send(Action::OpenFolder {
                    card: Some(c_term.clone()),
                    terminal: true,
                })
            }));
        if !done {
            let c = path.clone();
            row = row.child(btn_sm("끝내기", Btn::Ghost).on_press(move || {
                s.send(Action::SetStatus {
                    card: c.clone(),
                    status: "done".into(),
                })
            }));
        }
        row
    })
}

/// 참여 봇 칩. 누르면 그 봇에게 말한다(`talk_to`).
fn members_row(pn: Pane) -> impl IntoElement {
    let s = pn.s;
    let card = pn.card;
    // (봇, 표정, 고른 봇인가)
    let chips = computed(move || {
        let status = card.with(|c| c.status.clone());
        let needs = pn.needs();
        let (target, _) = pn.target.get();
        pn.members.with(|m| {
            let many = m.len() > 1;
            m.iter()
                .map(|(bot, inst)| {
                    let mood = vm::mood_of(&status, needs, inst.as_ref().map(|i| i.state.as_str()));
                    (bot.clone(), mood, many && &target == bot)
                })
                .collect::<Vec<_>>()
        })
    });
    dynamic(move || {
        let list = chips.get();
        if list.is_empty() {
            return view().into_element();
        }
        let mut row = view().flex_row().flex_wrap().items_center().gap(px(6.));
        for (bot, mood, on) in list {
            let look = vm::bot_look(&bot);
            let line = if on {
                rgba_of(look.color, 0.8)
            } else {
                rgb(LINE)
            };
            let mut chip = view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .pl(px(3.))
                .pr(px(10.))
                .h(px(28.))
                .rounded_full()
                .border_1()
                .border_color(line)
                .hover(|x| x.bg(rgb(HOVER)))
                .role(AccessibilityRole::Button)
                .label(look.name.clone())
                .test_id(&format!("member-{bot}"))
                .on_press(move || s.talk_to.set(Some(bot.clone())))
                .child(avatar_mood(&look, mood, 22.))
                .child(txt(12., TEXT, look.name.clone()));
            if mood == vm::Mood::Work {
                chip = chip.child(txt(11., BLUE, "일하는 중"));
            }
            row = row.child(chip);
        }
        row.into_element()
    })
}

/// "봇 부르기" 메뉴: 누르면 그 봇을 이 카드에 띄운다.
fn invite_menu(s: AppState, path: String) -> View {
    let mut names: Vec<String> = s.bots.with_untracked(|b| {
        b.iter()
            .map(|b| b.name.clone())
            .filter(|n| n != "orchestrator")
            .collect()
    });
    if names.is_empty() {
        names = DEFAULT_BOTS.iter().map(|x| x.to_string()).collect();
    }
    let mut row = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .p(px(8.))
        .rounded(px(10.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE));
    for name in names {
        let look = vm::bot_look(&name);
        let c = path.clone();
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .pl(px(3.))
                .pr(px(10.))
                .h(px(28.))
                .rounded_full()
                .bg(rgb(RAISED))
                .hover(|x| x.bg(rgb(HOVER)))
                .role(AccessibilityRole::Button)
                .label(format!("{} 부르기", look.name))
                .test_id(&format!("invite-{name}"))
                .on_press(move || {
                    s.bot_menu.set(false);
                    let project = s
                        .snap
                        .with_untracked(|x| x.card_by_path(&c).map(|c| c.project.clone()))
                        .unwrap_or_default();
                    s.send(Action::StartWorker {
                        project,
                        card: c.clone(),
                        bot: name.clone(),
                        agent: s.agent_choice.get_untracked(),
                        then_send: None,
                    });
                })
                .child(avatar(&look, 22.))
                .child(txt(12., TEXT, look.name.clone())),
        );
    }
    row
}

// ---------- 탭 ----------

fn tabs(s: AppState, path: String) -> View {
    let p = path.clone();
    // 변경사항 탭 옆의 +더한 줄 −뺀 줄.
    let stat = computed(move || {
        s.diffs.with(|d| {
            d.get(&p).map(|t| {
                let (_, a, d) = vm::diff_stat(&vm::diff_lines(t));
                (a, d)
            })
        })
    });
    let mut row = view()
        .flex_none()
        .flex_row()
        .gap(px(4.))
        .px(px(20.))
        .border_b_1()
        .border_color(rgb(LINE));
    for (t, label) in [
        (CardTab::Thread, "대화"),
        (CardTab::Changes, "변경사항"),
        (CardTab::Goal, "목표"),
    ] {
        let on = move || s.card_tab.get() == t;
        let p = path.clone();
        let mut inner = view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(dynamic(move || {
                text(label)
                    .text_size(px(FS_SM))
                    .font_weight(if on() { W_SEMI } else { W_MEDIUM })
                    .text_color(rgb(if on() { TEXT } else { MUTED }))
            }));
        if t == CardTab::Changes {
            inner = inner.child(dynamic(move || match stat.get() {
                Some((a, d)) if a + d > 0 => view()
                    .flex_row()
                    .gap(px(4.))
                    .child(txt(11.5, GREEN, format!("+{a}")))
                    .child(txt(11.5, RED, format!("−{d}")))
                    .into_element(),
                _ => view().into_element(),
            }));
        }
        row = row.child(
            view()
                .flex_col()
                .h(px(40.))
                .px(px(10.))
                .role(AccessibilityRole::Button)
                .label(label)
                .on_press(move || {
                    s.set_card_tab(t);
                    if t == CardTab::Goal {
                        s.send(Action::LoadCard(p.clone()));
                    }
                })
                .child(view().flex_1())
                .child(inner)
                .child(view().flex_1())
                .child(view().h(px(2.)).rounded(px(2.)).bg(move || {
                    if on() {
                        rgb(ACCENT)
                    } else {
                        rgba_of(ACCENT, 0.)
                    }
                })),
        );
    }
    row
}

// ---------- 본문 ----------

fn thread_body(pn: Pane, path: String) -> View {
    let s = pn.s;
    let p = path.clone();
    let events = move || s.card_events(&p);
    let ev2 = events.clone();
    let none = computed(move || ev2().is_empty());
    view().flex_1().flex_col().min_h(px(0.)).child(
        when(
            move || none.get(),
            || {
                empty(
                    "아직 대화가 없습니다",
                    "아래 칸에 할 일을 적어 보내면 워커가 이 카드의 작업 공간에서 일을 시작합니다.",
                )
            },
        )
        .otherwise(move || chat_view(events.clone(), Scope::Card(path.clone()))),
    )
}

/// 대화 탭 아래 입력. 말을 받을 봇이 쉬고 있으면 깨워서 전한다.
fn card_composer(pn: Pane, draft: Signal<String>) -> View {
    let s = pn.s;
    let placeholder = move || {
        let (bot, live) = pn.target.get();
        let name = vm::bot_look(&bot).name;
        if live {
            format!("{name}에게 말하기")
        } else {
            format!("{name}에게 말하기 · 쉬고 있으면 깨워서 전합니다")
        }
    };
    view()
        .flex_none()
        .px(px(16.))
        .pt(px(8.))
        .pb(px(16.))
        .child(composer_with(
            draft,
            placeholder,
            s.focus_composer,
            true,
            move |t| s.send_from_composer(t),
        ))
}

fn goal_body(s: AppState, path: String) -> View {
    let p = path.clone();
    let markdown = computed(move || {
        s.details.with(|d| {
            d.get(&p)
                .map(|d| strip_front_matter(&d.markdown).to_string())
        })
    });
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(dynamic(move || match markdown.get() {
            Some(m) => scroll()
                .flex_1()
                .min_h(px(0.))
                .test_id("goal")
                .child(view().px(px(20.)).py(px(16.)).child(md(m)))
                .into_element(),
            None => empty("목표를 불러오는 중입니다", "").into_element(),
        }))
}

/// 카드 파일 맨 앞의 `---` 앞머리(YAML)를 뺀 본문(GPUI `markdown_blocks`와 같다).
pub fn strip_front_matter(md: &str) -> &str {
    let Some(rest) = md.strip_prefix("---") else {
        return md;
    };
    let mut at = md.len() - rest.len();
    // 여는 줄의 나머지
    match md[at..].find('\n') {
        Some(i) => at += i + 1,
        None => return "",
    }
    while at < md.len() {
        let end = md[at..].find('\n').map(|i| at + i + 1).unwrap_or(md.len());
        if md[at..end].trim() == "---" {
            return &md[end..];
        }
        at = end;
    }
    ""
}

/// 변경사항: 요약 줄(파일 수 · +/− · 터미널 · 새로고침)과 diff 보기.
fn diff_body(s: AppState, path: String) -> View {
    let p = path.clone();
    let text = computed(move || s.diffs.with(|d| d.get(&p).cloned()));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(dynamic(move || match text.get() {
            None => empty("변경사항을 읽는 중입니다", "").into_element(),
            Some(t) => diff_loaded(s, &path, &t).into_element(),
        }))
}

fn diff_loaded(s: AppState, card: &str, text: &str) -> View {
    let lines = vm::diff_lines(text);
    let (files, add, del) = vm::diff_stat(&lines);
    let (c_term, c_load) = (card.to_string(), card.to_string());
    let bar = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(20.))
        .py(px(8.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(txt(12., MUTED, format!("파일 {files}개")))
        .child(txt(12., GREEN, format!("+{add}")))
        .child(txt(12., RED, format!("−{del}")))
        .child(view().flex_1())
        .child(
            btn_sm("터미널", Btn::Ghost)
                .test_id("diff-term")
                .on_press(move || {
                    s.send(Action::OpenFolder {
                        card: Some(c_term.clone()),
                        terminal: true,
                    })
                }),
        )
        .child(
            btn_sm("새로고침", Btn::Ghost)
                .test_id("diff-refresh")
                .on_press(move || s.send(Action::LoadDiff(c_load.clone()))),
        );
    let out = view().flex_1().flex_col().min_h(px(0.)).child(bar);
    if lines.is_empty() {
        return out.child(empty(
            "바뀐 것이 없습니다",
            "카드 작업 공간(git 워크트리)에서 바뀐 파일이 여기에 보입니다.",
        ));
    }
    let parts = split_diff(text);
    let mut out = out;
    if !parts.untracked.is_empty() || parts.note.is_some() {
        let mut extra = view()
            .flex_none()
            .flex_col()
            .gap(px(2.))
            .px(px(20.))
            .py(px(8.))
            .border_b_1()
            .border_color(rgb(LINE));
        if !parts.untracked.is_empty() {
            extra = extra.child(txt(FS_XS, FAINT, "git에 아직 없는 새 파일"));
            // 많으면 앞의 몇 개만(diff 보기를 밀어내지 않게).
            for f in parts.untracked.iter().take(UNTRACKED_SHOWN) {
                extra = extra.child(
                    txt(12., MUTED, f.clone())
                        .font_family(MONO_FAMILY)
                        .truncate(),
                );
            }
            if parts.untracked.len() > UNTRACKED_SHOWN {
                let more = parts.untracked.len() - UNTRACKED_SHOWN;
                extra = extra.child(txt(FS_XS, FAINT, format!("외 {more}개")));
            }
        }
        if let Some(n) = &parts.note {
            extra = extra.child(txt(FS_XS, AMBER, n.clone()));
        }
        out = out.child(extra);
    }
    if parts.patch.trim().is_empty() {
        return out.child(view().flex_1());
    }
    // 파일 머리: 경로와 +/−. 누르면 그 파일을 접고 편다. 글꼴은 테마의 고정폭 목록(MONO_FAMILY).
    let dv = component_ref::<DiffView>();
    out.child(
        view().flex_1().min_h(px(0.)).test_id("diff").child(
            diff_view()
                .patch(SharedString::from(parts.patch))
                .layout(DiffLayout::Unified)
                .indicators(DiffIndicators::Classic)
                .render_file_header(move |f: &DiffFile| file_header(dv, f))
                .component_ref(&dv)
                .font_size(px(12.))
                .line_height(px(18.))
                .classes(diff_classes())
                .size_full(),
        ),
    )
}

/// 변경사항 위에 이름을 보일 새 파일 수.
const UNTRACKED_SHOWN: usize = 8;

/// diff 보기의 파일 머리(GPUI는 파일마다 상자 머리에 경로를 썼다).
fn file_header(dv: ComponentRef<DiffView>, f: &DiffFile) -> View {
    let path = f.path.to_string();
    let label = match &f.old_path {
        Some(old) if f.status == DiffFileStatus::Renamed => format!("{old} → {path}"),
        _ => path.clone(),
    };
    view()
        .size_full()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .bg(rgb(SURF))
        .border_b_1()
        .border_color(rgb(LINE))
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .on_press(move || {
            if let Some(api) = dv.api::<DiffViewApi>() {
                api.toggle_file(path.clone());
            }
        })
        .child(txt(12., MUTED, if f.collapsed { "▸" } else { "▾" }))
        .child(
            txt(12., TEXT, label)
                .font_weight(W_MEDIUM)
                .truncate()
                .flex_1()
                .min_w(px(0.)),
        )
        .child(txt(11.5, GREEN, format!("+{}", f.added)))
        .child(txt(11.5, RED, format!("−{}", f.deleted)))
}

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

/// diff 보기의 색(GPUI diff 본문과 같은 어두운 색).
fn diff_classes() -> DiffViewClasses {
    let c = |s: String| Some(SharedString::from(s));
    let mut k = DiffViewClasses::default();
    k.side = c(format!("bg-[{}] text-[{}]", hex(PANEL), hex(MUTED)));
    k.gutter = c(format!("bg-[{}]", hex(PANEL)));
    k.line_number = c(format!("text-[{}]", hex(LINE2)));
    k.line_added = c(format!(
        "bg-[{}] text-[{}]",
        hex8(alpha(GREEN, 0.10)),
        hex(0x9be6c0)
    ));
    k.line_deleted = c(format!(
        "bg-[{}] text-[{}]",
        hex8(alpha(RED, 0.10)),
        hex(0xffadae)
    ));
    k.separator = c(format!(
        "bg-[{}] text-[{}]",
        hex8(alpha(ACCENT, 0.06)),
        hex(MUTED)
    ));
    k.file_header = c(format!(
        "bg-[{}] text-[{}] border-[{}]",
        hex(SURF),
        hex(TEXT),
        hex(LINE)
    ));
    k
}

/// 0xRRGGBBAA → `#rrggbbaa`.
fn hex8(c: u32) -> String {
    format!("#{c:08x}")
}

/// diff 글을 diff 보기가 읽는 git patch와 나머지로 나눈 것.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiffParts {
    /// git diff 부분. 저장소가 여럿이면 파일 경로 앞에 저장소 이름을 붙인다.
    pub patch: String,
    /// `git status`의 `??`(아직 git에 없는 새 파일).
    pub untracked: Vec<String>,
    /// 줄이 너무 많아 자른 안내.
    pub note: Option<String>,
}

/// 백엔드가 모은 diff(`## 저장소` 머리 + `?? 파일` + git diff)를 나눈다.
pub fn split_diff(text: &str) -> DiffParts {
    let repos = text.lines().filter(|l| l.starts_with("## ")).count();
    let mut out = DiffParts::default();
    let mut label = String::new();
    // 파일 머리(diff --git ~ 첫 @@) 안인가: `--- a/`·`+++ b/`는 여기서만 경로다.
    let mut in_head = false;
    let pre = |label: &str, p: &str| {
        if repos > 1 && !label.is_empty() {
            format!("{label}/{p}")
        } else {
            p.to_string()
        }
    };
    for l in text.lines() {
        if let Some(r) = l.strip_prefix("## ") {
            label = r.trim().to_string();
            in_head = false;
            continue;
        }
        if let Some(f) = l.strip_prefix("?? ") {
            out.untracked.push(pre(&label, f.trim()));
            continue;
        }
        if l.starts_with("… ") && l.contains("줄 더 있음") {
            out.note = Some(l.to_string());
            continue;
        }
        let line = if let Some(rest) = l.strip_prefix("diff --git ") {
            in_head = true;
            match rest.split_once(" b/") {
                Some((a, b)) if a.starts_with("a/") => {
                    format!("diff --git a/{} b/{}", pre(&label, &a[2..]), pre(&label, b))
                }
                _ => l.to_string(),
            }
        } else if l.starts_with("@@") {
            in_head = false;
            l.to_string()
        } else if in_head && let Some(p) = l.strip_prefix("--- a/") {
            format!("--- a/{}", pre(&label, p))
        } else if in_head && let Some(p) = l.strip_prefix("+++ b/") {
            format!("+++ b/{}", pre(&label, p))
        } else {
            l.to_string()
        };
        out.patch.push_str(&line);
        out.patch.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_is_dropped() {
        assert_eq!(
            strip_front_matter("---\nid: 1\npath:\n  - a\n---\n\n## 목표\n"),
            "\n## 목표\n"
        );
        assert_eq!(strip_front_matter("## 목표\n---\n"), "## 목표\n---\n");
        assert_eq!(strip_front_matter("---\nid: 1\n"), "");
    }

    #[test]
    fn split_one_repo_keeps_paths() {
        let t = "## repo\n?? b.txt\ndiff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+two\n";
        let p = split_diff(t);
        assert_eq!(p.untracked, vec!["b.txt".to_string()]);
        assert!(
            p.patch
                .starts_with("diff --git a/a.txt b/a.txt\n--- a/a.txt\n")
        );
        assert!(p.patch.contains("+two\n"));
        assert!(!p.patch.contains("## repo"));
    }

    #[test]
    fn split_many_repos_prefixes_paths() {
        let t = "## api\ndiff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n--- a/kept\n+y\n## web\n?? new.ts\ndiff --git a/x.rs b/x.rs\n--- /dev/null\n+++ b/x.rs\n@@ -0,0 +1 @@\n+z\n… 3줄 더 있음 (터미널에서 git diff로 보세요)\n";
        let p = split_diff(t);
        assert!(p.patch.contains("diff --git a/api/x.rs b/api/x.rs"));
        assert!(p.patch.contains("+++ b/api/x.rs"));
        // 덩어리 안의 줄은 건드리지 않는다.
        assert!(p.patch.contains("\n--- a/kept\n"));
        assert!(
            p.patch
                .contains("diff --git a/web/x.rs b/web/x.rs\n--- /dev/null\n+++ b/web/x.rs")
        );
        assert_eq!(p.untracked, vec!["web/new.ts".to_string()]);
        assert!(p.note.is_some());
    }
}
