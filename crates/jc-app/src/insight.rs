//! 보고 고르는 기능 다섯의 화면 조각. 모두 기능 깃발이 켜져 있을 때만 그린다(꺼져 있으면 빈
//! 자리이고 새 동작도 보내지 않는다). 서버 쪽은 `jc_server::insight`, 모양은 `jc_client_core::insight`.
//!
//! - 원본 출력(`raw_output`): 카드 대화 위의 "대화 | 원본" 묶음 단추. 원본은 카드 주제의 이벤트와
//!   봇이 낸 stdout 줄을 고정폭 로그로 보인다. 카드에 새 이벤트가 오면 다시 읽는다.
//! - 사용량(`usage_meter`): 사이드바 아래 줄·아이콘 줄·상태 줄의 사용량 칸, 카드 머리의 이 카드
//!   사용량, 누르면 열리는 사용량 창(합계 · 카드 · 프로젝트 · 인스턴스).
//! - 키보드 탐색(`keyboard_nav`): J/K로 카드(보드 · 나무 · 작업 목록)나 프로젝트를 고르고 Enter로
//!   연다. 확인 요청에서는 Enter가 그 카드를 연다. `[` `]`는 카드 탭 · 설정 탭 · 화면을 넘긴다.
//!   입력칸에 쓰는 중에는 받지 않는다(`When::NotEditing`).
//! - 나란히 보기(`split_view`): 카드 머리의 "옆에 고정"으로 지금 카드를 고정하고 다른 카드를 열면,
//!   고정한 카드가 옆 칸에 남는다. 넓은 화면에서만 보인다.
//! - 이슈에서 시작(`issue_import`): 보드 머리 · 새 카드 창 · 팔레트에서 여는 이슈 창. GitHub(gh)와
//!   이슈 커넥터의 열린 이슈를 고르면 제목·내용이 채워지고, 고쳐서 카드를 만든다.
//!
//! 색은 토큰만 쓰고(`parts::rgb`), 움직임은 `parts`의 규칙을 따른다: 목록은 `each`, 생기고 사라지는
//! 자리는 `when`·`presence`·`keyed`, 다시 도는 `dynamic` 안에서 `entering`을 부르지 않는다.

use crate::overlay::{Ime, field, field_label};
use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, CardTab, Modal, Nav, SettingsTab, Side, project_label};
use jc_client_core::board::{BoardSnapshot, EventRow};
use jc_client_core::controller::{Action, Outcome};
use jc_client_core::format;
use jc_client_core::insight::{Issue, IssueSource, RawLog, Tally, UsageReport};
use jc_client_core::look::Layout;
use jc_client_core::view_model::{self as vm, Attention};
use jc_proto::features::{FeatureSet, ids};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use std::collections::{HashMap, HashSet};

/// 나란히 보기의 고정 칸 폭.
pub const SPLIT_W: f32 = 420.;
/// 원본 로그에서 한 번에 보이는 가장 많은 줄(서버가 이미 끝 부분만 준다).
const RAW_ROWS: usize = 1200;

/// 프로젝트 하나의 이슈 목록.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IssueList {
    pub issues: Vec<Issue>,
    pub sources: Vec<IssueSource>,
}

/// 이 기능들의 시그널 묶음(`AppState::insight`).
#[derive(Clone, Copy)]
pub struct InsightSignals {
    /// 원본으로 보는 카드.
    pub raw_on: Signal<HashSet<String>>,
    /// 원본의 작은 탭: 0 이벤트, 1 에이전트 출력.
    pub raw_tab: Signal<u8>,
    /// 읽은 원본(카드 → 로그).
    pub raw: Signal<HashMap<String, RawLog>>,
    /// 사용량. 읽기 전이면 `None`.
    pub usage: Signal<Option<UsageReport>>,
    /// 읽은 이슈(프로젝트 → 목록).
    pub issues: Signal<HashMap<String, IssueList>>,
    /// 이슈 창이 보는 프로젝트.
    pub issue_project: Signal<Option<String>>,
    /// 고른 이슈(key).
    pub issue_sel: Signal<Option<String>>,
    pub issue_title: Signal<String>,
    pub issue_body: Signal<String>,
    pub issue_query: Signal<String>,
    /// 카드를 만드는 중(답을 기다린다).
    pub issue_busy: Signal<bool>,
    /// 키보드로 고른 카드.
    pub kb: Signal<Option<String>>,
    /// 옆 칸에 고정한 카드.
    pub split: Signal<Option<String>>,
    /// 원본·사용량을 다시 읽게 한 마지막 이벤트 seq.
    seq: Signal<u64>,
}

impl InsightSignals {
    pub(crate) fn new(head: u64) -> Self {
        Self {
            raw_on: signal(HashSet::new()),
            raw_tab: signal(0),
            raw: signal(HashMap::new()),
            usage: signal(None),
            issues: signal(HashMap::new()),
            issue_project: signal(None),
            issue_sel: signal(None),
            issue_title: signal(String::new()),
            issue_body: signal(String::new()),
            issue_query: signal(String::new()),
            issue_busy: signal(false),
            kb: signal(None),
            split: signal(None),
            seq: signal(head),
        }
    }
}

/// 좁은 화면(휴대폰)인가.
fn compact() -> bool {
    horizontal_size_class() == SizeClass::Compact
}

/// 사용량을 다시 읽게 하는 이벤트.
fn usage_kind(kind: &str) -> bool {
    matches!(
        kind,
        "instance.started" | "instance.turn_end" | "instance.stopped" | "instance.exited"
    )
}

// =====================================================================
// 상태
// =====================================================================

impl AppState {
    /// 이 기능들의 서버 결과를 반영한다. 깃발이 꺼졌으면(늦게 온 답) 담지 않는다.
    pub(crate) fn apply_insight(&self, o: Outcome) {
        let f = self.features.get_untracked();
        let ins = self.insight;
        match o {
            Outcome::Raw { card, log } => {
                if f.on(ids::RAW_OUTPUT) {
                    ins.raw.update(|m| {
                        m.insert(card, *log);
                    });
                }
            }
            Outcome::Usage(r) => {
                if f.on(ids::USAGE_METER) {
                    ins.usage.set(Some(*r));
                }
            }
            Outcome::Issues {
                project,
                issues,
                sources,
            } => {
                if f.on(ids::ISSUE_IMPORT) {
                    ins.issues.update(|m| {
                        m.insert(project, IssueList { issues, sources });
                    });
                }
            }
            Outcome::IssueCard { card, note } => {
                ins.issue_busy.set(false);
                // 목록에도 "카드 있음"을 단다(다시 읽기 전까지).
                if let Some(key) = ins.issue_sel.get_untracked() {
                    ins.issues.update(|m| {
                        for l in m.values_mut() {
                            for i in l.issues.iter_mut().filter(|i| i.key == key) {
                                i.card = Some(card.clone());
                            }
                        }
                    });
                }
                self.toast(note, false);
                if !card.is_empty() {
                    self.card_tab.set(CardTab::Thread);
                    self.open_card(card);
                }
            }
            _ => {}
        }
    }

    /// 새 이벤트를 따라간다: 원본으로 보는 카드에 이벤트가 오면 원본을, 봇이 뜨고 턴을 끝내면
    /// 사용량을 다시 읽는다(읽어 둔 것만). 고정한 카드·키보드로 고른 카드가 사라지면 놓는다.
    pub(crate) fn follow_insight(&self, snap: &BoardSnapshot) {
        let ins = self.insight;
        let f = self.features.get_untracked();
        if let Some(p) = ins.split.get_untracked()
            && snap.card_by_path(&p).is_none()
        {
            ins.split.set(None);
        }
        if let Some(p) = ins.kb.get_untracked()
            && snap.card_by_path(&p).is_none()
        {
            ins.kb.set(None);
        }
        let last = ins.seq.get_untracked();
        let fresh: Vec<&EventRow> = snap.recent.iter().filter(|e| e.seq > last).collect();
        let Some(top) = fresh.iter().map(|e| e.seq).max() else {
            return;
        };
        ins.seq.set(top);
        if f.on(ids::RAW_OUTPUT) {
            let shown: Vec<String> = [
                self.selected_card.get_untracked(),
                ins.split.get_untracked(),
            ]
            .into_iter()
            .flatten()
            .filter(|c| ins.raw_on.with_untracked(|r| r.contains(c)))
            .collect();
            for c in shown {
                let topic = vm::card_topic(&c);
                if fresh.iter().any(|e| e.topic == topic) {
                    self.send(Action::LoadRaw(c));
                }
            }
        }
        if f.on(ids::USAGE_METER)
            && ins.usage.with_untracked(Option::is_some)
            && fresh.iter().any(|e| usage_kind(&e.kind))
        {
            self.send(Action::LoadUsage);
        }
    }

    /// 깃발이 바뀌기 직전에 부른다: 꺼지는 기능의 것은 비우고, 켜지는 사용량은 읽는다.
    pub(crate) fn insight_flags_changed(&self, f: &FeatureSet) {
        let before = self.features.get_untracked();
        let off = |id: &str| before.on(id) && !f.on(id);
        let ins = self.insight;
        batch(|| {
            if off(ids::RAW_OUTPUT) {
                ins.raw_on.set(HashSet::new());
                ins.raw.set(HashMap::new());
            }
            if off(ids::USAGE_METER) {
                ins.usage.set(None);
                if self.modal.get_untracked() == Some(Modal::Usage) {
                    self.close_modal();
                }
            }
            if off(ids::ISSUE_IMPORT) {
                ins.issues.set(HashMap::new());
                ins.issue_sel.set(None);
                ins.issue_busy.set(false);
                if self.modal.get_untracked() == Some(Modal::Issues) {
                    self.close_modal();
                }
            }
            if off(ids::KEYBOARD_NAV) {
                ins.kb.set(None);
            }
            if off(ids::SPLIT_VIEW) {
                ins.split.set(None);
            }
        });
        if f.on(ids::USAGE_METER) && ins.usage.with_untracked(Option::is_none) {
            self.send(Action::LoadUsage);
        }
    }

    /// 앱을 띄울 때: 첫 스냅숏의 깃발로 사용량이 켜져 있으면 읽는다.
    pub(crate) fn insight_started(&self) {
        if self.features.with_untracked(|f| f.on(ids::USAGE_METER)) {
            self.send(Action::LoadUsage);
        }
    }

    /// 이슈 창을 열 때: 프로젝트를 정하고 고른 것을 비운 뒤 목록을 읽는다.
    pub(crate) fn open_issues(&self, project: String) {
        let ins = self.insight;
        batch(|| {
            ins.issue_project.set(Some(project.clone()));
            ins.issue_sel.set(None);
            ins.issue_title.set(String::new());
            ins.issue_body.set(String::new());
            ins.issue_query.set(String::new());
            ins.issue_busy.set(false);
        });
        self.send(Action::LoadIssues(project));
    }

    /// 카드 하나의 사용량(구독하며 읽는다).
    fn card_tally(&self, card: &str) -> Option<Tally> {
        self.insight
            .usage
            .with(|u| u.as_ref().and_then(|u| u.cards.get(card).cloned()))
    }
}

// =====================================================================
// 원본 출력
// =====================================================================

/// 로그 한 줄.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LogRow {
    key: String,
    time: String,
    text: String,
    /// 0 보통, 1 머리(봇), 2 흐린 안내, 3 stderr.
    tone: u8,
}

/// 첫 줄로부터 지난 시간(`+01:02.3`).
fn offset(ms: u64, base: u64) -> String {
    let d = ms.saturating_sub(base);
    format!(
        "+{:02}:{:02}.{}",
        d / 60_000,
        (d / 1000) % 60,
        (d % 1000) / 100
    )
}

/// 이벤트 탭의 줄.
fn event_rows(log: &RawLog) -> Vec<LogRow> {
    let base = log.events.first().map(|e| e.ts).unwrap_or(0);
    let skip = log.events.len().saturating_sub(RAW_ROWS);
    log.events
        .iter()
        .skip(skip)
        .map(|e| LogRow {
            key: format!("e{}", e.seq),
            time: offset(e.ts, base),
            text: e.line(),
            tone: 0,
        })
        .collect()
}

/// 에이전트 출력 탭의 줄: 봇마다 머리, 안내, stdout, stderr.
fn output_rows(log: &RawLog) -> Vec<LogRow> {
    let mut out = vec![];
    for i in &log.instances {
        let who = [
            i.bot.clone().unwrap_or_default(),
            i.agent
                .clone()
                .map(|a| format::agent_label(&a))
                .unwrap_or_default(),
            i.instance.clone(),
        ]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let id = &i.instance;
        out.push(LogRow {
            key: format!("{id}:head"),
            time: String::new(),
            text: who,
            tone: 1,
        });
        if !i.recorded {
            out.push(LogRow {
                key: format!("{id}:none"),
                time: String::new(),
                text: "기록 없음 · 원본 출력을 켜기 전에 뜬 봇입니다".into(),
                tone: 2,
            });
        } else if i.truncated {
            out.push(LogRow {
                key: format!("{id}:cut"),
                time: String::new(),
                text: "앞부분은 잘렸습니다".into(),
                tone: 2,
            });
        }
        let base = if i.started_ms > 0 {
            i.started_ms
        } else {
            i.stdout.first().map(|x| x.0).unwrap_or(0)
        };
        let mut seen: HashMap<u64, usize> = HashMap::new();
        for (ms, line) in &i.stdout {
            let n = seen.entry(*ms).or_default();
            *n += 1;
            out.push(LogRow {
                key: format!("{id}:{ms}:{n}"),
                time: offset(*ms, base),
                text: line.clone(),
                tone: 0,
            });
        }
        for (n, line) in i.stderr.iter().enumerate() {
            out.push(LogRow {
                key: format!("{id}:err:{n}"),
                time: "stderr".into(),
                text: line.clone(),
                tone: 3,
            });
        }
    }
    let skip = out.len().saturating_sub(RAW_ROWS);
    out.split_off(skip)
}

/// 카드 대화 위의 "대화 | 원본" 묶음 단추(깃발이 꺼져 있으면 빈 자리).
pub fn raw_bar(s: AppState, path: String) -> AnyElement {
    when(
        move || s.feature(ids::RAW_OUTPUT),
        move || {
            let (p1, p2) = (path.clone(), path.clone());
            view()
                .test_id("raw-bar")
                .flex_none()
                .flex_row()
                .items_center()
                .px(sp(SP_4))
                .pt(sp(SP_2))
                .child(seg_tabs(
                    vec![(false, "대화".into()), (true, "원본".into())],
                    move || s.insight.raw_on.with(|r| r.contains(&p1)),
                    move |raw: bool| {
                        s.insight.raw_on.update(|r| {
                            if raw {
                                r.insert(p2.clone());
                            } else {
                                r.remove(&p2);
                            }
                        })
                    },
                ))
        },
    )
    .into_element()
}

/// 대화 자리: 원본으로 보는 중이면 원본 로그, 아니면 `chat()`.
pub fn raw_or(s: AppState, path: String, chat: impl Fn() -> AnyElement + 'static) -> AnyElement {
    let p = path.clone();
    keyed(
        move || s.feature(ids::RAW_OUTPUT) && s.insight.raw_on.with(|r| r.contains(&p)),
        move || {
            let raw = untracked(|| {
                s.feature(ids::RAW_OUTPUT) && s.insight.raw_on.with(|r| r.contains(&path))
            });
            if raw {
                raw_view(s, path.clone()).into_element()
            } else {
                chat()
            }
        },
    )
}

/// 원본 로그: 이벤트 · 에이전트 출력 작은 탭과 고정폭 줄.
fn raw_view(s: AppState, path: String) -> View {
    s.send(Action::LoadRaw(path.clone()));
    let p = path.clone();
    let loaded = computed(move || s.insight.raw.with(|m| m.contains_key(&p)));
    let p = path.clone();
    let rows = computed(move || {
        let tab = s.insight.raw_tab.get();
        s.insight.raw.with(|m| {
            m.get(&p)
                .map(|l| {
                    if tab == 0 {
                        event_rows(l)
                    } else {
                        output_rows(l)
                    }
                })
                .unwrap_or_default()
        })
    });
    let list = element_ref();
    // 새 줄이 오면 맨 아래로 내려간다(로그처럼).
    effect(move || {
        if rows.with(|r| r.len()) > 0 {
            list.scroll_to_end(false);
        }
    });
    let refresh = path.clone();
    let bar = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .px(sp(SP_4))
        .py(sp(SP_2))
        .child(seg_tabs(
            vec![(0u8, "이벤트".into()), (1u8, "에이전트 출력".into())],
            move || s.insight.raw_tab.get(),
            move |t| s.insight.raw_tab.set(t),
        ))
        .child(view().flex_1())
        .child(
            btn_sm("새로 읽기", Btn::Ghost)
                .test_id("raw-refresh")
                .on_press(move || s.send(Action::LoadRaw(refresh.clone()))),
        );
    view()
        .test_id("raw-view")
        .flex_1()
        .flex_col()
        .min_h(px(0.))
        .child(bar)
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_h(px(0.))
                .mx(sp(SP_4))
                .mb(sp(SP_2))
                .rounded(rad(R_LG))
                .bg(rgb(BG))
                .border_1()
                .border_color(rgb(LINE))
                .child(when(
                    move || !loaded.get(),
                    || view().p(sp(SP_4)).child(loading("원본을 읽는 중")),
                ))
                .child(when(
                    move || loaded.get() && rows.with(Vec::is_empty),
                    move || {
                        view().p(sp(SP_4)).child(txt(
                            FS_XS,
                            FAINT,
                            if s.insight.raw_tab.get_untracked() == 0 {
                                "이벤트가 없습니다"
                            } else {
                                "이 카드에 뜬 봇이 없습니다"
                            },
                        ))
                    },
                ))
                .child(scroll().element_ref(&list).flex_1().min_h(px(0.)).child(
                    view().flex_col().gap(px(1.)).p(sp(SP_2)).child(each(
                        move || rows.get(),
                        |r: &LogRow| r.key.clone(),
                        |r, _| log_row(r.get_untracked()),
                    )),
                )),
        )
}

/// 로그 한 줄: 흐린 시간과 고정폭 글.
fn log_row(r: LogRow) -> View {
    let (color, weight) = match r.tone {
        1 => (TEXT, W_SEMI),
        2 => (FAINT, W_MEDIUM),
        3 => (AMBER, W_MEDIUM),
        _ => (BODY, FontWeight(400)),
    };
    let mut row = view().flex_row().items_start().gap(sp(SP_2));
    if r.tone == 1 {
        row = row.pt(sp(SP_2));
    }
    if !r.time.is_empty() {
        row = row.child(
            txt(FS_XS, FAINT, r.time)
                .flex_none()
                .w(px(64.))
                .font_family(MONO_FAMILY),
        );
    }
    row.child(
        txt(FS_XS, color, r.text)
            .flex_1()
            .min_w(px(0.))
            .font_weight(weight)
            .font_family(MONO_FAMILY),
    )
}

// =====================================================================
// 사용량
// =====================================================================

/// 사용량 한 줄 글.
fn usage_text(u: &Option<UsageReport>) -> String {
    match u {
        Some(u) => format!("사용량 · {}", u.total.short()),
        None => "사용량 읽는 중".into(),
    }
}

/// 사이드바 아래 줄의 사용량 칸(기본 배치 · 프로젝트형). 누르면 사용량 창.
pub fn usage_chip(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::USAGE_METER),
        move || {
            pressable(
                view()
                    .test_id("usage-chip")
                    .flex_row()
                    .items_center()
                    .gap(sp(SP_2))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(rad(R_MD))
                    .role(AccessibilityRole::Button)
                    .label("사용량")
                    .on_press(move || s.open_modal(Modal::Usage)),
                HOVER,
                RAISED,
            )
            .child(icon(Icon::Gauge, 14., FAINT))
            .child(
                rtxt(FS_MICRO, FAINT, move || s.insight.usage.with(usage_text))
                    .flex_1()
                    .truncate(),
            )
        },
    )
    .into_element()
}

/// 워크트리형 상태 줄의 사용량.
pub fn status_usage(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::USAGE_METER),
        move || {
            pressable(
                view()
                    .test_id("status-usage")
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .h_full()
                    .px(px(6.))
                    .role(AccessibilityRole::Button)
                    .label("사용량")
                    .on_press(move || s.open_modal(Modal::Usage)),
                HOVER,
                RAISED,
            )
            .child(icon(Icon::Gauge, 12., MUTED))
            .child(rtxt(FS_MICRO, MUTED, move || {
                s.insight.usage.with(|u| match u {
                    Some(u) => u.total.short(),
                    None => "사용량 읽는 중".into(),
                })
            }))
        },
    )
    .into_element()
}

/// 카드 머리에 붙는 줄: 이 카드의 사용량, 옆에 고정 단추(깃발이 꺼져 있으면 빈 자리).
pub fn card_extras(s: AppState, path: String) -> AnyElement {
    let shown = move || s.feature(ids::USAGE_METER) || (s.feature(ids::SPLIT_VIEW) && !compact());
    when(shown, move || {
        let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
        let pinned = computed(move || s.insight.split.with(|x| x.as_deref() == Some(p2.as_str())));
        view()
            .flex_row()
            .items_center()
            .gap(sp(SP_2))
            .pt(sp(SP_2))
            .child(when(
                move || s.feature(ids::USAGE_METER),
                move || {
                    let p = p1.clone();
                    view()
                        .test_id("card-usage")
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(Icon::Gauge, 13., FAINT))
                        .child(rtxt(FS_SUB, FAINT, move || match s.card_tally(&p) {
                            Some(t) => format!("이 카드 · {} · 턴 {}", t.short(), t.turns),
                            None => "이 카드 · 사용량 없음".into(),
                        }))
                },
            ))
            .child(view().flex_1())
            .child(when(
                move || s.feature(ids::SPLIT_VIEW) && !compact(),
                move || {
                    let p = p3.clone();
                    btn_busy(
                        move || {
                            if pinned.get() {
                                "고정 풀기"
                            } else {
                                "옆에 고정"
                            }
                            .to_string()
                        },
                        Btn::Ghost,
                        || false,
                    )
                    .test_id("split-pin")
                    .tooltip(tip("이 카드를 옆 칸에 두고 다른 카드를 엽니다"))
                    .on_press(move || {
                        if pinned.get_untracked() {
                            s.insight.split.set(None);
                        } else {
                            s.insight.split.set(Some(p.clone()));
                            s.toast("옆에 고정했습니다 · 다른 카드를 여세요", false);
                        }
                    })
                },
            ))
    })
    .into_element()
}

/// 숫자 하나 칸(사용량 창의 합계).
fn stat(label: &'static str, value: impl Fn() -> String + 'static) -> View {
    view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(px(2.))
        .p(sp(SP_3))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(txt(FS_XS, FAINT, label))
        .child(rtxt(FS_BODY, TEXT, value).font_weight(W_SEMI).truncate())
}

/// 사용량 창의 한 줄.
#[derive(Debug, Clone, PartialEq)]
struct UsageRow {
    key: String,
    title: String,
    sub: String,
    value: String,
    live: bool,
    /// 누르면 여는 카드.
    card: Option<String>,
}

/// 사용량 창의 목록(0 카드, 1 프로젝트, 2 인스턴스).
fn usage_rows(snap: &BoardSnapshot, u: &UsageReport, tab: u8) -> Vec<UsageRow> {
    let mut out: Vec<(u64, UsageRow)> = match tab {
        0 => u
            .cards
            .iter()
            .map(|(path, t)| {
                let c = snap.card_by_path(path);
                (
                    t.tokens,
                    UsageRow {
                        key: path.clone(),
                        title: c.map(|c| c.title.clone()).unwrap_or_else(|| path.clone()),
                        sub: c
                            .map(|c| project_label(snap, &c.project))
                            .unwrap_or_else(|| "지운 카드".into()),
                        value: t.short(),
                        live: false,
                        card: c.map(|c| c.path.clone()),
                    },
                )
            })
            .collect(),
        1 => u
            .projects
            .iter()
            .map(|(p, t)| {
                (
                    t.tokens,
                    UsageRow {
                        key: p.clone(),
                        title: project_label(snap, p),
                        sub: format!("턴 {} · 봇 {}", t.turns, t.instances),
                        value: t.short(),
                        live: false,
                        card: None,
                    },
                )
            })
            .collect(),
        _ => u
            .instances
            .iter()
            .map(|i| {
                let place = i
                    .card
                    .as_deref()
                    .and_then(|c| snap.card_by_path(c))
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| project_label(snap, &i.project));
                (
                    i.started_ms,
                    UsageRow {
                        key: i.instance.clone(),
                        title: format!("{} · {}", i.bot, format::agent_label(&i.agent)),
                        sub: format!("{} · {}", i.instance, place),
                        value: i.t.short(),
                        live: i.live,
                        card: i.card.clone().filter(|c| snap.card_by_path(c).is_some()),
                    },
                )
            })
            .collect(),
    };
    out.sort_by_key(|b| std::cmp::Reverse(b.0));
    out.into_iter().map(|x| x.1).collect()
}

/// 사용량 창.
pub fn usage_dialog(s: AppState) -> View {
    let tab = signal(0u8);
    let total = move |f: fn(&Tally) -> String| {
        move || {
            s.insight.usage.with(|u| {
                u.as_ref()
                    .map(|u| f(&u.total))
                    .unwrap_or_else(|| "–".into())
            })
        }
    };
    let rows = computed(move || {
        let snap = s.snap.get();
        let t = tab.get();
        s.insight.usage.with(|u| {
            u.as_ref()
                .map(|u| usage_rows(&snap, u, t))
                .unwrap_or_default()
        })
    });
    let loaded = computed(move || s.insight.usage.with(Option::is_some));
    let list = view()
        .flex_col()
        .gap(px(2.))
        .child(each(
            move || rows.get(),
            |r: &UsageRow| r.key.clone(),
            move |r, _| usage_row(s, r),
        ))
        .child(when(
            move || loaded.get() && rows.with(Vec::is_empty),
            || {
                view()
                    .p(sp(SP_3))
                    .child(txt(FS_SUB, FAINT, "아직 기록된 사용량이 없습니다"))
            },
        ))
        .child(when(
            move || !loaded.get(),
            || view().p(sp(SP_3)).child(loading("읽는 중")),
        ));
    dialog_surface(640.)
        .test_id("usage-dialog")
        .child(dialog_head(
            "사용량",
            Some("봇이 쓴 토큰 · 비용 · 시간입니다. 비용은 에이전트가 알려 준 값입니다.".into()),
        ))
        .child(
            crate::overlay::dialog_body()
                .child(
                    view()
                        .test_id("usage-total")
                        .flex_row()
                        .gap(sp(SP_2))
                        .child(stat(
                            "토큰",
                            total(|t| {
                                format!("{} 토큰", jc_client_core::insight::tokens_label(t.tokens))
                            }),
                        ))
                        .child(stat(
                            "비용",
                            total(|t| jc_client_core::insight::cost_label(t.cost_usd)),
                        ))
                        .child(stat("턴", total(|t| t.turns.to_string())))
                        .child(stat(
                            "시간",
                            total(|t| jc_client_core::insight::duration_label(t.time_ms())),
                        )),
                )
                .child(seg_tabs(
                    vec![
                        (0u8, "카드".into()),
                        (1u8, "프로젝트".into()),
                        (2u8, "봇".into()),
                    ],
                    move || tab.get(),
                    move |t| {
                        layout_ease(MS_STATE as f32);
                        tab.set(t)
                    },
                ))
                .child(
                    scroll()
                        .max_h(px(if compact() { 300. } else { 340. }))
                        .child(list),
                ),
        )
        .child(dialog_foot(
            None,
            vec![
                btn("새로 읽기", Btn::Ghost)
                    .test_id("usage-reload")
                    .on_press(move || s.send(Action::LoadUsage)),
                btn("닫기", Btn::Secondary).on_press(move || s.close_modal()),
            ],
        ))
}

fn usage_row(s: AppState, r: ReadSignal<UsageRow>) -> View {
    let row = r.get_untracked();
    let open = row.card.clone();
    let v = view()
        .test_id(&format!("usage-row:{}", row.key))
        .flex_row()
        .items_center()
        .gap(sp(SP_3))
        .px(px(10.))
        .py(sp(SP_2))
        .rounded(rad(R_MD))
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .flex_col()
                .gap(px(1.))
                .child(
                    rtxt(FS_SM, TEXT, move || r.with(|r| r.title.clone()))
                        .font_weight(W_MEDIUM)
                        .truncate(),
                )
                .child(rtxt(FS_XS, FAINT, move || r.with(|r| r.sub.clone())).truncate()),
        )
        .child(when(move || r.with(|r| r.live), || pill_live("떠 있음")))
        .child(rtxt(FS_SUB, MUTED, move || r.with(|r| r.value.clone())).flex_none());
    match open {
        Some(c) => {
            pressable(v.role(AccessibilityRole::Button), HOVER, RAISED).on_press(move || {
                s.card_tab.set(CardTab::Thread);
                s.open_card(c.clone())
            })
        }
        None => v,
    }
}

// =====================================================================
// 키보드 탐색
// =====================================================================

/// 지금 화면에서 J/K가 오가는 카드 순서. 워크트리형은 나무, 프로젝트형은 작업 목록,
/// 나머지는 보드(단계 순서, 열 안에서는 id 순서).
fn kb_order(s: AppState) -> Vec<String> {
    let snap = s.snap.get_untracked();
    match crate::appearance::layout_untracked() {
        Layout::Worktree => {
            let q = s.card_filter.get_untracked();
            let pins = s.pinned.get_untracked();
            crate::layouts::tree_rows(&snap, &q, &pins)
                .into_iter()
                .filter_map(|r| match r {
                    crate::layouts::TreeRow::Card(p) => Some(p),
                    crate::layouts::TreeRow::Project(_) => None,
                })
                .collect()
        }
        Layout::Project => {
            let Some(p) = s.current_or_first_project() else {
                return vec![];
            };
            let mut out = vec![];
            for stage in vm::ordered_stages(&snap, Some(&p)) {
                out.extend(
                    snap.cards
                        .iter()
                        .filter(|c| c.project == p && c.stage == stage)
                        .filter(|c| untracked(|| s.card_visible(&c.path)))
                        .map(|c| c.path.clone()),
                );
            }
            out
        }
        _ => {
            let project = s.project.get_untracked();
            let only = s.only_waiting.get_untracked();
            let att = vm::attention_map(&snap);
            let mut out = vec![];
            for stage in vm::ordered_stages(&snap, project.as_deref()) {
                let mut col: Vec<_> = snap
                    .cards
                    .iter()
                    .filter(|c| project.as_deref().is_none_or(|p| c.project == p))
                    .filter(|c| !only || att.get(&c.path) == Some(&Attention::NeedsYou))
                    .filter(|c| untracked(|| s.card_visible(&c.path)))
                    .filter(|c| format::stage_key(&c.stage) == format::stage_key(&stage))
                    .collect();
                col.sort_by(|a, b| a.id.cmp(&b.id));
                out.extend(col.into_iter().map(|c| c.path.clone()));
            }
            out
        }
    }
}

impl AppState {
    /// J/K: 카드 커서를 옮긴다. 처음이면 열린 카드(없으면 맨 앞·맨 뒤)에서 시작한다.
    pub fn kb_move(&self, d: i64) {
        let order = kb_order(*self);
        if order.is_empty() {
            return;
        }
        let from = self.insight.kb.get_untracked().or_else(|| {
            (self.side.get_untracked() == Side::Card)
                .then(|| self.selected_card.get_untracked())
                .flatten()
        });
        let at = from.and_then(|p| order.iter().position(|x| *x == p));
        let next = match at {
            Some(i) => (i as i64 + d).clamp(0, order.len() as i64 - 1) as usize,
            None if d > 0 => 0,
            None => order.len() - 1,
        };
        self.insight.kb.set(Some(order[next].clone()));
    }

    /// Enter: 커서가 가리키는 카드를 연다.
    pub fn kb_open(&self) {
        if let Some(p) = self.insight.kb.get_untracked() {
            self.open_card(p);
        }
    }

    /// 확인 요청의 Enter: 고른 줄의 카드를 연다.
    pub fn inbox_open(&self) {
        let items = untracked(|| self.inbox_items());
        let card = items
            .get(self.inbox_sel.get_untracked())
            .and_then(|it| vm::card_of_topic(&it.event().topic));
        if let Some(c) = card {
            self.card_tab.set(CardTab::Thread);
            self.open_card(c);
        }
    }

    /// 오케스트레이터의 J/K: 사이드바의 프로젝트 줄을 오간다.
    pub fn project_move(&self, d: i64) {
        let slugs: Vec<String> = self
            .snap
            .with_untracked(|x| x.projects.iter().map(|p| p.slug.clone()).collect());
        if slugs.is_empty() {
            return;
        }
        let cur = self.project.get_untracked();
        let at = cur.and_then(|p| slugs.iter().position(|x| *x == p));
        let next = match at {
            Some(i) => (i as i64 + d).clamp(0, slugs.len() as i64 - 1) as usize,
            None => 0,
        };
        if at != Some(next) {
            self.set_project(Some(slugs[next].clone()));
        }
    }

    /// `[` `]`: 카드가 열려 있으면 카드 탭, 설정이면 설정 탭, 아니면 화면을 넘긴다.
    pub fn kb_tab(&self, d: i64) {
        fn step<T: Copy + PartialEq>(list: &[T], cur: T, d: i64) -> T {
            let n = list.len() as i64;
            let i = list.iter().position(|x| *x == cur).unwrap_or(0) as i64;
            list[(i + d).rem_euclid(n) as usize]
        }
        let f = self.features.get_untracked();
        if self.side.get_untracked() == Side::Card && self.selected_card.get_untracked().is_some() {
            let mut tabs = vec![CardTab::Thread, CardTab::Changes, CardTab::Goal];
            if f.on(ids::FILE_BROWSER) {
                tabs.push(CardTab::Files);
            }
            let t = step(&tabs, self.card_tab.get_untracked(), d);
            self.set_card_tab(t);
            if t == CardTab::Goal
                && let Some(c) = self.selected_card.get_untracked()
            {
                self.send(Action::LoadCard(c));
            }
            if t == CardTab::Files
                && let Some(c) = self.selected_card.get_untracked()
            {
                self.load_file_root(&c);
            }
        } else if self.nav.get_untracked() == Nav::Settings {
            let mut tabs = vec![SettingsTab::General, SettingsTab::Appearance];
            if untracked(|| self.is_admin()) {
                tabs.extend([SettingsTab::Connectors, SettingsTab::Devices]);
            }
            tabs.extend([SettingsTab::Agents, SettingsTab::Features]);
            self.settings_tab
                .set(step(&tabs, self.settings_tab.get_untracked(), d));
        } else {
            let navs = [Nav::Orchestrator, Nav::Inbox, Nav::Board];
            self.go(step(&navs, self.nav.get_untracked(), d));
        }
    }
}

/// J/K/Enter/[ ]를 건다(데스크톱 `install`이 부른다). 깃발이 꺼져 있거나 모달이 열려 있으면
/// 아무 키도 잡지 않는다. 입력칸에 쓰는 중에도 받지 않는다.
pub fn nav_keys(s: AppState) {
    let key = |k: &str, f: Box<dyn Fn()>| {
        on_key_with(
            k,
            KeyOptions {
                scope: KeyScope::App,
                when: When::NotEditing,
                ..KeyOptions::default()
            },
            move |_| f(),
        );
    };
    effect(move || {
        if !s.feature(ids::KEYBOARD_NAV) || s.modal.get().is_some() {
            return;
        }
        let nav = s.nav.get();
        let layout = crate::appearance::layout();
        let cards = match layout {
            Layout::Worktree => matches!(nav, Nav::Board | Nav::Orchestrator),
            Layout::Project => matches!(nav, Nav::Board | Nav::Orchestrator),
            _ => nav == Nav::Board,
        };
        if cards {
            key("j", Box::new(move || s.kb_move(1)));
            key("k", Box::new(move || s.kb_move(-1)));
            key("enter", Box::new(move || s.kb_open()));
        } else if nav == Nav::Orchestrator {
            key("j", Box::new(move || s.project_move(1)));
            key("k", Box::new(move || s.project_move(-1)));
        }
        if nav == Nav::Inbox {
            key("enter", Box::new(move || s.inbox_open()));
        }
        key("[", Box::new(move || s.kb_tab(-1)));
        key("]", Box::new(move || s.kb_tab(1)));
    });
}

/// 키보드로 고른 카드의 고리(보드 타일 · 나무 줄 · 작업 줄 안에 겹친다). 가려져 있으면 보이게 옮긴다.
pub fn kb_ring(s: AppState, path: String, radius: f32) -> AnyElement {
    when(
        move || {
            s.feature(ids::KEYBOARD_NAV)
                && s.insight.kb.with(|k| k.as_deref() == Some(path.as_str()))
        },
        move || {
            let me = element_ref();
            effect(move || {
                me.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
            });
            view()
                .test_id("kb-ring")
                .element_ref(&me)
                .absolute()
                .inset(px(-1.))
                .rounded(rad(radius))
                .border_2()
                .border_color(rgb(ACCENT))
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true)
                .bind_motion(&motion().entering(opacity_in(MS_FAST)))
        },
    )
    .into_element()
}

// =====================================================================
// 나란히 보기
// =====================================================================

/// 고정 칸이 보이는가(구독하며 읽는다): 깃발이 켜져 있고, 넓은 화면이고, 고정한 카드가 지금
/// 열린 카드와 다를 때.
fn split_shown(s: AppState) -> bool {
    if !s.feature(ids::SPLIT_VIEW) || compact() {
        return false;
    }
    let Some(pin) = s.insight.split.get() else {
        return false;
    };
    let open = s.side.with(|x| *x == Side::Card)
        && s.selected_card.with(|c| c.as_deref() == Some(pin.as_str()));
    !open && s.snap.with(|x| x.card_by_path(&pin).is_some())
}

/// 고정 칸 자리(`left`면 왼쪽 경계선). 깃발이 꺼져 있으면 빈 자리.
pub fn split_slot(s: AppState, left: bool) -> AnyElement {
    let shown = computed(move || split_shown(s));
    {
        let first = std::cell::Cell::new(true);
        effect(move || {
            shown.get();
            if !first.replace(false) {
                animate_panel_change();
            }
        });
    }
    presence(
        move || shown.get(),
        slide_in_x(if left { -16. } else { 16. }),
        fade_out(),
        move || {
            let v = view()
                .test_id("split-pane")
                .flex_none()
                .flex_col()
                .w(px(SPLIT_W))
                .h(relative(1.))
                .bg(rgb(PANEL))
                .border_color(rgb(LINE));
            let v = if left { v.border_r_1() } else { v.border_l_1() };
            v.child(keyed(
                move || s.insight.split.get(),
                move || match s.insight.split.get_untracked() {
                    Some(p) => crate::pages::card::pinned(s, p).into_element(),
                    None => view().into_element(),
                },
            ))
        },
    )
}

/// 고정 칸 머리의 단추: 바꾸기(고정한 카드를 가운데로, 지금 카드를 옆으로), 닫기.
pub fn split_buttons(s: AppState, path: String) -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .child(
            btn_sm("바꾸기", Btn::Ghost)
                .test_id("split-swap")
                .tooltip(tip("고정한 카드와 열린 카드를 바꿉니다"))
                .on_press(move || {
                    let now = (s.side.get_untracked() == Side::Card)
                        .then(|| s.selected_card.get_untracked())
                        .flatten();
                    s.insight.split.set(now);
                    s.open_card(path.clone());
                }),
        )
        .child(
            icon_btn(Icon::Close, "고정 닫기")
                .test_id("split-close")
                .on_press(move || s.insight.split.set(None)),
        )
}

// =====================================================================
// 이슈에서 시작
// =====================================================================

/// 보드 머리 · 작업 목록 머리의 "이슈" 단추(깃발이 꺼져 있으면 빈 자리).
pub fn issues_button(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::ISSUE_IMPORT) && s.snap.with(|x| !x.projects.is_empty()),
        move || {
            btn_sm("이슈", Btn::Ghost)
                .test_id("issues-open")
                .tooltip(tip("열린 이슈에서 카드를 만듭니다"))
                .on_press(move || s.open_modal(Modal::Issues))
        },
    )
    .into_element()
}

/// 새 카드 창 안의 "이슈에서 가져오기"(깃발이 꺼져 있으면 빈 자리).
pub fn new_card_link(s: AppState) -> AnyElement {
    when(
        move || s.feature(ids::ISSUE_IMPORT),
        move || {
            view().flex_row().child(
                btn_sm("이슈에서 가져오기", Btn::Ghost)
                    .test_id("nc-issues")
                    .on_press(move || s.open_modal(Modal::Issues)),
            )
        },
    )
    .into_element()
}

/// 검색어에 맞는가(제목 · 번호 · 이름표 · 저장소).
fn issue_matches(q: &str, i: &Issue) -> bool {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let hay = format!("{} {} {} {}", i.tag(), i.title, i.labels.join(" "), i.place).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(w))
}

/// 이슈 창.
pub fn issues_dialog(s: AppState) -> View {
    let ins = s.insight;
    let wide = !compact();
    let project = computed(move || ins.issue_project.get().unwrap_or_default());
    let list = computed(move || {
        let p = project.get();
        ins.issues.with(|m| m.get(&p).cloned())
    });
    let shown = computed(move || {
        let q = ins.issue_query.get();
        list.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.issues
                        .iter()
                        .filter(|i| issue_matches(&q, i))
                        .cloned()
                        .collect::<Vec<Issue>>()
                })
                .unwrap_or_default()
        })
    });
    let errors = computed(move || {
        list.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.sources
                        .iter()
                        .filter(|x| !x.ok)
                        .map(|x| {
                            let at = if x.place.is_empty() {
                                x.source.clone()
                            } else {
                                format!("{} {}", x.source, x.place)
                            };
                            format!("{at}: {}", x.error.clone().unwrap_or_default())
                        })
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default()
        })
    });
    let picked = computed(move || {
        let k = ins.issue_sel.get();
        list.with(|l| {
            l.as_ref().and_then(|l| {
                l.issues
                    .iter()
                    .find(|i| Some(&i.key) == k.as_ref())
                    .cloned()
            })
        })
    });

    let projects = dynamic(move || {
        let projects = s.snap.with(|x| {
            x.projects
                .iter()
                .map(|p| (p.slug.clone(), project_label(x, &p.slug)))
                .collect::<Vec<_>>()
        });
        if projects.len() <= 1 {
            return view().into_element();
        }
        let mut row = seg();
        for (slug, label) in projects {
            let me = slug.clone();
            row = row.child(
                seg_item(label, move || project.get() == me)
                    .test_id(&format!("iss-proj:{slug}"))
                    .on_press(move || s.open_issues(slug.clone())),
            );
        }
        row.into_element()
    });

    let (q_el, t_el, b_el) = (element_ref(), element_ref(), element_ref());
    let ime = Ime::new();
    let filter = field("issue-query", ins.issue_query, q_el, ime).placeholder("이슈 거르기");
    let rows = view()
        .flex_col()
        .gap(px(2.))
        .child(each(
            move || shown.get(),
            |i: &Issue| i.key.clone(),
            move |i, _| issue_row(s, i),
        ))
        .child(when(
            move || list.with(Option::is_none),
            || view().p(sp(SP_3)).child(loading("이슈를 읽는 중")),
        ))
        .child(when(
            move || list.with(Option::is_some) && shown.with(Vec::is_empty),
            || {
                view().flex_col().gap(px(4.)).p(sp(SP_3)).child(txt(FS_SUB, MUTED, "열린 이슈가 없습니다")).child(txt(
                    FS_XS,
                    FAINT,
                    "프로젝트 저장소의 origin이 GitHub이면 gh로 읽습니다. Linear는 설정 › 연결에서 커넥터를 더하세요.",
                ))
            },
        ));
    let left = view()
        .flex_col()
        .gap(sp(SP_2))
        .w(if wide { px(280.).into() } else { relative(1.) })
        .flex_none()
        .child(filter)
        .child(each(
            move || errors.get(),
            |e: &String| e.clone(),
            |e, _| {
                txt(FS_XS, AMBER, e.get_untracked())
                    .test_id("issue-source-error")
                    .number_of_lines(2)
            },
        ))
        .child(
            scroll()
                .max_h(px(if wide { 360. } else { 220. }))
                .child(rows),
        );

    let title = field("issue-title", ins.issue_title, t_el, ime).placeholder("카드 제목");
    let body = field("issue-body", ins.issue_body, b_el, ime)
        .multiline(true)
        .placeholder("내용")
        .min_h(px(120.))
        .max_h(px(if wide { 220. } else { 140. }));
    let on = move || s.new_card_start.get();
    let form = view()
        .flex_1()
        .min_w(px(0.))
        .flex_col()
        .gap(sp(SP_2))
        .child(when(
            move || picked.with(Option::is_none),
            || {
                view().p(sp(SP_3)).child(txt(
                    FS_SUB,
                    FAINT,
                    "왼쪽에서 이슈를 고르면 제목과 내용이 채워집니다",
                ))
            },
        ))
        .child(show_form(picked, move || {
            view()
                .flex_col()
                .gap(sp(SP_2))
                .child(rtxt(FS_XS, FAINT, move || {
                    picked.with(|p| {
                        p.as_ref()
                            .map(|p| format!("{} · {} {}", p.source, p.place, p.tag()))
                            .unwrap_or_default()
                    })
                }))
                .child(field_label("제목"))
                .child(title.clone())
                .child(field_label("내용"))
                .child(body.clone())
                .child(
                    toggle_chip("바로 워커 붙이기", on, ACCENT)
                        .test_id("issue-start")
                        .on_press(move || s.new_card_start.update(|x| *x = !*x)),
                )
        }));

    let main = if wide {
        view().flex_row().items_start().gap(sp(SP_4))
    } else {
        view().flex_col().gap(sp(SP_3))
    }
    .child(left)
    .child(form);

    let submit = move || {
        let Some(issue) = picked.get_untracked() else {
            return;
        };
        if let Some(c) = issue.card.clone() {
            s.card_tab.set(CardTab::Thread);
            s.open_card(c);
            return;
        }
        let title = ins.issue_title.get_untracked();
        if title.trim().is_empty() || ins.issue_busy.get_untracked() {
            return;
        }
        ins.issue_busy.set(true);
        s.send(Action::StartFromIssue {
            project: project.get_untracked(),
            issue,
            title: title.trim().to_string(),
            body: ins.issue_body.get_untracked().trim().to_string(),
            start: s.new_card_start.get_untracked(),
            agent: s.agent_choice.get_untracked(),
        });
    };
    dialog_surface(760.)
        .test_id("issues-dialog")
        .child(
            view()
                .flex_row()
                .items_start()
                .child(
                    dialog_head(
                        "이슈에서 카드 만들기",
                        Some("열린 이슈를 골라 제목과 내용을 채운 카드를 만듭니다.".into()),
                    )
                    .flex_1()
                    .min_w(px(0.)),
                )
                .child(view().flex_none().pt(px(16.)).pr(sp(SP_5)).child(projects)),
        )
        .child(crate::overlay::dialog_body().child(main))
        .child(dialog_foot(
            None,
            vec![
                btn("새로 읽기", Btn::Ghost)
                    .test_id("issue-reload")
                    .on_press(move || s.send(Action::LoadIssues(project.get_untracked()))),
                btn("취소", Btn::Ghost).on_press(move || s.close_modal()),
                crate::overlay::primary_when(
                    btn_busy(
                        move || {
                            if picked.with(|p| p.as_ref().is_some_and(|p| p.card.is_some())) {
                                "카드 열기"
                            } else {
                                "카드 만들기"
                            }
                            .to_string()
                        },
                        Btn::Primary,
                        move || ins.issue_busy.get(),
                    ),
                    move || {
                        picked.with(Option::is_some) && !ins.issue_title.get().trim().is_empty()
                    },
                )
                .test_id("issue-create")
                .on_press(move || ime.then(submit)),
            ],
        ))
}

/// 이슈를 골랐을 때만 고칠 칸을 보인다(고른 것이 바뀌어도 칸은 그대로 남는다).
fn show_form(picked: Memo<Option<Issue>>, make: impl Fn() -> View + 'static) -> AnyElement {
    when(move || picked.with(Option::is_some), make).into_element()
}

fn issue_row(s: AppState, i: ReadSignal<Issue>) -> View {
    let ins = s.insight;
    let it = i.get_untracked();
    let key = it.key.clone();
    let k2 = key.clone();
    let on = move || ins.issue_sel.with(|x| x.as_deref() == Some(k2.as_str()));
    let on2 = on.clone();
    let labels: Vec<String> = it.labels.iter().take(2).cloned().collect();
    let mut tags = view().flex_row().flex_wrap().items_center().gap(px(4.));
    for l in labels {
        tags = tags.child(pill(l, Tone::Idle));
    }
    pressable(
        view()
            .test_id(&format!("issue:{key}"))
            .flex_col()
            .gap(px(3.))
            .px(px(10.))
            .py(sp(SP_2))
            .rounded(rad(R_MD))
            .bg(selectable_bg(on, RAISED, rgba_of(SURF, 0.)))
            .role(AccessibilityRole::Button)
            .label(it.title.clone())
            .accessibility_state(move || AccessibilityState {
                selected: on2(),
                ..AccessibilityState::default()
            }),
        HOVER,
        RAISED,
    )
    .on_press(move || {
        let it = i.get_untracked();
        batch(|| {
            ins.issue_sel.set(Some(it.key.clone()));
            ins.issue_title.set(it.title.clone());
            ins.issue_body.set(it.body.clone());
        });
    })
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(sp(SP_2))
            .child(
                txt(FS_XS, FAINT, it.tag())
                    .flex_none()
                    .font_family(MONO_FAMILY),
            )
            .child(
                rtxt(FS_SM, TEXT, move || i.with(|i| i.title.clone()))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate(),
            )
            .child(when(
                move || i.with(|i| i.card.is_some()),
                || pill("카드 있음", Tone::Done),
            )),
    )
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(sp(SP_2))
            .child(txt(FS_XS, FAINT, it.place.clone()).truncate())
            .child(tags),
    )
}
