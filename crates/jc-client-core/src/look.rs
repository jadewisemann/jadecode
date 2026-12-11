//! 외형: 테마(색 묶음), 강조색, 촘촘함, 글자 크기, 모서리, 글꼴, 줄 간격, 움직임.
//!
//! - 색: [`crate::theme`]의 색 상수는 값이 제이드(기본) 테마의 색이고, 화면은 그 값을 *토큰*으로
//!   쓴다. 그리기 직전에 [`map`]이 토큰 값을 지금 테마의 값으로 바꾼다(모르는 색은 그대로).
//!   투명도를 붙인 `0xRRGGBBAA`는 [`map_rgba`]가 색 부분만 바꾼다.
//! - 크기: 글자(`FS_*`)는 [`text_px`], 간격(`SP_*`)은 [`space_px`], 높이(`H_*`)는 [`height_px`],
//!   모서리(`R_*`)는 [`radius_px`]가 비율을 곱한다. 고정폭(코드) 글은 [`code_px`], 정해 둔 줄 높이는
//!   [`line_px`]·[`code_line_px`]. 기본값이면 값이 그대로다.
//! - 글꼴: 화면 글꼴([`UiFont`])은 셸 바깥 틀에 걸어 모든 글이 물려받고, 코드 글꼴([`MonoFont`])은
//!   고정폭 글마다 건다. 시스템 기본·기본이면 예전처럼 글꼴을 정하지 않거나 [`MONO_FAMILY`]를 쓴다.
//! - 지금 외형은 스레드마다 하나다([`apply`]로 바꾼다). nsh는 화면을 엔진 스레드 하나에서 만들고,
//!   시험은 앱마다 엔진 스레드가 따로라 서로 섞이지 않는다.
//!
//! 테마를 더하려면 [`Theme`]에 값을 하나 더하고 `key`·`name`·`palette`를 채운다. 색은 [`Base`]
//! 몇 개만 정하면 [`derive`]가 나머지(올린 면, 부드러운 상태색, 강조색 묶음…)를 만든다.

use crate::theme::*;
use std::cell::{Cell, RefCell};

// =====================================================================
// 색 묶음
// =====================================================================

/// 테마 하나의 모든 색. 칸마다 `theme`의 같은 이름 토큰을 대신한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: u32,
    pub sidebar: u32,
    pub panel: u32,
    /// `SURF`(=`INPUT`).
    pub surf: u32,
    /// `RAISED`(=`SELECTED`).
    pub raised: u32,
    pub hover: u32,
    pub line: u32,
    pub line2: u32,
    pub line_hover: u32,
    pub text: u32,
    pub body: u32,
    pub muted: u32,
    pub faint: u32,
    /// `ACCENT`(=`VIOLET`).
    pub accent: u32,
    pub accent_hover: u32,
    pub on_accent: u32,
    pub accent_soft: u32,
    pub accent_dim: u32,
    pub accent_press: u32,
    pub accent_surf: u32,
    pub line_accent: u32,
    pub human_bubble: u32,
    pub blue: u32,
    pub green: u32,
    pub amber: u32,
    pub red: u32,
    pub teal: u32,
    pub pink: u32,
    pub lime: u32,
    pub white: u32,
    pub tint: u32,
    pub shadow: u32,
    pub overlay: u32,
    pub popover: u32,
    pub scrim: u32,
    pub on_amber: u32,
    pub amber_tint: u32,
    pub blue_soft: u32,
    pub amber_soft: u32,
    pub green_soft: u32,
    pub red_soft: u32,
    pub done_soft: u32,
    pub green_hover: u32,
    pub green_press: u32,
    pub red_hover: u32,
    pub red_press: u32,
    pub red_line: u32,
}

/// 토큰 수([`Palette::entries`]의 길이).
pub const TOKEN_COUNT: usize = 47;

impl Palette {
    /// (토큰 값, 이 테마의 값) 짝. 토큰은 `theme`의 상수다.
    pub fn entries(&self) -> [(u32, u32); TOKEN_COUNT] {
        [
            (BG, self.bg),
            (SIDEBAR, self.sidebar),
            (PANEL, self.panel),
            (SURF, self.surf),
            (RAISED, self.raised),
            (HOVER, self.hover),
            (LINE, self.line),
            (LINE2, self.line2),
            (LINE_HOVER, self.line_hover),
            (TEXT, self.text),
            (BODY, self.body),
            (MUTED, self.muted),
            (FAINT, self.faint),
            (ACCENT, self.accent),
            (ACCENT_HOVER, self.accent_hover),
            (ON_ACCENT, self.on_accent),
            (ACCENT_SOFT, self.accent_soft),
            (ACCENT_DIM, self.accent_dim),
            (ACCENT_PRESS, self.accent_press),
            (ACCENT_SURF, self.accent_surf),
            (LINE_ACCENT, self.line_accent),
            (HUMAN_BUBBLE, self.human_bubble),
            (BLUE, self.blue),
            (GREEN, self.green),
            (AMBER, self.amber),
            (RED, self.red),
            (TEAL, self.teal),
            (PINK, self.pink),
            (LIME, self.lime),
            (WHITE, self.white),
            (TINT, self.tint),
            (SHADOW, self.shadow),
            (OVERLAY, self.overlay),
            (POPOVER, self.popover),
            (SCRIM, self.scrim),
            (ON_AMBER, self.on_amber),
            (AMBER_TINT, self.amber_tint),
            (BLUE_SOFT, self.blue_soft),
            (AMBER_SOFT, self.amber_soft),
            (GREEN_SOFT, self.green_soft),
            (RED_SOFT, self.red_soft),
            (DONE_SOFT, self.done_soft),
            (GREEN_HOVER, self.green_hover),
            (GREEN_PRESS, self.green_press),
            (RED_HOVER, self.red_hover),
            (RED_PRESS, self.red_press),
            (RED_LINE, self.red_line),
        ]
    }

    /// 토큰 `c`의 이 테마 색(모르는 색은 그대로).
    pub fn get(&self, c: u32) -> u32 {
        let c = c & 0xffffff;
        self.entries()
            .iter()
            .find(|(k, _)| *k == c)
            .map_or(c, |(_, v)| *v)
    }

    /// 강조색 묶음(강조색, 올림·누름, 위 글자, 부드러운 글자, 옅은 면, 테두리, 사람 말풍선)을
    /// `accent`로 다시 만든다.
    pub fn with_accent(mut self, accent: u32, light: bool) -> Self {
        let a = accent;
        self.accent = a;
        if light {
            self.accent_hover = mix(a, 0x000000, 0.10);
            self.accent_press = mix(a, 0x000000, 0.20);
            self.accent_soft = mix(a, 0x000000, 0.30);
            self.accent_surf = mix(self.surf, a, 0.08);
            self.human_bubble = bubble(self.surf, a, 0.13, self.text);
        } else {
            self.accent_hover = mix(a, 0xffffff, 0.12);
            self.accent_press = mix(a, 0x000000, 0.10);
            self.accent_soft = mix(a, 0xffffff, 0.45);
            self.accent_surf = mix(self.surf, a, 0.06);
            self.human_bubble = bubble(self.raised, a, 0.20, self.text);
        }
        self.on_accent = readable_on(a);
        self.accent_dim = mix(a, self.bg, 0.45);
        self.line_accent = mix(self.line, a, 0.35);
        self
    }
}

/// 사람 말풍선: `base`에 강조색을 `t`만큼 섞되, 글(`text`)이 읽히도록 덜 섞는다.
fn bubble(base: u32, accent: u32, t: f32, text: u32) -> u32 {
    let mut t = t;
    while t > 0.04 && contrast(text, mix(base, accent, t)) < 7.5 {
        t -= 0.02;
    }
    mix(base, accent, t)
}

/// 제이드(기본): `theme` 상수 그대로.
pub const JADE: Palette = Palette {
    bg: BG,
    sidebar: SIDEBAR,
    panel: PANEL,
    surf: SURF,
    raised: RAISED,
    hover: HOVER,
    line: LINE,
    line2: LINE2,
    line_hover: LINE_HOVER,
    text: TEXT,
    body: BODY,
    muted: MUTED,
    faint: FAINT,
    accent: ACCENT,
    accent_hover: ACCENT_HOVER,
    on_accent: ON_ACCENT,
    accent_soft: ACCENT_SOFT,
    accent_dim: ACCENT_DIM,
    accent_press: ACCENT_PRESS,
    accent_surf: ACCENT_SURF,
    line_accent: LINE_ACCENT,
    human_bubble: HUMAN_BUBBLE,
    blue: BLUE,
    green: GREEN,
    amber: AMBER,
    red: RED,
    teal: TEAL,
    pink: PINK,
    lime: LIME,
    white: WHITE,
    tint: TINT,
    shadow: SHADOW,
    overlay: OVERLAY,
    popover: POPOVER,
    scrim: SCRIM,
    on_amber: ON_AMBER,
    amber_tint: AMBER_TINT,
    blue_soft: BLUE_SOFT,
    amber_soft: AMBER_SOFT,
    green_soft: GREEN_SOFT,
    red_soft: RED_SOFT,
    done_soft: DONE_SOFT,
    green_hover: GREEN_HOVER,
    green_press: GREEN_PRESS,
    red_hover: RED_HOVER,
    red_press: RED_PRESS,
    red_line: RED_LINE,
};

/// 테마를 만드는 데 정하는 색. 나머지는 [`derive`]가 만든다.
#[derive(Debug, Clone, Copy)]
pub struct Base {
    /// 밝은 테마인가(글이 어둡다).
    pub light: bool,
    pub bg: u32,
    pub sidebar: u32,
    pub panel: u32,
    pub surf: u32,
    pub raised: u32,
    pub hover: u32,
    pub line: u32,
    pub line2: u32,
    pub text: u32,
    pub body: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub blue: u32,
    pub green: u32,
    pub amber: u32,
    pub red: u32,
    pub teal: u32,
}

/// [`Base`]로 테마의 모든 색을 만든다.
pub fn derive(b: Base) -> Palette {
    let (toward, away) = if b.light {
        (0x000000, 0xffffff)
    } else {
        (0xffffff, 0x000000)
    };
    // 어두운 테마에서는 밝게, 밝은 테마에서는 어둡게 한 "부드러운" 글자색.
    let soft = |c: u32| {
        if b.light {
            mix(c, 0x000000, 0.30)
        } else {
            mix(c, 0xffffff, 0.45)
        }
    };
    let p = Palette {
        bg: b.bg,
        sidebar: b.sidebar,
        panel: b.panel,
        surf: b.surf,
        raised: b.raised,
        hover: b.hover,
        line: b.line,
        line2: b.line2,
        line_hover: mix(b.line2, b.text, 0.10),
        text: b.text,
        body: b.body,
        muted: b.muted,
        faint: b.faint,
        // 강조색 묶음은 아래 `with_accent`가 채운다.
        accent: b.accent,
        accent_hover: b.accent,
        on_accent: b.accent,
        accent_soft: b.accent,
        accent_dim: b.accent,
        accent_press: b.accent,
        accent_surf: b.accent,
        line_accent: b.accent,
        human_bubble: b.accent,
        blue: b.blue,
        green: b.green,
        amber: b.amber,
        red: b.red,
        teal: b.teal,
        pink: if b.light { 0xc8457f } else { PINK },
        lime: if b.light { 0x5c8f0a } else { LIME },
        white: WHITE,
        tint: if b.light { 0x000000 } else { 0xffffff },
        shadow: if b.light { 0x1c2233 } else { 0x000000 },
        overlay: if b.light {
            b.surf
        } else {
            mix(b.surf, b.raised, 0.35)
        },
        popover: if b.light {
            b.surf
        } else {
            mix(b.raised, b.hover, 0.5)
        },
        scrim: if b.light {
            0x10131a
        } else {
            mix(b.bg, 0x000000, 0.5)
        },
        on_amber: readable_on(b.amber),
        amber_tint: mix(b.surf, b.amber, if b.light { 0.10 } else { 0.06 }),
        blue_soft: soft(b.blue),
        amber_soft: soft(b.amber),
        green_soft: soft(b.green),
        red_soft: soft(b.red),
        done_soft: mix(b.green, toward, if b.light { 0.25 } else { 0.35 }),
        green_hover: mix(b.green, toward, 0.12),
        green_press: mix(b.green, away, 0.12),
        red_hover: mix(b.red, toward, 0.12),
        red_press: mix(b.red, away, 0.12),
        red_line: mix(b.surf, b.red, if b.light { 0.45 } else { 0.30 }),
    };
    p.with_accent(b.accent, b.light)
}

// =====================================================================
// 테마
// =====================================================================

/// 고를 수 있는 테마.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Theme {
    /// 기본: 어두운 바탕, 바이올렛 강조.
    #[default]
    Jade,
    /// 짙은 남색 바탕, 청록 강조(Orca 풍).
    Midnight,
    /// 중립 회색, 파랑 강조(Cursor 풍).
    Graphite,
    /// 차가운 청회색.
    Nord,
    /// 따뜻한 어두운 색, 호박색 강조.
    Dusk,
    /// 깨끗한 밝은 색, 바이올렛 강조.
    Light,
    /// 따뜻한 종이색, 먹색 글, 초록 강조.
    Paper,
    /// 검정·흰색, 굵은 테두리, 노랑 강조.
    Contrast,
}

impl Theme {
    pub const ALL: [Theme; 8] = [
        Theme::Jade,
        Theme::Midnight,
        Theme::Graphite,
        Theme::Nord,
        Theme::Dusk,
        Theme::Light,
        Theme::Paper,
        Theme::Contrast,
    ];

    /// 설정 파일·시험 id에 쓰는 짧은 영어 이름.
    pub fn key(self) -> &'static str {
        match self {
            Theme::Jade => "jade",
            Theme::Midnight => "midnight",
            Theme::Graphite => "graphite",
            Theme::Nord => "nord",
            Theme::Dusk => "dusk",
            Theme::Light => "light",
            Theme::Paper => "paper",
            Theme::Contrast => "contrast",
        }
    }

    /// 화면에 보이는 이름.
    pub fn name(self) -> &'static str {
        match self {
            Theme::Jade => "제이드",
            Theme::Midnight => "미드나이트",
            Theme::Graphite => "그래파이트",
            Theme::Nord => "노르딕",
            Theme::Dusk => "더스크",
            Theme::Light => "라이트",
            Theme::Paper => "페이퍼",
            Theme::Contrast => "고대비",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 다음 테마(끝에서 처음으로 돈다).
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// 밝은 바탕인가.
    pub fn is_light(self) -> bool {
        matches!(self, Theme::Light | Theme::Paper)
    }

    /// 이 테마의 색(강조색 바꾸기 전).
    pub fn palette(self) -> Palette {
        match self {
            Theme::Jade => JADE,
            Theme::Midnight => derive(Base {
                light: false,
                bg: 0x0a0e14,
                sidebar: 0x0c1119,
                panel: 0x0e141d,
                surf: 0x111823,
                raised: 0x18212e,
                hover: 0x1e2938,
                line: 0x1c2533,
                line2: 0x283446,
                text: 0xe6edf5,
                body: 0xd8e1ec,
                muted: 0x9aa8ba,
                faint: 0x748398,
                accent: 0x2dd4bf,
                blue: 0x5ca8ff,
                green: 0x4cd496,
                amber: 0xf5b94f,
                red: 0xff6b7a,
                teal: 0x38bdf8,
            }),
            Theme::Graphite => derive(Base {
                light: false,
                bg: 0x181818,
                sidebar: 0x1c1c1c,
                panel: 0x1f1f1f,
                surf: 0x222222,
                raised: 0x2a2a2a,
                hover: 0x313131,
                line: 0x2c2c2c,
                line2: 0x3a3a3a,
                text: 0xe6e6e6,
                body: 0xd6d6d6,
                muted: 0xa3a3a3,
                faint: 0x808080,
                accent: 0x4c9df3,
                blue: 0x6cb6ff,
                green: 0x4ec98f,
                amber: 0xe8b45a,
                red: 0xf0706d,
                teal: 0x4fc1c0,
            }),
            Theme::Nord => derive(Base {
                light: false,
                bg: 0x242933,
                sidebar: 0x272c36,
                panel: 0x2a303b,
                surf: 0x2e3440,
                raised: 0x353c4a,
                hover: 0x3d4555,
                line: 0x3b4252,
                line2: 0x4c566a,
                text: 0xeceff4,
                body: 0xe5e9f0,
                muted: 0xbcc4d2,
                faint: 0x98a3b6,
                accent: 0x88c0d0,
                blue: 0x81a1c1,
                green: 0xa3be8c,
                amber: 0xebcb8b,
                red: 0xd57780,
                teal: 0x8fbcbb,
            }),
            Theme::Dusk => derive(Base {
                light: false,
                bg: 0x141110,
                sidebar: 0x181412,
                panel: 0x1b1714,
                surf: 0x201b17,
                raised: 0x28221d,
                hover: 0x302922,
                line: 0x2f2720,
                line2: 0x3d332a,
                text: 0xf1e9e1,
                body: 0xe7ddd3,
                muted: 0xb5a699,
                faint: 0x8f8074,
                accent: 0xf0a94a,
                blue: 0x7fa9e0,
                green: 0x8cc58a,
                amber: 0xf2c063,
                red: 0xf07a66,
                teal: 0x6cc4b0,
            }),
            Theme::Light => derive(Base {
                light: true,
                bg: 0xf6f6f8,
                sidebar: 0xeeeef2,
                panel: 0xfafafb,
                surf: 0xffffff,
                raised: 0xefeff3,
                hover: 0xe6e6ec,
                line: 0xe1e1e7,
                line2: 0xcfcfd8,
                text: 0x16171c,
                body: 0x23252c,
                muted: 0x575b66,
                faint: 0x737783,
                accent: 0x6a55e0,
                blue: 0x2f6fde,
                green: 0x1f8f57,
                amber: 0xc27c14,
                red: 0xd23f46,
                teal: 0x0f8a84,
            }),
            Theme::Paper => derive(Base {
                light: true,
                bg: 0xf4f1ea,
                sidebar: 0xece8de,
                panel: 0xf8f6f0,
                surf: 0xfcfaf5,
                raised: 0xefebe1,
                hover: 0xe6e1d5,
                line: 0xe0dacd,
                line2: 0xcdc5b4,
                text: 0x1f1d1a,
                body: 0x2b2824,
                muted: 0x5c574e,
                faint: 0x7a7367,
                accent: 0x2f7d4f,
                blue: 0x2d63b8,
                green: 0x2a8a50,
                amber: 0xb5741a,
                red: 0xbf3a2c,
                teal: 0x1d7f7a,
            }),
            Theme::Contrast => derive(Base {
                light: false,
                bg: 0x000000,
                sidebar: 0x050505,
                panel: 0x0a0a0a,
                surf: 0x0e0e0e,
                raised: 0x1c1c1c,
                hover: 0x2a2a2a,
                line: 0x6b6b6b,
                line2: 0x9a9a9a,
                text: 0xffffff,
                body: 0xf7f7f7,
                muted: 0xd6d6d6,
                faint: 0xb8b8b8,
                accent: 0xffd60a,
                blue: 0x6cb4ff,
                green: 0x3ee08f,
                amber: 0xffb020,
                red: 0xff6161,
                teal: 0x2ee6d6,
            }),
        }
    }
}

// =====================================================================
// 나머지 설정
// =====================================================================

/// 강조색 바꾸기. `Theme`이면 테마가 정한 색.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Accent {
    #[default]
    Theme,
    Violet,
    Blue,
    Teal,
    Green,
    Amber,
    Pink,
    Red,
}

impl Accent {
    pub const ALL: [Accent; 8] = [
        Accent::Theme,
        Accent::Violet,
        Accent::Blue,
        Accent::Teal,
        Accent::Green,
        Accent::Amber,
        Accent::Pink,
        Accent::Red,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Accent::Theme => "theme",
            Accent::Violet => "violet",
            Accent::Blue => "blue",
            Accent::Teal => "teal",
            Accent::Green => "green",
            Accent::Amber => "amber",
            Accent::Pink => "pink",
            Accent::Red => "red",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Accent::Theme => "테마 기본",
            Accent::Violet => "바이올렛",
            Accent::Blue => "파랑",
            Accent::Teal => "청록",
            Accent::Green => "초록",
            Accent::Amber => "호박",
            Accent::Pink => "분홍",
            Accent::Red => "빨강",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 밝은/어두운 바탕에 맞춘 색. `Theme`이면 `None`.
    pub fn color(self, light: bool) -> Option<u32> {
        let (dark, lit) = match self {
            Accent::Theme => return None,
            Accent::Violet => (0x8c7bff, 0x6a55e0),
            Accent::Blue => (0x5b9dff, 0x2f6fde),
            Accent::Teal => (0x3cc8c0, 0x0f7f79),
            Accent::Green => (0x4cc38a, 0x1d8250),
            Accent::Amber => (0xf2b24e, 0xb87516),
            Accent::Pink => (0xf472b6, 0xc23d7a),
            Accent::Red => (0xf26e70, 0xcc3b42),
        };
        Some(if light { lit } else { dark })
    }
}

/// 간격·높이(촘촘 / 편안 / 넉넉).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    /// 간격과 단추를 넉넉하게(손가락으로 누르기 편하다).
    Spacious,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Compact, Density::Comfortable, Density::Spacious];

    pub fn key(self) -> &'static str {
        match self {
            Density::Compact => "compact",
            Density::Comfortable => "comfortable",
            Density::Spacious => "spacious",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Density::Compact => "촘촘",
            Density::Comfortable => "편안",
            Density::Spacious => "넉넉",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }
}

/// 글자 크기의 이름 붙은 단계. 값은 [`Look::text_pct`]의 백분율이고, 그 사이 값(5% 단위)도 고를 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextSize {
    Small,
    #[default]
    Normal,
    Large,
}

impl TextSize {
    pub const ALL: [TextSize; 3] = [TextSize::Small, TextSize::Normal, TextSize::Large];

    pub fn key(self) -> &'static str {
        match self {
            TextSize::Small => "small",
            TextSize::Normal => "normal",
            TextSize::Large => "large",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TextSize::Small => "작게",
            TextSize::Normal => "보통",
            TextSize::Large => "크게",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 이 단계의 글자 크기(%). 예전의 작게(0.92배)는 가장 가까운 90%로 옮겼다.
    pub fn pct(self) -> u8 {
        match self {
            TextSize::Small => 90,
            TextSize::Normal => 100,
            TextSize::Large => 110,
        }
    }

    /// 백분율이 이름 붙은 단계와 같으면 그 단계.
    pub fn from_pct(pct: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.pct() == pct)
    }
}

/// 글자 크기(%)의 범위와 한 칸.
pub const TEXT_MIN: u8 = 85;
pub const TEXT_MAX: u8 = 130;
/// 코드 글자 크기(%, 글자 크기에 한 번 더 곱한다)의 범위.
pub const CODE_MIN: u8 = 80;
pub const CODE_MAX: u8 = 130;
/// 크기를 한 번에 바꾸는 칸(%).
pub const PCT_STEP: u8 = 5;

/// `pct`를 `min..=max` 안의 5% 단위로 맞춘다.
pub fn snap_pct(pct: i32, min: u8, max: u8) -> u8 {
    let step = PCT_STEP as i32;
    // 먼저 범위 안으로(손으로 고친 파일의 아주 큰 값이 곱셈에서 넘치지 않게).
    let pct = pct.clamp(min as i32, max as i32);
    let p = ((pct as f32 / step as f32).round() as i32) * step;
    p.clamp(min as i32, max as i32) as u8
}

/// 모서리 모양.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Corners {
    Round,
    #[default]
    Normal,
    Square,
}

impl Corners {
    pub const ALL: [Corners; 3] = [Corners::Round, Corners::Normal, Corners::Square];

    pub fn key(self) -> &'static str {
        match self {
            Corners::Round => "round",
            Corners::Normal => "normal",
            Corners::Square => "square",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Corners::Round => "둥글게",
            Corners::Normal => "보통",
            Corners::Square => "각지게",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }
}

/// 줄 간격(좁게 / 보통 / 넓게). 보통은 글꼴이 정한 줄 높이 그대로다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Leading {
    Tight,
    #[default]
    Normal,
    Relaxed,
}

impl Leading {
    pub const ALL: [Leading; 3] = [Leading::Tight, Leading::Normal, Leading::Relaxed];

    pub fn key(self) -> &'static str {
        match self {
            Leading::Tight => "tight",
            Leading::Normal => "normal",
            Leading::Relaxed => "relaxed",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Leading::Tight => "좁게",
            Leading::Normal => "보통",
            Leading::Relaxed => "넓게",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 줄 높이를 정해 둔 글(`line_height(px(..))`)에 곱하는 비율.
    pub fn scale(self) -> f32 {
        match self {
            Leading::Tight => 0.9,
            Leading::Normal => 1.0,
            Leading::Relaxed => 1.15,
        }
    }

    /// 줄 높이를 정하지 않은 글이 셸에서 물려받는 줄 높이(글자 크기의 배수). 보통은 `None`(글꼴 그대로).
    pub fn multiple(self) -> Option<f32> {
        match self {
            Leading::Tight => Some(1.2),
            Leading::Normal => None,
            Leading::Relaxed => Some(1.55),
        }
    }
}

/// 움직임(시스템 따름 / 줄이기 / 끄기).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionPref {
    /// 기기의 "동작 줄이기" 설정을 따른다(예전 그대로).
    #[default]
    System,
    /// 밀리고 커지는 움직임을 없애고 짧게 흐려지는 것과 색 바뀜만 남긴다.
    Reduce,
    /// 모든 움직임과 전환을 끈다.
    Off,
}

impl MotionPref {
    pub const ALL: [MotionPref; 3] = [MotionPref::System, MotionPref::Reduce, MotionPref::Off];

    pub fn key(self) -> &'static str {
        match self {
            MotionPref::System => "system",
            MotionPref::Reduce => "reduce",
            MotionPref::Off => "off",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MotionPref::System => "시스템 따름",
            MotionPref::Reduce => "줄이기",
            MotionPref::Off => "끄기",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }
}

// =====================================================================
// 글꼴
// =====================================================================

/// 직접 적은 글꼴 이름(CSS처럼 쉼표로 여럿을 적을 수 있다). 외형 한 벌([`Look`])을 `Copy`로 가볍게
/// 넘기려고 이름을 한 번만 붙잡아 둔다(같은 이름은 다시 붙잡지 않는다. 적은 이름 수만큼만 남는다).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontName(&'static str);

impl FontName {
    /// 가장 긴 이름(글자 수).
    pub const MAX_CHARS: usize = 120;

    /// 앞뒤 빈칸을 지우고, 쓸 수 없는 글자(`[]{}<>;\`·제어 문자)를 버린 이름. 비면 `None`.
    pub fn new(s: &str) -> Option<FontName> {
        let clean: String = s
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '[' | ']' | '{' | '}' | '<' | '>' | ';' | '\\')
            })
            .take(Self::MAX_CHARS)
            .collect();
        // 쉼표로 나눈 이름마다 앞뒤 빈칸을 지우고 빈 이름은 버린다.
        let parts: Vec<&str> = clean
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.chars().all(|c| c == '"' || c == '\''))
            .collect();
        if parts.is_empty() {
            return None;
        }
        let name = parts.join(", ");
        static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = names.iter().find(|n| **n == name) {
            return Some(FontName(n));
        }
        let leaked: &'static str = Box::leak(name.into_boxed_str());
        names.push(leaked);
        Some(FontName(leaked))
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Debug for FontName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontName({:?})", self.0)
    }
}

/// 앱에 들어 있는 글꼴(어느 기기에서나 같다). 고를 때나 외형 탭을 열 때(견본) 등록한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bundled {
    /// Pretendard(가변 굵기, SIL OFL 1.1).
    Pretendard,
    /// JetBrains Mono(가변 굵기, SIL OFL 1.1).
    JetBrainsMono,
}

impl Bundled {
    /// 앱에 든 글꼴 모두.
    pub const ALL: [Bundled; 2] = [Bundled::Pretendard, Bundled::JetBrainsMono];
}

/// 화면 글꼴. 시스템 기본이면 글꼴을 정하지 않는다(예전 그대로).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiFont {
    #[default]
    System,
    Pretendard,
    NotoSansKr,
    AppleSdGothic,
    NanumGothic,
    IbmPlexSansKr,
    /// 직접 적은 이름.
    Custom(FontName),
}

/// 화면 글꼴 목록의 끝(없으면 시스템 글꼴).
pub const UI_FALLBACK: &str = "system-ui";

impl UiFont {
    /// 고를 수 있는 글꼴(직접 입력 빼고).
    pub const LIST: [UiFont; 6] = [
        UiFont::System,
        UiFont::Pretendard,
        UiFont::NotoSansKr,
        UiFont::AppleSdGothic,
        UiFont::NanumGothic,
        UiFont::IbmPlexSansKr,
    ];

    pub fn key(self) -> &'static str {
        match self {
            UiFont::System => "system",
            UiFont::Pretendard => "pretendard",
            UiFont::NotoSansKr => "noto-sans-kr",
            UiFont::AppleSdGothic => "apple-sd-gothic",
            UiFont::NanumGothic => "nanum-gothic",
            UiFont::IbmPlexSansKr => "ibm-plex-sans-kr",
            UiFont::Custom(_) => "custom",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            UiFont::System => "시스템 기본",
            UiFont::Pretendard => "Pretendard",
            UiFont::NotoSansKr => "Noto Sans KR",
            UiFont::AppleSdGothic => "Apple SD 산돌고딕 Neo",
            UiFont::NanumGothic => "나눔고딕",
            UiFont::IbmPlexSansKr => "IBM Plex Sans KR",
            UiFont::Custom(n) => n.as_str(),
        }
    }

    /// 한 줄 설명(외형 탭).
    pub fn note(self) -> &'static str {
        match self {
            UiFont::System => "기기가 정한 글꼴",
            UiFont::Pretendard => "앱에 들어 있음",
            UiFont::NotoSansKr => "Linux·Android에 흔함",
            UiFont::AppleSdGothic => "macOS·iOS 기본 한글 글꼴",
            UiFont::NanumGothic => "설치해서 쓰는 한글 글꼴",
            UiFont::IbmPlexSansKr => "설치해서 쓰는 한글 글꼴",
            UiFont::Custom(_) => "직접 적은 이름",
        }
    }

    /// 셸에 거는 글꼴 목록(CSS처럼 앞에서부터 찾는다). 시스템 기본이면 `None`(정하지 않는다).
    pub fn family(self) -> Option<String> {
        let head = match self {
            UiFont::System => return None,
            UiFont::Pretendard => "\"Pretendard Variable\", Pretendard",
            UiFont::NotoSansKr => "\"Noto Sans KR\", \"Noto Sans CJK KR\"",
            UiFont::AppleSdGothic => "\"Apple SD Gothic Neo\"",
            UiFont::NanumGothic => "NanumGothic, \"Nanum Gothic\", 나눔고딕",
            UiFont::IbmPlexSansKr => "\"IBM Plex Sans KR\"",
            UiFont::Custom(n) => n.as_str(),
        };
        Some(format!("{head}, {UI_FALLBACK}"))
    }

    /// 앱에 들어 있는 글꼴이면 그 글꼴.
    pub fn bundled(self) -> Option<Bundled> {
        matches!(self, UiFont::Pretendard).then_some(Bundled::Pretendard)
    }

    /// 설정 파일에 두는 값(`custom:<이름>`도).
    pub fn to_pref(self) -> String {
        match self {
            UiFont::Custom(n) => format!("custom:{}", n.as_str()),
            f => f.key().to_string(),
        }
    }

    /// [`Self::to_pref`]의 값을 읽는다. 모르는 값은 `None`.
    pub fn from_pref(s: &str) -> Option<Self> {
        if let Some(n) = s.strip_prefix("custom:") {
            return FontName::new(n).map(UiFont::Custom);
        }
        Self::LIST.into_iter().find(|f| f.key() == s)
    }
}

/// 코드 글꼴(diff·로그·경로·명령처럼 고정폭으로 쓰는 글). 기본은 예전 그대로 [`MONO_FAMILY`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MonoFont {
    #[default]
    Default,
    JetBrainsMono,
    D2Coding,
    SfMono,
    FiraCode,
    NotoSansMono,
    /// 직접 적은 이름.
    Custom(FontName),
}

impl MonoFont {
    /// 고를 수 있는 글꼴(직접 입력 빼고).
    pub const LIST: [MonoFont; 6] = [
        MonoFont::Default,
        MonoFont::JetBrainsMono,
        MonoFont::D2Coding,
        MonoFont::SfMono,
        MonoFont::FiraCode,
        MonoFont::NotoSansMono,
    ];

    pub fn key(self) -> &'static str {
        match self {
            MonoFont::Default => "default",
            MonoFont::JetBrainsMono => "jetbrains-mono",
            MonoFont::D2Coding => "d2coding",
            MonoFont::SfMono => "sf-mono",
            MonoFont::FiraCode => "fira-code",
            MonoFont::NotoSansMono => "noto-sans-mono",
            MonoFont::Custom(_) => "custom",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MonoFont::Default => "기본",
            MonoFont::JetBrainsMono => "JetBrains Mono",
            MonoFont::D2Coding => "D2Coding",
            MonoFont::SfMono => "SF Mono",
            MonoFont::FiraCode => "Fira Code",
            MonoFont::NotoSansMono => "Noto Sans Mono",
            MonoFont::Custom(n) => n.as_str(),
        }
    }

    /// 한 줄 설명(외형 탭).
    pub fn note(self) -> &'static str {
        match self {
            MonoFont::Default => "Menlo, 없으면 시스템 고정폭",
            MonoFont::JetBrainsMono => "앱에 들어 있음",
            MonoFont::D2Coding => "한글 폭이 맞는 코딩 글꼴",
            MonoFont::SfMono => "macOS·iOS 시스템 고정폭",
            MonoFont::FiraCode => "설치해서 쓰는 코딩 글꼴",
            MonoFont::NotoSansMono => "Linux·Android에 흔함",
            MonoFont::Custom(_) => "직접 적은 이름",
        }
    }

    /// 고정폭 글에 거는 글꼴 목록. 기본이면 [`MONO_FAMILY`] 그대로, 그 밖은 앞에 이름을 붙인다(SF Mono는
    /// `ui-monospace`를 Menlo 앞에 둔 목록).
    pub fn family(self) -> std::borrow::Cow<'static, str> {
        let head = match self {
            MonoFont::Default => return std::borrow::Cow::Borrowed(MONO_FAMILY),
            // macOS는 SF Mono를 이름으로 내놓지 않는 일이 많다: `ui-monospace`(macOS·iOS에서 SF Mono)를
            // Menlo보다 앞에 둔다.
            MonoFont::SfMono => {
                return std::borrow::Cow::Borrowed(
                    "\"SF Mono\", SFMono-Regular, ui-monospace, Menlo",
                );
            }
            MonoFont::JetBrainsMono => "\"JetBrains Mono\"",
            MonoFont::D2Coding => "D2Coding, \"D2Coding ligature\"",
            MonoFont::FiraCode => "\"Fira Code\"",
            MonoFont::NotoSansMono => "\"Noto Sans Mono\", \"Noto Sans Mono CJK KR\"",
            MonoFont::Custom(n) => n.as_str(),
        };
        std::borrow::Cow::Owned(format!("{head}, {MONO_FAMILY}"))
    }

    /// 앱에 들어 있는 글꼴이면 그 글꼴.
    pub fn bundled(self) -> Option<Bundled> {
        matches!(self, MonoFont::JetBrainsMono).then_some(Bundled::JetBrainsMono)
    }

    /// 설정 파일에 두는 값(`custom:<이름>`도).
    pub fn to_pref(self) -> String {
        match self {
            MonoFont::Custom(n) => format!("custom:{}", n.as_str()),
            f => f.key().to_string(),
        }
    }

    /// [`Self::to_pref`]의 값을 읽는다. 모르는 값은 `None`.
    pub fn from_pref(s: &str) -> Option<Self> {
        if let Some(n) = s.strip_prefix("custom:") {
            return FontName::new(n).map(MonoFont::Custom);
        }
        Self::LIST.into_iter().find(|f| f.key() == s)
    }
}

/// 글꼴 목록의 첫 이름(따옴표를 뗀 것). 설치되었는지 재 볼 때 쓴다.
pub fn first_family(list: &str) -> &str {
    list.split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['"', '\''])
}

/// CSS의 일반 글꼴 이름인가(`monospace`, `system-ui`…). 설치 여부를 물을 수 없는 이름이다.
pub fn is_generic_family(name: &str) -> bool {
    const GENERIC: [&str; 14] = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
        "ui-serif",
        "ui-sans-serif",
        "ui-monospace",
        "ui-rounded",
        "math",
        "emoji",
        "fangsong",
        "-apple-system",
    ];
    GENERIC.iter().any(|g| name.eq_ignore_ascii_case(g))
}

/// 데스크톱 화면 배치(휴대폰은 늘 같은 모양이다). 외형([`Look`])과 따로 둔다: 색·크기를 바꿔도
/// 배치는 그대로고, 배치를 바꿔도 색은 그대로다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Layout {
    /// 사이드바 + 화면 + 오른쪽 카드 패널(예전 그대로).
    #[default]
    Classic,
    /// Orca 풍: 아이콘 줄 · 프로젝트→카드 나무 · 가운데 카드 대화(탭) · 오른쪽 변경사항 · 아래 상태 줄.
    Worktree,
    /// Cursor Projects 풍: 프로젝트 목록 · 가운데 오케스트레이터 대화 · 오른쪽 작업 목록.
    Project,
    /// 보드를 넓게: 아이콘 줄만 두고 카드 패널은 위에 겹쳐 연다.
    Focus,
}

impl Layout {
    pub const ALL: [Layout; 4] = [
        Layout::Classic,
        Layout::Worktree,
        Layout::Project,
        Layout::Focus,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Layout::Classic => "classic",
            Layout::Worktree => "worktree",
            Layout::Project => "project",
            Layout::Focus => "focus",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Layout::Classic => "기본",
            Layout::Worktree => "워크트리형",
            Layout::Project => "프로젝트형",
            Layout::Focus => "집중형",
        }
    }

    /// 한 줄 설명(외형 탭).
    pub fn desc(self) -> &'static str {
        match self {
            Layout::Classic => "사이드바 · 화면 · 카드 패널",
            Layout::Worktree => "Orca 풍 · 카드 나무 · 탭 · 변경사항",
            Layout::Project => "Cursor Projects 풍 · 대화 먼저",
            Layout::Focus => "보드를 넓게 · 아이콘 줄",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 다음 배치(명령 팔레트 "레이아웃 바꾸기").
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// 외형 설정 한 벌. 기본값이면 예전 화면과 같다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Look {
    pub theme: Theme,
    pub accent: Accent,
    pub density: Density,
    /// 글자 크기(%, [`TEXT_MIN`]~[`TEXT_MAX`], 5% 단위). 작게·보통·크게는 [`TextSize::pct`].
    pub text_pct: u8,
    pub corners: Corners,
    /// 화면 글꼴.
    pub font: UiFont,
    /// 코드 글꼴.
    pub mono: MonoFont,
    /// 코드 글자 크기(%, [`CODE_MIN`]~[`CODE_MAX`]). 글자 크기에 한 번 더 곱한다.
    pub code_pct: u8,
    pub leading: Leading,
    pub motion: MotionPref,
}

impl Look {
    /// 기본 외형(예전 화면 그대로).
    pub const DEFAULT: Look = Look {
        theme: Theme::Jade,
        accent: Accent::Theme,
        density: Density::Comfortable,
        text_pct: 100,
        corners: Corners::Normal,
        font: UiFont::System,
        mono: MonoFont::Default,
        code_pct: 100,
        leading: Leading::Normal,
        motion: MotionPref::System,
    };

    /// 강조색까지 바꾼 색 묶음.
    pub fn palette(&self) -> Palette {
        let p = self.theme.palette();
        match self.accent.color(self.theme.is_light()) {
            Some(a) => p.with_accent(a, self.theme.is_light()),
            None => p,
        }
    }

    /// 글자 크기가 이름 붙은 단계와 같으면 그 단계.
    pub fn text_size(&self) -> Option<TextSize> {
        TextSize::from_pct(self.text_pct)
    }

    /// 글자 크기 비율.
    pub fn text_scale(&self) -> f32 {
        if self.text_pct == 100 {
            1.0
        } else {
            self.text_pct as f32 / 100.
        }
    }

    /// 코드 글자 크기 비율(글자 크기 비율까지 곱한 것).
    pub fn code_scale(&self) -> f32 {
        if self.code_pct == 100 {
            self.text_scale()
        } else {
            self.text_scale() * (self.code_pct as f32 / 100.)
        }
    }

    /// 간격 비율.
    pub fn space_scale(&self) -> f32 {
        match self.density {
            Density::Compact => 0.75,
            Density::Comfortable => 1.0,
            Density::Spacious => 1.25,
        }
    }

    /// 단추 같은 높이의 비율.
    pub fn height_scale(&self) -> f32 {
        match self.density {
            Density::Compact => 0.88,
            Density::Comfortable => 1.0,
            Density::Spacious => 1.12,
        }
    }

    /// 모서리 비율.
    pub fn radius_scale(&self) -> f32 {
        match self.corners {
            Corners::Round => 1.4,
            Corners::Normal => 1.0,
            Corners::Square => 0.3,
        }
    }

    /// 정해 둔 줄 높이의 비율(글자 크기 × 줄 간격).
    pub fn line_scale(&self) -> f32 {
        self.text_scale() * self.leading.scale()
    }
}

impl Default for Look {
    fn default() -> Self {
        Look::DEFAULT
    }
}

/// 여러 값을 한 번에 고르는 묶음(“Orca 풍”, “Cursor 풍”…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub look: Look,
}

pub const PRESETS: [Preset; 5] = [
    Preset {
        key: "default",
        name: "기본",
        desc: "제이드 · 편안 · 시스템 글꼴",
        look: Look::DEFAULT,
    },
    Preset {
        key: "orca",
        name: "Orca 풍",
        desc: "미드나이트 · 촘촘 · 각지게 · JetBrains Mono",
        look: Look {
            theme: Theme::Midnight,
            density: Density::Compact,
            corners: Corners::Square,
            mono: MonoFont::JetBrainsMono,
            ..Look::DEFAULT
        },
    },
    Preset {
        key: "cursor",
        name: "Cursor 풍",
        desc: "그래파이트 · Pretendard · JetBrains Mono",
        look: Look {
            theme: Theme::Graphite,
            font: UiFont::Pretendard,
            mono: MonoFont::JetBrainsMono,
            ..Look::DEFAULT
        },
    },
    Preset {
        key: "reading",
        name: "읽기 편하게",
        desc: "Pretendard · 글자 115% · 줄 간격 넓게 · 여백 넉넉 · 둥글게",
        look: Look {
            density: Density::Spacious,
            text_pct: 115,
            code_pct: 100,
            leading: Leading::Relaxed,
            corners: Corners::Round,
            font: UiFont::Pretendard,
            ..Look::DEFAULT
        },
    },
    Preset {
        key: "calm",
        name: "또렷하고 차분하게",
        desc: "고대비 · 글자 110% · 움직임 줄이기",
        look: Look {
            theme: Theme::Contrast,
            text_pct: 110,
            motion: MotionPref::Reduce,
            ..Look::DEFAULT
        },
    },
];

// =====================================================================
// 지금 외형(스레드마다)
// =====================================================================

struct Active {
    look: Cell<Look>,
    /// 토큰 값으로 정렬한 (토큰, 색). 기본 테마면 비어 있다(그대로).
    table: RefCell<Vec<(u32, u32)>>,
}

thread_local! {
    static ACTIVE: Active = Active {
        look: Cell::new(Look::default()),
        table: RefCell::new(Vec::new()),
    };
}

/// 이 스레드의 외형을 바꾼다. 다음에 만드는 화면부터 새 색·크기를 쓴다.
pub fn apply(look: Look) {
    let p = look.palette();
    let mut table: Vec<(u32, u32)> = if p == JADE {
        Vec::new()
    } else {
        p.entries().to_vec()
    };
    table.sort_unstable_by_key(|(k, _)| *k);
    ACTIVE.with(|a| {
        a.look.set(look);
        *a.table.borrow_mut() = table;
    });
}

/// 이 스레드의 외형.
pub fn current() -> Look {
    ACTIVE.with(|a| a.look.get())
}

/// 토큰 색 `0xRRGGBB`을 지금 테마의 색으로(모르는 색은 그대로).
pub fn map(c: u32) -> u32 {
    let c = c & 0xffffff;
    ACTIVE.with(|a| {
        let t = a.table.borrow();
        match t.binary_search_by_key(&c, |(k, _)| *k) {
            Ok(i) => t[i].1,
            Err(_) => c,
        }
    })
}

/// 투명도를 붙인 `0xRRGGBBAA`의 색 부분만 [`map`]한다.
pub fn map_rgba(c: u32) -> u32 {
    (map(c >> 8) << 8) | (c & 0xff)
}

fn scaled(v: f32, k: f32, step: f32) -> f32 {
    if k == 1.0 {
        v
    } else {
        (v * k / step).round() * step
    }
}

/// 글자 크기 토큰(px)에 글자 크기 비율을 곱한다.
pub fn text_px(v: f32) -> f32 {
    let k = current().text_scale();
    if k == 1.0 {
        v
    } else {
        v * k
    }
}

/// 간격 토큰(px)에 촘촘함 비율을 곱한다(0.5px 단위).
pub fn space_px(v: f32) -> f32 {
    scaled(v, current().space_scale(), 0.5)
}

/// 높이 토큰(px)에 촘촘함 비율을 곱한다(0.5px 단위).
pub fn height_px(v: f32) -> f32 {
    scaled(v, current().height_scale(), 0.5)
}

/// 모서리 토큰(px)에 모서리 비율을 곱한다(0.5px 단위).
pub fn radius_px(v: f32) -> f32 {
    scaled(v, current().radius_scale(), 0.5)
}

/// 코드 글자 크기(px): 글자 크기 비율과 코드 글자 크기 비율을 곱한다. 둘 다 기본이면 그대로.
pub fn code_px(v: f32) -> f32 {
    let k = current().code_scale();
    if k == 1.0 {
        v
    } else {
        v * k
    }
}

/// 정해 둔 줄 높이(px)에 글자 크기 비율과 줄 간격 비율을 곱한다(0.5px 단위).
pub fn line_px(v: f32) -> f32 {
    scaled(v, current().line_scale(), 0.5)
}

/// 코드 글의 정해 둔 줄 높이(px): 코드 글자 크기 비율과 줄 간격 비율을 곱한다(0.5px 단위).
pub fn code_line_px(v: f32) -> f32 {
    let l = current();
    scaled(v, l.code_scale() * l.leading.scale(), 0.5)
}

// =====================================================================
// 색 계산
// =====================================================================

/// `a`에서 `b` 쪽으로 `t`(0~1)만큼 섞은 색(sRGB).
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f32;
    let one = |s: u32| {
        let v = ch(a, s) + (ch(b, s) - ch(a, s)) * t;
        (v.round().clamp(0., 255.) as u32) << s
    };
    one(16) | one(8) | one(0)
}

/// 상대 휘도(WCAG).
pub fn luminance(c: u32) -> f32 {
    let lin = |s: u32| {
        let v = ((c >> s) & 0xff) as f32 / 255.;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

/// 두 색의 대비(1~21, WCAG).
pub fn contrast(a: u32, b: u32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    let (hi, lo) = if x > y { (x, y) } else { (y, x) };
    (hi + 0.05) / (lo + 0.05)
}

/// `bg` 위에서 잘 읽히는 글자색: 흰색과 `bg`를 아주 어둡게 한 색 가운데 대비가 큰 쪽.
pub fn readable_on(bg: u32) -> u32 {
    let ink = mix(bg, 0x000000, 0.88);
    if contrast(0xffffff, bg) >= contrast(ink, bg) {
        0xffffff
    } else {
        ink
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_look() -> Vec<Look> {
        let mut v = vec![];
        for theme in Theme::ALL {
            for accent in Accent::ALL {
                v.push(Look {
                    theme,
                    accent,
                    ..Look::default()
                });
            }
        }
        v
    }

    #[test]
    fn tokens_are_distinct_and_cover_the_palette() {
        let e = JADE.entries();
        let mut keys: Vec<u32> = e.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), TOKEN_COUNT, "토큰 값이 겹친다");
        // 별칭은 같은 값을 쓴다.
        assert_eq!(SELECTED, RAISED);
        assert_eq!(INPUT, SURF);
        assert_eq!(VIOLET, ACCENT);
    }

    #[test]
    fn jade_maps_to_itself() {
        apply(Look::default());
        for (k, v) in JADE.entries() {
            assert_eq!(k, v);
            assert_eq!(map(k), k);
        }
        assert_eq!(map(0x123456), 0x123456);
        assert_eq!(text_px(FS_BODY), FS_BODY);
        assert_eq!(space_px(SP_5 - 10.), SP_5 - 10.);
        assert_eq!(radius_px(R_MD + 1.), R_MD + 1.);
        assert_eq!(height_px(H_BTN), H_BTN);
    }

    #[test]
    fn every_theme_defines_every_token() {
        for t in Theme::ALL {
            let p = t.palette();
            let e = p.entries();
            assert_eq!(e.len(), TOKEN_COUNT);
            for (k, v) in e {
                assert_eq!(p.get(k), v, "{}: {k:06x}", t.key());
                assert!(v <= 0xffffff);
            }
            if t != Theme::Jade {
                assert_ne!(p.bg, BG, "{}는 배경이 달라야 한다", t.key());
            }
        }
    }

    #[test]
    fn apply_remaps_and_keeps_alpha() {
        apply(Look {
            theme: Theme::Light,
            ..Look::default()
        });
        let p = Theme::Light.palette();
        assert_eq!(map(BG), p.bg);
        assert_eq!(map(TEXT), p.text);
        assert_eq!(map(SELECTED), p.raised);
        assert_eq!(map_rgba(alpha(ACCENT, 0.5)), (p.accent << 8) | 0x7f);
        assert_eq!(map(0x123456), 0x123456, "모르는 색은 그대로");
        apply(Look::default());
        assert_eq!(map(BG), BG);
    }

    #[test]
    fn readable_contrast_in_every_theme_and_accent() {
        let mut bad = vec![];
        for look in every_look() {
            let p = look.palette();
            let name = format!("{}/{}", look.theme.key(), look.accent.key());
            let mut need = |what: &str, a: u32, b: u32, min: f32| {
                let c = contrast(a, b);
                if c < min {
                    bad.push(format!("{name} {what}: {c:.2} < {min}"));
                }
            };
            need("글/배경", p.text, p.bg, 12.0);
            need("글/면", p.text, p.surf, 10.0);
            need("본문/면", p.body, p.surf, 9.0);
            need("흐린 글/면", p.muted, p.surf, 4.5);
            need("더 흐린 글/배경", p.faint, p.bg, 3.0);
            need("강조 위 글", p.on_accent, p.accent, 4.5);
            need("링크/면", p.accent_soft, p.surf, 4.0);
            need("말풍선 글", p.text, p.human_bubble, 7.0);
            need("호박 위 글", p.on_amber, p.amber, 4.5);
            need("파랑 알약", p.blue_soft, p.surf, 4.5);
            need("호박 알약", p.amber_soft, p.surf, 4.5);
            need("초록 알약", p.green_soft, p.surf, 4.5);
            need("빨강 알약", p.red_soft, p.surf, 4.5);
            need("끝 알약", p.done_soft, p.surf, 4.5);
        }
        assert!(bad.is_empty(), "대비가 모자란다:\n{}", bad.join("\n"));
    }

    #[test]
    fn light_themes_are_light() {
        for t in Theme::ALL {
            let p = t.palette();
            assert_eq!(
                luminance(p.bg) > luminance(p.text),
                t.is_light(),
                "{}",
                t.key()
            );
        }
    }

    #[test]
    fn scales_follow_settings() {
        apply(Look {
            density: Density::Compact,
            text_pct: TextSize::Large.pct(),
            corners: Corners::Square,
            ..Look::default()
        });
        assert!((text_px(10.) - 11.).abs() < 1e-4);
        assert_eq!(space_px(SP_4), 12.);
        assert!(height_px(H_BTN) < H_BTN);
        assert!(radius_px(R_LG) < R_LG);
        apply(Look::default());
        assert_eq!(space_px(SP_4), SP_4);
    }

    #[test]
    fn layout_keys_round_trip_and_cycle() {
        for l in Layout::ALL {
            assert_eq!(Layout::from_key(l.key()), Some(l));
        }
        assert_eq!(Layout::default(), Layout::Classic);
        assert_eq!(Layout::from_key("nope"), None);
        let mut l = Layout::Classic;
        for _ in 0..Layout::ALL.len() {
            l = l.next();
        }
        assert_eq!(l, Layout::Classic);
    }

    #[test]
    fn keys_round_trip_and_cycle() {
        for t in Theme::ALL {
            assert_eq!(Theme::from_key(t.key()), Some(t));
        }
        for a in Accent::ALL {
            assert_eq!(Accent::from_key(a.key()), Some(a));
        }
        for d in Density::ALL {
            assert_eq!(Density::from_key(d.key()), Some(d));
        }
        for x in TextSize::ALL {
            assert_eq!(TextSize::from_key(x.key()), Some(x));
        }
        for x in Corners::ALL {
            assert_eq!(Corners::from_key(x.key()), Some(x));
        }
        let mut t = Theme::Jade;
        for _ in 0..Theme::ALL.len() {
            t = t.next();
        }
        assert_eq!(t, Theme::Jade);
        assert_eq!(PRESETS[0].look, Look::default());
        for x in Leading::ALL {
            assert_eq!(Leading::from_key(x.key()), Some(x));
        }
        for x in MotionPref::ALL {
            assert_eq!(MotionPref::from_key(x.key()), Some(x));
        }
        for f in UiFont::LIST {
            assert_eq!(UiFont::from_pref(&f.to_pref()), Some(f));
        }
        for f in MonoFont::LIST {
            assert_eq!(MonoFont::from_pref(&f.to_pref()), Some(f));
        }
        for t in TextSize::ALL {
            assert_eq!(TextSize::from_pct(t.pct()), Some(t));
        }
    }

    #[test]
    fn default_look_is_unchanged() {
        let d = Look::default();
        assert_eq!(d, Look::DEFAULT);
        assert_eq!(d.text_size(), Some(TextSize::Normal));
        assert_eq!(d.font.family(), None, "시스템 기본은 글꼴을 정하지 않는다");
        assert_eq!(d.mono.family(), MONO_FAMILY);
        assert_eq!(d.leading.multiple(), None);
        assert_eq!(
            (d.text_scale(), d.code_scale(), d.line_scale()),
            (1.0, 1.0, 1.0)
        );
        apply(d);
        assert_eq!(code_px(12.), 12.);
        assert_eq!(line_px(19.), 19.);
        assert_eq!(code_line_px(18.), 18.);
    }

    #[test]
    fn fine_text_and_code_sizes() {
        apply(Look {
            text_pct: 120,
            code_pct: 90,
            leading: Leading::Relaxed,
            ..Look::default()
        });
        assert!((text_px(10.) - 12.).abs() < 1e-4);
        assert!(
            (code_px(10.) - 10.8).abs() < 1e-4,
            "코드는 글자 크기에 한 번 더 곱한다"
        );
        assert_eq!(line_px(20.), 27.5, "20 × 1.2 × 1.15 = 27.6 → 0.5 단위");
        apply(Look {
            density: Density::Spacious,
            ..Look::default()
        });
        assert!(space_px(SP_4) > SP_4);
        assert!(height_px(H_BTN) > H_BTN);
        apply(Look::default());
        assert_eq!(snap_pct(97, TEXT_MIN, TEXT_MAX), 95);
        assert_eq!(snap_pct(98, TEXT_MIN, TEXT_MAX), 100);
        assert_eq!(snap_pct(10, TEXT_MIN, TEXT_MAX), TEXT_MIN);
        assert_eq!(snap_pct(999, CODE_MIN, CODE_MAX), CODE_MAX);
        assert_eq!(snap_pct(i32::MAX, TEXT_MIN, TEXT_MAX), TEXT_MAX);
        assert_eq!(snap_pct(i32::MIN, TEXT_MIN, TEXT_MAX), TEXT_MIN);
    }

    #[test]
    fn font_families_fall_back() {
        assert_eq!(
            UiFont::Pretendard.family().as_deref(),
            Some("\"Pretendard Variable\", Pretendard, system-ui")
        );
        assert_eq!(UiFont::Pretendard.bundled(), Some(Bundled::Pretendard));
        assert_eq!(
            MonoFont::JetBrainsMono.bundled(),
            Some(Bundled::JetBrainsMono)
        );
        assert_eq!(UiFont::NotoSansKr.bundled(), None);
        assert_eq!(
            MonoFont::D2Coding.family(),
            format!("D2Coding, \"D2Coding ligature\", {MONO_FAMILY}")
        );
        let n = FontName::new("  Inter,, 'Noto Sans KR' ;[x]").unwrap();
        assert_eq!(n.as_str(), "Inter, 'Noto Sans KR' x");
        assert_eq!(
            UiFont::Custom(n).family().as_deref(),
            Some("Inter, 'Noto Sans KR' x, system-ui")
        );
        assert_eq!(
            MonoFont::Custom(FontName::new("Iosevka").unwrap()).family(),
            format!("Iosevka, {MONO_FAMILY}")
        );
        // 같은 이름은 한 번만 붙잡는다.
        assert_eq!(FontName::new("Inter"), FontName::new(" Inter "));
        assert_eq!(FontName::new("  , ;"), None);
        assert_eq!(FontName::new("\"\""), None);
        assert_eq!(first_family("\"JetBrains Mono\", Menlo"), "JetBrains Mono");
        assert!(is_generic_family(first_family("monospace, Iosevka")));
        assert!(is_generic_family("System-UI"));
        assert!(!is_generic_family("Iosevka"));
        assert!(
            FontName::new(&"x".repeat(500))
                .unwrap()
                .as_str()
                .chars()
                .count()
                <= FontName::MAX_CHARS
        );
    }

    #[test]
    fn presets_are_distinct_and_named() {
        let mut keys: Vec<&str> = PRESETS.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PRESETS.len());
        for (i, a) in PRESETS.iter().enumerate() {
            for b in &PRESETS[i + 1..] {
                assert_ne!(a.look, b.look, "{}와 {}가 같다", a.key, b.key);
            }
            assert!((TEXT_MIN..=TEXT_MAX).contains(&a.look.text_pct));
            assert!((CODE_MIN..=CODE_MAX).contains(&a.look.code_pct));
        }
    }
}
