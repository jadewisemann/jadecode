//! 디자인 토큰: 색, 글자 크기, 간격, 움직임 시간.
//!
//! 색 상수의 값은 기본 테마(제이드, 어두운 색)의 색이다. 값은 디자인 산출물(jc.css)과 같다.
//! 색 이름은 쓰임새로 짓는다(배경 → 면 → 올린 면 → 마우스 올림 순으로 밝아진다).
//!
//! 화면은 이 상수를 *토큰*으로 쓴다: 그릴 때 [`crate::look::map`]이 지금 테마의 색으로 바꾼다.
//! 그래서 서로 다른 토큰은 값이 달라야 한다(같으면 같은 색으로 바뀐다. `SELECTED`·`INPUT`·`VIOLET`은
//! 일부러 같은 값을 쓰는 별칭이다). 크기 토큰(`FS_*`·`SP_*`·`R_*`·`H_*`)도 화면에서 외형 설정의
//! 비율을 곱해 쓴다(`jc-app`의 `parts::fs`·`sp`·`rad`·`ht`).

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

/// 테두리를 마우스로 올렸을 때(보조 단추).
pub const LINE_HOVER: u32 = 0x3b404a;

/// 하나뿐인 강조색(바이올렛).
pub const ACCENT: u32 = 0x8c7bff;
pub const ACCENT_HOVER: u32 = 0x9d8eff;
/// 강조색 바탕 위 글자.
pub const ON_ACCENT: u32 = 0x0d0b1a;
pub const ACCENT_SOFT: u32 = 0xc7beff;
/// 지난 단계 막대.
pub const ACCENT_DIM: u32 = 0x5b52a3;
/// 강조색 단추를 누르고 있을 때.
pub const ACCENT_PRESS: u32 = 0x7d6bf0;
/// 고른 카드·줄의 면(SURF에 강조색을 5% 섞은 색).
pub const ACCENT_SURF: u32 = 0x1b1c26;

pub const BLUE: u32 = 0x62a6ff;
pub const GREEN: u32 = 0x47c58c;
pub const AMBER: u32 = 0xf2b24e;
pub const RED: u32 = 0xf26e70;
pub const TEAL: u32 = 0x3fc8c1;
pub const VIOLET: u32 = ACCENT;
/// 프로젝트 색(분홍·연두).
pub const PINK: u32 = 0xf472b6;
pub const LIME: u32 = 0x84cc16;
/// 늘 흰색(스위치 손잡이, 빨간 단추 글자).
pub const WHITE: u32 = 0xffffff;
/// 면 위에 옅게 덧칠하는 색(투명도를 붙여 쓴다). 어두운 테마는 흰빛, 밝은 테마는 검은빛.
/// `WHITE`와 갈라 두려고 값을 한 단 낮췄다.
pub const TINT: u32 = 0xfefefe;
/// 그림자 색(투명도를 붙여 쓴다).
pub const SHADOW: u32 = 0x000000;

/// 사람이 보낸 말풍선.
pub const HUMAN_BUBBLE: u32 = 0x262046;

/// 대화상자 면(창 위에 뜨는 모달).
pub const OVERLAY: u32 = 0x17191e;
/// 풀이 말풍선·작은 메뉴의 면.
pub const POPOVER: u32 = 0x1f2228;
/// 모달 뒤를 덮는 막(투명도를 붙여 쓴다).
pub const SCRIM: u32 = 0x050608;
/// 호박색 바탕 위 글자.
pub const ON_AMBER: u32 = 0x1a1203;
/// 호박색이 살짝 도는 면(기다리는 질문 상자).
pub const AMBER_TINT: u32 = 0x1c1a14;
/// 바깥 고리(오케스트레이터 쪽) 테두리.
pub const LINE_ACCENT: u32 = 0x3a3560;
/// 어두운 바탕 위에서 읽히는 부드러운 상태 글자색.
pub const BLUE_SOFT: u32 = 0x9cc6ff;
pub const AMBER_SOFT: u32 = 0xffd08a;
pub const GREEN_SOFT: u32 = 0x9be6c0;
pub const RED_SOFT: u32 = 0xffadae;
/// 끝난 상태 알약의 글자.
pub const DONE_SOFT: u32 = 0x86e2b6;
/// 초록·빨강 단추를 올리고 누를 때.
pub const GREEN_HOVER: u32 = 0x5ad29c;
pub const GREEN_PRESS: u32 = 0x3db07c;
pub const RED_HOVER: u32 = 0xff8284;
pub const RED_PRESS: u32 = 0xe05c5e;
/// 오류 알림 테두리.
pub const RED_LINE: u32 = 0x5a2a2c;

/// nsh 화면의 고정폭 글꼴 목록(CSS처럼 앞에서부터 찾는다). macOS는 Menlo, 그 밖(Linux의
/// fontconfig `monospace`, Android)은 시스템 고정폭 글꼴.
pub const MONO_FAMILY: &str = "Menlo, ui-monospace";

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
/// 12px 보조 글(풀이 말풍선·작은 표). 흩어진 `12.`·`12.5` 대신 쓴다.
pub const FS_MICRO: f32 = 12.;

// ---------- 모서리(px) ----------

/// 작은 표시(단축키·배지 안).
pub const R_SM: f32 = 6.;
/// 단추·묶음 단추·아이콘 단추.
pub const R_MD: f32 = 8.;
/// 입력칸.
pub const R_INPUT: f32 = 10.;
/// 타일·카드·목록 줄.
pub const R_LG: f32 = 12.;
/// 보드 칸·큰 카드.
pub const R_CARD: f32 = 14.;
/// 대화상자.
pub const R_XL: f32 = 16.;

// ---------- 간격(px, 4의 배수) ----------

pub const SP_1: f32 = 4.;
pub const SP_2: f32 = 8.;
pub const SP_3: f32 = 12.;
pub const SP_4: f32 = 16.;
pub const SP_5: f32 = 20.;
pub const SP_6: f32 = 24.;

/// 읽는 글(대화·맥락)의 최대 폭.
pub const READ_W: f32 = 740.;

// ---------- 크기(px) ----------

/// 작은 단추 높이.
pub const H_BTN_SM: f32 = 28.;
/// 단추 높이.
pub const H_BTN: f32 = 34.;

// ---------- 움직임(ms) ----------
//
// 움직임은 상태가 바뀐 것을 알릴 때만 쓴다(나타남·사라짐, 열고 닫음, 고름, 누름).
// 짧고(120~220ms) 끝에서 느려지게(ease-out), 튀지 않게. 곡선은 `jc-app`의 `parts::EASE_*`.

/// 마우스 올림·누름·색 바뀜.
pub const MS_FAST: u64 = 120;
/// 켜고 끔·고른 것 바뀜·탭 내용 바뀜.
pub const MS_STATE: u64 = 160;
/// 메시지·타일·목록 줄이 나타날 때.
pub const MS_ENTER: u64 = 180;
/// 사라질 때(나타날 때보다 짧게).
pub const MS_EXIT: u64 = 140;
/// 패널이 열릴 때.
pub const MS_PANEL: u64 = 200;
/// 겹쳐 뜨는 창(명령 팔레트·빠른 입력·알림).
pub const MS_OVERLAY: u64 = 160;
/// 숨 쉬는 점 한 번(일하는 중).
pub const MS_BREATHE: u64 = 1600;

pub fn status_color(status: &str) -> u32 {
    match status {
        "working" => BLUE,
        "blocked" => RED,
        "waiting_human" => AMBER,
        "done" => GREEN,
        "failed" => RED,
        _ => FAINT,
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
    match state {
        "busy" => BLUE,
        "starting" => AMBER,
        "idle" => GREEN,
        _ => FAINT,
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
            Tone::Work => (alpha(BLUE, 0.13), BLUE_SOFT, BLUE),
            Tone::Wait => (alpha(AMBER, 0.14), AMBER_SOFT, AMBER),
            Tone::Done => (alpha(GREEN, 0.13), DONE_SOFT, GREEN),
            Tone::Err => (alpha(RED, 0.14), RED_SOFT, RED),
        }
    }
}

const fn rgba_of(c: u32, a: f32) -> u32 {
    alpha(c, a)
}

/// 프로젝트마다 고정된 색(사이드바 점, 보드 머리).
pub fn project_color(slug: &str) -> u32 {
    const P: [u32; 6] = [ACCENT, TEAL, BLUE, AMBER, PINK, LIME];
    let h = slug
        .bytes()
        .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    P[(h as usize) % P.len()]
}
