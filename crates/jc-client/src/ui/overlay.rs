//! 겹쳐 뜨는 것: 새 카드·새 프로젝트 대화상자, ⌘J 빠른 입력, ⌘K 명령 팔레트, 토스트.

use super::*;
use jc_core::proto::InstanceState;
use parts::{btn, kbd, seg, seg_item, txt, W_MEDIUM, W_SEMI};

/// 명령 팔레트 한 줄.
#[derive(Clone)]
pub(super) struct PaletteItem {
    pub label: String,
    /// 오른쪽 흐린 글(종류나 단축키).
    pub hint: String,
    pub run: PaletteRun,
}

#[derive(Clone)]
pub(super) enum PaletteRun {
    Go(Nav),
    Modal(Modal),
    Project(String),
    Card(String),
    Settings(SettingsTab),
    ToggleWaiting,
}

impl Workspace {
    /// 지금 검색어에 맞는 팔레트 항목.
    pub(super) fn palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let q = self.palette_input.read(cx).text().to_lowercase();
        let snap = self.snap();
        let mut v: Vec<PaletteItem> = vec![
            PaletteItem {
                label: "오케스트레이터와 대화".into(),
                hint: "⌘1".into(),
                run: PaletteRun::Go(Nav::Orchestrator),
            },
            PaletteItem {
                label: "확인 요청".into(),
                hint: "⌘2".into(),
                run: PaletteRun::Go(Nav::Inbox),
            },
            PaletteItem {
                label: "보드".into(),
                hint: "⌘3".into(),
                run: PaletteRun::Go(Nav::Board),
            },
            PaletteItem {
                label: "오케스트레이터에게 일 맡기기".into(),
                hint: "⌘J".into(),
                run: PaletteRun::Modal(Modal::QuickAsk),
            },
            PaletteItem {
                label: "새 카드 직접 만들기".into(),
                hint: "⌘N".into(),
                run: PaletteRun::Modal(Modal::NewCard),
            },
            PaletteItem {
                label: "새 프로젝트".into(),
                hint: "⇧⌘N".into(),
                run: PaletteRun::Modal(Modal::NewProject),
            },
            PaletteItem {
                label: "나를 기다리는 카드만 보기".into(),
                hint: "⇧⌘W".into(),
                run: PaletteRun::ToggleWaiting,
            },
            PaletteItem {
                label: "설정 · 일반".into(),
                hint: "⌘,".into(),
                run: PaletteRun::Settings(SettingsTab::General),
            },
            PaletteItem {
                label: "설정 · 연결".into(),
                hint: "설정".into(),
                run: PaletteRun::Settings(SettingsTab::Connectors),
            },
            PaletteItem {
                label: "설정 · 에이전트·봇".into(),
                hint: "설정".into(),
                run: PaletteRun::Settings(SettingsTab::Agents),
            },
            PaletteItem {
                label: "설정 · 원격 접속".into(),
                hint: "설정".into(),
                run: PaletteRun::Settings(SettingsTab::Remote),
            },
        ];
        for p in &snap.projects {
            v.push(PaletteItem {
                label: format!("프로젝트 {}", project_label(&snap, &p.slug)),
                hint: "프로젝트".into(),
                run: PaletteRun::Project(p.slug.clone()),
            });
        }
        for c in &snap.cards {
            v.push(PaletteItem {
                label: c.title.clone(),
                hint: format!("카드 · {}", format::stage_label(&c.stage)),
                run: PaletteRun::Card(c.path.clone()),
            });
        }
        if q.trim().is_empty() {
            v.truncate(10 + snap.projects.len().min(4));
            return v;
        }
        let words: Vec<&str> = q.split_whitespace().collect();
        v.retain(|it| {
            let hay = format!("{} {}", it.label, it.hint).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        });
        v.truncate(12);
        v
    }

    pub(super) fn palette_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.palette_items(cx);
        let Some(it) = items.get(self.palette_sel).cloned() else {
            return;
        };
        self.modal = None;
        match it.run {
            PaletteRun::Go(n) => self.go(n, window, cx),
            PaletteRun::Modal(m) => self.open_modal(m, window, cx),
            PaletteRun::Project(p) => {
                self.set_project(Some(p), cx);
                if self.nav != Nav::Orchestrator {
                    self.go(Nav::Board, window, cx);
                }
            }
            PaletteRun::Card(c) => {
                self.card_tab = CardTab::Thread;
                self.open_card(c, cx);
                window.focus(&self.focus);
            }
            PaletteRun::Settings(t) => {
                self.settings_tab = t;
                self.go(Nav::Settings, window, cx);
            }
            PaletteRun::ToggleWaiting => {
                self.only_waiting = !self.only_waiting;
                self.go(Nav::Board, window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn modal_view(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let m = self.modal?;
        let snap = self.snap();
        let epoch = self.modal_epoch as usize;
        let dialog_base = |w: f32| {
            div()
                .id("dialog")
                .flex()
                .flex_col()
                .w(px(w))
                .rounded(px(18.))
                .bg(rgb(0x17191e))
                .border_1()
                .border_color(rgb(LINE2))
                .shadow(parts::float_shadow())
                .overflow_hidden()
                // 대화상자 안을 눌러도 닫히지 않게 한다.
                .on_click(|_, _, cx| cx.stop_propagation())
        };
        let dialog: AnyElement = match m {
            Modal::QuickAsk => {
                let target = self.current_or_first_project().unwrap_or_default();
                let mut switch = seg().p(px(2.));
                for (i, p) in snap.projects.iter().enumerate() {
                    let slug = p.slug.clone();
                    switch = switch.child(
                        seg_item(("qa-proj", i), project_label(&snap, &p.slug), p.slug == target)
                            .h(px(22.))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.set_project(Some(slug.clone()), cx);
                                window.focus(&this.quick_input.focus_handle(cx));
                            })),
                    );
                }
                let orch_busy = snap.instances.iter().any(|i| {
                    i.is_orchestrator()
                        && i.project == target
                        && i.live_state() == Some(InstanceState::Busy)
                });
                dialog_base(640.)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .pt(px(14.))
                            .child(avatar_mood(
                                &vm::bot_look("orchestrator"),
                                if orch_busy { vm::Mood::Work } else { vm::Mood::Talk },
                                22.,
                            ))
                            .child(txt(FS_SM, MUTED).child("오케스트레이터에게"))
                            .when(snap.projects.len() > 1, |d| d.child(switch))
                            .when(snap.projects.len() <= 1, |d| {
                                d.child(
                                    txt(FS_SM, TEXT)
                                        .font_weight(W_MEDIUM)
                                        .child(project_label(&snap, &target)),
                                )
                            })
                            .child(div().flex_1())
                            .child(kbd("Esc")),
                    )
                    .child(
                        div()
                            .px(px(18.))
                            .pt(px(14.))
                            .pb(px(16.))
                            .min_h(px(88.))
                            .text_size(px(17.))
                            .line_height(px(27.))
                            .child(self.quick_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .text_size(px(12.))
                            .text_color(rgb(FAINT))
                            .child(if orch_busy {
                                "오케스트레이터가 일하는 중입니다 · 끝나면 이어서 처리합니다"
                            } else {
                                "카드를 만들고 워커를 붙이는 일까지 맡길 수 있습니다"
                            })
                            .child(div().flex_1())
                            .child("Enter 보내고 닫기")
                            .child(kbd("⇧Enter 줄바꿈")),
                    )
                    .into_any_element()
            }
            Modal::Palette => {
                let items = self.palette_items(cx);
                let sel = self.palette_sel.min(items.len().saturating_sub(1));
                let mut list = div()
                    .id("palette-list")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(6.))
                    .max_h(px(380.))
                    .overflow_y_scroll();
                if items.is_empty() {
                    list = list.child(
                        txt(FS_SM, FAINT)
                            .px(px(12.))
                            .py(px(14.))
                            .child("맞는 항목이 없습니다"),
                    );
                }
                for (i, it) in items.into_iter().enumerate() {
                    let on = i == sel;
                    list = list.child(
                        div()
                            .id(("pal", i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .h(px(38.))
                            .px(px(12.))
                            .rounded(px(9.))
                            .text_size(px(FS_UI))
                            .cursor_pointer()
                            .when(on, |d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                            .when(!on, |d| d.text_color(rgb(MUTED)))
                            .on_mouse_move(cx.listener(move |this, _, _w, cx| {
                                if this.palette_sel != i {
                                    this.palette_sel = i;
                                    cx.notify();
                                }
                            }))
                            .child(div().flex_1().min_w(px(0.)).truncate().child(it.label))
                            .child(txt(12., FAINT).flex_none().child(it.hint))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.palette_sel = i;
                                this.palette_run(window, cx);
                            })),
                    );
                }
                dialog_base(600.)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .h(px(52.))
                            .border_b_1()
                            .border_color(rgb(LINE))
                            .text_size(px(15.))
                            .child(txt(15., FAINT).child("⌕"))
                            .child(div().flex_1().child(self.palette_input.clone()))
                            .child(kbd("Esc")),
                    )
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(14.))
                            .px(px(16.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(rgb(LINE))
                            .text_size(px(11.5))
                            .text_color(rgb(FAINT))
                            .child("↑↓ 고르기")
                            .child("Enter 열기")
                            .child("Esc 닫기"),
                    )
                    .into_any_element()
            }
            Modal::NewProject => dialog_base(540.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(22.))
                        .child(txt(17., TEXT).font_weight(W_SEMI).child("새 프로젝트"))
                        .child(self.project_name.clone())
                        .child(self.repo_row("np-pick", cx))
                        .child(txt(FS_SUB, FAINT).line_height(px(19.)).child(
                            "레포를 고르면 카드마다 그 레포의 git 워크트리(브랜치 jc/<카드>)를 열어 워커가 거기서 일합니다.",
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.))
                                .pt(px(6.))
                                .child(txt(12., FAINT).child("Enter 다음 칸 · Esc 닫기"))
                                .child(div().flex_1())
                                .child(btn("np-cancel", "취소", Btn::Ghost).on_click(
                                    cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx)),
                                ))
                                .child(btn("np-ok", "만들기", Btn::Primary).on_click(cx.listener(
                                    |this, _: &ClickEvent, w, cx| this.submit_project(w, cx),
                                ))),
                        ),
                )
                .into_any_element(),
            Modal::NewCard => {
                let target = self.current_or_first_project().unwrap_or_default();
                let mut projects = seg();
                for (i, p) in snap.projects.iter().enumerate() {
                    let slug = p.slug.clone();
                    projects = projects.child(
                        seg_item(("nc-proj", i), project_label(&snap, &p.slug), p.slug == target)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                this.project = Some(slug.clone());
                                cx.notify();
                            })),
                    );
                }
                let mut agents = div().flex().flex_row().flex_wrap().gap(px(6.)).items_center();
                if self.new_card_start {
                    // 일반 ACP 줄(봇마다 한 줄)은 그 봇의 명령이라 다른 봇에 고를 수 없다.
                    let installed: Vec<&AgentInfo> = self
                        .agents
                        .iter()
                        .filter(|a| a.installed && a.bot.is_empty())
                        .collect();
                    if installed.len() > 1 {
                        let mut s = seg();
                        s = s.child(
                            seg_item("nc-agent-default", "기본", self.agent_choice.is_none())
                                .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                                    this.agent_choice = None;
                                    cx.notify();
                                })),
                        );
                        for (i, a) in installed.into_iter().enumerate() {
                            let name = a.name.clone();
                            let on = self.agent_choice.as_deref() == Some(&a.name);
                            s = s.child(
                                seg_item(("nc-agent", i), format::agent_label(&a.name), on)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                        this.agent_choice = Some(name.clone());
                                        cx.notify();
                                    })),
                            );
                        }
                        agents = agents.child(txt(FS_SUB, FAINT).child("에이전트")).child(s);
                    }
                }
                dialog_base(560.)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p(px(22.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(txt(17., TEXT).font_weight(W_SEMI).child("새 카드"))
                                    .child(div().flex_1())
                                    .when(snap.projects.len() > 1, |d| d.child(projects)),
                            )
                            .child(txt(FS_SUB, FAINT).child(
                                "무엇을 할지 알고 있을 때 카드를 직접 만듭니다. 판단을 맡기려면 ⌘J로 오케스트레이터에게 말하세요.",
                            ))
                            .child(self.card_title.clone())
                            .child(self.card_body.clone())
                            .child(
                                div()
                                    .id("nc-start")
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.))
                                    .px(px(14.))
                                    .py(px(10.))
                                    .rounded(px(12.))
                                    .bg(rgb(SURF))
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .child(txt(FS_UI, TEXT).font_weight(W_MEDIUM).child("바로 워커 붙이기"))
                                            .child(txt(12., FAINT).child("카드 작업 공간을 열고 워커가 곧바로 일을 시작합니다")),
                                    )
                                    .child(parts::switch("nc-start-sw", self.new_card_start))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                                        this.new_card_start = !this.new_card_start;
                                        cx.notify();
                                    })),
                            )
                            .child(agents)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.))
                                    .pt(px(6.))
                                    .child(txt(12., FAINT).child("Enter 다음 칸 · 마지막 칸에서 Enter로 만들기"))
                                    .child(div().flex_1())
                                    .child(btn("nc-cancel", "취소", Btn::Ghost).on_click(
                                        cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx)),
                                    ))
                                    .child(btn("nc-ok", "만들기", Btn::Primary).on_click(
                                        cx.listener(|this, _: &ClickEvent, w, cx| this.submit_card(w, cx)),
                                    )),
                            ),
                    )
                    .into_any_element()
            }
        };
        let _ = window;
        let top = match m {
            Modal::QuickAsk | Modal::Palette => 110.,
            _ => 96.,
        };
        Some(
            parts::fade_in(
                div()
                    .id("overlay")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_start()
                    .justify_center()
                    .pt(px(top))
                    .bg(rgba(alpha(0x050608, 0.6)))
                    .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx)))
                    .child(parts::pop_in(div().child(dialog), ("dialog-in", epoch))),
                ("overlay-in", epoch),
            )
            .into_any_element(),
        )
    }

    pub(super) fn toast_view(&self) -> Option<AnyElement> {
        let (msg, err, at) = self.toast.clone()?;
        let key = at.elapsed().as_nanos() as usize ^ msg.len();
        let _ = key;
        let id = ElementId::Name(format!("toast-{msg}").into());
        Some(
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(parts::pop_in(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .max_w(px(560.))
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(12.))
                        .bg(rgb(0x22252c))
                        .border_1()
                        .border_color(rgb(if err { 0x5a2a2c } else { LINE2 }))
                        .shadow(parts::float_shadow())
                        .text_size(px(FS_UI))
                        .text_color(rgb(TEXT))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(18.))
                                .rounded_full()
                                .bg(rgb(if err { RED } else { GREEN }))
                                .text_color(rgb(BG))
                                .text_size(px(11.))
                                .font_weight(W_SEMI)
                                .child(if err { "!" } else { "✓" }),
                        )
                        .child(div().min_w(px(0.)).child(msg)),
                    id,
                ))
                .into_any_element(),
        )
    }
}
