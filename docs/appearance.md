# 외형(테마, 글꼴, 화면 크기, 움직임, 레이아웃)

앱의 색·글꼴·크기·움직임은 설정 › 외형에서 바꾼다. 값은 **이 기기에만** 둔다(`prefs.json`의 `theme`·`accent`·
`density`·`text_pct`(`text_size`)·`corners`·`font`·`mono_font`·`code_pct`·`line_height`·`motion`). 기본값(제이드 ·
테마 기본 강조색 · 편안 · 글자 100% · 보통 모서리 · 시스템 기본 글꼴 · 기본 코드 글꼴 · 코드 100% · 줄 간격 보통 ·
움직임 시스템 따름)이면 화면은 외형 설정이 생기기 전과 한 점도 다르지 않다. 기능 깃발과 달리 서버에 두지 않는다:
휴대폰은 밝게, 데스크톱은 어둡게 쓸 수 있다.

## 외형 탭의 차례

위에서부터 **미리보기 · 프리셋 · 테마 · 강조색 · 글꼴 · 크기와 간격 · 모서리 · 움직임 · 레이아웃**이다.

- 미리보기(`appear-preview`)는 지금 외형 그대로 그린 카드, 사람 말풍선과 봇 답, 코드 두 줄(diff), 단추 둘이다. 아래에서
  무엇을 고르든 셸과 함께 다시 그려져 곧장 바뀐다. 오른쪽 위의 "외형 되돌리기"(`appear-reset`)는 외형을 모두 기본으로
  되돌린다(레이아웃은 그대로).
- 고를 때마다 셸이 다시 그려져 스크롤도 새로 생기지만, 바뀐 외형·배치로 다시 그려진 것이면 보던 자리에서 시작한다
  (`pages::appearance::keep_scroll`). 설정 탭을 바꾸거나 외형이 그대로인 채 탭을 새로 열면 맨 위에서 시작한다.
- 타일 격자는 칸마다 여백 없는 틀에 담아, 빈자리가 있는 마지막 줄의 타일도 윗줄과 폭이 같다.
- 크기와 간격·모서리·움직임은 같은 모양의 줄(왼쪽 이름과 설명, 오른쪽 고르는 것)로 한 판에 모은다.
- 휴대폰(좁은 화면)에서는 줄마다 이름 아래에 고르는 것을 두고, 타일은 두 칸(프리셋은 한 칸)씩 쌓는다. 레이아웃 구역은
  없다(휴대폰 셸은 늘 같다).

## 고를 수 있는 것

| 설정 | 값 | 바뀌는 것 |
|---|---|---|
| 프리셋 | 기본 · Orca 풍 · Cursor 풍 · 읽기 편하게 · 또렷하고 차분하게 | 아래 값을 한 번에 고른다(표 아래). |
| 테마 | 제이드(`jade`) · 미드나이트(`midnight`) · 그래파이트(`graphite`) · 노르딕(`nord`) · 더스크(`dusk`) · 라이트(`light`) · 페이퍼(`paper`) · 고대비(`contrast`) | 모든 색 |
| 강조색 | 테마 기본 · 바이올렛 · 파랑 · 청록 · 초록 · 호박 · 분홍 · 빨강 | 단추, 고른 줄, 링크, 사람 말풍선 |
| 화면 글꼴 | 시스템 기본 · Pretendard(앱에 들어 있음) · Noto Sans KR · Apple SD 산돌고딕 Neo · 나눔고딕 · IBM Plex Sans KR · 직접 입력 | 화면의 모든 글 |
| 코드 글꼴 | 기본(Menlo, 없으면 시스템 고정폭) · JetBrains Mono(앱에 들어 있음) · D2Coding · SF Mono · Fira Code · Noto Sans Mono · 직접 입력 | diff·로그·경로·명령·markdown 코드처럼 고정폭으로 쓰는 글 |
| 글자 크기 | 85%~130%(5%씩) · 이름 붙은 단계 작게(90%) · 보통(100%) · 크게(110%) | 모든 글 |
| 코드 글자 크기 | 80%~130%(5%씩) | 고정폭 글만. 글자 크기에 한 번 더 곱한다. |
| 줄 간격 | 좁게 · 보통 · 넓게 | 줄 높이를 정한 글(`lh`)은 0.9배 / 1배 / 1.15배, 정하지 않은 글은 글자 크기의 1.2배 / 글꼴 그대로 / 1.55배 |
| 촘촘함 | 촘촘 · 편안 · 넉넉 | 간격 토큰(`SP_*`)을 0.75배 / 1배 / 1.25배, 단추 높이(`H_*`)를 0.88배 / 1배 / 1.12배 |
| 모서리 | 둥글게 · 보통 · 각지게 | 모서리 토큰(`R_*`)을 1.4배 / 1배 / 0.3배 |
| 움직임 | 시스템 따름 · 줄이기 · 끄기 | 표 아래 |

프리셋:

| 프리셋 | 키 | 값 |
|---|---|---|
| 기본 | `default` | 모두 기본 |
| Orca 풍 | `orca` | 미드나이트 · 촘촘 · 각지게 · 코드 글꼴 JetBrains Mono |
| Cursor 풍 | `cursor` | 그래파이트 · 화면 글꼴 Pretendard · 코드 글꼴 JetBrains Mono |
| 읽기 편하게 | `reading` | Pretendard · 글자 115% · 줄 간격 넓게 · 촘촘함 넉넉 · 둥글게 |
| 또렷하고 차분하게 | `calm` | 고대비 · 글자 110% · 움직임 줄이기 |

- 테마는 명령 팔레트(⌘K)의 "테마 바꾸기"로 차례로 돌릴 수도 있다. "설정 · 외형"은 외형 탭을 바로 연다.
  두 줄 모두 검색어를 쳐야 보인다(검색어 없는 목록은 그대로다).
- 밝은 테마(라이트·페이퍼)를 고르면 창의 시스템 모양(제목 막대, 스크롤 막대)도 밝게 바꾼다(`set_color_scheme`).
- 휴대폰 화면도 같은 셸을 쓰므로 똑같이 바뀐다.

### 글꼴

- **앱에 든 글꼴**: Pretendard(가변 굵기 WOFF2, 2.06MB)와 JetBrains Mono(가변 굵기 WOFF2, 113KB)를
  `crates/jc-app/assets/fonts`에 둔다. 둘 다 SIL Open Font License 1.1이고 라이선스 글을 옆에 둔다
  (`Pretendard-OFL.txt`, `JetBrainsMono-OFL.txt`). Pretendard는 배포본(v1.3.9)의 `PretendardVariable.woff2`를
  고치지 않고 그대로 넣었다(예약 글꼴 이름 "Pretendard"). JetBrains Mono는 v2.304의 `JetBrainsMono[wght].ttf`를 WOFF2로
  감싸기만 했다(예약 글꼴 이름 없음). 앱에 묶여 들어가지만(`include_bytes!`) 그 글꼴을 고를 때나 외형 탭을 열 때
  (견본을 그 글꼴로 보이려고) 엔진에 한 번만 등록한다(`appearance::register_bundled`·`register`, nsh `register_font`).
  등록이 끝나면 그 이름을 쓰는 글이 다시 놓인다.
- **바이너리 크기**: 두 글꼴로 모든 `jc-app` 빌드(데스크톱·Android·iOS, 시험 바이너리도)가 약 2.17MB 커진다(대부분
  Pretendard). 줄이지 않은 까닭: Pretendard는 예약 글꼴 이름이 있어 글자를 덜어 낸(subset) 파일은 OFL상 "Pretendard"라는
  이름을 쓸 수 없고, 배포본의 subset은 웹용으로 잘게 나눈 파일(`unicode-range`)이라 한 글꼴로 등록할 수 없다. 휴대폰에서
  빼는 cargo 기능은 고를 수 있는 글꼴이 기기마다 달라지므로 두지 않았다. 줄여야 하면 이름을 바꾼 한글·라틴 subset을
  따로 만들어 넣는다.
- **화면 글꼴**은 셸 바깥 틀에 `font_family`로 건다(`appearance::dress`). nsh에서 글 모양은 CSS처럼 바깥 뷰에서
  물려받으므로 사이드바·보드·대화·모달·토스트까지 모두 바뀐다. 시스템 기본이면 아무것도 걸지 않는다(예전 그대로).
  목록은 CSS처럼 앞에서부터 찾고 끝은 `system-ui`다(예: `"Noto Sans KR", "Noto Sans CJK KR", system-ui`).
- **코드 글꼴**은 고정폭 글마다 건다. 화면 코드는 `.font_family(MONO_FAMILY)` 대신 `parts::Code`의 셋 중 하나를 쓴다.
  `.code(크기)`는 글꼴과 코드 글자 크기로, 코드 덩어리(diff 줄, 로그 본문, 도구 출력, 명령)에 쓴다. `.code_inline(크기)`는
  글꼴과 화면 글자 크기(코드 글자 크기는 따르지 않는다)로, 화면 글 옆의 짧은 이름표(경로, 브랜치, 슬러그, `#n`)에
  쓴다: 코드 글자 크기를 키워도 옆 제목보다 커지지 않는다. `.mono()`는 글꼴만(입력칸처럼 크기를 따로 정한 것)이다.
  기본이면 예전과 같은 `MONO_FAMILY`(`Menlo, ui-monospace`)다. 그 밖은 고른 이름 뒤에 `MONO_FAMILY`를 붙인다. SF Mono는
  macOS가 이름으로 내놓지 않는 일이 많아 `"SF Mono", SFMono-Regular, ui-monospace, Menlo`로 `ui-monospace`를 앞에 둔다.
  diff 보기(카드 diff, 여러 갈래 diff)는 코드 글꼴을 골랐을 때만 글꼴을 넘기고(기본이면 nsh의 고정폭 글꼴 그대로,
  `pages::card::diff_font`), 크기·줄 높이는 `cfs(12.)`·`clh(18.)`이다. markdown의 코드는 `font-[family-name:..]` 클래스를
  단다.
- **직접 입력**: 타일 "직접 입력"을 누르면 이름 칸(`appear-font-input`·`appear-mono-input`)이 열린다. Enter나
  "적용"으로 고른다. 쉼표로 여러 이름을 적을 수 있고, 뒤에 시스템 글꼴(코드는 `MONO_FAMILY`)을 붙인다. `[]{}<>;\`와
  제어 문자는 버리고 120자까지 둔다. 설정 파일에는 `custom:<이름>`으로 둔다.
- **없는 글꼴**: 설치되지 않은 이름은 목록의 다음 글꼴로 그려진다(끝은 시스템 글꼴). nsh는 설치된 글꼴 목록을 주지
  않으므로, 그 이름으로 잰 글 폭이 없는 이름으로 잰 폭과 같으면 타일에 "설치되지 않았을 수 있음"을 단다
  (`appearance::maybe_missing`, `appear-<font|mono>-<key>-missing`). 앱에 든 글꼴과 기본값, macOS·iOS의 SF Mono에는
  달지 않는다. 첫 이름이 `monospace`·`system-ui` 같은 일반 이름(`look::is_generic_family`)이거나 따옴표가 섞여 잴 수
  없으면 달지 않는다. 대신 쓴 글꼴과 폭이 꼭 같은 글꼴이면 있어도 달릴 수 있어 "~일 수 있음"으로 적는다.
- **견본**: 타일마다 그 글꼴로 견본을 그린다. 시스템 기본 타일은 셸에 건 다른 화면 글꼴을 물려받지 않게
  `system-ui`로, 아직 이름을 적지 않은 직접 입력 타일은 그 칸의 기본(`system-ui`, 코드는 `MONO_FAMILY`)으로 그린다.

### 크기와 줄 간격

- 글자 크기는 `Look::text_pct`(85~130, 5% 단위)다. 작게·보통·크게 단추는 90·100·110을 고르고, 그 사이 값이면 셋 다
  고르지 않은 모양이 된다. −/+ 단추(`appear-text-dec`·`appear-text-inc`)는 5%씩 바꾸고 끝에서 흐려진다.
- 코드 글자 크기(`code_pct`, 80~130)는 글자 크기에 한 번 더 곱한다(`look::code_px`, 화면 코드는 `cfs`).
- 줄 높이를 정해 둔 글은 `line_height(px(..))` 대신 `line_height(lh(..))`(코드 글은 `clh`)로 쓴다. 글자 크기와 줄 간격을
  함께 따른다. 기본이면 값이 그대로다.

### 움직임

- 시스템 따름(기본): 예전 그대로 기기의 "동작 줄이기"를 따른다.
- 줄이기: 밀리고 커지고 흔들리는 움직임과 돌기·숨 쉬기·레이아웃 미끄러짐을 없애고, 나타나고 사라질 때 짧게 흐려지는 것과
  색이 바뀌는 짧은 전환만 남긴다.
- 끄기: 모든 움직임과 전환을 끈다(시간 0으로 곧장 끝 모습).
- 화면 코드는 nsh의 `reduce_motion` 대신 `parts::reduce_motion`(외형이 앞선다)을 쓰고, 움직임 모양(`MotionSpec`)은
  `parts`의 함수(`rise_in`, `fade_in`, `drop_in`, `pop_in`… 직접 만들 때는 `shape`, 토스트도 `shape`)로만 만든다
  (`MotionSpec::new`를 직접 부르는 곳은 아무것도 움직이지 않는 `overlay::still`뿐이다). 스타일 전환 시간은 `motion_ms`다.
  외형 탭의 움직임 줄에 기기 설정과 지금 상태("지금: 움직임 있음/줄임/없음")를 보인다. nsh-base 부품 안의 움직임은
  기기 설정만 따른다.

### 예전 설정 파일

예전 파일은 글자 크기를 `text_size`(`small`·`normal`·`large`)로만 두었다. `text_pct`가 없으면 그 이름을 백분율로 읽는다
(작게는 예전 0.92배에서 가장 가까운 90%로 옮겼다). 새 앱은 글자 크기가 이름 붙은 단계와 같으면 `text_size`도 적어
예전 앱도 읽게 하고, 아니면 지운다(예전 앱은 보통으로 읽는다). 모르는 값, 범위를 벗어난 백분율은 기본값이나 범위 안
5% 단위로 읽는다(`prefs::look_from_json`). 아주 큰 값(예: `1e10`)도 넘치지 않고 범위 끝으로 읽는다.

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
   맞춘다. 고정폭 글은 `.code(크기)`(짧은 이름표는 `.code_inline(크기)`), 정해 둔 줄 높이는 `lh(..)`·`clh(..)`. 비율이 1이면 값이 그대로다.
4. `appearance::set`이 외형을 바꾸면 적용하고 저장한 뒤 전역 시그널을 올린다. 셸(`shell::shell`)은 그 시그널을
   구독하는 `dynamic` 안에 있어 통째로 다시 그려진다. 보던 화면, 설정 탭, 쓰던 글은 `AppState` 시그널에 있으므로 남는다.
   다시 그린 셸의 바깥 틀에는 `shell-<테마>` 시험 id가 붙고, 화면 글꼴·줄 간격(`appearance::dress`)도 여기에 건다.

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

- `jc_client_core::look`: `Look { theme, accent, density, text_pct, corners, font, mono, code_pct, leading, motion }`
  (`Look::DEFAULT`), `Theme`, `Accent`, `Density`, `TextSize`(`pct`, `from_pct`), `Corners`, `Leading`, `MotionPref`,
  `UiFont`, `MonoFont`, `FontName`, `Bundled`, `PRESETS`, `Palette`, `TEXT_MIN`·`TEXT_MAX`·`CODE_MIN`·`CODE_MAX`·`PCT_STEP`,
  `snap_pct`, `first_family`, `is_generic_family`, `UI_FALLBACK`, `apply`, `current`, `map`, `map_rgba`, `text_px`, `code_px`, `space_px`, `height_px`,
  `radius_px`, `line_px`, `code_line_px`, `mix`, `contrast`, `readable_on`.
- `jc_client_core::prefs::{load_look, save_look, look_from_json, look_to_json}`.
- `jc_app::appearance`: `init`(루트 컴포넌트가 부른다), `get`(구독), `get_untracked`, `set`, `update`, `reset`,
  `cycle_theme`, `dress`, `register_bundled`, `register`, `is_registered`, `maybe_missing`, `layout`(구독), `layout_untracked`,
  `set_layout`, `cycle_layout`.
- `jc_app::parts`: `cfs`, `lh`, `clh`, `mono_family`, `Code`(`.mono()`, `.code(크기)`, `.code_inline(크기)`),
  `reduce_motion`, `motion_ms`, `timing`, `shape`, `drop_in`.
- 배치: `jc_client_core::look::Layout`, `prefs::{load_layout, save_layout, load_pins, save_pins}`, 몸통은
  `jc_app::layouts::{worktree, project, focus}`. 카드 패널을 나눠 쓰는 `pages::card::{session, review}`, 시트로 여는
  `pages::board::page_sheet`.
- 시험 id: `settings-tab-appearance`, `appear-preview`, `appear-preview-code`, `appear-preview-primary`,
  `appear-presets`, `appear-preset-<key>`, `appear-theme-<key>`, `appear-accent-<key>`, `appear-fonts`,
  `appear-font-<key>`, `appear-font-<key>-missing`, `appear-font-custom-form`, `appear-font-input`, `appear-font-apply`,
  `appear-mono-<key>`(같은 꼴로 `-missing`·`-custom-form`·`-input`·`-apply`), `appear-sizes`, `appear-text-<key>`,
  `appear-text-dec`·`-value`·`-inc`, `appear-code-dec`·`-value`·`-inc`, `appear-leading-<key>`, `appear-density-<key>`,
  `appear-corners-<key>`, `appear-motion-<key>`, `appear-motion-system-note`, `appear-motion-now`, `appear-reset`,
  `shell-<테마>`, `layout-<key>`,
  `desk-<key>`, `rail`, `rail-project:<slug>`, `tree`, `tree-filter`, `tree-card:<경로>`, `tree-pin:<경로>`,
  `tree-project:<slug>`, `tabs-strip`, `tab:<경로>`, `tab-close:<경로>`, `session`, `review-column`, `review`,
  `review-changes`, `review-goal`, `status-bar`, `projects-column`, `proj-row:<slug>`, `tasks-column`, `task:<경로>`,
  `task-new`, `sheet-scrim`.
- 화면 둘러보기(`JADECODE_SHOTS`)는 15장 뒤에 `16-layout-worktree`, `17-layout-project`, `18-layout-focus`,
  `19-theme-light`, `20-theme-graphite`, `21-settings-appearance`(기본 외형·기본 배치로 연 외형 탭 맨 위, 미리보기),
  `22-settings-features`(기능 탭), `23-settings-fonts`(Pretendard·JetBrains Mono를 고른 외형 탭의 글꼴 칸)를
  찍고, 끝날 때 처음 외형·배치로 되돌린다.
