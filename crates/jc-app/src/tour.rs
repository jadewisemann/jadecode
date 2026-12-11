//! 화면 확인용 순회(`JADECODE_SHOTS=<폴더>`): 화면을 하나씩 띄우고 바깥 명령으로 찍은 뒤 끝낸다.
//!
//! CI에서 실제 창의 픽셀을 보려고 쓴다(GPUI 클라이언트의 같은 기능을 옮김). 찍기는 macOS에서
//! `screencapture -x -o`(화면 전체), 그 밖에서는 ImageMagick `import -window root`(Xvfb)이고
//! `JADECODE_SHOT_CMD`로 바꿀 수 있다(`{}` 자리에 파일 경로가 들어간다).

use crate::appearance;
use crate::state::{AppState, CardTab, Modal, Nav, SettingsTab};
use jc_client_core::controller::Action;
use jc_client_core::look::{Layout, Look, MonoFont, Theme, UiFont};
use nsh_core::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 순회하는 화면(파일 이름 순서).
pub const STEPS: [&str; 23] = [
    "01-orchestrator",
    "02-quick-ask",
    "03-inbox",
    "04-board",
    "05-card-thread",
    "06-card-changes",
    "07-card-goal",
    "08-intake-item",
    "09-palette",
    "10-settings-general",
    "11-settings-connectors",
    "12-settings-devices",
    "13-settings-agents",
    "14-new-card",
    "15-new-project",
    "16-layout-worktree",
    "17-layout-project",
    "18-layout-focus",
    "19-theme-light",
    "20-theme-graphite",
    "21-settings-appearance",
    "22-settings-features",
    "23-settings-fonts",
];

/// 배치·테마를 찍는 단계(16번부터). 찍는 동안 바꾼 외형은 끝날 때 처음 값으로 되돌린다.
/// 21번(외형 탭)은 기본 외형·기본 배치로 찍고, 22번(기능 탭)도 그 외형 그대로 찍는다.
/// 23번은 외형 탭의 글꼴 칸을 앱에 든 글꼴을 고른 모습으로 찍는다.
const LOOK_STEPS: usize = 15;

/// 23번에서 외형 탭을 내리는 거리(글꼴 칸이 위에 오도록).
const FONTS_Y: f32 = 960.;

/// 처음 그린 뒤 기다리는 시간, 화면을 바꾼 뒤 찍기 전까지 기다리는 시간.
const FIRST_WAIT: Duration = Duration::from_millis(2500);
const STEP_WAIT: Duration = Duration::from_millis(1800);

/// 환경 변수가 있으면 순회를 건다(루트가 상태를 만든 뒤 한 번 부른다).
/// 순회 중인지(`JADECODE_SHOTS`가 있는지).
pub fn active() -> bool {
    std::env::var_os("JADECODE_SHOTS").is_some()
}

pub fn install(s: AppState) {
    let Some(dir) = std::env::var_os("JADECODE_SHOTS").map(PathBuf::from) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    set_timeout(FIRST_WAIT, move || {
        seed(s);
        set_timeout(Duration::from_millis(1500), move || step(s, dir, 0));
    });
}

/// 수집함에 데모 항목을 넣는다(들어온 일 화면을 보이려고).
fn seed(s: AppState) {
    for t in [
        "로그인 페이지가 사파리에서 깨져요 - 고객 문의: iOS 17 사파리에서 로그인 버튼이 눌리지 않는다고 합니다.",
        "다음 주 배포 전에 의존성 업데이트 - 보안 공지가 두 건 올라왔습니다.",
        "결제 영수증 메일 문구 수정",
    ] {
        s.add_memo(t.into());
    }
    s.send(Action::LoadIntake);
}

fn step(s: AppState, dir: PathBuf, i: usize) {
    // 처음 외형·배치(사용자 설정 파일에 저장되므로 끝날 때 되돌린다).
    let start = (appearance::get_untracked(), appearance::layout_untracked());
    step_from(s, dir, i, start);
}

fn step_from(s: AppState, dir: PathBuf, i: usize, start: (Look, Layout)) {
    let Some(name) = STEPS.get(i) else {
        appearance::set(start.0);
        appearance::set_layout(start.1);
        nsh_core::element::desktop::quit();
        return;
    };
    show(s, i);
    set_timeout(STEP_WAIT, move || {
        capture(&dir.join(format!("{name}.png")));
        step_from(s, dir, i + 1, start);
    });
}

/// `i`번째 화면을 띄운다.
fn show(s: AppState, i: usize) {
    let snap = s.snapshot();
    let card = snap
        .cards
        .iter()
        .find(|c| c.path.contains("safari"))
        .or(snap.cards.first())
        .map(|c| c.path.clone());
    let intake = s
        .intake
        .get_untracked()
        .iter()
        .find(|x| x.state == "new")
        .map(|x| x.id.clone());
    if (i != 1 && i != 8 && i < 13) || i >= LOOK_STEPS {
        s.close_modal();
    }
    match i {
        0 => {
            s.close_side();
            // 데모에서 오케스트레이터와 대화가 있는 프로젝트를 보여 준다.
            if snap.projects.iter().any(|p| p.slug == "webapp") {
                s.set_project(Some("webapp".into()));
            }
            s.go(Nav::Orchestrator);
        }
        1 => s.open_modal(Modal::QuickAsk),
        2 => s.go(Nav::Inbox),
        3 => s.go(Nav::Board),
        4 => {
            s.set_card_tab(CardTab::Thread);
            if let Some(p) = card {
                s.open_card(p);
            }
        }
        5 => s.set_card_tab(CardTab::Changes),
        6 => s.set_card_tab(CardTab::Goal),
        7 => {
            s.set_card_tab(CardTab::Thread);
            if let Some(id) = intake {
                s.open_intake(id);
            }
        }
        8 => {
            s.close_side();
            s.open_modal(Modal::Palette);
        }
        9 => {
            s.settings_tab.set(SettingsTab::General);
            s.go(Nav::Settings);
        }
        10 => s.settings_tab.set(SettingsTab::Connectors),
        11 => s.settings_tab.set(SettingsTab::Devices),
        12 => s.settings_tab.set(SettingsTab::Agents),
        13 => {
            s.go(Nav::Board);
            s.open_modal(Modal::NewCard);
        }
        14 => s.open_modal(Modal::NewProject),
        // 배치마다 카드 하나를 연 모습(워크트리형은 대화와 변경사항, 프로젝트형은 오케스트레이터와 작업).
        15 => {
            appearance::set_layout(Layout::Worktree);
            s.set_card_tab(CardTab::Thread);
            if let Some(p) = card {
                s.open_card(p);
            }
        }
        16 => {
            appearance::set_layout(Layout::Project);
            s.close_side();
            s.go(Nav::Orchestrator);
        }
        17 => {
            appearance::set_layout(Layout::Focus);
            s.set_card_tab(CardTab::Thread);
            if let Some(p) = card {
                s.open_card(p);
            }
        }
        // 테마는 기본 배치의 보드로 찍는다.
        18 => {
            appearance::set_layout(Layout::Classic);
            appearance::update(|l| l.theme = Theme::Light);
            s.close_side();
            s.go(Nav::Board);
        }
        19 => appearance::update(|l| l.theme = Theme::Graphite),
        // 외형 탭 맨 위(미리보기)는 기본 외형으로 찍는다. 처음 외형은 끝날 때 되돌린다.
        20 => {
            appearance::set(Look::default());
            appearance::set_layout(Layout::Classic);
            s.close_side();
            s.settings_tab.set(SettingsTab::Appearance);
            s.go(Nav::Settings);
        }
        21 => s.settings_tab.set(SettingsTab::Features),
        // 외형 탭의 글꼴·크기 칸. 앱에 든 글꼴(Pretendard, JetBrains Mono)을 고른 모습으로 찍는다.
        _ => {
            s.settings_tab.set(SettingsTab::Appearance);
            set_timeout(Duration::from_millis(300), || {
                crate::pages::appearance::scroll_on_next_look(FONTS_Y);
                appearance::update(|l| {
                    l.font = UiFont::Pretendard;
                    l.mono = MonoFont::JetBrainsMono;
                });
            });
        }
    }
}

/// 화면을 파일로 찍는다. 실패하면 알리기만 한다.
fn capture(path: &Path) {
    let p = path.display().to_string();
    let status = match std::env::var("JADECODE_SHOT_CMD") {
        Ok(cmd) => std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd.replace("{}", &shell_quote(&p)))
            .status(),
        Err(_) if cfg!(target_os = "macos") => std::process::Command::new("screencapture")
            .args(["-x", "-o"])
            .arg(path)
            .status(),
        Err(_) => std::process::Command::new("import")
            .args(["-window", "root"])
            .arg(path)
            .status(),
    };
    match status {
        Ok(s) if s.success() => eprintln!("shot {p}"),
        Ok(s) => eprintln!("shot {p} 실패: {s}"),
        Err(e) => eprintln!("shot {p} 실패: {e}"),
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_paths_for_the_shell() {
        assert_eq!(super::shell_quote("/a b/c.png"), "'/a b/c.png'");
        assert_eq!(super::shell_quote("it's"), r"'it'\''s'");
    }
}
