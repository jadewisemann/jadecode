# 외형(테마, 화면 크기, 레이아웃)

앱의 색과 크기는 설정 › 외형에서 바꾼다. 값은 **이 기기에만** 둔다(`prefs.json`의 `theme`·`accent`·`density`·
`text_size`·`corners`). 기본값(제이드 · 테마 기본 강조색 · 편안 · 보통 · 보통)이면 화면은 외형 설정이 생기기
전과 한 점도 다르지 않다. 기능 깃발과 달리 서버에 두지 않는다: 휴대폰은 밝게, 데스크톱은 어둡게 쓸 수 있다.

## 고를 수 있는 것

| 설정 | 값 | 바뀌는 것 |
|---|---|---|
| 빠른 묶음 | 기본 · Orca 풍 · Cursor 풍 | 아래 값을 한 번에 고른다. Orca 풍은 미드나이트 · 촘촘 · 각지게, Cursor 풍은 그래파이트 · 편안 · 보통이다. |
| 테마 | 제이드(`jade`) · 미드나이트(`midnight`) · 그래파이트(`graphite`) · 노르딕(`nord`) · 더스크(`dusk`) · 라이트(`light`) · 페이퍼(`paper`) · 고대비(`contrast`) | 모든 색 |
| 강조색 | 테마 기본 · 바이올렛 · 파랑 · 청록 · 초록 · 호박 · 분홍 · 빨강 | 단추, 고른 줄, 링크, 사람 말풍선 |
| 촘촘함 | 편안 · 촘촘 | 간격 토큰(`SP_*`)을 0.75배, 단추 높이(`H_*`)를 0.88배 |
| 글자 크기 | 작게 · 보통 · 크게 | 모든 글을 0.92배 / 1배 / 1.1배 |
| 모서리 | 둥글게 · 보통 · 각지게 | 모서리 토큰(`R_*`)을 1.4배 / 1배 / 0.3배 |

- 테마는 명령 팔레트(⌘K)의 "테마 바꾸기"로 차례로 돌릴 수도 있다. "설정 · 외형"은 외형 탭을 바로 연다.
  두 줄 모두 검색어를 쳐야 보인다(검색어 없는 목록은 그대로다).
- 밝은 테마(라이트·페이퍼)를 고르면 창의 시스템 모양(제목 막대, 스크롤 막대)도 밝게 바꾼다(`set_color_scheme`).
- 휴대폰 화면도 같은 셸을 쓰므로 똑같이 바뀐다.

## 레이아웃(데스크톱 배치)

넓은 창(데스크톱)에서 화면을 나누는 모양이다. 외형 탭 맨 위의 "레이아웃"에서 고르고(시험 id `layout-<key>`), 명령
팔레트의 "레이아웃 바꾸기"로 차례로 돌릴 수도 있다(검색어를 쳐야 보인다). 값은 `prefs.json`의 `layout`에 둔다.
기본값(`classic`)이면 예전 화면 그대로다. 휴대폰 셸은 배치와 상관없이 늘 같다(외형 탭에도 이 구역이 없다).

| 배치 | 키 | 모양 |
|---|---|---|
| 기본 | `classic` | 사이드바 · 화면 · 오른쪽 카드 패널(예전 그대로) |
| 워크트리형(Orca 풍) | `worktree` | 왼쪽 아이콘 줄 · 프로젝트→카드 나무 · 가운데 연 카드의 대화와 최근 카드 탭 · 오른쪽 변경사항/목표 · 아래 상태 줄 |
| 프로젝트형(Cursor Projects 풍) | `project` | 왼쪽 프로젝트 목록(진행 요약) · 가운데 오케스트레이터 대화 · 오른쪽 단계별 작업 목록 |
| 집중형 | `focus` | 아이콘 줄(풀이 말풍선, 프로젝트 네모)만 두고 보드가 폭을 다 쓴다 · 카드 패널은 위에 겹쳐 연다 |

- **워크트리형**
  - 나무: 프로젝트 머리 아래 카드 줄. 줄 앞의 점이 상태다(초록 숨 쉬는 점 일하는 중, 호박색 나를 기다림, 회색 쉬는 중,
    체크 끝남). 줄의 핀으로 고정하면 그 프로젝트의 맨 위로 오른다(`prefs.json`의 `pinned_cards`).
  - 거르기 칸: 낱말이 모두 제목에 있는 카드만 남긴다. Enter는 첫 카드를 열고 Esc는 비운다. 이 배치에서는 ⌘J가 빠른
    입력 대신 이 칸으로 간다(Orca의 건너뛰기). 빠른 입력은 아이콘 줄의 + 단추로 연다.
  - 카드를 열면(`AppState::open_card`) 가운데에 그 카드의 머리·대화·컴포저가, 위 탭 줄에 그 카드가(최근 8개,
    `AppState::open_tabs`), 오른쪽에 변경사항/목표가 열린다. 탭의 ×로 닫으면 옆 탭으로, 마지막 탭이면 보드로 간다.
    아이콘 줄의 보드 단추는 카드를 닫고 보드 전체를 보인다.
  - 상태 줄: 연결(누르면 설정), 일하는 에이전트 수, 기다리는 일 수(누르면 확인 요청), 지금 프로젝트.
- **프로젝트형**
  - 프로젝트 줄을 누르면 그 프로젝트의 오케스트레이터 대화가 가운데에 온다. 줄에는 "끝남 n/전체 · 진행 n"과 끝난 비율
    막대가 있다.
  - 작업 목록은 단계 순서로 묶는다. 줄에는 맡은 봇 얼굴, 제목, 단계, 상태 알약이 있다. 누르면 카드 패널이 작업 칸
    위에 밀려 들어오고 가운데 대화는 그대로 남는다. 확인 요청·설정 화면에서는 작업 칸이 비켜 선다.
  - `task_owners`·`pr_links` 기능 깃발이 켜지면 작업 줄에 주인·PR 칩 자리(`task-chips:<경로>`)가 생긴다. 카드에 그 칸이
    생기면 여기에 칩을 단다(`layouts::task_chips`).
- **집중형**: 카드를 열면 오른쪽에 시트로 겹쳐 열려 칸반 폭이 바뀌지 않는다. 옅은 막을 누르면 닫힌다.

바꾸면 데스크톱 몸통만 새 배치로 다시 그려지고 스며들며 나타난다. 보던 화면, 고른 카드, 쓰던 글, 설정 탭은 `AppState`
시그널에 있어 남는다. 모달·토스트 자리는 그대로다. 몸통의 바깥 틀에는 `desk-<key>` 시험 id가 붙는다.

## 어떻게 바뀌는가

화면 코드는 색을 `theme.rs`의 상수 이름으로 쓴다(`rgb(SURF)`, `rgba_of(ACCENT, 0.5)`). 상수의 값은 제이드 테마의
색이고, 그 값이 곧 *토큰*이다.

1. `jc_client_core::look::apply(look)`가 지금 외형을 스레드에 둔다. nsh는 화면을 엔진 스레드 하나에서 만든다.
2. `jc-app`의 `parts::rgb`·`rgba`·`hex`는 그리기 직전에 `look::map`으로 토큰 값을 지금 테마의 값으로 바꾼다.
   모르는 색은 그대로 둔다. 투명도를 붙인 값은 색 부분만 바꾼다. 화면 파일은 nsh의 같은 이름 함수 대신 이것을 쓰도록
   `use crate::parts::rgb;`로 따로 가져온다(둘 다 glob이면 컴파일러가 모호하다며 막는다).
3. 크기 토큰은 `px(..)` 대신 `fs(FS_*)`·`sp(SP_*)`·`ht(H_*)`·`rad(R_*)`로 감싼다. `txt`·`rtxt`는 글자 크기를 스스로
   맞춘다. 비율이 1이면 값이 그대로다.
4. `appearance::set`이 외형을 바꾸면 적용하고 저장한 뒤 전역 시그널을 올린다. 셸(`shell::shell`)은 그 시그널을
   구독하는 `dynamic` 안에 있어 통째로 다시 그려진다. 보던 화면, 설정 탭, 쓰던 글은 `AppState` 시그널에 있으므로 남는다.
   다시 그린 셸의 바깥 틀에는 `shell-<테마>` 시험 id가 붙는다.

## 지켜야 할 것

- 서로 다른 색 토큰은 값이 달라야 한다. 값이 같으면 같은 색으로 바뀐다. `SELECTED`(=`RAISED`), `INPUT`(=`SURF`),
  `VIOLET`(=`ACCENT`)는 일부러 같은 값을 쓰는 별칭이다. 시험(`tokens_are_distinct_and_cover_the_palette`)이 지킨다.
- 화면 코드에 색 숫자를 바로 쓰지 않는다. 새 색이 필요하면 `theme.rs`에 토큰을 더하고 `look::Palette`에 칸을 더한다.
  흰빛 덧칠은 `TINT`, 그림자는 `SHADOW`를 쓴다(밝은 테마에서 바뀐다).
- 다른 테마의 색을 그대로 보여야 할 때(외형 탭의 견본)만 `parts::rgb_raw`를 쓴다.

## 테마 더하기

1. `crates/jc-client-core/src/look.rs`의 `Theme`에 값을 더하고 `ALL`, `key`, `name`에 넣는다. 밝은 테마면
   `is_light`에도 넣는다.
2. `Theme::palette`에서 `derive(Base { .. })`로 바탕·면·선·글·강조색·상태색 몇 개만 정한다. 올린 면, 부드러운
   상태 글자색, 강조색 묶음(올림·누름·위 글자·옅은 면·말풍선)은 `derive`가 만든다. 모든 색을 손으로 정하려면
   `Palette`를 바로 채우면 된다(제이드가 그렇다).
3. `cargo test -p jc-client-core look`을 돌린다. 모든 테마 × 모든 강조색에서 글과 바탕의 대비(WCAG)를 본다.

## API

- `jc_client_core::look`: `Look { theme, accent, density, text, corners }`, `Theme`, `Accent`, `Density`, `TextSize`,
  `Corners`, `PRESETS`, `Palette`, `apply`, `current`, `map`, `map_rgba`, `text_px`, `space_px`, `height_px`, `radius_px`,
  `mix`, `contrast`, `readable_on`.
- `jc_client_core::prefs::{load_look, save_look}`.
- `jc_app::appearance`: `init`(루트 컴포넌트가 부른다), `get`(구독), `get_untracked`, `set`, `update`, `cycle_theme`,
  `layout`(구독), `layout_untracked`, `set_layout`, `cycle_layout`.
- 배치: `jc_client_core::look::Layout`, `prefs::{load_layout, save_layout, load_pins, save_pins}`, 몸통은
  `jc_app::layouts::{worktree, project, focus}`. 카드 패널을 나눠 쓰는 `pages::card::{session, review}`, 시트로 여는
  `pages::board::page_sheet`.
- 시험 id: `settings-tab-appearance`, `appear-preset-<key>`, `appear-theme-<key>`, `appear-accent-<key>`,
  `appear-density-<key>`, `appear-text-<key>`, `appear-corners-<key>`, `appear-reset`, `shell-<테마>`, `layout-<key>`,
  `desk-<key>`, `rail`, `rail-project:<slug>`, `tree`, `tree-filter`, `tree-card:<경로>`, `tree-pin:<경로>`,
  `tree-project:<slug>`, `tabs-strip`, `tab:<경로>`, `tab-close:<경로>`, `session`, `review-column`, `review`,
  `review-changes`, `review-goal`, `status-bar`, `projects-column`, `proj-row:<slug>`, `tasks-column`, `task:<경로>`,
  `task-new`, `sheet-scrim`.
- 화면 둘러보기(`JADECODE_SHOTS`)는 15장 뒤에 `16-layout-worktree`, `17-layout-project`, `18-layout-focus`,
  `19-theme-light`, `20-theme-graphite`를 찍고, 끝날 때 처음 외형·배치로 되돌린다.
