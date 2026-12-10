# 외형(테마와 화면 크기)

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
- `jc_app::appearance`: `init`(루트 컴포넌트가 부른다), `get`(구독), `get_untracked`, `set`, `update`, `cycle_theme`.
- 시험 id: `settings-tab-appearance`, `appear-preset-<key>`, `appear-theme-<key>`, `appear-accent-<key>`,
  `appear-density-<key>`, `appear-text-<key>`, `appear-corners-<key>`, `appear-reset`, `shell-<테마>`.
