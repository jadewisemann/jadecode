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

/// 외형 설정. 없거나 모르는 값은 기본값.
pub fn load_look() -> crate::look::Look {
    look_from_json(&load())
}

pub fn save_look(l: &crate::look::Look) {
    let mut v = load();
    look_to_json(l, &mut v);
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&p, v.to_string()) {
        eprintln!("prefs 저장 실패: {e}");
    }
}

/// 설정 파일의 값에서 외형을 읽는다. 없거나 모르는 값은 기본값.
///
/// 옮기기: 예전 파일은 글자 크기를 `text_size`(`small`·`normal`·`large`)로만 두었다. `text_pct`가 없으면
/// 그 이름을 백분율로 바꿔 읽는다(작게는 90%). 범위를 벗어난 백분율은 범위 안 5% 단위로 맞춘다.
pub fn look_from_json(v: &serde_json::Value) -> crate::look::Look {
    use crate::look::*;
    let get = |k: &str| v[k].as_str().map(String::from).unwrap_or_default();
    let pct = |k: &str, min: u8, max: u8| {
        v[k].as_f64()
            .filter(|p| p.is_finite())
            .map(|p| snap_pct(p.round() as i32, min, max))
    };
    let d = Look::DEFAULT;
    Look {
        theme: Theme::from_key(&get("theme")).unwrap_or(d.theme),
        accent: Accent::from_key(&get("accent")).unwrap_or(d.accent),
        density: Density::from_key(&get("density")).unwrap_or(d.density),
        text_pct: pct("text_pct", TEXT_MIN, TEXT_MAX)
            .or_else(|| TextSize::from_key(&get("text_size")).map(TextSize::pct))
            .unwrap_or(d.text_pct),
        corners: Corners::from_key(&get("corners")).unwrap_or(d.corners),
        font: UiFont::from_pref(&get("font")).unwrap_or(d.font),
        mono: MonoFont::from_pref(&get("mono_font")).unwrap_or(d.mono),
        code_pct: pct("code_pct", CODE_MIN, CODE_MAX).unwrap_or(d.code_pct),
        leading: Leading::from_key(&get("line_height")).unwrap_or(d.leading),
        motion: MotionPref::from_key(&get("motion")).unwrap_or(d.motion),
    }
}

/// 외형을 설정 파일의 값에 적는다(다른 칸은 그대로). 글자 크기가 이름 붙은 단계와 같으면 예전 앱도
/// 읽도록 `text_size`도 적고, 아니면 지운다(예전 앱은 보통으로 읽는다).
pub fn look_to_json(l: &crate::look::Look, v: &mut serde_json::Value) {
    if !v.is_object() {
        *v = serde_json::json!({});
    }
    v["theme"] = l.theme.key().into();
    v["accent"] = l.accent.key().into();
    v["density"] = l.density.key().into();
    v["text_pct"] = l.text_pct.into();
    match l.text_size() {
        Some(t) => v["text_size"] = t.key().into(),
        None => {
            if let Some(o) = v.as_object_mut() {
                o.remove("text_size");
            }
        }
    }
    v["corners"] = l.corners.key().into();
    v["font"] = l.font.to_pref().into();
    v["mono_font"] = l.mono.to_pref().into();
    v["code_pct"] = l.code_pct.into();
    v["line_height"] = l.leading.key().into();
    v["motion"] = l.motion.key().into();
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
    use super::{look_from_json, look_to_json, StartScreen};
    use crate::look::*;
    use serde_json::json;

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

    #[test]
    fn look_round_trips_through_json() {
        let looks = [
            Look::DEFAULT,
            Look {
                theme: Theme::Paper,
                accent: Accent::Blue,
                density: Density::Spacious,
                text_pct: 95,
                corners: Corners::Round,
                font: UiFont::Pretendard,
                mono: MonoFont::D2Coding,
                code_pct: 120,
                leading: Leading::Relaxed,
                motion: MotionPref::Off,
            },
            Look {
                font: UiFont::Custom(FontName::new(" Inter , \"Noto Sans KR\" ").unwrap()),
                mono: MonoFont::Custom(FontName::new("Iosevka").unwrap()),
                motion: MotionPref::Reduce,
                leading: Leading::Tight,
                ..Look::DEFAULT
            },
        ];
        for l in looks {
            let mut v = json!({"phone_listen": "0.0.0.0:7810"});
            look_to_json(&l, &mut v);
            assert_eq!(look_from_json(&v), l);
            // 다른 칸은 그대로 남는다.
            assert_eq!(v["phone_listen"], "0.0.0.0:7810");
        }
    }

    #[test]
    fn old_prefs_files_still_load() {
        // 외형 설정이 생기기 전 파일: 모두 기본.
        assert_eq!(look_from_json(&json!({})), Look::DEFAULT);
        // 예전 다섯 칸만 있는 파일: 이름 붙은 글자 크기를 백분율로 옮긴다.
        let old = json!({
            "theme": "midnight", "accent": "teal", "density": "compact",
            "text_size": "large", "corners": "square"
        });
        let l = look_from_json(&old);
        assert_eq!(
            l,
            Look {
                theme: Theme::Midnight,
                accent: Accent::Teal,
                density: Density::Compact,
                text_pct: 110,
                corners: Corners::Square,
                ..Look::DEFAULT
            }
        );
        assert_eq!(look_from_json(&json!({"text_size": "small"})).text_pct, 90);
        // 모르는 값과 범위를 벗어난 값.
        let odd = json!({"density": "huge", "text_pct": 400, "code_pct": 3, "font": "nope",
            "mono_font": "custom:", "motion": 7, "line_height": "double"});
        let l = look_from_json(&odd);
        assert_eq!(l.density, Density::Comfortable);
        assert_eq!((l.text_pct, l.code_pct), (TEXT_MAX, CODE_MIN));
        assert_eq!((l.font, l.mono), (UiFont::System, MonoFont::Default));
        assert_eq!((l.motion, l.leading), (MotionPref::System, Leading::Normal));
        // 아주 큰 값·작은 값도 넘치지 않고 끝에 붙는다.
        let huge = look_from_json(&json!({"text_pct": 1e10, "code_pct": -1e10}));
        assert_eq!((huge.text_pct, huge.code_pct), (TEXT_MAX, CODE_MIN));
        let tiny = look_from_json(&json!({"text_pct": -1e10, "code_pct": 1e10}));
        assert_eq!((tiny.text_pct, tiny.code_pct), (TEXT_MIN, CODE_MAX));
        // 새 값이 있으면 옛 이름보다 앞선다. 5% 단위로 맞춘다.
        assert_eq!(
            look_from_json(&json!({"text_size": "large", "text_pct": 97})).text_pct,
            95
        );
    }

    #[test]
    fn text_size_key_stays_readable_by_old_apps() {
        let mut v = json!({});
        look_to_json(
            &Look {
                text_pct: 110,
                ..Look::DEFAULT
            },
            &mut v,
        );
        assert_eq!(v["text_size"], "large");
        look_to_json(
            &Look {
                text_pct: 105,
                ..Look::DEFAULT
            },
            &mut v,
        );
        assert!(v.get("text_size").is_none(), "단계가 아니면 옛 칸을 지운다");
        assert_eq!(v["text_pct"], 105);
    }
}
