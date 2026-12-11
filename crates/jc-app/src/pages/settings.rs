//! 설정: 일반·연결·기기·에이전트와 봇. GPUI `pages.rs` `settings_page`.
//!
//! - 일반: 시작 화면, 확인 요청부터 열기, 알림, 추가 봇, 판·업데이트, 백엔드, 로그 폴더.
//! - 외형: 테마, 강조색, 촘촘함, 글자 크기, 모서리(`pages::appearance`).
//! - 연결: 연결된 출처(동기화·시험·지우기)와 Slack 채널 연결 양식.
//! - 기기: 휴대폰 짝짓기 QR, 휴대폰 접속 허용(로컬 백엔드), 짝지은 기기의 이름 바꾸기·해지.
//! - 에이전트·봇: 설치된 에이전트, 새 일에 쓸 에이전트, 봇, 실행 중인 봇.
//! - 기능: 하나씩 켜는 선택 기능(기능 깃발). 모두 꺼진 채로 시작한다(`docs/features.md`).
//!
//! GPUI에서 사이드바 아래(새 판 알림)와 메뉴(업데이트 확인·정보·로그 폴더)에 있던 것은
//! 메뉴가 없는 휴대폰에서도 닿도록 일반 탭에 모았다.
//!
//! # 움직임
//!
//! - 탭을 바꾸면 본문이 [`fade_in`]으로 갈아 끼워진다(처음 연 탭은 화면 등장에 맡긴다).
//! - 목록(연결·기기·봇·실행 중인 봇)은 `each`로 그려 줄이 살아 있다: 새 줄만 [`rise_in`]으로
//!   떠오르고, 줄이 들어오고 나가면 [`animate_list_change`]로 나머지가 미끄러진다.
//! - 첫 답이 오기 전에는 빈 안내 대신 [`skeleton`]을 보인다.
//! - 지우기·해지·멈추기는 [`confirm_btn`]으로 두 번 눌러야 한다.

use crate::parts::rgb;
use crate::parts::*;
use crate::state::{AppState, SettingsTab, now_ms, st};
use jc_client_core::board::{AgentInfo, BoardSnapshot, BotInfo, ConnectorInfo, DeviceInfo};
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::prefs;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};
use std::cell::{Cell, RefCell};
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

/// 설정 본문의 최대 너비. 모든 탭이 같은 왼쪽 선과 너비를 쓴다.
const SETTINGS_W: f32 = 880.;
/// 구역 사이 간격.
const SECTION_GAP: f32 = 32.;

pub fn page() -> impl IntoElement {
    let s = st();
    // Slack 양식의 칸은 화면에 한 번만 만든다: 탭을 오가도 적던 것이 남는다.
    let form = SlackForm::new();
    let tab_item = move |t: SettingsTab, label: &'static str| {
        seg_item(label, move || s.settings_tab.get() == t)
            .test_id(&format!("settings-tab-{}", tab_name(t)))
            .role(AccessibilityRole::Tab)
            .on_press(move || s.set_settings_tab(t))
    };
    let tabs = seg()
        .role(AccessibilityRole::Tablist)
        .ml(sp(SP_1))
        .child(tab_item(SettingsTab::General, "일반"))
        .child(tab_item(SettingsTab::Appearance, "외형"))
        // 커넥터는 관리자 연결에서만 다룬다(원격 기기는 서버가 거절한다).
        .child(when(
            move || s.is_admin(),
            move || tab_item(SettingsTab::Connectors, "연결"),
        ))
        // 기기 목록과 짝짓기도 관리자 범위다.
        .child(when(
            move || s.is_admin(),
            move || tab_item(SettingsTab::Devices, "기기"),
        ))
        .child(tab_item(SettingsTab::Agents, "에이전트·봇"))
        .child(tab_item(SettingsTab::Features, "기능"));
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        // 탭은 제목 바로 옆에 둔다: 본문과 같은 왼쪽에서 눈이 멀리 옮겨 가지 않는다.
        .child(
            page_head()
                .child(head_title("설정", None))
                .child(tabs)
                .child(view().flex_1()),
        )
        // 탭이 바뀔 때만 본문을 새로 만들고 살짝 떠오르며 갈아 끼운다.
        .child(keyed(
            move || tab_key(shown_tab(s)),
            move || match shown_tab(s) {
                SettingsTab::General => general_page(s).into_element(),
                SettingsTab::Appearance => {
                    scroll_body("appearance", super::appearance::content()).into_element()
                }
                SettingsTab::Connectors => connectors_page(s, form).into_element(),
                SettingsTab::Devices => devices_page(s).into_element(),
                SettingsTab::Agents => agents_page(s).into_element(),
                SettingsTab::Features => features_page(s).into_element(),
            },
        ))
}

/// 보일 탭: 관리자가 아니면 연결·기기 대신 일반을 보인다.
fn shown_tab(s: AppState) -> SettingsTab {
    match s.settings_tab.get() {
        SettingsTab::Connectors | SettingsTab::Devices if !s.is_admin() => SettingsTab::General,
        t => t,
    }
}

/// 탭을 가르는 값(`keyed`의 키).
fn tab_key(t: SettingsTab) -> u8 {
    match t {
        SettingsTab::General => 0,
        SettingsTab::Connectors => 1,
        SettingsTab::Devices => 2,
        SettingsTab::Agents => 3,
        SettingsTab::Features => 4,
        SettingsTab::Appearance => 5,
    }
}

/// 탭 이름(`settings-tab-<이름>` 시험 id).
fn tab_name(t: SettingsTab) -> &'static str {
    match t {
        SettingsTab::General => "general",
        SettingsTab::Connectors => "connectors",
        SettingsTab::Devices => "devices",
        SettingsTab::Agents => "agents",
        SettingsTab::Features => "features",
        SettingsTab::Appearance => "appearance",
    }
}

impl AppState {
    /// 설정 탭을 고른다. 연결·에이전트 탭은 열 때 목록을 다시 읽는다.
    pub fn set_settings_tab(&self, t: SettingsTab) {
        // 탭을 새로 열면 맨 위에서 시작한다.
        super::appearance::forget_scroll();
        self.settings_tab.set(t);
        match t {
            SettingsTab::Connectors => self.send(Action::LoadConnectors),
            SettingsTab::Agents => self.send(Action::LoadAgents),
            SettingsTab::Devices => self.send(Action::LoadDevices),
            SettingsTab::Features => self.send(Action::LoadFeatures),
            SettingsTab::General | SettingsTab::Appearance => {}
        }
    }

    /// 시작 화면을 정하고 기억한다. 고른 줄의 점과 바탕이 바뀌는 것으로 알리므로 토스트는 띄우지 않는다.
    pub fn set_start_screen(&self, screen: prefs::StartScreen) {
        self.start_screen.set(screen);
        prefs::save_start_screen(screen);
    }

    /// 새 판을 설치한다(이미 설치하는 중이면 아무것도 하지 않는다).
    pub fn run_update(&self) {
        if !self.updating.get_untracked() {
            self.updating.set(true);
            self.send(Action::RunUpdate);
        }
    }

    /// 로그 폴더를 파일 관리자로 연다(GPUI 메뉴 "로그 폴더 열기").
    pub fn open_logs(&self) {
        let Some(dir) = log_dir() else {
            self.toast("이 기기에서는 로그 폴더를 열 수 없습니다", true);
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let opened = open_path(dir);
        let s = *self;
        spawn(async move {
            if let Err(e) = opened.await {
                s.toast(format!("로그 폴더를 열지 못했습니다: {e}"), true);
            }
        });
    }

    /// Slack 연결 양식이 보낼 프로젝트: 고른 것 → 보던 것 → 첫 프로젝트. 구독하며 읽는다.
    fn conn_target(&self) -> Option<String> {
        self.conn_project
            .get()
            .or_else(|| self.project.get())
            .or_else(|| {
                self.snap
                    .with(|x| x.projects.first().map(|p| p.slug.clone()))
            })
    }
}

/// 로그가 쌓이는 폴더. 데스크톱은 `jc_client::logging`(GPUI와 같은 곳), 그 밖은 nsh의 로그 파일 옆.
fn log_dir() -> Option<std::path::PathBuf> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        Some(jc_client::logging::log_dir())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        log_file().and_then(|f| f.parent().map(std::path::Path::to_path_buf))
    }
}

// ---------- 움직임 도우미 ----------

/// 첫 그림이 끝났는지 아는 표시. 탭을 열 때 이미 있던 줄은 탭의 `fade_in`에 맡기고,
/// 그 뒤에 생긴 줄·바뀐 내용만 움직인다.
#[derive(Clone)]
struct Live(Rc<Cell<bool>>);

impl Live {
    fn new() -> Self {
        let on = Rc::new(Cell::new(false));
        let after = on.clone();
        nsh_core::element::after_render(move || after.set(true));
        Self(on)
    }

    /// 첫 그림 뒤에 생긴 줄이면 떠오르는 움직임.
    fn rise(&self) -> Motion {
        appear(self.0.get())
    }

    /// 첫 그림 뒤에 바뀐 내용이면 살짝 떠오르며 보이는 움직임.
    fn fade(&self) -> Motion {
        if self.0.get() {
            motion().entering(fade_in())
        } else {
            motion()
        }
    }
}

/// `track`이 읽는 것이 바뀔 때마다(처음 한 번은 빼고) `f`를 부른다.
fn on_change(track: impl Fn() + 'static, f: impl Fn() + 'static) {
    let first = Cell::new(true);
    effect(move || {
        track();
        if !first.replace(false) {
            untracked(&f);
        }
    });
}

/// 목록의 키가 바뀌면(줄이 들어오거나 나가면) 그 그림에서 남은 줄이 미끄러지고 빠진 줄은 흐려진다.
/// 레이아웃 움직임은 같은 커밋 안의 명령이면 따르므로, 목록을 바꾼 뒤의 effect에서 불러도 된다.
fn slide_on_change<K: PartialEq + 'static>(keys: impl Fn() -> K + 'static) {
    let prev: RefCell<Option<K>> = RefCell::new(None);
    effect(move || {
        let k = keys();
        let mut p = prev.borrow_mut();
        if p.as_ref().is_some_and(|old| *old != k) {
            animate_list_change();
        }
        *p = Some(k);
    });
}

/// 목록의 첫 답이 왔는가(상태는 빈 답에도 `update`로 알린다). 탭을 열 때마다 다시 읽으므로, 비어 있으면 답을 기다리며 빈 안내를
/// 먼저 보이지 않는다. 답이 끝내 오지 않아도 4초 뒤에는 빈 안내로 넘어간다.
fn loaded_flag(has_items: bool, track: impl Fn() + 'static) -> Signal<bool> {
    let loaded = signal(has_items);
    on_change(track, move || loaded.set(true));
    drop(set_timeout(Duration::from_secs(4), move || {
        loaded.set(true)
    }));
    loaded
}

/// `value()`가 바뀔 때만 `make`로 다시 만든다(스냅숏이 바뀔 때마다 다시 그리지 않는다).
/// 처음 그림은 그대로 두고, 그 뒤에 바뀐 것은 `spec`으로 들어온다.
fn rebuild_on<T: Clone + PartialEq + Eq + Hash + 'static>(
    value: impl Fn() -> T + 'static,
    spec: MotionSpec,
    make: impl Fn(T) -> View + 'static,
) -> AnyElement {
    let first = Cell::new(true);
    each(
        move || vec![value()],
        |v: &T| v.clone(),
        move |v, _| {
            let m = if first.replace(false) {
                motion()
            } else {
                motion().entering(spec.clone())
            };
            make(v.get_untracked()).bind_motion(&m)
        },
    )
}

/// 첫 답을 기다리는 자리: 깜박이는 타일 `n`개.
fn skeletons(n: usize) -> View {
    (0..n).fold(view().flex_col().gap(px(10.)), |v, _| {
        v.child(skeleton(60.))
    })
}

// ---------- 작은 부품 ----------

/// 구역 하나: 머리(제목·설명) 아래에 줄들을 단다. 머리와 내용은 10px, 구역끼리는 32px 떨어진다.
fn block(head: View) -> View {
    view().flex_col().gap(px(10.)).child(head)
}

/// 제목 옆에 수 배지가 붙는 구역 머리.
fn head_with(title: &'static str, badge: View) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(section_head(title, None))
        .child(badge)
}

/// 고정폭 글꼴로 적은 코드 조각이 섞인 설명. `parts`는 글·코드·글·코드… 차례다.
fn code_note(parts: &[&str]) -> Text {
    parts
        .iter()
        .enumerate()
        .fold(txt(FS_SUB, FAINT, SharedString::default()), |t, (i, p)| {
            if i % 2 == 0 {
                t.child(text(p.to_string()))
            } else {
                t.child(text(p.to_string()).mono().text_color(rgb(MUTED)))
            }
        })
}

/// 코드 조각이 섞인 설명을 단 구역 머리.
fn code_head(title: &'static str, parts: &[&str]) -> View {
    view()
        .flex_col()
        .gap(px(3.))
        .child(txt(FS_BODY, TEXT, title).font_weight(W_SEMI))
        .child(code_note(parts))
}

/// 설치 명령 같은 코드 한 줄을 담은 작은 칩.
fn code_chip(code: &'static str) -> View {
    view()
        .flex_none()
        .px(px(6.))
        .py(px(2.))
        .rounded(rad(R_SM))
        .bg(rgb(RAISED))
        .border_1()
        .border_color(rgb(LINE))
        .child(txt(FS_XS, MUTED, code).code_inline(FS_XS))
}

/// 누르면 `code`를 클립보드에 담고 잠깐 "복사됨"으로 바뀌는 단추.
fn copy_btn(code: &'static str) -> View {
    let copied = signal(false);
    view().flex_none().child(
        when(copied, || {
            btn_sm("복사됨", Btn::Ghost).bind_motion(&motion().entering(swap_in()))
        })
        .otherwise(move || {
            btn_sm("복사", Btn::Ghost).on_press(move || {
                drop(set_clipboard_text(code));
                copied.set(true);
                drop(set_timeout(Duration::from_millis(1500), move || {
                    copied.set(false)
                }));
            })
        }),
    )
}

/// 누를 수 있는 타일: 올리면 면이 밝아지고 테두리가 또렷해지며, 누르면 한 번 더 밝아진다.
/// 키보드로 오면 고리가 보인다. 색은 120ms에 넘어간다.
fn press_tile() -> View {
    pressable(tile(), RAISED, HOVER)
        .hover(|x| x.border_color(rgb(LINE2)))
        .focus_visible(|x| x.ring(px(2.)).ring_color(rgba_of(ACCENT, 0.55)))
}

/// 켜고 끄는 설정 한 줄. 줄 어디를 눌러도 바뀐다. `sub`는 제목 아래 설명(바뀌는 글이어도 된다).
fn switch_row(
    title: &'static str,
    sub: Text,
    on: Signal<bool>,
    toggle: impl Fn(bool) + 'static,
) -> View {
    press_tile()
        .py(px(14.))
        .role(AccessibilityRole::Switch)
        .label(title)
        .accessibility_state(move || AccessibilityState {
            checked: Some(if on.get() {
                Checked::True
            } else {
                Checked::False
            }),
            ..Default::default()
        })
        .on_press(move || {
            let v = !on.get_untracked();
            on.set(v);
            toggle(v);
        })
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM))
                .child(sub),
        )
        .child(switch(move || on.get()))
}

/// 설명이 고정된 [`switch_row`].
fn switch_tile(
    title: &'static str,
    sub: &'static str,
    on: Signal<bool>,
    toggle: impl Fn(bool) + 'static,
) -> View {
    switch_row(title, txt(FS_SUB, FAINT, sub), on, toggle)
}

/// 단축키를 알려 주는 줄(누르는 동작 없음).
fn info_tile(title: &'static str, sub: &'static str, key: &'static str) -> View {
    tile()
        .py(px(14.))
        .child(tile_text(title, sub))
        .child(kbd(key))
}

/// 세로로 넘기는 설정 본문. 모든 탭이 같은 너비·여백을 쓰고, 좁은 화면(휴대폰)에서는 여백을 줄인다.
/// 마지막 구역이 창 끝에 붙지 않게 아래를 넉넉히 둔다.
fn scroll_body(id: &str, content: View) -> impl IntoElement {
    let pad = if compact() { SP_4 } else { SP_6 };
    // 외형 탭은 고를 때마다 셸이 다시 그려지므로, 보던 자리를 이어 간다.
    let sc = if id == "appearance" {
        super::appearance::keep_scroll(scroll())
    } else {
        scroll()
    };
    sc.test_id(id).flex_1().min_h(px(0.)).child(
        view().flex_row().child(
            content
                .flex_1()
                .min_w(px(0.))
                .max_w(px(SETTINGS_W))
                .px(px(pad))
                .pt(sp(SP_5))
                .pb(px(48.)),
        ),
    )
}

/// 좁은 화면(휴대폰)인가.
fn compact() -> bool {
    horizontal_size_class() == SizeClass::Compact
}

// ---------- 기능 ----------

/// 기능 탭: 두 묶음(Cursor Projects 풍, 다른 ADE에서 온 기능)의 깃발마다 스위치 한 줄.
/// 관리자가 아닌 연결(휴대폰)은 값만 보고 바꾸지 못한다.
fn features_page(s: AppState) -> impl IntoElement {
    use jc_proto::features::{self as reg, Group};
    let admin = untracked(|| s.is_admin());
    let mut intro = block(section_head(
        "하나씩 켜는 기능",
        Some(
            "모두 꺼진 채로 시작합니다. 필요한 것만 하나씩 켜세요. 값은 서버에 두므로 휴대폰과 데스크톱이 같이 씁니다."
                .into(),
        ),
    ));
    if !admin {
        intro = intro.child(empty_tile(
            "이 기기에서는 볼 수만 있습니다. 서버 머신의 앱에서 바꾸세요.",
        ));
    }
    let group = |g: Group| {
        let on_count = move || reg::in_group(g).filter(|f| s.feature(f.id)).count();
        reg::in_group(g).fold(
            block(head_with(g.title(), count_badge(on_count, || false))),
            |b, f| b.child(feature_row(s, f, admin)),
        )
    };
    let column = || {
        view()
            .flex_1()
            .flex_col()
            .min_w(px(0.))
            .gap(px(SECTION_GAP))
    };
    let cols = if compact() {
        view().flex_col().gap(px(SECTION_GAP))
    } else {
        view().flex_row().items_start().gap(px(28.))
    };
    scroll_body(
        "features",
        view().flex_col().gap(px(SECTION_GAP)).child(intro).child(
            cols.child(column().child(group(Group::Projects)))
                .child(column().child(group(Group::Ade))),
        ),
    )
}

/// 깃발 한 줄(`feature-<id>`). 스위치는 앱 상태의 깃발 값을 따라가므로 다른 기기가 바꿔도 맞춰진다.
fn feature_row(s: AppState, f: &'static jc_proto::features::Feature, admin: bool) -> View {
    let id = f.id;
    let on = signal(untracked(|| s.feature(id)));
    effect(move || {
        let v = s.feature(id);
        if on.get_untracked() != v {
            on.set(v);
        }
    });
    let row = if admin {
        switch_tile(f.name, f.desc, on, move |v| s.set_feature(id, v))
    } else {
        tile()
            .py(px(14.))
            .role(AccessibilityRole::Switch)
            .label(f.name)
            .accessibility_state(move || AccessibilityState {
                checked: Some(if on.get() {
                    Checked::True
                } else {
                    Checked::False
                }),
                disabled: true,
                ..Default::default()
            })
            .child(tile_text(f.name, f.desc))
            .child(view().opacity(0.5).child(switch(move || on.get())))
    };
    row.test_id(&format!("feature-{id}"))
}

// ---------- 일반 ----------

fn general_page(s: AppState) -> impl IntoElement {
    use prefs::StartScreen as S;
    let mut start = block(section_head(
        "앱을 열면 먼저 볼 화면",
        Some(keys(
            "자주 하는 일에 맞춰 고르세요. 어느 화면에서든 사이드바와 ⌘1~3으로 바로 옮겨 갑니다.",
        )),
    ));
    for (screen, title, sub, key) in [
        (
            S::Orchestrator,
            "오케스트레이터 대화",
            "일을 맡기는 일이 많을 때",
            Some("⌘1"),
        ),
        (
            S::Inbox,
            "확인 요청",
            "승인과 질문을 먼저 처리하고 싶을 때",
            Some("⌘2"),
        ),
        (
            S::Board,
            "보드",
            "전체 진행을 먼저 훑고 싶을 때",
            Some("⌘3"),
        ),
        (S::Last, "마지막으로 본 화면", "닫기 전 화면을 그대로", None),
    ] {
        start = start.child(start_row(s, screen, title, sub, key));
    }
    start = start.child(switch_tile(
        "기다리는 일이 있으면 확인 요청부터",
        "위 선택보다 먼저 적용합니다",
        s.inbox_first,
        |on| prefs::set_bool("inbox_first", on),
    ));

    let entry = block(section_head(
        "진입점과 알림",
        Some("보던 화면을 떠나지 않고 일을 맡기고, 봇이 기다리면 바로 알 수 있게 합니다.".into()),
    ))
    .child(info_tile(
        "빠른 입력",
        "어느 화면에서든 오케스트레이터에게 한마디로 일을 맡깁니다",
        "⌘J",
    ))
    .child(info_tile(
        "찾기와 명령",
        "화면 · 카드 · 프로젝트 · 명령을 이름으로 찾아 바로 엽니다",
        "⌘K",
    ))
    .child(switch_tile(
        "확인 요청 알림",
        "승인·질문이 생기거나 새 일이 들어오면 데스크톱 알림을 띄웁니다",
        s.notify_inbox,
        |on| prefs::set_bool("notify_inbox", on),
    ))
    .child(switch_tile(
        "완료 알림",
        "카드가 끝나면 알립니다",
        s.notify_done,
        |on| prefs::set_bool("notify_done", on),
    ))
    .child(switch_tile(
        "리뷰어와 리서처 쓰기",
        "카드 패널에서 \"+ 봇 부르기\"로 다른 봇을 대화에 부릅니다",
        s.extra_bots,
        prefs::save_extra_bots,
    ));

    let this_app = block(section_head(
        "이 앱",
        Some("판과 업데이트, 붙어 있는 백엔드, 문제를 보고할 때 붙일 로그입니다.".into()),
    ))
    .child(version_tile(s))
    .child(backend_tile(s))
    .child(logs_tile(s));

    let column = || {
        view()
            .flex_1()
            .flex_col()
            .min_w(px(0.))
            .gap(px(SECTION_GAP))
    };
    // 넓으면 두 단, 휴대폰처럼 좁으면 한 단으로 쌓는다(두 단이면 글이 150px 안에 눌린다).
    let cols = if compact() {
        view().flex_col().gap(px(SECTION_GAP))
    } else {
        view().flex_row().items_start().gap(px(28.))
    };
    scroll_body(
        "general",
        cols.child(column().child(start).child(when(
            move || crate::filetools::general_shown(s),
            move || crate::filetools::general_blocks(s),
        )))
        .child(column().child(entry).child(this_app)),
    )
}

/// 시작 화면 고르기 한 줄. 고르면 점이 커지며 나타나고 바탕에 옅은 강조색이 스민다.
///
/// 고른 표시는 위에 얹은 막(테두리·옅은 바탕)이라, 올렸을 때 밝아지는 면과 겹쳐도 사라지지 않는다.
fn start_row(
    s: AppState,
    screen: prefs::StartScreen,
    title: &'static str,
    sub: &'static str,
    key: Option<&'static str>,
) -> View {
    let on = move || s.start_screen.get() == screen;
    let mut row = press_tile()
        .relative()
        .test_id(&format!("start-{}", screen.key()))
        .role(AccessibilityRole::Radio)
        .label(format!("시작 화면 {title}"))
        .accessibility_state(move || AccessibilityState {
            checked: Some(if on() { Checked::True } else { Checked::False }),
            ..Default::default()
        })
        .on_press(move || s.set_start_screen(screen))
        .child(
            view()
                .absolute()
                .inset(px(-1.))
                .rounded(rad(R_LG))
                .bg(rgba_of(ACCENT, 0.08))
                .border_1()
                .border_color(rgba_of(ACCENT, 0.55))
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true)
                .opacity(move || if on() { 1f32 } else { 0. })
                .eased_ms(MS_STATE),
        )
        .child(radio(on))
        .child(tile_text(title, sub));
    if let Some(k) = key {
        row = row.child(kbd(k));
    }
    row
}

/// 판과 업데이트. 새 판이 있으면 설치 단추, 없으면 확인 단추(GPUI 사이드바 새 판 알림 + 메뉴).
fn version_tile(s: AppState) -> View {
    let live = Live::new();
    let live2 = live.clone();
    let available = move || s.update_available.with(|u| u.is_some());
    tile()
        .test_id("version")
        .border_color(move || {
            if available() {
                rgba_of(ACCENT, 0.4)
            } else {
                rgb(LINE)
            }
        })
        .eased_colors(MS_PANEL)
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    txt(
                        FS_BODY,
                        TEXT,
                        format!("jadecode {}", jc_proto::version::VERSION),
                    )
                    .font_weight(W_MEDIUM),
                )
                .child(rtxt(FS_SUB, FAINT, move || {
                    match s.update_available.get() {
                        Some(tag) => format!("새 판 {tag}"),
                        None => "업데이트가 있는지 서버에 물어봅니다".to_string(),
                    }
                })),
        )
        .child(btn_sm("정보", Btn::Ghost).on_press(move || s.about()))
        .child(
            when(available, move || {
                btn_busy(
                    move || {
                        if s.updating.get() {
                            "설치하는 중…".to_string()
                        } else {
                            "업데이트 설치".to_string()
                        }
                    },
                    Btn::Primary,
                    move || s.updating.get(),
                )
                .on_press(move || s.run_update())
                .bind_motion(&live.fade())
            })
            .otherwise(move || {
                btn_sm("업데이트 확인", Btn::Secondary)
                    .on_press(move || s.check_update())
                    .bind_motion(&live2.fade())
            }),
        )
}

/// 붙어 있는 백엔드와 연결 상태. 제목은 짧은 종류, 그 아래에 주소·경로를 고정폭 글꼴로 적는다.
/// 연결이 끊기면 알약과 테두리 색이 함께 넘어간다.
fn backend_tile(s: AppState) -> View {
    let connected = move || s.connected.get();
    tile()
        .test_id("backend")
        .border_color(move || {
            if connected() {
                rgb(LINE)
            } else {
                rgba_of(RED, 0.35)
            }
        })
        .eased_colors(MS_STATE)
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    rtxt(FS_BODY, TEXT, move || {
                        s.backend.with(|b| {
                            if b.embedded {
                                "로컬 백엔드"
                            } else if b.paired {
                                "짝지은 서버"
                            } else {
                                "서버 연결"
                            }
                            .to_string()
                        })
                    })
                    .font_weight(W_MEDIUM),
                )
                .child(
                    rtxt(FS_XS, FAINT, move || {
                        // 이름표는 "종류 · 주소" 꼴이다. 종류는 제목이 말하므로 주소만 남긴다.
                        s.backend.with(|b| match b.label.split_once(" · ") {
                            Some((_, addr)) => addr.to_string(),
                            None => b.label.clone(),
                        })
                    })
                    .code_inline(FS_XS)
                    .truncate(),
                )
                .child(rtxt(FS_SUB, FAINT, move || {
                    if s.backend.with(|b| b.embedded) {
                        "앱 안에서 띄운 로컬 백엔드입니다. 앱을 닫으면 함께 멈춥니다".to_string()
                    } else if s.backend.with(|b| b.paired) {
                        "짝지은 서버에 붙어 있습니다. 짝을 끊으면 이 기기의 토큰을 지웁니다"
                            .to_string()
                    } else {
                        "따로 떠 있는 서버에 붙어 있습니다".to_string()
                    }
                })),
        )
        .child(pill_dyn(
            move || {
                if connected() {
                    "연결됨".to_string()
                } else {
                    "연결 끊김".to_string()
                }
            },
            move || if connected() { Tone::Done } else { Tone::Err },
        ))
        .child(when(
            move || s.backend.with(|b| b.paired),
            || {
                btn_sm("짝 끊기", Btn::Secondary)
                    .test_id("forget-pairing")
                    .on_press(crate::mobile::forget)
            },
        ))
}

/// 로그 폴더 열기.
fn logs_tile(s: AppState) -> View {
    let path = log_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_else(|| "이 기기에서는 로그를 시스템 로그로만 남깁니다".to_string());
    tile()
        .test_id("logs")
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(txt(FS_BODY, TEXT, "로그 폴더").font_weight(W_MEDIUM))
                .child(txt(FS_XS, FAINT, path).code_inline(FS_XS).truncate()),
        )
        .child(btn_sm("로그 폴더 열기", Btn::Secondary).on_press(move || s.open_logs()))
}

// ---------- 에이전트·봇 ----------

/// 에이전트 한 줄(`each`가 비교할 수 있게 옮겨 담는다).
#[derive(Clone, PartialEq)]
struct AgentRow {
    name: String,
    installed: bool,
    version: String,
    detail: String,
}

impl From<&AgentInfo> for AgentRow {
    fn from(a: &AgentInfo) -> Self {
        Self {
            name: a.name.clone(),
            installed: a.installed,
            version: a.version.clone(),
            detail: a.detail.clone(),
        }
    }
}

/// 봇 한 줄.
#[derive(Clone, PartialEq)]
struct BotRow {
    name: String,
    agent: String,
    model: String,
}

impl From<&BotInfo> for BotRow {
    fn from(b: &BotInfo) -> Self {
        Self {
            name: b.name.clone(),
            agent: b.agent.clone(),
            model: b.model.clone(),
        }
    }
}

/// 실행 중인 봇 한 줄(카드 제목까지 찾아 둔다).
#[derive(Clone, PartialEq)]
struct InstRow {
    id: String,
    title: String,
    bot: String,
    agent: String,
    state: String,
    turns: u64,
    card: Option<String>,
}

fn inst_rows(snap: &BoardSnapshot) -> Vec<InstRow> {
    snap.instances
        .iter()
        .map(|i| InstRow {
            id: i.id.clone(),
            title: i
                .card
                .as_ref()
                .and_then(|c| snap.card_by_path(c))
                .map(|c| c.title.clone())
                .unwrap_or_else(|| format!("{} 오케스트레이터", i.project)),
            bot: i.bot.clone(),
            agent: i.agent.clone(),
            state: i.state.clone(),
            turns: i.turns,
            card: i.card.clone(),
        })
        .collect()
}

fn agents_page(s: AppState) -> impl IntoElement {
    // 스냅숏이 바뀔 때마다가 아니라 실행 중인 봇이 바뀔 때만 줄을 고친다.
    let running = computed(move || s.snap.with(|x| inst_rows(x)));
    let col = view()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(
            block(section_head(
                "에이전트",
                Some("봇이 일할 때 쓰는 코딩 에이전트입니다. 설치된 것만 고를 수 있습니다.".into()),
            ))
            .child(agent_list(s))
            .child(agent_choice(s)),
        )
        .child(
            block(code_head(
                "봇",
                &[
                    "봇마다 맡는 일과 쓰는 에이전트·모델입니다. ",
                    ".jadecode/bots.toml",
                    "에서 바꿉니다.",
                ],
            ))
            .child(bot_list(s)),
        )
        .child(
            block(head_with(
                "실행 중인 봇",
                count_badge(move || running.with(|r| r.len()), || false),
            ))
            .child(instances(s, running)),
        )
        // 실행 프로필 · 자동 승인 · 준비·실행 스크립트(깃발이 켜져 있을 때만).
        .child(when(
            move || crate::agentops::settings_shown(s),
            move || crate::agentops::settings_blocks(s),
        ))
        // 봇마다 기억 파일 보기·고치기(bot_memory 깃발).
        .child(when(
            move || s.feature(jc_proto::features::ids::BOT_MEMORY),
            move || crate::filetools::memory_block(s),
        ));
    scroll_body("agents", col)
}

/// 설치되지 않은 에이전트를 까는 명령(알려진 것만).
fn install_cmd(name: &str) -> Option<&'static str> {
    match name {
        "claude" => Some("npm i -g @anthropic-ai/claude-code"),
        "opencode" => Some("npm i -g opencode-ai"),
        _ => None,
    }
}

fn agent_list(s: AppState) -> View {
    let live = Live::new();
    let loaded = loaded_flag(!s.agents.with_untracked(|a| a.is_empty()), move || {
        s.agents.with(|_| ())
    });
    let empty = move || s.agents.with(|a| a.is_empty());
    slide_on_change(move || {
        s.agents.with(|a| {
            a.iter()
                .map(|x| (x.name.clone(), x.installed))
                .collect::<Vec<_>>()
        })
    });
    view()
        .flex_col()
        .gap(px(10.))
        .child(when(
            move || empty() && !loaded.get(),
            || skeletons(2).child(loading("확인하는 중…")),
        ))
        .child(when(
            move || empty() && loaded.get(),
            || {
                empty_tile("에이전트를 찾지 못했습니다. 탭을 다시 열면 다시 확인합니다.")
                    .bind_motion(&motion().entering(fade_in()))
            },
        ))
        .child(each(
            move || {
                s.agents
                    .with(|a| a.iter().map(AgentRow::from).collect::<Vec<_>>())
            },
            // 설치 여부가 바뀌면 줄을 새로 만든다(모양이 통째로 다르다).
            |a: &AgentRow| (a.name.clone(), a.installed),
            move |item, _| agent_tile(item.get_untracked()).bind_motion(&live.rise()),
        ))
}

/// 에이전트 한 줄. 설치되지 않은 것은 흐리게, 알려진 것은 설치 명령과 복사 단추를 보인다.
fn agent_tile(a: AgentRow) -> View {
    let mut info = view().flex_1().flex_col().min_w(px(0.)).gap(px(4.)).child(
        txt(
            FS_BODY,
            if a.installed { TEXT } else { MUTED },
            format::agent_label(&a.name),
        )
        .font_weight(W_MEDIUM),
    );
    info = if a.installed {
        info.child(txt(FS_SUB, FAINT, format!("{} {}", a.version, a.detail)).truncate())
    } else if let Some(cmd) = install_cmd(&a.name) {
        info.child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(sp(SP_2))
                .child(code_chip(cmd))
                .child(copy_btn(cmd)),
        )
    } else {
        info.child(txt(FS_SUB, FAINT, "설치되지 않았습니다"))
    };
    tile()
        .test_id(&format!("agent:{}", a.name))
        .opacity(if a.installed { 1. } else { 0.8 })
        .child(info)
        .child(if a.installed {
            pill("설치됨", Tone::Done)
        } else {
            pill("설치되지 않음", Tone::Idle)
        })
}

/// 새 카드·워커에 쓸 에이전트(GPUI 새 카드 모달의 고르기와 같은 값). 설치된 것이 둘 이상일 때만.
/// 설치된 목록이 바뀔 때만 다시 만든다.
fn agent_choice(s: AppState) -> AnyElement {
    let live = Live::new();
    each(
        move || {
            let names: Vec<String> = s.agents.with(|a| {
                a.iter()
                    .filter(|x| x.installed)
                    .map(|x| x.name.clone())
                    .collect()
            });
            if names.len() < 2 { vec![] } else { vec![names] }
        },
        |n: &Vec<String>| n.clone(),
        move |names, _| choice_tile(s, names.get_untracked()).bind_motion(&live.fade()),
    )
}

fn choice_tile(s: AppState, names: Vec<String>) -> View {
    let mut picker = seg().child(
        seg_item("기본", move || s.agent_choice.with(|c| c.is_none()))
            .test_id("agent-choice:")
            .on_press(move || s.agent_choice.set(None)),
    );
    for name in names {
        let (n1, n2) = (name.clone(), name.clone());
        picker = picker.child(
            seg_item(format::agent_label(&name), move || {
                s.agent_choice.with(|c| c.as_deref() == Some(&n1))
            })
            .test_id(&format!("agent-choice:{name}"))
            .on_press(move || s.agent_choice.set(Some(n2.clone()))),
        );
    }
    tile()
        .flex_wrap()
        .child(tile_text(
            "새 일에 쓸 에이전트",
            "설치된 것 중에서 고릅니다",
        ))
        .child(picker)
}

/// 봇 얼굴을 봇 색이 옅게 깔린 둥근 칸에 담는다(설정 목록의 줄 머리).
fn bot_slot(look: &vm::BotLook, mood: vm::Mood) -> View {
    view()
        .flex_none()
        .w(px(40.))
        .h(px(40.))
        .rounded(px(10.))
        .items_center()
        .justify_center()
        .bg(rgba_of(look.color, 0.12))
        .child(avatar_mood(look, mood, 28.))
}

fn bot_list(s: AppState) -> View {
    let live = Live::new();
    slide_on_change(move || {
        s.bots
            .with(|b| b.iter().map(|x| x.name.clone()).collect::<Vec<_>>())
    });
    view().flex_col().gap(px(10.)).child(each(
        move || {
            s.bots
                .with(|b| b.iter().map(BotRow::from).collect::<Vec<_>>())
        },
        |b: &BotRow| b.name.clone(),
        move |item, _| {
            let name = item.with_untracked(|b| b.name.clone());
            let look = vm::bot_look(&name);
            tile()
                .test_id(&format!("bot:{name}"))
                .bind_motion(&live.rise())
                .child(bot_slot(&look, vm::Mood::Talk))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(txt(FS_BODY, TEXT, look.name.clone()).font_weight(W_MEDIUM))
                        .child(rtxt(FS_SUB, FAINT, move || {
                            item.with(|b| {
                                format!(
                                    "{}{}",
                                    format::agent_label(&b.agent),
                                    if b.model.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · {}", b.model)
                                    }
                                )
                            })
                        })),
                )
        },
    ))
}

/// 실행 중인 봇: 카드 열기와 멈추기. 줄은 살아 있고 상태·턴 수 글만 바뀐다.
fn instances(s: AppState, running: Memo<Vec<InstRow>>) -> View {
    let live = Live::new();
    let live2 = live.clone();
    slide_on_change(move || running.with(|r| r.iter().map(|i| i.id.clone()).collect::<Vec<_>>()));
    view()
        .flex_col()
        .gap(px(10.))
        .child(when(
            move || running.with(|r| r.is_empty()),
            move || empty_tile("지금 일하는 봇이 없습니다.").bind_motion(&live2.fade()),
        ))
        .child(each(
            move || running.get(),
            |i: &InstRow| i.id.clone(),
            move |item, _| inst_row(s, item).bind_motion(&live.rise()),
        ))
}

fn inst_row(s: AppState, item: ReadSignal<InstRow>) -> View {
    let first = item.get_untracked();
    let look = vm::bot_look(&first.bot);
    let face = look.clone();
    let mut row = tile()
        .test_id(&format!("inst:{}", first.id))
        // 표정은 상태가 바뀔 때만 갈아 끼운다(턴 수가 늘 때마다 다시 그리지 않는다).
        .child(rebuild_on(
            move || item.with(|i| vm::mood_of("", false, Some(&i.state))),
            swap_in(),
            move |mood| bot_slot(&face, mood),
        ))
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    rtxt(FS_BODY, TEXT, move || item.with(|i| i.title.clone()))
                        .font_weight(W_MEDIUM)
                        .truncate(),
                )
                .child(rtxt(FS_SUB, FAINT, move || {
                    item.with(|i| {
                        format!(
                            "{} · {} · {} · {}턴",
                            look.name,
                            format::agent_label(&i.agent),
                            format::status_label(&i.state),
                            i.turns
                        )
                    })
                })),
        );
    if let Some(c) = first.card {
        row = row.child(btn_sm("열기", Btn::Secondary).on_press(move || s.open_card(c.clone())));
    }
    let id = first.id;
    row.child(confirm_btn("멈추기", "정말 멈추기", move || {
        s.send(Action::StopInstance(id.clone()))
    }))
}

// ---------- 연결 ----------

/// 연결 양식의 입력칸 하나. 리눅스·윈도우에서는 조합 중인 음절이 `on_change`에 오지 않으므로
/// 따로 들고 있다가 저장할 때 함께 읽는다.
#[derive(Clone, Copy)]
struct Field {
    draft: Signal<String>,
    composing: Signal<String>,
    el: ElementRef,
}

impl Field {
    fn new() -> Self {
        Self {
            draft: signal(String::new()),
            composing: signal(String::new()),
            el: element_ref(),
        }
    }

    /// 적힌 글(조합 중인 음절까지).
    fn text(&self) -> String {
        let mut t = self.draft.get_untracked();
        t.push_str(&self.composing.get_untracked());
        t
    }

    /// 무언가 적혀 있는가(구독하며 읽는다).
    fn filled(&self) -> bool {
        !self.draft.with(|t| t.trim().is_empty()) || !self.composing.with(|t| t.is_empty())
    }

    fn clear(&self) {
        batch(|| {
            self.draft.set(String::new());
            self.composing.set(String::new());
        });
        self.el.commit_composition();
    }

    /// 입력칸(공통 모양 [`input_box`]: 올리면 테두리, 잡히면 강조색 고리가 스며든다).
    /// Enter는 `on_enter`(다음 칸으로, 마지막 칸이면 저장), Esc는 포커스를 놓고 `on_escape`.
    fn input(
        self,
        id: &str,
        placeholder: &str,
        masked: bool,
        on_enter: impl Fn() + 'static,
        on_escape: impl Fn() + 'static,
    ) -> Input {
        let Field {
            draft,
            composing,
            el,
        } = self;
        input_box(
            nsh_base::input()
                .element_ref(&el)
                .test_id(id)
                .label(placeholder.to_string())
                .placeholder(placeholder.to_string())
                .masked(masked)
                .auto_capitalize(AutoCapitalize::None)
                .auto_correct(false)
                .value(draft)
                .submit_behavior(SubmitBehavior::Submit)
                .return_key_type(if masked {
                    ReturnKeyType::Next
                } else {
                    ReturnKeyType::Default
                })
                .on_change(move |t: &str| draft.set(t.to_string()))
                .on_composition_change(move |c: &Composition| {
                    composing.set(if c.composing {
                        c.text.clone()
                    } else {
                        String::new()
                    })
                })
                .on_submit(move |_: &str| on_enter())
                .on_key_press(move |k: &str| {
                    if k == "Escape" {
                        el.blur();
                        on_escape();
                    }
                }),
        )
        .flex_1()
    }
}

/// Slack 양식의 세 칸. 설정 화면에 한 번만 만들어 탭을 오가도 적던 것이 남는다.
#[derive(Clone, Copy)]
struct SlackForm {
    token: Field,
    team: Field,
    channel: Field,
}

impl SlackForm {
    fn new() -> Self {
        Self {
            token: Field::new(),
            team: Field::new(),
            channel: Field::new(),
        }
    }
}

/// 커넥터 한 줄(`each`가 비교할 수 있게 옮겨 담는다).
#[derive(Clone, PartialEq)]
struct ConnRow {
    name: String,
    project: String,
    preset: String,
    enabled: bool,
    can_reply: bool,
    status: Option<(bool, String)>,
}

impl From<&ConnectorInfo> for ConnRow {
    fn from(c: &ConnectorInfo) -> Self {
        Self {
            name: c.name.clone(),
            project: c.project.clone(),
            preset: c.preset.clone(),
            enabled: c.enabled,
            can_reply: c.can_reply,
            status: c.status.clone(),
        }
    }
}

fn connectors_page(s: AppState, form: SlackForm) -> impl IntoElement {
    let col = view()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(
            block(code_head(
                "연결된 출처",
                &[
                    "MCP 서버로 바깥 출처를 연결합니다. 새 메시지는 보드의 들어온 일 열에 쌓이고, 사람이 승인한 회신만 다시 보냅니다. 토큰은 이 컴퓨터의 ",
                    ".jadecode/connectors.toml",
                    "(권한 0600)에만 저장합니다.",
                ],
            ))
            .child(connector_list(s)),
        )
        .child(block(section_head("Slack 채널 연결", None)).child(slack_form(s, form)))
        .child(code_head(
            "다른 MCP 서버",
            &[
                "이메일·Linear·Notion 같은 다른 출처는 ",
                ".jadecode/connectors.toml",
                "에 ",
                "preset = \"custom\"",
                "으로 command·args·fetch(도구 이름과 필드 경로)를 적으면 같은 방식으로 수집합니다. 형식은 ",
                "docs/implementation.md",
                "에 있습니다.",
            ],
        ));
    scroll_body("connectors", col)
}

fn connector_list(s: AppState) -> View {
    let live = Live::new();
    // 동기화·시험 중인 줄("이름:동작"). 목록 답이 오면(동작이 끝나면) 비운다.
    let busy: Signal<Vec<String>> = signal(vec![]);
    let track = move || s.connectors.with(|_| ());
    on_change(track, move || busy.set(vec![]));
    let loaded = loaded_flag(!s.connectors.with_untracked(|v| v.is_empty()), track);
    let empty = move || s.connectors.with(|v| v.is_empty());
    slide_on_change(move || {
        s.connectors
            .with(|v| v.iter().map(|c| c.name.clone()).collect::<Vec<_>>())
    });
    view()
        .flex_col()
        .gap(px(10.))
        .child(when(move || empty() && !loaded.get(), || skeletons(2)))
        .child(when(
            move || empty() && loaded.get(),
            || {
                empty_tile("아직 연결이 없습니다. 아래에서 Slack 채널을 연결하세요.")
                    .bind_motion(&motion().entering(fade_in()))
            },
        ))
        .child(each(
            move || {
                s.connectors
                    .with(|v| v.iter().map(ConnRow::from).collect::<Vec<_>>())
            },
            |c: &ConnRow| c.name.clone(),
            move |item, _| connector_row(s, item, busy).bind_motion(&live.rise()),
        ))
}

/// 커넥터 한 줄. 줄은 살아 있고 상태 알약·설명 색이 부드럽게 넘어간다.
fn connector_row(s: AppState, item: ReadSignal<ConnRow>, busy: Signal<Vec<String>>) -> View {
    let name = item.with_untracked(|c| c.name.clone());
    let tone = move || {
        item.with(|c| match (&c.status, c.enabled) {
            (_, false) | (None, _) => Tone::Idle,
            (Some((true, _)), _) => Tone::Done,
            (Some((false, _)), _) => Tone::Err,
        })
    };
    let state = move || {
        item.with(|c| match (&c.status, c.enabled) {
            (_, false) => "꺼짐",
            (Some((true, _)), _) => "정상",
            (Some((false, _)), _) => "오류",
            (None, _) => "대기",
        })
        .to_string()
    };
    let failed = move || item.with(|c| matches!(c.status, Some((false, _))));
    // 동작 하나를 맡은 단추: 누르면 끝날 때까지 고리가 돌고 다시 누를 수 없다.
    let op_btn =
        |op: &'static str, idle: &'static str, doing: &'static str, kind: Btn, act: Action| {
            let key = format!("{name}:{op}");
            let k1 = key.clone();
            let pending = move || busy.with(|b| b.contains(&k1));
            let p2 = pending.clone();
            btn_busy(
                move || if p2() { doing } else { idle }.to_string(),
                kind,
                pending,
            )
            .on_press(move || {
                let key = key.clone();
                busy.update(|b| b.push(key));
                s.send(act.clone());
                s.send(Action::LoadConnectors);
            })
        };
    let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
    view()
        .test_id(&format!("conn:{name}"))
        .flex_col()
        .gap(sp(SP_2))
        .px(sp(SP_4))
        .py(px(14.))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(move || {
            if failed() {
                rgba_of(RED, 0.3)
            } else {
                rgb(LINE)
            }
        })
        .eased_colors(MS_STATE)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .child(txt(FS_BODY, TEXT, name.clone()).font_weight(W_MEDIUM))
                .child(pill_dyn(state, tone))
                .child(
                    rtxt(FS_SUB, FAINT, move || {
                        item.with(|c| {
                            format!(
                                "{} · {}{}",
                                c.preset,
                                c.project,
                                if c.can_reply { " · 회신 가능" } else { "" }
                            )
                        })
                    })
                    .truncate(),
                )
                .child(view().flex_1())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(sp(SP_2))
                        .child(op_btn(
                            "sync",
                            "동기화",
                            "동기화하는 중…",
                            Btn::Secondary,
                            Action::SyncConnectors(Some(n1)),
                        ))
                        .child(op_btn(
                            "test",
                            "시험",
                            "시험하는 중…",
                            Btn::Ghost,
                            Action::TestConnector(n2),
                        ))
                        .child(confirm_btn("지우기", "정말 지우기", move || {
                            s.send(Action::RemoveConnector(n3.clone()));
                            s.send(Action::LoadConnectors);
                        })),
                ),
        )
        .child(
            text(move || {
                item.with(|c| match &c.status {
                    Some((_, t)) => t.clone(),
                    None => "아직 동기화하지 않았습니다".to_string(),
                })
            })
            .text_size(fs(FS_SUB))
            .text_color(move || if failed() { rgb(RED_SOFT) } else { rgb(MUTED) })
            .eased_colors(MS_STATE),
        )
}

/// 입력칸 위에 작은 이름표를 단다(적은 뒤에도 어느 칸인지 보인다).
fn labeled(label: &'static str, input: Input) -> View {
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(sp(SP_1))
        .child(txt(FS_XS, FAINT, label))
        .child(view().flex_row().child(input))
}

/// Slack 채널 연결 양식. 토큰 → 워크스페이스 → 채널 순서로 Enter가 다음 칸으로 옮기고,
/// 마지막 칸의 Enter는 저장한다. 저장하면 토큰 칸만 비운다(GPUI와 같다).
fn slack_form(s: AppState, form: SlackForm) -> View {
    let SlackForm {
        token,
        team,
        channel,
    } = form;
    // 저장하고 첫 동기화가 끝날 때(목록 답이 올 때)까지 단추에 고리가 돈다.
    let saving = signal(false);
    on_change(move || s.connectors.with(|_| ()), move || saving.set(false));
    let save = move || {
        if s.save_slack(&token.text(), &team.text(), &channel.text()) {
            token.clear();
            saving.set(true);
        }
    };
    // 꼭 필요한 칸(토큰·채널)이 차야 단추가 또렷해진다. 비었을 때 눌러도 무엇이 빠졌는지 알린다.
    let ready = move || saving.get() || (token.filled() && channel.filled());
    let projects = rebuild_on(
        move || {
            s.snap.with(|x| {
                x.projects
                    .iter()
                    .map(|p| (p.slug.clone(), crate::state::project_label(x, &p.slug)))
                    .collect::<Vec<_>>()
            })
        },
        fade_in(),
        move |list| {
            let mut picker = seg().flex_wrap();
            for (slug, label) in list {
                let (s1, s2) = (slug.clone(), slug.clone());
                picker = picker.child(
                    seg_item(label, move || s.conn_target().as_deref() == Some(&s1))
                        .test_id(&format!("conn-proj:{slug}"))
                        .on_press(move || s.conn_project.set(Some(s2.clone()))),
                );
            }
            picker
        },
    );
    let step = |n: &'static str, t: &'static str| {
        view()
            .flex_row()
            .items_start()
            .gap(sp(SP_2))
            .child(txt(FS_SUB, MUTED, n).font_weight(W_SEMI))
            .child(txt(FS_SUB, FAINT, t).flex_1().min_w(px(0.)))
    };
    let ids = if compact() {
        view().flex_col().gap(sp(SP_3))
    } else {
        view().flex_row().gap(sp(SP_2))
    };
    view()
        .flex_col()
        .gap(px(14.))
        .p(sp(SP_4))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(
            view()
                .flex_col()
                .gap(sp(SP_1))
                .child(step(
                    "1",
                    "Slack 앱을 만들고 봇 권한 channels:history, chat:write, users:read를 줍니다.",
                ))
                .child(step("2", "연결할 채널에 봇을 초대합니다."))
                .child(step(
                    "3",
                    "이 컴퓨터에 Node.js(npx)가 설치되어 있어야 합니다.",
                )),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .child(txt(FS_XS, FAINT, "보낼 프로젝트"))
                .child(projects),
        )
        .child(labeled(
            "봇 토큰",
            token.input(
                "conn-token",
                "봇 토큰 (xoxb-…)",
                true,
                move || team.el.focus(),
                || {},
            ),
        ))
        .child(
            ids.child(labeled(
                "워크스페이스 ID",
                team.input(
                    "conn-team",
                    "워크스페이스 ID (T…)",
                    false,
                    move || channel.el.focus(),
                    || {},
                ),
            ))
            .child(labeled(
                "채널 ID",
                channel.input("conn-channel", "채널 ID (C…)", false, save, || {}),
            )),
        )
        .child(
            view().flex_row().child(
                view()
                    .flex_none()
                    .opacity(move || if ready() { 1f32 } else { 0.5 })
                    .eased_ms(MS_STATE)
                    .child(
                        btn_busy(
                            move || {
                                if saving.get() {
                                    "연결하는 중…".to_string()
                                } else {
                                    "저장하고 연결".to_string()
                                }
                            },
                            Btn::Primary,
                            move || saving.get(),
                        )
                        .on_press(save),
                    ),
            ),
        )
}

// ---------- 기기 ----------

fn devices_page(s: AppState) -> impl IntoElement {
    let active = move || s.devices.with(|d| d.iter().filter(|x| !x.revoked).count());
    let col = view()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(
            block(section_head(
                "휴대폰 연결",
                Some("휴대폰 앱으로 QR을 찍으면 이 서버에 붙습니다. 코드는 한 번만 쓸 수 있고 5분 뒤에 사라집니다. 짝지은 휴대폰은 보드를 보고 일을 맡길 수 있지만, 설정과 커넥터는 바꾸지 못합니다.".into()),
            ))
            .child(when(
                move || s.backend.with(|b| b.embedded),
                move || phone_listen_tile(s),
            ))
            .child(pairing_tile(s)),
        )
        .child(
            block(head_with("짝지은 기기", count_badge(active, || false)))
                .child(device_list(s)),
        );
    scroll_body("devices", col)
}

/// 앱 안 로컬 백엔드가 휴대폰을 받을지(다음에 앱을 열 때 적용). 바꾸면 아래 설명이 잠깐
/// 강조색으로 빛났다가 돌아온다(토스트 대신 그 자리에서 알린다).
fn phone_listen_tile(s: AppState) -> View {
    let on = signal(prefs::phone_listen().is_some());
    let flash = signal(false);
    let note = text(move || phone_listen_note(on.get(), s.backend.with(|b| b.listening.clone())))
        .text_size(fs(FS_SUB))
        .text_color(move || {
            if flash.get() {
                rgb(ACCENT_SOFT)
            } else {
                rgb(FAINT)
            }
        })
        .eased_colors(MS_PANEL)
        .test_id("phone-listen-note");
    switch_row("휴대폰 접속 허용", note, on, move |v| {
        prefs::set_phone_listen(v.then_some(prefs::PHONE_LISTEN_DEFAULT));
        flash.set(true);
        drop(set_timeout(Duration::from_millis(1200), move || {
            flash.set(false)
        }));
    })
    .test_id("phone-listen")
}

/// 휴대폰 접속 스위치 아래 설명: 저장한 설정(`on`)과 지금 실제로 연 주소(`listening`)를 함께 본다.
fn phone_listen_note(on: bool, listening: Option<String>) -> String {
    match (on, listening) {
        (true, Some(a)) => format!(
            "지금 {a}에서 휴대폰을 받고 있습니다. 짝짓지 않은 연결은 짝짓기만 할 수 있습니다"
        ),
        (true, None) => format!(
            "앱을 다시 열면 로컬 백엔드를 {}에서도 엽니다. 짝짓지 않은 연결은 짝짓기만 할 수 있습니다",
            prefs::phone_listen().unwrap_or_else(|| prefs::PHONE_LISTEN_DEFAULT.into())
        ),
        (false, Some(a)) => {
            format!("지금은 {a}에서 받고 있습니다. 앱을 다시 열면 이 컴퓨터 안에서만 엽니다")
        }
        (false, None) => "꺼져 있으면 로컬 백엔드는 이 컴퓨터 안에서만 열립니다".to_string(),
    }
}

/// 짝짓기 타일. 코드가 없으면 "QR 만들기" 한 줄, 있으면 같은 타일이 자라 QR을 보인다.
/// 열고 닫힐 때 타일 크기와 아래 목록의 자리가 부드럽게 옮겨 간다.
fn pairing_tile(s: AppState) -> View {
    let open = move || s.pairing.with(|p| p.is_some());
    let prev = Cell::new(None::<bool>);
    effect(move || {
        let o = open();
        if prev.replace(Some(o)).is_some_and(|p| p != o) {
            animate_panel_change();
        }
    });
    let live = Live::new();
    let live2 = live.clone();
    view()
        .flex_col()
        .p(sp(SP_4))
        .rounded(rad(R_LG))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(
            when(open, move || pair_panel(s).bind_motion(&live.fade()))
                .otherwise(move || pair_idle(s).bind_motion(&live2.fade())),
        )
}

/// 새 짝짓기 코드를 달라고 한다.
fn create_pairing(s: AppState) {
    s.send(Action::CreatePairing {
        label: "휴대폰".into(),
    })
}

/// 코드가 없을 때의 짝짓기 줄.
fn pair_idle(s: AppState) -> View {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(14.))
        .child(
            view()
                .flex_none()
                .w(px(56.))
                .h(px(56.))
                .rounded(rad(R_LG))
                .items_center()
                .justify_center()
                .bg(rgb(RAISED))
                .border_1()
                .border_color(rgb(LINE2))
                .child(icon(Icon::Phone, 24., MUTED)),
        )
        .child(tile_text(
            "휴대폰 짝짓기",
            "5분 동안 쓸 수 있는 QR을 만듭니다",
        ))
        .child(
            btn("QR 만들기", Btn::Primary)
                .test_id("pair-create")
                .on_press(move || create_pairing(s)),
        )
}

/// 짝짓기 코드를 QR로 보인다. 남은 시간은 15초마다 다시 세고, 만료되면 QR이 흐려지며
/// "만료됨"이 얹히고 "새 코드"가 주 단추가 된다. 새 코드가 오면 QR이 살짝 떠오르며 바뀐다.
fn pair_panel(s: AppState) -> View {
    let now = signal(now_ms());
    drop(set_interval(Duration::from_secs(15), move || {
        now.set(now_ms())
    }));
    on_change(move || s.pairing.with(|_| ()), move || now.set(now_ms()));
    let left = move || {
        let t = now.get();
        s.pairing
            .with(|p| p.as_ref().map_or(0, |p| p.expires_ms.saturating_sub(t)))
    };
    let expired = move || left() == 0;
    let field = move |f: fn(&jc_client_core::board::PairingOffer) -> String| {
        move || s.pairing.with(|p| p.as_ref().map(f).unwrap_or_default())
    };
    let qr = view()
        .flex_none()
        .relative()
        .child(
            view()
                .p(sp(SP_2))
                .rounded(rad(R_MD))
                .bg(rgb(WHITE))
                .opacity(move || if expired() { 0.2f32 } else { 1. })
                .eased_ms(MS_PANEL)
                .child(rebuild_on(field(|p| p.uri.clone()), fade_in(), |uri| {
                    match crate::qr::svg_markup(&uri) {
                        Some(m) => view().child(
                            svg(nsh_core::element::ImageSrc::svg_markup(&m))
                                .test_id("pair-qr")
                                .label("짝짓기 QR")
                                .w(px(200.))
                                .h(px(200.)),
                        ),
                        None => view()
                            .w(px(200.))
                            .h(px(200.))
                            .items_center()
                            .justify_center()
                            .child(txt(FS_SM, FAINT, "QR을 그리지 못했습니다")),
                    }
                })),
        )
        .child(when(expired, || {
            view()
                .absolute()
                .inset(px(0.))
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .bind_motion(&motion().entering(fade_in()))
                .child(pill("만료됨", Tone::Err))
        }));
    let info = view()
        .flex_1()
        .flex_col()
        .min_w(px(220.))
        .gap(sp(SP_2))
        .child(txt(FS_XS, FAINT, "코드"))
        .child(
            text(field(|p| p.display.clone()))
                .text_size(fs(22.))
                .text_color(rgb(TEXT))
                .code_inline(22.)
                .font_weight(W_SEMI)
                .test_id("pair-code"),
        )
        .child(
            text(move || match left() {
                0 => "만료되었습니다. 새 코드를 만드세요".to_string(),
                ms => format!("{}분 안에 쓰세요", ms.div_ceil(60_000)),
            })
            .text_size(fs(FS_SUB))
            .text_color(move || if expired() { rgb(AMBER_SOFT) } else { rgb(MUTED) })
            .eased_colors(MS_STATE),
        )
        .child(
            text(field(|p| p.uri.clone()))
                .text_size(fs(FS_XS))
                .text_color(rgb(FAINT))
                .code_inline(FS_XS)
                .test_id("pair-uri"),
        )
        .child(when(
            move || s.pairing.with(|p| p.as_ref().is_some_and(|p| p.listening.is_none())),
            move || {
                let how = if s.backend.with_untracked(|b| b.embedded) {
                    "이 서버는 이 컴퓨터 안에서만 열려 있어서 휴대폰이 닿지 않습니다. 위에서 휴대폰 접속을 켜고 앱을 다시 여세요."
                } else {
                    "이 서버는 이 컴퓨터 안에서만 열려 있어서 휴대폰이 닿지 않습니다. jadecode server --port 7810 --host 0.0.0.0 으로 띄우세요."
                };
                view()
                    .flex_row()
                    .items_start()
                    .gap(sp(SP_2))
                    .px(sp(SP_3))
                    .py(px(10.))
                    .rounded(rad(R_INPUT))
                    .bg(rgba_of(AMBER, 0.10))
                    .border_1()
                    .border_color(rgba_of(AMBER, 0.25))
                    .test_id("pair-unreachable")
                    .bind_motion(&motion().entering(fade_in()))
                    .child(icon(Icon::Warning, 14., AMBER))
                    .child(txt(FS_SUB, TEXT, how).flex_1().min_w(px(0.)))
            },
        ))
        .child(
            view()
                .flex_row()
                .gap(sp(SP_2))
                .pt(sp(SP_1))
                .child(
                    when(expired, move || {
                        btn_sm("새 코드", Btn::Primary).on_press(move || create_pairing(s))
                    })
                    .otherwise(move || {
                        btn_sm("새 코드", Btn::Secondary).on_press(move || create_pairing(s))
                    }),
                )
                .child(btn_sm("닫기", Btn::Ghost).on_press(move || s.pairing.set(None))),
        );
    view()
        .flex_row()
        .flex_wrap()
        .gap(sp(SP_5))
        .test_id("pairing")
        .child(qr)
        .child(info)
}

fn device_list(s: AppState) -> View {
    let live = Live::new();
    let loaded = loaded_flag(!s.devices.with_untracked(|v| v.is_empty()), move || {
        s.devices.with(|_| ())
    });
    let empty = move || s.devices.with(|v| v.is_empty());
    // 해지되면 단추가 빠지며 줄 높이가 바뀌므로 해지 여부까지 본다.
    slide_on_change(move || {
        s.devices.with(|v| {
            v.iter()
                .map(|d| (d.id.clone(), d.revoked))
                .collect::<Vec<_>>()
        })
    });
    view()
        .flex_col()
        .gap(px(10.))
        .child(when(move || empty() && !loaded.get(), || skeletons(2)))
        .child(when(
            move || empty() && loaded.get(),
            || {
                empty_tile("아직 짝지은 기기가 없습니다. 위에서 QR을 만들어 휴대폰으로 찍으세요.")
                    .bind_motion(&motion().entering(fade_in()))
            },
        ))
        .child(each(
            move || s.devices.get(),
            |d: &DeviceInfo| d.id.clone(),
            move |item, _| device_row(s, item).bind_motion(&live.rise()),
        ))
}

/// 기기 한 줄. "이름 바꾸기"를 누르면 같은 줄이 입력칸으로 바뀐다(둘 다 살짝 떠오르며 보인다).
fn device_row(s: AppState, item: ReadSignal<DeviceInfo>) -> View {
    let id = item.with_untracked(|d| d.id.clone());
    let revoked = move || item.with(|d| d.revoked);
    let id1 = id.clone();
    let renaming = move || s.renaming.with(|r| r.as_deref() == Some(id1.as_str()));
    let live = Live::new();
    let live2 = live.clone();
    let id2 = id.clone();
    tile()
        .test_id(&format!("device:{id}"))
        .opacity(move || if revoked() { 0.55f32 } else { 1. })
        .eased_ms(MS_STATE)
        .child(
            when(renaming, move || {
                rename_form(s, id2.clone(), item.with_untracked(|d| d.name.clone()))
                    .bind_motion(&live.fade())
            })
            .otherwise(move || device_info(s, item).bind_motion(&live2.fade())),
        )
}

/// 기기 이름·상태·설명과 단추.
fn device_info(s: AppState, item: ReadSignal<DeviceInfo>) -> View {
    let id = item.with_untracked(|d| d.id.clone());
    let revoked = move || item.with(|d| d.revoked);
    let now = now_ms();
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .gap(px(14.))
        .min_w(px(0.))
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(sp(SP_2))
                        .child(
                            rtxt(FS_BODY, TEXT, move || item.with(|d| d.name.clone()))
                                .font_weight(W_MEDIUM)
                                .truncate(),
                        )
                        .child(pill_dyn(
                            move || if revoked() { "해지됨" } else { "사용 중" }.to_string(),
                            move || if revoked() { Tone::Idle } else { Tone::Done },
                        )),
                )
                .child(
                    rtxt(FS_SUB, FAINT, move || {
                        item.with(|d| {
                            let mut sub = vec![
                                if d.platform.is_empty() {
                                    "기기".to_string()
                                } else {
                                    d.platform.clone()
                                },
                                d.scopes.join("·"),
                            ];
                            if d.last_seen_ms > 0 {
                                sub.push(format!(
                                    "마지막 접속 {}",
                                    format::ago(now, d.last_seen_ms)
                                ));
                            }
                            if !d.node.is_empty() {
                                sub.push(format!("tailnet {}", d.node));
                            }
                            sub.join(" · ")
                        })
                    })
                    .truncate(),
                ),
        )
        // 해지한 기기에는 단추가 없다.
        .child(when(
            move || !revoked(),
            move || {
                let (id1, id2) = (id.clone(), id.clone());
                view()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap(sp(SP_2))
                    .child(
                        btn_sm("이름 바꾸기", Btn::Ghost)
                            .on_press(move || s.renaming.set(Some(id1.clone()))),
                    )
                    .child(confirm_btn("해지", "정말 해지", move || {
                        s.send(Action::RevokeDevice(id2.clone()));
                        s.send(Action::LoadDevices);
                    }))
            },
        ))
}

/// 기기 이름을 고치는 칸. Enter나 "저장"이 보내고, Esc나 "취소"가 닫는다.
/// 줄 안에서 고치므로 입력칸을 작은 단추와 같은 높이(28)로 줄인다.
fn rename_form(s: AppState, id: String, current: String) -> View {
    let field = Field::new();
    field.draft.set(current);
    let save = move || {
        let name = field.text().trim().to_string();
        if name.is_empty() {
            s.toast("이름을 적으세요", true);
            return;
        }
        s.renaming.set(None);
        s.send(Action::RenameDevice {
            id: id.clone(),
            name,
        });
        s.send(Action::LoadDevices);
    };
    let save2 = save.clone();
    after_focus(field);
    view()
        .flex_1()
        .flex_row()
        .items_center()
        .gap(sp(SP_2))
        .child(
            field
                .input("device-name", "기기 이름", false, save, move || {
                    s.renaming.set(None)
                })
                .h(ht(H_BTN_SM))
                .py(sp(SP_1)),
        )
        .child(btn_sm("저장", Btn::Primary).on_press(save2))
        .child(btn_sm("취소", Btn::Ghost).on_press(move || s.renaming.set(None)))
}

/// 새로 그린 입력칸에 포커스를 준다(데스크톱에서는 `auto_focus`만으로 옮겨 가지 않는다).
fn after_focus(field: Field) {
    nsh_core::element::after_render(move || field.el.focus());
}
