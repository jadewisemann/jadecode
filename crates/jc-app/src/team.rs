//! 사람 사이·프로젝트 사이의 일 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈 자리).
//!
//! - 담당자·인수인계(`task_owners`): 카드 머리의 "담당" 줄(내가 맡기 · 넘기기 + 메모), 보드 타일·작업
//!   줄의 담당자 칩, 보드 머리의 "내 일" 거름 칩.
//! - PR 연결(`pr_links`): 카드 머리의 PR 줄(번호 · 상태 · 열기 · 새로고침 · 주소 넣기), 타일·작업 줄의
//!   PR 칩.
//! - 자동 실행(`automations`): 오케스트레이터 머리의 "자동" 단추 → 자동 실행 창(목록 · 켜고 끄기 ·
//!   지금 실행 · 고치기 · 새 규칙).
//! - 오케스트레이터끼리 메시지(`coordinator_mail`): 오케스트레이터 머리의 "메시지" 단추 → 읽기 전용 실
//!   창. "에이전트 입력(신뢰하지 않음)"으로 표시하고 답장 칸은 없다. 멈추기·다시 열기·보관만 있다.
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `when`·`presence`, 스냅숏마다 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::overlay::{Ime, dialog_body, field, field_label, primary_when, shake};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, Modal, now_ms, project_label};
use jc_client_core::board::{AutoWhen, Automation, MailMsg, MailThread, PrInfo};
use jc_client_core::controller::{Action, MailMark};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use jc_proto::features::ids;
use nsh_core::prelude::*;
use std::rc::Rc;

// =====================================================================
// 담당자
// =====================================================================

/// 이 카드의 담당자(깃발이 꺼져 있으면 없음).
fn owner_of(s: AppState, card: &str) -> Option<String> {
    if !s.feature(ids::TASK_OWNERS) {
        return None;
    }
    s.card_meta.with(|m| m.owners.get(card).cloned())
}

/// 이 카드의 PR(깃발이 꺼져 있으면 없음).
fn pr_of(s: AppState, card: &str) -> Option<PrInfo> {
    if !s.feature(ids::PR_LINKS) {
        return None;
    }
    s.card_meta.with(|m| m.prs.get(card).cloned())
}

/// 담당자 동그라미(이름 첫 글자). 내가 맡은 카드는 강조색이다.
fn owner_dot(name: String, mine: bool, size: f32) -> View {
    view()
        .flex_none()
        .w(px(size))
        .h(px(size))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(if mine {
            rgba_of(ACCENT, 0.22)
        } else {
            rgb(RAISED)
        })
        .border_1()
        .border_color(if mine {
            rgba_of(ACCENT, 0.55)
        } else {
            rgb(LINE2)
        })
        .child(
            txt(
                (size * 0.5).max(FS_MICRO),
                if mine { ACCENT_SOFT } else { MUTED },
                vm::initial(&name),
            )
            .font_weight(W_SEMI),
        )
}

/// PR 상태 → 알약 색.
fn pr_tone(state: &str) -> Tone {
    match state {
        "open" => Tone::Work,
        "merged" => Tone::Done,
        "closed" => Tone::Err,
        _ => Tone::Idle,
    }
}

/// 카드 머리 아래에 붙는 것: 담당 줄, PR 줄(깃발이 모두 꺼져 있으면 빈 자리).
pub fn card_extras(s: AppState, path: String) -> View {
    let p2 = path.clone();
    view()
        .flex_col()
        .child(when(
            move || s.feature(ids::TASK_OWNERS),
            move || owner_row(s, path.clone()),
        ))
        .child(when(
            move || s.feature(ids::PR_LINKS),
            move || pr_row(s, p2.clone()),
        ))
}

/// 줄 하나의 틀: 왼쪽 이름표, 오른쪽 내용.
fn meta_line(label: &'static str) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .min_h(px(28.))
        .child(
            view()
                .flex_none()
                .w(px(36.))
                .child(txt(FS_XS, FAINT, label).font_weight(W_MEDIUM)),
        )
}

/// "담당" 줄: 담당자, 내가 맡기, 넘기기(이름 + 메모).
fn owner_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let owner = computed(move || owner_of(s, &p));
    let me = computed(move || s.card_meta.with(|m| m.me.clone()));
    let mine = computed(move || owner.get().is_some_and(|o| o == me.get()));
    let open = signal(false);
    let name = signal(String::new());
    let note = signal(String::new());
    let (name_el, note_el) = (element_ref(), element_ref());
    let ime = Ime::new();
    let name_m = motion();

    let p = path.clone();
    let claim = move || {
        s.send(Action::SetOwner {
            card: p.clone(),
            owner: None,
            note: String::new(),
        })
    };
    let p = path.clone();
    let send = move || {
        let to = name.get_untracked().trim().to_string();
        if to.is_empty() {
            shake(name_m);
            name_el.focus();
            return;
        }
        layout_ease(MS_STATE as f32);
        s.send(Action::SetOwner {
            card: p.clone(),
            owner: Some(to),
            note: note.get_untracked().trim().to_string(),
        });
        batch(|| {
            open.set(false);
            name.set(String::new());
            note.set(String::new());
        });
    };
    // 넘길 사람 고르기: 다른 카드에서 본 담당자와 나(지금 담당자는 뺀다).
    let people = computed(move || {
        let cur = owner.get();
        let mut v: Vec<String> = s.card_meta.with(|m| {
            let mut v: Vec<String> = m.owners.values().cloned().collect();
            if !m.me.is_empty() {
                v.push(m.me.clone());
            }
            v
        });
        v.sort();
        v.dedup();
        v.retain(|x| Some(x) != cur.as_ref());
        v.truncate(6);
        v
    });

    let who = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .min_w(px(0.))
        .child(dynamic(move || match owner.get() {
            Some(o) => owner_dot(o, mine.get(), 18.).into_element(),
            None => view().into_element(),
        }))
        .child(
            rtxt(FS_SUB, TEXT, move || {
                owner.get().unwrap_or_else(|| "담당 없음".to_string())
            })
            .font_weight(W_MEDIUM)
            .truncate(),
        )
        .child(when(move || mine.get(), || txt(FS_XS, FAINT, "· 나")));
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(when(
            move || !mine.get(),
            move || {
                btn_sm("내가 맡기", Btn::Secondary)
                    .test_id("owner-claim")
                    .on_press(claim.clone())
            },
        ))
        .child(
            btn_sm("넘기기", Btn::Ghost)
                .test_id("owner-handoff")
                .accessibility_state(move || AccessibilityState {
                    expanded: Some(open.get()),
                    ..AccessibilityState::default()
                })
                .on_press(move || {
                    layout_ease(MS_STATE as f32);
                    open.update(|o| *o = !*o);
                    if open.get_untracked() {
                        name_el.focus();
                    }
                }),
        );
    let send2 = send.clone();
    let send3 = send.clone();
    let handoff = presence(
        move || open.get(),
        fade_in(),
        fade_out(),
        move || {
            let send = send2.clone();
            let send_btn = send3.clone();
            view()
                .test_id("handoff-box")
                .flex_col()
                .gap(sp(SP_2))
                .ml(px(44.))
                .mt(px(4.))
                .p(sp(SP_3))
                .rounded(rad(R_LG))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
                .child(view().flex_row().gap(px(6.)).child(each(
                    move || people.get(),
                    |n: &String| n.clone(),
                    move |n, _| {
                        let who = n.get_untracked();
                        let w = who.clone();
                        chip(who.clone())
                            .test_id(&format!("handoff-pick:{who}"))
                            .h(px(24.))
                            .on_press(move || {
                                name.set(w.clone());
                                note_el.focus();
                            })
                    },
                )))
                .child(
                    view().flex_col().bind_motion(&name_m).child(
                        field("handoff-name", name, name_el, ime)
                            .placeholder("넘길 사람 이름")
                            .on_submit(move |_: &str| note_el.focus()),
                    ),
                )
                .child({
                    let send = send.clone();
                    field("handoff-note", note, note_el, ime)
                        .placeholder("인수인계 메모 (어디까지 했는지, 남은 일)")
                        .on_submit(move |_: &str| send())
                })
                .child(
                    view().flex_row().justify_end().child(
                        primary_when(
                            btn_sm("넘기기", Btn::Primary).test_id("handoff-send"),
                            move || !name.get().trim().is_empty(),
                        )
                        .on_press(move || ime.then(send_btn.clone())),
                    ),
                )
        },
    );
    view()
        .test_id("card-owner")
        .flex_col()
        .mt(sp(SP_2))
        .child(
            meta_line("담당")
                .child(who)
                .child(view().flex_1())
                .child(buttons),
        )
        .child(handoff)
}

/// "PR" 줄: 번호 · 상태 · 제목, 열기 · 새로고침, 주소 넣기·바꾸기.
fn pr_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let pr = computed(move || pr_of(s, &p));
    let has = computed(move || pr.with(|p| p.is_some()));
    let editing = signal(false);
    let url = signal(String::new());
    let url_el = element_ref();
    let ime = Ime::new();
    let url_m = motion();
    let p = path.clone();
    let set = move || {
        let u = url.get_untracked().trim().to_string();
        if u.is_empty() {
            shake(url_m);
            url_el.focus();
            return;
        }
        s.send(Action::SetPr {
            card: p.clone(),
            url: u,
        });
        layout_ease(MS_STATE as f32);
        batch(|| {
            editing.set(false);
            url.set(String::new());
        });
    };
    let shown = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .min_w(px(0.))
        .flex_1()
        .child(when(
            move || has.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(sp(SP_2))
                    .min_w(px(0.))
                    .child(
                        rtxt(FS_SUB, TEXT, move || {
                            pr.with(|p| {
                                p.as_ref()
                                    .map(|p| format!("#{}", p.number))
                                    .unwrap_or_default()
                            })
                        })
                        .font_weight(W_SEMI)
                        .font_family(MONO_FAMILY),
                    )
                    .child(pill_dyn(
                        move || {
                            pr.with(|p| {
                                p.as_ref()
                                    .map(|p| format::pr_state_label(&p.state).to_string())
                                    .unwrap_or_default()
                            })
                        },
                        move || {
                            pr.with(|p| pr_tone(p.as_ref().map(|p| p.state.as_str()).unwrap_or("")))
                        },
                    ))
                    .child(
                        rtxt(FS_SUB, MUTED, move || {
                            pr.with(|p| p.as_ref().map(|p| p.title.clone()).unwrap_or_default())
                        })
                        .min_w(px(0.))
                        .truncate(),
                    )
            },
        ))
        .child(when(
            move || !has.get(),
            || txt(FS_SUB, FAINT, "연결한 PR 없음"),
        ));
    let p_refresh = path.clone();
    let buttons =
        view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(when(
                move || has.get(),
                move || {
                    let p_refresh = p_refresh.clone();
                    view()
                        .flex_row()
                        .gap(px(6.))
                        .child(btn_sm("열기", Btn::Secondary).test_id("pr-open").on_press(
                            move || {
                                if let Some(p) = pr.get_untracked() {
                                    s.open_link(&p.url, "브라우저에서 PR을 엽니다");
                                }
                            },
                        ))
                        .child(
                            btn_sm("새로고침", Btn::Ghost)
                                .test_id("pr-refresh")
                                .on_press(move || s.send(Action::RefreshPr(p_refresh.clone()))),
                        )
                },
            ))
            .child(
                btn_sm("", Btn::Ghost)
                    .test_id("pr-edit")
                    .label("PR 주소 넣기")
                    .child(rtxt(FS_SUB, MUTED, move || {
                        if has.get() { "바꾸기" } else { "PR 연결" }.to_string()
                    }))
                    .on_press(move || {
                        layout_ease(MS_STATE as f32);
                        editing.update(|e| *e = !*e);
                        if editing.get_untracked() {
                            url_el.focus();
                        }
                    }),
            );
    let set2 = set.clone();
    let p_clear = path.clone();
    let edit = presence(
        move || editing.get(),
        fade_in(),
        fade_out(),
        move || {
            let set = set.clone();
            let set_btn = set2.clone();
            let p_clear = p_clear.clone();
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .ml(px(44.))
                .mt(px(4.))
                .child(
                    view().flex_1().min_w(px(0.)).bind_motion(&url_m).child(
                        field("pr-url", url, url_el, ime)
                            .placeholder("https://github.com/…/pull/123")
                            .on_submit(move |_: &str| set()),
                    ),
                )
                .child(
                    btn_sm("붙이기", Btn::Primary)
                        .test_id("pr-set")
                        .on_press(move || ime.then(set_btn.clone())),
                )
                .child(when(
                    move || has.get(),
                    move || {
                        let p = p_clear.clone();
                        btn_sm("떼기", Btn::Ghost)
                            .test_id("pr-clear")
                            .on_press(move || {
                                layout_ease(MS_STATE as f32);
                                editing.set(false);
                                s.send(Action::SetPr {
                                    card: p.clone(),
                                    url: String::new(),
                                })
                            })
                    },
                ))
        },
    );
    view()
        .test_id("card-pr")
        .flex_col()
        .mt(px(2.))
        .child(meta_line("PR").child(shown).child(buttons))
        .child(edit)
}

// =====================================================================
// 보드 타일·작업 줄의 칩, "내 일"
// =====================================================================

/// 타일·작업 줄의 담당자 칩과 PR 칩(깃발이 꺼져 있거나 값이 없으면 빈 자리).
pub fn card_chips(s: AppState, path: String) -> AnyElement {
    when(
        move || s.feature(ids::TASK_OWNERS) || s.feature(ids::PR_LINKS),
        move || card_chips_row(s, path.clone()),
    )
    .into_element()
}

fn card_chips_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let owner = computed(move || owner_of(s, &p));
    let p = path.clone();
    let pr = computed(move || pr_of(s, &p));
    let mine = computed(move || owner.get().is_some_and(|o| s.card_meta.with(|m| m.me == o)));
    let (p1, p2) = (path.clone(), path);
    view()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .child(when(
            move || owner.with(|o| o.is_some()),
            move || {
                view()
                    .test_id(&format!("owner-chip:{p1}"))
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .label(move || format!("담당 {}", owner.get().unwrap_or_default()))
                    .child(dynamic(move || {
                        owner_dot(owner.get().unwrap_or_default(), mine.get(), 18.).into_element()
                    }))
            },
        ))
        .child(when(
            move || pr.with(|p| p.is_some()),
            move || {
                view()
                    .test_id(&format!("pr-chip:{p2}"))
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(LINE2))
                    .label(move || {
                        pr.with(|p| {
                            p.as_ref()
                                .map(|p| {
                                    format!("PR #{} {}", p.number, format::pr_state_label(&p.state))
                                })
                                .unwrap_or_default()
                        })
                    })
                    .child(
                        view()
                            .w(px(6.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(move || {
                                rgb(pr_tone(&pr.with(|p| {
                                    p.as_ref().map(|p| p.state.clone()).unwrap_or_default()
                                }))
                                .colors()
                                .2)
                            })
                            .eased_colors(MS_STATE),
                    )
                    .child(rtxt(FS_XS, MUTED, move || {
                        pr.with(|p| {
                            p.as_ref()
                                .map(|p| format!("#{}", p.number))
                                .unwrap_or_default()
                        })
                    }))
            },
        ))
}

/// 보드 머리의 "내 일" 거름 칩(`task_owners`). 켜면 내가 맡은 카드만 보인다.
/// 깃발이 꺼져 있으면 아무 노드도 넣지 않는다(머리의 간격이 그대로다).
pub fn mine_toggle(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::TASK_OWNERS),
        move || {
            let on = move || s.mine_only.get();
            toggle_chip("내 일", on, ACCENT)
                .flex_none()
                .test_id("mine-toggle")
                .on_press(move || {
                    layout_ease(MS_STATE as f32);
                    s.mine_only.update(|m| *m = !*m)
                })
        },
    )
    .into_element()
}

// =====================================================================
// 오케스트레이터 머리: 자동 실행 · 메시지
// =====================================================================

/// 오케스트레이터 머리에 붙는 것: "자동" 단추, "메시지" 단추. 깃발이 모두 꺼져 있으면 아무 노드도
/// 넣지 않는다(머리의 간격이 그대로다).
pub fn orch_extras(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::AUTOMATIONS) || s.feature(ids::COORDINATOR_MAIL),
        move || orch_extras_row(s),
    )
    .into_element()
}

fn orch_extras_row(s: AppState) -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(when(
            move || s.feature(ids::AUTOMATIONS),
            move || {
                let n = move || {
                    let p = s.project.get().or_else(|| s.current_or_first_project());
                    s.automations.with(|m| {
                        p.and_then(|p| m.get(&p).map(|v| v.iter().filter(|r| r.enabled).count()))
                            .unwrap_or(0)
                    })
                };
                btn_sm("자동", Btn::Secondary)
                    .test_id("orch-automations")
                    .label("자동 실행")
                    .child(rtxt(FS_XS, FAINT, move || match n() {
                        0 => String::new(),
                        k => k.to_string(),
                    }))
                    .on_press(move || s.open_modal(Modal::Automations))
            },
        ))
        .child(when(
            move || s.feature(ids::COORDINATOR_MAIL),
            move || {
                // 이 프로젝트의 실을 아직 읽지 않았으면 읽는다(숫자를 보이려고).
                effect(move || {
                    let p = s
                        .project
                        .get()
                        .or_else(|| untracked(|| s.current_or_first_project()));
                    if let Some(p) = p
                        && !s.mail.with(|m| m.contains_key(&p))
                    {
                        untracked(|| s.send(Action::LoadMail(p)));
                    }
                });
                let n = move || {
                    let p = s.project.get().or_else(|| s.current_or_first_project());
                    s.mail.with(|m| {
                        p.and_then(|p| m.get(&p).map(|v| v.iter().filter(|t| !t.archived).count()))
                            .unwrap_or(0)
                    })
                };
                btn_sm("메시지", Btn::Secondary)
                    .test_id("orch-mail")
                    .label("다른 프로젝트 메시지")
                    .child(rtxt(FS_XS, FAINT, move || match n() {
                        0 => String::new(),
                        k => k.to_string(),
                    }))
                    .on_press(move || s.open_modal(Modal::Mail))
            },
        ))
}

// =====================================================================
// 자동 실행 창
// =====================================================================

/// 편집 칸의 "언제" 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Every,
    Daily,
    Weekdays,
    Intake,
    Stuck,
    Done,
}

impl Kind {
    fn of(w: &AutoWhen) -> Self {
        match w {
            AutoWhen::Every { .. } => Kind::Every,
            AutoWhen::Daily { .. } => Kind::Daily,
            AutoWhen::Weekdays { .. } => Kind::Weekdays,
            AutoWhen::Intake { .. } => Kind::Intake,
            AutoWhen::Stuck { .. } => Kind::Stuck,
            AutoWhen::CardDone => Kind::Done,
        }
    }
}

/// 편집 칸의 값들.
#[derive(Clone, Copy)]
struct Draft {
    id: Signal<String>,
    enabled: Signal<bool>,
    name: Signal<String>,
    prompt: Signal<String>,
    kind: Signal<Kind>,
    /// 분(마다·멈춤) 또는 시간(마다, `hours`일 때).
    amount: Signal<String>,
    hours: Signal<bool>,
    at: Signal<String>,
    connector: Signal<String>,
}

impl Draft {
    fn new() -> Self {
        Self {
            id: signal(String::new()),
            enabled: signal(true),
            name: signal(String::new()),
            prompt: signal(String::new()),
            kind: signal(Kind::Weekdays),
            amount: signal("1".into()),
            hours: signal(true),
            at: signal("09:00".into()),
            connector: signal(String::new()),
        }
    }

    fn load(&self, r: Option<&Automation>) {
        let blank = Automation {
            when: AutoWhen::Weekdays { at: "09:00".into() },
            enabled: true,
            ..Default::default()
        };
        let r = r.unwrap_or(&blank);
        batch(|| {
            self.id.set(r.id.clone());
            self.enabled.set(r.enabled);
            self.name.set(r.name.clone());
            self.prompt.set(r.prompt.clone());
            self.kind.set(Kind::of(&r.when));
            match &r.when {
                AutoWhen::Every { minutes } if minutes % 60 == 0 => {
                    self.amount.set((minutes / 60).to_string());
                    self.hours.set(true);
                }
                AutoWhen::Every { minutes } | AutoWhen::Stuck { minutes } => {
                    self.amount.set(minutes.to_string());
                    self.hours.set(false);
                }
                AutoWhen::Daily { at } | AutoWhen::Weekdays { at } => self.at.set(at.clone()),
                AutoWhen::Intake { connector } => self.connector.set(connector.clone()),
                AutoWhen::CardDone => {}
            }
        });
    }

    /// 칸 값으로 규칙을 만든다. 숫자가 틀리면 `Err(칸 이름)`.
    fn build(&self) -> Result<Automation, &'static str> {
        let n = || -> Result<u32, &'static str> {
            self.amount
                .get_untracked()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("amount")
        };
        let when = match self.kind.get_untracked() {
            Kind::Every => AutoWhen::Every {
                minutes: n()? * if self.hours.get_untracked() { 60 } else { 1 },
            },
            Kind::Daily => AutoWhen::Daily {
                at: self.at.get_untracked().trim().to_string(),
            },
            Kind::Weekdays => AutoWhen::Weekdays {
                at: self.at.get_untracked().trim().to_string(),
            },
            Kind::Intake => AutoWhen::Intake {
                connector: self.connector.get_untracked().trim().to_string(),
            },
            Kind::Stuck => AutoWhen::Stuck { minutes: n()? },
            Kind::Done => AutoWhen::CardDone,
        };
        let prompt = self.prompt.get_untracked().trim().to_string();
        if prompt.is_empty() {
            return Err("prompt");
        }
        Ok(Automation {
            id: self.id.get_untracked(),
            name: self.name.get_untracked().trim().to_string(),
            enabled: self.enabled.get_untracked(),
            prompt,
            when,
            ..Default::default()
        })
    }
}

/// 자동 실행 창: 위에 규칙 목록, 아래에 고치기·새 규칙 칸.
pub fn automations_dialog(s: AppState) -> View {
    let project = s.current_or_first_project().unwrap_or_default();
    let compact = horizontal_size_class() == SizeClass::Compact;
    let p = project.clone();
    let rules = computed(move || {
        s.automations
            .with(|m| m.get(&p).cloned().unwrap_or_default())
    });
    let p = project.clone();
    let loaded = computed(move || s.automations.with(|m| m.contains_key(&p)));
    let d = Draft::new();
    let ime = Ime::new();
    let (prompt_el, amount_m, prompt_m) = (element_ref(), motion(), motion());
    let pick = Rc::new(move |r: Option<Automation>| {
        layout_ease(MS_STATE as f32);
        d.load(r.as_ref());
        if r.is_none() {
            prompt_el.focus();
        }
    });

    let pr = project.clone();
    let save = move || match d.build() {
        Ok(rule) => {
            s.send(Action::SaveAutomation {
                project: pr.clone(),
                rule,
            });
            d.load(None);
        }
        Err("prompt") => {
            shake(prompt_m);
            prompt_el.focus();
        }
        Err(_) => shake(amount_m),
    };

    let pick_row = pick.clone();
    let pr = project.clone();
    let list = view()
        .flex_col()
        .gap(px(2.))
        .child(each(
            move || rules.get(),
            |r: &Automation| r.id.clone(),
            move |r, _| rule_row(s, pr.clone(), r, d, pick_row.clone()),
        ))
        .child(when(
            move || !loaded.get(),
            || view().p(sp(SP_3)).child(loading("읽는 중")),
        ))
        .child(when(
            move || loaded.get() && rules.with(|r| r.is_empty()),
            || {
                view().px(px(10.)).py(sp(SP_2)).child(txt(
                    FS_SUB,
                    FAINT,
                    "아직 규칙이 없습니다. 아래에서 만듭니다.",
                ))
            },
        ));

    // 편집 칸.
    let kinds: Vec<(Kind, SharedString)> = vec![
        (Kind::Every, "마다".into()),
        (Kind::Daily, "매일".into()),
        (Kind::Weekdays, "평일".into()),
        (Kind::Intake, "새 일".into()),
        (Kind::Stuck, "멈춤".into()),
        (Kind::Done, "끝남".into()),
    ];
    let kind_pick = seg_tabs(
        kinds,
        move || d.kind.get(),
        move |k| {
            layout_ease(MS_STATE as f32);
            d.kind.set(k)
        },
    )
    .test_id("auto-kind");
    let amount_el = element_ref();
    let at_el = element_ref();
    let conn_el = element_ref();
    let params = dynamic(move || {
        let k = d.kind.get();
        untracked(|| match k {
            Kind::Every => view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(
                    view()
                        .w(px(80.))
                        .bind_motion(&amount_m)
                        .child(field("auto-amount", d.amount, amount_el, ime).placeholder("1")),
                )
                .child(seg_tabs(
                    vec![(false, "분".into()), (true, "시간".into())],
                    move || d.hours.get(),
                    move |h| d.hours.set(h),
                ))
                .child(txt(FS_SUB, FAINT, "마다"))
                .into_element(),
            Kind::Daily | Kind::Weekdays => view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(
                    FS_SUB,
                    MUTED,
                    if k == Kind::Daily {
                        "매일"
                    } else {
                        "평일(월~금)"
                    },
                ))
                .child(
                    view()
                        .w(px(96.))
                        .child(field("auto-at", d.at, at_el, ime).placeholder("09:00")),
                )
                .child(txt(FS_SUB, FAINT, "서버 시각"))
                .into_element(),
            Kind::Intake => view()
                .flex_col()
                .gap(px(6.))
                .child(
                    field("auto-connector", d.connector, conn_el, ime)
                        .placeholder("커넥터 이름 (비우면 아무 출처)"),
                )
                .into_element(),
            Kind::Stuck => view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(FS_SUB, MUTED, "카드가"))
                .child(
                    view()
                        .w(px(80.))
                        .bind_motion(&amount_m)
                        .child(field("auto-amount", d.amount, amount_el, ime).placeholder("30")),
                )
                .child(txt(FS_SUB, MUTED, "분 동안 아무 일이 없으면"))
                .into_element(),
            Kind::Done => view()
                .child(txt(FS_SUB, MUTED, "이 프로젝트의 카드가 끝날 때마다"))
                .into_element(),
        })
    });
    let name_el = element_ref();
    let editor = view()
        .test_id("auto-editor")
        .flex_col()
        .gap(sp(SP_3))
        .pt(sp(SP_3))
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(
                    rtxt(FS_SM, TEXT, move || {
                        if d.id.get().is_empty() {
                            "새 규칙".to_string()
                        } else {
                            "규칙 고치기".to_string()
                        }
                    })
                    .font_weight(W_SEMI),
                )
                .child(view().flex_1())
                .child(when(move || !d.id.get().is_empty(), {
                    let pick = pick.clone();
                    move || {
                        let pick = pick.clone();
                        btn_sm("새 규칙", Btn::Ghost)
                            .test_id("auto-new")
                            .on_press(move || pick(None))
                    }
                })),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.))
                .child(field_label("언제"))
                .child(kind_pick)
                .child(params),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.))
                .child(field_label("오케스트레이터에게 보낼 지시"))
                .child(
                    view().flex_col().bind_motion(&prompt_m).child(
                        input_box(
                            nsh_base::input()
                                .element_ref(&prompt_el)
                                .test_id("auto-prompt")
                                .multiline(true)
                                .value(d.prompt)
                                .on_change(move |t: &str| d.prompt.set(t.to_string()))
                                .on_composition_change(move |c: &Composition| {
                                    ime.composing.set(if c.composing {
                                        Some(prompt_el)
                                    } else {
                                        None
                                    })
                                })
                                .placeholder("예: 막힌 카드를 정리하고 사람에게 물을 것을 모아 줘"),
                        )
                        .min_h(px(72.))
                        .max_h(px(160.)),
                    ),
                ),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.))
                .child(field_label("이름 (비우면 지시 첫 줄)"))
                .child(field("auto-name", d.name, name_el, ime).placeholder("아침 정리")),
        );

    let body = view()
        .flex_col()
        .gap(sp(SP_3))
        .child(
            scroll()
                .max_h(px(if compact { 200. } else { 240. }))
                .child(list),
        )
        .child(editor);
    let label = s.snap.with_untracked(|x| project_label(x, &project));
    dialog_surface(if compact { 560. } else { 680. })
        .test_id("automations-dialog")
        .child(dialog_head(
            "자동 실행",
            Some(format!(
                "{label} · 정한 때가 되면 오케스트레이터에게 지시를 보냅니다"
            )),
        ))
        .child(dialog_body().child(body))
        .child(dialog_foot(
            Some(view().child(txt(
                FS_MICRO,
                FAINT,
                "오케스트레이터가 쉬고 있으면 깨워서 보냅니다",
            ))),
            vec![
                btn("닫기", Btn::Ghost).on_press(move || s.close_modal()),
                primary_when(
                    btn("저장", Btn::Primary).test_id("auto-save"),
                    move || !d.prompt.get().trim().is_empty(),
                )
                .on_press(move || ime.then(save.clone())),
            ],
        ))
}

/// 규칙 한 줄: 켜고 끄기, 이름·언제·마지막 실행, 실행·지우기. 누르면 아래 칸에서 고친다.
fn rule_row(
    s: AppState,
    project: String,
    r: ReadSignal<Automation>,
    d: Draft,
    pick: Rc<dyn Fn(Option<Automation>)>,
) -> View {
    let id = r.with_untracked(|r| r.id.clone());
    let editing = {
        let id = id.clone();
        move || d.id.get() == id
    };
    let e2 = editing.clone();
    let clock = signal(now_ms());
    set_interval(std::time::Duration::from_secs(30), move || {
        let _ = clock.try_set(now_ms());
    });
    let (p1, p2, p3) = (project.clone(), project.clone(), project);
    let (i1, i2) = (id.clone(), id.clone());
    let enabled = move || r.with(|r| r.enabled);
    let sub = move || {
        r.with(|r| {
            let last = if r.last_run_ms == 0 {
                "아직 돌지 않음".to_string()
            } else {
                format!(
                    "{} · {}",
                    format::ago(clock.get(), r.last_run_ms),
                    r.last_result
                )
            };
            format!("{} · {last}", r.when_label)
        })
    };
    pressable(
        view()
            .test_id(&format!("auto-row:{id}"))
            .flex_row()
            .items_center()
            .gap(sp(SP_3))
            .px(px(10.))
            .py(px(8.))
            .rounded(rad(R_MD))
            .bg(selectable_bg(editing, RAISED, rgba_of(PANEL, 0.)))
            .role(AccessibilityRole::Button)
            .label(move || r.with(|r| r.name.clone()))
            .accessibility_state(move || AccessibilityState {
                selected: e2(),
                ..AccessibilityState::default()
            })
            .on_press(move || pick(Some(r.get_untracked()))),
        HOVER,
        RAISED,
    )
    .child(
        switch(enabled)
            .test_id(&format!("auto-toggle:{i1}"))
            .label("켜기")
            .on_press(move || {
                let mut rule = r.get_untracked();
                rule.enabled = !rule.enabled;
                s.send(Action::SaveAutomation {
                    project: p1.clone(),
                    rule,
                });
            }),
    )
    .child(
        view()
            .flex_1()
            .min_w(px(0.))
            .flex_col()
            .gap(px(1.))
            .child(
                text(move || r.with(|r| r.name.clone()))
                    .text_size(fs(FS_SM))
                    .font_weight(W_MEDIUM)
                    .text_color(move || if enabled() { rgb(TEXT) } else { rgb(FAINT) })
                    .eased_colors(MS_STATE)
                    .truncate(),
            )
            .child(rtxt(FS_XS, FAINT, sub).truncate()),
    )
    .child(
        btn_sm("지금 실행", Btn::Secondary)
            .test_id(&format!("auto-run:{i2}"))
            .on_press(move || {
                s.send(Action::RunAutomation {
                    project: p2.clone(),
                    id: r.with_untracked(|r| r.id.clone()),
                })
            }),
    )
    .child(
        confirm_btn("지우기", "정말 지우기", move || {
            s.send(Action::RemoveAutomation {
                project: p3.clone(),
                id: r.with_untracked(|r| r.id.clone()),
            })
        })
        .test_id(&format!("auto-del:{id}")),
    )
}

// =====================================================================
// 다른 프로젝트 메시지 창(읽기 전용)
// =====================================================================

/// 다른 프로젝트 오케스트레이터와 주고받은 메시지. 사람은 읽기만 한다: 답장 칸이 없고, 멈추기·다시
/// 열기·보관만 있다. 받은 글은 "에이전트 입력(신뢰하지 않음)"으로 표시한다.
pub fn mail_dialog(s: AppState) -> View {
    let project = s.current_or_first_project().unwrap_or_default();
    let compact = horizontal_size_class() == SizeClass::Compact;
    let show_archived = signal(false);
    let p = project.clone();
    let all = computed(move || s.mail.with(|m| m.get(&p).cloned().unwrap_or_default()));
    let p = project.clone();
    let loaded = computed(move || s.mail.with(|m| m.contains_key(&p)));
    let shown = computed(move || {
        let arch = show_archived.get();
        all.with(|v| {
            v.iter()
                .filter(|t| arch || !t.archived)
                .cloned()
                .collect::<Vec<MailThread>>()
        })
    });
    let archived_n = computed(move || all.with(|v| v.iter().filter(|t| t.archived).count()));
    // 고른 실(없으면 첫 실).
    let sel = computed(move || {
        let want = s.mail_sel.get();
        shown.with(|v| {
            want.as_ref()
                .and_then(|w| v.iter().find(|t| &t.peer == w))
                .or_else(|| v.first())
                .cloned()
        })
    });
    let peer = computed(move || sel.with(|t| t.as_ref().map(|t| t.peer.clone())));
    let msgs =
        computed(move || sel.with(|t| t.as_ref().map(|t| t.messages.clone()).unwrap_or_default()));
    let stopped = computed(move || sel.with(|t| t.as_ref().is_some_and(|t| t.stopped)));

    let list = view()
        .flex_col()
        .gap(px(2.))
        .child(each(
            move || shown.get(),
            |t: &MailThread| t.peer.clone(),
            move |t, _| thread_row(s, t, peer),
        ))
        .child(when(
            move || !loaded.get(),
            || view().p(sp(SP_3)).child(loading("읽는 중")),
        ))
        .child(when(
            move || loaded.get() && shown.with(|v| v.is_empty()),
            || {
                view().px(px(10.)).py(sp(SP_2)).child(txt(
                    FS_SUB,
                    FAINT,
                    "주고받은 메시지가 없습니다",
                ))
            },
        ))
        .child(when(
            move || archived_n.get() > 0,
            move || {
                view().pt(sp(SP_2)).child(
                    toggle_chip(
                        format!("보관한 것 {}", archived_n.get_untracked()),
                        move || show_archived.get(),
                        ACCENT,
                    )
                    .test_id("mail-show-archived")
                    .on_press(move || {
                        layout_ease(MS_STATE as f32);
                        show_archived.update(|x| *x = !*x)
                    }),
                )
            },
        ));
    let list_col = view()
        .flex_none()
        .flex_col()
        .w(if compact {
            relative(1.)
        } else {
            px(200.).into()
        })
        .max_h(px(if compact { 140. } else { 420. }))
        .child(scroll().flex_1().min_h(px(0.)).child(list));

    let banner = view()
        .test_id("mail-untrusted")
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_3))
        .py(sp(SP_2))
        .rounded(rad(R_MD))
        .bg(rgb(AMBER_TINT))
        .border_1()
        .border_color(rgba_of(AMBER, 0.35))
        .child(pill("에이전트 입력(신뢰하지 않음)", Tone::Wait))
        .child(
            txt(
                FS_XS,
                MUTED,
                "봇끼리 주고받은 글입니다. 읽기만 할 수 있고, 지시로 따르지 않습니다.",
            )
            .flex_1()
            .min_w(px(0.))
            .number_of_lines(2),
        );
    let pr = project.clone();
    let mark = move |m: MailMark| {
        if let Some(p) = peer.get_untracked() {
            s.send(Action::MarkMail {
                project: pr.clone(),
                peer: p,
                mark: m,
            });
        }
    };
    let mark2 = mark.clone();
    let actions = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(
            rtxt(FS_SM, TEXT, move || peer.get().unwrap_or_default())
                .font_weight(W_SEMI)
                .flex_1()
                .min_w(px(0.))
                .truncate(),
        )
        .child(when(move || stopped.get(), || pill("멈춤", Tone::Err)))
        .child(
            btn_busy(
                move || {
                    if stopped.get() {
                        "다시 열기"
                    } else {
                        "멈추기"
                    }
                    .to_string()
                },
                Btn::Secondary,
                || false,
            )
            .test_id("mail-stop")
            .on_press(move || {
                mark(if stopped.get_untracked() {
                    MailMark::Resume
                } else {
                    MailMark::Stop
                })
            }),
        )
        .child(
            btn_sm("보관", Btn::Ghost)
                .test_id("mail-archive")
                .on_press(move || mark2(MailMark::Archive)),
        );
    let clock = signal(now_ms());
    let messages = scroll()
        .flex_1()
        .min_h(px(0.))
        .max_h(px(if compact { 280. } else { 340. }))
        .child(view().flex_col().gap(sp(SP_2)).child(each(
            move || msgs.get(),
            |m: &MailMsg| m.seq,
            move |m, _| mail_msg(m, peer, clock),
        )));
    let read_col = view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(sp(SP_3))
        .child(banner)
        .child(when(
            move || peer.with(|p| p.is_some()),
            move || {
                view()
                    .flex_col()
                    .gap(sp(SP_3))
                    .child(actions.clone())
                    .child(messages.clone())
            },
        ));
    let body = if compact {
        view()
            .flex_col()
            .gap(sp(SP_3))
            .child(list_col)
            .child(read_col)
    } else {
        view()
            .flex_row()
            .items_start()
            .gap(sp(SP_4))
            .child(list_col)
            .child(read_col)
    };
    let label = s.snap.with_untracked(|x| project_label(x, &project));
    dialog_surface(if compact { 560. } else { 760. })
        .test_id("mail-dialog")
        .child(dialog_head(
            "다른 프로젝트 메시지",
            Some(format!("{label} · 오케스트레이터끼리 주고받은 글")),
        ))
        .child(dialog_body().child(body))
        .child(dialog_foot(
            Some(view().child(txt(
                FS_MICRO,
                FAINT,
                "비밀처럼 보이는 글은 서버가 가립니다 · 답장할 수 없습니다",
            ))),
            vec![btn("닫기", Btn::Ghost).on_press(move || s.close_modal())],
        ))
}

/// 메시지 실 한 줄: 상대 프로젝트와 마지막 글. 고르면 바탕이 넘어간다.
fn thread_row(s: AppState, t: ReadSignal<MailThread>, current: Memo<Option<String>>) -> View {
    let peer = t.with_untracked(|t| t.peer.clone());
    let me = peer.clone();
    let on = {
        let peer = peer.clone();
        move || current.with(|c| c.as_deref() == Some(peer.as_str()))
    };
    let on2 = on.clone();
    pressable(
        view()
            .test_id(&format!("mail-thread:{peer}"))
            .flex_col()
            .gap(px(1.))
            .px(px(10.))
            .py(px(7.))
            .rounded(rad(R_MD))
            .bg(selectable_bg(on, RAISED, rgba_of(PANEL, 0.)))
            .role(AccessibilityRole::Button)
            .label(peer.clone())
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            })
            .on_press(move || s.mail_sel.set(Some(me.clone()))),
        HOVER,
        RAISED,
    )
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(
                txt(FS_SM, TEXT, peer)
                    .font_weight(W_MEDIUM)
                    .flex_1()
                    .min_w(px(0.))
                    .truncate(),
            )
            .child(when(
                move || t.with(|t| t.stopped),
                || txt(FS_MICRO, RED_SOFT, "멈춤"),
            )),
    )
    .child(
        rtxt(FS_XS, FAINT, move || {
            t.with(|t| {
                t.messages
                    .last()
                    .map(|m| m.text.lines().next().unwrap_or("").to_string())
                    .unwrap_or_default()
            })
        })
        .truncate(),
    )
}

/// 메시지 하나: 받음/보냄, 언제, 글(그대로), 가린 비밀 수.
fn mail_msg(m: ReadSignal<MailMsg>, peer: Memo<Option<String>>, clock: Signal<u64>) -> View {
    let m0 = m.get_untracked();
    let incoming = m0.dir == "in";
    view()
        .test_id(&format!("mail-msg:{}", m0.seq))
        .flex_col()
        .gap(px(4.))
        .px(sp(SP_3))
        .py(sp(SP_2))
        .rounded(rad(R_MD))
        .bg(if incoming {
            rgb(SURF)
        } else {
            rgba_of(ACCENT, 0.08)
        })
        .border_1()
        .border_color(if incoming {
            rgb(LINE)
        } else {
            rgba_of(ACCENT, 0.25)
        })
        .bind_motion(&rising())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(icon(
                    if incoming { Icon::Inbox } else { Icon::ArrowUp },
                    12.,
                    FAINT,
                ))
                .child(rtxt(FS_XS, MUTED, move || {
                    let who = peer.get().unwrap_or_default();
                    if incoming {
                        format!("{who}에서 받음")
                    } else {
                        format!("{who}에 보냄")
                    }
                }))
                .child(view().flex_1())
                .child(rtxt(FS_MICRO, FAINT, move || {
                    format::ago(clock.get(), m.with(|m| m.ts))
                })),
        )
        .child(
            text(move || m.with(|m| m.text.clone()))
                .text_size(fs(FS_SM))
                .text_color(rgb(TEXT))
                .line_height(px(19.))
                .selectable(true),
        )
        .child(when(
            move || m.with(|m| m.redacted > 0),
            move || {
                rtxt(FS_MICRO, AMBER_SOFT, move || {
                    format!(
                        "비밀처럼 보이는 글 {}개를 가렸습니다",
                        m.with(|m| m.redacted)
                    )
                })
            },
        ))
}

impl AppState {
    /// 바깥 주소를 브라우저로 연다(PR 같은 것). 열면 알림을 띄운다.
    pub fn open_link(&self, url: &str, note: &str) {
        drop(nsh_core::element::open_url(url.to_string()));
        self.toast(note, false);
    }
}
