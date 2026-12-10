//! 이 컴퓨터에만 두는 화면 설정(작은 JSON 파일).

use std::path::PathBuf;

fn path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/jadecode")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("jadecode")
    };
    base.join("prefs.json")
}

fn load() -> serde_json::Value {
    std::fs::read(path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn save_key(key: &str, value: serde_json::Value) {
    let mut v = load();
    v[key] = value;
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&p, v.to_string()) {
        eprintln!("prefs 저장 실패: {e}");
    }
}

pub fn get_bool(key: &str, default: bool) -> bool {
    load()[key].as_bool().unwrap_or(default)
}

pub fn set_bool(key: &str, on: bool) {
    save_key(key, serde_json::Value::Bool(on));
}

pub fn get_str(key: &str) -> Option<String> {
    load()[key].as_str().map(String::from)
}

pub fn set_str(key: &str, value: &str) {
    save_key(key, serde_json::Value::String(value.to_string()));
}

/// 휴대폰 접속을 켤 때 앱 안 로컬 백엔드가 여는 주소(모든 주소의 7810번).
pub const PHONE_LISTEN_DEFAULT: &str = "0.0.0.0:7810";

/// 앱 안 로컬 백엔드가 휴대폰을 받을 TCP 주소(`host:port`). 꺼져 있으면 `None`.
pub fn phone_listen() -> Option<String> {
    get_str("phone_listen").filter(|a| !a.trim().is_empty())
}

/// 휴대폰 접속 주소를 정한다(`None`이면 끈다). 다음에 로컬 백엔드를 띄울 때 적용된다.
pub fn set_phone_listen(addr: Option<&str>) {
    save_key(
        "phone_listen",
        addr.map_or(serde_json::Value::Null, |a| {
            serde_json::Value::String(a.into())
        }),
    );
}

/// 리뷰어·리서처 같은 추가 봇을 쓰는가(기본 꺼짐).
pub fn load_extra_bots() -> bool {
    get_bool("extra_bots", false)
}

pub fn save_extra_bots(on: bool) {
    set_bool("extra_bots", on);
}

/// 앱을 열면 먼저 볼 화면.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartScreen {
    Orchestrator,
    Inbox,
    Board,
    /// 닫기 전에 보던 화면.
    Last,
}

impl StartScreen {
    pub fn key(self) -> &'static str {
        match self {
            StartScreen::Orchestrator => "orchestrator",
            StartScreen::Inbox => "inbox",
            StartScreen::Board => "board",
            StartScreen::Last => "last",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Some(match s {
            "orchestrator" => StartScreen::Orchestrator,
            "inbox" => StartScreen::Inbox,
            "board" => StartScreen::Board,
            "last" => StartScreen::Last,
            _ => return None,
        })
    }
}

pub fn load_start_screen() -> StartScreen {
    get_str("start_screen")
        .and_then(|s| StartScreen::from_key(&s))
        .unwrap_or(StartScreen::Orchestrator)
}

pub fn save_start_screen(s: StartScreen) {
    set_str("start_screen", s.key());
}

/// 외형 설정(테마·강조색·촘촘함·글자 크기·모서리). 없거나 모르는 값은 기본값.
pub fn load_look() -> crate::look::Look {
    use crate::look::{Accent, Corners, Density, Look, TextSize, Theme};
    let v = load();
    let get = |k: &str| v[k].as_str().map(String::from).unwrap_or_default();
    Look {
        theme: Theme::from_key(&get("theme")).unwrap_or_default(),
        accent: Accent::from_key(&get("accent")).unwrap_or_default(),
        density: Density::from_key(&get("density")).unwrap_or_default(),
        text: TextSize::from_key(&get("text_size")).unwrap_or_default(),
        corners: Corners::from_key(&get("corners")).unwrap_or_default(),
    }
}

pub fn save_look(l: &crate::look::Look) {
    let mut v = load();
    v["theme"] = l.theme.key().into();
    v["accent"] = l.accent.key().into();
    v["density"] = l.density.key().into();
    v["text_size"] = l.text.key().into();
    v["corners"] = l.corners.key().into();
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&p, v.to_string()) {
        eprintln!("prefs 저장 실패: {e}");
    }
}

/// 데스크톱 화면 배치. 없거나 모르는 값은 기본(`classic`).
pub fn load_layout() -> crate::look::Layout {
    get_str("layout")
        .and_then(|s| crate::look::Layout::from_key(&s))
        .unwrap_or_default()
}

pub fn save_layout(l: crate::look::Layout) {
    set_str("layout", l.key());
}

/// 고정한 카드(워크트리형 사이드바 맨 위). 카드 경로 목록.
pub fn load_pins() -> Vec<String> {
    load()["pinned_cards"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_pins(pins: &[String]) {
    save_key("pinned_cards", serde_json::json!(pins));
}

#[cfg(test)]
mod tests {
    use super::StartScreen;

    #[test]
    fn start_screen_keys_round_trip() {
        for s in [
            StartScreen::Orchestrator,
            StartScreen::Inbox,
            StartScreen::Board,
            StartScreen::Last,
        ] {
            assert_eq!(StartScreen::from_key(s.key()), Some(s));
        }
        assert_eq!(StartScreen::from_key("nope"), None);
    }
}
