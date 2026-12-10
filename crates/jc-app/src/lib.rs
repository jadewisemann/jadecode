//! jadecode 앱(nsh). Linux·macOS 데스크톱과 Android·iOS 휴대폰이 같은 화면 코드를 쓴다.
//!
//! - `state`: 화면 상태(시그널 묶음)와 GPUI `Workspace`에서 옮긴 동작.
//! - `bridge`: 서버 스레드의 스냅숏·결과를 엔진 스레드로 넘긴다.
//! - `shell`: 사이드바 + 화면 전환 + 모달·토스트 자리.
//! - `pages/*`: 오케스트레이터, 확인 요청, 보드, 카드 패널, 설정, 첫 화면.
//! - `chat`: 대화 목록과 컴포저(오케스트레이터·카드 패널이 같이 쓴다).
//! - `overlay`: 모달(새 프로젝트·새 카드·빠른 입력), 명령 팔레트, 토스트.
//! - `desktop`: 메뉴, 단축키, 트레이, 알림.
//! - `mobile`: 휴대폰 루트(짝짓기 → 저장한 토큰으로 연결 → 같은 셸).
//! - `layouts`: 데스크톱 배치(워크트리형·프로젝트형·집중형)의 몸통. 기본 배치는 `shell`이 그린다.
//! - `team`: 담당자·PR·자동 실행·다른 프로젝트 메시지(기능 깃발이 켜져 있을 때만 그린다).
//! - `ade`: 다른 ADE에서 온 기능(변경 줄 메모 · 커밋·푸시·PR · CI 되먹임 · 체크포인트 · 여러 에이전트 비교).
//!   기능 깃발이 켜져 있을 때만 그린다.
//! - `agentops`: 에이전트를 부리는 일(자동 승인 · 실행 프로필 · 일시정지·재개 · 에이전트 바꿔 넘기기 ·
//!   준비·실행 스크립트). 기능 깃발이 켜져 있을 때만 그린다.
//! - `filetools`: 파일을 다루는 일(편집기로 열기 · 워크트리 정리 · 파일 보기 · 파일 첨부 · 봇 기억 파일).
//!   기능 깃발이 켜져 있을 때만 그린다.
//! - `insight`: 보고 고르는 일(원본 출력 · 사용량 · 키보드 탐색 · 나란히 보기 · 이슈에서 시작).
//!   기능 깃발이 켜져 있을 때만 그린다.
//! - `appearance`: 외형(테마·강조색·촘촘함·글자 크기·모서리)을 읽어 적용하고, 바꾸면 셸을 다시 그린다.

pub mod ade;
pub mod agentops;
pub mod appearance;
pub mod bridge;
pub mod chat;
pub mod desktop;
pub mod filetools;
pub mod insight;
pub mod layouts;
pub mod mobile;
pub mod overlay;
pub mod pages;
pub mod parts;
pub mod projects;
pub mod qr;
pub mod shell;
pub mod state;
pub mod team;
pub mod tour;

pub use bridge::{Boot, install};
pub use state::{AppState, BackendInfo};

use nsh_core::element::desktop::window;
use nsh_core::prelude::*;

/// 앱의 루트 컴포넌트. 주 창은 닫아도 앱이 남아(트레이) `desktop::shown`이 다시 열 수 있다.
#[component]
pub fn App() -> impl IntoElement {
    appearance::init();
    let s = bridge::mount();
    desktop::install(s);
    tour::install(s);
    let shown = desktop::shown();
    window()
        .id("main")
        .title(move || s.window_title())
        .default_size(desktop::initial_size())
        // 닫을 때의 자리·크기로 다시 연다. 화면 둘러보기는 늘 같은 크기로 찍는다.
        .restore_bounds(!tour::active())
        .attributes(desktop::window_attributes())
        .open(shown)
        .on_open_change(move |e| {
            if !e.open {
                desktop::on_window_closed(shown);
            }
        })
        .content(|| {
            desktop::bind_window();
            shell::shell()
        })
}
