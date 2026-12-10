//! 설정: 일반·연결·에이전트와 봇. GPUI `pages.rs` `settings_page`.
//!
//! - 일반: 시작 화면, 확인 요청부터 열기, 알림, 추가 봇, 판·업데이트, 백엔드, 로그 폴더.
//! - 연결: 연결된 출처(동기화·시험·지우기)와 Slack 채널 연결 양식.
//! - 기기: 휴대폰 짝짓기 QR, 휴대폰 접속 허용(로컬 백엔드), 짝지은 기기의 이름 바꾸기·해지.
//! - 에이전트·봇: 설치된 에이전트, 새 일에 쓸 에이전트, 봇, 실행 중인 봇.
//!
//! GPUI에서 사이드바 아래(새 판 알림)와 메뉴(업데이트 확인·정보·로그 폴더)에 있던 것은
//! 메뉴가 없는 휴대폰에서도 닿도록 일반 탭에 모았다.

use crate::parts::*;
use crate::state::{AppState, SettingsTab, now_ms, st};
use jc_client_core::board::AgentInfo;
use jc_client_core::controller::Action;
use jc_client_core::format;
use jc_client_core::prefs;
use jc_client_core::view_model as vm;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};

pub fn page() -> impl IntoElement {
    let s = st();
    let tab_item = move |t: SettingsTab, label: &'static str| {
        selectable(
            seg_item(label, move || s.settings_tab.get() == t),
            move || s.settings_tab.get() == t,
        )
        .role(AccessibilityRole::Tab)
        .cursor_pointer()
        .on_press(move || s.set_settings_tab(t))
    };
    let tabs = seg()
        .role(AccessibilityRole::Tablist)
        .child(tab_item(SettingsTab::General, "일반"))
        // 커넥터는 관리자 연결에서만 다룬다(원격 기기는 서버가 거절한다).
        .child(dynamic(move || {
            if s.is_admin() {
                tab_item(SettingsTab::Connectors, "연결").into_element()
            } else {
                view().into_element()
            }
        }))
        // 기기 목록과 짝짓기도 관리자 범위다.
        .child(dynamic(move || {
            if s.is_admin() {
                tab_item(SettingsTab::Devices, "기기").into_element()
            } else {
                view().into_element()
            }
        }))
        .child(tab_item(SettingsTab::Agents, "에이전트·봇"));
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .child(
            page_head()
                .child(head_title("설정", None))
                .child(view().flex_1())
                .child(tabs),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_h(px(0.))
                .child(dynamic(move || match s.settings_tab.get() {
                    SettingsTab::General => general_page(s).into_element(),
                    SettingsTab::Connectors if s.is_admin() => connectors_page(s).into_element(),
                    SettingsTab::Connectors => general_page(s).into_element(),
                    SettingsTab::Devices if s.is_admin() => devices_page(s).into_element(),
                    SettingsTab::Devices => general_page(s).into_element(),
                    SettingsTab::Agents => agents_page(s).into_element(),
                })),
        )
}

impl AppState {
    /// 설정 탭을 고른다. 연결·에이전트 탭은 열 때 목록을 다시 읽는다.
    pub fn set_settings_tab(&self, t: SettingsTab) {
        self.settings_tab.set(t);
        match t {
            SettingsTab::Connectors => self.send(Action::LoadConnectors),
            SettingsTab::Agents => self.send(Action::LoadAgents),
            SettingsTab::Devices => self.send(Action::LoadDevices),
            SettingsTab::General => {}
        }
    }

    /// 시작 화면을 정하고 기억한다.
    pub fn set_start_screen(&self, screen: prefs::StartScreen, title: &str) {
        self.start_screen.set(screen);
        prefs::save_start_screen(screen);
        self.toast(format!("시작 화면을 {title}(으)로 정했습니다"), false);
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

// ---------- 작은 부품 ----------

/// 선택 상태를 접근성 상태로도 알린다(시험은 `selected`로 읽는다).
fn selectable(v: View, on: impl Fn() -> bool + 'static) -> View {
    v.accessibility_state(move || AccessibilityState {
        selected: on(),
        ..Default::default()
    })
}

/// 라디오 점.
fn radio_dot(on: impl Fn() -> bool + Clone + 'static) -> View {
    let on2 = on.clone();
    view()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(16.))
        .h(px(16.))
        .rounded_full()
        .border(px(1.5))
        .border_color(move || if on() { rgb(ACCENT) } else { rgb(LINE2) })
        .child(view().w(px(8.)).h(px(8.)).rounded_full().bg(move || {
            if on2() {
                rgb(ACCENT)
            } else {
                rgba_of(ACCENT, 0.)
            }
        }))
}

/// 제목과 작은 설명(타일 안 왼쪽).
fn tile_text(title: impl Into<SharedString>, sub: impl Into<SharedString>) -> View {
    view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(px(2.))
        .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM))
        .child(txt(FS_SUB, FAINT, sub))
}

/// 바탕이 있는 타일.
fn tile() -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(14.))
        .px(px(16.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
}

/// 구역 제목(굵은 본문 크기).
fn heading(t: impl Into<SharedString>) -> Text {
    txt(FS_BODY, TEXT, t).font_weight(W_SEMI)
}

/// 구역 설명.
fn note(t: impl Into<SharedString>) -> Text {
    txt(FS_SUB, FAINT, t)
}

/// 켜고 끄는 설정 한 줄. 줄 어디를 눌러도 바뀐다.
fn switch_tile(
    title: &'static str,
    sub: &'static str,
    on: Signal<bool>,
    toggle: impl Fn(bool) + 'static,
) -> View {
    tile()
        .py(px(14.))
        .cursor_pointer()
        .hover(|x| x.border_color(rgb(LINE2)))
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
        .child(tile_text(title, sub))
        .child(switch(move || on.get()))
}

/// 단축키를 알려 주는 줄(누르는 동작 없음).
fn info_tile(title: &'static str, sub: &'static str, key: &'static str) -> View {
    tile()
        .py(px(14.))
        .child(tile_text(title, sub))
        .child(kbd(key))
}

/// 세로로 넘기는 설정 본문.
fn scroll_body(id: &str, content: View) -> impl IntoElement {
    scroll().test_id(id).flex_1().min_h(px(0.)).child(content)
}

// ---------- 일반 ----------

fn general_page(s: AppState) -> impl IntoElement {
    use prefs::StartScreen as S;
    let mut left = view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(px(10.))
        .child(heading("앱을 열면 먼저 볼 화면"))
        .child(note(keys(
            "자주 하는 일에 맞춰 고르세요. 어느 화면에서든 사이드바와 ⌘1~3으로 바로 옮겨 갑니다.",
        )));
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
        let on = move || s.start_screen.get() == screen;
        let mut row = view()
            .flex_row()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .py(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(move || {
                if on() {
                    rgba_of(ACCENT, 0.6)
                } else {
                    rgb(LINE)
                }
            })
            .bg(move || {
                if on() {
                    rgba_of(ACCENT, 0.07)
                } else {
                    rgba_of(BG, 0.)
                }
            })
            .hover(|x| x.bg(rgb(SURF)))
            .cursor_pointer()
            .test_id(&format!("start-{}", screen.key()))
            .role(AccessibilityRole::Radio)
            .label(format!("시작 화면 {title}"))
            .accessibility_state(move || AccessibilityState {
                checked: Some(if on() { Checked::True } else { Checked::False }),
                ..Default::default()
            })
            .on_press(move || s.set_start_screen(screen, title))
            .child(radio_dot(on))
            .child(tile_text(title, sub));
        if let Some(k) = key {
            row = row.child(kbd(k));
        }
        left = left.child(row);
    }
    left = left.child(switch_tile(
        "기다리는 일이 있으면 확인 요청부터",
        "위 선택보다 먼저 적용합니다",
        s.inbox_first,
        |on| prefs::set_bool("inbox_first", on),
    ));

    let right = view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(px(10.))
        .child(heading("진입점과 알림"))
        .child(note(
            "보던 화면을 떠나지 않고 일을 맡기고, 봇이 기다리면 바로 알 수 있게 합니다.",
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
        ))
        .child(heading("이 앱").pt(px(16.)))
        .child(note(
            "판과 업데이트, 붙어 있는 백엔드, 문제를 보고할 때 붙일 로그입니다.",
        ))
        .child(version_tile(s))
        .child(backend_tile(s))
        .child(logs_tile(s));

    scroll_body(
        "general",
        view().flex_row().child(
            view()
                .flex_1()
                .flex_row()
                .items_start()
                .gap(px(28.))
                .px(px(32.))
                .py(px(24.))
                .max_w(px(1080.))
                .child(left)
                .child(right),
        ),
    )
}

/// 판과 업데이트. 새 판이 있으면 설치 단추, 없으면 확인 단추(GPUI 사이드바 새 판 알림 + 메뉴).
fn version_tile(s: AppState) -> View {
    tile()
        .test_id("version")
        .border_color(move || {
            if s.update_available.with(|u| u.is_some()) {
                rgba_of(ACCENT, 0.4)
            } else {
                rgb(LINE)
            }
        })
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
        .child(dynamic(move || {
            if s.update_available.with(|u| u.is_some()) {
                let label = if s.updating.get() {
                    "설치하는 중…"
                } else {
                    "업데이트 설치"
                };
                btn_sm(label, Btn::Primary)
                    .on_press(move || s.run_update())
                    .into_element()
            } else {
                btn_sm("업데이트 확인", Btn::Secondary)
                    .on_press(move || s.check_update())
                    .into_element()
            }
        }))
}

/// 붙어 있는 백엔드와 연결 상태.
fn backend_tile(s: AppState) -> View {
    tile()
        .test_id("backend")
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    rtxt(FS_BODY, TEXT, move || {
                        s.backend.with(|b| {
                            if b.label.is_empty() {
                                "백엔드".to_string()
                            } else {
                                b.label.clone()
                            }
                        })
                    })
                    .font_weight(W_MEDIUM)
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
        .child(dynamic(move || {
            if s.connected.get() {
                pill("연결됨", Tone::Done).into_element()
            } else {
                pill("연결 끊김", Tone::Err).into_element()
            }
        }))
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
                .child(txt(FS_SUB, FAINT, path).truncate()),
        )
        .child(btn_sm("로그 폴더 열기", Btn::Secondary).on_press(move || s.open_logs()))
}

// ---------- 에이전트·봇 ----------

fn agents_page(s: AppState) -> impl IntoElement {
    let col = view()
        .flex_col()
        .gap(px(10.))
        .px(px(32.))
        .py(px(24.))
        .max_w(px(860.))
        .child(heading("에이전트"))
        .child(note(
            "봇이 일할 때 쓰는 코딩 에이전트입니다. 설치된 것만 고를 수 있습니다.",
        ))
        .child(dynamic(move || {
            s.agents.with(|agents| agent_list(agents)).into_element()
        }))
        .child(dynamic(move || {
            s.agents
                .with(|agents| agent_choice(s, agents))
                .into_element()
        }))
        .child(heading("봇").pt(px(16.)))
        .child(note(
            "봇마다 맡는 일과 쓰는 에이전트·모델입니다. .jadecode/bots.toml에서 바꿉니다.",
        ))
        .child(dynamic(move || {
            s.bots
                .with(|bots| {
                    let mut v = view().flex_col().gap(px(10.));
                    for b in bots {
                        let look = vm::bot_look(&b.name);
                        let sub = format!(
                            "{}{}",
                            format::agent_label(&b.agent),
                            if b.model.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", b.model)
                            }
                        );
                        v = v.child(
                            tile()
                                .test_id(&format!("bot:{}", b.name))
                                .child(avatar(&look, 28.))
                                .child(tile_text(look.name.clone(), sub)),
                        );
                    }
                    v
                })
                .into_element()
        }))
        .child(dynamic(move || instances(s).into_element()));
    scroll_body("agents", col)
}

fn agent_list(agents: &[AgentInfo]) -> View {
    let mut v = view().flex_col().gap(px(10.));
    if agents.is_empty() {
        return v.child(txt(FS_SM, FAINT, "확인하는 중…"));
    }
    for a in agents {
        let sub = if a.installed {
            format!("{} {}", a.version, a.detail)
        } else {
            match a.name.as_str() {
                "claude" => "npm i -g @anthropic-ai/claude-code 로 설치합니다".to_string(),
                "opencode" => "npm i -g opencode-ai 로 설치합니다".to_string(),
                _ => "설치되지 않았습니다".to_string(),
            }
        };
        v = v.child(
            tile()
                .test_id(&format!("agent:{}", a.name))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(
                            txt(FS_BODY, TEXT, format::agent_label(&a.name)).font_weight(W_MEDIUM),
                        )
                        .child(txt(FS_SUB, FAINT, sub).truncate()),
                )
                .child(if a.installed {
                    pill("설치됨", Tone::Done)
                } else {
                    pill("설치되지 않음", Tone::Idle)
                }),
        );
    }
    v
}

/// 새 카드·워커에 쓸 에이전트(GPUI 새 카드 모달의 고르기와 같은 값). 설치된 것이 둘 이상일 때만.
fn agent_choice(s: AppState, agents: &[AgentInfo]) -> View {
    let installed: Vec<&AgentInfo> = agents.iter().filter(|a| a.installed).collect();
    if installed.len() < 2 {
        return view();
    }
    let mut picker = seg().child(
        selectable(
            seg_item("기본", move || s.agent_choice.with(|c| c.is_none())),
            move || s.agent_choice.with(|c| c.is_none()),
        )
        .cursor_pointer()
        .test_id("agent-choice:")
        .on_press(move || s.agent_choice.set(None)),
    );
    for a in installed {
        let (n1, n2, n3) = (a.name.clone(), a.name.clone(), a.name.clone());
        picker = picker.child(
            selectable(
                seg_item(format::agent_label(&a.name), move || {
                    s.agent_choice.with(|c| c.as_deref() == Some(&n1))
                }),
                move || s.agent_choice.with(|c| c.as_deref() == Some(&n2)),
            )
            .cursor_pointer()
            .test_id(&format!("agent-choice:{}", a.name))
            .on_press(move || s.agent_choice.set(Some(n3.clone()))),
        );
    }
    view()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .pt(px(4.))
        .child(txt(FS_SUB, FAINT, "새 일에 쓸 에이전트"))
        .child(picker)
}

/// 실행 중인 봇: 카드 열기와 멈추기.
fn instances(s: AppState) -> View {
    let snap = s.snapshot();
    let mut v = view()
        .flex_col()
        .gap(px(10.))
        .child(heading(format!("실행 중인 봇 {}", snap.instances.len())).pt(px(16.)));
    if snap.instances.is_empty() {
        return v.child(txt(FS_SM, FAINT, "지금 일하는 봇이 없습니다."));
    }
    for i in &snap.instances {
        let title = i
            .card
            .as_ref()
            .and_then(|c| snap.card_by_path(c))
            .map(|c| c.title.clone())
            .unwrap_or_else(|| format!("{} 오케스트레이터", i.project));
        let look = vm::bot_look(&i.bot);
        let mood = vm::mood_of("", false, Some(&i.state));
        let sub = format!(
            "{} · {} · {} · {}턴",
            look.name,
            format::agent_label(&i.agent),
            format::status_label(&i.state),
            i.turns
        );
        let mut row = tile()
            .test_id(&format!("inst:{}", i.id))
            .child(avatar_mood(&look, mood, 28.))
            .child(
                view()
                    .flex_1()
                    .flex_col()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(txt(FS_BODY, TEXT, title).font_weight(W_MEDIUM).truncate())
                    .child(txt(FS_SUB, FAINT, sub)),
            );
        if let Some(c) = i.card.clone() {
            row =
                row.child(btn_sm("열기", Btn::Secondary).on_press(move || s.open_card(c.clone())));
        }
        let id = i.id.clone();
        row = row.child(
            btn_sm("멈추기", Btn::Danger)
                .on_press(move || s.send(Action::StopInstance(id.clone()))),
        );
        v = v.child(row);
    }
    v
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

    fn clear(&self) {
        batch(|| {
            self.draft.set(String::new());
            self.composing.set(String::new());
        });
        self.el.commit_composition();
    }

    /// 입력칸. Enter는 `on_enter`(다음 칸으로, 마지막 칸이면 저장).
    fn input(
        self,
        id: &str,
        placeholder: &str,
        masked: bool,
        on_enter: impl Fn() + 'static,
    ) -> View {
        let Field {
            draft,
            composing,
            el,
        } = self;
        view()
            .flex_1()
            .flex_row()
            .min_w(px(0.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(rgb(INPUT))
            .border_1()
            .border_color(rgb(LINE2))
            .focus_within(|x| x.border_color(rgba_of(ACCENT, 0.6)))
            .child(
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
                        }
                    })
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(FS_SM))
                    .text_color(rgb(TEXT))
                    .placeholder_color(rgb(FAINT))
                    .caret_color(rgb(ACCENT)),
            )
    }
}

fn connectors_page(s: AppState) -> impl IntoElement {
    let col = view()
        .flex_col()
        .gap(px(10.))
        .px(px(32.))
        .py(px(24.))
        .max_w(px(860.))
        .child(heading("연결된 출처"))
        .child(note(
            "MCP 서버로 바깥 출처를 연결합니다. 새 메시지는 보드의 들어온 일 열에 쌓이고, 사람이 승인한 회신만 다시 보냅니다. 토큰은 이 컴퓨터의 .jadecode/connectors.toml(권한 0600)에만 저장합니다.",
        ))
        .child(dynamic(move || connector_list(s).into_element()))
        .child(heading("Slack 채널 연결").pt(px(16.)))
        .child(slack_form(s))
        .child(heading("다른 MCP 서버").pt(px(16.)))
        .child(note(
            "이메일·Linear·Notion 같은 다른 출처는 .jadecode/connectors.toml에 preset = \"custom\"으로 command·args·fetch(도구 이름과 필드 경로)를 적으면 같은 방식으로 수집합니다. 형식은 docs/implementation.md에 있습니다.",
        ));
    scroll_body("connectors", col)
}

fn connector_list(s: AppState) -> View {
    let list = s.connectors.get();
    let mut v = view().flex_col().gap(px(10.));
    if list.is_empty() {
        return v.child(
            view()
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .border_1()
                .border_dashed()
                .border_color(rgb(LINE2))
                .child(txt(
                    FS_SM,
                    FAINT,
                    "아직 연결이 없습니다. 아래에서 Slack 채널을 연결하세요.",
                )),
        );
    }
    for c in list {
        let (tone, stext) = match &c.status {
            Some((true, t)) => (Tone::Done, t.clone()),
            Some((false, t)) => (Tone::Err, t.clone()),
            None => (Tone::Idle, "아직 동기화하지 않았습니다".to_string()),
        };
        let state = if c.enabled {
            match tone {
                Tone::Done => "정상",
                Tone::Err => "오류",
                _ => "대기",
            }
        } else {
            "꺼짐"
        };
        let (n1, n2, n3) = (c.name.clone(), c.name.clone(), c.name.clone());
        v = v.child(
            view()
                .test_id(&format!("conn:{}", c.name))
                .flex_col()
                .gap(px(8.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .bg(rgb(SURF))
                .border_1()
                .border_color(rgb(LINE))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .child(txt(FS_BODY, TEXT, c.name.clone()).font_weight(W_MEDIUM))
                        .child(pill(state, if c.enabled { tone } else { Tone::Idle }))
                        .child(
                            txt(
                                FS_SUB,
                                FAINT,
                                format!(
                                    "{} · {}{}",
                                    c.preset,
                                    c.project,
                                    if c.can_reply { " · 회신 가능" } else { "" }
                                ),
                            )
                            .truncate(),
                        )
                        .child(view().flex_1())
                        .child(btn_sm("동기화", Btn::Secondary).on_press(move || {
                            s.send(Action::SyncConnectors(Some(n1.clone())));
                            s.send(Action::LoadConnectors);
                        }))
                        .child(btn_sm("시험", Btn::Ghost).on_press(move || {
                            s.send(Action::TestConnector(n2.clone()));
                            s.send(Action::LoadConnectors);
                        }))
                        .child(btn_sm("지우기", Btn::Danger).on_press(move || {
                            s.send(Action::RemoveConnector(n3.clone()));
                            s.send(Action::LoadConnectors);
                        })),
                )
                .child(txt(FS_SUB, MUTED, stext)),
        );
    }
    v
}

/// Slack 채널 연결 양식. 토큰 → 워크스페이스 → 채널 순서로 Enter가 다음 칸으로 옮기고,
/// 마지막 칸의 Enter는 저장한다. 저장하면 토큰 칸만 비운다(GPUI와 같다).
fn slack_form(s: AppState) -> View {
    let token = Field::new();
    let team = Field::new();
    let channel = Field::new();
    let save = move || {
        if s.save_slack(&token.text(), &team.text(), &channel.text()) {
            token.clear();
        }
    };
    let projects = dynamic(move || {
        let snap = s.snapshot();
        let mut picker = seg();
        for p in &snap.projects {
            let (s1, s2, s3) = (p.slug.clone(), p.slug.clone(), p.slug.clone());
            picker = picker.child(
                selectable(
                    seg_item(crate::state::project_label(&snap, &p.slug), move || {
                        s.conn_target().as_deref() == Some(&s1)
                    }),
                    move || s.conn_target().as_deref() == Some(&s2),
                )
                .cursor_pointer()
                .test_id(&format!("conn-proj:{}", p.slug))
                .on_press(move || s.conn_project.set(Some(s3.clone()))),
            );
        }
        picker.into_element()
    });
    view()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .child(txt(
            FS_SUB,
            MUTED,
            "Slack 앱을 만들고 봇 권한 channels:history, chat:write, users:read를 준 뒤 채널에 봇을 초대하세요. Node.js(npx)가 설치되어 있어야 합니다.",
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .child(txt(FS_SUB, FAINT, "보낼 프로젝트"))
                .child(projects),
        )
        .child(
            view().flex_row().child(token.input(
                "conn-token",
                "봇 토큰 (xoxb-…)",
                true,
                move || team.el.focus(),
            )),
        )
        .child(
            view()
                .flex_row()
                .gap(px(8.))
                .child(team.input(
                    "conn-team",
                    "워크스페이스 ID (T…)",
                    false,
                    move || channel.el.focus(),
                ))
                .child(channel.input("conn-channel", "채널 ID (C…)", false, save)),
        )
        .child(
            view()
                .flex_row()
                .child(btn("저장하고 연결", Btn::Primary).on_press(save)),
        )
}

// ---------- 기기 ----------

fn devices_page(s: AppState) -> impl IntoElement {
    let col = view()
        .flex_col()
        .gap(px(10.))
        .px(px(32.))
        .py(px(24.))
        .max_w(px(860.))
        .child(heading("휴대폰 연결"))
        .child(note(
            "휴대폰 앱으로 QR을 찍으면 이 서버에 붙습니다. 코드는 한 번만 쓸 수 있고 5분 뒤에 사라집니다. 짝지은 휴대폰은 보드를 보고 일을 맡길 수 있지만, 설정과 커넥터는 바꾸지 못합니다.",
        ))
        .child(when(move || s.backend.with(|b| b.embedded), move || phone_listen_tile(s)))
        .child(dynamic(move || pairing_panel(s).into_element()))
        .child(dynamic(move || {
            heading(format!("짝지은 기기 {}", s.devices.with(|d| d.iter().filter(|x| !x.revoked).count())))
                .pt(px(16.))
                .into_element()
        }))
        .child(dynamic(move || device_list(s).into_element()));
    scroll_body("devices", col)
}

/// 앱 안 로컬 백엔드가 휴대폰을 받을지(다음에 앱을 열 때 적용).
fn phone_listen_tile(s: AppState) -> View {
    let on = signal(prefs::phone_listen().is_some());
    tile()
        .py(px(14.))
        .cursor_pointer()
        .hover(|x| x.border_color(rgb(LINE2)))
        .test_id("phone-listen")
        .role(AccessibilityRole::Switch)
        .label("휴대폰 접속 허용")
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
            prefs::set_phone_listen(v.then_some(prefs::PHONE_LISTEN_DEFAULT));
            s.toast(
                if v {
                    "앱을 다시 열면 휴대폰 접속을 받습니다"
                } else {
                    "앱을 다시 열면 이 컴퓨터 안에서만 엽니다"
                },
                false,
            );
        })
        .child(
            view()
                .flex_1()
                .flex_col()
                .min_w(px(0.))
                .gap(px(2.))
                .child(txt(FS_BODY, TEXT, "휴대폰 접속 허용").font_weight(W_MEDIUM))
                .child(
                    rtxt(FS_SUB, FAINT, move || {
                        phone_listen_note(on.get(), s.backend.with(|b| b.listening.clone()))
                    })
                    .test_id("phone-listen-note"),
                ),
        )
        .child(switch(move || on.get()))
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

/// 짝짓기 코드를 만들고 QR로 보인다.
fn pairing_panel(s: AppState) -> View {
    let create = move || {
        s.send(Action::CreatePairing {
            label: "휴대폰".into(),
        })
    };
    let Some(p) = s.pairing.get() else {
        return view().flex_row().child(
            btn("QR 만들기", Btn::Primary)
                .test_id("pair-create")
                .on_press(create),
        );
    };
    let left = p.expires_ms.saturating_sub(now_ms());
    let expiry = if left == 0 {
        "만료되었습니다. 새 코드를 만드세요".to_string()
    } else {
        format!("{}분 안에 쓰세요", left.div_ceil(60_000))
    };
    let qr = match crate::qr::svg_markup(&p.uri) {
        Some(m) => svg(nsh_core::element::ImageSrc::svg_markup(&m))
            .test_id("pair-qr")
            .label("짝짓기 QR")
            .w(px(200.))
            .h(px(200.))
            .into_element(),
        None => txt(FS_SM, FAINT, "QR을 그리지 못했습니다").into_element(),
    };
    let mut info = view()
        .flex_1()
        .flex_col()
        .min_w(px(0.))
        .gap(px(8.))
        .child(txt(FS_SUB, FAINT, "코드"))
        .child(
            txt(22., TEXT, p.display.clone())
                .font_family(MONO_FAMILY)
                .font_weight(W_SEMI)
                .test_id("pair-code"),
        )
        .child(txt(FS_SUB, MUTED, expiry))
        .child(
            txt(FS_XS, FAINT, p.uri.clone())
                .font_family(MONO_FAMILY)
                .test_id("pair-uri"),
        );
    if p.listening.is_none() {
        let how = if s.backend.with(|b| b.embedded) {
            "이 서버는 이 컴퓨터 안에서만 열려 있어서 휴대폰이 닿지 않습니다. 위에서 휴대폰 접속을 켜고 앱을 다시 여세요."
        } else {
            "이 서버는 이 컴퓨터 안에서만 열려 있어서 휴대폰이 닿지 않습니다. jadecode server --port 7810 --host 0.0.0.0 으로 띄우세요."
        };
        info = info.child(
            view()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(rgba_of(AMBER, 0.12))
                .test_id("pair-unreachable")
                .child(txt(FS_SUB, TEXT, how)),
        );
    }
    info = info.child(
        view()
            .flex_row()
            .gap(px(8.))
            .pt(px(4.))
            .child(btn_sm("새 코드", Btn::Secondary).on_press(create))
            .child(btn_sm("닫기", Btn::Ghost).on_press(move || s.pairing.set(None))),
    );
    view()
        .flex_row()
        .flex_wrap()
        .gap(px(20.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(rgb(SURF))
        .border_1()
        .border_color(rgb(LINE))
        .test_id("pairing")
        .child(
            view()
                .flex_none()
                .p(px(8.))
                .rounded(px(8.))
                .bg(rgb(WHITE))
                .child(qr),
        )
        .child(info)
}

fn device_list(s: AppState) -> View {
    let list = s.devices.get();
    let mut v = view().flex_col().gap(px(10.));
    if list.is_empty() {
        return v.child(
            view()
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .border_1()
                .border_dashed()
                .border_color(rgb(LINE2))
                .child(txt(
                    FS_SM,
                    FAINT,
                    "아직 짝지은 기기가 없습니다. 위에서 QR을 만들어 휴대폰으로 찍으세요.",
                )),
        );
    }
    let now = now_ms();
    for d in list {
        let mut sub = vec![
            if d.platform.is_empty() {
                "기기".to_string()
            } else {
                d.platform.clone()
            },
            d.scopes.join("·"),
        ];
        if d.last_seen_ms > 0 {
            sub.push(format!("마지막 접속 {}", format::ago(now, d.last_seen_ms)));
        }
        if !d.node.is_empty() {
            sub.push(format!("tailnet {}", d.node));
        }
        let mut row = tile()
            .test_id(&format!("device:{}", d.id))
            .opacity(if d.revoked { 0.55 } else { 1. });
        let id = d.id.clone();
        if s.renaming.get().as_deref() == Some(id.as_str()) {
            row = row.child(rename_form(s, id, d.name.clone()));
        } else {
            row = row.child(
                view()
                    .flex_1()
                    .flex_col()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                txt(FS_BODY, TEXT, d.name.clone())
                                    .font_weight(W_MEDIUM)
                                    .truncate(),
                            )
                            .child(if d.revoked {
                                pill("해지됨", Tone::Idle)
                            } else {
                                pill("사용 중", Tone::Done)
                            }),
                    )
                    .child(txt(FS_SUB, FAINT, sub.join(" · ")).truncate()),
            );
            if !d.revoked {
                let (id1, id2) = (id.clone(), id.clone());
                row = row
                    .child(
                        btn_sm("이름 바꾸기", Btn::Ghost)
                            .on_press(move || s.renaming.set(Some(id1.clone()))),
                    )
                    .child(
                        btn_sm("해지", Btn::Danger)
                            .label(format!("{} 해지", d.name))
                            .on_press(move || {
                                s.send(Action::RevokeDevice(id2.clone()));
                                s.send(Action::LoadDevices);
                            }),
                    );
            }
        }
        v = v.child(row);
    }
    v
}

/// 기기 이름을 고치는 칸. Enter나 "저장"이 보내고, Esc나 "취소"가 닫는다.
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
        .gap(px(8.))
        .child(field.input("device-name", "기기 이름", false, save))
        .child(btn_sm("저장", Btn::Primary).on_press(save2))
        .child(btn_sm("취소", Btn::Ghost).on_press(move || s.renaming.set(None)))
}

/// 새로 그린 입력칸에 포커스를 준다(데스크톱에서는 `auto_focus`만으로 옮겨 가지 않는다).
fn after_focus(field: Field) {
    nsh_core::element::after_render(move || field.el.focus());
}
