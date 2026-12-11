//! 다른 ADE에서 가져온 기능 다섯의 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈
//! 자리이고 새 동작도 보내지 않는다).
//!
//! - 변경 줄 메모(`diff_notes`): 변경사항 탭에서 줄(번호나 코드)을 누르면 그 줄 밑에 메모 칸이 열린다.
//!   남긴 메모는 diff 위 "메모" 묶음에 모이고, "에이전트에게 보내기"로 한 메시지에 담아 보낸다.
//! - 커밋·푸시·PR(`git_actions`): 변경사항 위 git 줄(브랜치 · 바뀐 파일 · 올릴 커밋, 커밋 · 푸시 · PR 열기).
//!   커밋 칸에는 바뀐 파일로 만든 초안을 넣거나 봇에게 초안을 부탁할 수 있다.
//! - CI·리뷰 되먹임(`ci_feedback`): 변경사항 위 CI 줄(실패 · 진행 · 리뷰 수, 확인 · 에이전트에게 보내기).
//! - 체크포인트(`checkpoints`): 변경사항 위 체크포인트 줄(지금 저장, 펼치면 목록과 되돌리기).
//! - 여러 에이전트로 비교(`best_of_n`): 카드 머리의 "비교" 줄(에이전트 2~4개로 시작), 시도 중이면
//!   변경사항 자리에 시도들의 diff를 나란히 보이고 하나를 고른다(휴대폰은 하나씩 골라 본다).
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `when`·`presence`, 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::overlay::{Ime, field, primary_when, shake};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, now_ms};
use jc_client_core::ade::{
    BestOfAttempt, BestOfRun, CheckpointInfo, DiffNote, patch_index, patch_line_at,
};
use jc_client_core::board::BoardSnapshot;
use jc_client_core::board::EventRow;
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use jc_proto::features::{FeatureSet, ids};
use nsh_base::{DiffAnnotation, DiffIndicators, DiffLayout, DiffLine, DiffSide, diff_view};
use nsh_core::prelude::*;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

/// 서버 답을 기다리는 가장 긴 시간(푸시·PR은 오래 걸릴 수 있다). 그 뒤에는 도는 고리를 끈다.
const BUSY_WAIT: Duration = Duration::from_secs(90);

/// 한 번에 시작할 수 있는 시도 수(서버 `bestof::MIN_N..=MAX_N`).
const BESTOF_MIN: usize = 2;
const BESTOF_MAX: usize = 4;

// =====================================================================
// 상태
// =====================================================================

impl AppState {
    /// 변경사항 탭을 열 때: 켜진 깃발의 것만 읽는다(git 상태 · CI · 체크포인트 · 비교).
    pub fn load_changes_extras(&self, card: &str) {
        let (git, ci, ckpt, bestof) = self.features.with_untracked(|f| {
            (
                f.on(ids::GIT_ACTIONS),
                f.on(ids::CI_FEEDBACK),
                f.on(ids::CHECKPOINTS),
                f.on(ids::BEST_OF_N),
            )
        });
        if git {
            self.send(Action::LoadGit(card.to_string()));
        }
        if ci {
            self.send(Action::LoadCi(card.to_string()));
        }
        if ckpt {
            self.send(Action::LoadCheckpoints(card.to_string()));
        }
        if bestof {
            self.send(Action::LoadBestOf(card.to_string()));
        }
    }

    /// 이 다섯 기능의 서버 결과를 반영한다.
    pub(crate) fn apply_ade(&self, o: Outcome) {
        match o {
            Outcome::NotesSent { card, note } => {
                layout_ease(MS_STATE as f32);
                self.diff_notes.update(|m| {
                    m.remove(&card);
                });
                self.toast(note, false);
            }
            Outcome::Git {
                card,
                status,
                note,
                open,
            } => {
                self.git.update(|m| {
                    m.insert(card.clone(), status);
                });
                match (open, &note) {
                    (Some(url), Some(n)) => self.open_link(&url, n),
                    (Some(url), None) => self.open_link(&url, "브라우저에서 엽니다"),
                    (None, Some(n)) => self.toast(n.clone(), false),
                    (None, None) => {}
                }
                if note.is_some() {
                    self.reload_diff(&card);
                }
            }
            Outcome::CommitDraft {
                card,
                message,
                note,
            } => {
                self.commit_draft.update(|m| {
                    let n = m.get(&card).map(|(n, _)| *n).unwrap_or(0) + 1;
                    m.insert(card, (n, message));
                });
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Ci { card, report, note } => {
                if let Some(r) = report {
                    self.ci.update(|m| {
                        m.insert(card, r);
                    });
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Checkpoints { card, list, note } => {
                self.checkpoints.update(|m| {
                    m.insert(card.clone(), list);
                });
                if let Some(n) = note {
                    self.toast(n, false);
                    self.reload_diff(&card);
                }
            }
            Outcome::BestOf { card, run, note } => {
                self.bestof.update(|m| {
                    m.insert(card.clone(), run);
                });
                if let Some(n) = note {
                    self.toast(n, false);
                    self.reload_diff(&card);
                }
            }
            _ => {}
        }
    }

    /// 이미 읽어 둔 diff가 있으면 다시 읽는다(커밋·되돌리기·고르기 뒤).
    fn reload_diff(&self, card: &str) {
        if self.diffs.with_untracked(|d| d.contains_key(card)) {
            self.send(Action::LoadDiff(card.to_string()));
        }
    }

    /// 체크포인트·비교·git·CI: 관련 이벤트가 새로 오면, 읽어 둔 카드의 것만 다시 읽는다(깃발이 켜져
    /// 있을 때만).
    pub(crate) fn follow_ade(&self, snap: &BoardSnapshot) {
        let last = self.ade_seq.get_untracked();
        let fresh: Vec<&EventRow> = snap.recent.iter().filter(|e| e.seq > last).collect();
        let Some(top) = fresh.iter().map(|e| e.seq).max() else {
            return;
        };
        self.ade_seq.set(top);
        let f = self.features.get_untracked();
        let (git, ci, ckpt, bestof) = (
            f.on(ids::GIT_ACTIONS),
            f.on(ids::CI_FEEDBACK),
            f.on(ids::CHECKPOINTS),
            f.on(ids::BEST_OF_N),
        );
        if !(git || ci || ckpt || bestof) {
            return;
        }
        let mut want: BTreeSet<(u8, String)> = BTreeSet::new();
        for e in fresh {
            let Some(card) = vm::card_of_topic(&e.topic) else {
                continue;
            };
            let k = e.kind.as_str();
            let turn = k == "instance.turn_end" || k == "instance.exited";
            if ckpt
                && (k == "card.checkpoint" || k == "card.checkpoint_restored")
                && self.checkpoints.with_untracked(|m| m.contains_key(&card))
            {
                want.insert((0, card.clone()));
            }
            if bestof
                && (k.starts_with("card.bestof_") || turn)
                && self.bestof.with_untracked(|m| {
                    m.get(&card).is_some_and(|r| {
                        k.starts_with("card.bestof_") || r.as_ref().is_some_and(BestOfRun::running)
                    })
                })
            {
                want.insert((1, card.clone()));
            }
            if git
                && (k.starts_with("card.git_") || k == "card.checkpoint_restored" || turn)
                && self.git.with_untracked(|m| m.contains_key(&card))
            {
                want.insert((2, card.clone()));
            }
            if ci && k == "card.ci_feedback" && self.ci.with_untracked(|m| m.contains_key(&card)) {
                want.insert((3, card.clone()));
            }
        }
        for (what, card) in want {
            self.send(match what {
                0 => Action::LoadCheckpoints(card),
                1 => Action::LoadBestOf(card),
                2 => Action::LoadGit(card),
                _ => Action::LoadCi(card),
            });
        }
    }

    /// 깃발이 바뀌기 직전에 부른다: 꺼지는 기능의 것은 비우고, 켜지는 기능은 열린 변경사항 카드의
    /// 것을 읽는다.
    pub(crate) fn ade_flags_changed(&self, f: &FeatureSet) {
        let before = self.features.get_untracked();
        let off = |id: &str| before.on(id) && !f.on(id);
        let on = |id: &str| !before.on(id) && f.on(id);
        if off(ids::DIFF_NOTES) {
            self.diff_notes.update(|m| m.clear());
        }
        if off(ids::GIT_ACTIONS) {
            self.git.update(|m| m.clear());
            self.commit_draft.update(|m| m.clear());
        }
        if off(ids::CI_FEEDBACK) {
            self.ci.update(|m| m.clear());
        }
        if off(ids::CHECKPOINTS) {
            self.checkpoints.update(|m| m.clear());
        }
        if off(ids::BEST_OF_N) {
            self.bestof.update(|m| m.clear());
        }
        let Some(card) = self.selected_card.get_untracked() else {
            return;
        };
        if on(ids::BEST_OF_N) {
            self.send(Action::LoadBestOf(card.clone()));
        }
        if self.card_tab.get_untracked() != CardTab::Changes {
            return;
        }
        if on(ids::GIT_ACTIONS) {
            self.send(Action::LoadGit(card.clone()));
        }
        if on(ids::CI_FEEDBACK) {
            self.send(Action::LoadCi(card.clone()));
        }
        if on(ids::CHECKPOINTS) {
            self.send(Action::LoadCheckpoints(card));
        }
    }

    /// 이 카드의 비교가 시도 중인가(깃발이 꺼져 있으면 아니다).
    pub fn comparing(&self, card: &str) -> bool {
        self.feature(ids::BEST_OF_N)
            && self.bestof.with(|m| {
                m.get(card)
                    .and_then(|r| r.as_ref())
                    .is_some_and(BestOfRun::running)
            })
    }
}

/// 좁은 화면(휴대폰 셸과 같은 기준)인가.
fn phone() -> bool {
    horizontal_size_class() == SizeClass::Compact
}

/// 줄 하나의 틀: 왼쪽 이름표, 오른쪽 내용(카드 머리의 담당·PR 줄과 같은 모양).
fn meta_line(label: &'static str) -> View {
    view()
        .flex_row()
        .flex_wrap()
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

/// 눌러서 서버 답을 기다리는 단추의 상태. 결과가 오거나 오래 지나면 끈다.
fn busy_for(busy: Signal<bool>) {
    busy.set(true);
    set_timeout(BUSY_WAIT, move || {
        busy.try_set(false);
    });
}

// =====================================================================
// 카드 머리: 여러 에이전트로 비교
// =====================================================================

/// 카드 머리에 붙는 줄들(깃발이 꺼져 있으면 빈 자리).
pub fn card_extras(s: AppState, path: String) -> View {
    let p = path.clone();
    effect(move || {
        if s.feature(ids::BEST_OF_N) {
            s.send(Action::LoadBestOf(p.clone()));
        }
    });
    view().flex_col().child(when(
        move || s.feature(ids::BEST_OF_N),
        move || bestof_row(s, path.clone()),
    ))
}

/// "비교" 줄: 시도 중이면 몇 개인지와 비교 보기, 아니면 여러 에이전트로 시작하는 상자.
fn bestof_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let run = computed(move || s.bestof.with(|m| m.get(&p).cloned().flatten()));
    let running = computed(move || run.with(|r| r.as_ref().is_some_and(BestOfRun::running)));
    let open = signal(false);
    let n = signal(BESTOF_MIN);
    let slots = signal(vec![String::new(); BESTOF_MAX]);
    let prompt = signal(String::new());
    let prompt_el = element_ref();
    let ime = Ime::new();

    let p = path.clone();
    let start = move || {
        let k = n.get_untracked();
        let agents: Vec<String> = slots.with_untracked(|v| v[..k].to_vec());
        s.send(Action::StartBestOf {
            card: p.clone(),
            agents,
            prompt: prompt.get_untracked().trim().to_string(),
        });
        layout_ease(MS_STATE as f32);
        batch(|| {
            open.set(false);
            prompt.set(String::new());
        });
    };
    let summary = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .flex_1()
        .min_w(px(0.))
        .child(when(
            move || running.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .gap(sp(SP_2))
                    .child(pill_live("시도 중"))
                    .child(rtxt(FS_SUB, MUTED, move || {
                        let k = run.with(|r| r.as_ref().map(|r| r.attempts.len()).unwrap_or(0));
                        format!("에이전트 {k}개")
                    }))
            },
        ))
        .child(when(
            move || !running.get(),
            move || {
                rtxt(FS_SUB, FAINT, move || {
                    run.with(|r| match r.as_ref().and_then(|r| r.winner) {
                        Some(k) => format!("지난 비교에서 시도 {k}를 남겼습니다"),
                        None => "에이전트 여럿에게 같은 일을 맡겨 비교합니다".to_string(),
                    })
                })
                .truncate()
            },
        ));
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(when(
            move || running.get(),
            move || {
                btn_sm("비교 보기", Btn::Secondary)
                    .test_id("bestof-open")
                    .on_press(move || s.set_card_tab(CardTab::Changes))
            },
        ))
        .child(when(
            move || !running.get(),
            move || {
                btn_sm("여러 에이전트로", Btn::Ghost)
                    .test_id("bestof-new")
                    .accessibility_state(move || AccessibilityState {
                        expanded: Some(open.get()),
                        ..AccessibilityState::default()
                    })
                    .on_press(move || {
                        layout_ease(MS_STATE as f32);
                        open.update(|o| *o = !*o);
                    })
            },
        ));
    let start2 = start.clone();
    let start_box = presence(
        move || open.get() && !running.get(),
        fade_in(),
        fade_out(),
        move || {
            let go = start2.clone();
            let go2 = start2.clone();
            let mut count = seg();
            for k in BESTOF_MIN..=BESTOF_MAX {
                count = count.child(
                    seg_item(format!("{k}개"), move || n.get() == k)
                        .test_id(&format!("bestof-n:{k}"))
                        .on_press(move || {
                            layout_ease(MS_STATE as f32);
                            n.set(k);
                        }),
                );
            }
            let mut rows = view().flex_col().gap(px(6.));
            for i in 0..BESTOF_MAX {
                rows = rows.child(when(move || n.get() > i, move || slot_row(s, slots, i)));
            }
            view()
                .test_id("bestof-box")
                .flex_col()
                .gap(sp(SP_2))
                .ml(px(44.))
                .mt(px(4.))
                .p(sp(SP_3))
                .rounded(rad(R_LG))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(sp(SP_2))
                        .child(txt(FS_XS, MUTED, "몇 개로"))
                        .child(count),
                )
                .child(rows)
                .child(
                    field("bestof-prompt", prompt, prompt_el, ime)
                        .placeholder("맡길 일 (비우면 카드 목표)")
                        .on_submit(move |_: &str| go()),
                )
                .child(txt(
                    FS_XS,
                    FAINT,
                    "시도마다 따로 브랜치와 작업 공간을 만듭니다. 하나를 고르면 나머지는 지웁니다.",
                ))
                .child(
                    view().flex_row().justify_end().gap(px(6.)).child(
                        btn_sm("시작", Btn::Primary)
                            .test_id("bestof-start")
                            .on_press(move || ime.then(go2.clone())),
                    ),
                )
        },
    );
    view()
        .test_id("card-bestof")
        .flex_col()
        .mt(sp(SP_2))
        .child(meta_line("비교").child(summary).child(buttons))
        .child(start_box)
}

/// 시도 하나의 에이전트 고르기(기본 + 설치된 에이전트).
fn slot_row(s: AppState, slots: Signal<Vec<String>>, i: usize) -> View {
    let installed = computed(move || {
        s.agents.with(|a| {
            a.iter()
                .filter(|a| a.installed)
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
        })
    });
    let pick = move |name: String| {
        let current = move || slots.with(|v| v[i].clone());
        let label = if name.is_empty() {
            "기본".to_string()
        } else {
            format::agent_label(&name)
        };
        let n2 = name.clone();
        seg_item(label, move || current() == name)
            .test_id(&format!(
                "bestof-agent:{}:{}",
                i + 1,
                if n2.is_empty() { "default" } else { &n2 }
            ))
            .on_press(move || slots.update(|v| v[i] = n2.clone()))
    };
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(sp(SP_2))
        .child(txt(FS_XS, MUTED, format!("시도 {}", i + 1)).w(px(44.)))
        .child(dynamic(move || {
            let mut row = seg().child(pick(String::new()));
            for a in installed.get() {
                row = row.child(pick(a));
            }
            row
        }))
}

// =====================================================================
// 변경사항 위: git · CI · 체크포인트 · 메모
// =====================================================================

/// 변경사항 탭 맨 위의 줄들. diff가 바뀌어도 다시 만들지 않는다.
pub fn changes_top(s: AppState, path: String) -> View {
    let (p1, p2, p3, p4) = (path.clone(), path.clone(), path.clone(), path);
    view()
        .flex_none()
        .flex_col()
        .child(when(
            move || s.feature(ids::GIT_ACTIONS),
            move || git_bar(s, p1.clone()),
        ))
        .child(when(
            move || s.feature(ids::CHECKPOINTS),
            move || checkpoints_bar(s, p2.clone()),
        ))
        .child(when(
            move || s.feature(ids::CI_FEEDBACK),
            move || ci_bar(s, p3.clone()),
        ))
        .child(when(
            move || s.feature(ids::DIFF_NOTES),
            move || notes_tray(s, p4.clone()),
        ))
}

/// 위 줄 하나의 틀(아래 선).
fn bar() -> View {
    view()
        .flex_none()
        .flex_col()
        .gap(px(6.))
        .px(sp(SP_5))
        .py(px(6.))
        .border_b_1()
        .border_color(rgb(LINE))
}

/// git 줄: 브랜치 · 바뀐 파일 · 올릴 커밋, 커밋 상자 · 푸시 · PR 열기.
fn git_bar(s: AppState, path: String) -> View {
    let p = path.clone();
    let status = computed(move || s.git.with(|m| m.get(&p).cloned()));
    let busy = signal(false);
    effect(move || {
        status.with(|_| ());
        busy.set(false);
    });
    let open = signal(false);
    let message = signal(String::new());
    let msg_el = element_ref();
    let msg_m = motion();
    let ime = Ime::new();
    // 서버가 초안을 주면 칸에 넣는다(번호가 오를 때만).
    let p = path.clone();
    let seen = Rc::new(std::cell::Cell::new(
        s.commit_draft
            .with_untracked(|m| m.get(&p).map(|(n, _)| *n).unwrap_or(0)),
    ));
    let p = path.clone();
    effect(move || {
        if let Some((n, text)) = s.commit_draft.with(|m| m.get(&p).cloned())
            && n > seen.get()
        {
            seen.set(n);
            message.set(text);
            open.set(true);
        }
    });

    let info = rtxt(FS_MICRO, MUTED, move || {
        status.with(|st| match st {
            None => "git 상태를 읽는 중".to_string(),
            Some(st) if st.repos.is_empty() => "카드 작업 공간에 git 레포가 없습니다".to_string(),
            Some(st) => {
                let mut b = st.repos[0].branch.clone();
                if st.repos.len() > 1 {
                    b.push_str(&format!(" 외 {}", st.repos.len() - 1));
                }
                let mut parts = vec![b, format!("바뀐 파일 {}", st.changes())];
                if st.ahead() > 0 {
                    parts.push(format!("올릴 커밋 {}", st.ahead()));
                }
                parts.join(" · ")
            }
        })
    })
    .code_inline(FS_MICRO)
    .truncate()
    .flex_1()
    .min_w(px(0.));

    let p_push = path.clone();
    let p_pr = path.clone();
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(
            btn_sm("커밋", Btn::Secondary)
                .test_id("git-commit-open")
                .accessibility_state(move || AccessibilityState {
                    expanded: Some(open.get()),
                    ..AccessibilityState::default()
                })
                .on_press(move || {
                    layout_ease(MS_STATE as f32);
                    open.update(|o| *o = !*o);
                    if open.get_untracked() {
                        msg_el.focus();
                    }
                }),
        )
        .child(
            btn_sm("푸시", Btn::Ghost)
                .test_id("git-push")
                .on_press(move || {
                    if busy.get_untracked() {
                        return;
                    }
                    busy_for(busy);
                    s.send(Action::Push(p_push.clone()));
                }),
        )
        .child(
            btn_busy(|| "PR 열기".to_string(), Btn::Ghost, move || busy.get())
                .test_id("git-pr")
                .on_press(move || {
                    if busy.get_untracked() {
                        return;
                    }
                    busy_for(busy);
                    s.send(Action::OpenPr(p_pr.clone()));
                }),
        );

    let p_commit = path.clone();
    let commit = move || {
        let m = message.get_untracked().trim().to_string();
        if m.is_empty() {
            shake(msg_m);
            msg_el.focus();
            return;
        }
        busy_for(busy);
        s.send(Action::Commit {
            card: p_commit.clone(),
            message: m,
        });
        layout_ease(MS_STATE as f32);
        batch(|| {
            open.set(false);
            message.set(String::new());
        });
    };
    let p_draft = path.clone();
    let p_ask = path;
    let commit_box = presence(
        move || open.get(),
        fade_in(),
        fade_out(),
        move || {
            let go = commit.clone();
            let (p_draft, p_ask) = (p_draft.clone(), p_ask.clone());
            view()
                .test_id("git-commit-box")
                .flex_col()
                .gap(sp(SP_2))
                .child(
                    view().flex_col().bind_motion(&msg_m).child(
                        field("git-message", message, msg_el, ime)
                            .multiline(true)
                            .min_h(px(56.))
                            .placeholder("커밋 메시지"),
                    ),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(btn_sm("초안", Btn::Ghost).test_id("git-draft").on_press(
                            move || {
                                s.send(Action::DraftCommit {
                                    card: p_draft.clone(),
                                    ask_agent: false,
                                })
                            },
                        ))
                        .child(
                            btn_sm("에이전트에게 부탁", Btn::Ghost)
                                .test_id("git-draft-agent")
                                .on_press(move || {
                                    s.send(Action::DraftCommit {
                                        card: p_ask.clone(),
                                        ask_agent: true,
                                    })
                                }),
                        )
                        .child(view().flex_1())
                        .child(
                            primary_when(
                                btn_sm("모두 커밋", Btn::Primary).test_id("git-commit"),
                                move || !message.get().trim().is_empty(),
                            )
                            .on_press(move || ime.then(go.clone())),
                        ),
                )
        },
    );
    bar()
        .test_id("git-bar")
        .child(meta_line("git").child(info).child(buttons))
        .child(commit_box)
}

/// 체크포인트 줄: 몇 개인지 · 지금 저장, 펼치면 목록(되돌리기는 두 번 눌러야 한다).
fn checkpoints_bar(s: AppState, path: String) -> View {
    let p = path.clone();
    let list = computed(move || s.checkpoints.with(|m| m.get(&p).cloned()));
    let open = signal(false);
    let p_save = path.clone();
    let summary = rtxt(FS_MICRO, MUTED, move || {
        list.with(|l| match l {
            None => "체크포인트를 읽는 중".to_string(),
            Some(l) if l.is_empty() => {
                "아직 없습니다 · 봇의 차례가 끝날 때마다 찍습니다".to_string()
            }
            Some(l) => {
                let last = &l[0];
                format!(
                    "{}개 · 마지막 {} ({})",
                    l.len(),
                    last.label,
                    format::ago(now_ms(), last.ms)
                )
            }
        })
    })
    .truncate()
    .flex_1()
    .min_w(px(0.));
    let head = meta_line("저장").child(summary).child(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(
                btn_sm("지금 저장", Btn::Ghost)
                    .test_id("ckpt-save")
                    .on_press(move || s.send(Action::SaveCheckpoint(p_save.clone()))),
            )
            .child(when(
                move || list.with(|l| l.as_ref().is_some_and(|l| !l.is_empty())),
                move || {
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .test_id("ckpt-open")
                        .role(AccessibilityRole::Button)
                        .label("체크포인트 목록")
                        .accessibility_state(move || AccessibilityState {
                            expanded: Some(open.get()),
                            ..AccessibilityState::default()
                        })
                        .on_press(move || {
                            layout_ease(MS_STATE as f32);
                            open.update(|o| *o = !*o);
                        })
                        .child(chevron(move || open.get()))
                },
            )),
    );
    let items = computed(move || list.get().unwrap_or_default());
    let p_list = path;
    let rows = presence(
        move || open.get(),
        fade_in(),
        fade_out(),
        move || {
            let p = p_list.clone();
            view()
                .flex_col()
                .child(scroll().max_h(px(180.)).test_id("ckpt-list").child(
                    view().flex_col().gap(px(2.)).child(each(
                        move || items.get(),
                        |c: &CheckpointInfo| c.n,
                        move |c, _| checkpoint_row(s, p.clone(), c),
                    )),
                ))
        },
    );
    bar().test_id("ckpt-bar").child(head).child(rows)
}

/// 체크포인트 한 줄: 번호 · 이름 · 언제, 되돌리기.
fn checkpoint_row(s: AppState, card: String, c: ReadSignal<CheckpointInfo>) -> View {
    let n = c.with_untracked(|c| c.n);
    view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .min_h(px(30.))
        .pl(px(44.))
        .child(txt(FS_MICRO, FAINT, format!("#{n}")).code_inline(FS_MICRO))
        .child(
            rtxt(FS_SUB, TEXT, move || c.with(|c| c.label.clone()))
                .truncate()
                .flex_1()
                .min_w(px(0.)),
        )
        .child(rtxt(FS_XS, FAINT, move || {
            format::ago(now_ms(), c.with(|c| c.ms))
        }))
        .child(
            confirm_btn("되돌리기", "정말 되돌리기", move || {
                s.send(Action::RestoreCheckpoint {
                    card: card.clone(),
                    n,
                })
            })
            .test_id(&format!("ckpt-restore-{n}")),
        )
}

/// CI 줄: 실패 · 진행 · 리뷰 수와 언제 봤는지, 확인 · 에이전트에게 보내기. 실패한 검사는 칩(누르면 연다).
fn ci_bar(s: AppState, path: String) -> View {
    let p = path.clone();
    let report = computed(move || s.ci.with(|m| m.get(&p).cloned()));
    let p = path.clone();
    let has_pr = computed(move || s.card_meta.with(|m| m.prs.contains_key(&p)));
    let busy = signal(false);
    effect(move || {
        report.with(|_| ());
        busy.set(false);
    });
    let summary = rtxt(FS_MICRO, MUTED, move || {
        report.with(|r| match r {
            None if has_pr.get() => "아직 보지 않았습니다".to_string(),
            None => "PR이 붙으면 검사와 리뷰를 봅니다".to_string(),
            Some(r) => {
                let (f, p, c) = (r.failed(), r.pending(), r.comments.len());
                let mut parts = vec![];
                if f > 0 {
                    parts.push(format!("실패 {f}"));
                }
                if p > 0 {
                    parts.push(format!("진행 {p}"));
                }
                if c > 0 {
                    parts.push(format!("리뷰 {c}"));
                }
                if parts.is_empty() {
                    parts.push(if r.checks.is_empty() {
                        "검사 없음".to_string()
                    } else {
                        "모두 통과".to_string()
                    });
                }
                if r.checked_ms > 0 {
                    parts.push(format::ago(now_ms(), r.checked_ms));
                }
                parts.join(" · ")
            }
        })
    })
    .truncate()
    .flex_1()
    .min_w(px(0.));
    let tone = computed(move || {
        report.with(|r| match r {
            Some(r) if r.failed() > 0 || !r.comments.is_empty() => Tone::Err,
            Some(r) if r.pending() > 0 => Tone::Work,
            Some(r) if !r.checks.is_empty() => Tone::Done,
            _ => Tone::Idle,
        })
    });
    let p_check = path.clone();
    let p_send = path;
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(
            btn_busy(|| "확인".to_string(), Btn::Ghost, move || busy.get())
                .test_id("ci-check")
                .on_press(move || {
                    if busy.get_untracked() {
                        return;
                    }
                    busy_for(busy);
                    s.send(Action::CheckCi {
                        card: p_check.clone(),
                        send: false,
                    });
                }),
        )
        .child(
            btn_sm("에이전트에게 보내기", Btn::Ghost)
                .test_id("ci-send")
                .on_press(move || {
                    busy_for(busy);
                    s.send(Action::CheckCi {
                        card: p_send.clone(),
                        send: true,
                    });
                }),
        );
    let failed = computed(move || {
        report.with(|r| {
            r.as_ref()
                .map(|r| {
                    r.checks
                        .iter()
                        .filter(|c| c.failed())
                        .take(6)
                        .map(|c| (c.name.clone(), c.link.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    let chips = view()
        .flex_row()
        .flex_wrap()
        .gap(px(6.))
        .pl(px(44.))
        .child(each(
            move || failed.get(),
            |c: &(String, String)| c.0.clone(),
            move |c, _| {
                let (name, link) = c.get_untracked();
                chip(name.clone())
                    .h(px(24.))
                    .test_id(&format!("ci-fail:{name}"))
                    .on_press(move || {
                        if !link.is_empty() {
                            s.open_link(&link, "검사 결과를 엽니다");
                        }
                    })
            },
        ));
    bar()
        .test_id("ci-bar")
        .child(
            meta_line("CI")
                .child(pill_dyn(
                    move || {
                        match tone.get() {
                            Tone::Err => "고칠 것",
                            Tone::Work => "도는 중",
                            Tone::Done => "통과",
                            _ => "모름",
                        }
                        .to_string()
                    },
                    move || tone.get(),
                ))
                .child(summary)
                .child(buttons),
        )
        .child(chips)
}

/// 메모 묶음: 모인 메모 목록, 에이전트에게 보내기 · 모두 지우기. 메모가 없으면 안내 한 줄.
fn notes_tray(s: AppState, path: String) -> View {
    let p = path.clone();
    let notes = computed(move || {
        s.diff_notes
            .with(|m| m.get(&p).cloned().unwrap_or_default())
    });
    let count = computed(move || notes.with(Vec::len));
    let p_send = path.clone();
    let p_clear = path.clone();
    let p_rows = path;
    let head = meta_line("메모")
        .child(
            rtxt(FS_MICRO, MUTED, move || match count.get() {
                0 => "줄을 누르면 그 줄에 메모를 남깁니다".to_string(),
                n => format!("{n}개 모음"),
            })
            .truncate()
            .flex_1()
            .min_w(px(0.)),
        )
        .child(when(
            move || count.get() > 0,
            move || {
                let (p_send, p_clear) = (p_send.clone(), p_clear.clone());
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        btn_sm("모두 지우기", Btn::Ghost)
                            .test_id("notes-clear")
                            .on_press(move || {
                                animate_list_change();
                                s.diff_notes.update(|m| {
                                    m.remove(&p_clear);
                                });
                            }),
                    )
                    .child(
                        btn_sm("에이전트에게 보내기", Btn::Primary)
                            .test_id("notes-send")
                            .on_press(move || {
                                let list = notes.get_untracked();
                                if list.is_empty() {
                                    return;
                                }
                                s.send(Action::SendDiffNotes {
                                    card: p_send.clone(),
                                    notes: list,
                                });
                            }),
                    )
            },
        ));
    let rows = view().flex_col().gap(px(2.)).child(each(
        move || notes.get(),
        |n: &DiffNote| n.id,
        move |n, _| note_row(s, p_rows.clone(), n),
    ));
    bar().test_id("notes-tray").child(head).child(rows)
}

/// 메모 한 줄: 파일:줄 · 글 · 지우기.
fn note_row(s: AppState, card: String, n: ReadSignal<DiffNote>) -> View {
    let id = n.with_untracked(|n| n.id);
    view()
        .flex_row()
        .items_start()
        .gap(sp(SP_2))
        .pl(px(44.))
        .py(px(2.))
        .bind_motion(&motion().entering(fade_in()))
        .child(
            rtxt(FS_XS, FAINT, move || {
                n.with(|n| format!("{}:{}", n.file, n.line))
            })
            .code_inline(FS_XS)
            .flex_none()
            .max_w(px(180.))
            .truncate(),
        )
        .child(
            rtxt(FS_SUB, TEXT, move || n.with(|n| n.text.clone()))
                .flex_1()
                .min_w(px(0.)),
        )
        .child(
            icon_btn(Icon::Close, "메모 지우기")
                .test_id(&format!("note-del-{id}"))
                .on_press(move || remove_note(s, &card, id)),
        )
}

fn remove_note(s: AppState, card: &str, id: u64) {
    animate_list_change();
    s.diff_notes.update(|m| {
        if let Some(v) = m.get_mut(card) {
            v.retain(|n| n.id != id);
            if v.is_empty() {
                m.remove(card);
            }
        }
    });
}

// =====================================================================
// diff 보기 안의 메모
// =====================================================================

/// diff 보기의 줄 메모(`diff_notes`): 줄을 누르면 그 줄 밑에 쓰는 칸, 남긴 메모는 그 줄 밑의 풍선.
/// 깃발이 꺼져 있으면 아무 줄도 받지 않고 아무것도 그리지 않는다.
#[derive(Clone)]
pub struct LineNotes {
    s: AppState,
    card: Rc<str>,
    patch: Rc<str>,
    /// 지금 쓰는 자리(쪽, 줄 index).
    editing: Signal<Option<(DiffSide, u32)>>,
    draft: Signal<String>,
}

impl LineNotes {
    pub fn new(s: AppState, card: &str, patch: &str) -> Self {
        Self {
            s,
            card: card.into(),
            patch: patch.into(),
            editing: signal(None),
            draft: signal(String::new()),
        }
    }

    pub fn on(&self) -> bool {
        self.s.feature(ids::DIFF_NOTES)
    }

    /// 줄을 눌렀다: 그 줄 밑에 쓰는 칸을 연다(같은 줄이면 닫는다).
    pub fn press(&self, l: &DiffLine) {
        if !self.s.features.with_untracked(|f| f.on(ids::DIFF_NOTES)) {
            return;
        }
        let at = (l.side, l.line);
        layout_ease(MS_STATE as f32);
        if self.editing.get_untracked() == Some(at) {
            self.editing.set(None);
        } else {
            batch(|| {
                self.editing.set(Some(at));
                self.draft.set(String::new());
            });
        }
    }

    /// 보일 풍선들: 남긴 메모(그 줄을 이 diff에서 찾을 수 있는 것)와 쓰는 칸.
    pub fn annotations(&self) -> Vec<DiffAnnotation> {
        if !self.on() {
            return vec![];
        }
        let mut out: Vec<DiffAnnotation> = self.s.diff_notes.with(|m| {
            m.get(&*self.card)
                .map(|v| {
                    v.iter()
                        .filter_map(|n| {
                            let new = n.side != "old";
                            let line = patch_index(&self.patch, new, &n.file, n.line)?;
                            Some(annotation(format!("n{}", n.id), side_of(new), line))
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        if let Some((side, line)) = self.editing.get() {
            out.push(annotation(format!("edit-{side:?}-{line}"), side, line));
        }
        out
    }

    /// 풍선 하나를 그린다.
    pub fn render(&self, a: &DiffAnnotation) -> View {
        if a.id.starts_with("edit-") {
            return self.editor();
        }
        let id: u64 = a.id.trim_start_matches('n').parse().unwrap_or(0);
        let s = self.s;
        let card = self.card.to_string();
        let text = s.diff_notes.with_untracked(|m| {
            m.get(&card)
                .and_then(|v| v.iter().find(|n| n.id == id).map(|n| n.text.clone()))
                .unwrap_or_default()
        });
        bubble()
            .test_id(&format!("note-{id}"))
            .flex_row()
            .items_start()
            .gap(sp(SP_2))
            .child(icon(Icon::Chat, 13., ACCENT))
            .child(txt(FS_SUB, TEXT, text).flex_1().min_w(px(0.)))
            .child(icon_btn(Icon::Close, "메모 지우기").on_press(move || remove_note(s, &card, id)))
    }

    /// 쓰는 칸: 글 · 남기기 · 그만.
    fn editor(&self) -> View {
        let me = self.clone();
        let el = element_ref();
        let ime = Ime::new();
        let m = motion();
        let save = move || me.save(m, el);
        let save2 = save.clone();
        let cancel = {
            let me = self.clone();
            move || {
                layout_ease(MS_STATE as f32);
                me.editing.set(None);
            }
        };
        set_timeout(Duration::from_millis(30), move || el.focus());
        bubble()
            .test_id("note-editor")
            .flex_col()
            .gap(sp(SP_2))
            .child(
                view().flex_col().bind_motion(&m).child(
                    field("note-input", self.draft, el, ime)
                        .placeholder("이 줄에 대한 메모")
                        .on_submit(move |_: &str| save()),
                ),
            )
            .child(
                view()
                    .flex_row()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        btn_sm("그만", Btn::Ghost)
                            .test_id("note-cancel")
                            .on_press(cancel),
                    )
                    .child(
                        btn_sm("남기기", Btn::Primary)
                            .test_id("note-save")
                            .on_press(move || ime.then(save2.clone())),
                    ),
            )
    }

    fn save(&self, m: Motion, el: ElementRef) {
        let text = self.draft.get_untracked().trim().to_string();
        let Some((side, line)) = self.editing.get_untracked() else {
            return;
        };
        if text.is_empty() {
            shake(m);
            el.focus();
            return;
        }
        let new = side != DiffSide::Old;
        let Some((file, number, code)) = patch_line_at(&self.patch, new, line) else {
            self.editing.set(None);
            return;
        };
        let id = self.s.note_seq.get_untracked() + 1;
        self.s.note_seq.set(id);
        let note = DiffNote {
            id,
            file,
            line: number,
            side: if new { "new" } else { "old" }.to_string(),
            code,
            text,
        };
        let card = self.card.to_string();
        layout_ease(MS_STATE as f32);
        batch(|| {
            self.s.diff_notes.update(|m| {
                let v = m.entry(card).or_default();
                v.retain(|n| !(n.file == note.file && n.line == note.line && n.side == note.side));
                v.push(note);
            });
            self.editing.set(None);
            self.draft.set(String::new());
        });
    }
}

fn side_of(new: bool) -> DiffSide {
    if new { DiffSide::New } else { DiffSide::Old }
}

fn annotation(id: String, side: DiffSide, line: u32) -> DiffAnnotation {
    let mut a = DiffAnnotation::default();
    a.id = SharedString::from(id);
    a.side = side;
    a.line = line;
    a
}

/// diff 줄 밑 풍선의 틀.
fn bubble() -> View {
    view()
        .mx(sp(SP_3))
        .my(px(4.))
        .p(sp(SP_2))
        .rounded(rad(R_MD))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(LINE_ACCENT))
}

// =====================================================================
// 비교 보기
// =====================================================================

/// 시도들의 diff를 나란히(휴대폰은 하나씩) 보이고 하나를 고른다. 변경사항 자리에 들어간다.
pub fn compare_view(s: AppState, path: String) -> View {
    let p = path.clone();
    let attempts = computed(move || {
        s.bestof.with(|m| {
            m.get(&p)
                .cloned()
                .flatten()
                .map(|r| r.attempts)
                .unwrap_or_default()
        })
    });
    let narrow = phone();
    let sel = signal(1u32);
    let p_cancel = path.clone();
    let head = view()
        .flex_none()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_5))
        .py(px(6.))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            rtxt(FS_SUB, TEXT, move || {
                format!("시도 {}개 비교", attempts.with(Vec::len))
            })
            .font_weight(W_MEDIUM),
        )
        .child(txt(
            FS_XS,
            FAINT,
            "마음에 드는 것을 고르면 카드의 결과가 됩니다",
        ))
        .child(view().flex_1())
        .child(
            confirm_btn("그만두기", "정말 그만두기", move || {
                s.send(Action::CancelBestOf(p_cancel.clone()))
            })
            .test_id("bestof-cancel"),
        );
    let tabs = when(narrow, move || {
        view()
            .flex_none()
            .px(sp(SP_5))
            .py(px(6.))
            .child(seg().child(each(
                move || attempts.get(),
                |a: &BestOfAttempt| a.k,
                move |a, _| {
                    let k = a.with_untracked(|a| a.k);
                    seg_item(format!("시도 {k}"), move || sel.get() == k)
                        .test_id(&format!("bestof-tab-{k}"))
                        .on_press(move || sel.set(k))
                },
            )))
    });
    let p_cols = path;
    let cols = view()
        .flex_1()
        .flex_row()
        .min_h(px(0.))
        .test_id("bestof-compare")
        .child(each(
            move || attempts.get(),
            |a: &BestOfAttempt| a.k,
            move |a, _| {
                let k = a.with_untracked(|a| a.k);
                let card = p_cols.clone();
                if narrow {
                    when(
                        move || sel.get() == k,
                        move || attempt_col(s, card.clone(), a),
                    )
                    .into_element()
                } else {
                    attempt_col(s, card, a).into_element()
                }
            },
        ));
    view()
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(head)
        .child(tabs)
        .child(cols)
}

/// 시도 하나의 칸: 에이전트 · 상태 · +/− · 파일 수, 이것으로 고르기, diff.
fn attempt_col(s: AppState, card: String, a: ReadSignal<BestOfAttempt>) -> View {
    let k = a.with_untracked(|a| a.k);
    let state = move || {
        a.with(|a| {
            if a.error.is_some() {
                return ("시작 못 함", Tone::Err);
            }
            match a.state.as_str() {
                "busy" | "starting" => ("일하는 중", Tone::Work),
                "idle" => ("차례 끝", Tone::Done),
                _ => ("멈춤", Tone::Idle),
            }
        })
    };
    let s1 = state;
    let head = view()
        .flex_none()
        .flex_col()
        .gap(px(6.))
        .px(sp(SP_3))
        .py(sp(SP_2))
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(FS_MICRO, FAINT, format!("#{k}")).code_inline(FS_MICRO))
                .child(
                    rtxt(FS_SUB, TEXT, move || {
                        a.with(|a| {
                            if a.agent.is_empty() {
                                "기본 에이전트".to_string()
                            } else {
                                format::agent_label(&a.agent)
                            }
                        })
                    })
                    .font_weight(W_MEDIUM)
                    .truncate()
                    .flex_1()
                    .min_w(px(0.)),
                )
                .child(pill_dyn(move || s1().0.to_string(), move || state().1)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(dynamic(move || {
                    let (add, del) = a.with(|a| (a.add as usize, a.del as usize));
                    diff_counts(add, del, 11.5)
                }))
                .child(rtxt(FS_XS, FAINT, move || {
                    a.with(|a| format!("파일 {}개 · 턴 {}", a.files, a.turns))
                }))
                .child(view().flex_1())
                .child(
                    confirm_btn("이것으로", "이것으로 정하기", move || {
                        s.send(Action::PickBestOf {
                            card: card.clone(),
                            k,
                        })
                    })
                    .test_id(&format!("bestof-pick-{k}")),
                ),
        )
        .child(when(
            move || a.with(|a| a.error.is_some()),
            move || {
                rtxt(FS_XS, RED, move || {
                    a.with(|a| a.error.clone().unwrap_or_default())
                })
            },
        ));
    let patch = computed(move || a.with(|a| crate::pages::card::split_diff(&a.diff).patch));
    let has = computed(move || patch.with(|p| !p.trim().is_empty()));
    let body = when(has, move || {
        view()
            .flex_1()
            .min_h(px(0.))
            .test_id(&format!("bestof-diff-{k}"))
            .child(
                diff_view()
                    .patch(move || SharedString::from(patch.get()))
                    .layout(DiffLayout::Unified)
                    .indicators(DiffIndicators::Classic)
                    .soft_wrap(true)
                    .font_family(crate::pages::card::diff_font())
                    .font_size(cfs(12.))
                    .line_height(clh(18.))
                    .classes(crate::pages::card::diff_classes())
                    .size_full(),
            )
    })
    .otherwise(|| {
        view()
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(txt(FS_SUB, FAINT, "아직 바뀐 것이 없습니다"))
    });
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .border_r_1()
        .border_color(rgb(LINE))
        .test_id(&format!("bestof-col-{k}"))
        .child(head)
        .child(body)
}
