//! jadecode 클라이언트 코어.
//!
//! 화면 도구와 무관한 클라이언트 계층이다. 데스크톱과 휴대폰의 nsh 화면이 같이 쓴다.
//!
//! - [`agentops`]: 에이전트를 부리는 일(자동 승인·실행 프로필·일시정지/재개·에이전트 바꿔 넘기기·준비/실행 스크립트)의 모양과 RPC
//! - [`ade`]: 다른 ADE에서 온 기능(변경 줄 메모·커밋/푸시/PR·CI 되먹임·체크포인트·여러 에이전트 비교)의 모양과 RPC
//! - [`filetools`]: 파일을 다루는 기능(편집기로 열기·워크트리 정리·파일 보기·파일 첨부·봇 기억 파일)의 모양과 RPC
//! - [`insight`]: 보고 고르는 기능(원본 출력 보기·사용량·이슈에서 시작)의 모양과 RPC
//! - [`board`]: 서버 연결(유닉스 소켓 또는 TCP), 스냅숏, 구독, RPC 묶음
//! - [`controller`]: 화면이 보내는 동작과 받는 결과, 실시간 스냅숏, 플랫폼 훅([`controller::Host`])
//! - [`view_model`]: 그릴 준비가 된 데이터(카드 묶음, 대화 줄, 인박스, markdown 블록, diff 줄)
//! - [`format`]: 사람이 읽는 이름과 문장
//! - [`theme`]: 색·크기·시간 토큰
//! - [`look`]: 외형(테마·강조색·촘촘함·글자 크기·모서리)과 토큰을 지금 테마로 바꾸는 함수
//! - [`prefs`]: 화면 설정 저장
//! - [`pair`]: QR 주소로 원격 서버와 짝짓기(기기 토큰 받기)

pub mod ade;
pub mod agentops;
pub mod board;
pub mod controller;
pub mod filetools;
pub mod format;
pub mod insight;
pub mod look;
pub mod pair;
pub mod prefs;
pub mod theme;
pub mod view_model;

pub use board::{Board, BoardSnapshot, Card, Connection, Endpoint, SnapshotHandle};
pub use controller::{Action, Client, Host, Live, NoHost, Outcome};
