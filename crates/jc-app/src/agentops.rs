//! 에이전트를 부리는 일 다섯의 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈
//! 자리이고 새 동작도 보내지 않는다).
//!
//! - 일시정지·재개(`pause_resume`), 에이전트 바꿔 넘기기(`agent_switch`): 카드 머리의 "봇" 줄. 떠 있는
//!   봇(에이전트 · 모델)과 "일시정지"·"이어서 하기"·"바꿔 넘기기"(에이전트나 프로필 · 넘길 말).
//! - 실행 프로필(`launch_profiles`): 카드 머리의 "프로필" 줄(떠 있는 봇이 없을 때 프로필로 시작)과
//!   설정 › 에이전트·봇의 "실행 프로필" 구역(만들기 · 고치기 · 지우기).
//! - 자동 승인(`auto_approve`): 카드 머리의 "승인" 줄(프로젝트대로 · 자동 · 묻기)과 설정의 "자동 승인"
//!   구역(프로젝트마다 켜기, 막을 목록).
//! - 준비·실행 스크립트(`run_scripts`): 카드 머리의 "실행" 줄(실행/멈춤 · 포트 · 로그 · 준비 결과)과
//!   설정의 "준비·실행 스크립트" 구역(프로젝트마다 두 스크립트).
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `when`·`presence`, 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::overlay::{Ime, field, primary_when};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, Nav, SettingsTab};
use jc_client_core::agentops::{self as ops, CardOps, LiveAgent, PausedInfo, Profile, ProfileEdit};
use jc_client_core::board::BoardSnapshot;
use jc_client_core::board::EventRow;
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::format;
use jc_client_core::view_model as vm;
use jc_proto::features::{FeatureSet, ids};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};
use std::collections::BTreeSet;
use std::time::Duration;

/// 서버 답을 기다리는 가장 긴 시간. 그 뒤에는 도는 고리를 끈다.
const BUSY_WAIT: Duration = Duration::from_secs(30);
/// 로그 창이 열려 있고 실행 중이면 이 간격으로 새 줄을 읽는다.
const LOG_POLL: Duration = Duration::from_millis(1000);
/// 앱이 들고 있는 실행 로그 줄 수.
const LOG_KEEP: usize = 400;

/// 카드 한 장의 실행 로그(받은 것만).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunLogBuf {
    /// 다음에 받을 줄 번호(서버의 줄 수).
    pub next: u64,
    /// (줄 번호, 글).
    pub lines: Vec<(u64, String)>,
}

/// 카드 머리 줄이 쓰는 깃발 넷(프로필은 따로).
const CARD_FLAGS: [&str; 4] = [
    ids::PAUSE_RESUME,
    ids::AGENT_SWITCH,
    ids::AUTO_APPROVE,
    ids::RUN_SCRIPTS,
];

fn any_card_flag(f: &FeatureSet) -> bool {
    CARD_FLAGS.iter().any(|id| f.on(id))
}

// =====================================================================
// 상태
// =====================================================================

impl AppState {
    /// 이 다섯 기능의 서버 결과를 반영한다.
    pub(crate) fn apply_ops(&self, o: Outcome) {
        match o {
            Outcome::CardOps { card, ops, note } => {
                // 깃발이 모두 꺼졌으면(늦게 온 답) 담지 않는다.
                if self.features.with_untracked(any_card_flag) {
                    self.card_ops.update(|m| {
                        m.insert(card, *ops);
                    });
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::AutoApprove { cfg, note } => {
                if self.features.with_untracked(|f| f.on(ids::AUTO_APPROVE)) {
                    self.auto_cfg.set(Some(cfg));
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Profiles { list, note } => {
                if self.features.with_untracked(|f| f.on(ids::LAUNCH_PROFILES)) {
                    self.profiles.set(Some(list));
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::Scripts {
                project,
                scripts,
                note,
            } => {
                if self.features.with_untracked(|f| f.on(ids::RUN_SCRIPTS)) {
                    self.scripts.update(|m| {
                        m.insert(project, scripts);
                    });
                }
                if let Some(n) = note {
                    self.toast(n, false);
                }
            }
            Outcome::RunLog {
                card,
                lines,
                next,
                first,
                running: _,
            } => {
                if !self.features.with_untracked(|f| f.on(ids::RUN_SCRIPTS)) {
                    return;
                }
                let mut again = false;
                self.run_logs.update(|m| {
                    let buf = m.entry(card.clone()).or_default();
                    if next < buf.next {
                        // 실행을 새로 띄웠다(서버의 줄 수가 줄었다): 처음부터 다시 받는다.
                        *buf = RunLogBuf::default();
                        again = true;
                        return;
                    }
                    let start = next - lines.len() as u64;
                    let start = start.max(first);
                    for (i, l) in lines.into_iter().enumerate() {
                        let n = start + i as u64;
                        if n >= buf.next {
                            buf.lines.push((n, l));
                        }
                    }
                    buf.next = next;
                    let over = buf.lines.len().saturating_sub(LOG_KEEP);
                    buf.lines.drain(..over);
                });
                if again {
                    self.send(Action::LoadRunLog { card, after: 0 });
                }
            }
            _ => {}
        }
    }

    /// 관련 이벤트가 새로 오면 읽어 둔 것만 다시 읽는다(깃발이 켜져 있을 때만).
    pub(crate) fn follow_ops(&self, snap: &BoardSnapshot) {
        let last = self.ops_seq.get_untracked();
        let fresh: Vec<&EventRow> = snap.recent.iter().filter(|e| e.seq > last).collect();
        let Some(top) = fresh.iter().map(|e| e.seq).max() else {
            return;
        };
        self.ops_seq.set(top);
        let f = self.features.get_untracked();
        let card_on = any_card_flag(&f);
        let mut cards: BTreeSet<String> = BTreeSet::new();
        let mut projects: BTreeSet<String> = BTreeSet::new();
        let (mut profiles, mut auto) = (false, false);
        for e in fresh {
            let k = e.kind.as_str();
            match k {
                "profiles.changed" => profiles = true,
                "autoapprove.changed" => auto = true,
                "scripts.saved" => {
                    if let Some(p) = e.topic.split('/').nth(1) {
                        projects.insert(p.to_string());
                    }
                }
                _ => {}
            }
            if k == "card.run_started"
                && let Some(card) = vm::card_of_topic(&e.topic)
            {
                // 새 실행: 지난 로그를 비운다(로그 창이 다시 받는다).
                self.run_logs.update(|m| {
                    m.remove(&card);
                });
            }
            let card = vm::card_of_topic(&e.topic).or_else(|| {
                // `instance.*`는 인스턴스 주제에도 남는다: 본문의 카드를 본다.
                e.body["card"].as_str().map(String::from)
            });
            let Some(card) = card else { continue };
            let touches = matches!(
                k,
                "card.paused"
                    | "card.resumed"
                    | "card.agent_switched"
                    | "card.setup_started"
                    | "card.setup_ran"
                    | "card.run_started"
                    | "card.run_stopped"
                    | "autoapprove.changed"
                    | "instance.started"
                    | "instance.exited"
                    | "instance.stopped"
                    | "instance.briefed"
            );
            if card_on && touches && self.card_ops.with_untracked(|m| m.contains_key(&card)) {
                cards.insert(card);
            }
        }
        for c in cards {
            self.send(Action::LoadCardOps(c));
        }
        if profiles && f.on(ids::LAUNCH_PROFILES) && self.profiles.with_untracked(Option::is_some) {
            self.send(Action::LoadProfiles);
        }
        if auto && f.on(ids::AUTO_APPROVE) && self.auto_cfg.with_untracked(Option::is_some) {
            self.send(Action::LoadAutoApprove);
        }
        if f.on(ids::RUN_SCRIPTS) {
            for p in projects {
                if self.scripts.with_untracked(|m| m.contains_key(&p)) {
                    self.send(Action::LoadScripts(p));
                }
            }
        }
    }

    /// 깃발이 바뀌기 직전에 부른다: 꺼지는 기능의 것은 비우고, 켜지면 열린 카드의 것을 읽는다.
    pub(crate) fn ops_flags_changed(&self, f: &FeatureSet) {
        let before = self.features.get_untracked();
        let off = |id: &str| before.on(id) && !f.on(id);
        if off(ids::LAUNCH_PROFILES) {
            self.profiles.set(None);
        }
        if off(ids::AUTO_APPROVE) {
            self.auto_cfg.set(None);
        }
        if off(ids::RUN_SCRIPTS) {
            self.scripts.update(|m| m.clear());
            self.run_logs.update(|m| m.clear());
        }
        if any_card_flag(&before) && !any_card_flag(f) {
            self.card_ops.update(|m| m.clear());
        }
        let newly = CARD_FLAGS.iter().any(|id| !before.on(id) && f.on(id));
        if newly && let Some(card) = self.selected_card.get_untracked() {
            self.send(Action::LoadCardOps(card));
        }
    }

    /// 카드의 상태(읽었으면).
    fn ops_of(&self, card: &str) -> Option<CardOps> {
        self.card_ops.with(|m| m.get(card).cloned())
    }

    /// 화면이 바로 바꾸는 값(서버 답이 오면 그 값으로 덮인다).
    fn patch_ops(&self, card: &str, f: impl FnOnce(&mut CardOps)) {
        self.card_ops.update(|m| {
            if let Some(o) = m.get_mut(card) {
                f(o);
            }
        });
    }
}

/// 줄 하나의 틀: 왼쪽 이름표, 오른쪽 내용(카드 머리의 다른 줄과 같은 모양).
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

/// 줄 아래로 펼쳐지는 상자(비교 줄의 상자와 같은 모양).
fn drop_box(id: &str) -> View {
    view()
        .test_id(id)
        .flex_col()
        .gap(sp(SP_2))
        .ml(px(44.))
        .mt(px(4.))
        .p(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

fn agent_line(a: &str, model: Option<&str>) -> String {
    let mut s = if a.is_empty() {
        "기본 에이전트".to_string()
    } else {
        format::agent_label(a)
    };
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        s.push_str(&format!(" · {m}"));
    }
    s
}

fn project_of(s: AppState, card: &str) -> String {
    s.snap
        .with_untracked(|x| x.card_by_path(card).map(|c| c.project.clone()))
        .unwrap_or_else(|| card.split('/').nth(1).unwrap_or("").to_string())
}

// =====================================================================
// 카드 머리
// =====================================================================

/// 카드 머리에 붙는 줄들(깃발이 꺼져 있으면 빈 자리).
pub fn card_extras(s: AppState, path: String) -> View {
    let p = path.clone();
    effect(move || {
        let any = CARD_FLAGS.iter().any(|id| s.feature(id));
        if any {
            s.send(Action::LoadCardOps(p.clone()));
        }
    });
    effect(move || {
        if s.feature(ids::LAUNCH_PROFILES) && s.profiles.with_untracked(Option::is_none) {
            s.send(Action::LoadProfiles);
        }
    });
    let (p1, p2, p3, p4) = (path.clone(), path.clone(), path.clone(), path);
    view()
        .flex_col()
        .child(when(
            move || s.feature(ids::PAUSE_RESUME) || s.feature(ids::AGENT_SWITCH),
            move || bot_row(s, p1.clone()),
        ))
        .child(when(
            move || s.feature(ids::LAUNCH_PROFILES),
            move || profile_row(s, p2.clone()),
        ))
        .child(when(
            move || s.feature(ids::AUTO_APPROVE),
            move || approve_row(s, p3.clone()),
        ))
        .child(when(
            move || s.feature(ids::RUN_SCRIPTS),
            move || run_row(s, p4.clone()),
        ))
}

// ---------- 봇: 일시정지 · 이어서 하기 · 바꿔 넘기기 ----------

/// 고른 바꿀 대상.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Agent(String),
    Profile(String),
}

fn bot_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let live = computed(move || s.ops_of(&p).and_then(|o| o.live));
    let p = path.clone();
    let paused = computed(move || s.ops_of(&p).and_then(|o| o.paused));
    let busy = signal(false);
    effect(move || {
        live.with(|_| ());
        paused.with(|_| ());
        busy.set(false);
    });
    let open = signal(false);
    let summary = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .flex_1()
        .min_w(px(0.))
        .child(when(
            move || paused.with(Option::is_some),
            || pill("일시정지", Tone::Wait),
        ))
        .child(when(
            move || live.with(|l| l.as_ref().is_some_and(|l| l.state == "preparing")),
            || pill_live("준비 중"),
        ))
        .child(
            rtxt(FS_SUB, MUTED, move || match (paused.get(), live.get()) {
                (Some(p), _) => paused_line(&p),
                (None, Some(l)) => live_line(&l),
                (None, None) => "쉬는 중".to_string(),
            })
            .truncate(),
        );
    let (pp, pr) = (path.clone(), path.clone());
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(when(
            move || {
                s.feature(ids::PAUSE_RESUME)
                    && live.with(Option::is_some)
                    && paused.with(Option::is_none)
            },
            move || {
                let c = pp.clone();
                btn_busy(
                    || "일시정지".to_string(),
                    Btn::Secondary,
                    move || busy.get(),
                )
                .test_id("ops-pause")
                .on_press(move || {
                    busy_for(busy);
                    s.send(Action::PauseCard {
                        card: c.clone(),
                        note: String::new(),
                    });
                })
            },
        ))
        .child(when(
            move || s.feature(ids::PAUSE_RESUME) && paused.with(Option::is_some),
            move || {
                let c = pr.clone();
                btn_busy(
                    || "이어서 하기".to_string(),
                    Btn::Primary,
                    move || busy.get(),
                )
                .test_id("ops-resume")
                .on_press(move || {
                    busy_for(busy);
                    s.send(Action::ResumeCard(c.clone()));
                })
            },
        ))
        .child(when(
            move || s.feature(ids::AGENT_SWITCH),
            move || {
                btn_sm("바꿔 넘기기", Btn::Ghost)
                    .test_id("ops-switch")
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
    let switch_box = presence(
        move || open.get() && s.feature(ids::AGENT_SWITCH),
        fade_in(),
        fade_out(),
        move || switch_box(s, path.clone(), open),
    );
    view()
        .test_id("card-ops-bot")
        .flex_col()
        .mt(sp(SP_2))
        .child(meta_line("봇").child(summary).child(buttons))
        .child(switch_box)
}

fn paused_line(p: &PausedInfo) -> String {
    let n = p.commits.iter().filter(|c| c.get("sha").is_some()).count();
    let mut s = if n > 0 {
        format!("하던 변경을 커밋 {n}개로 남겼습니다")
    } else {
        "멈춰 두었습니다".to_string()
    };
    if !p.note.trim().is_empty() {
        s.push_str(&format!(" · {}", p.note.trim()));
    }
    s
}

fn live_line(l: &LiveAgent) -> String {
    format!(
        "{} · {}",
        vm::bot_look(&l.bot).name,
        agent_line(&l.agent, l.model.as_deref())
    )
}

/// 바꿔 넘기기 상자: 에이전트(또는 프로필) · 넘길 말 · 넘기기.
fn switch_box(s: AppState, path: String, open: Signal<bool>) -> View {
    let pick: Signal<Option<Pick>> = signal(None);
    let note = signal(String::new());
    let note_el = element_ref();
    let ime = Ime::new();
    let installed = computed(move || {
        s.agents.with(|a| {
            a.iter()
                .filter(|a| a.installed)
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
        })
    });
    let profiles = computed(move || {
        if s.feature(ids::LAUNCH_PROFILES) {
            s.profiles.with(|p| p.clone().unwrap_or_default())
        } else {
            vec![]
        }
    });
    let go = move || {
        let Some(p) = pick.get_untracked() else {
            return;
        };
        let (agent, profile) = match p {
            Pick::Agent(a) => (Some(a), None),
            Pick::Profile(n) => (None, Some(n)),
        };
        s.send(Action::SwitchAgent {
            card: path.clone(),
            agent,
            profile,
            note: note.get_untracked().trim().to_string(),
        });
        layout_ease(MS_STATE as f32);
        batch(|| {
            open.set(false);
            note.set(String::new());
            pick.set(None);
        });
    };
    let item = move |p: Pick, label: String, id: String| {
        let (p1, p2) = (p.clone(), p);
        seg_item(label, move || pick.with(|x| x.as_ref() == Some(&p1)))
            .test_id(&id)
            .on_press(move || pick.set(Some(p2.clone())))
    };
    let agents = dynamic(move || {
        let mut row = seg();
        for a in installed.get() {
            row = row.child(item(
                Pick::Agent(a.clone()),
                format::agent_label(&a),
                format!("switch-agent:{a}"),
            ));
        }
        row
    });
    let go2 = go.clone();
    drop_box("switch-box")
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(FS_XS, MUTED, "에이전트"))
                .child(agents),
        )
        .child(when(
            move || profiles.with(|p| !p.is_empty()),
            move || {
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(sp(SP_2))
                    .child(txt(FS_XS, MUTED, "프로필"))
                    .child(dynamic(move || {
                        let mut row = seg();
                        for p in profiles.get() {
                            row = row.child(item(
                                Pick::Profile(p.name.clone()),
                                p.name.clone(),
                                format!("switch-profile:{}", p.name),
                            ));
                        }
                        row
                    }))
            },
        ))
        .child(
            field("switch-note", note, note_el, ime)
                .placeholder("넘길 말 (선택)")
                .on_submit(move |_: &str| go()),
        )
        .child(txt(
            FS_XS,
            FAINT,
            "지금 봇을 멈추고, 지난 대화 요약과 함께 새 에이전트에게 넘깁니다.",
        ))
        .child(
            view().flex_row().justify_end().gap(px(6.)).child(
                primary_when(
                    btn_sm("넘기기", Btn::Primary).test_id("switch-go"),
                    move || pick.with(Option::is_some),
                )
                .on_press(move || ime.then(go2.clone())),
            ),
        )
}

// ---------- 프로필로 시작 ----------

/// "프로필" 줄: 떠 있는 봇이 없고 프로필이 있을 때 그 프로필로 워커를 띄운다.
fn profile_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let idle = computed(move || {
        // 카드 상태를 읽은 적이 없으면 스냅숏의 인스턴스를 본다.
        match s
            .ops_of(&p)
            .filter(|o| o.live.is_some() || o.paused.is_some())
        {
            Some(o) => o.live.is_none(),
            None => s.snap.with(|x| x.instances_of(&p).is_empty()),
        }
    });
    let list = computed(move || s.profiles.with(|p| p.clone().unwrap_or_default()));
    let show = move || idle.get() && list.with(|l| !l.is_empty());
    view().child(when(show, move || {
        let path = path.clone();
        view().test_id("card-ops-profile").mt(sp(SP_2)).child(
            meta_line("프로필")
                .child(txt(FS_SUB, FAINT, "프로필로 시작"))
                .child(each(
                    move || list.get(),
                    |p: &Profile| p.name.clone(),
                    move |p, _| {
                        let prof = p.get_untracked();
                        let card = path.clone();
                        let name = prof.name.clone();
                        btn_sm(prof.name.clone(), Btn::Secondary)
                            .test_id(&format!("profile-start:{}", prof.name))
                            .label(format!("{} · {}", prof.name, prof.summary()))
                            .on_press(move || {
                                s.send(Action::StartWorkerProfile {
                                    project: project_of(s, &card),
                                    card: card.clone(),
                                    bot: "worker".into(),
                                    agent: None,
                                    profile: name.clone(),
                                    then_send: None,
                                });
                            })
                    },
                )),
        )
    }))
}

// ---------- 승인 ----------

/// "승인" 줄: 이 카드의 권한 요청을 프로젝트대로 · 자동 · 묻기.
fn approve_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let state = computed(move || s.ops_of(&p).and_then(|o| o.auto_approve));
    let item = move |label: &'static str, v: Option<bool>, key: &'static str| {
        let c = path.clone();
        seg_item(label, move || {
            state.with(|x| x.is_some_and(|x| x.card == v))
        })
        .test_id(&format!("auto-card:{key}"))
        .on_press(move || {
            s.patch_ops(&c, |o| {
                if let Some(a) = o.auto_approve.as_mut() {
                    a.card = v;
                    a.on = v.unwrap_or(a.project);
                }
            });
            s.send(Action::SetCardAutoApprove {
                card: c.clone(),
                on: v,
            });
        })
    };
    // 자동 승인은 사람에게 묻는 단계를 없앤다: 관리자 연결(서버 머신의 앱)만 바꾼다.
    let admin = untracked(|| s.is_admin());
    let picker = admin.then(|| {
        seg()
            .child(item("프로젝트대로", None, "inherit"))
            .child(item("자동", Some(true), "on"))
            .child(item("묻기", Some(false), "off"))
    });
    view().test_id("card-ops-approve").mt(sp(SP_2)).child(
        meta_line("승인")
            .children(picker)
            .child(when(
                move || state.with(|x| x.is_some_and(|x| x.on)),
                || pill("자동 승인", Tone::Work),
            ))
            .child(
                rtxt(FS_XS, FAINT, move || match state.get() {
                    Some(a) if a.card.is_none() => {
                        if a.project {
                            "프로젝트가 자동 승인을 켰습니다".to_string()
                        } else {
                            "프로젝트는 사람에게 묻습니다".to_string()
                        }
                    }
                    Some(a) if !admin && a.on => {
                        "자동 승인 중 · 서버 머신의 앱에서 바꿉니다".to_string()
                    }
                    Some(_) if !admin => {
                        "사람에게 묻습니다 · 서버 머신의 앱에서 바꿉니다".to_string()
                    }
                    Some(_) => "막을 목록에 걸리면 사람에게 묻습니다".to_string(),
                    None => String::new(),
                })
                .truncate(),
            ),
    )
}

// ---------- 실행 ----------

/// "실행" 줄: 실행/멈춤 · 포트 · 로그, 준비 결과 · 준비 다시.
fn run_row(s: AppState, path: String) -> View {
    let p = path.clone();
    let ops = computed(move || s.ops_of(&p));
    let running = computed(move || ops.with(|o| o.as_ref().is_some_and(CardOps::running)));
    let has_run =
        computed(move || ops.with(|o| o.as_ref().and_then(|o| o.scripts).is_some_and(|x| x.run)));
    let has_setup =
        computed(move || ops.with(|o| o.as_ref().and_then(|o| o.scripts).is_some_and(|x| x.setup)));
    let none = computed(move || {
        ops.with(|o| {
            o.as_ref()
                .and_then(|o| o.scripts)
                .is_some_and(|x| !x.run && !x.setup)
        })
    });
    let busy = signal(false);
    effect(move || {
        running.with(|_| ());
        busy.set(false);
    });
    let log_open = signal(false);
    let (p_start, p_stop, p_setup) = (path.clone(), path.clone(), path.clone());
    let info = view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .flex_1()
        .min_w(px(0.))
        .child(when(move || running.get(), || pill_live("실행 중")))
        .child(
            rtxt(FS_SUB, MUTED, move || {
                ops.with(|o| {
                    let Some(o) = o else {
                        return String::new();
                    };
                    let run = o.run.clone().unwrap_or_default();
                    let setup = match &o.setup {
                        Some(x) if x.ok => " · 준비 끝남",
                        Some(_) => " · 준비 실패",
                        None => "",
                    };
                    if run.running {
                        format!("포트 {}{setup}", run.port)
                    } else if o.scripts.is_some_and(|x| !x.run && !x.setup) {
                        "프로젝트에 스크립트가 없습니다".to_string()
                    } else if let Some(c) = run.code {
                        format!("마지막 실행 · 코드 {c}{setup}")
                    } else {
                        setup.trim_start_matches(" · ").to_string()
                    }
                })
            })
            .truncate(),
        );
    let buttons = view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .child(when(
            move || has_run.get() && !running.get(),
            move || {
                let c = p_start.clone();
                btn_busy(|| "실행".to_string(), Btn::Primary, move || busy.get())
                    .test_id("run-start")
                    .on_press(move || {
                        busy_for(busy);
                        s.send(Action::StartRun(c.clone()));
                    })
            },
        ))
        .child(when(
            move || running.get(),
            move || {
                let c = p_stop.clone();
                btn_busy(|| "멈춤".to_string(), Btn::Secondary, move || busy.get())
                    .test_id("run-stop")
                    .on_press(move || {
                        busy_for(busy);
                        s.send(Action::StopRun(c.clone()));
                    })
            },
        ))
        .child(when(
            move || has_run.get(),
            move || {
                btn_sm("로그", Btn::Ghost)
                    .test_id("run-log-toggle")
                    .accessibility_state(move || AccessibilityState {
                        expanded: Some(log_open.get()),
                        ..AccessibilityState::default()
                    })
                    .bg(move || {
                        if log_open.get() {
                            rgb(RAISED)
                        } else {
                            rgba_of(BG, 0.)
                        }
                    })
                    .on_press(move || {
                        layout_ease(MS_STATE as f32);
                        log_open.update(|o| *o = !*o);
                    })
            },
        ))
        .child(when(
            move || has_setup.get(),
            move || {
                let c = p_setup.clone();
                btn_sm("준비 다시", Btn::Ghost)
                    .test_id("setup-rerun")
                    .on_press(move || s.send(Action::RerunSetup(c.clone())))
            },
        ))
        .child(when(
            move || none.get(),
            move || {
                btn_sm("설정", Btn::Ghost)
                    .test_id("run-settings")
                    .on_press(move || {
                        s.go(Nav::Settings);
                        s.set_settings_tab(SettingsTab::Agents);
                    })
            },
        ));
    let p_log = path.clone();
    let log = presence(
        move || log_open.get() && has_run.get(),
        fade_in(),
        fade_out(),
        move || log_box(s, p_log.clone(), running),
    );
    let p_fail = path;
    let setup_fail = computed(move || {
        s.ops_of(&p_fail)
            .and_then(|o| o.setup)
            .filter(|x| !x.ok)
            .map(|x| x.tail)
    });
    view()
        .test_id("card-ops-run")
        .flex_col()
        .mt(sp(SP_2))
        .child(meta_line("실행").child(info).child(buttons))
        .child(when(
            move || setup_fail.with(Option::is_some) && !log_open.get(),
            move || {
                drop_box("setup-fail").child(
                    rtxt(FS_XS, RED, move || {
                        setup_fail.with(|t| {
                            let t = t.clone().unwrap_or_default();
                            let tail: Vec<&String> = t.iter().rev().take(4).rev().collect();
                            let tail: Vec<&str> = tail.iter().map(|s| s.as_str()).collect();
                            format!("준비 스크립트가 실패했습니다\n{}", tail.join("\n"))
                        })
                    })
                    .font_family(MONO_FAMILY),
                )
            },
        ))
        .child(log)
}

/// 실행 로그 상자. 열려 있는 동안 실행 중이면 새 줄을 읽는다(닫히면 고리도 끝난다).
fn log_box(s: AppState, path: String, running: Memo<bool>) -> View {
    let after = move |p: &str| {
        s.run_logs
            .with_untracked(|m| m.get(p).map(|b| b.next).unwrap_or(0))
    };
    s.send(Action::LoadRunLog {
        card: path.clone(),
        after: after(&path),
    });
    let p = path.clone();
    set_interval(LOG_POLL, move || {
        if running.get_untracked() {
            s.send(Action::LoadRunLog {
                card: p.clone(),
                after: after(&p),
            });
        }
    });
    let p = path.clone();
    let lines = computed(move || {
        s.run_logs
            .with(|m| m.get(&p).map(|b| b.lines.clone()).unwrap_or_default())
    });
    view()
        .test_id("run-log")
        .flex_col()
        .ml(px(44.))
        .mt(px(4.))
        .rounded(rad(R_LG))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(LINE))
        .child(when(
            move || lines.with(Vec::is_empty),
            || {
                view()
                    .p(sp(SP_3))
                    .child(txt(FS_XS, FAINT, "아직 출력이 없습니다"))
            },
        ))
        .child(
            scroll()
                .max_h(px(220.))
                .child(view().flex_col().p(sp(SP_2)).child(each(
                    move || lines.get(),
                    |l: &(u64, String)| l.0,
                    move |l, _| {
                        txt(FS_XS, MUTED, l.with_untracked(|l| l.1.clone()))
                            .font_family(MONO_FAMILY)
                    },
                ))),
        )
}

// =====================================================================
// 설정 › 에이전트·봇
// =====================================================================

/// 설정에 붙일 구역이 있는가(구독하며 읽는다).
pub fn settings_shown(s: AppState) -> bool {
    s.feature(ids::LAUNCH_PROFILES) || s.feature(ids::AUTO_APPROVE) || s.feature(ids::RUN_SCRIPTS)
}

/// 설정의 에이전트·봇 탭에 붙는 구역들(깃발이 꺼져 있으면 빈 자리).
pub fn settings_blocks(s: AppState) -> View {
    view()
        .flex_col()
        .gap(px(32.))
        .child(when(
            move || s.feature(ids::LAUNCH_PROFILES),
            move || profiles_block(s),
        ))
        .child(when(
            move || s.feature(ids::AUTO_APPROVE),
            move || auto_block(s),
        ))
        .child(when(
            move || s.feature(ids::RUN_SCRIPTS),
            move || scripts_block(s),
        ))
}

fn block(title: &'static str, note: &'static str) -> View {
    view()
        .flex_col()
        .gap(px(10.))
        .child(section_head(title, Some(note.into())))
}

fn labeled(label: &'static str, body: impl IntoElement) -> View {
    view()
        .flex_col()
        .gap(px(6.))
        .child(txt(FS_XS, MUTED, label).font_weight(W_MEDIUM))
        .child(body)
}

// ---------- 실행 프로필 ----------

fn profiles_block(s: AppState) -> View {
    s.send(Action::LoadProfiles);
    let admin = untracked(|| s.is_admin());
    let list = computed(move || s.profiles.with(|p| p.clone().unwrap_or_default()));
    let form = ProfileForm::new();
    let mut b = block(
        "실행 프로필",
        "에이전트 · 모델 · 추가 인자 · 환경 변수를 이름 붙여 둡니다. 카드에서 프로필로 워커를 시작합니다.",
    )
    .test_id("profiles-block")
    .child(when(
        move || list.with(Vec::is_empty),
        || empty_tile("아직 프로필이 없습니다."),
    ))
    .child(view().flex_col().gap(px(10.)).child(each(
        move || list.get(),
        |p: &Profile| format!("{p:?}"),
        move |p, _| profile_tile(s, p.get_untracked(), admin, form),
    )));
    if admin {
        b = b.child(profile_form(s, form));
    } else {
        b = b.child(txt(
            FS_SUB,
            FAINT,
            "프로필은 서버 머신의 앱에서 만들고 고칩니다.",
        ));
    }
    b
}

fn profile_tile(s: AppState, p: Profile, admin: bool, form: ProfileForm) -> View {
    let name = p.name.clone();
    let mut t = tile()
        .test_id(&format!("profile:{}", p.name))
        .bind_motion(&motion().entering(fade_in()))
        .child(tile_text(p.name.clone(), p.summary()));
    if admin {
        let edit = p.clone();
        t = t
            .child(
                btn_sm("고치기", Btn::Ghost)
                    .test_id(&format!("profile-edit:{}", p.name))
                    .on_press(move || form.fill(&edit)),
            )
            .child(
                confirm_btn("지우기", "정말 지우기", move || {
                    s.send(Action::RemoveProfile(name.clone()))
                })
                .test_id(&format!("profile-remove:{}", p.name)),
            );
    }
    t
}

/// 프로필 양식의 칸들(설정 화면에 한 번만 만든다).
#[derive(Clone, Copy)]
struct ProfileForm {
    name: Signal<String>,
    agent: Signal<String>,
    model: Signal<String>,
    bot: Signal<String>,
    args: Signal<String>,
    env: Signal<String>,
}

impl ProfileForm {
    fn new() -> Self {
        Self {
            name: signal(String::new()),
            agent: signal(String::new()),
            model: signal(String::new()),
            bot: signal(String::new()),
            args: signal(String::new()),
            env: signal(String::new()),
        }
    }

    /// 있는 프로필을 칸에 넣는다. 환경 변수는 값을 모르므로 `KEY=`로(저장하면 원래 값을 둔다).
    fn fill(&self, p: &Profile) {
        batch(|| {
            self.name.set(p.name.clone());
            self.agent.set(p.agent.clone());
            self.model.set(p.model.clone());
            self.bot.set(p.bot.clone());
            self.args.set(ops::join_args(&p.args));
            self.env.set(
                p.env_keys
                    .iter()
                    .map(|k| format!("{k}="))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        });
    }

    fn clear(&self) {
        self.fill(&Profile::default());
    }

    fn edit(&self) -> ProfileEdit {
        ProfileEdit {
            name: self.name.get_untracked().trim().to_string(),
            agent: self.agent.get_untracked(),
            model: self.model.get_untracked().trim().to_string(),
            bot: self.bot.get_untracked().trim().to_string(),
            args: ops::split_args(&self.args.get_untracked()),
            env: ops::parse_env_lines(&self.env.get_untracked()),
        }
    }
}

fn profile_form(s: AppState, f: ProfileForm) -> View {
    let ime = Ime::new();
    let (e1, e2, e3, e4, e5) = (
        element_ref(),
        element_ref(),
        element_ref(),
        element_ref(),
        element_ref(),
    );
    let installed = computed(move || {
        s.agents.with(|a| {
            a.iter()
                .filter(|a| a.installed)
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
        })
    });
    let agent_item = move |name: String| {
        let (n1, n2) = (name.clone(), name.clone());
        let label = if name.is_empty() {
            "봇 기본".to_string()
        } else {
            format::agent_label(&name)
        };
        seg_item(label, move || f.agent.with(|a| *a == n1))
            .test_id(&format!(
                "profile-agent:{}",
                if name.is_empty() { "default" } else { &name }
            ))
            .on_press(move || f.agent.set(n2.clone()))
    };
    let agents = dynamic(move || {
        let mut row = seg().child(agent_item(String::new()));
        for a in installed.get() {
            row = row.child(agent_item(a));
        }
        row
    });
    let save = move || {
        let e = f.edit();
        if e.name.is_empty() {
            s.toast("프로필 이름을 적으세요", true);
            return;
        }
        s.send(Action::SaveProfile(e));
        f.clear();
    };
    tile()
        .test_id("profile-form")
        .flex_col()
        .items_stretch()
        .gap(sp(SP_3))
        .child(txt(FS_BODY, TEXT, "프로필 만들기 · 고치기").font_weight(W_SEMI))
        .child(labeled(
            "이름",
            field("profile-name", f.name, e1, ime).placeholder("예: 빠른 시험"),
        ))
        .child(labeled("에이전트", agents))
        .child(labeled(
            "모델",
            field("profile-model", f.model, e2, ime).placeholder("비우면 봇이 정한 모델"),
        ))
        .child(labeled(
            "봇",
            field("profile-bot", f.bot, e3, ime).placeholder("비우면 worker"),
        ))
        .child(labeled(
            "추가 인자",
            field("profile-args", f.args, e4, ime)
                .placeholder("예: --permission-mode plan")
                .font_family(MONO_FAMILY),
        ))
        .child(labeled(
            "환경 변수 (한 줄에 KEY=값)",
            field("profile-env", f.env, e5, ime)
                .multiline(true)
                .min_h(px(56.))
                .placeholder("값을 비우면 원래 값을 둡니다")
                .font_family(MONO_FAMILY),
        ))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(6.))
                .child(
                    btn_sm("비우기", Btn::Ghost)
                        .test_id("profile-clear")
                        .on_press(move || f.clear()),
                )
                .child(
                    primary_when(
                        btn_sm("저장", Btn::Primary).test_id("profile-save"),
                        move || !f.name.get().trim().is_empty(),
                    )
                    .on_press(move || ime.then(save)),
                ),
        )
}

// ---------- 자동 승인 ----------

fn auto_block(s: AppState) -> View {
    s.send(Action::LoadAutoApprove);
    let admin = untracked(|| s.is_admin());
    let projects = computed(move || {
        s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), p.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let mut b = block(
        "자동 승인",
        "켠 프로젝트는 봇의 권한 요청을 묻지 않고 승인합니다. 막을 목록에 걸리면 예전처럼 사람에게 묻습니다. 카드마다 카드 머리에서 따로 정할 수 있습니다.",
    )
    .test_id("auto-block")
    .child(view().flex_col().gap(px(10.)).child(each(
        move || projects.get(),
        |p: &(String, String)| p.0.clone(),
        move |p, _| {
            let (slug, name) = p.get_untracked();
            auto_project_row(s, slug, name, admin)
        },
    )));
    if !admin {
        b = b.child(txt(
            FS_SUB,
            FAINT,
            "자동 승인은 서버 머신의 앱에서 켜고 끕니다.",
        ));
    }
    b = b.child(deny_tile(s, admin));
    b
}

fn auto_project_row(s: AppState, slug: String, name: String, admin: bool) -> View {
    let sl = slug.clone();
    let on = computed(move || {
        s.auto_cfg.with(|c| {
            c.as_ref()
                .is_some_and(|c| c.projects.get(&sl) == Some(&true))
        })
    });
    let sl = slug.clone();
    let row = tile()
        .test_id(&format!("auto-project:{slug}"))
        .role(AccessibilityRole::Switch)
        .label(format!("{name} 자동 승인"))
        .accessibility_state(move || AccessibilityState {
            checked: Some(if on.get() {
                Checked::True
            } else {
                Checked::False
            }),
            ..Default::default()
        })
        .child(tile_text(name, slug.clone()))
        .child(switch(move || on.get()));
    if !admin {
        return row;
    }
    row.cursor_pointer().on_press(move || {
        let v = !on.get_untracked();
        s.auto_cfg.update(|c| {
            if let Some(c) = c.as_mut() {
                c.projects.insert(sl.clone(), v);
            }
        });
        s.send(Action::SetProjectAutoApprove {
            project: sl.clone(),
            on: v,
        });
    })
}

fn deny_tile(s: AppState, admin: bool) -> View {
    let text = signal(String::new());
    let el = element_ref();
    let ime = Ime::new();
    // 서버 값이 오면 칸을 채운다(사람이 고치는 중이 아니면: 같은 값일 때만 덮는다).
    let shown = signal(String::new());
    effect(move || {
        let v = s
            .auto_cfg
            .with(|c| c.as_ref().map(|c| c.deny.join("\n")).unwrap_or_default());
        if text.get_untracked() == shown.get_untracked() {
            text.set(v.clone());
        }
        shown.set(v);
    });
    let custom = computed(move || s.auto_cfg.with(|c| c.as_ref().is_some_and(|c| c.custom)));
    let save = move || {
        s.send(Action::SetDenyList(Some(ops::parse_deny_lines(
            &text.get_untracked(),
        ))))
    };
    let mut t = tile()
        .test_id("deny-tile")
        .flex_col()
        .items_stretch()
        .gap(sp(SP_2))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(sp(SP_2))
                .child(txt(FS_BODY, TEXT, "막을 목록").font_weight(W_MEDIUM))
                .child(when(move || custom.get(), || pill("고친 목록", Tone::Idle)))
                .child(view().flex_1()),
        )
        .child(txt(
            FS_SUB,
            FAINT,
            "한 줄에 하나. 명령이나 입력에 이 조각이 있으면 사람에게 묻습니다. tool:이름 은 도구째 막습니다.",
        ));
    let input = field("deny-list", text, el, ime)
        .multiline(true)
        .min_h(px(120.))
        .font_family(MONO_FAMILY);
    t = t.child(if admin {
        input
    } else {
        input.disabled(|| true)
    });
    if admin {
        t = t.child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(6.))
                .child(
                    btn_sm("기본값", Btn::Ghost)
                        .test_id("deny-reset")
                        .on_press(move || s.send(Action::SetDenyList(None))),
                )
                .child(
                    btn_sm("저장", Btn::Primary)
                        .test_id("deny-save")
                        .on_press(move || ime.then(save)),
                ),
        );
    }
    t
}

// ---------- 준비·실행 스크립트 ----------

fn scripts_block(s: AppState) -> View {
    let admin = untracked(|| s.is_admin());
    let sel: Signal<Option<String>> = signal(s.current_or_first_project());
    effect(move || {
        if let Some(p) = sel.get() {
            s.send(Action::LoadScripts(p));
        }
    });
    let projects = computed(move || {
        s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), p.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let picker = dynamic(move || {
        let mut row = seg();
        for (slug, name) in projects.get() {
            let (a, b) = (slug.clone(), slug.clone());
            row = row.child(
                seg_item(name, move || sel.with(|x| x.as_deref() == Some(a.as_str())))
                    .test_id(&format!("scripts-project:{slug}"))
                    .on_press(move || sel.set(Some(b.clone()))),
            );
        }
        row
    });
    block(
        "준비·실행 스크립트",
        "준비 스크립트는 카드 워크트리를 새로 만든 뒤 그 안에서 돌고, 끝나야 봇이 일을 시작합니다. 실행 스크립트는 카드의 \"실행\" 단추로 띄웁니다.",
    )
    .test_id("scripts-block")
    .child(view().flex_row().flex_wrap().child(picker))
    .child(keyed(
        move || sel.get(),
        move || match sel.get_untracked() {
            Some(p) => scripts_form(s, p, admin).into_element(),
            None => empty_tile("먼저 프로젝트를 만드세요.").into_element(),
        },
    ))
}

fn scripts_form(s: AppState, project: String, admin: bool) -> View {
    let setup = signal(String::new());
    let run = signal(String::new());
    let (e1, e2) = (element_ref(), element_ref());
    let ime = Ime::new();
    let p = project.clone();
    // 서버 값이 처음 오면 칸을 채운다.
    let filled = signal(false);
    effect(move || {
        let v = s.scripts.with(|m| m.get(&p).cloned());
        if let Some(v) = v
            && !filled.get_untracked()
        {
            batch(|| {
                setup.set(v.setup);
                run.set(v.run);
                filled.set(true);
            });
        }
    });
    let save = move || {
        s.send(Action::SaveScripts {
            project: project.clone(),
            setup: setup.get_untracked(),
            run: run.get_untracked(),
        })
    };
    let area = |id: &'static str, v: Signal<String>, el: ElementRef, ph: &'static str| {
        let i = field(id, v, el, ime)
            .multiline(true)
            .min_h(px(64.))
            .placeholder(ph)
            .font_family(MONO_FAMILY);
        if admin { i } else { i.disabled(|| true) }
    };
    let mut t = tile()
        .test_id("scripts-form")
        .flex_col()
        .items_stretch()
        .gap(sp(SP_3))
        .bind_motion(&motion().entering(fade_in()))
        .child(labeled(
            "준비 스크립트",
            area("script-setup", setup, e1, "예: npm ci"),
        ))
        .child(labeled(
            "실행 스크립트",
            area("script-run", run, e2, "예: npm run dev -- --port $PORT"),
        ))
        .child(txt(
            FS_XS,
            FAINT,
            "sh -c로 돕니다. PORT · JADECODE_CARD · JADECODE_PROJECT · JADECODE_WORKTREE를 씁니다. 실행하면 미리보기로 열 수 있습니다.",
        ));
    if admin {
        t = t.child(
            view().flex_row().justify_end().child(
                btn_sm("저장", Btn::Primary)
                    .test_id("scripts-save")
                    .on_press(move || ime.then(save.clone())),
            ),
        );
    } else {
        t = t.child(txt(
            FS_SUB,
            FAINT,
            "스크립트는 서버 머신의 앱에서 고칩니다.",
        ));
    }
    t
}
