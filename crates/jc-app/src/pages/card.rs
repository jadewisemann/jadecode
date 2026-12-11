//! 카드 패널: 대화·바뀐 내용·목표 탭. 보드 오른쪽 칸에 열린다. GPUI `board_view.rs` `card_pane`.
//!
//! 머리(제목 · 닫기, 상태 · 프로젝트 · 브랜치 | 단계 진행선, 행동 단추, 참여 봇, 봇 부르기 메뉴),
//! 탭(대화 · 변경사항 · 목표), 본문, 대화 탭이면 아래에 컴포저.
//!
//! 패널 폭·바탕·밀려 들어오고 나가는 움직임은 보드가 정한다. 여기서는 받은 칸을 꽉 채운다.
//!
//! 움직임: 탭을 바꾸면 밑줄이 새 탭으로 미끄러지고 본문은 흐려진 데서 떠오른다. 단계 막대·참여 봇
//! 칩·상태 알약은 다시 만들지 않고 색이 넘어간다. 행동 단추가 생기고 빠지면 옆 단추가 미끄러진다.

use crate::chat::{Scope, chat_view_or, md};
use crate::parts::reduce_motion;
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, project_label, st};
use jc_client_core::board::{Card, Instance};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::look::MonoFont;
use jc_client_core::view_model::{self as vm, Attention};
use nsh_base::{
    DiffAnnotation, DiffFile, DiffFileStatus, DiffIndicators, DiffLayout, DiffLine, DiffSeparator,
    DiffView, DiffViewApi, DiffViewClasses, diff_view,
};
use nsh_core::LayoutTransition;
use nsh_core::prelude::*;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

/// PR 단추가 카드의 봇에게 보내는 말(GPUI `mod.rs` `PR_PROMPT`).
pub const PR_PROMPT: &str = "지금까지 바꾼 내용을 확인하고 커밋한 뒤 브랜치를 푸시해서 Draft PR을 열어 주세요. \
보호 브랜치에 직접 병합하지는 마세요. 끝나면 PR 링크를 report로 알려 주세요.";

/// 봇 부르기 메뉴의 기본 봇(서버가 봇 목록을 아직 주지 않았을 때).
const DEFAULT_BOTS: [&str; 3] = ["worker", "reviewer", "researcher"];

/// 단계를 옮기거나 새로고침을 누른 뒤 서버 답을 기다리는 가장 긴 시간(그 뒤에는 기다림 표시를 끈다).
const SERVER_WAIT: Duration = Duration::from_secs(5);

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

/// `cond()`가 참일 때 `make()`를 보인다. 처음 그릴 때 이미 참이면 그대로 두고, 그 뒤에 상태가
/// 바뀌어 새로 생길 때만 [`fade_in`]으로 나타난다(다시 그려질 때마다 떠오르지 않게).
fn show_when(cond: impl Fn() -> bool + 'static, make: impl Fn() -> View + 'static) -> AnyElement {
    let quiet = Cell::new(untracked(&cond));
    when(cond, move || {
        let v = make();
        if quiet.replace(false) {
            v
        } else {
            v.bind_motion(&motion().entering(fade_in()))
        }
    })
    .into_element()
}

fn make_pane(s: AppState, path: &str) -> Pane {
    let p = path.to_string();
    let card = computed(move || {
        s.snap
            .with(|x| x.card_by_path(&p).cloned())
            .unwrap_or_default()
    });
    let p = path.to_string();
    let att = computed(move || s.snap.with(|x| vm::attention_map(x).get(&p).copied()));
    let p = path.to_string();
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
    Pane {
        s,
        card,
        att,
        members,
        target,
    }
}

fn pane(s: AppState, path: String) -> View {
    let pn = make_pane(s, &path);
    // 입력 중인 글은 탭·카드·화면을 옮겨도 남는다(GPUI는 컴포저 하나를 계속 썼다).
    let draft = s.draft(format!("card:{path}"));
    let path_c = path.clone();

    // 탭을 바꾸면 본문만 새로 만들어 흐려진 데서 떠오른다(처음 그릴 때는 그대로).
    let body_path = path.clone();
    let body = keyed(
        // `CardTab`은 해시가 없어 차례 번호로 가른다.
        move || tab_index(s.card_tab.get()),
        move || match s.card_tab.get_untracked() {
            CardTab::Thread => thread_body(pn, body_path.clone()).into_element(),
            CardTab::Changes => diff_body(s, body_path.clone()).into_element(),
            CardTab::Goal => goal_body(s, body_path.clone()).into_element(),
            CardTab::Files => crate::filetools::files_body(s, body_path.clone()).into_element(),
        },
    );

    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head(pn, path.clone()))
        .child(tabs(s, path))
        .child(body)
        .child(show_when(
            move || s.card_tab.get() == CardTab::Thread,
            move || card_composer(pn, path_c.clone(), draft),
        ))
}

// ---------- 워크트리형 배치 ----------

/// 워크트리형 가운데 칸: 고른 카드의 머리·대화·컴포저(탭 없이). 카드를 바꾸면 스며들며 갈아 끼운다.
pub fn session() -> impl IntoElement {
    let s = st();
    view()
        .flex_1()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(keyed(
            move || s.selected_card.get(),
            move || match s.selected_card.get_untracked() {
                Some(path) => session_pane(s, path).into_element(),
                None => view().into_element(),
            },
        ))
}

fn session_pane(s: AppState, path: String) -> View {
    let p = path.clone();
    let exists = computed(move || s.snap.with(|x| x.card_by_path(&p).is_some()));
    let missing = path.clone();
    view().flex_1().flex_col().min_h(px(0.)).child(
        when(move || exists.get(), {
            let path = path.clone();
            move || {
                let pn = make_pane(s, &path);
                let draft = s.draft(format!("card:{path}"));
                view()
                    .flex_1()
                    .flex_col()
                    .min_h(px(0.))
                    .test_id("session")
                    .child(head(pn, path.clone()))
                    .child(thread_body(pn, path.clone()))
                    .child(card_composer(pn, path.clone(), draft))
            }
        })
        .otherwise(move || empty("카드를 찾을 수 없습니다", missing.clone())),
    )
}

/// 워크트리형 오른쪽 칸: 고른 카드의 변경사항과 목표(작은 탭). 대화 탭은 가운데에 있으므로
/// 카드 탭이 대화면 변경사항을 보인다.
pub fn review() -> impl IntoElement {
    let s = st();
    view()
        .flex_1()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(keyed(
            move || s.selected_card.get(),
            move || match s.selected_card.get_untracked() {
                Some(path) => review_pane(s, path).into_element(),
                None => view().into_element(),
            },
        ))
}

fn review_pane(s: AppState, path: String) -> View {
    // 열자마자 diff를 읽는다(목표는 `open_card`가 이미 읽었다).
    s.send(Action::LoadDiff(path.clone()));
    s.load_changes_extras(&path);
    let goal = move || s.card_tab.get() == CardTab::Goal;
    let changes = move || !matches!(s.card_tab.get(), CardTab::Goal | CardTab::Files);
    let tabs = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_3))
        .h(px(40.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            seg()
                .child(
                    seg_item("변경사항", changes)
                        .test_id("review-changes")
                        .on_press(move || s.set_card_tab(CardTab::Changes)),
                )
                .child(seg_item("목표", goal).test_id("review-goal").on_press({
                    let p = path.clone();
                    move || {
                        s.set_card_tab(CardTab::Goal);
                        s.send(Action::LoadCard(p.clone()));
                    }
                }))
                .child(crate::filetools::review_tab(s)),
        );
    let body_path = path.clone();
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .test_id("review")
        .child(tabs)
        .child(keyed(
            move || match s.card_tab.get() {
                CardTab::Goal => 1u8,
                CardTab::Files => 2,
                _ => 0,
            },
            move || match s.card_tab.get_untracked() {
                CardTab::Goal => goal_body(s, body_path.clone()).into_element(),
                CardTab::Files => crate::filetools::files_body(s, body_path.clone()).into_element(),
                _ => diff_body(s, body_path.clone()).into_element(),
            },
        ))
}

/// 탭의 차례 번호([`keyed`]의 키).
fn tab_index(t: CardTab) -> u8 {
    match t {
        CardTab::Thread => 0,
        CardTab::Changes => 1,
        CardTab::Goal => 2,
        CardTab::Files => 3,
    }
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
                .line_height(lh(23.)),
        )
        .child(
            // 제목 첫 줄 가운데에 맞춘다.
            view()
                .mt(px(-3.))
                .child(icon_btn(Icon::Close, "카드 닫기").on_press(move || s.close_side())),
        );

    // 상태 알약: 상태가 바뀔 때만 새로 만들고 제자리에서 바뀐다(스냅숏마다 다시 만들지 않는다).
    let status = computed(move || (card.with(|c| c.status.clone()), pn.att.get()));
    let first = Cell::new(true);
    let pill_now = dynamic(move || {
        let (status, a) = status.get();
        let p = if a == Some(Attention::Running) {
            pill_live("일하는 중")
        } else {
            status_pill(&status, a == Some(Attention::NeedsYou))
        };
        if first.replace(false) {
            p
        } else {
            p.bind_motion(&motion().entering(swap_in()))
        }
    });
    let meta = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(pill_now)
        .child(rtxt(FS_SUB, FAINT, move || {
            let project = card.with(|c| c.project.clone());
            project_label(&s.snap.get(), &project)
        }))
        .child(txt(FS_SUB, FAINT, "·"))
        .child(txt(FS_MICRO, FAINT, format!("jc/{slug}")).code_inline(FS_MICRO));

    // 머리는 두 묶음이다: 이 카드가 무엇인가(제목·상태), 무엇을 할 수 있는가(단계·단추·봇).
    let identity = view().flex_col().gap(sp(SP_2)).child(title_row).child(meta);
    let controls = view()
        .flex_col()
        .gap(sp(SP_3))
        .pt(px(14.))
        .child(stage_row(pn, path.clone()))
        .child(actions(pn, path.clone()))
        .child(members_row(pn));

    view()
        .flex_none()
        .flex_col()
        .px(sp(SP_5))
        .pt(sp(SP_4))
        .pb(sp(SP_3))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(identity)
        .child(controls)
        .child(crate::projects::card_extras(s, path.clone()))
        .child(crate::team::card_extras(s, path.clone()))
        .child(crate::ade::card_extras(s, path.clone()))
        .child(crate::agentops::card_extras(s, path.clone()))
        .child(crate::insight::card_extras(s, path.clone()))
        .child(presence(
            move || s.extra_bots.get() && s.bot_menu.get(),
            drop_in(),
            fade_out(),
            move || view().pt(sp(SP_3)).child(invite_menu(s, path.clone())),
        ))
}

// ---------- 단계 ----------

/// 단계 경로(카드가 정한 것, 없으면 프로젝트의 열 순서). 단계 목록이 바뀔 때만 새로 만들고,
/// 지금 단계가 바뀌면 막대·글 색이 넘어가 채움이 경로를 따라 옮겨 간다.
fn stage_row(pn: Pane, path: String) -> AnyElement {
    let (s, card) = (pn.s, pn.card);
    let p = path.clone();
    let stages = computed(move || {
        let own = s.details.with(|d| {
            d.get(&p)
                .map(|d| d.stages.clone())
                .filter(|v| !v.is_empty())
        });
        let project = card.with(|c| c.project.clone());
        own.unwrap_or_else(|| s.snap.with(|x| vm::ordered_stages(x, Some(&project))))
    });
    let cur = computed(move || {
        let stage = card.with(|c| c.stage.clone());
        stages.with(|v| v.iter().position(|x| *x == stage))
    });
    // 눌러 옮기는 중인 단계(서버가 옮겼다고 알려 오면 지운다).
    let pending: Signal<Option<String>> = signal(None);
    effect(move || {
        let stage = card.with(|c| c.stage.clone());
        if pending.with_untracked(|p| p.as_deref() == Some(stage.as_str())) {
            pending.set(None);
        }
    });
    dynamic(move || {
        let list = stages.get();
        let p = path.clone();
        untracked(move || stage_path(s, &p, &list, cur, pending))
    })
    .into_element()
}

/// 단계 진행선: 지난 단계는 흐린 보라, 지금 단계는 강조색(GPUI `parts::stage_path`).
/// 지금 단계가 아닌 칸을 누르면 카드를 그 단계로 옮긴다: 보드에서 끌어 놓기와 같은 일을
/// 휴대폰(끌기 대신 밀어서 보드를 넘긴다)과 키보드에서도 할 수 있게 한다. 누른 칸은 서버가
/// 옮길 때까지 반쯤 채워져 숨 쉰다.
fn stage_path(
    s: AppState,
    path: &str,
    stages: &[String],
    cur: Memo<Option<usize>>,
    pending: Signal<Option<String>>,
) -> View {
    // 칸마다 안쪽 여백을 두어 올렸을 때의 바탕이 막대에 딱 붙지 않게 하고, 그만큼 줄을 내어 맞춘다.
    let mut row = view().flex_row().mx(px(-3.)).test_id("stage-path");
    for (i, st) in stages.iter().enumerate() {
        let label = format::stage_label(st);
        let is_cur = move || cur.get() == Some(i);
        let place = move || match cur.get() {
            Some(c) if i < c => std::cmp::Ordering::Less,
            Some(c) if i == c => std::cmp::Ordering::Equal,
            _ => std::cmp::Ordering::Greater,
        };
        let stage = st.clone();
        let is_pending = move || pending.with(|p| p.as_deref() == Some(stage.as_str()));
        let ip = is_pending.clone();
        let bar_color = move || {
            if ip() {
                return rgba_of(ACCENT, 0.5);
            }
            match place() {
                std::cmp::Ordering::Less => rgb(ACCENT_DIM),
                std::cmp::Ordering::Equal => rgb(ACCENT),
                std::cmp::Ordering::Greater => rgb(LINE2),
            }
        };
        let fg = move || match place() {
            std::cmp::Ordering::Less => rgb(MUTED),
            std::cmp::Ordering::Equal => rgb(TEXT),
            std::cmp::Ordering::Greater => rgb(FAINT),
        };
        // 기다리는 동안 막대가 숨 쉰다.
        let breath = motion();
        effect(move || {
            if is_pending() {
                if !reduce_motion() {
                    let _ = breath.play(breathe());
                }
            } else {
                breath.reset();
            }
        });
        let (l1, l2) = (label.clone(), label.clone());
        let (card, target) = (path.to_string(), st.clone());
        let step = view()
            .relative()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(6.))
            .px(px(3.))
            .py(px(4.))
            .group()
            .cursor_pointer()
            .role(AccessibilityRole::Button)
            .label(move || {
                if is_cur() {
                    SharedString::from(l1.clone())
                } else {
                    SharedString::from(format!("{l1} 단계로 옮기기"))
                }
            })
            .disabled(is_cur)
            .on_press(move || {
                if cur.get_untracked() == Some(i) {
                    return;
                }
                pending.set(Some(target.clone()));
                s.send(Action::MoveStage {
                    card: card.clone(),
                    stage: target.clone(),
                });
                set_timeout(SERVER_WAIT, move || {
                    pending.try_set(None);
                });
            })
            // 올렸을 때의 바탕(지금 단계에서는 켜지지 않는다).
            .child(
                view()
                    .absolute()
                    .inset(px(0.))
                    .opacity(move || if is_cur() { 0f32 } else { 1. })
                    .pointer_events(PointerEvents::None)
                    .child(
                        view()
                            .absolute()
                            .inset(px(0.))
                            .rounded(rad(R_SM))
                            .bg(rgb(HOVER))
                            .opacity(0.)
                            .group_hover(|x| x.opacity(1.))
                            .eased(),
                    ),
            )
            .child(
                view()
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(bar_color)
                    .eased_colors(MS_ENTER)
                    .bind_motion(&breath),
            )
            .child(
                text(l2)
                    .text_size(fs(FS_XS))
                    .font_weight(W_MEDIUM)
                    .text_color(fg)
                    .group_hover(|x| x.text_color(rgb(TEXT)))
                    .eased_colors(MS_ENTER)
                    .truncate(),
            );
        row = row.child(step);
    }
    row
}

// ---------- 행동 단추 ----------

/// 행동 줄: 봇 멈추기 · 다음 단계 · 봇 부르기 | 미리보기 · PR · 폴더 · 터미널 · 끝내기.
/// 늘 있는 단추는 한 번만 만들고, 상태에 따라 생기고 빠지는 단추만 따로 붙였다 뗀다
/// (줄 전체를 다시 만들면 올려 둔 단추가 깜박이고 옆 단추가 뚝 밀린다).
fn actions(pn: Pane, path: String) -> View {
    let s = pn.s;
    let card = pn.card;
    // 첫 떠 있는 봇, 끝났는가.
    let live = computed(move || {
        pn.members
            .with(|m| m.iter().find_map(|(_, i)| i.as_ref().map(|i| i.id.clone())))
    });
    let done = computed(move || card.with(|c| c.status == "done"));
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
    let seen = Cell::new(None::<usize>);
    effect(move || {
        let n = preview_events.get();
        if seen.replace(Some(n)).is_some_and(|old| old != n) {
            s.send(Action::LoadCard(p.clone()));
        }
    });
    // 단추가 생기거나 빠지면 옆 단추들이 미끄러진다.
    let shape = computed(move || {
        (
            live.with(Option::is_some),
            done.get(),
            s.extra_bots.get(),
            previews.get(),
        )
    });
    let first = Cell::new(true);
    effect(move || {
        shape.with(|_| ());
        if !first.replace(false) {
            layout_ease(MS_STATE as f32);
        }
    });

    let c_edit = path.clone();
    let (c_next, c_pr, c_dir, c_term, c_done) = (
        path.clone(),
        path.clone(),
        path.clone(),
        path.clone(),
        path.clone(),
    );
    let quiet: HashSet<String> = previews.get_untracked().into_iter().collect();
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .child(show_when(
            move || live.with(Option::is_some),
            move || {
                btn_sm("봇 멈추기", Btn::Secondary).on_press(move || {
                    if let Some(id) = live.get_untracked() {
                        s.send(Action::StopInstance(id));
                    }
                })
            },
        ))
        .child(show_when(
            move || !done.get(),
            move || {
                let c = c_next.clone();
                btn_sm("다음 단계", Btn::Secondary)
                    .on_press(move || s.send(Action::Advance(c.clone())))
            },
        ))
        .child(show_when(
            move || s.extra_bots.get(),
            move || invite_toggle(s),
        ))
        .child(view().flex_1())
        // 미리보기: 서버가 1회용 주소를 주고 시스템 브라우저가 연다(휴대폰도 같다).
        .child(each(
            move || previews.get(),
            |n: &String| n.clone(),
            move |n, _| {
                let name = n.get_untracked();
                let open = name.clone();
                btn_sm(format!("미리보기 · {name}"), Btn::Secondary)
                    .test_id(&format!("preview:{name}"))
                    .bind_motion(&if quiet.contains(&name) {
                        motion()
                    } else {
                        motion().entering(fade_in())
                    })
                    .on_press(move || s.send(Action::OpenPreview(open.clone())))
            },
        ))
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
        }))
        .child(show_when(
            move || s.feature(jc_proto::features::ids::OPEN_IN_EDITOR),
            move || crate::filetools::editor_button(s, c_edit.clone()),
        ))
        .child(show_when(
            move || !done.get(),
            move || {
                let c = c_done.clone();
                btn_sm("끝내기", Btn::Ghost).on_press(move || {
                    s.send(Action::SetStatus {
                        card: c.clone(),
                        status: "done".into(),
                    })
                })
            },
        ))
}

/// "봇 부르기" 단추: 메뉴가 열리면 ›가 아래로 돌고 바탕이 깔린다. 읽어 주는 이름은 열림에 따라
/// "+ 봇 부르기"·"닫기"(보이는 글은 늘 "봇 부르기": 패널의 ×와 헷갈리지 않게).
fn invite_toggle(s: AppState) -> View {
    let open = move || s.bot_menu.get();
    btn_sm("봇 부르기", Btn::Ghost)
        .label(move || SharedString::from(if open() { "닫기" } else { "+ 봇 부르기" }))
        .accessibility_state(move || AccessibilityState {
            expanded: Some(open()),
            has_popup: true,
            ..AccessibilityState::default()
        })
        .bg(move || if open() { rgb(RAISED) } else { rgba_of(BG, 0.) })
        .on_press(move || {
            layout_ease(MS_STATE as f32);
            s.bot_menu.update(|m| *m = !*m)
        })
        .child(chevron(open))
}

// ---------- 참여 봇 ----------

/// 참여 봇 칩(둘 이상일 때만: 하나면 고를 것이 없다). 누르면 그 봇에게 말한다(`talk_to`).
/// 칩은 봇마다 한 번만 만들고, 고르면 봇 색으로 옅게 칠해지고 테두리가 넘어간다.
fn members_row(pn: Pane) -> AnyElement {
    let s = pn.s;
    let card = pn.card;
    // (봇, 표정, 고른 봇인가)
    let chips = computed(move || {
        let status = card.with(|c| c.status.clone());
        let needs = pn.needs();
        let (target, _) = pn.target.get();
        pn.members.with(|m| {
            m.iter()
                .map(|(bot, inst)| {
                    let mood = vm::mood_of(&status, needs, inst.as_ref().map(|i| i.state.as_str()));
                    (bot.clone(), mood, &target == bot)
                })
                .collect::<Vec<_>>()
        })
    });
    let many = computed(move || chips.with(|c| c.len() > 1));
    show_when(
        move || many.get(),
        move || {
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(each(
                    move || chips.get(),
                    |c: &(String, vm::Mood, bool)| c.0.clone(),
                    move |c, _| member_chip(s, c),
                ))
        },
    )
}

fn member_chip(s: AppState, c: ReadSignal<(String, vm::Mood, bool)>) -> View {
    let bot = c.with_untracked(|c| c.0.clone());
    let look = vm::bot_look(&bot);
    let color = look.color;
    let on = move || c.with(|c| c.2);
    let mood = computed(move || c.with(|c| c.1));
    let first = Cell::new(true);
    let face = {
        let look = look.clone();
        dynamic(move || {
            let a = avatar_mood(&look, mood.get(), 22.);
            if first.replace(false) {
                a
            } else {
                a.bind_motion(&motion().entering(swap_in()))
            }
        })
    };
    let name = look.name.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .pl(px(3.))
        .pr(px(10.))
        .h(px(28.))
        .rounded_full()
        .border_1()
        .bg(move || {
            if on() {
                rgba_of(color, 0.10)
            } else {
                rgba_of(color, 0.)
            }
        })
        .border_color(move || if on() { rgba_of(color, 0.6) } else { rgb(LINE) })
        .cursor_pointer()
        .hover(|x| x.bg(rgba_of(TEXT, 0.05)))
        .active(|x| x.scale(0.98))
        .eased_ms(MS_STATE)
        .role(AccessibilityRole::Button)
        .label(look.name.clone())
        .accessibility_state(move || AccessibilityState {
            selected: on(),
            ..AccessibilityState::default()
        })
        .test_id(&format!("member-{bot}"))
        .on_press(move || s.talk_to.set(Some(bot.clone())))
        .child(face)
        .child(txt(FS_MICRO, TEXT, name))
        .child(when(
            move || mood.get() == vm::Mood::Work,
            || live_dot(BLUE, 6.),
        ))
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
        .p(sp(SP_2))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE));
    for name in names {
        let look = vm::bot_look(&name);
        let c = path.clone();
        row = row.child(
            pressable(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(3.))
                    .pr(px(10.))
                    .h(px(28.))
                    .rounded_full()
                    .bg(rgb(RAISED)),
                HOVER,
                LINE2,
            )
            .role(AccessibilityRole::Button)
            .label(format!("{} 부르기", look.name))
            .test_id(&format!("invite-{name}"))
            .on_press(move || {
                layout_ease(MS_STATE as f32);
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
            .child(txt(FS_MICRO, TEXT, look.name.clone())),
        );
    }
    row
}

// ---------- 탭 ----------

/// 탭 줄. 고른 탭 밑의 강조색 밑줄이 새 탭으로 미끄러지고, 글 색이 넘어간다(굵기는 같아 탭이
/// 흔들리지 않는다). 탭 글은 머리 글과 같은 왼쪽 선(20px)에 선다.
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
    let items = [
        (CardTab::Thread, "대화"),
        (CardTab::Changes, "변경사항"),
        (CardTab::Goal, "목표"),
        (CardTab::Files, "파일"),
    ];
    let refs: Rc<Vec<(CardTab, ElementRef)>> =
        Rc::new(items.iter().map(|(t, _)| (*t, element_ref())).collect());
    let follow_refs = refs.clone();
    let underline = view()
        .absolute()
        .bottom(px(0.))
        .h(px(2.))
        .rounded(px(2.))
        .bg(rgb(ACCENT))
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .follow(move || {
            let c = s.card_tab.get();
            follow_refs.iter().find(|(t, _)| *t == c).map(|(_, r)| *r)
        })
        .follow_transition(move || {
            (!reduce_motion()).then_some(LayoutTransition::new(layout_ease_out(), MS_ENTER as f32))
        });
    let mut row = view()
        .flex_none()
        .relative()
        .flex_row()
        .px(sp(SP_5 - 10.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(underline);
    for ((t, label), (_, r)) in items.into_iter().zip(refs.iter().cloned()) {
        let on = move || s.card_tab.get() == t;
        let p = path.clone();
        let mut inner = view()
            .element_ref(&r)
            .flex_row()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(6.))
            .rounded(rad(R_SM))
            .group_hover(|x| x.bg(rgb(HOVER)))
            .eased()
            .child(
                text(label)
                    .text_size(fs(FS_SM))
                    .font_weight(W_SEMI)
                    .text_color(move || if on() { rgb(TEXT) } else { rgb(MUTED) })
                    .group_hover(|x| x.text_color(rgb(TEXT)))
                    .eased_colors(MS_STATE),
            );
        if t == CardTab::Changes {
            inner = inner.child(dynamic(move || match stat.get() {
                Some((a, d)) if a + d > 0 => diff_counts(a, d, 11.5).into_element(),
                _ => view().into_element(),
            }));
        }
        let tab = view()
            .flex_col()
            .justify_center()
            .h(px(40.))
            .px(px(4.))
            .group()
            .cursor_pointer()
            .role(AccessibilityRole::Button)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                selected: on(),
                ..AccessibilityState::default()
            })
            .on_press(move || {
                s.set_card_tab(t);
                if t == CardTab::Goal {
                    s.send(Action::LoadCard(p.clone()));
                }
            })
            .child(inner);
        // 파일 탭은 file_browser 기능이 켜졌을 때만 보인다.
        row = if t == CardTab::Files {
            row.child(show_when(
                move || s.feature(jc_proto::features::ids::FILE_BROWSER),
                move || tab.clone(),
            ))
        } else {
            row.child(tab)
        };
    }
    row
}

// ---------- 본문 ----------

fn thread_body(pn: Pane, path: String) -> View {
    let s = pn.s;
    let p = path.clone();
    let events = move || s.card_events(&p);
    let scope_path = path.clone();
    // 빈 대화에서도 목록을 미리 만들어 두어, 첫 말이 떠오르며 들어온다.
    let chat = move || {
        chat_view_or(events.clone(), Scope::Card(scope_path.clone()), || {
            empty(
                "아직 대화가 없습니다",
                "아래 칸에 할 일을 적어 보내면 워커가 이 카드의 작업 공간에서 일을 시작합니다.",
            )
        })
        .into_element()
    };
    // 원본 출력(`raw_output`)이 켜져 있으면 위에 "대화 | 원본"이 붙고, 원본이면 로그를 보인다.
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(crate::insight::raw_bar(s, path.clone()))
        .child(crate::insight::raw_or(s, path, chat))
}

/// 나란히 보기(`split_view`)의 고정 칸: 머리(제목 · 상태 · 바꾸기 · 닫기), 대화, 컴포저.
/// 컴포저는 고정한 카드의 봇에게 말한다(가운데 카드와 따로).
pub fn pinned(s: AppState, path: String) -> View {
    let p = path.clone();
    let exists = computed(move || s.snap.with(|x| x.card_by_path(&p).is_some()));
    let topic = vm::card_topic(&path);
    if !s.histories.with_untracked(|h| h.contains_key(&topic)) {
        s.send(Action::LoadHistory {
            key: topic.clone(),
            topics: vec![topic],
            limit: 600,
        });
    }
    view().flex_1().flex_col().min_h(px(0.)).child(when(
        move || exists.get(),
        move || {
            let pn = make_pane(s, &path);
            let card = pn.card;
            let key = format!("split:{path}");
            let draft = s.draft(key.clone());
            let focus = signal(0u64);
            let to = path.clone();
            let status = computed(move || (card.with(|c| c.status.clone()), pn.att.get()));
            let first = Cell::new(true);
            let head = view()
                .flex_none()
                .flex_col()
                .gap(px(6.))
                .px(sp(SP_4))
                .pt(sp(SP_3))
                .pb(sp(SP_2))
                .border_b_1()
                .border_color(rgb(LINE))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(sp(SP_2))
                        .child(icon(Icon::Pin, 14., ACCENT))
                        .child(
                            rtxt(FS_UI, TEXT, move || card.with(|c| c.title.clone()))
                                .flex_1()
                                .min_w(px(0.))
                                .font_weight(W_SEMI)
                                .truncate(),
                        )
                        .child(crate::insight::split_buttons(s, path.clone())),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(dynamic(move || {
                            let (st, a) = status.get();
                            let p = if a == Some(Attention::Running) {
                                pill_live("일하는 중")
                            } else {
                                status_pill(&st, a == Some(Attention::NeedsYou))
                            };
                            if first.replace(false) {
                                p
                            } else {
                                p.bind_motion(&motion().entering(swap_in()))
                            }
                        }))
                        .child(rtxt(FS_SUB, FAINT, move || {
                            let project = card.with(|c| c.project.clone());
                            project_label(&s.snap.get(), &project)
                        })),
                );
            let placeholder = move || {
                let (bot, _) = pn.target.get();
                format!("{}에게 말하기", vm::bot_look(&bot).name)
            };
            view()
                .flex_1()
                .flex_col()
                .min_h(px(0.))
                .child(head)
                .child(thread_body(pn, path.clone()))
                .child(
                    view()
                        .flex_none()
                        .px(sp(SP_3))
                        .pt(sp(SP_2))
                        .pb(sp(SP_3))
                        .child(crate::filetools::composer_slot_focus(
                            s,
                            key,
                            Some(path.clone()),
                            Rc::new(move || Some(card.with_untracked(|c| c.project.clone()))),
                            draft,
                            Rc::new(placeholder),
                            true,
                            Rc::new(move |t| s.say_to_card(&to, None, t)),
                            focus,
                        )),
                )
        },
    ))
}

/// 대화 탭 아래 입력. 말을 받을 봇이 쉬고 있으면 깨워서 전한다.
fn card_composer(pn: Pane, path: String, draft: Signal<String>) -> View {
    let s = pn.s;
    let card = pn.card;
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
        .px(sp(SP_4))
        .pt(sp(SP_2))
        .pb(sp(SP_4))
        .child(crate::filetools::composer_slot(
            s,
            format!("card:{path}"),
            Some(path.clone()),
            Rc::new(move || Some(card.with_untracked(|c| c.project.clone()))),
            draft,
            Rc::new(placeholder),
            true,
            Rc::new(move |t| s.send_from_composer(t)),
        ))
}

/// 늦게 오는 내용의 자리: 250ms가 지나도 안 오면 숨 쉬는 점과 흐린 글이 가운데 보인다.
fn waiting(label: &'static str) -> AnyElement {
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .p(px(32.))
        .child(loading(label))
        .into_element()
}

fn goal_body(s: AppState, path: String) -> View {
    let p = path.clone();
    let markdown = computed(move || {
        s.details.with(|d| {
            d.get(&p)
                .map(|d| strip_front_matter(&d.markdown).to_string())
        })
    });
    // 기다리는 자리를 보였으면, 내용이 올 때 흐려진 데서 떠오른다.
    let waited = Cell::new(false);
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(dynamic(move || match markdown.get() {
            Some(m) => view()
                .flex_1()
                .flex_col()
                .min_h(px(0.))
                .bind_motion(&appear_fade(waited.replace(false)))
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.))
                        .test_id("goal")
                        .child(view().px(sp(SP_5)).py(sp(SP_4)).child(md(m))),
                )
                .into_element(),
            None => {
                waited.set(true);
                waiting("목표를 불러오는 중입니다")
            }
        }))
}

/// `animate`일 때만 [`fade_in`]으로 나타나는 `Motion`.
fn appear_fade(animate: bool) -> Motion {
    if animate {
        motion().entering(fade_in())
    } else {
        motion()
    }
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

/// 변경사항: 요약 줄(파일 수 · +/− · 새로고침)과 diff 보기. 새로고침을 누르면 단추에 도는 고리가
/// 돌고, 새 diff가 오면 흐려진 데서 떠오른다.
fn diff_body(s: AppState, path: String) -> View {
    let p = path.clone();
    let text = computed(move || s.diffs.with(|d| d.get(&p).cloned()));
    // 새로고침을 눌러 서버 답을 기다리는 중(diff가 바뀌거나 잠시 지나면 끈다).
    let refreshing = signal(false);
    effect(move || {
        s.diffs.with(|_| ());
        refreshing.set(false);
    });
    // 기다리는 자리를 보였거나 새로고침했으면, 다음 내용은 흐려진 데서 떠오른다.
    let fade_next = Rc::new(Cell::new(false));
    let fade = fade_next.clone();
    // 여러 에이전트로 비교하는 중이면(`best_of_n`) diff 자리에 시도들을 나란히 보인다.
    let p = path.clone();
    let comparing = computed(move || s.comparing(&p));
    let compare_path = path.clone();
    let diff = move || {
        let (path, fade) = (path.clone(), fade.clone());
        dynamic(move || match text.get() {
            None => {
                fade.set(true);
                waiting("변경사항을 읽는 중입니다")
            }
            Some(t) => view()
                .flex_1()
                .flex_col()
                .min_h(px(0.))
                .bind_motion(&appear_fade(fade.replace(false)))
                .child(diff_loaded(s, &path, &t, refreshing, fade.clone()))
                .into_element(),
        })
    };
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(crate::ade::changes_top(s, compare_path.clone()))
        .child(
            when(comparing, move || {
                crate::ade::compare_view(s, compare_path.clone())
            })
            .otherwise(diff),
        )
}

fn diff_loaded(
    s: AppState,
    card: &str,
    text: &str,
    refreshing: Signal<bool>,
    fade_next: Rc<Cell<bool>>,
) -> View {
    let lines = vm::diff_lines(text);
    let (files, add, del) = vm::diff_stat(&lines);
    let c_load = card.to_string();
    // 터미널은 머리의 행동 줄에 있다(여기서 또 두지 않는다).
    let bar = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(sp(SP_5))
        .py(px(6.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(txt(FS_MICRO, MUTED, format!("파일 {files}개")))
        .child(diff_counts(add, del, 12.))
        .child(view().flex_1())
        .child(
            btn_busy(
                || "새로고침".to_string(),
                Btn::Ghost,
                move || refreshing.get(),
            )
            .test_id("diff-refresh")
            .on_press(move || {
                if refreshing.get_untracked() {
                    return;
                }
                refreshing.set(true);
                fade_next.set(true);
                s.send(Action::LoadDiff(c_load.clone()));
                set_timeout(SERVER_WAIT, move || {
                    refreshing.try_set(false);
                });
            }),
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
            .px(sp(SP_5))
            .py(sp(SP_2))
            .border_b_1()
            .border_color(rgb(LINE));
        if !parts.untracked.is_empty() {
            extra = extra.child(txt(FS_XS, FAINT, "git에 아직 없는 새 파일"));
            // 많으면 앞의 몇 개만(diff 보기를 밀어내지 않게).
            for f in parts.untracked.iter().take(UNTRACKED_SHOWN) {
                extra = extra.child(
                    txt(FS_MICRO, MUTED, f.clone())
                        .code_inline(FS_MICRO)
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
    // 파일 머리: 경로와 +/−. 누르면 그 파일을 접고 편다. 글꼴은 외형의 코드 글꼴(기본이면 정하지 않아
    // nsh의 고정폭 글꼴), 크기는 코드 글자 크기를 따른다.
    // 긴 줄은 패널 폭에서 접어 잘리지 않게 한다.
    let dv = component_ref::<DiffView>();
    // 줄 메모(`diff_notes`): 깃발이 꺼져 있으면 줄을 받지 않고 아무것도 그리지 않는다.
    let notes = crate::ade::LineNotes::new(s, card, &parts.patch);
    let (n1, n2, n3, n4) = (notes.clone(), notes.clone(), notes.clone(), notes);
    out.child(
        view().flex_1().min_h(px(0.)).test_id("diff").child(
            diff_view()
                .patch(SharedString::from(parts.patch))
                .layout(DiffLayout::Unified)
                .indicators(DiffIndicators::Classic)
                .soft_wrap(true)
                .render_file_header(move |f: &DiffFile| file_header(dv, f))
                .render_separator(move |sep: &DiffSeparator| separator(dv, sep))
                .select_line_on_press(move || n1.on())
                .on_line_number_press(move |l: &DiffLine| n2.press(l))
                .annotations(move || n3.annotations())
                .render_annotation(move |a: &DiffAnnotation| n4.render(a))
                .component_ref(&dv)
                .font_family(diff_font())
                .font_size(cfs(12.))
                .line_height(clh(18.))
                .classes(diff_classes())
                .size_full(),
        ),
    )
}

/// 변경사항 위에 이름을 보일 새 파일 수.
const UNTRACKED_SHOWN: usize = 8;

/// diff 보기의 파일 머리(GPUI는 파일마다 상자 머리에 경로를 썼다). › 표시가 접힘을 보인다.
fn file_header(dv: ComponentRef<DiffView>, f: &DiffFile) -> View {
    let path = f.path.to_string();
    let label = match &f.old_path {
        Some(old) if f.status == DiffFileStatus::Renamed => format!("{old} → {path}"),
        _ => path.clone(),
    };
    let collapsed = f.collapsed;
    view()
        .size_full()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .px(sp(SP_3))
        .bg(rgb(SURF))
        .border_b_1()
        .border_color(rgb(LINE))
        .cursor_pointer()
        .hover(|x| x.bg(rgb(RAISED)))
        .eased()
        .role(AccessibilityRole::Button)
        .label(label.clone())
        .accessibility_state(AccessibilityState {
            expanded: Some(!collapsed),
            ..AccessibilityState::default()
        })
        .on_press(move || {
            if let Some(api) = dv.api::<DiffViewApi>() {
                api.toggle_file(path.clone());
            }
        })
        .child(chevron(move || !collapsed))
        .child(
            txt(FS_MICRO, TEXT, label)
                .font_weight(W_MEDIUM)
                .truncate()
                .flex_1()
                .min_w(px(0.)),
        )
        .child(diff_counts(f.added as usize, f.deleted as usize, 11.5))
}

/// diff 보기의 접힌 줄 자리: 숨긴 줄 수(누르면 편다), 덩어리 머리(함수 이름)는 흐린 글,
/// 이름 없는 머리는 가는 줄 하나(첫 덩어리 앞에 빈 띠가 생기지 않게).
fn separator(dv: ComponentRef<DiffView>, sep: &DiffSeparator) -> View {
    let row = view().size_full().flex_row().items_center().px(sp(SP_3));
    if sep.lines > 0 {
        let (gap, n) = (sep.gap, sep.lines);
        return pressable(row.gap(px(6.)), SURF, RAISED)
            .role(AccessibilityRole::Button)
            .label(format!("숨긴 {n}줄 보기"))
            .on_press(move || {
                if let Some(api) = dv.api::<DiffViewApi>() {
                    api.expand(gap, None, None);
                }
            })
            .child(txt(11., FAINT, format!("⋯ {n}줄")).code(11.));
    }
    match sep
        .header
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        Some(h) => row.child(
            txt(11., FAINT, h.to_string())
                .code(11.)
                .truncate()
                .min_w(px(0.)),
        ),
        None if sep.first => row,
        None => row.child(view().flex_1().h(px(1.)).bg(rgb(LINE))),
    }
}

/// diff 보기의 글꼴: 외형의 코드 글꼴(기본이면 정하지 않아 nsh의 고정폭 글꼴). 크기는 `cfs(12.)`,
/// 줄 높이는 `clh(18.)`과 함께 쓴다(카드 diff와 여러 갈래 diff가 같게).
pub(crate) fn diff_font() -> Option<SharedString> {
    (jc_client_core::look::current().mono != MonoFont::Default).then(mono_family)
}

/// diff 보기의 색(GPUI diff 본문과 같은 어두운 색). 줄 번호는 읽을 수 있을 만큼만 흐리게.
pub(crate) fn diff_classes() -> DiffViewClasses {
    let c = |s: String| Some(SharedString::from(s));
    let mut k = DiffViewClasses::default();
    k.side = c(format!("bg-[{}] text-[{}]", hex(PANEL), hex(MUTED)));
    k.gutter = c(format!("bg-[{}]", hex(PANEL)));
    k.line_number = c(format!("text-[{}]", hex8(alpha(FAINT, 0.7))));
    k.line_added = c(format!(
        "bg-[{}] text-[{}]",
        hex8(alpha(GREEN, 0.10)),
        hex(GREEN_SOFT)
    ));
    k.line_deleted = c(format!(
        "bg-[{}] text-[{}]",
        hex8(alpha(RED, 0.10)),
        hex(RED_SOFT)
    ));
    k.separator = c(format!("bg-[{}] text-[{}]", hex(PANEL), hex(FAINT)));
    k.file_header = c(format!(
        "bg-[{}] text-[{}] border-[{}]",
        hex(SURF),
        hex(TEXT),
        hex(LINE)
    ));
    k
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
