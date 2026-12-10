//! Cursor Projects 풍 기능의 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈 자리).
//!
//! - 프로젝트 맥락 파일(`project_context`): 오케스트레이터 머리의 "맥락" 단추 → 맥락 창(목록 · 보기 ·
//!   고치기 · 새 파일). ⌘K "프로젝트 맥락 파일"로도 연다.
//! - 조정만 하는 오케스트레이터(`strict_coordinator`): 오케스트레이터 머리의 "조정만" 알약.
//! - 하위 카드(`fan_out`): 카드 머리의 상위 카드 줄과 "하위 카드 n/m" 묶음(펼치면 목록과 쪼개기 칸),
//!   보드 타일·작업 줄의 "하위 n/m" 칩.
//! - 완료 후 검토 대기(`review_return`): 카드 머리의 검토 막대(받기 · 돌려보내기 + 메모), 보드 타일·작업
//!   줄의 "검토 대기" 칩. 확인 요청 화면에서는 보통 질문처럼 "받기"·"돌려보내기" 단추로 답한다.
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `presence`, 스냅숏마다 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::overlay::{Ime, dialog_body, field, field_label, primary_when, shake};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, Modal, project_label};
use jc_client_core::board::{Card, ContextFile, EventRow};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use jc_proto::features::{ids, review};
use nsh_core::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

// =====================================================================
// 오케스트레이터 머리
// =====================================================================

/// 오케스트레이터 머리에 붙는 것: "조정만" 알약, "맥락" 단추. 깃발이 모두 꺼져 있으면 아무 노드도
/// 넣지 않는다(머리의 간격이 그대로다).
pub fn orch_extras(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::STRICT_COORDINATOR) || s.feature(ids::PROJECT_CONTEXT),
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
            move || s.feature(ids::STRICT_COORDINATOR),
            || {
                pill("조정만", Tone::Idle)
                    .test_id("orch-strict")
                    .label("조정만 하는 오케스트레이터: 코드를 고치지 않고 계획하고 맡긴다")
            },
        ))
        .child(when(
            move || s.feature(ids::PROJECT_CONTEXT),
            move || {
                let n = move || {
                    let p = s.current_or_first_project().unwrap_or_default();
                    s.contexts.with(|m| m.get(&p).map(|v| v.len()).unwrap_or(0))
                };
                btn_sm("맥락", Btn::Secondary)
                    .test_id("orch-context")
                    .label("프로젝트 맥락 파일")
                    .child(rtxt(FS_XS, FAINT, move || match n() {
                        0 => String::new(),
                        k => k.to_string(),
                    }))
                    .on_press(move || s.open_modal(Modal::Context))
            },
        ))
}

// =====================================================================
// 맥락 창
// =====================================================================

/// 프로젝트 맥락 파일 창: 왼쪽 목록(+ 새 파일), 오른쪽 글. 저장하면 서버가 파일에 쓰고 봇이 읽는다.
pub fn context_dialog(s: AppState) -> View {
    let project = s.current_or_first_project().unwrap_or_default();
    let compact = horizontal_size_class() == SizeClass::Compact;
    let p = project.clone();
    let files = computed(move || s.contexts.with(|m| m.get(&p).cloned().unwrap_or_default()));
    let p = project.clone();
    let loaded = computed(move || s.contexts.with(|m| m.contains_key(&p)));
    let name = signal(String::new());
    let text = signal(String::new());
    // 사람이 고치기 시작했으면 서버 글이 늦게 와도 덮어쓰지 않는다.
    let dirty = signal(false);
    let (name_el, text_el) = (element_ref(), element_ref());
    let ime = Ime::new();
    let name_m = motion();

    let pr = project.clone();
    let pick = Rc::new(move |n: Option<String>| {
        let cached = n.as_ref().and_then(|n| {
            s.context_docs
                .with_untracked(|m| m.get(&format!("{pr}/{n}")).cloned())
        });
        batch(|| {
            dirty.set(false);
            name.set(String::new());
            text.set(cached.clone().unwrap_or_default());
            s.context_sel.set(n.clone());
        });
        match n {
            Some(n) if cached.is_none() => {
                s.send(jc_client_core::controller::Action::OpenContext {
                    project: pr.clone(),
                    name: n,
                })
            }
            Some(_) => {}
            None => name_el.focus(),
        }
    });

    // 처음 목록이 오면 첫 파일을 연다(고른 것이 있으면 그것). 빈 목록이면 새 파일 쓰기.
    {
        let pick = pick.clone();
        let done = Cell::new(false);
        effect(move || {
            if !loaded.get() || done.get() {
                return;
            }
            done.set(true);
            let list = files.get_untracked();
            let keep = s
                .context_sel
                .get_untracked()
                .filter(|n| list.iter().any(|f| &f.name == n));
            untracked(|| pick(keep.or_else(|| list.first().map(|f| f.name.clone()))));
        });
    }
    // 고른 파일의 글이 도착하면 채운다.
    let pr = project.clone();
    let doc = computed(move || {
        s.context_sel.get().and_then(|n| {
            s.context_docs
                .with(|m| m.get(&format!("{pr}/{n}")).cloned())
        })
    });
    effect(move || {
        if let Some(d) = doc.get()
            && !dirty.get_untracked()
        {
            text.set(d);
        }
    });

    let pr = project.clone();
    let save = move || {
        let n = s
            .context_sel
            .get_untracked()
            .unwrap_or_else(|| name.get_untracked().trim().to_string());
        if n.is_empty() {
            shake(name_m);
            name_el.focus();
            return;
        }
        dirty.set(false);
        s.send(jc_client_core::controller::Action::SaveContext {
            project: pr.clone(),
            name: n,
            text: text.get_untracked(),
        });
    };

    // 왼쪽: 파일 목록과 새 파일 줄.
    let pick_row = pick.clone();
    let list = view()
        .flex_col()
        .gap(px(2.))
        .child(each(
            move || files.get(),
            |f: &ContextFile| f.name.clone(),
            move |f, _| file_row(s, f, pick_row.clone()),
        ))
        .child(when(
            move || !loaded.get(),
            || view().p(sp(SP_3)).child(loading("읽는 중")),
        ))
        .child(when(
            move || loaded.get() && files.with(|f| f.is_empty()),
            || {
                view()
                    .px(px(10.))
                    .py(sp(SP_2))
                    .child(txt(FS_SUB, FAINT, "아직 파일이 없습니다"))
            },
        ))
        .child({
            let pick = pick.clone();
            let on = move || s.context_sel.get().is_none();
            let on2 = on;
            pressable(
                view()
                    .test_id("ctx-new")
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(rad(R_MD))
                    .bg(selectable_bg(on, RAISED, rgba_of(PANEL, 0.)))
                    .role(AccessibilityRole::Button)
                    .label("새 맥락 파일")
                    .accessibility_state(move || AccessibilityState {
                        selected: on2(),
                        ..AccessibilityState::default()
                    })
                    .on_press(move || pick(None)),
                HOVER,
                RAISED,
            )
            .child(icon(Icon::Plus, 14., ACCENT_SOFT))
            .child(txt(FS_SM, ACCENT_SOFT, "새 파일").font_weight(W_MEDIUM))
        });
    let list_col = view()
        .flex_none()
        .flex_col()
        .w(if compact {
            relative(1.)
        } else {
            px(220.).into()
        })
        .max_h(px(if compact { 160. } else { 420. }))
        .child(scroll().flex_1().min_h(px(0.)).child(list));

    // 오른쪽: 새 파일이면 이름 칸, 아니면 파일 이름. 그 아래 글.
    let name_input = field("ctx-name", name, name_el, ime)
        .placeholder("파일 이름 (예: conventions)")
        .on_submit(move |_: &str| text_el.focus());
    let head = dynamic(move || match s.context_sel.get() {
        None => view()
            .flex_col()
            .gap(px(6.))
            .child(field_label("파일 이름"))
            .child(
                view()
                    .flex_col()
                    .bind_motion(&name_m)
                    .child(name_input.clone()),
            )
            .into_element(),
        Some(n) => view()
            .flex_row()
            .items_center()
            .gap(sp(SP_2))
            .h(px(24.))
            .child(icon(Icon::Folder, 14., FAINT))
            .child(txt(FS_SUB, MUTED, n).font_family(MONO_FAMILY).truncate())
            .into_element(),
    });
    let editor = input_box(
        nsh_base::input()
            .element_ref(&text_el)
            .test_id("ctx-text")
            .multiline(true)
            .value(text)
            .on_change(move |t: &str| {
                dirty.set(true);
                text.set(t.to_string())
            })
            .on_composition_change(move |c: &Composition| {
                ime.composing
                    .set(if c.composing { Some(text_el) } else { None })
            })
            .placeholder("# 제목\n\n명세·조사 결과·규칙을 적습니다. 봇이 일하기 전에 읽습니다."),
    )
    .font_family(MONO_FAMILY)
    .min_h(px(if compact { 200. } else { 300. }))
    .max_h(px(if compact { 280. } else { 420. }));
    let edit_col = view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(sp(SP_2))
        .child(head)
        .child(editor);

    let body = if compact {
        view()
            .flex_col()
            .gap(sp(SP_3))
            .child(list_col)
            .child(edit_col)
    } else {
        view()
            .flex_row()
            .items_start()
            .gap(sp(SP_4))
            .child(list_col)
            .child(edit_col)
    };
    let label = s.snap.with_untracked(|x| project_label(x, &project));
    dialog_surface(if compact { 560. } else { 780. })
        .test_id("context-dialog")
        .child(dialog_head(
            "프로젝트 맥락",
            Some(format!(
                "{label} · 봇이 일하기 전에 읽고, 알게 된 것을 보태는 명세·조사·규칙"
            )),
        ))
        .child(dialog_body().child(body))
        .child(dialog_foot(
            Some(view().child(txt(
                FS_MICRO,
                FAINT,
                format!("work/{project}/context · 봇은 context_write로 덧붙입니다"),
            ))),
            vec![
                btn("닫기", Btn::Ghost).on_press(move || s.close_modal()),
                primary_when(btn("저장", Btn::Primary).test_id("ctx-save"), move || {
                    s.context_sel.get().is_some() || !name.get().trim().is_empty()
                })
                .on_press(move || ime.then(save.clone())),
            ],
        ))
}

/// 맥락 파일 한 줄: 제목과 파일 이름. 고르면 바탕이 넘어간다.
fn file_row(s: AppState, f: ReadSignal<ContextFile>, pick: Rc<dyn Fn(Option<String>)>) -> View {
    let name = f.with_untracked(|f| f.name.clone());
    let n = name.clone();
    let on = move || s.context_sel.with(|x| x.as_deref() == Some(n.as_str()));
    let on2 = on.clone();
    let me = name.clone();
    pressable(
        view()
            .test_id(&format!("ctx-file:{name}"))
            .flex_col()
            .gap(px(1.))
            .px(px(10.))
            .py(px(7.))
            .rounded(rad(R_MD))
            .bg(selectable_bg(on, RAISED, rgba_of(PANEL, 0.)))
            .role(AccessibilityRole::Button)
            .label(move || f.with(|f| f.title.clone()))
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            })
            .on_press(move || pick(Some(me.clone()))),
        HOVER,
        RAISED,
    )
    .child(
        text(move || f.with(|f| f.title.clone()))
            .text_size(fs(FS_SM))
            .font_weight(W_MEDIUM)
            .text_color(rgb(TEXT))
            .truncate(),
    )
    .child(
        txt(FS_MICRO, FAINT, name)
            .font_family(MONO_FAMILY)
            .truncate(),
    )
}

// =====================================================================
// 카드 머리: 검토 막대 · 상위/하위 카드
// =====================================================================

/// 카드 머리 아래에 붙는 것(깃발이 모두 꺼져 있으면 빈 자리).
pub fn card_extras(s: AppState, path: String) -> View {
    view()
        .flex_col()
        .child(review_bar(s, path.clone()))
        .child(when(
            move || s.feature(ids::FAN_OUT),
            move || subcards(s, path.clone()),
        ))
}

/// 이 카드에 열린 검토 질문(깃발이 꺼져 있으면 없음).
fn open_review(s: AppState, card: &str) -> Option<EventRow> {
    if !s.feature(ids::REVIEW_RETURN) {
        return None;
    }
    s.snap.with(|x| vm::open_review(x, card))
}

/// 검토 막대: 워커가 끝냈다고 보고한 카드. 받으면 다음 단계로, 돌려보내면 메모와 함께 다시 맡긴다.
fn review_bar(s: AppState, path: String) -> AnyElement {
    let p = path.clone();
    let open = computed(move || open_review(s, &p));
    let seq = computed(move || open.with(|o| o.as_ref().map(|e| e.seq)));
    presence(
        move || seq.get().is_some(),
        drop_in(),
        fade_out(),
        move || review_box(s, open),
    )
}

fn drop_in() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(MS_STATE as f32).easing(EASE_OUT))
        .values(MotionChannel::Opacity, [0., 1.])
        .values(MotionChannel::TranslateY, [-4., 0.])
}

fn review_box(s: AppState, open: Memo<Option<EventRow>>) -> View {
    let writing = signal(false);
    let note = signal(String::new());
    // 보낸 뒤 서버 답이 올 때까지 단추를 막는다(질문이 닫히면 막대가 사라진다).
    let sent = signal(false);
    let note_el = element_ref();
    let ime = Ime::new();
    let summary = move || {
        open.with(|o| {
            o.as_ref()
                .map(|e| {
                    let t = e.body["summary"].as_str().unwrap_or("").trim().to_string();
                    if t.is_empty() {
                        "워커가 이 단계를 끝냈습니다".to_string()
                    } else {
                        t
                    }
                })
                .unwrap_or_default()
        })
    };
    let answer = move |text: String| {
        let Some(e) = open.get_untracked() else {
            return;
        };
        if sent.get_untracked() {
            return;
        }
        sent.set(true);
        set_timeout(std::time::Duration::from_secs(5), move || {
            let _ = sent.try_set(false);
        });
        s.answer(&e, text);
    };
    let send_return = move || {
        let n = note.get_untracked().trim().to_string();
        answer(if n.is_empty() {
            review::RETURN.to_string()
        } else {
            format!("{}: {n}", review::RETURN)
        });
    };
    let dim = move || if sent.get() { 0.5f32 } else { 1. };
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(
            btn_sm("받기", Btn::Ok)
                .test_id("review-accept")
                .opacity(dim)
                .on_press(move || answer(review::ACCEPT.to_string())),
        )
        .child(
            btn_sm("돌려보내기", Btn::Secondary)
                .test_id("review-return")
                .opacity(dim)
                .on_press(move || {
                    layout_ease(MS_STATE as f32);
                    writing.update(|w| *w = !*w);
                    if writing.get_untracked() {
                        note_el.focus();
                    }
                }),
        );
    let note_row = presence(
        move || writing.get(),
        fade_in(),
        fade_out(),
        move || {
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(
                    field("review-note", note, note_el, ime)
                        .flex_1()
                        .placeholder("무엇을 고칠까요? (비워도 됩니다)")
                        .on_submit(move |_: &str| send_return()),
                )
                .child(
                    btn_sm("보내기", Btn::Primary)
                        .test_id("review-send")
                        .on_press(move || ime.then(send_return)),
                )
        },
    );
    view()
        .test_id("review-bar")
        .flex_col()
        .gap(sp(SP_2))
        .mt(sp(SP_3))
        .px(sp(SP_3))
        .py(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(rgb(AMBER_TINT))
        .border_1()
        .border_color(rgba_of(AMBER, 0.35))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(pill("검토 대기", Tone::Wait))
                .child(
                    rtxt(FS_SUB, TEXT, summary)
                        .flex_1()
                        .min_w(px(0.))
                        .number_of_lines(2),
                )
                .child(buttons),
        )
        .child(note_row)
}

/// 상위 카드 줄과 하위 카드 묶음.
fn subcards(s: AppState, path: String) -> View {
    let p = path.clone();
    let parent = computed(move || {
        s.links.with(|l| l.get(&p).cloned()).and_then(|pp| {
            s.snap
                .with(|x| x.card_by_path(&pp).map(|c| (pp.clone(), c.title.clone())))
        })
    });
    let p = path.clone();
    let kids = computed(move || {
        s.links.with(|l| {
            s.snap.with(|x| {
                vm::children_of(x, l, &p)
                    .into_iter()
                    .cloned()
                    .collect::<Vec<Card>>()
            })
        })
    });
    let progress =
        computed(move || kids.with(|k| (k.iter().filter(|c| c.status == "done").count(), k.len())));
    let open = signal(false);

    let parent_row = when(
        move || parent.with(|p| p.is_some()),
        move || {
            pressable(
                view()
                    .test_id("parent-link")
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(rad(R_MD))
                    .role(AccessibilityRole::Link)
                    .label(move || {
                        format!(
                            "상위 카드 {}",
                            parent.with(|p| p.as_ref().map(|x| x.1.clone()).unwrap_or_default())
                        )
                    })
                    .on_press(move || {
                        if let Some((pp, _)) = parent.get_untracked() {
                            s.card_tab.set(CardTab::Thread);
                            s.open_card(pp);
                        }
                    }),
                HOVER,
                RAISED,
            )
            .child(icon(Icon::ArrowUp, 12., FAINT))
            .child(txt(FS_XS, FAINT, "상위"))
            .child(
                rtxt(FS_SUB, MUTED, move || {
                    parent.with(|p| p.as_ref().map(|x| x.1.clone()).unwrap_or_default())
                })
                .truncate(),
            )
        },
    );

    let toggle = pressable(
        view()
            .test_id("subcards-toggle")
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .rounded(rad(R_MD))
            .role(AccessibilityRole::Button)
            .label(move || {
                let (d, t) = progress.get();
                if t == 0 {
                    "하위 카드로 쪼개기".to_string()
                } else {
                    format!("하위 카드 {d}/{t}")
                }
            })
            .accessibility_state(move || AccessibilityState {
                expanded: Some(open.get()),
                ..AccessibilityState::default()
            })
            .on_press(move || {
                layout_ease(MS_STATE as f32);
                open.update(|o| *o = !*o)
            }),
        HOVER,
        RAISED,
    )
    .child(chevron(move || open.get()))
    .child(rtxt(FS_SUB, MUTED, move || {
        let (_, t) = progress.get();
        if t == 0 {
            "하위 카드로 쪼개기".to_string()
        } else {
            "하위 카드".to_string()
        }
    }))
    .child(when(
        move || progress.get().1 > 0,
        move || {
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(rtxt(FS_XS, FAINT, move || {
                    let (d, t) = progress.get();
                    format!("{d}/{t}")
                }))
                .child(progress_bar(move || progress.get(), 64.))
        },
    ));

    let list = presence(
        move || open.get(),
        fade_in(),
        fade_out(),
        move || {
            view()
                .flex_col()
                .gap(px(2.))
                .pl(px(18.))
                .child(each(
                    move || kids.get(),
                    |c: &Card| c.path.clone(),
                    move |c, _| sub_row(s, c),
                ))
                .child(split_box(s, path.clone()))
        },
    );

    view()
        .test_id("subcards")
        .flex_col()
        .gap(px(2.))
        .mt(sp(SP_2))
        .mx(px(-8.))
        .child(parent_row)
        .child(toggle)
        .child(list)
}

/// 하위 카드 한 줄: 상태 점, 제목, 상태 알약. 누르면 그 카드를 연다.
fn sub_row(s: AppState, c: ReadSignal<Card>) -> View {
    let path = c.with_untracked(|c| c.path.clone());
    let open = path.clone();
    let status = computed(move || c.with(|c| c.status.clone()));
    pressable(
        view()
            .test_id(&format!("sub:{path}"))
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .rounded(rad(R_MD))
            .role(AccessibilityRole::Button)
            .label(move || c.with(|c| c.title.clone()))
            .on_press(move || {
                s.card_tab.set(CardTab::Thread);
                s.open_card(open.clone())
            }),
        HOVER,
        RAISED,
    )
    .child(
        view()
            .flex_none()
            .w(px(7.))
            .h(px(7.))
            .rounded_full()
            .bg(move || rgb(status_color(&status.get())))
            .eased_colors(MS_STATE),
    )
    .child(
        text(move || c.with(|c| c.title.clone()))
            .text_size(fs(FS_SM))
            .text_color(move || {
                if status.get() == "done" {
                    rgb(FAINT)
                } else {
                    rgb(TEXT)
                }
            })
            .eased_colors(MS_STATE)
            .flex_1()
            .min_w(px(0.))
            .truncate(),
    )
    .child(rtxt(FS_XS, FAINT, move || {
        c.with(|c| format::stage_label(&c.stage))
    }))
}

fn status_color(status: &str) -> u32 {
    match status {
        "done" => GREEN,
        "working" => BLUE,
        "waiting_human" => AMBER,
        "blocked" | "failed" => RED,
        _ => FAINT,
    }
}

/// 쪼개기 칸: 줄마다 하위 카드 제목 하나. Enter로 만들고(⇧Enter 줄바꿈) 칸을 비운다.
fn split_box(s: AppState, path: String) -> View {
    let titles = signal(String::new());
    let el = element_ref();
    let ime = Ime::new();
    let m = motion();
    let go = move || {
        let list: Vec<String> = titles
            .get_untracked()
            .lines()
            .map(|l| {
                l.trim()
                    .trim_start_matches(['-', '*', '•'])
                    .trim()
                    .to_string()
            })
            .filter(|l| !l.is_empty())
            .collect();
        if list.is_empty() {
            shake(m);
            el.focus();
            return;
        }
        titles.set(String::new());
        s.split_card(&path, list);
    };
    let go2 = go.clone();
    view()
        .flex_row()
        .items_start()
        .gap(sp(SP_2))
        .pt(px(4.))
        .child(
            view().flex_1().min_w(px(0.)).bind_motion(&m).child(
                field("split-input", titles, el, ime)
                    .multiline(true)
                    .submit_behavior(SubmitBehavior::Submit)
                    .placeholder("하위 카드 제목 · 여럿이면 줄마다 (⇧Enter)")
                    .on_submit(move |_: &str| go()),
            ),
        )
        .child(
            btn_sm("쪼개기", Btn::Secondary)
                .test_id("split-go")
                .on_press(move || ime.then(go2.clone())),
        )
}

/// 가는 진행 막대(끝난 수 / 전체). 채움 폭이 넘어간다.
fn progress_bar(v: impl Fn() -> (usize, usize) + Clone + 'static, w: f32) -> View {
    let v2 = v.clone();
    view()
        .flex_none()
        .w(px(w))
        .h(px(4.))
        .rounded_full()
        .bg(rgb(RAISED))
        .overflow_hidden()
        .child(
            view()
                .h_full()
                .rounded_full()
                .bg(move || {
                    let (d, t) = v2();
                    if t > 0 && d == t {
                        rgb(GREEN)
                    } else {
                        rgb(ACCENT)
                    }
                })
                .w(move || {
                    let (d, t) = v();
                    px(if t == 0 { 0. } else { w * d as f32 / t as f32 })
                })
                .eased_ms(MS_STATE),
        )
}

// =====================================================================
// 보드 타일·작업 줄의 칩
// =====================================================================

/// 카드 타일·작업 줄에 붙는 칩: "하위 n/m"(`fan_out`), "검토 대기"(`review_return`). 깃발이 꺼져
/// 있거나 보일 것이 없으면 빈 자리다. 깃발이 모두 꺼져 있으면 아무 노드도 넣지 않는다.
pub fn card_chips(s: AppState, path: String) -> AnyElement {
    when(
        move || s.feature(ids::FAN_OUT) || s.feature(ids::REVIEW_RETURN),
        move || card_chips_row(s, path.clone()),
    )
    .into_element()
}

fn card_chips_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let prog = computed(move || {
        if !s.feature(ids::FAN_OUT) {
            return None;
        }
        s.links
            .with(|l| s.snap.with(|x| vm::subcard_progress(x, l, &p)))
    });
    let p = path.clone();
    let reviewing = computed(move || open_review(s, &p).is_some());
    let (p1, p2) = (path.clone(), path);
    view()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .child(when(
            move || prog.with(|p| p.is_some()),
            move || {
                view()
                    .test_id(&format!("sub-chip:{p1}"))
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(LINE2))
                    .child(rtxt(FS_XS, MUTED, move || {
                        let (d, t) = prog.get().unwrap_or_default();
                        format!("하위 {d}/{t}")
                    }))
                    .child(progress_bar(move || prog.get().unwrap_or_default(), 28.))
            },
        ))
        .child(when(
            move || reviewing.get(),
            move || pill("검토 대기", Tone::Wait).test_id(&format!("review-chip:{p2}")),
        ))
}

impl AppState {
    /// 카드를 하위 카드로 쪼갠다(`fan_out`).
    pub fn split_card(&self, card: &str, titles: Vec<String>) {
        if titles.is_empty() {
            return;
        }
        self.send(jc_client_core::controller::Action::SplitCard {
            card: card.to_string(),
            titles,
        });
    }
}
