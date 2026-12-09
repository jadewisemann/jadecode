//! 디자인 토큰: 색, 글자 크기, 간격, 움직임 시간.
//!
//! 어두운 테마 하나만 둔다. 값은 디자인 산출물(jc.css)과 같다.
//! 색 이름은 쓰임새로 짓는다(배경 → 면 → 올린 면 → 마우스 올림 순으로 밝아진다).

use jc_core::proto::{CardStatus, InstanceState};

/// 창 배경.
pub const BG: u32 = 0x0b0c0e;
/// 사이드바.
pub const SIDEBAR: u32 = 0x101114;
/// 오른쪽 칸(카드 패널·맥락 칸).
pub const PANEL: u32 = 0x121317;
/// 카드·타일·입력칸의 면.
pub const SURF: u32 = 0x15171b;
/// 버튼·선택된 줄처럼 한 단 올린 면.
pub const RAISED: u32 = 0x1b1e23;
/// 마우스를 올렸을 때.
pub const HOVER: u32 = 0x22252b;
/// 선택된 줄.
pub const SELECTED: u32 = 0x1b1e23;
/// 입력칸 배경.
pub const INPUT: u32 = 0x15171b;
/// 구분선.
pub const LINE: u32 = 0x262a31;
/// 버튼 테두리·입력칸 테두리처럼 조금 더 보이는 선.
pub const LINE2: u32 = 0x30343c;

pub const TEXT: u32 = 0xeceef1;
/// 본문(대화 글)은 흰색보다 살짝 낮춘다.
pub const BODY: u32 = 0xe3e6ea;
pub const MUTED: u32 = 0xa3a8b1;
pub const FAINT: u32 = 0x80858f;

/// 하나뿐인 강조색(바이올렛).
pub const ACCENT: u32 = 0x8c7bff;
pub const ACCENT_HOVER: u32 = 0x9d8eff;
/// 강조색 바탕 위 글자.
pub const ON_ACCENT: u32 = 0x0d0b1a;
pub const ACCENT_SOFT: u32 = 0xc7beff;
/// 지난 단계 막대.
pub const ACCENT_DIM: u32 = 0x5b52a3;

pub const BLUE: u32 = 0x62a6ff;
pub const GREEN: u32 = 0x47c58c;
pub const AMBER: u32 = 0xf2b24e;
pub const RED: u32 = 0xf26e70;
pub const TEAL: u32 = 0x3fc8c1;
pub const VIOLET: u32 = ACCENT;
pub const WHITE: u32 = 0xffffff;

/// 사람이 보낸 말풍선.
pub const HUMAN_BUBBLE: u32 = 0x262046;

pub const MONO: &str = "Menlo";

// ---------- 변경사항(diff)과 구문 강조 ----------

/// 더한 줄·지운 줄 바탕과 줄 번호 칸 바탕(조금 진하게).
pub const DIFF_ADD_BG: u32 = alpha(GREEN, 0.09);
pub const DIFF_DEL_BG: u32 = alpha(RED, 0.09);
pub const DIFF_ADD_GUTTER: u32 = alpha(GREEN, 0.17);
pub const DIFF_DEL_GUTTER: u32 = alpha(RED, 0.17);
/// 코드 기본 글자.
pub const CODE: u32 = 0xd5d9df;
pub const SYN_KEYWORD: u32 = 0xc3a6ff;
pub const SYN_STR: u32 = 0xe6c27f;
pub const SYN_COMMENT: u32 = 0x8b919b;
pub const SYN_NUM: u32 = 0xf2a47c;
pub const SYN_TYPE: u32 = 0x68d4c9;
pub const SYN_FUNC: u32 = 0x86b6ff;
pub const SYN_KEY: u32 = 0x8fcaf2;

/// `0xRRGGBB` 색에 투명도(0~1)를 붙여 `rgba()`에 넘길 값으로 만든다.
pub const fn alpha(color: u32, a: f32) -> u32 {
    let a = if a < 0. {
        0
    } else if a > 1. {
        255
    } else {
        (a * 255.0) as u32
    };
    (color << 8) | a
}

// ---------- 글자 크기(px) ----------

/// 화면 제목.
pub const FS_TITLE: f32 = 16.;
/// 패널 제목.
pub const FS_PANEL_TITLE: f32 = 17.;
/// 본문.
pub const FS_BODY: f32 = 14.;
/// 목록·버튼.
pub const FS_UI: f32 = 13.5;
pub const FS_SM: f32 = 13.;
/// 보조 글.
pub const FS_SUB: f32 = 12.5;
pub const FS_XS: f32 = 11.5;

// ---------- 움직임(ms) ----------

/// 메시지·타일이 나타날 때.
pub const MS_ENTER: u64 = 220;
/// 패널이 열릴 때.
pub const MS_PANEL: u64 = 200;
/// 겹쳐 뜨는 창(명령 팔레트·빠른 입력).
pub const MS_OVERLAY: u64 = 160;

pub fn status_color(status: &str) -> u32 {
    match CardStatus::parse(status) {
        Some(CardStatus::Working) => BLUE,
        Some(CardStatus::Blocked) => RED,
        Some(CardStatus::WaitingHuman) => AMBER,
        Some(CardStatus::Done) => GREEN,
        Some(CardStatus::Failed) => RED,
        Some(CardStatus::Idle) | None => FAINT,
    }
}

pub fn tone_color(tone: &str) -> u32 {
    match tone {
        "ok" => GREEN,
        "warn" => AMBER,
        "err" => RED,
        "info" => ACCENT,
        _ => MUTED,
    }
}

pub fn instance_color(state: &str) -> u32 {
    match InstanceState::parse(state) {
        Some(InstanceState::Busy) => BLUE,
        Some(InstanceState::Starting) => AMBER,
        Some(InstanceState::Idle) => GREEN,
        Some(InstanceState::Exited) | None => FAINT,
    }
}

/// 상태 알약의 (배경, 글자, 점) 색.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Idle,
    Work,
    Wait,
    Done,
    Err,
}

impl Tone {
    pub fn colors(self) -> (u32, u32, u32) {
        match self {
            Tone::Idle => (rgba_of(RAISED, 1.0), MUTED, FAINT),
            Tone::Work => (alpha(BLUE, 0.13), 0x9cc6ff, BLUE),
            Tone::Wait => (alpha(AMBER, 0.14), 0xffd08a, AMBER),
            Tone::Done => (alpha(GREEN, 0.13), 0x86e2b6, GREEN),
            Tone::Err => (alpha(RED, 0.14), 0xffadae, RED),
        }
    }
}

const fn rgba_of(c: u32, a: f32) -> u32 {
    alpha(c, a)
}

/// 프로젝트마다 고정된 색(사이드바 점, 보드 머리).
pub fn project_color(slug: &str) -> u32 {
    const P: [u32; 6] = [ACCENT, TEAL, BLUE, AMBER, 0xf472b6, 0x84cc16];
    let h = slug
        .bytes()
        .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    P[(h as usize) % P.len()]
}

#[cfg(test)]
mod contrast_tests {
    //! 기준 G11: 글자색과 면 색의 대비가 WCAG AA를 만족한다(회귀 방지).
    use super::*;

    fn luminance(c: u32) -> f64 {
        let ch = |shift: u32| {
            let v = ((c >> shift) & 0xff) as f64 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
    }

    fn ratio(a: u32, b: u32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// `alpha()`로 만든 반투명 색을 바탕 위에 섞은 결과.
    fn over(rgba: u32, bg: u32) -> u32 {
        let a = (rgba & 0xff) as f64 / 255.0;
        let fg = rgba >> 8;
        [16u32, 8, 0].iter().fold(0, |acc, s| {
            let f = ((fg >> s) & 0xff) as f64;
            let b = ((bg >> s) & 0xff) as f64;
            acc | (((f * a + b * (1.0 - a)).round() as u32) << s)
        })
    }

    const SURFACES: [(&str, u32); 7] = [
        ("BG", BG),
        ("SIDEBAR", SIDEBAR),
        ("PANEL", PANEL),
        ("SURF", SURF),
        ("RAISED", RAISED),
        ("HOVER", HOVER),
        ("HUMAN_BUBBLE", HUMAN_BUBBLE),
    ];

    #[test]
    fn text_meets_wcag_aa_on_every_surface() {
        // 본문과 보조 글(MUTED)은 4.5:1, 흐린 글(FAINT)과 색 글자는 3:1.
        let body = [("TEXT", TEXT), ("BODY", BODY), ("MUTED", MUTED)];
        let large = [
            ("FAINT", FAINT),
            ("ACCENT", ACCENT),
            ("BLUE", BLUE),
            ("GREEN", GREEN),
            ("AMBER", AMBER),
            ("RED", RED),
            ("TEAL", TEAL),
        ];
        for (sn, s) in SURFACES {
            for (tn, t) in body {
                let r = ratio(t, s);
                assert!(r >= 4.5, "{tn} on {sn}: {r:.2}");
            }
            for (tn, t) in large {
                let r = ratio(t, s);
                assert!(r >= 3.0, "{tn} on {sn}: {r:.2}");
            }
        }
        assert!(ratio(ON_ACCENT, ACCENT) >= 4.5);
    }

    #[test]
    fn code_colors_are_readable_on_diff_lines() {
        // 코드 글자는 파일 면(SURF)과 더한·지운 줄 바탕 위에서 4.5:1, 주석은 3:1.
        let code = [
            ("CODE", CODE),
            ("SYN_KEYWORD", SYN_KEYWORD),
            ("SYN_STR", SYN_STR),
            ("SYN_NUM", SYN_NUM),
            ("SYN_TYPE", SYN_TYPE),
            ("SYN_FUNC", SYN_FUNC),
            ("SYN_KEY", SYN_KEY),
        ];
        let bgs = [
            ("SURF", SURF),
            ("ADD", over(DIFF_ADD_BG, SURF)),
            ("DEL", over(DIFF_DEL_BG, SURF)),
        ];
        for (bn, b) in bgs {
            for (tn, t) in code {
                let r = ratio(t, b);
                assert!(r >= 4.5, "{tn} on {bn}: {r:.2}");
            }
            let r = ratio(SYN_COMMENT, b);
            assert!(r >= 3.0, "SYN_COMMENT on {bn}: {r:.2}");
            // 줄 번호(FAINT)는 진한 번호 칸 위에서도 3:1.
            for g in [DIFF_ADD_GUTTER, DIFF_DEL_GUTTER] {
                let r = ratio(FAINT, over(g, SURF));
                assert!(r >= 3.0, "FAINT on gutter: {r:.2}");
            }
        }
    }

    #[test]
    fn status_pills_are_readable() {
        for tone in [Tone::Idle, Tone::Work, Tone::Wait, Tone::Done, Tone::Err] {
            let (bg, fg, _) = tone.colors();
            for (sn, s) in SURFACES {
                let r = ratio(fg, over(bg, s));
                assert!(r >= 4.5, "{tone:?} pill on {sn}: {r:.2}");
            }
        }
    }
}
