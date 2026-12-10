# UI 프레임워크 결정 (휴대폰 포함)

> 상태: **추천안, 사용자 확인 전**. 2026-12-10 작성. `candidates.md` ④의 D1·D2·D3 비교와 결정 A2를 휴대폰까지 넓혀 다시 본다. 조사는 모두 2026-12-10에 했고, 세 관점(모바일 UX, 유지보수, 이전 비용)의 심사 점수를 합쳐 추천한다.
> 범위: 화면을 무엇으로 그리는가만 다룬다. 원격 전송(Tailscale 리스너, 짝짓기), 푸시 발송, 백그라운드 재연결 같은 서버·프로토콜 주제는 `mobile.md`가 다룬다. 두 문서가 어긋나면 UI 수단은 이 문서를, 서버·프로토콜·원격·알림은 `mobile.md`를 따른다. 스파이크 번호는 S12(공통, 기준은 `mobile.md` 9절), S16·S17(`mobile.md`), S7 갱신·S13·S14·S15(이 문서)로 나눈다. 질문은 이 문서의 U1이 `mobile.md`의 C2와, U3이 C1과 같은 질문이라 함께 묻는다.
> 표시: **[추정]** 숫자나 판단이 추정임, **[미검증]** 문서·소스로만 봤고 실측하지 않음, **[확인 필요]** 다시 조회했지만 출처로 확인하지 못함, **[U#]** 이 문서 끝 「사용자가 정할 질문」.

## 1. 배경

- **사용자 지시(2026-12-10)**: "지금 시점에서 그래픽 프레임워크를 고민해야 한다." 예로 `longbridge/nsh`를 들었다. 휴대폰(Android, 그리고 아마 iPhone)도 지금부터 고려 대상이다.
- **기존 결정**
  - A2[확정]: Mac은 D1(GPUI + gpui-kit)으로 시작하고, nsh는 Android 단계에서 재평가한다(`questions.md` Q2).
  - D1 GPUI: Mac 확정. 당시 Android는 커뮤니티 `gpui-mobile` 0.1뿐, iPad는 `gpui_ios` 실험이었다.
  - D2 nsh 하나로 4플랫폼: 네이티브 뷰와 내장 터미널이 장점, "매우 초기(v0.4.0)"가 약점이었다.
  - D3 플랫폼별 네이티브(SwiftUI, Compose) + UniFFI Rust 코어: 성숙도는 높지만 UI 코드가 플랫폼 수만큼 생긴다.
  - 뺀 후보: MyGo(모바일 없음), Dioxus(기본 데스크톱 웹뷰), Flutter·Compose MP·Slint("터미널 위젯 없음·정체").
- **그 뒤 바뀐 것**
  - Mac 클라이언트가 실제로 섰다. `crates/jc-client`는 GPUI 없이 빌드되는 데이터 계층(`board.rs` 1,253줄, `view_model.rs` 1,928줄, `format.rs`, `local.rs`)과 `ui` feature 뒤의 GPUI 화면(`src/ui/` 8,677줄)으로 나뉘어 있다.
  - 현재 코드는 gpui 0.2.2만 쓰고 gpui-kit은 쓰지 않는다(`crates/jc-client/Cargo.toml`).
  - nsh는 v0.4.0에서 **v0.9.0(2026-12-09)** 으로 올라갔다. `candidates.md` ④ 표의 "v0.4.0, 2026-11"은 낡은 값이다.
  - 공식 GPUI가 단독 리포(`zed-industries/gpui`)로 나왔고 0.3.0(2026-12-09)에 실험 iOS 크레이트(`gpui_platform_ios`)가 들었다. Android는 여전히 공식 지원이 없다.
  - "Slint 정체"는 더 이상 맞지 않는다(2026년 마이너 1.15~1.19 다섯 번, 다섯 판 모두 변경 기록에 Android·iOS 항목이 있다. 1.16은 1건뿐).
- **바뀌지 않은 조건**: 네이티브 UI, 웹뷰 절대 금지(터미널·markdown·diff 포함), 사용자 한 명, 에이전트는 서버 머신에서만.

## 2. jadecode 화면 요구

출처는 코드와 문서다(`SPEC.md`, `questions.md`, `crates/jc-client/src/`). 휴대폰은 데스크톱 화면을 줄인 것이 아니라 "주의가 필요한 것만 처리하는 도구"로 본다.

| 화면·기능 | 휴대폰 | 태블릿(iPad, Android 태블릿) | 데스크톱(Mac) | 지금 구현 |
|---|---|---|---|---|
| 받은 일(인박스): 권한 승인·거부, 질문 답(선택지 + 자유 입력) | 핵심 | 있음 | 있음 | `ui/pages.rs` 274~700(`inbox_page`, `inbox_context`), `vm::inbox` |
| 오케스트레이터 대화: 여러 줄 입력, 한국어 IME, markdown 본문, 도구 칩, 아바타 | 핵심 | 있음 | 있음 | `ui/chat.rs`, `ui/input.rs` |
| 카드 목록(주의 기준 묶음), 카드 상세, `task.md`·보고 읽기 | 핵심 | 있음 | 있음 | 주의 판정은 `board_view.rs` 69~217(`card_faces`)과 칸반 거르기. `vm::group_cards`는 있지만 지금 UI는 쓰지 않는다(시험에서만 부름). 카드 상세는 `board_view.rs` 801~1212(`card_pane`) |
| 새 카드, 빠른 질문, 들어온 일 분류 | 있음 | 있음 | 있음 | `ui/overlay.rs` 165~240(빠른 질문), 355~464(새 카드), `board_view.rs` 372~800(들어온 일) |
| 칸반 열 사이 드래그 | 없음("단계로 옮기기" 시트나 길게 누르기로 대신) | 터치 드래그 | 마우스 드래그 | `board_view.rs` 218~298, `on_drag` 344·430행 |
| diff | 요약만(선택) | 전체 | 전체 | `board_view.rs` 1265~1387, 로컬 `git` 호출 |
| 터미널(PTY 넘기기, 2차) | 없음(대화 화면으로 붙기, A10) | 있음 | 있음 | 미구현, 외부 Terminal.app |
| 봇 목록, 커넥터 설정 | 읽기 정도 | 있음 | 있음 | `pages.rs` 976~1321 |
| 푸시 알림, QR 짝짓기 | 필요 | 필요 | 필요 없음 | 없음(`mobile.md`) |
| 로컬 백엔드 띄우기, 폴더·터미널 열기, 자체 업데이트, OS 메뉴 | 없음 | 없음 | 데스크톱 전용 | `local.rs`, `ui/mod.rs` 850~917 |

- 휴대폰에서 꼭 맞아야 하는 것: 한국어 조합(특히 보내기 직전 조합 확정. Mac 입력창은 조합 중 Enter를 조합 확정에만 쓰고 보내지 않는다, `ui/input.rs` 202~207행), 키보드 위로 입력창 유지, 긴 대화 스크롤(코어가 최근 이벤트를 1,000개까지 둔다, `board.rs` 71행 `RECENT_CAP`), 화면 읽기(VoiceOver, TalkBack), 길게 눌러 선택·복사.
- 태블릿은 휴대폰 화면 + 3칸 레이아웃, 칸반, diff 전체, 터미널(2차)이다.

## 3. 후보별 현황 (2026-12-10 조사)

### 3-1. nsh (longbridge/nsh)

- **정체**: Rust UI 엔진. 그리는 것은 각 플랫폼의 네이티브 뷰다(iOS UIKit + CoreText, Android View + `StaticLayout`, macOS AppKit). Windows(Win32), Linux(GTK 4), GPUI, 터미널(ratatui), 웹(HTML·CSS) 백엔드도 있다. 반응형 그래프(Solid 식 signal), Taffy 0.16 레이아웃, 컴포넌트를 플랫폼끼리 공유한다. TSX 앱은 QuickJS를 싣지만 순수 Rust 앱은 JS VM을 넣지 않는다. GPUI의 포크가 아니라 GPUI 용어를 빌린 새 엔진이다(README 감사의 글).
- **성숙도**

| 항목 | 값 |
|---|---|
| 공개 | PR #1 2026-10-16, crates.io 0.1.0 2026-10-17, 약 8주 |
| 판 | v0.9.0(2026-12-09). 0.1.0부터 15판, 0.5.1(11-14) 뒤로는 2~5일마다 릴리스 |
| 릴리스 규모 | 0.8.0 이후 0.9.0까지(0.8.1 포함) PR 883개, 기여자 83명. AI 보조 비중이 크다(`CLAUDE.md`, `AGENTS.md`, 작성자 "claude") |
| 규모 | 별 약 4.3k, 포크 345, 열린 이슈 78, 열린 PR 34, 커밋 3,977(2026-12-10 GitHub 화면) |
| 라이선스·주인 | Apache-2.0, Longbridge |
| 프로덕션 앱 | 확인 못함. Longbridge 데스크톱 제품(Longbridge Pro)은 GPUI라고 문서에 있음 |

- **jadecode에 맞는 점**: 시스템 텍스트 필드가 곧 `Input`이라 IME·선택 메뉴가 시스템 것이다. `on_composition_change`, `commit_composition()`이 있고 "보내기 버튼을 누를 때 조합 중인 글자를 먼저 확정하는 대화 입력창"을 문서가 직접 다룬다(`forms-and-keyboard.md`). 반대로 return 키에 대해서는 "조합을 확정하는 return은 확정만 하고 보내지 않는다"고 적혀 있다. 지금 Mac 입력창과 같은 동작이다. 역순 대화 `List`, 스트리밍 markdown `TextView`, `DiffView`, WebSocket 바이트로 먹이는 `Terminal`(vte 0.15, 조합 표시 옵션)이 내장돼 있다. safe area, `keyboard_height()`, APNs·FCM 훅(`nsh-extra` push)도 있다.
- **약점**
  - 매 마이너마다 이름이 바뀐다(0.9.0: `VirtualList`→`List`, `Stack/Screen/Modal`→`NavStack/NavPage/Dialog`).
  - Android 열린 버그(2026-12-10 기준): #5298(`stack.pop()`으로 뒤로 가면 드러나는 페이지가 떠나는 페이지 위에 그려짐, 12-09 열림, 수정 PR #5300 검토 중), #5263(`Sheet`·슬라이드 `Dialog`가 열리기 전 한 프레임을 다 열린 채 그림, 12-09 열림, 수정 PR #5272 검토 중), #4999(약 1,000자 문단의 RichEditor가 키마다 여러 번 다시 모양 잡음, 관리자가 세 곳 확인, PR #5005가 둘을 고침, 나머지 하나는 백로그). 둘 다 열린 지 하루이고 고침이 검토 중이라 "오래 방치된 버그"는 아니다.
  - 한국어를 다룬 이슈가 없다("korean" 검색 결과는 중국어 URL 이슈 #1403 하나). CJK 수정은 중국어·일본어 경로였다. 접근성 상태 낭독 문구에 한국어가 들어 있을 뿐이다.
  - iPad 전용 동작(분할 화면, Stage Manager) 문서 없음. 하드웨어 키보드는 Shift+Return 줄바꿈 정도만 언급. 칸반 드래그 컴포넌트는 없고 pan 제스처·animated value로 직접 만든다. 터미널 안 텍스트 선택 문서 없음.
  - 라이브 영역(`accessibility_live_region`)은 문서상 TalkBack·macOS VoiceOver·웹·Windows만 해당하고 iOS VoiceOver는 빠져 있다. iOS에서는 `announce_for_accessibility`로 읽혀야 한다.
  - 도구 고정: `nsh` CLI(모든 템플릿에 필요)와 내려받는 런타임 구성요소, MSRV 1.97. README는 "표준 Cargo 또는 `huacnlee/cargo`"로 빌드된다고 적어 Cargo 포크는 필수가 아니다.
  - GPUI 백엔드(`nsh-platform-gpui`)는 Zed `gpui`가 아니라 Longbridge의 실험 포크 `gpui-fast` 0.1.22 위에 있다. jadecode의 gpui 0.2.2와 타입이 맞지 않으므로 "GPUI 화면을 하나씩 nsh로 옮기기"는 지금 쓸 수 없다.
  - 의존성 중복: nsh 작업공간은 tokio-tungstenite 0.28(그 아래 tungstenite는 0.30을 따로 씀), jadecode는 tokio-tungstenite 0.30. 두 벌이 컴파일된다(해는 없음 [미검증]).

### 3-2. GPUI 모바일

- **iOS**: Zed PR #63068(2026-10-14 머지) → `gpui_platform_ios` 0.3.0(2026-12-09). 작성자 표현은 "initial support, not full desktop or mobile feature parity". 시험은 iPhone·iPad 시뮬레이터에서만 했고 실기기는 "링크된다"는 말뿐이다. Return 키와 하드웨어 단축키가 GPUI key event로 오지 않아 Enter로 보내기가 깨진다. 네이티브 edit menu가 없고 VoiceOver 언급이 없다.
- **Android**: 공식 없음. 커뮤니티 `itsbalamurali/gpui-mobile`(별 599, crates.io는 0.1.0 한 판(2026-03-03), 머지는 사실상 1명 [확인 필요], 관리자가 2026-12-09 `wearekesk` 조직으로 옮길 계획이라고 밝힘)뿐이고 `gpui-pre` =0.3.12에 고정돼 있다. README는 Android arm64만 ✅, armv7·x86_64는 "Untested"다. gpui-kit 0.7.0 Android 전수 시험(#3310, 2026-09-29 열림, 11-28 닫힘, 주로 에뮬레이터)에서 `on_drag` 기반 컴포넌트가 손가락 드래그를 무시했고(GPUI 드래그 앤 드롭이 마우스 전용. jadecode 칸반이 `on_drag`를 씀. 고친 것은 Slider뿐), `show_soft_keyboard`가 동작하지 않았다.
- **버전 분열**: 공식 `gpui` 0.3.0과 `gpui-pre`(gpui-kit 0.13은 =0.3.16, gpui-mobile은 =0.3.12)가 갈라졌다. alias만 바꿔도 `cargo check`에서 오류 50개(7종, 작성자는 "모두 기계적"이라 함, Spaceport #481). 데스크톱·iOS·Android를 한 GPUI 판으로 맞출 수 없다.
- **방향**: Zed는 2025-12-12에 "without a Zed use case, I can't validate this code"라며 iOS PR #43655를 닫았다가, 2026-07에 구현 없는 모바일·터치 API 표면(#60496)과 2026-10에 실험 iOS(#63068)를 받았다. Android 계획은 없다. gpui-mobile #96(2026-12-04)에서 이슈 작성자가 "gpui-fast 관리자가 모바일을 목표로 하지 않는다며 nsh.dev를 가리켰다"고 전했다(2차 인용, 원문 확인 못함).

### 3-3. 네이티브 UI + Rust 코어

- **UniFFI** 0.33.0(crates.io 2026-11-25), Mozilla, MPL-2.0. Firefox, Element X(matrix-rust-sdk)가 프로덕션에서 쓴다. 1.0 전이라 마이너마다 깨지는 변경이 있다(2026년에 0.31·0.32·0.33 세 번. 0.33은 모듈 이름 기본값과 Kotlin 옵션 이름이 바뀜). 0.33에 실험 JNI Kotlin 바인딩이 새로 들었다. Rust 쪽은 tokio WebSocket을 그대로 갖고, 상태를 콜백으로 Swift `@Observable`·Kotlin `StateFlow`에 민다.
- **SwiftUI(iPhone, iPad)**, **Jetpack Compose(Android)**: IME·접근성·스크롤·키보드 회피가 OS 것이다. `ui/input.rs`(1,136줄) 같은 자체 입력창이 필요 없다.
- **터미널**: iOS·iPad는 SwiftTerm(MIT, Secure Shellfish·La Terminal 사용, v1.99.4(2026-11-24)·1.99.5(2026-12-01)에서 iOS 한국어 겹모음·겹받침 조합 수정, 최신 1.99.6 2026-12-08, 2.0 직전 미리보기 계열). Android는 Termux 앱 릴리스가 0.118.3(2025-05-22) 이후 없고 `setComposingText`를 다루지 않아 한글 조합 중 글자가 안 보일 것으로 본다(소스로 추정 [미검증]). Android 터미널은 Rust 격자(`alacritty_terminal`) + Canvas 그리기를 직접 만들어야 한다 [추정 500~900줄].
- **Crux**(Red Badger, `crux_core` 0.20.0 2026-08)는 뺀다. 부수 효과(HTTP 등)를 셸이 실행하는 구조라 WebSocket 연결을 Swift·Kotlin으로 다시 써야 하고, 바인딩을 젊은 BoltFFI로 바꿨다(README).
- **Compose Multiplatform**(F안: Android + iOS를 Kotlin 하나로): 1.13.0(2026-12-01), iOS 안정은 1.8.0(2025-05)부터. iOS는 UIKit이 아니라 Skia로 그린다(웹뷰가 아니므로 금지 조건에는 안 걸림). UIKit 텍스트 입력(`usingNativeTextInput`, `UITextInput` 기반)은 `@OptIn(ExperimentalComposeUiApi)`가 필요한 필드별 선택이고 기본은 Compose 공통 입력이다. 이 선택지가 든 판(1.11이라는 값)은 [확인 필요]. JetBrains 문서는 IME·한국어를 다루지 않는다. iOS 앱이 약 9MB(JetBrains)~20~30MB(커뮤니티 측정) 커진다 [확인 필요]. iOS 바인딩에 Gobley(UniFFI KMP 바인딩의 포크, 원본은 유지 중단, 별 449)가 필요하다.

### 3-4. 기타 재검토 결과

| 후보 | 2026-12 상태 | 판정 |
|---|---|---|
| Slint 1.19.1(2026-11-24) | Android 1.5~, iOS 1.12~(1.12.0 "Initial iOS support"), 2026년 릴리스마다 Android·iOS 항목. 자체 렌더. 터미널·diff 없음, 저수준 텍스트 캔버스 없음. 라이선스는 GPL-3.0 / 로열티 없는 라이선스 / 상용 중 택일. 열린 IME 버그 #15368(Android에서 조합 중 Enter를 누르면 줄바꿈이 가끔 사라짐, Samsung 키보드 한국어로 보고, 2026-12-05 열림, 수정 PR #15426 검토 중), #10861 [확인 필요] | "정체"는 철회. 한국어 Enter를 직접 깨는 버그는 고침이 검토 중이지만 터미널·캔버스가 없어 아래 순위 |
| Flutter 3.50(2026-11-11) | 모바일 성숙도 최고, Semantics 강함. #142894(iOS 한국어 키보드가 글자를 바꿀 때 삭제 범위가 어긋남, 2024-02 열림, 마지막 활동 2024-08)는 `DeltaTextInputClient`를 쓰는 자체 편집기(super_editor)에서 보고된 것이라 기본 `TextField` 영향은 [확인 필요]. 터미널 xterm.dart 정체(pub.dev 마지막 판 4.0.0이 2024-02, 마지막 커밋 2025-06은 [확인 필요]). Rust 연결 flutter_rust_bridge(최신 안정 2.13.0, 2026-08)는 사실상 1인 유지 | 세 번째 언어(Dart) + 1인 다리. 아래 순위 |
| Makepad | crates.io `makepad-widgets` 1.0.0(2025-05-13) 뒤 새 판 없음, main API가 크게 흔들림 [미검증] | 제외 |
| Dioxus Native / Blitz | 0.8 alpha, Blitz 스스로 beta, 모바일 GPU 실험 | 2027년 이후 재검토 |
| egui, Iced | egui는 iOS 없음, Iced는 공식 모바일 없음 | 제외 |
| Tauri mobile | 시스템 웹뷰 | 제외 확정 |

### 3-5. 플랫폼 지원 (2026-12-10)

| 경로 | macOS | iPhone | iPad | Android |
|---|---|---|---|---|
| GPUI | 정식(jadecode 0.2.2, 공식 최신 0.3.0) | 공식 실험, 시뮬레이터만 검증 | 같은 크레이트, iPad 전용 동작 없음 | 공식 없음. 커뮤니티 1개, arm64만 ✅ |
| nsh 0.9.0 | AppKit, 14+ | UIKit, 15+ | iOS 백엔드로 동작, iPad 문서 없음 | Android View, API 26+, 열린 화면 버그 |
| SwiftUI + Compose + UniFFI 0.33 | (GPUI 유지) | 정식 | 정식 | 정식 |
| Compose MP 1.13 | JVM 데스크톱(쓰지 않음) | 안정, Skia 렌더 | 안정 | Jetpack Compose |
| Flutter 3.50 | 있음 | 성숙 | 성숙 | 성숙 |
| Slint 1.19 | 정식 | 1.12~(첫 판은 "initial") | 1.12~ | 1.5~ |

### 3-6. 휴대폰 핵심 능력 (2026-12-10)

| 경로 | 한국어 IME | 화면 읽기 | 텍스트 선택 | 터미널 | markdown | diff |
|---|---|---|---|---|---|---|
| GPUI 모바일 | UITextInput·InputConnection 다리 있음, 한글 조합 사례 없음, iOS Return 미전달 | iOS VoiceOver 근거 없음, Android `accesskit_android` 2026-12-09 연결 [확인 필요] | gpui-kit `touch_selection`, Android 롱프레스 오선택(#3310) | 없음(직접) | gpui-kit TextView | gpui-kit diff, 모바일 미검증 |
| nsh | 시스템 텍스트 필드, 한국어 미검증 | 네이티브 계층 그대로(iOS 라이브 영역은 없고 `announce`로 대신) | `selectable`, 플랫폼 제스처 | 내장 `Terminal`(vte 0.15, 선택은 문서 없음) | `TextView` GFM·스트리밍 | `DiffView` |
| SwiftUI / Compose | OS 그대로(Samsung 키보드 조합 버릇은 2026년 기준 [미검증]) | 완전 | `.textSelection` / `SelectionContainer` | iOS SwiftTerm, Android 직접 | 라이브러리 또는 Rust `MdBlock`을 그림 | Rust에서 색 입힌 줄 → 목록 [추정 150~300줄/플랫폼] |
| Compose MP(iOS) | 기본 Skia 입력, 한국어 근거 없음 | 다리로 연결, UIKit보다 약함 [추정] | 1.12부터 iOS식 핸들 | 장난감 수준(별 6) | mikepenz 렌더러 | 직접 |
| Flutter | iOS #142894 열림(자체 편집기 경로, 기본 `TextField` 영향 [확인 필요]) | 강함 | 있음 | xterm.dart 정체 | flutter_markdown_plus | 직접 |
| Slint | Android #15368 열림(수정 PR 검토 중) | AccessKit, 수준 [미검증] | 1.19 네이티브식 핸들 | 없음, 캔버스도 없음 | 인라인 위주 | 없음 |

## 4. 심사 결과

후보는 일곱 안이다.

- (A) GPUI 전부: 데스크톱 + 공식 iOS + 커뮤니티 Android.
- (B) nsh 전부: Mac 클라이언트도 nsh로 바꿈.
- (C) Mac GPUI 유지 + iPhone·iPad SwiftUI + Android Jetpack Compose, UniFFI 코어.
- (D) Mac GPUI 유지 + 휴대폰·태블릿은 nsh.
- (E) Mac GPUI 유지 + 모바일 Flutter.
- (F) Mac GPUI 유지 + 모바일 Compose Multiplatform, UniFFI(+Gobley) 코어.
- (G) Slint. 심사마다 범위가 달랐다: 모바일 UX는 "모바일(또는 전부)", 유지보수는 "전부", 이전 비용은 "모바일만". 그래서 합계를 다른 안과 그대로 견주기 어렵다.

| 후보 | 모바일 UX | 유지보수 | 이전 비용 | 합계(30점) |
|---|---|---|---|---|
| **(C) GPUI Mac + SwiftUI + Compose** | **9** | **6.5** | 6 | **21.5** |
| (D) GPUI Mac + nsh 모바일 | 7 | 6 | **7** | 20 |
| (F) GPUI Mac + Compose MP | 6 | 5.5 | 6.5 | 18 |
| (B) nsh 전부 | 7 | 4 | 3.5 | 14.5 |
| (E) GPUI Mac + Flutter | 5.5 | 3.5 | 5 | 14 |
| (G) Slint | 4 | 4.5 | 5.5 | 14 |
| (A) GPUI 전부 | 2.5 | 3 | 4 | 9.5 |

- 세 심사 모두 **Mac은 GPUI 유지**, **코어 추출을 지금 바로**, **A·B는 지금 하지 않음**에 같은 의견이다.
- 갈린 곳은 C와 D의 순서다. 모바일 UX와 유지보수는 "C가 기본값, D는 스파이크로 도전", 이전 비용은 "D 먼저, 실패하면 F나 C"였다.
- C와 D의 차이는 30점 중 1.5점이고, 점수는 문서 조사로 매긴 판단이다 [추정]. 이 차이만으로 D를 버릴 근거는 안 되므로 7절 맞대결로 가린다.

**결격 사유**

| 후보 | 결격(확정) | 조건부 결격(스파이크에서 재현되면) |
|---|---|---|
| (A) | iOS VoiceOver 근거 없음. iOS에서 Return이 키 이벤트로 오지 않아 Enter로 보내기 깨짐. Android가 1인 커뮤니티 레이어이고 공식 GPUI와 판이 갈림. Zed·Longbridge 모두 모바일 의도 없음. 터미널 없음 | |
| (B) | 잘 돌아가는 Mac 클라이언트를 8주 된 0.x 의존성 위로 옮김. nsh가 멈추면 모든 플랫폼을 한꺼번에 잃음. gpui 0.2.2에서 점진 이전할 다리 없음 | Android 화면 버그, 한국어 조합 실패 |
| (C) | 없음 | |
| (D) | 없음 | Android 화면 버그(#5298·#5263, 둘 다 수정 PR 검토 중)가 고친 판에서도 실기기에서 재현되거나 한국어 조합 손실이 실기기에서 재현. 마이너 업그레이드 비용이 반나절을 넘음 |
| (E) | flutter_rust_bridge 1인 유지. 터미널 정체 | iOS 한국어 삭제 범위 버그 #142894(2년 넘게 열림)가 기본 `TextField`에서도 재현 |
| (F) | | iOS 한국어 조합이 기본 입력과 실험 네이티브 입력 모두에서 실패. Gobley가 멈추면 iOS 빌드 경로가 끊김 |
| (G) | 터미널 위젯·캔버스 없음 | Android #15368(조합 끝 Enter 손실)이 대화 입력창에서 재현 |

## 5. 추천

### 추천안: Mac은 GPUI 유지, 휴대폰·태블릿은 Rust 코어 위의 얇은 네이티브 UI. 기본값 C, 도전자 D

1. **Mac은 GPUI(0.2.2)를 유지한다.** 8.7k줄의 동작하는 화면을 버릴 만한 이득이 어느 안에도 없다.
2. **공통 클라이언트 코어를 지금 뽑는다**(6절). 모든 후보에 필요하고, 이 작업이 끝나면 휴대폰 UI 선택은 "UI 코드만 버리면 되는" 결정이 된다.
3. **휴대폰·태블릿 UI의 기본값은 C**(iPhone·iPad SwiftUI, Android Jetpack Compose, UniFFI)다.
4. **nsh(D)는 맞대결 스파이크(7절 S7 갱신판)로 도전한다.** 한국어 조합, 화면 버그, 업그레이드 비용 기준을 모두 넘으면 D를 채택한다. 휴대폰 UI 코드베이스 하나(Rust, FFI 없음)를 아낀다.
5. 결과가 섞일 수 있다. 예: iPhone·iPad는 SwiftUI, Android는 nsh가 Android 기준을 통과할 때만 nsh.
6. 플랫폼 순서는 기존대로 Android 먼저, 그다음 iPhone·iPad다. 단 C·D 모두 iPhone을 같은 코어로 바로 붙일 수 있게 둔다.

### 근거

- **C가 합계 1위이고 세 관점 중 둘에서 1위다.** 한국어 IME, VoiceOver·TalkBack, 선택, 스크롤, 키보드 회피, 푸시가 모두 OS 것이라 "검증할 것"이 가장 적다. iPad 터미널(2차)도 SwiftTerm으로 가장 강하다. 위험은 의존성이 아니라 우리 코드량(UI 세 벌)에 있고, AI 에이전트가 가장 잘 아는 스택이라 그 비용이 줄어든다.
- **D가 바로 뒤다.** 같은 네이티브 뷰라 천장이 C에 가깝고, Rust 하나라 FFI가 없으며, Android와 iPhone을 한 코드로 낸다. 그러나 8주 된 0.x이고 2~5일마다 판이 나오며 마이너마다 이름이 바뀌고, Android에 눈에 보이는 화면 버그가 열려 있으며(고침은 검토 중), 한국어를 아무도 시험하지 않았다. 문서로는 가릴 수 없고 실기기로만 가린다.
- **사용자가 짚은 nsh를 전부(B)로 쓰지 않는 이유**: nsh가 jadecode 조건(네이티브 뷰, 웹뷰 없음, WebSocket 터미널)에 가장 잘 맞는 단일 Rust 경로인 것은 맞다. 다만 Mac은 이미 돈다. nsh를 휴대폰에서 먼저 증명하면 B는 나중에 더 싼 위험으로 할 수 있다(아래 경로 ③).
- **기다리는 비용이 0에 가깝다.** 스파이크 전까지 할 일(코어 추출)은 C·D가 똑같다. 다만 맞대결은 S7·S13 각 5일과 S14 2~3주 관찰이 들어, 판정은 빨라야 3~4주 뒤다.

### 추천이 틀렸을 때 갈아탈 경로

| 상황 | 갈아탈 곳 | 버리는 것 | 비용 |
|---|---|---|---|
| ① C로 갔는데 nsh가 수개월 안정되고 Android 버그가 닫힘 | D(휴대폰 UI를 nsh로) | SwiftUI·Compose 휴대폰 UI(각 3~4k줄 [추정]), UniFFI 파사드는 남겨도 됨 | M |
| ② D로 갔는데 nsh가 멈추거나 업그레이드가 계속 깨짐 | C(또는 Android만 Compose) | nsh 휴대폰 UI(3~4k줄 [추정]). 코어는 그대로, 파사드에 UniFFI 주석 추가(0.5~1k줄) | M~L |
| ③ D가 수개월 안정, 데스크톱 한 벌로 줄이고 싶음 | B(Mac도 nsh) | GPUI 화면 8.7k줄 | L. 그때 다시 판단 |
| ④ C의 UI 세 벌이 너무 무거움 | F(Compose 코드를 iOS로 재사용) 또는 Mac을 SwiftUI로(iPad 코드 재사용) | iOS SwiftUI 또는 GPUI 화면 | M~L |
| ⑤ GPUI Mac이 막힘(0.3 이동 실패, 업스트림 방치) | Mac SwiftUI(iPad 코드 재사용) 또는 nsh Mac | GPUI 화면 | L |

- 되돌릴 수 없는 작업은 코어 추출뿐이고, 그것은 어느 경로에도 필요하다.
- 경로 ②를 싸게 유지하려면 nsh 화면이 코어를 Rust로 직접 부르더라도 **UniFFI로 내보낼 수 있는 모양의 파사드만** 부르게 한다(6절 규칙 5).

## 6. 지금 바로 할 일

### 6-1. 데이터 계층 분리: 파일이 갈 곳

크레이트 구성 제안:

- `crates/jc-proto`(새): 주제 함수, `CHAT_KINDS`, 판 정보, RPC 타입. `jc-core`의 rusqlite·serde_yaml·sha2를 휴대폰에 끌고 가지 않으려는 것이다.
- `crates/jc-client-core`(새): GPUI도, 프로세스 실행도, 데스크톱 경로도 없는 클라이언트 코어. 연결·재연결, 스냅샷 + seq, 뷰모델, 컨트롤러.
- `crates/jc-client`(지금 크레이트): GPUI Mac 앱. `embed` feature 뒤에 로컬 서버를 둔다.
- 나중에 선택에 따라 `crates/jc-ffi`(UniFFI, C·F) 또는 `crates/jc-mobile`(nsh, D).

| 지금 | 갈 곳 | 할 일 |
|---|---|---|
| `src/board.rs` | `jc-client-core` | `Connection { socket }`(212~214행)과 `UnixStream`(245~248, 277행)을 전송 trait로 바꾼다: Unix 소켓 또는 TCP + 기기 토큰(`mobile.md`). `discover`(218~241행, 로컬 `server.json`)는 데스크톱 쪽으로 |
| `src/view_model.rs` | `jc-client-core` | `collect_diff`·`git`(831~902행, `std::process::Command`)을 빼고 서버 `card.diff` RPC로 바꾼다. `swap_red_blue`(1290~1313행, GPUI 0.2.2 SVG 버그 우회)는 `ui/`로 옮긴다 |
| `src/format.rs` | `jc-client-core` | 그대로 |
| `src/ui/theme.rs` | `jc-client-core`의 토큰 데이터 | GPUI 없는 색·크기·시간 토큰이라 그대로 옮긴다. GPUI 색 변환만 `ui/`에 남긴다 |
| `src/ui/prefs.rs` | 설정 타입은 코어, 저장 위치(5~18행)는 플랫폼 쪽 | |
| `src/ui/mod.rs` 136~261, 518~985행 | `jc-client-core`의 `controller` | `Action`·`Outcome`·`Live`, `spawn_action_thread`·`run_action`, `spawn_subscription_thread`(2초 재연결) |
| `src/ui/mod.rs` 1581~1622, 1756~1866행 | `jc-client-core`의 `controller` | 알림 판단(새 인박스, 카드 끝남), 말 걸 대상·답 보낼 곳 판단(`talk_target`·`say_to_card`·`answer`) |
| `src/ui/mod.rs` 523~553행 | `jc-client` 데스크톱 계층 | `notify_desktop`(osascript), `open_path` |
| `src/local.rs`, `src/logging.rs` | `jc-client`, `embed` feature | 서버 내장, PATH 보강, `dup2`·`isatty`. `lib.rs` 16행의 `ensure_backend` 재수출도 feature 뒤로 |
| `Cargo.toml`의 `jc-server`, `libc`, `jc-core` | `jc-server`·`libc`는 `embed`로 optional, `jc-core`는 `jc-proto`로 | |
| `src/ui/` 나머지 | `jc-client`(GPUI) | 그리기만 남긴다 |

- 규모는 옮기기 위주로 1~2.5k줄이다 [추정].
- 확인 방법: `cargo build -p jc-client-core --target aarch64-linux-android`와 `--target aarch64-apple-ios`가 된다. 이 컨테이너에는 x86_64 Linux 타깃만 있어서 Mac에서 확인한다.
- 서버 쪽 필요 작업(`card.diff`, 짝짓기, 원격 리스너, 푸시)은 `mobile.md`에 둔다.

### 6-2. 데스크톱 작업이 버려지지 않게 지킬 규칙

1. **새 로직은 코어에 먼저 쓴다.** 어떤 카드를 보일지, 누구에게 말할지, 언제 알릴지 같은 판단은 `ui/`에 두지 않는다. `ui/`는 레이아웃·그리기·입력만 갖는다.
2. **코어에 금지**: `gpui` import, `std::process`, 로컬 워크스페이스 경로 조합, `libc`, 데스크톱 알림. CI에서 `jc-client-core`를 `--no-default-features`로 따로 빌드해 지킨다.
3. **뷰모델은 그릴 준비가 된 데이터를 낸다.** 묶인 카드, 대화 줄, 인박스 항목, markdown 블록(`MdBlock`), diff 줄, 상태 색 이름까지 코어가 만든다. 각 UI는 그리기만 하므로 세 벌이 되어도 중복이 레이아웃에 그친다.
4. **markdown·diff 파싱은 코어 한 곳에 둔다.** 인라인 스타일·링크 지원(지금 `strip_inline`은 `**`·`__`만 지우고, 주석과 달리 `` ` ``는 남긴다, `view_model.rs` 779~781행)도 코어에 더한다.
5. **파사드 모양을 FFI 친화로 둔다.** 명령은 들어가고 스냅샷은 콜백으로 나오는 액터 하나. 공개 타입에 `serde_json::Value`를 쓰지 않고(`EventRow.body: Value`는 거울 레코드로 바꾼다. `Bubble`은 이미 값 없는 enum이라 그대로 된다), `&mut self` async를 밖에 드러내지 않는다. 지금 `Board::call()`이 대기 중 알림을 버려 연결을 둘 쓰는 구조는 액터 안에 감춘다.
6. **GPUI 판은 일부러 정한다.** 0.2.2에 머물거나 공식 0.3.x로 옮긴다(따로 카드, 며칠~1주 [추정]. 공식 리포는 MSRV를 보장하지 않고 최신 stable을 따르며 `rust-toolchain.toml`을 1.100.0에 고정했다). `gpui-pre`·`gpui-fast`는 쓰지 않는다. gpui-kit 0.13은 `gpui-pre` =0.3.16에 묶여 있으므로 지금 들이면 갈라진 계열로 들어간다.
7. **`ui/input.rs`를 더 키우지 않는다.** Mac 전용으로 두고, 휴대폰은 시스템 입력창을 쓴다.
8. **휴대폰 레이아웃을 GPUI에 만들지 않는다.** 반응형 분기는 Mac 창 크기 대응까지만 한다.
9. **아바타 SVG는 코어에서 래스터로도 낼 수 있게 한다**(resvg). SwiftUI·Compose는 SVG를 기본으로 못 그린다.
10. **어느 프레임워크의 웹뷰 컴포넌트도 켜지 않는다**(nsh `web-view`와 웹(HTML·CSS) 백엔드, gpui-kit `gpui-webview`(wry) 포함).

## 7. 스파이크

공통: 실기기에서 잰다. 결과에 기기·OS 판·키보드 이름·프레임워크 판을 적는다. 시제품은 `spikes.md` 공통 규칙대로 work 폴더에 두고 레포에 커밋하지 않는다. 6-1의 코어 추출이 먼저다(S12).

### 필요한 도구

| 도구 | 쓰는 곳 | 비고 |
|---|---|---|
| Apple silicon Mac + Xcode | iPhone 빌드(nsh, SwiftUI, UniFFI XCFramework) | 기기 설치에 Apple ID. APNs 푸시와 배포에는 유료 Apple Developer Program[U3] |
| Android SDK + NDK(r25 이상), `cargo-ndk`, JDK 17, Gradle 또는 Android Studio | Android 빌드 | Linux나 Mac 어느 쪽이든 됨 |
| `rustup target add aarch64-linux-android aarch64-apple-ios aarch64-apple-ios-sim` | 코어 교차 빌드 | nsh는 MSRV 1.97, 공식 gpui 리포는 1.100.0 툴체인 고정(MSRV 보장 없음) |
| `nsh` CLI 0.9.0 고정(4 판정 때는 고침이 든 판도) | S7 | 런타임 구성요소를 내려받음 |
| `uniffi` 0.33 | S13 | Kotlin은 JNA AAR 필요 |
| 실기기 | 전부 | Samsung Galaxy(Android 14+, Samsung 키보드 + Gboard), iPhone(iOS 26/27)[U4] |
| jc-server가 도는 Mac + Tailscale | 전부 | 원격 리스너는 `mobile.md`·S10 |

### S12. 모바일 코어 빌드 (공통, 정본은 `mobile.md` 9절)

- 아래는 UI 맞대결에 필요한 부분만 요약한다. 크기·지연·IME 기준과 예상 시간(2일)은 `mobile.md` 9절의 S12를 따른다.

- 가설: H1 `jc-client-core`가 Android arm64와 iOS arm64로 빌드된다. H2 휴대폰에서 tailnet 주소의 jc-server에 `ws://`로 붙어 `events.subscribe{from_seq}`를 받는다. H3 strip·LTO 릴리스 코어가 ABI당 8MB 이하다 [추정 3~8MB].
- 통과 기준: H1·H2 통과. H3은 기록.
- 의존: 6-1 추출, `mobile.md`의 TCP 전송.

### S7 갱신. nsh 휴대폰 시제품 (Android + iPhone, 5일)

기존 S7(Mac + Android 에뮬레이터, 1~1.5일)을 바꾼다. Mac 화면은 이미 GPUI로 있으므로 휴대폰 실기기와 한국어에 집중한다.

- 화면: (1) 인박스 승인·거부·답(선택지 + 자유 입력) (2) 오케스트레이터 대화(역순 `List`, 스트리밍 markdown, 여러 줄 `Input`(`submit_behavior(Submit)`), Enter 보내기, 하드웨어 키보드에서 Shift-Enter 줄바꿈) (3) 주의 기준 카드 목록 → 카드 상세 push/pop, 길게 눌러 "단계로 옮기기".
- 코어: S12의 `jc-client-core`를 Rust로 직접 링크한다.
- 통과 기준(모두 필요):
  1. **한국어 조합**: Samsung 키보드, Gboard, iOS 두벌식에서 "안녕하세요, 반갑습니다"를 3줄로, "괜찮았다 읽었습니다"를 입력. 자모 손실·중복·분리 없음. 음절 중간 지우기(갑→가) 바름. 조합 중 보내기 버튼을 누르면 조합 중인 글자까지 확정해 한 번에 보냄(`commit_composition()`). 조합 중 Enter는 Mac 입력창(`ui/input.rs` 202~207행)과 nsh 문서대로 조합만 확정하고 다음 Enter가 보냄. 어느 쪽이든 마지막 글자 손실·빈 메시지·중복 없음(각 20/20). 조합 중 포커스를 옮겨도 글자 손실 없음. Shift-Enter 줄바꿈은 하드웨어 키보드에서만 잰다.
  2. **키보드 회피**: 키보드가 올라오고 내려가는 동안 입력창이 키보드 바로 위에 붙어 있고 마지막 메시지가 보인다. 세로·가로 모두 safe area 바름.
  3. **스크롤**: markdown 대화 1,000줄에서 30초 플링 중 16ms 넘는 프레임 없음(Android GPU 프로파일러, Instruments). 맨 아래로 가기 동작.
  4. **내비게이션**: Android 뒤로 제스처·iOS 밀어서 뒤로로 push/pop 50회, 이전 페이지가 겹쳐 그려지지 않음(#5298), 시트 깜빡임 없음(#5263). 우회가 50줄 안이면 조건부 통과.
  5. **화면 읽기**: TalkBack만, VoiceOver만으로 승인·거부와 메시지 보내기를 끝까지 할 수 있다. 새 메시지가 저절로 읽힌다(Android는 라이브 영역, iOS는 nsh 문서상 라이브 영역이 없으므로 `announce_for_accessibility`).
  6. **선택**: bot markdown 메시지를 길게 눌러 단어 선택, 시스템 복사 메뉴.
  7. **복귀**: 백그라운드 5분 뒤 포그라운드에서 2초 안에 `from_seq`로 다시 맞춤, 빠지거나 겹친 줄 없음.
  8. **크기·빌드**: UI 코드 2k줄 이하. Android arm64 릴리스 40MB 이하, iOS 크기 기록. 고정한 `nsh` CLI로 CI(Android는 Linux, iOS는 macOS 1잡)에서 Cargo 포크 없이 빌드.
- 판정: 1·4 중 하나라도 실패하면 D 탈락. 7은 S12 코어와 전송을 보는 항목이라, S13에서도 같이 실패하면 코어 결함으로 보고 고친 뒤 다시 잰다. S7에서만 실패할 때(nsh의 백그라운드·포그라운드 수명 처리 문제)만 D 탈락이다. 모두 통과하면 S14로 업그레이드 비용을 본다.
- 판 고정 주의: #5298·#5263 고침이 0.9.x나 0.10에 들어오면 0.9.0 고정판에서는 4가 실패한다. 0.9.0에서 실패하면 고침이 든 판으로 한 번 더 재고, 둘 다 기록한다.

### S13. 네이티브 기준선 (Compose Android + SwiftUI iPhone, 5일, S7과 병행)

- 같은 화면 셋을 Jetpack Compose와 SwiftUI로 만든다. 코어는 UniFFI 파사드로 내보낸다.
- 재는 것: S7 기준 1~7(같은 시험 대본), 플랫폼별 UI 줄 수, UniFFI 파사드 줄 수(1k줄 이하 목표), 빌드 설정에 든 시간.
- 쓰임: C의 비용 기준선이자, D와 견줄 "네이티브와 같은가"의 기준이다. S7은 이 결과와 항목마다 같아야 통과다.

### S14. nsh 업그레이드 관찰 (새, 2~3주 관찰, 실작업 1~2일)

- 방법: S7 시제품을 0.9.0에 고정한 뒤, 기간 중 나오는 nsh 마이너(최소 두 번)를 에이전트가 사람 도움 없이 문서와 변경 기록만으로 따라 올린다.
- 통과 기준: 마이너당 반나절 이하. 변경이 UI 크레이트 안에만 있고 `jc-client-core`는 0줄. 동작하던 기능(특히 내비게이션, 시트, 입력)이 퇴행하지 않음. 문서와 코드가 어긋나 막힌 일 없음.
- 판정: 실패하면 C. 코어 작업은 그대로 쓴다.

### S15. 태블릿 터미널 (2차, PTY 넘기기 때, 2~3일)

- SwiftTerm(iPad)과 nsh `Terminal`, Android Rust 격자 + Canvas를 터미널 WebSocket에 잇는다.
- 통과 기준: Claude Code TUI의 색·커서·줄바꿈이 바름. 한국어 출력이 바름. 커서 위치에서 한국어 조합이 보임. 보조 키 바(Ctrl, Esc, 화살표).
- 지금은 돌리지 않는다. 휴대폰은 대화 화면으로 붙기(A10)로 충분하다.

### 기존 스파이크와의 관계

| 스파이크 | 변경 |
|---|---|
| S6(GPUI Mac 화면) | 닫음. Mac 클라이언트가 실제로 섰다 |
| S7(nsh Mac + Android) | 위 "S7 갱신"으로 바꿈 |
| S10(Tailscale 리스너) | `mobile.md` 9절에서 갱신(원격 데스크톱 단계 전으로 앞당김, 4시간). S12·S7·S13 전에 필요 |

## 7-1. nsh 전면 사용(B) 재검토 (2026-12-10, 휴대폰 nsh 결정 뒤)

> **결정(2026-12-10, 사용자)**: "걍 nsh로 하자". **B, nsh 전면 사용**으로 정한다. 아래 본문의 추천(B')은 결정 전에 쓴 분석이라 기록으로 남긴다. 결정에 따라 바뀌는 점은 다음과 같다.
> - 데스크톱 앱은 새 크레이트 `crates/jc-app`(nsh)로 만든다. 휴대폰과 같은 화면 코드를 쓰고, 플랫폼 차이(사이드바·메뉴·트레이 대 탭바)는 셸에만 둔다. 6-1의 `crates/jc-mobile`은 따로 두지 않는다.
> - 순서는 Linux 데스크톱 → macOS → Android다. 관문 L·M은 "전환할지"를 묻는 관문이 아니라 **릴리스 전 확인 목록**으로 쓴다. 이 컨테이너에서 확인할 수 없는 항목(Mac 실기, 실제 IME, 트레이 호스트)은 사용자 확인 목록으로 넘긴다. 단 L1(S7 Android 기준 1·4)과 M1(S14)은 Android·업그레이드 관찰이 앞서야 잴 수 있어, 이 순서에서는 Linux 릴리스 확인 목록이 아니라 Android 릴리스 확인 목록과 지속 관찰 항목으로 옮긴다.
> - GPUI `ui/`는 지금부터 기능 동결이다. nsh 앱이 동등성 체크리스트를 통과하면 릴리스 묶음을 nsh로 바꾸고, GPUI 코드와 `gpui` 의존성은 Mac 실사용 확인 뒤 지운다.
> - GPUI 0.3 이동과 GPUI 트레이 상주는 하지 않는다.
> - **진행(2026-12-10)**: macOS 데스크톱도 nsh 앱(`jadecode-app`)으로 옮겼다. 동등성 점검(GPUI → nsh)에서 나온 차이(알림 권한·osascript 대체, 쓰다 만 글 보존, 보낸 뒤 맨 아래로, 첫 화면의 에이전트 확인·시작 화면, 첫 창 크기·자리 복원, Esc)를 고친 뒤 릴리스 묶음·CI·설치 스크립트를 `jadecode-app`으로 바꾸고 GPUI 화면과 `gpui` 의존성을 지웠다. 위의 "Mac 실사용 확인 뒤 지운다"보다 앞당겼으므로 Mac 실기 확인(트레이·알림·IME·창 자리)은 릴리스 확인 목록에 남는다. 옛 코드는 git 이력에 있다.
> - 계획 비용은 본문 표의 전체 값(바텀업 43~78.5인일, 탑다운 11~27인일)을 따른다. 바텀업에는 이미 끝난 M0b(5~8일)가 들어 있으므로 남은 몫은 바텀업 약 35~73.5인일이다. 탑다운 11~27에는 코어 작업(리듀서 포함 2~4일)이 빠져 있어 남은 리듀서 몫을 더해 읽는다. 에이전트가 대부분을 맡고, 병목은 Mac 실기 확인이다.

> 사용자 질문(2026-12-10): "nsh를 데스크톱까지 전역으로 쓰는 게 더 좋지 않나? 그렇다면 GPUI에서 옮기는 비용은 얼마인가." 이 절은 4절 점수(B 14.5)와 5절 "B는 지금 하지 않음"을 다시 본다. 비용·일정은 모두 [추정]이다.

### 질문이 바뀐 이유

B를 뺀 근거는 셋이었다(4절 결격 사유와 U2 배경의 "작은 휴대폰 범위"). 휴대폰 결정(8절 사용자 답: U1 → nsh, U2 → 전부) 뒤 둘이 약해졌다.

| 4절·U2 근거 | 지금 |
|---|---|
| nsh가 멈추면 모든 플랫폼을 잃음 | 휴대폰이 이미 nsh에 기댄다. 집중 위험의 큰 몫은 이미 졌다. 남은 것은 "Mac까지 잃는가"다 |
| 휴대폰 UI는 작은 부분집합(3~4k줄) | 범위가 "전부"(칸반 드래그, diff 전체, 터미널)라 휴대폰 UI가 데스크톱 기능을 거의 다 가진다. D로 가면 같은 기능을 GPUI와 nsh에 두 번 만든다 |
| 잘 돌아가는 Mac을 8주 된 0.x로 옮김, 점진 다리 없음 | 그대로다(`nsh-platform-gpui`는 `gpui-fast` 위). 그래서 "지금 한 번에(B)"가 아니라 "단계적으로(B')"를 본다 |

새로 생긴 조건도 B 쪽이다.
- **메뉴 막대·트레이 상주**(`mobile.md` 10절 C3 답)는 어느 툴킷에서든 새 작업이다. gpui 0.2.2에는 상태 항목 API가 없다. `src/platform/mac/status_item.rs`가 있지만 `mac.rs`의 모듈 목록에 없는 옛 API 파일이고, 활성화 정책은 `gpui-0.2.2/src/platform/mac/platform.rs:1390`에서 `Regular`로 고정이다. nsh는 macOS `tray.rs`(NSStatusItem), Linux `tray.rs`(StatusNotifierItem), `AppOptions.keep_alive_on_close`·`activation_policy`(`nsh-platform-macos-0.9.0/src/app.rs:193-199`), `login_item.rs`를 내장한다.
- **Linux 데스크톱 묶음**: 지금 GPUI 경로는 렌더에 GPU가 필요하다(`tools/client.sh:25`). nsh GTK 4는 Xvfb + llvmpipe·cairo에서 그려졌다(아래 시제품).
- **GPUI 자체도 움직인다**: 0.2.2(2025-10-22)는 14개월 묵었고, 공식 0.3.0(2026-12-09)·`gpui-pre`·`gpui-fast`로 갈라졌다. D로 가도 0.3 이동(며칠~1주)과 그 뒤 판 따라가기가 남는다.

### 데스크톱 동등성 (nsh 0.9.0 소스, 2026-12-10)

경로는 `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` 아래 크레이트 기준이다. macOS 칸은 전부 소스 읽기이고 실행해 보지 않았다 [미검증].

| 필요한 것 | macOS | Linux(GTK 4.14+) | GPUI 0.2.2(지금) | 근거 |
|---|---|---|---|---|
| 숨긴 제목 막대, traffic light (14,14) | 지원 | 지원(GTK가 버튼 배치, offset 무시) | 있음 | `nsh-core/src/desktop/window.rs:176-197` `TitleBarOptions{style: Hidden, controls_offset}` |
| 메뉴(5개·23항목·OS 역할), 키맵(전역 19 + Inbox 문맥) | 지원 | 지원 | 있음 | `nsh-core/src/desktop.rs:1459-1471` `SetMenu`·`PerformMenuRole`, `keymap.rs` |
| 트레이 상주, 창 닫아도 유지 | 지원 | 지원(GNOME은 AppIndicator 확장 필요) | **없음** | 위 tray.rs, `QuitMode`(`desktop.rs:43-60`) |
| 창 열릴 때만 Dock 아이콘 | 부분(정책을 시작 때 한 번만 정함, `nsh-platform-macos/src/app.rs:1361`. 바꾸려면 objc2 직접 호출) | 해당 없음 | 없음 | |
| 로그인 항목, 알림, 폴더 선택 | 지원(폴더 선택은 Rust `pick_paths`만, JS는 #4910) | 지원(Flatpak·Snap에선 로그인 항목 없음) | 알림·로그인 항목 없음(osascript 우회) | `login_item.rs`, `notifications.rs`, `file_requests.rs:253,346` |
| 한국어 IME 여러 줄 입력 | 지원(시스템 `NSTextView`. 문서상 조합 중 글자도 `on_change` 값에 들어가 보내기에 실림. 실제 두벌식 미검증) | **부분**: Linux·Windows는 `on_change`가 확정된 글자만 알리고 조합 중 앱이 넣은 값이 조합을 대신한다(문서). 그래서 문서의 대화 입력창 순서(보내기 → 비우기 → `commit_composition()`)로는 조합 중 음절이 빠진다. 헤드리스에서 같은 결과, 실제 GTK·IBus 미검증 | 자체 `input.rs` 1,136줄 | `text_input.rs`, `forms-and-keyboard.md` 166행(2026-12-10 원본) |
| 팔레트·팝오버·툴팁·토스트·스위치 | 지원 | 지원 | 직접 만듦 | `nsh-base/src/command.rs`, `popover.rs`, `tooltip.rs`, `toast/`, `switch.rs` |
| markdown(인라인 스타일)·diff·터미널, 긴 목록 가상화 | 지원 | 지원 | markdown 인라인 버림, 가상화 0곳 | `nsh-base/src/text_view`, `diff`, `term`; `nsh-core/src/element/virtual_list.rs:242` |
| 칸반 드래그 | 부분(앱 안 드래그 API 없음, pan + 오버레이로 직접) | 부분(시제품에서 놓기 동작) | 있음(`board_view.rs:267-344`, intake `417-430`) | `nsh-base/src/dock/dock_area.rs:43-60` 패턴 |
| 한국어 밀집 텍스트 배치 | **부분**: #5252(0.9 측정 회귀), #5267(CJK 세로 잘림), #3944(첫 래스터 잉크 없음) 열림 | 문제 못 봄(Pango) | 있음 | GitHub 이슈, 모두 최근 8일 안에 열림(#3944 12-02, #5252·#5267 12-09, 2026-12-10 기준 모두 열림·Backlog). #5267은 iOS에도 해당 |
| 스크린샷 투어 | 부분(`set_bounds` `nsh-core/src/element/desktop.rs:403`, `screencapture` 유지 또는 `nsh test --target macos`) | 지원. Xvfb 창 캡처(ImageMagick `import`)로 확인, nsh agent 스크린샷은 소스만 읽음 | macOS만 | `nsh-platform-linux/src/agent.rs:579` |
| 골든 이미지 비교 | 없음 | 없음 | 없음 | testing-and-trace.md |
| 패키징·업데이트 | 부분(`nsh package`는 서명 `.app`까지. 공증·DMG·사이드카 `jadecode`·`jadecode-mcp`는 문서 없음 → `make-app.sh` 유지. `nsh-updater`는 Homebrew cask와 충돌 → `jadecode update` 유지) | 부분(GTK 4.14+ 런타임 필요) | 자체 스크립트 | packaging.md, app-updates.md |

- Linux GTK 4.14 이상이 필요하다. Ubuntu 22.04(GTK 4.6)·Debian 12(4.8) 데스크톱 사용자는 nsh 데스크톱 묶음을 못 쓰고 서버 묶음만 쓴다(배포판 GTK 판은 기억값 [확인 필요]).
- Windows는 범위 밖이다(#5302, #4985, 세 백엔드 중 가장 덜 익음).

### 시제품: 이 컨테이너에서 실제로 한 것

- 환경: Ubuntu 24.04, GTK 4.14.5(`libgtk-4-dev`를 이 컨테이너에 설치), rustc 1.97.0, 4 vCPU. nsh 크레이트는 모두 `=0.9.0`, `nsh` CLI는 설치하지 않았다(`cargo build`만으로 됨). 코드는 `spikes.md` 규칙대로 레포 밖 작업 폴더에 두고 커밋하지 않았다.
- 만든 것: 순수 Rust nsh 데스크톱 앱 약 480줄 + 시험 72줄. 사이드바 카드 목록, 역순 가상 `list` 대화(사람 말풍선, 봇 줄 + `TextView` markdown, 시스템 알약), 여러 줄 시스템 `input`(Enter 보내기, Shift+Enter 줄바꿈, 보낸 뒤 입력을 비우고 `commit_composition()`. nsh 문서의 대화 입력창 순서 그대로), 2열 칸반(pan 드래그), 별도 std 스레드의 tokio가 `mpsc`로 밀어 넣는 실시간 흐름(jc-client 구독 스레드와 같은 모양). 거의 첫 시도에 빌드됐다(타입 오류 2개).
- Xvfb + xdotool로 확인: 한국어 렌더, 실시간 흐름, markdown, 입력·Return 보내기, Shift+Return 두 줄, 사이드바 누르기, 카드를 다음 열로 끌어 놓기 모두 동작. `GSK_RENDERER=cairo`와 기본 GL(llvmpipe) 둘 다 그려졌다(검증 때 기본 렌더러로 다시 띄워 확인). xdotool로 친 글은 영문뿐이고, 한국어는 고정 데이터 렌더만 봤다.
- 헤드리스 `nsh_testing::Headless` 시험 5개가 화면 없이 약 0.5~0.6초에 통과(흐름 도착, Enter 보내기, Shift+Enter, 조합 후 보내기, 드래그). 단 "조합 후 보내기" 시험은 단언 없이 결과를 찍기만 한다. 데스크톱 배치는 `set_viewport(1100x720)`가 필요했다.
- 빌드: 디버그 처음부터 1분 51초, 증분 1.8초, 릴리스 처음부터 4분 11초(벗긴 바이너리 20.1MB, `full` 기능 22.1MB. 22.1MB는 검증 때 다시 재서 맞았고, 20.1MB는 다시 재지 않았다).
- 문제: (1) 헤드리스에서 조합 중 보내기 버튼을 누르면 마지막 음절이 빠졌다("보내"+조합 "기" → "보내"만 감). 헤드리스는 Linux·Windows식 동작(확정된 글자만 값에 들어감)을 흉내 내고, 문서 순서대로 비운 값이 조합을 대신했기 때문이다. 실제 GTK에서는 재현해 보지 않았다. 앱 쪽 우회(예: `on_composition_change`로 조합 중 글자를 들고 있다가 보낼 때 붙임 [미검증])가 필요하다. (2) 실제 GTK에서 끄는 중 타일이 포인터를 따라오지 않았다(놓기는 됨, Xvfb 탓인지 [미검증]). (3) 입력창 오른쪽의 얇은 막대(스크롤바로 봄). (4) D-Bus가 없어 경고, Xvfb에는 트레이 호스트가 없어 트레이는 못 시험.
- **하지 않은 것**: macOS 빌드·실행(이 컨테이너에 Mac 없음), 실제 IME(macOS 두벌식, IBus Hangul), 트레이 실행, `nsh package`, Terminal·DiffView 실사용 크기.
- 옮겨 보니 스타일 사슬은 거의 그대로 옮겨진다(`chat.rs:49-71` 대 시제품 `lib.rs:189-201`). 진짜 일은 `Workspace` 엔티티 + `cx.notify()`를 signal로 바꾸는 상태 모델 쪽이다.

### 이전 비용 (사람 1명 + AI 에이전트, 인일 [추정])

두 방식으로 따로 쟀다. 바텀업은 M0b 전 GPUI 코드 8,677줄의 분류(통제 로직 약 2,070, 마크업 약 3,930, 자체 위젯 약 2,160, 플랫폼 접착 약 380. 합 약 8,540이라 약 140줄은 분류 밖, 오차 ±10%)에서, 탑다운은 같은 프레임워크 안의 전면 재작성 #20(fba212c, 2026-12-01, 길어야 6일에 ui/ 5,829줄 추가)에 낯선 프레임워크·동등성 꼬리 배수를 곱해서 냈다.

| 묶음 | 바텀업 | 탑다운 | 휴대폰 nsh에도 필요? |
|---|---|---|---|
| 코어 추출(M0b, 5~8) + ViewState/Intent 리듀서(6-1 목록 밖 약 1,300줄, focus 26곳·scroll 7곳을 효과로, 3~5) | 8~13 | 2~4(총액 밖) | 예, 어느 경로든. M0b는 이미 들어갔다(아래) |
| nsh 뼈대·브리지·parts 포트 + 공용 화면 약 2.9k줄(대화, 컴포저, 카드 패널, intake, 설정, 대화상자, toast) | 9~15 | 휴대폰이 흡수 | 예 |
| 데스크톱 셸(사이드바, 3칸, 가로 칸반, 슬라이드 패널), 창·메뉴·키맵·focus, 팔레트·팝오버, 입력·IME 맞춤, QA, GPUI 제거 | 12.5~23 | 5~12 | 아니오 |
| 동등성 공백: 칸반 드래그, 트레이 상주, nsh 버그 우회 버퍼 | 6~13 | 2~5(트레이 밖) | 드래그 로직 약 50% 공유 |
| 도구: CI(GTK 4), 스크린샷 투어, nsh-testing 시험, make-app·번들 분리·release.yml | 7.5~14.5 | 2~4.5 | 일부 |
| **데스크톱 순증분(휴대폰 nsh가 있을 때)** | **26~50.5** | **7~17**(+트레이 1~2) | |
| 전체(휴대폰과 공유분 포함) | 43~78.5 | 11~27(코어·트레이 밖) | |

- 탑다운은 항목을 이 묶음으로 나눠 내지 않았다. 탑다운 칸은 묶음에 대략 나눠 넣은 값이라 위 세 "아니오·일부" 행을 더하면 9~21.5다. 순증분 7~17은 탑다운이 따로 낸 값(전체 11~27에서 휴대폰이 상태 모델·드래그·입력·변동 적응 일부를 흡수해 35~40% 줄어든다고 봄)이라 행 합보다 작다. 바텀업 합계의 높은 값은 항목 합으로 78.5(순증분 50.5)이고, 처음 보고의 78·50은 반올림이다.

- 2026-12-10 현재 M0b는 들어갔다(커밋 7326614 기준): `crates/jc-proto`, `crates/jc-client-core`(`controller.rs` 597줄 등 4,211줄. 작업 트리에서는 계속 바뀌는 중)가 있고 `src/ui/`는 7,902줄(`mod.rs` 2,196줄)로 줄었다. 그래서 남은 공유 작업은 리듀서 3~5일과 공용 화면이다. 위 표의 일수는 M0b 전에 낸 값이라 그만큼 줄여 읽는다.
- 공유 비율: nsh 데스크톱 UI 목표 약 4.9k줄 중 약 2.9k줄(약 59%, 55~65%)을 휴대폰과 같이 쓴다. 삭제되고 포트하지 않는 것은 약 1.4k줄(`input.rs`, `md_view`, `diff_body`, 80ms pump, `swap_red_blue`)이다.
- 두 추정 차이는 대부분 도구·시험 하네스·버그 버퍼·Mac QA를 넣었는지다. **계획값은 데스크톱 순증분 20~35인일, 달력 5~8주**로 잡는다. 병목은 코드가 아니라 Mac 실기 확인과 업스트림 수정 대기다.
- 지속 비용: nsh 마이너는 약 주 1회(0.4.0 11-04 → 0.9.0 12-09). 휴대폰만이면 마이너당 반나절 이하(S14 목표), 데스크톱을 더하면 마이너당 +0.25~1일, 월 +1~4일. 0.x 동안의 비용으로 본다.
- D에 남아도 드는 것: GPUI 트레이 상주 2~8일(objc2 + Linux SNI 직접), GPUI 0.3 이동 며칠~1주, 헤드리스 서버 묶음 분리 약 1일, 그리고 **매 기능의 UI를 두 번**(공용 59% 부분이 두 벌). 그래서 실제 차액은 위 순증분보다 작다.

### B, B', D 비교

| | (B) 지금 전부 nsh | **(B') 단계적 nsh 전부** | (D) GPUI 데스크톱 + nsh 휴대폰 영구 |
|---|---|---|---|
| UI 코드 | 결국 한 벌 | 전환 기간만 두 벌, 그 뒤 한 벌 | 영구 두 벌(기능마다 두 번, 디자인 어긋남) |
| 일회성 비용 | 43~78.5(지금 한꺼번에) | 같은 총액을 휴대폰 → Linux → Mac 순으로 나눠 냄 | 트레이 2~8 + GPUI 0.3 이동, 이후 기능마다 UI 두 번 |
| Mac 위험 | 큼: 검증 안 된 AppKit 백엔드로 주력 플랫폼을 지금 옮김 | 관문 통과 뒤에만 옮김 | 없음 |
| 트레이 상주 | nsh 내장 | nsh 내장(Mac 전환 전에 꼭 필요하면 U6) | GPUI에 직접 |
| Linux 데스크톱 | GTK 4.14+ | 먼저 nsh로(컨테이너에서 에이전트가 돌려 볼 수 있음) | GPUI(GPU 필요) |
| 의존 집중 | nsh가 멈추면 전부 | 같음, 단 Mac 전환 전까지 GPUI가 남아 있음 | 휴대폰만 잃음 |
| 지속 비용 | nsh 마이너당 +0.25~1일 | 같음 | GPUI 판 따라가기 + 기능 UI 이중 |
| 되돌리기 | 비쌈(GPUI 코드 삭제 뒤) | 싸다: Mac 전환 뒤 한 달까지 `src/ui/`를 남김 | 언제든 ③으로 갈 수 있지만 기능이 쌓일수록 비싸짐 |

### 추천: B'. 지금은 Mac을 GPUI로 두고, 관문을 넘으면 Linux → Mac 순으로 nsh 하나로 합친다

1. **지금**: M0b로 뽑은 `jc-client-core`에 ViewState/Intent 리듀서를 더한다(`ui/` 안에 남은 화면 전이·검증·파생 약 1,300줄, focus·scroll을 효과로). 화면 로직이 코어에 있어야 툴킷 교체가 "뷰만 다시 짜기"가 된다.
2. **휴대폰 nsh 화면을 데스크톱까지 쓰는 공용 크레이트로 만든다.** 6-1의 `crates/jc-mobile`(nsh)을 `crates/jc-ui`(가칭, 휴대폰·데스크톱 공용 nsh UI)로 바꾼다. 화면은 폭 기준 적응형으로 쓰고 플랫폼 차이(탭바·NavStack 대 사이드바·메뉴·트레이)는 셸에만 둔다.
3. **Mac nsh 스파이크(2~3일)를 S7과 나란히 일찍 한다.** 가장 큰 미지수다. Mac이 필요하다.
4. **Linux 데스크톱을 먼저 nsh로 낸다**(관문 L). 그 시점에 Linux GPUI 빌드를 내린다.
5. **Mac은 관문 M을 모두 넘을 때 컷오버한다.** 가장 이르면 S14(2~3주) 뒤, 2027-01 중순~02 [추정].
6. 관문을 못 넘으면: S7 기준 1·4 또는 S14 실패 → 휴대폰이 C로 가므로 데스크톱도 GPUI 유지(D와 같아짐). L은 넘고 M만 실패 → Linux nsh + Mac GPUI로 두고 nsh 마이너마다 M을 다시 잰다. 두 달 안에 못 넘으면 다시 판단한다.

**관문 L (Linux 데스크톱 전환)**
- L1 S7 기준 1·4(Android 한국어 조합, 내비게이션) 통과. 휴대폰이 nsh에 남는다는 뜻이다.
- L2 GPUI 인벤토리의 동등성 체크리스트(창, 메뉴, 단축키, 입력 동작, 화면별 기능, 알림, 자동 스크롤)를 nsh-testing 헤드리스 시험이나 Xvfb 스크린샷 투어로 모두 확인.
- L3 IBus Hangul 실제 입력에서 S7 기준 1의 대본 20/20, 조합 중 보내기 손실 우회 포함.
- L4 KDE와 GNOME(AppIndicator)에서 창을 닫아도 트레이에 남고 내장 서버가 계속 돈다.

**관문 M (Mac 전환)**
- M1 S14 통과, 데스크톱을 더해 마이너당 1일 이하(두 마이너 이상).
- M2 Mac 스파이크: AppKit 빌드·실행, 두벌식 S7 기준 1 대본 20/20, `TitleBarStyle::Hidden` + `controls_offset (14,14)`, 트레이 + `keep_alive_on_close` + `Accessory`, 로그인 항목.
- M3 #5252·#5267·#3944가 고정한 판에서 닫혔거나 우회가 50줄 안.
- M4 1,000줄 대화·4,000줄 diff 스크롤에서 16ms 넘는 프레임 없음(Instruments).
- M5 서명·공증한 `.app`에 `jadecode`·`jadecode-mcp`가 들고, Homebrew cask 갱신과 `jadecode update`가 그대로 된다.
- M6 사용자가 nsh Mac 빌드를 1주 일상으로 쓰고 GPUI로 돌아가지 않는다.

### 어느 길이든 싸게 두려면 지금 할 일

- **GPUI 0.3 이동을 미룬다**(6-2 규칙 6을 바꾼다). B'에서는 버릴 작업이다. 0.2.2에 머물고 막힐 때만 옮긴다.
- **트레이 상주를 GPUI에 손으로 만들지 않는다.** nsh 데스크톱 셸에서 만든다(U6).
- **GPUI `ui/`는 기능 동결**: 버그 수정과 코어 변화 반영만 한다. 새 화면은 코어 + nsh에 먼저 만든다. 6-2 규칙 7·8은 그대로다.
- 동등성 체크리스트를 문서로 두고 nsh-testing 시험으로 옮긴다. 지금 UI 시험이 0개라 마이너 업그레이드의 안전망도 된다.
- nsh는 `=0.9.x`로 고정하고 일부러 올린다. nsh 데스크톱은 별도 바이너리(가칭 `jadecode-nsh`)로 컷오버 전까지 CI에서 GPUI와 함께 빌드한다.
- Linux 헤드리스 서버 묶음 분리는 어느 길이든 필요하니 먼저 한다.
- `src/ui/`와 `gpui` 의존성 삭제는 Mac 전환 뒤 한 달 이상 지나서 한다.

## 8. 사용자가 정할 질문

> **사용자 답(2026-12-10)**: U3 → Android 먼저. U2 → 휴대폰에도 전부(칸반 드래그, diff 전체, 터미널). U1 → 처음에는 모름, 이어서 **nsh로 정함**(D안 채택. S7 갱신은 Android 실기기 검증이 되고, S13은 S7 기준 1·4가 실패할 때의 대비로만 둔다). Mac은 처음에 GPUI 유지로 답했으나, 같은 날 **nsh 전면 사용(B)으로 바꿨다**(7-1절 결정). U4·U5는 아직이다. 상세와 다른 답은 `mobile.md` 10절 「라운드 C 답」.
> - 영향: 휴대폰에 터미널이 들어오면 C안의 Android 쪽 약점(유지되는 터미널 위젯이 없음, Termux 앱 마지막 판 2025-05)이 첫 릴리스 문제가 된다. nsh는 WebSocket 터미널과 `DiffView`를 내장하므로 Android에서 D안의 이점이 커진다. 그래서 S7 갱신·S13을 Android 실기기에서 먼저 하고, 두 시제품에 터미널(S15를 앞당김)과 diff 화면을 더해 판정한다. iPhone은 그 뒤다.


### U1. 휴대폰 UI 경로

- 배경: 세 관점 합계는 C 21.5, D 20, F 18이다. C는 품질과 장기 안정이 가장 좋고 UI 코드가 세 벌(Mac GPUI, SwiftUI, Compose)이 된다. D는 Rust 하나로 휴대폰을 덮지만 8주 된 0.x에 기댄다.
- **추천안**: Mac은 GPUI 유지. 공통 코어를 지금 뽑는다. 휴대폰·태블릿은 C를 기본값으로 하고, nsh(D)를 S7·S13 맞대결과 S14 관찰로 시험해 모두 통과하면 D로 간다.
- 대안: (나) nsh를 바로 휴대폰 경로로 정하고 실패하면 C. (다) nsh로 Mac까지 바꾼다(B). (라) Compose Multiplatform 하나로 Android·iOS(F).
- 물을 문장: "Mac은 지금 GPUI를 그대로 두고, 휴대폰은 SwiftUI·Compose 네이티브를 기본으로 하되 nsh를 실기기 맞대결로 시험해 이기면 nsh로 가는 방향으로 할까요? 아니면 nsh를 바로 휴대폰 경로로 정할까요?"

### U2. 휴대폰 화면 범위

- 배경: 휴대폰은 데스크톱을 줄인 화면이 아니라 주의가 필요한 일을 처리하는 도구로 두면 어느 경로든 UI가 3~4k줄에 머문다 [추정]. 작게 두는 것이 프레임워크 변동에 대한 가장 큰 방어다.
- **추천안**: 휴대폰은 인박스(승인·답), 오케스트레이터 대화, 주의 기준 카드 목록, 카드 상세 읽기, 새 카드까지. 칸반 드래그, diff 전체, 터미널은 태블릿·데스크톱만. 칸반 이동은 "단계로 옮기기" 시트로 한다.
- 대안: 휴대폰에도 칸반(가로 스크롤 + 길게 눌러 드래그)과 diff 전체를 넣는다.
- 물을 문장: "휴대폰에서는 칸반 대신 '주의가 필요한 카드 목록'을 보이고, 칸반 드래그·diff 전체·터미널은 iPad와 Mac에만 둘까요?"

### U3. iPhone을 지금 범위에 넣을지

- 배경: iPhone을 넣으면 Mac + Xcode 빌드, macOS CI 잡, 그리고 푸시(APNs)와 기기 배포를 위한 유료 Apple Developer Program이 필요하다. 무료 Apple ID 서명은 7일마다 다시 설치해야 한다 [미검증, 2026 기준 정책].
- **추천안**: Android를 먼저 내되, 스파이크(S7·S13)에는 iPhone을 함께 넣어 경로 판정에 쓴다. 정식 iPhone 앱은 Android 뒤에, iPad와 같은 코드로 낸다.
- 대안: Android만 먼저 정하고 iPhone은 iPad 단계에서 판단한다.
- `mobile.md` C1은 "사용자가 들고 다니는 휴대폰의 OS 먼저(기본값 iPhone)"를 추천해 이 추천과 다르다. 두 질문은 한 번에 묻고, 답에 맞춰 두 문서를 함께 고친다.
- 물을 문장: "iPhone도 이번 판정 범위에 넣을까요? 넣으면 Apple Developer Program 가입(연 99달러)이 필요할 수 있습니다."

### U4. 스파이크 실기기

- 배경: 한국어 조합과 화면 버그는 에뮬레이터로 가릴 수 없다. Samsung 키보드는 Samsung 기기에만 있다.
- **추천안**: Samsung Galaxy(Android 14+) 1대와 iPhone 1대로 잰다.
- 물을 문장: "스파이크에 쓸 수 있는 Android 폰(가능하면 Samsung)과 iPhone이 있나요? 기종과 OS 판을 알려 주세요."

### U5. "네이티브 UI"의 뜻

- 배경: 금지 조건은 웹뷰다. GPUI도 OS 위젯이 아니라 자체 렌더다. Compose Multiplatform(iOS), Flutter, Slint도 자체 렌더지만 웹뷰는 아니다. 이 해석에 따라 대안 F가 살아 있는지가 갈린다.
- **추천안**: "네이티브 = 웹뷰 없이 앱이 직접 그리거나 OS 위젯을 씀"으로 본다. 자체 렌더는 허용하되, 휴대폰에서 OS 위젯을 쓰는 경로(C, D)를 우선한다.
- 물을 문장: "'네이티브 UI'를 '웹뷰가 아니면 된다'로 볼까요, 아니면 휴대폰에서는 OS 위젯(UIKit·Android View)을 쓰는 것만 인정할까요?"

### U6. 데스크톱도 nsh 하나로 합칠지, 그때까지 Mac GPUI를 동결할지

> **사용자 답(2026-12-10)**: "걍 nsh로 하자". 대안 (나) B로 정했다. 순서(Linux → macOS → Android), GPUI 동결, 관문을 릴리스 확인 목록으로 쓰는 것은 7-1절 맨 위 결정을 따른다. 아래는 묻기 전 기록이다.

- 배경: 7-1절. 휴대폰이 nsh이고 범위가 "전부"라 데스크톱까지 nsh로 합치면 UI가 한 벌이 된다(공용 약 59%). 데스크톱 순증분은 20~35인일 [추정]이다. Mac nsh는 아직 한 번도 실행해 보지 않았고 macOS 텍스트 버그가 열려 있다. 트레이 상주는 GPUI에 없어 GPUI로 하면 2~8일을 따로 쓴다.
- **추천안**: B'. 휴대폰 nsh 화면을 데스크톱까지 쓰게 만들고, Linux 데스크톱을 먼저 nsh로 낸 뒤 관문 M을 넘으면 Mac을 바꾼다. 그때까지 Mac GPUI는 버그 수정만 하고, 트레이 상주는 nsh 쪽에서 만든다(가장 이르면 2027-01 중순~02 [추정]).
- 대안: (가) D. Mac GPUI를 계속 키우고 트레이도 GPUI에 직접 만든다. (나) B. 지금 바로 데스크톱 전부를 nsh로 다시 짠다.
- 물을 문장: "데스크톱도 결국 nsh 하나로 합치는 방향(Linux 먼저, Mac은 검증 관문을 넘은 뒤)으로 할까요? 그러면 그때까지 Mac GPUI 앱에는 새 기능을 넣지 않고, 메뉴 막대 상주도 nsh 판에서 처음 생깁니다. 그 전에 메뉴 막대 상주가 꼭 필요하면 알려 주세요."

설계자 결정(묻지 않음): GPUI 판 정책(6-2 규칙 6), 코어 크레이트 구성(6-1), 스파이크 기준(7절).

## 9. 출처

모두 2026-12-10 조회. nsh.dev, zed.dev, docs.rs, slint.dev, flutter.dev는 이 세션 네트워크에서 열리지 않아 GitHub 원본·검색 요약으로 대신 확인했다. 같은 날 검토에서 crates.io API(`nsh-core`, `gpui`, `gpui-pre`, `gpui-fast`, `gpui-component`, `gpui_platform_ios`, `gpui-mobile`, `uniffi`, `slint`, `crux_core`, `makepad-widgets`, `flutter_rust_bridge`), pub.dev API(`xterm`, `flutter_rust_bridge`), nsh `Cargo.toml`·`crates/gpui/Cargo.toml`·`website/docs/*.md` 원본, gpui `rust-toolchain.toml`·README, gpui-mobile `Cargo.toml`, gpui-kit `Cargo.toml`, Slint `CHANGELOG.md`를 다시 읽고 이슈 #5298·#5263·#4999(nsh), #3310(gpui-kit), #96(gpui-mobile), #481(Spaceport), #43655·#60496·#63068(Zed), #142894(Flutter), #15368(Slint)를 다시 열었다.

**nsh**
- https://github.com/longbridge/nsh (README, releases, issues #5298 #5263 #4999 #1285 #1626 #2091 #4825 #1403), https://github.com/longbridge/nsh/releases/tag/v0.9.0, https://raw.githubusercontent.com/longbridge/nsh/main/Cargo.toml
- https://github.com/longbridge/nsh/tree/main/website/docs (`platforms.md`, `goals.md`, `comparison.md`, `rust.md`, `ios.md`, `accessibility.md`, `forms-and-keyboard.md`, `touch-and-gestures.md`)
- https://github.com/longbridge/nsh/tree/main/website/elements (`list.md` 등)
- https://raw.githubusercontent.com/longbridge/gpui-fast/main/README.md
- crates.io API: `nsh-core`, `gpui-fast` 0.1.22, `gpui-component` 0.13.0

**GPUI 모바일**
- https://github.com/zed-industries/gpui (README, crates, RELEASE_NOTES.md, rust-toolchain.toml)
- https://crates.io/api/v1/crates/gpui (0.2.2 = 2025-10-22, 0.3.0 = 2026-12-09), https://crates.io/api/v1/crates/gpui-pre
- https://github.com/zed-industries/zed/pull/43655 (2025-12-12 닫힘), https://github.com/zed-industries/zed/pull/60496 (2026-07-11), https://github.com/zed-industries/zed/pull/63068 (2026-10-14)
- https://github.com/itsbalamurali/gpui-mobile (README, 이슈 #96 #102, PR #53)
- https://github.com/longbridge/gpui-kit (이슈 #3310, PR #3844)
- https://github.com/getroundhouse/roundhouse/issues/14 (iPhone 실기기 비교)
- https://github.com/2389-research/spaceport/issues/481 (gpui-pre → 공식 0.3.0 이전)
- https://zed.dev/blog/gpui-own-repository (접속 실패, 2차 보도로만 확인)

**네이티브 + Rust 코어**
- https://github.com/mozilla/uniffi-rs, https://raw.githubusercontent.com/mozilla/uniffi-rs/main/CHANGELOG.md, https://mozilla.github.io/uniffi-rs/0.32/futures.html
- https://element.io/blog/element-x-ignition/
- https://github.com/redbadger/crux, https://crates.io/api/v1/crates/crux_core
- https://github.com/migueldeicaza/SwiftTerm/releases
- https://github.com/termux/termux-app/releases, https://raw.githubusercontent.com/termux/termux-app/master/terminal-view/src/main/java/com/termux/view/TerminalView.java
- https://github.com/gonzalezreal/swift-markdown-ui, https://github.com/gonzalezreal/textual, https://github.com/mikepenz/multiplatform-markdown-renderer
- https://developer.apple.com/forums/thread/787069 (UIKit 한국어 markedTextRange)

**Compose Multiplatform**
- https://github.com/JetBrains/compose-multiplatform/releases
- https://kotlinlang.org/docs/multiplatform/whats-new-compose-113.html, https://kotlinlang.org/docs/multiplatform/compose-ios-text-input.html, https://kotlinlang.org/docs/multiplatform/supported-platforms.html
- https://blog.jetbrains.com/kotlin/2025/05/compose-multiplatform-1-8-0-released-compose-multiplatform-for-ios-is-stable-and-production-ready/
- https://github.com/gobley/gobley, https://klibs.io/project/JohNan/kmp-terminal-emulator, https://github.com/befrvnk/composetty

**기타**
- https://github.com/slint-ui/slint/releases, https://raw.githubusercontent.com/slint-ui/slint/master/CHANGELOG.md, https://github.com/slint-ui/slint/issues?q=is%3Aissue+korean, https://github.com/slint-ui/slint/issues/15368
- https://github.com/flutter/flutter/issues?q=is%3Aissue+is%3Aopen+korean+IME (#142894, #189491, #190525), https://docs.flutter.dev/release/release-notes/release-notes-3.50.0, https://github.com/TerminalStudio/xterm.dart, https://pub.dev/packages/xterm, https://github.com/fzyzcjy/flutter_rust_bridge/releases
- https://github.com/makepad/makepad, https://github.com/DioxusLabs/blitz, https://raw.githubusercontent.com/emilk/egui/main/README.md, https://github.com/iced-rs/iced/releases/tag/0.14.0, https://v2.tauri.app/reference/webview-versions/

**jadecode 파일**
- `crates/jc-client/Cargo.toml`, `crates/jc-client/src/lib.rs`, `board.rs`, `view_model.rs`, `local.rs`, `logging.rs`, `src/ui/*.rs`
- `docs/architecture/candidates.md` ④, `questions.md` Q2, `spikes.md` S6·S7·S10
