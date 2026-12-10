# 모바일 설계

> 상태: **설계안, 사용자 결정 전**. 2026-12-10 작성. 사용자 지시 "이제 모바일도 고려해야 한다"에 따라, 기존 결정(`SPEC.md`, `questions.md`, `candidates.md`, `spikes.md`)과 지금 코드(`crates/`)를 읽고 모바일 클라이언트를 어떻게 넣을지 정리한다. 사용자에게 물을 것은 끝의 「라운드 C」에 있다.
> - **진행(2026-12-10)**: 화면은 데스크톱·휴대폰 모두 nsh(`crates/jc-app`)로 정했고, GPUI 화면은 지웠다(`ui-framework.md` 7-1절 맨 위). 아래 본문의 GPUI 언급은 결정 전 기록이다.
> - 같은 날 쓴 `ui-framework.md`가 "화면을 무엇으로 그리는가"를 자세히 다룬다. 이 문서의 4절은 그 요약이고, 둘이 어긋나면 UI 수단은 `ui-framework.md`를, 서버·프로토콜·원격·알림은 이 문서를 따른다. 스파이크 번호는 두 문서가 겹치지 않게 S12(공통), S16·S17(이 문서), S7 갱신·S13·S14·S15(`ui-framework.md`)로 나눈다.
> - 표시: **[결정 MD#]** 이 문서의 설계 결정(사용자 확인 전에는 추천), **[라운드 C#]** 사용자에게 물을 것, **[확인 필요]** 외부 기술에 대한 주장 중 확실하지 않은 것, **[S#]** 스파이크.
> - 비용 크기는 `candidates.md`와 같다(S: 며칠, M: 1~2주, L: 3주 이상). 한 사람 + 에이전트 기준의 대략값이다.
> - 파일 경로는 레포 루트 기준이고 줄 번호는 2026-12-10 소스 기준이다. YATT(`/home/user/yet-another-t3-code`)는 참고만 한다.

## 1. 목적과 범위

- 목적: jadecode에 휴대폰(그리고 나중에 태블릿) 클라이언트를 넣을 길을 정한다. 휴대폰은 **원격 분류(triage) 기기**다: 권한 승인·거부, 질문과 올림(escalation)에 답하기, 보고와 `task.md` 읽기, 오케스트레이터에게 말 걸기, 카드 시작.
- 범위: 휴대폰 화면, UI 수단, 클라이언트 코어 분리, 서버·프로토콜 변경, 원격 접속·짝짓기, 알림, 단계 계획, 스파이크, 사용자 질문.
- 범위 밖: 휴대폰에서 에이전트 실행(`questions.md:335`), 휴대폰 터미널(2차, `questions.md:366-370`), 공개 스토어 배포와 여러 사용자.
- 기존 결정과의 관계: 기존 결정은 대부분 그대로 둔다(웹뷰 금지, Tailscale E1, 한 사람, UI 무관 코어). 바뀌는 것은 플랫폼 순서(태블릿 → 휴대폰 먼저), 푸시 시점(Android 단계 → 첫 모바일 릴리스), 모바일 UI 수단(nsh 재평가 → 네이티브 셸 + Rust 코어 추천), 서버 수명(앱 안 내장 → 원격을 켜면 상시 서버)이다. 2절에 정리한다.

### 세 제안의 판정

이 문서는 독립된 세 제안을 견주어 만들었다. 점수는 1~5(높을수록 좋음).

| | 동반 앱(companion) | 공유 코어(shared-core) | 서버 우선(server-first) |
|---|---|---|---|
| 요지 | 위험이 가장 낮은 길. ntfy 임시 푸시 다리로 앱 없이 먼저 알림 | Rust 코어 하나 + 플랫폼별 네이티브 UI, 크레이트 경계와 코어 API를 먼저 | 휴대폰 UI 전에 프로토콜을 모바일급으로(멱등성, 상태 RPC, 줄인 투영) |
| 기존 제약과 맞음 | 3 (ntfy 다리는 남의 앱, 기기 정보를 JSON 파일에 둠) | 4 (짝짓기 정보를 지워도 되는 색인에 둠) | 5 (색인 밖 `state.sqlite`, 시간 초과 `source` 오기 발견) |
| 위험 | 5 | 4 | 3 (P0 범위가 큼) |
| 첫 쓸모 있는 모바일까지 | 5 | 3 | 2 |
| 장기 유지보수 | 3 | 5 (크레이트 배치, CI 대상 검사, 규칙) | 4 |
| 프로토콜 견고함 | 3 (멱등성 없음) | 4 (`op`·CAS 없음) | 5 |
| 합 | 19 | **20** | 19 |

- **[결정 MD1] 뼈대는 공유 코어 제안이다.** 크레이트 배치, 코어 API, "원격 Mac을 첫 원격 클라이언트로" 하는 단계 순서를 가져온다.
- 서버 우선 제안에서 가져오는 것: 색인 밖 상태 저장소(`state.sqlite`), 명령 멱등성(`op`)과 비교 후 바꾸기(CAS), 줄인 투영(slim)과 프레임 한도, `sync.changes` 페이지 따라잡기와 `resync_required`, 권한 시간 초과의 `source` 오기 수정, 동기화 예산 스파이크.
- 동반 앱 제안에서 가져오는 것: 서버가 행위자를 찍음, 토큰을 짝지은 노드에 묶기, 데스크톱이 쓰고 있으면 푸시 억제, ntfy 임시 다리(선택, [라운드 C9]), 잠금 화면 승인에 생체 인증.
- 충돌을 푼 곳은 해당 절에 **충돌 해결**로 적는다.

## 2. 기존 결정 요약과 이번에 바뀌거나 앞당기는 것

| 기존 결정 | 근거 | 이번 설계 |
|---|---|---|
| 웹뷰 절대 금지(터미널·문서·diff 포함) | `SPEC.md:27`, `candidates.md:249` | 그대로. markdown·diff는 코어가 만든 블록 모델을 네이티브 텍스트로 그린다 |
| 플랫폼 순서 Mac → Linux 서버 → Android 프론트 → iPad 프론트 | `SPEC.md:171`, `candidates.md:249` | **바꿈**: Mac → 원격 데스크톱(Linux 서버 포함) → 휴대폰(사용자가 가진 OS) → 다른 OS 휴대폰 → 태블릿 레이아웃 [라운드 C1]. `ui-framework.md` 5절·U3은 "Android 먼저"를 추천하므로 C1과 U3은 한 질문으로 묻는다 |
| Mac은 GPUI, nsh는 Android 단계에서 재평가 | `questions.md:57-62` | Mac은 그대로 GPUI. **모바일은 SwiftUI/Compose + UniFFI 코어(D3)를 기본값으로 추천**, nsh는 `ui-framework.md`의 맞대결 스파이크로 도전 [라운드 C2 = `ui-framework.md` U1] |
| 클라이언트 코어는 UI 무관 Rust 크레이트 | `questions.md:61`, `candidates.md:251` | 그대로. **아직 안 했다**(코어가 `jc-client` 안에 있고 `jc-server`에 묶임). 지금 떼어 낸다 |
| 원격 = 시스템 `tailscaled` 위 리스너 + LocalAPI `whois` + QR 일회용 토큰 | `questions.md:331-335`, `candidates.md:288-292` | 그대로. 토큰을 짝지은 노드에 묶는다. S10을 Android 전이 아니라 원격 데스크톱 단계 앞으로 **앞당김** |
| 에이전트는 서버 머신에서만 | `questions.md:335` | 그대로 |
| 한 사람, 행위자 칸 `actor: human:<기기> \| instance:<id>` | `questions.md:341` | 그대로. 지금 코드에는 없다(`crates/jc-core/src/event.rs:6-13`). 서버가 찍게 만든다 |
| 푸시는 Android 클라이언트 단계 | `questions.md:41, 354`(SPEC은 "첫 버전 제외·후순위"만, `SPEC.md:28, 159, 208`) | **앞당김**: 첫 모바일 릴리스에 넣는다. 25분 자동 거부(`questions.md:263`) 때문에 푸시 없는 휴대폰은 승인을 놓친다 [라운드 C4] |
| Mac 서버는 LaunchAgent, 앱을 닫아도 돈다 | `questions.md:347`, `candidates.md:304` | 코드는 앱 안 내장(`crates/jc-client/src/local.rs:139-188`, `README.md:109-113`). **원격을 켜면 상시 서버(LaunchAgent/systemd)로 바꾼다**, 로컬 전용은 내장 그대로 [라운드 C3] |
| 원격은 첫 버전 범위 밖 | `docs/implementation.md:169` | 원격 데스크톱 단계에서 범위 안으로 |
| 라운드 B3(berth, 추천안은 (가) 흡수)·B4(2차 스파이크) 답이 문서에 없음 | `questions.md:403-423` | 모바일에는 berth 흡수가 필요 없다. B3 추천을 (다) 참고만으로 바꾸자고 묻고, B4의 S10 시점만 바꾼다 [라운드 C11] |

## 3. 모바일에서 하는 일 / 하지 않는 일

### 하는 일 (휴대폰 첫 릴리스)

탭 넷: **받은 일**(홈, 배지) · **오케스트레이터** · **카드** · **설정**. 어디서나 "빨리 묻기" 버튼(오케스트레이터에게 한 줄).

| 화면 | 내용 | 동작 | 데스크톱 대응 |
|---|---|---|---|
| 짝짓기·연결 | QR 스캔, 12자 코드 수동 입력, 서버 신원 확인, 연결 상태 | 짝짓기, 지금 다시 연결 | 없음(디스크 탐색 `crates/jc-client/src/board.rs:216-241`을 대신) |
| 받은 일 목록 | 권한 요청 먼저(마감 카운트다운), 그다음 질문·올림·사람 절차·리뷰 대기·오류. 오래된 것부터 | 오른쪽 밀기 허용, 왼쪽 밀기 거부, 누르면 상세 | `crates/jc-client/src/ui/pages.rs:274-560` |
| 받은 일 상세 | 도구와 명령 미리보기("전체 보기"는 `events.get`), 단계 경로, 최근 대화 4줄, 선택지 | 이번 한 번 허용, 거부, 거부 + 지시, 선택지 누르기, 글로 답하기 | `pages.rs:563-700`, 답 경로 `ui/mod.rs:1832-1893` |
| 오케스트레이터 | 프로젝트 고르기, 대화와 행동 카드, 안에서 바로 승인·답 | 보내기(필요하면 오케스트레이터 시작), 멈춤 | `pages.rs:45-203`, 시작 `board.rs:665-694` |
| 카드 목록 | 주의 묶음(나를 기다림 / 일하는 중 / 막힘 / 끝) | 누르면 카드 | `view_model.rs:83-114` `group_cards`(데스크톱은 안 씀) |
| 카드 상세 | 탭: 대화 / 목표(`task.md`) / 변경(파일 목록 + 줄 수) | 카드 봇에게 말하기, 다음 단계, 완료, 봇 멈춤, PR 요청 | `crates/jc-client/src/ui/board_view.rs:801-1212` |
| 새 카드 | 프로젝트, 제목, 설명, 봇, "바로 시작" | `card.add` + 선택적 `instance.start` | `ui/overlay.rs` 새 카드 |
| 설정 | 알림 표(프로젝트 × 종류), 이 기기, 서버 정보, 실행 중 인스턴스 멈춤, 짝짓기 해제 | | `pages.rs:742-908` 일부 |

- 손가락 규칙: 누를 곳 44pt / 48dp 이상(데스크톱은 30~34px, `crates/jc-client/src/ui/parts.rs` `btn_base`). 마우스 올림 전용 표시 없음. Return은 줄바꿈, 보내기는 버튼. 키보드가 올라오면 입력창이 따라 올라간다.

### 핵심 흐름

1. **푸시에서 승인**: "권한 요청: Bash · <카드>" 푸시 → 길게 눌러 허용(생체 인증)/거부 → 배경 실행 시간 안에 `permission.resolve {op}` → 같은 알림 id로 "허용됨" 교체. 이미 다른 기기가 답했으면 "Mac에서 이미 허용됨". VPN이 꺼져 있으면 앱이 열리고 보낼 칸(outbox)에 "연결되면 보냄"으로 남았다가 마감에 버린다.
2. **질문에 답하기**: 푸시 → 받은 일 상세 → 선택지 또는 글 → `inbox.answer {reply_to}` → 서버가 질문을 닫고 모든 기기에서 사라진다.
3. **리뷰 대기 보기**: "리뷰 준비됨" 푸시 → 카드(목표 + 대화 + 변경 목록) → 다음 단계 / 완료 / "X 고쳐" 메시지.
4. **오케스트레이터 찌르기**: 빨리 묻기 → `instance.send {op}`.
5. **아침에 따라잡기**: 앱을 열면 캐시를 바로 그림 → `server.hello` → `sync.changes`(주의 묶음, 페이지) → 너무 뒤처졌으면 `sync.state`.

### 하지 않는 일

| 기능 | 어디서 |
|---|---|
| 칸반 끌어 놓기 | 데스크톱. 휴대폰은 주의 묶음 목록 |
| 파일별 diff 깊은 리뷰 | 첫 릴리스는 파일 목록과 줄 수만. 파일별 보기는 M4 단계 |
| 터미널·폴더 열기 | 데스크톱(`ui/mod.rs:889-912`). 휴대폰 터미널은 2차 |
| 커넥터 설정, 에이전트 설치, 로컬 레포 경로로 새 프로젝트 | Mac(서버 머신) 전용, `admin` 범위 |
| 정책 편집, "정책에 추가" | 파일 편집(`questions.md:213, 262`) |
| 업데이트·로그 | 데스크톱 |
| 접수함(intake) 분류·답장 | M4 단계 |

## 4. 클라이언트 UI 수단

### 후보 비교

| | D1. GPUI 모바일 | D2. nsh | **D3. SwiftUI / Compose + UniFFI 코어** | D4. Compose Multiplatform(양쪽) |
|---|---|---|---|---|
| 웹뷰 | 없음 | 없음(네이티브 뷰) | 없음 | 없음(Skia) |
| iOS 상태 | 본가 iOS 지원 2026-10-14 병합(zed#63068), 공식 `gpui` 0.3.0·`gpui_platform_ios` 0.3.0이 2026-12-09 crates.io에 나옴, "experimental". Return 키·하드웨어 단축키가 키 이벤트로 오지 않고 편집 메뉴 없음 | 최신 v0.9.0(2026-12-09), iOS 15+, 멀티터치, 앱 확장 | 성숙 | 1.8(2025-05) 안정, 최신 1.13.0(2026-12-01) |
| Android 상태 | 커뮤니티 포크만(`gpui-mobile` 0.1, `zed-android-port`) | Android 8+, 네이티브 텍스트 선택 | 성숙 | 성숙 |
| 한국어 IME·붙여넣기·선택 | 우리 입력창 `crates/jc-client/src/ui/input.rs`는 GPUI `EntityInputHandler` 구현(567-704, 데스크톱 IME 기준, 휴대폰 소프트 키보드는 시험 안 됨). 붙여넣기는 `secondary-v` 키뿐(66, 편집 메뉴 없음), Enter는 보내기이고 줄바꿈은 Shift/Alt-Enter뿐(80-82)이라 소프트 키보드에서는 줄바꿈 수단이 없다 | 플랫폼 컨트롤을 쓰니 될 것 [확인 필요] | 플랫폼 기본, 공짜 | iOS에서 Skia 입력 품질이 약점 [확인 필요] |
| 접근성 | 모바일에서 증명 안 됨 | 플랫폼 뷰 | 네이티브 | 일부 |
| 지금 코드와 | `gpui = "0.2.2"`(`crates/jc-client/Cargo.toml:23`), iOS 크레이트는 공식 0.3.0 계열이라 판을 올려야 함, Android는 커뮤니티 `gpui-pre` 계열 | 해당 없음 | 해당 없음 | Rust는 Kotlin 바인딩 뒤 |
| 알림 확장·Live Activity | 어차피 Swift 필요 | 어차피 Swift 필요 | 네이티브 | 어차피 Swift 필요 |
| API 변화 위험 | 높음 | 매우 높음(v0.4.0 2026-11-04 → v0.9.0 2026-12-09, 5주에 마이너 다섯 판, 깨지는 변경, nsh-core 판 고정) | 낮음(UniFFI 0.x지만 Element X가 씀) | 중간 |
| UI 코드베이스 수 | 1 | 1 | 3(GPUI, SwiftUI, Compose) | 2 |
| 비슷한 사례 | 출시 앱 못 찾음 | 이름 있는 출시 앱 못 찾음 | Element X(matrix-rust-sdk + UniFFI). Happy(slopus/happy)는 React Native(Expo) 앱으로 보여 네이티브 사례가 아니다 [확인 필요] | |

- MyGo, Dioxus(모바일 기본이 웹뷰), Flutter, Slint는 `candidates.md:267` 그대로 뺀다. 같은 줄은 Compose MP도 뺐지만 여기서는 D4로 다시 올린다(웹뷰가 아니므로 금지 조건에 걸리지 않음, `ui-framework.md` U5). Slint "정체"는 더 이상 맞지 않는다(`ui-framework.md` 1절). Dioxus Native(웹뷰 없음)는 iOS·Android에서 실험적이다.

### 추천: D3 기본값, nsh는 맞대결로 도전 [결정 MD2]

- `ui-framework.md` 5절과 같다: 휴대폰 UI의 기본값은 D3이고, nsh(D2)는 그 문서의 S7 갱신(nsh 실기기 시제품)·S13(네이티브 기준선)·S14(nsh 업그레이드 관찰)을 모두 넘으면 채택한다. 아래는 D3가 기본값인 이유다.

- 휴대폰 화면은 목록, 대화 말풍선, markdown, 버튼, 글 입력이다. 글 입력은 D1·D2가 가장 약하거나 증명되지 않은 곳이고 D3는 공짜다.
- iOS는 어느 쪽이든 알림 서비스 확장, 행동 알림, Live Activity를 Swift로 만들어야 한다. D3는 그것이 본체가 된다.
- UI가 셋이어도 감당할 수 있는 이유: 화면이 7개 남짓이고, 화면 밖 로직(받은 일 줄, 주의 묶음, 대화 줄, 답 경로, 새 일 감지, 문자열)은 모두 Rust 코어에 있다. 셸은 목록과 버튼을 코어 뷰모델에 묶고 의도(intent)만 넘긴다.
- Mac은 GPUI 그대로다. Mac 앱이 같은 코어의 첫 사용자라 코어가 정직해진다.
- markdown은 코어가 이미 블록으로 만든다(`crates/jc-client/src/view_model.rs:643-783`). iOS `AttributedString`, Android `AnnotatedString`으로 그린다. diff는 `diff_lines`·`diff_stat`(785-829) 결과를 고정폭 줄 + 여백 색으로 그린다. HTML은 어디에도 없다.

### 재평가 조건 (영원한 결정이 아니게)

- D1: 본가 gpui가 Android 백엔드를 내고, iOS 크레이트가 Return·키·편집 메뉴를 전달하고, `jc-client`가 0.2.2에서 공식 0.3.x로 올라갔을 때.
- D2: `ui-framework.md`의 S7 갱신·S13·S14를 통과하면 채택한다. 통과하지 못해도 두 번째 OS 휴대폰 뒤 SwiftUI + Compose 유지가 비싸다고 드러나면 같은 코어 위에서 다시 시험한다. nsh의 GPUI 백엔드는 Zed `gpui`가 아니라 `gpui-fast` 포크 위라 지금 Mac 화면과 바로 합칠 수는 없다(`ui-framework.md` 3-1).
- D4: 사용자가 모바일 UI 언어 둘을 거부하면 예비안.

### 외부 근거 (2026-12-10 조회)

- GPUI iOS: zed-industries/zed#63068, 2026-10-14 병합, 실험적, Android 언급 없음. 공식 `gpui` 0.3.0과 `gpui_platform_ios` 0.3.0이 2026-12-09 crates.io에 올라옴. 남은 일은 mikayla-maki/gpui-projects#3(2026-07-11 열림).
- GPUI Android: itsbalamurali/gpui-mobile 0.1.0(docs.rs "early development"), ilkersigirci/zed-android-port(2026-10-27, 2026-11-04 병합).
- nsh: crates.io `nsh-core` 판 기록으로 v0.4.0(2026-11-04), v0.7.0(2026-11-25), v0.9.0(2026-12-09). `candidates.md`의 v0.4.0에서 빠르게 바뀜.
- UniFFI: v0.33.0(crates.io 2026-11-25), Kotlin 쪽 깨지는 변경, async는 Swift async / Kotlin suspend로, `async_runtime = "tokio"`.
- Compose Multiplatform 1.8.0 iOS 안정(2025-05), 1.11.0(2026-05), 1.13.0(Maven Central 2026-12-01). Slint 최신 1.19.1(crates.io 2026-11-24), iOS가 아직 기술 미리보기인지 [확인 필요].

## 5. 클라이언트 구조: UI 무관 코어 분리

지금 코어 후보 약 3.3천 줄(`board.rs`, `view_model.rs`, `format.rs`)은 GPUI 없이 헤드리스로 테스트된다. 막는 것은 의존성과 전송이다.

- `crates/jc-client/Cargo.toml:19-22`: `jc-core`, `libc`, `jc-server`가 무조건 의존. `jc-server`는 `jc-driver`, `rusqlite`(bundled), 인스턴스 관리자까지 끌어온다.
- `crates/jc-client/src/lib.rs:9, 16`: `local`(내장 서버)이 늘 컴파일된다.
- 전송이 Unix 소켓뿐이다(`board.rs:211-214, 245-248, 277`).
- `Board::call`이 응답을 기다리는 동안 오는 `events.event` 알림을 버린다(`board.rs:304-329`). 그래서 UI가 소켓 둘(`ui/mod.rs:582-650, 941-981`)을 쓰고 둘 다 스냅샷과 구독을 한다.
- tokio 런타임이 여럿이다: 첫 연결용(`ui/mod.rs:362-366`, 연결 뒤 버림), 동작 스레드(590), 구독 스레드(945), 내장 서버(`local.rs:147-150`). `poll`은 120ms 타임아웃 고리(`board.rs:444-488`), 재연결은 2초 무한 반복(`ui/mod.rs:954-969`).

### 크레이트 배치 [결정 MD3]

```
crates/
  jc-proto/         새로. 입출력 없음, sqlite·tokio 없음
                    topic(jc-core/src/topic.rs 13-53), CHAT_KINDS(jc-core/src/index.rs:193-203), version,
                    RPC 봉투·REFUSED 이유(jc-server/src/rpc.rs:6-68), 이벤트 종류, 와이어 구조체,
                    attention::classify(주의 분류), 구독 프로필, PROTOCOL = 2
  jc-core           jc-proto에 의존하고 다시 내보냄(서버 코드가 흔들리지 않게)
  jc-server         jc-proto에 의존
  jc-client-core/   새로. 휴대폰에 필요한 전부. GPUI·jc-server·jc-core·rusqlite·libc·std::process 없음
  jc-mobile-ffi/    (취소: nsh 전면 결정으로 불필요. 10절 U1 답)
  jc-app/           새로. nsh 앱 하나로 Linux·macOS 데스크톱과 Android·iOS 휴대폰
  jc-client/        데스크톱 GPUI = jc-client-core + ui + 데스크톱 접착
                    기능: ui, embed(내장 jc-server), desktop-os
apps/ios/, apps/android/   (취소: jc-app이 대신함)
```

- `jc-client-core` 의존성 예산: `serde`, `serde_json`, `tokio`(`rt, net, time, sync, macros`만), `tokio-tungstenite`(rustls, `tailscale serve`의 `wss://`용), `futures-util`, `jc-proto`, `thiserror`.
- CI에 `cargo check -p jc-client-core --target aarch64-apple-ios`와 `--target aarch64-linux-android`를 넣어 모바일 빚이 빌드를 깨게 한다.

### 파일 이동

| 지금 | 갈 곳 | 메모 |
|---|---|---|
| `board.rs:13-208` 데이터 타입 | `jc-proto`(와이어) + 코어 `BoardSnapshot` | |
| `board.rs:211-272` `Connection`, `discover`, `find_workspace` | 코어 `ServerProfile { endpoint: Unix(path) \| Tcp{host, port, tls}, token, workspace_id, device_label }` | 디스크 탐색(`JADECODE_SOCKET`, `server.json`)은 데스크톱에 남김 |
| `board.rs:244-329` `open`/`call`, 444-488 `poll` | 코어 `Conn`: 소켓 **하나**, 읽기 태스크가 응답은 `HashMap<id, oneshot>`, 알림은 채널로 | 120ms 고리와 두 소켓 우회가 사라진다 |
| `board.rs:332-441` `refresh`, `subscribe` | 코어 동기화 상태 기계(6.3) | 재연결마다 새 스냅샷 대신 이어 받기 |
| `board.rs:491-632` `apply` | 코어, seq로 멱등 | 같은 이벤트 두 번 적용이 무해해야 함(6.3 head 경합 수정의 전제) |
| `board.rs:645-1036` RPC 감싸개 | 코어 `Api` | `op`, `reply_to`, `expect_*` 칸 추가 |
| `view_model.rs:13-829, 906-1450`(`swap_red_blue` 제외) | 코어 `vm` | 받은 일, 묶음, 대화 합치기, markdown 블록, diff 줄 나누기(`diff_lines`·`diff_stat`), 아바타 |
| `view_model.rs:831-902` `git`, `collect_diff` | **서버** `card.diff`(6.6), 클라이언트에서 삭제 | 원격 Mac에서도 지금 깨져 있음 |
| `view_model.rs:1290-1313` `swap_red_blue` | GPUI 크레이트 | GPUI 0.2.2가 SVG를 RGBA 그대로 BGRA 텍스처에 올리는 버그 우회. 다른 렌더러에서는 색이 뒤집힘 |
| `format.rs` | 코어, 문자열은 `strings` 모듈 뒤로 | Swift·Kotlin이 같은 글을 보이게 |
| `ui/mod.rs:133-253` `Action`/`Outcome` | 코어 `Intent`/`IntentResult` | |
| `ui/mod.rs:582-914` 동작 작업자 | 코어 `async fn act(Intent)` | "연결"/"closed" 글자 맞추기(641-645) 대신 타입 있는 오류 |
| `ui/mod.rs:256-261` `Live`, 941-981 구독 스레드 | 코어 `Store` + `Observer` | |
| `ui/mod.rs:1756-1806` `say_to_card`, 1832-1893 `answer*`, 1324-1337 시작 화면, 1581-1622 새 일 감지 | 코어 | 감지기는 `Notice`를 내고, 데스크톱은 osascript, 휴대폰은 앞 화면 배너 |
| `ui/prefs.rs` 로직(저장 위치 5-18) | 코어, `data_dir` 주입 | 알림 설정 자체는 서버로(7절) |
| `local.rs`, `logging.rs`, 업데이트(`ui/mod.rs:850-888, 917-938`), `open_path`, 폴더 열기·고르기 | 데스크톱 크레이트, `embed`/`desktop-os` 기능 뒤 | |

### 코어 API 원칙

```rust
pub struct Client { /* 런타임 하나, Conn, Store, Prefs */ }
impl Client {
    pub fn new(data_dir: PathBuf, observer: Arc<dyn Observer>) -> Client;
    pub async fn connect(&self, profile: ServerProfile) -> Result<HelloInfo, ClientError>;
    pub fn foreground(&self);       // 바로 연결, 대기 시간 초기화
    pub fn background(&self);       // 보낼 칸 비우기 시도, 소켓 닫기, 캐시·last_seq 저장
    pub fn network_changed(&self);  // 대기 시간 초기화, 재연결
    pub fn inbox(&self) -> Vec<InboxRow>;
    pub fn cards(&self, f: CardFilter) -> Vec<CardGroup>;
    pub fn thread(&self, card: &str, page: Page) -> ThreadView;
    pub fn connection(&self) -> ConnState; // Connecting | Live | Reconnecting{reason, next_ms} | Unauthorized | Revoked | Incompatible
    pub async fn act(&self, intent: Intent) -> Result<IntentResult, ClientError>;
    pub async fn pair(&self, qr_or_code: &str) -> Result<ServerProfile, PairError>;
}
pub trait Observer: Send + Sync {   // UniFFI 콜백
    fn changed(&self, what: Vec<Topic>);  // 거친 알림: Inbox | Cards | Card(path) | Chat(project) | Conn
    fn notice(&self, n: Notice);
}
```

- 거친 변경 알림 + 당겨 읽기. FFI 너머로 diff 스트림을 보내지 않는다(SwiftUI `@Observable`, Compose `StateFlow` 둘 다 단순).
- 경계를 넘는 타입은 수명 없는 평범한 레코드·열거형만. 나중에 `#[derive(uniffi::Record)]`만 붙이면 된다.
- 소켓은 코어가 가진다(tokio + tokio-tungstenite, 코어 소유 런타임 하나). 전송 구현이 데스크톱·iOS·Android에 하나다. iOS에서 BSD 소켓은 ATS(App Transport Security) 대상이 아니라 `ws://100.x`에 예외가 필요 없을 것 [확인 필요, S12].
- 캐시: `data_dir/cache.json`에 마지막 `sync.state`, `last_seq`, `workspace_id`, `epoch`, 본 카드의 `task.md`(해시별). **충돌 해결**: 서버 우선 제안은 rusqlite 캐시를 제안했으나 휴대폰 빌드에서 C sqlite를 빼려고 JSON으로 한다.
- 보낼 칸(outbox): 끊긴 동안의 승인·거부·답을 `{op, method, params, expires_at}`로 저장하고 다시 연결되면 보낸다. 권한 결정은 `deadline_ts`가 지나면 보이는 실패로 버린다.
- 재연결 대기: 0.5초에서 두 배씩 15초까지(YATT `src/rpc.rs:168-226`), `foreground()`·`network_changed()`에 초기화, `Unauthorized`·`Revoked`에는 재시도하지 않는다.
- 데스크톱 GPUI는 80ms 펌프(`ui/mod.rs:1306-1314`)로 같은 `Store`를 읽다가 나중에 `Observer`로 옮긴다.

## 6. 서버·프로토콜 변경

JSON-RPC 2.0 over WebSocket은 그대로다(`questions.md:69-70`). 항목 끝의 **[지금]** 은 데스크톱 버그도 고치므로 모바일 전에 한다.

### 6.1 리스너와 연결

- **멀티 바인드** [지금]: `serve(root, bind: Bind, …)`(`crates/jc-server/src/server.rs:356`)가 `Bind` 하나만 받고, TCP면(`mcp_socket`을 따로 주지 않는 한, CLI `--port`는 주지 않음) MCP 소켓이 빈 경로가 되어 에이전트가 못 돈다(`server.rs:399-406`). `Vec<Bind>`로 바꾸고 리스너마다 accept 태스크를 둔다(지금 `server.rs:439-469`). Unix 소켓은 **늘** 연다(MCP와 로컬 클라이언트). CLI는 `jadecode server --listen unix --listen tailnet[:port] --listen tcp:127.0.0.1:N`(지금 `crates/jadecode-cli/src/main.rs:472-479`는 127.0.0.1 고정).
- **핸드셰이크 정보 보존** [지금]: `accept_async`(`server.rs:445, 459`)를 `accept_hdr_async`로 바꾸고 버리던 피어 주소(`server.rs:441, 456`의 `let (sock, _)`)를 남긴다. 연결마다 `ConnCtx { listener, peer, device, scopes, protocol, client{platform, app_version} }`를 만들어 디스패치(`server.rs:604-870`)에 넘긴다.
  - TCP·tailnet 리스너에서 `Origin` 헤더가 있으면 거부한다(브라우저 → 루프백 CSRF 차단, 지금 `--port` 모드에 열려 있음).
  - Unix가 아닌 리스너는 `Authorization: Bearer` 필수(짝짓기 전 두 메서드 제외, 6.2).
  - 프로토콜 판은 `Sec-WebSocket-Protocol: jadecode.v2`로 받고, 안 맞으면 HTTP 426 + 읽을 수 있는 본문을 준다. 클라이언트는 "앱을 업데이트하세요"로 바꾼다(YATT `server/internal/server/server.go:180-187`은 같은 일을 쿼리 인자 `orchestrationProtocol`로 한다). 서버는 판 N과 N-1을 받는다.
- **살아 있음 확인** [지금]: 원격 리스너에서 20초마다 WS Ping, 60초 조용하면 닫는다. 지금은 없다.
- **`events.unsubscribe {subscription}`** [지금]: 지금은 연결이 끊길 때만 구독을 멈춘다(`server.rs:872-874`). 휴대폰은 화면을 자주 바꾼다.
- **두 줄 보내기 큐** [지금]: 연결당 큐 하나(`mpsc::channel::<String>(64)`, `server.rs:555`)를 응답과 이벤트가 같이 쓴다. 응답 줄과 이벤트 줄로 나누고 응답을 먼저 뺀다(biased `select!`). 300ms RTT에서 "허용"이 재생 이벤트 500개 뒤에 줄 서면 안 된다.
- **서버 수명** [결정 MD4, 라운드 C3 2차 답으로 바꿈]: 따로 도는 워커(LaunchAgent)를 두지 않고 **앱 하나**로 간다. 앱 안에 서버와 화면이 함께 들어 있는 지금 구조(`crates/jc-client/src/local.rs:137-139`)를 그대로 쓰고, 수명만 바꾼다. 창을 닫아도 앱은 메뉴 막대(Linux는 트레이)에 남아 서버가 계속 돌고, 종료 메뉴를 고를 때만 끝난다. "로그인할 때 열기"는 앱 자신을 로그인 항목으로 등록하는 선택 설정이다. 화면 없는 Linux 서버는 서버용 패키지의 `jadecode server`(`main.rs:403-434`)를 쓰고, 그 패키지에 systemd 사용자 유닛 파일을 함께 넣는다.

### 6.2 인증·짝짓기·기기·범위

**상태 저장소** [결정 MD5]: `.jadecode/state.sqlite`(0600, 다시 만들 수 없음, 색인 재생성이 건드리지 않음).

- **충돌 해결**: 동반 앱 제안은 JSON 파일, 공유 코어 제안은 SQLite 색인을 제안했다. 색인(`.jadecode/index.sqlite`, `crates/jc-core/src/index.rs:69-70`)은 지워도 되는 것이라(`questions.md:311`) 재생성이 기기를 몰래 풀어 버리면 안 된다. JSON 파일 통째 다시 쓰기는 잠금이 프로세스 안 뮤텍스뿐이라 여러 프로세스가 쓰면 서로 덮어써 기록을 잃는다(YATT `server/internal/server/auth.go:20-23, 54-77`). 그래서 따로 둔 SQLite다. 색인 재생성이 이 파일을 건드리지 않는 테스트를 둔다.
- 테이블: `devices(id, name, platform, node_stable_id, node_name, ts_user, token_hash, scopes, created, last_seen, revoked)`, `pairings(code_hash, label, scopes, expires, consumed)`, `push_endpoints(device_id, kind, token_or_endpoint, env)`, `notify_prefs(device_id, project, class, on)`, `ops(op_id, method, result_json, ts)`, `cursors(name, seq)`.
- 모듈: `crates/jc-server/src/auth.rs`(짝짓기·토큰·whois), `crates/jc-server/src/state.rs`(저장소).
- `workspace_id`(UUID)는 `Workspace::init`(`crates/jc-core/src/workspace.rs:50`)에서 한 번 쓰고 `.jadecode/workspace_id`에 둔다. 이것도 색인 밖이다.

**tailnet 리스너 + whois** (E1)

- 이 머신의 Tailscale 주소(100.x, fd7a:…)에만 바인드한다. 0.0.0.0은 쓰지 않는다(S10 H3).
- accept마다 `whois(peer)`로 노드 안정 id, 노드 이름, 로그인을 얻는다. 로그인이 서버 주인이 아니거나 태그된 노드(사용자 프로필 없음)면 거부한다.
- LocalAPI 접근은 macOS(App Store판·독립판)와 Linux(`tailscaled` 소켓)가 다르다 [확인 필요, S10]. 예비는 `tailscale whois --json <ip>` CLI를 부르고 연결마다 캐시하는 것.
- 링크 암호화는 WireGuard가 하므로 tailnet 안 `ws://`를 허용한다. `tailscale serve` HTTPS(`wss://<기기>.<tailnet>.ts.net`)는 선택이다.

**짝짓기** (QR + 일회용 코드)

| 메서드 | 누가 | 하는 일 |
|---|---|---|
| `pairing.create {label, scopes?, ttl_s=300}` | `admin`(Unix 소켓만) | 12자 코드(헷갈리는 글자 없는 알파벳, YATT `pairing.go:62-89`), 해시만 저장. QR URI `jadecode://pair?host=<magicdns>&port=<p>&ws=<workspace_id>&v=2#code=<code>` 반환. Mac 앱이 QR과 12자 코드를 보임 |
| `server.hello` | 짝짓기 전에도 | 최소 신원(`workspace_id`, 라벨, 프로토콜). 휴대폰은 QR의 `ws=`와 다르면 짝짓기를 거부 |
| `pairing.exchange {code, device{name, platform, app_version}}` | 짝짓기 전, 속도 제한 | 코드 해시·만료·미사용 확인 → whois 로그인 확인 → 토큰 발급 **뒤** 코드 소비(한 트랜잭션), 토큰을 `node_stable_id`에 묶음 → `{device_id, token, scopes}`. 이벤트 `device.paired` |
| `devices.list`, `devices.rename`, `devices.revoke` | `admin` | 해지는 살아 있는 연결을 close 4401로 닫고 `device.revoked` |
| `push.register {kind, token\|endpoint, env}` | 기기 | 7절 |

- 코드는 URI **조각(fragment)** 에 둬서 요청 줄·로그에 남지 않게 한다(YATT `src/config.rs:113-135`).
- YATT의 "발급 전에 코드를 태우는" 버그(`pairing.go:129-141`)를 따르지 않는다.
- 휴대폰은 토큰을 Keychain / Android Keystore에 둔다(YATT는 평문 파일, `config.rs:84-96`). 짝짓기 직후 토큰으로 다시 붙어 `server.hello`가 되는 것을 확인한 뒤 "짝지음"을 보인다.
- 이후 모든 연결은 **토큰 + whois 노드 일치** 둘 다 요구한다. 훔친 토큰은 다른 노드에서 쓸모없으므로 토큰은 오래 살고(`server.hello`마다 갱신) 해지가 통제 수단이다. YATT의 30일 토큰 만료(`server/internal/server/pairing.go:25` `SessionTTL`)와 서버 쪽 해지 없음(클라이언트 "연결 끊기"는 로컬 파일만 지움, `src/workspace/onboarding.rs:130-148`)을 따르지 않는다.

> **반영(2026-12-10, 짝짓기)**: `crates/jc-server/src/auth.rs`(코드·토큰·URI·속도 제한), `state.rs`의 `devices`·`pairings` 표(0600). `pairing.create`(`admin`)는 12자 코드(`ABCD-EFGH-JKMN`로 보임)와 `jadecode://pair?host&port&ws&v=2#code=` URI를 주고, CLI `jadecode pair`가 터미널 QR로 그린다. `pairing.exchange`는 인증 없는 원격 연결(새 범위 `pair`: `server.hello`와 교환만)에서 부르며, 기기를 만든 뒤 같은 트랜잭션에서 코드를 쓴 것으로 표시한다. 토큰(`jcd_…`)과 코드는 해시만 저장한다. 원격 연결은 `Authorization: Bearer`가 서버 토큰이면 `act`, 기기 토큰이면 그 기기 범위(최대 `act`), 해지된 기기면 401이다. 주체는 `human:<device_id>`. `devices.list`·`rename`·`revoke`(`admin`, CLI `jadecode devices`), 해지는 살아 있는 연결을 4401로 닫는다. 루프백이 아닌 TCP도 이제 토큰 없이 뜬다(인증 없는 연결은 짝짓기만 가능). 시험은 `tests/access.rs::pairing_issues_device_tokens_and_revoke_closes`. 남은 것: `push_endpoints`·`notify_prefs`(푸시는 사용자 결정으로 미룸).

> **반영(2026-12-10, 데스크톱 설정 「기기」)**: 관리자 연결(`scope == admin`)에서만 보이는 설정 탭이다(`crates/jc-app/src/pages/settings.rs::devices_page`). "QR 만들기"가 `pairing.create`를 불러 코드·주소·남은 시간과 QR을 보인다. QR은 `qrcode` 크레이트의 모듈을 사각형 경로 하나로 적은 SVG라 확대해도 흐려지지 않고, 화면 색과 상관없이 흰 바탕에 검은 모듈이다(`crates/jc-app/src/qr.rs`). 서버가 TCP로 열려 있지 않으면(`listening == null`) 휴대폰이 닿지 않는다고 알리고 고칠 방법을 적는다. 짝지은 기기 목록은 플랫폼·범위·마지막 접속·tailnet 노드를 보이고, 이름 바꾸기(Enter로 저장, Esc로 닫기)와 해지를 한다. 앱 안 로컬 백엔드일 때는 "휴대폰 접속 허용" 스위치가 설정 파일에 `phone_listen = "0.0.0.0:7810"`을 적고, 다음에 로컬 백엔드를 띄울 때 그 주소와 Unix 소켓을 함께 연다(`crates/jc-client/src/local.rs::embedded_bind`, `JADECODE_LISTEN`이 먼저다). 그 포트가 막혀 있으면 경고만 남기고 Unix 소켓만 연다. 토큰 없는 TCP 연결은 짝짓기만 할 수 있으므로 모든 주소로 열어도 짝짓지 않은 기기는 보드를 보지 못한다. 모든 주소(`0.0.0.0`·`::`)로 연 서버의 짝짓기 주소에는 tailnet 주소(100.64.0.0/10)를, 없으면 기본 경로의 LAN 주소를 적는다(`server.rs::reachable_host`, UDP `connect`로 경로만 고른다). TCP로 열 때 `server.json`에 함께 연 Unix 소켓 경로를 적어 CLI·앱이 그 소켓을 찾는다. 스위치 아래 설명은 저장한 설정과 지금 실제로 연 주소(`BackendInfo.listening`)를 함께 보여 준다. 실제 GTK 화면(Xvfb)은 `docs/screenshots/nsh/settings-devices.png`. 시험은 `tests/settings.rs`의 기기 시험 다섯, `local.rs::embedded_backend_opens_tcp_when_asked`, `server.rs::pair_host_tests`.

> **반영(2026-12-10, 토큰-노드 묶기)**: `crates/jc-server/src/tailnet.rs`. 서버가 tailscaled LocalAPI(`/var/run/tailscale/tailscaled.sock` 등, `--tailscale-socket`로 지정, `--no-tailscale`로 끔)에 `GET /localapi/v0/whois?addr=`로 묻는다. `pairing.exchange` 때 연결해 온 노드의 `StableID`·이름을 `devices.node_id`·`node_name`에 적고(이전 `state.sqlite`에는 칸을 더한다), 응답·`device.paired`·`devices.list`에 노드 이름을 싣는다(CLI `jadecode devices`의 다섯째 칸). 묶인 기기의 토큰으로 붙으면 손잡기 뒤 다시 묻고, 다른 노드면 4401(`token is bound to another tailnet node`)로 닫는다. whois가 답하지 못하면 루프백 연결만 받는다(같은 기계의 `tailscale serve` 같은 프록시). LocalAPI를 찾지 못할 때 짝지은 기기는 묶지 않는다. macOS의 Tailscale 앱(App Store·독립 실행형)은 LocalAPI를 Unix 소켓 대신 `127.0.0.1:<port>`의 TCP로 내고 기본 인증(사용자 이름은 비우고 비밀번호는 토큰)을 요구한다. 서버는 tailscale의 `safesocket_darwin.go`와 같은 방법으로 포트와 토큰을 찾는다. 독립 실행형 앱은 `/Library/Tailscale/ipnport`(포트를 가리키는 심볼릭 링크)와 읽기 전용 `sameuserproof-ro-<port>`(없으면 `sameuserproof-<port>`)에서 읽되, 폴더·링크·토큰 파일이 root 소유이고 그룹·남이 쓸 수 없을 때만 믿고 토큰 파일이 링크면 따라가지 않는다. whois에는 읽기 권한이면 충분하고 읽기 전용 토큰은 원래 누구나 읽을 수 있으므로, 앱이 꺼진 사이 다른 사용자가 그 포트를 잡아도 읽기·쓰기 토큰이 새지 않는다(그래도 whois 답은 꾸밀 수 있다. 묶인 기기 토큰까지 훔쳐야 쓸모가 있으므로 여러 사람이 쓰는 Mac에서만 남는 틈이다). App Store 앱은 `lsof -n -a -u<uid> -c IPNExtension -F`가 보여 주는 `…/io.tailscale.ipn.macos/sameuserproof-<port>-<token>` 파일 이름에서 읽는다. `--tailscale-socket`을 주면 그 소켓만 쓴다. 아니면 macOS에서는 `/Library/Tailscale`의 파일, `lsof`, 흔한 소켓 자리 순서로 찾고(tailscale의 localclient와 같다), 다른 OS에서는 소켓 자리만 본다. 소켓은 실제로 붙어 보고 고르므로 남은 소켓 파일 때문에 막히지 않는다. 찾은 길은 기억해 두고, 그 길로 묻다 실패하면(앱이 다시 떠 포트·토큰이 바뀜) 다시 찾아 한 번 더 묻는다. 찾기는 5초, whois 요청 하나는 2초까지 따로 기다리고, 찾지 못했으면 30초 동안 다시 찾지 않는다(인증 없는 짝짓기 시도마다 `lsof`를 띄우지 않게). 파일·`lsof` 출력 해석, TCP·기본 인증 whois, 앱이 다시 뜬 뒤 다시 찾기는 Linux에서 가짜 LocalAPI로 시험했지만, 실제 macOS에서 두 앱에 대고 돌려 보지는 않았다. 그래서 `/Library/Tailscale` 파일의 실제 소유자·권한, 실제 `lsof` 출력 모양, 읽기 전용 토큰으로 whois가 되는지는 아직 확인되지 않았다(읽기 전용 토큰이 거절되면 지금은 묶지 못한다). 시험은 `crates/jc-server/tests/tailnet.rs`(Unix 소켓과 기본 인증 TCP의 가짜 LocalAPI)와 `tailnet.rs` 단위 시험.

**범위(scope)** [결정 MD6, 라운드 C7]: 디스패치(`server.rs:604-870`) 한 곳에서 검사한다.

| 범위 | 메서드 | 기본 보유 |
|---|---|---|
| `read` | `server.hello`, `server.info`(경로 뺀 것), `sync.*`, `inbox.list`, `events.head`/`tail`/`subscribe`/`unsubscribe`/`get`, `cards.list`, `card.get`, `card.diff`, `projects.list`, `instances.list`, `bots.list`, `agents.list`, `intake.list`/`get` | 휴대폰, 로컬 |
| `act` | `instance.send`, `inbox.answer`/`dismiss`, `permission.resolve`, `card.advance`, `card.set_status`, `card.add`, `instance.stop`, `instance.start`(있는 봇만), `intake.add`/`triage`/`close`/`reply`, `notify.prefs.*`, `push.register` | 휴대폰, 로컬 |
| `admin` | `connectors.*`, `project.add`, `events.append`, `card.append_event`, `policy.*`, `pairing.create`, `devices.*`, `intake.sync_github`, `server.stats` | Unix 소켓만 |
| (인스턴스) | `permission.request`(MCP 권한 도구가 부름) | Unix 소켓의 MCP 연결만 |

**보안 구멍** [지금, 0600이 아닌 리스너를 열기 전 필수]

> **반영(2026-12-10)**: `crates/jc-server/src/access.rs` + `rpc.rs` `Method::scope`. Unix 소켓은 `admin`, TCP는 손잡기에서 Origin이 있으면 403, 토큰(`ServerConfig.tcp_token`, CLI `--token`·`JADECODE_TOKEN`)이 틀리면 401, 통과하면 `act`까지다. 범위 밖 메서드는 오류 4003. 루프백이 아닌 TCP 주소는 토큰 없이 뜨지 않는다. TCP로 열면 관리·MCP용 Unix 소켓을 함께 연다(`also_unix`, 멀티 바인드 첫걸음). `admin`이 아닌 연결로 나가는 모든 줄에서 서버 머신 절대 경로를 가린다(워크스페이스 안은 상대 경로, 밖의 경로 칸은 마지막 이름). 서버 소유 종류는 `events.append`·`card.append_event`에서 누구에게서도 거부하고, `instance.start`의 봇 이름은 `[a-z0-9_-]+`이면서 `bots/<이름>`이 있어야 한다. 시험은 `crates/jc-server/tests/access.rs`.

| 구멍 | 위치 | 고침 |
|---|---|---|
| `custom` 커넥터로 임의 명령 실행 | `crates/jc-server/src/connectors.rs:247-270, 454-457`, 10초 고리 `server.rs:1713-1772` | `connectors.*`는 `admin`. 루프백 TCP는 Origin 거부 |
| `instance.start`의 `bot` 경로 탈출 | `server.rs:1276-1280` → `crates/jc-server/src/instances.rs:1194` | `[a-z0-9_-]+`이고 `bots.list`에 있어야 함 |
| 임의 서버 경로 `repo_path` | `server.rs:1572-1661` | `admin`만 |
| 이벤트 위조 | `events.append`(`server.rs:639-650`, 종류 검사 없음), `card.append_event`(`server.rs:1056-1076`, `card.`·`msg.`·`instance.` 종류 아무거나) | `admin`만(MCP 도구가 `events.append`로 `msg.*`를 쓰므로 Unix 소켓은 계속 `admin`, `crates/jc-mcp/src/tools.rs:321-424`). 서버 소유 종류(`permission.*`, `card.status_changed`, `card.stage_changed`, `instance.*`, `device.*`)는 누구에게서도 거부 |
| 원격에 절대 경로 노출 | `server.info.workspace`(`server.rs:674`), `policy.get.path`, `connectors.list.path`, `project.created.repo_path`, `instance.started.cwd`(`instances.rs:568`), `instance.file_written.path` | `admin`이 아닌 연결에는 워크스페이스 기준 상대 경로 |

### 6.3 동기화: seq·따라잡기·페이지

> **반영(2026-12-10)**: `server.hello`(`crates/jc-server/src/hello.rs`, `workspace_id`는 `.jadecode/workspace_id`, `epoch` 1, `resume_ok` 판정, `capabilities`), head 경합 수정(`cards.list`·`card.get`·`instances.list`가 head를 먼저 읽음), `events.unsubscribe`, 응답·이벤트 두 줄 큐(응답 우선), 원격 연결 20초 Ping·60초 무응답 닫기, `op` 멱등성(`ops.rs`, 지금은 메모리 24시간), `card.set_status{expect_status}`·`card.advance{expect_stage}` 비교 후 바꾸기(`REFUSED reason:"stale"` + `data.now`), `permission.resolve` 먼저 답한 쪽이 이김(`already`·`already_resolved`), 시간 초과 `source:"timeout"`과 `deadline_ts`, 재시작 때 열린 요청을 `source:"server_restart"`로 닫기, `card.diff`. 시험은 `crates/jc-server/tests/protocol.rs`·`access.rs`. 이어서 반영한 것: `events.subscribe`·`events.tail`·`sync.changes`의 `kinds`(정확한 종류나 `card.*`)·`profile`(`chat`·`attention`·`board`·`all`, `jc-proto::profile_kinds`)·`{t, mode:"exact"}` 주제와 색인 `events(kind, seq)`, `inbox.list`·`inbox.answer`·`inbox.dismiss`(`crates/jc-server/src/inbox.rs`, 서버가 보낼 곳을 정하고 내려간 봇은 다시 띄움), `events.get`, `sync.state`, `sync.changes`(5000행 넘게 뒤처지면 `resync_required`), `slim`(`crates/jc-server/src/slim.rs`), 최상위 `actor`(6.5), `op` 결과의 `state.sqlite` 보관(`crates/jc-server/src/state.rs`), `resolve_card` 빠른 길(정확한 경로는 파일만 확인, 그다음 색인). 클라이언트 코어는 연결마다 `server.hello`를 부르고(`Board::scope`·`has_capability`), 바꾸는 RPC(`jc-proto::MUTATING_METHODS`)에 `op`를 자동으로 붙이며, 구독하지 않는 동작 연결은 끊기면 같은 `op`로 한 번 다시 보낸다. devices·pairings 표는 M1에서 반영했다(6.2).

> **반영(2026-12-10, 차이만 받기)**: `cards.list{since_seq}`는 그 뒤에 카드 주제에 이벤트가 생긴 카드만 주고(`partial: true`, 지금 있는 카드 경로 `paths`로 사라진 카드를 안다), 5000개 넘게 뒤처졌으면 전부 준다(`partial: false`). `card.get{if_hash}`는 파일 해시가 같으면 본문 없이 `{unchanged: true, file_hash}`만 준다. 모든 `card.get` 응답에 `file_hash`가 붙는다. `events.subscribe{max_replay}`는 다시 보낼 이벤트가 그보다 많으면 재생하지 않고 head부터 이으며 `resync_required: true`를 돌려준다. 클라이언트 코어는 카드 상세를 `if_hash`로 캐시하고(연결당 64장), 구독에 `max_replay: 5000`을 붙여 `resync_required`면 스냅숏을 새로 받는다. 시험은 `protocol.rs::deltas_since_seq_if_hash_and_resync`.

seq는 전역·빈틈없고 재시작과 색인 재생성 뒤에도 이어진다(각 일지 줄이 seq를 가짐). 그래서 `(workspace_id, epoch)`가 캐시 열쇠, seq가 커서다. 지금은 다른 워크스페이스의 캐시인지 알 길이 없고 `from_seq > head` 오류뿐이다(`server.rs:618-626`).

- **`server.hello`** [지금, 결정 MD7]: 모든 연결의 첫 호출. 요청 `{protocol: 2, client{kind: desktop|mobile|cli, app_version, device_label}, resume?{workspace_id, epoch, last_seq}}`, 응답 `{protocol, min_client_protocol, server_version, workspace_id, workspace_label, epoch, head_seq, resume_ok, capabilities[], device?{id, name, scopes}, limits{max_frame, tail_max}}`. `server.info`는 CLI용으로 남기되 비`admin`에게서 절대 경로를 뺀다. **충돌 해결**: 이름은 `session.hello`가 아니라 `server.hello`(`대상.동사` 관례, `questions.md` Q3).
- **head 경합 수정** [지금]: `cards.list`·`card.get`·`instances.list`가 행을 읽은 **뒤** `sh.head`를 읽는다(`server.rs:1010-1033`의 마지막 줄, 1035-1054, 720-727). 사이에 들어온 이벤트를 그 head부터 구독하는 클라이언트가 놓친다. 행 조회와 `MAX(seq)`를 한 읽기 트랜잭션에서 하고, 메모리 상태(`instances.list`)는 head를 먼저 읽는다. 최악이 "이벤트 두 번 적용"이 되므로 리듀서는 seq로 멱등해야 한다.
- **종류 필터·정확한 주제·프로필** [지금]: 지금 일치는 `topic = base OR topic GLOB base/*`뿐이다(`crates/jc-core/src/topic.rs:56-80`). 그래서 `project/p` 오케스트레이터 대화가 모든 카드와 접수함 이벤트를 끌고 온다. `events.subscribe`·`events.tail`에 `{topics:[{t, mode: prefix|exact}], kinds?, profile?, slim?}`을 더한다. `subscription()`(`server.rs:1208-1263`) SQL에 `AND kind IN (…)`을 붙이고 색인 `events(kind, seq)`를 더한다. 프로필은 `jc-proto`에 둔다: `chat` = `CHAT_KINDS`, `attention` = 7절 분류 + `card.status_changed`·`card.stage_changed`·`instance.started|exited|failed`·`permission.resolved`·`device.*`, `board` = `attention` + `card.*`·`intake.*`.
- **`sync.state`** [지금]: 압축된 "나를 기다리는 것" 스냅샷. 데스크톱의 200개 창(`board.rs:386-410`, `view_model.rs:133-201`)과 CLI의 500개 훑기(`main.rs:690-704`)를 대신한다.
  ```json
  {"workspace_id":…, "epoch":…, "head_seq":…,
   "projects":[{"slug","name","cards"}],
   "cards":[{"path","title","project","stage","status","updated_seq","last_preview":{"seq","kind","text≤200"}}],
   "instances":[{"id","role","card","bot","agent","state","turns","last_report≤200"}],
   "inbox":[{"seq","class","project","card","instance","bot","created_ts","deadline_ts","summary","options","tool","input_preview"}],
   "intake":{"new":n}, "attention_count":n}
  ```
  `inbox.list {project?}`는 이 중 `inbox`만 준다. 열린 권한 = `permission.requested{mode:"ask_human"}` 중 같은 `request_seq`의 `permission.resolved`가 없는 것. 열린 질문 = `reply_to` 답이나 `inbox.dismiss`가 없는 것. 쓰기 스레드가 유지하는 작은 색인 표로 두고 일지에서 다시 만든다.
- **`sync.changes {since_seq, profile, limit≤500}`** → `{events[], next_seq, more, resync_required?}`: 당겨 받는 페이지 따라잡기. 클라이언트가 속도를 정한다.
- **오래된 `from_seq`**: 구독 시작점이 맞는 행 2000개(설정값)보다 뒤처지면 재생 대신 `{resync_required: true}`를 준다. 지금 재생은 512행 페이지로 끝없이 보낸다(`server.rs:1208-1263`). 클라이언트는 `sync.state` 뒤 그 `head_seq`부터 구독한다.
- **이어 붙기 순서**: `server.hello{resume}` → `resume_ok`면 `sync.changes`를 `more=false`까지 → `subscribe(from=next_seq, profile)`. 아니면 `sync.state` → 구독.
- **질문 닫기** [지금]: `inbox.answer {reply_to, text?, option?, op}`. 서버가 지금 클라이언트에 있는 경로 찾기(`ui/mod.rs:1756-1806, 1832-1893`)로 맞는 인스턴스에 보내고 `msg.human {reply_to, text}`를 행위자와 함께 남긴다. `inbox.dismiss {seq}` → `msg.dismissed {reply_to}`. `instance.send`도 `reply_to`를 받는다. 옛 휴리스틱(`view_model.rs:133-183`)은 전환 seq 이전 이벤트에만 쓴다. **충돌 해결**: 공유 코어 제안의 "`instance.send {reply_to}`만"보다 서버가 경로를 정하는 `inbox.answer`를 택한다(휴대폰 셸에 경로 로직이 없게).

### 6.4 응답 크기 한도

- **줄인 투영(slim)** [지금]: `slim: true`를 청한 클라이언트에게 보낼 때만 적용하고 일지는 그대로 둔다. 줄인 본문에는 `"_slim": true`를 붙이고 `events.get {seq}`로 원본을 받는다.

| 이벤트 | 지금 | 줄인 모양 |
|---|---|---|
| `instance.tool_use` | `input` 전체(Write면 파일 전체) | `{tool, path_rel?, cmd_head≤300, bytes, full_seq}` |
| `permission.requested` | `input` 전체(`instances.rs:1366-1373`) | 결정에 필요한 것만: 명령 ≤2KB, 상대 경로, 편집 미리보기 ≤4KB, `truncated` |
| `instance.output` | 텍스트 블록 전체 | ≤4KB + `truncated` |

  안전한 승인에 필요한 칸은 늘 넣고 "전체 보기"를 준다. 미리보기가 잘렸으면 잠금 화면 허용을 숨긴다(7절).
- **프레임 한도**: 메시지당 256KB. 넘는 결과는 페이지로 나눈다. tungstenite에 permessage-deflate가 없으므로 압축은 하지 않고 필터와 줄인 투영으로 줄인다.
- `cards.list {project?, since_seq?, limit, cursor}`: 카드 표(`index.rs:37-53`)에 `updated_seq`를 더해 바뀐 카드만. `last`(마지막 대화 본문 전체, `server.rs:1022-1029`)를 `last_preview`(≤200자)로.
- `card.get {card, if_hash?}` → 해시가 `indexed.file_hash`와 같으면 `{not_modified: true}`.
- `resolve_card`는 정확한 경로가 맞아도 멈추지 않고 나머지 모든 카드의 `task.md`를 읽어 ULID와 견준다(`server.rs:974-1003`). 정확한 경로·폴더 이름이 맞으면 바로 돌려주게 고치고, 원격 클라이언트는 정확한 카드 경로를 쓴다.
- `intake.list {project?, state?, limit, before?}`, 본문 대신 `body_preview`(지금 전부, `crates/jc-server/src/intake.rs:151-194`).
- `events.tail`은 이미 `before_seq`와 1000 상한으로 페이지한다(`server.rs:916-963`). `kinds`와 `slim`만 더한다.

### 6.5 행위자(actor)

지금 `Event`에 행위자가 없고(`event.rs:6-13`), 있으면 본문 안 객체 `{role, instance, card}`다(`crates/jc-mcp/src/tools.rs:290-294`). `msg.human`은 `from: "human"`이고 클라이언트가 보내지 않는다(`server.rs:1329-1338`).

- [결정 MD8] `Event`에 선택 칸 `actor: String`을 최상위로 더한다(없으면 직렬화하지 않아 옛 줄이 그대로 읽힘). **서버가 찍고, 호출자는 주장하지 못한다.**
  - Unix 소켓 클라이언트 `human:local@<호스트>`, 짝지은 기기 `human:<device_id>`, MCP 호출 `instance:<id>`(로컬 Unix 소켓이라 도구 맥락의 인스턴스 id를 믿음), 정책 `system:policy`, 시간 초과 `system:timeout`, 서버 재시작 `system:restart`, 배경 고리 `system:<고리>`.
  - 본문의 `actor` 객체는 호환을 위해 둔다.
  - **충돌 해결**: 공유 코어 제안은 본문에 문자열 `actor`를 두고 객체를 `actor_detail`로 옮기자고 했다. 같은 키의 타입이 바뀌어 옛 줄과 MCP 도구를 함께 고쳐야 하므로, 키가 겹치지 않는 최상위 칸을 택한다.
- 찍을 곳: `msg.human`, `card.status_changed`·`card.stage_changed`(지금 `source:"rpc"`뿐, `server.rs:1130, 1177`), `card.created`·`card.added`(`server.rs:1555-1566`), `project.created`, `permission.resolved`(`instances.rs:1413-1420`), `intake.triaged`·`closed`·답장(`intake.rs:261-359`).
- **버그** [지금]: 시간 초과된 권한이 `"source":"human"`으로 남는다(`instances.rs:1409-1420`, 시간 초과 갈래가 같은 `emit`으로 떨어짐). `source:"timeout"`으로 고친다. 휴대폰이 "아무도 답하지 않아 거부됨"을 보이려면 필요하다.
- 비`admin`의 `instance.send`에서 `from` 인자를 무시한다.

> **반영(2026-12-10)**: `Event`·`NewEvent`에 `actor`(없으면 직렬화하지 않음). 요청을 처리하는 태스크에 태스크 지역 값으로 주체를 두고(`access::spawn_as`), 이벤트를 쓰기 스레드로 넘기기 직전에 붙인다. Unix 소켓은 `human:local`, TCP는 `human:remote`(기기가 생기면 `human:<device_id>`), MCP 다리는 요청마다 `_actor: "instance:<id>"`를 보내고 Unix 소켓에서만 받아들인다. `permission.resolved`는 답한 사람의 주체, 정책은 `system:policy`, 시간 초과 `system:timeout`, 재시작 `system:restart`. 그 밖에 주체가 없는 이벤트는 쓰기 스레드가 본문의 `instance`로 `instance:<id>`, 없으면 `system`을 붙인다. 시험은 `protocol.rs::actor_is_stamped_by_server`.

### 6.6 명령 멱등성과 나머지

휴대폰은 응답을 못 받으면 다시 보낸다. 지금 바꾸는 RPC 중 다시 보내도 안전한 것이 없다.

- **`op`(클라이언트가 만든 UUIDv7)** [지금, 결정 MD9]: 바꾸는 모든 RPC에. 처음 실행 때 `ops`(state.sqlite, 7일 보관)에 결과를 쓰고 만든 이벤트 본문에 `op`를 찍는다. 같은 `op`가 다시 오면 저장한 결과 + `"replayed": true`. 가장 중요한 것은 `instance.send`(`server.rs:1316-1343`): 중복 프롬프트는 에이전트 턴 하나를 통째로 쓴다. `intake.reply`는 외부(Slack 등)로 나가므로 필수.
- **`permission.resolve`는 먼저 쓴 쪽이 이김** [결정 MD10]: 지금 두 번째 호출은 "no pending permission"으로 실패한다(`instances.rs:437-443`). `request_seq`로 `permission.resolved`를 찾아, 같은 결정이면 `{already: true, actor}`, 다른 결정이면 `REFUSED reason:"already_resolved"` + 이긴 쪽 행위자, 만료면 `REFUSED reason:"expired"`. berth 선례 "권한 요청을 먼저 답한 클라이언트가 처리"(`candidates.md:129`)와 같다 [라운드 C8].
- **비교 후 바꾸기(CAS)** [지금]: `card.advance {card, to?, expect_stage}`(`server.rs:1137-1181`), `card.set_status {card, status, expect_status?}`(`server.rs:1102-1134`). 다시 보낸 "다음 단계"가 두 번 넘기지 못한다. 어긋나면 `REFUSED reason:"stale"` + 지금 상태.
- **열린 권한을 오래 남기지 않기** [지금]: 대기 맵은 메모리에만 있다(`instances.rs:187, 300-308`). 서버가 시작할 때 답 없는 `ask_human` 요청마다 `permission.resolved {decision:"deny", source:"server_restart"}`를 남긴다. `permission.requested`와 `card.blocked_on_permission`(`instances.rs:1366-1403`)에 `deadline_ts`를 더한다. **충돌 해결**: 새 종류 `permission.expired` 대신 기존 `permission.resolved`에 `source` 값(`human | policy | timeout | server_restart`)을 늘린다. 지금 닫힘을 읽는 모든 곳(데스크톱 접기, `wake_loop`)이 그대로 동작한다.
- **`card.diff {card, file?, context=3, max_bytes=64K}`** [지금]: `collect_diff`/`git`(`view_model.rs:831-902`, 호출 `ui/mod.rs:721-729`)을 서버로 옮긴다. `file`이 없으면 `{files:[{repo, path, status, adds, dels}], base, head}`, 있으면 페이지된 덩어리(hunk). `diff_lines`·`diff_stat`은 그리기용으로 코어에 남는다. 원격 Mac 클라이언트도 지금 이것 때문에 깨진다.
- 레포 고르기: `project.add`는 `admin`이므로 휴대폰에서 안 한다. 원격 데스크톱용으로 설정한 뿌리 아래만 보이는 `fs.list_repos {root?}`를 원격 데스크톱 단계에 더한다.

## 7. 알림

### 상황별 수단

| 상황 | 수단 |
|---|---|
| 앱이 앞에 있음 | 살아 있는 소켓. 코어 `notice()` → 앱 안 배너 + 배지. 화면에 이미 보이는 것은 OS 알림을 띄우지 않음 |
| 앱이 뒤에 있거나 죽음 | **서버가 보내는 푸시뿐** |
| Mac을 쓰고 있음 | 존재 억제: 사용자 클라이언트 중 하나가 60초 안에 앞에 있었으면 중요하지 않은 푸시를 미룸. 권한은 받는 기기 자신이 앞에 있지 않으면 바로 보냄 |

- iOS 제약: 일시 중지된 앱은 네트워크를 못 쓰고 TCP·WebSocket을 살려 둘 일반적인 방법이 없다(Apple DTS 포럼). 무음(background) 푸시는 시간당 1~2회 정도로 조절되고 보장되지 않는다. VoIP 푸시는 실제 통화 전용이다. 그래서 정확성에 무음 푸시를 쓰지 않고, 보이는 알림 푸시를 쓴다.
- Android 제약: Doze가 네트워크를 끊고, Android 15 대상 앱의 dataSync 전경 서비스는 24시간에 6시간 상한이다. 상시 소켓 서비스 대신 푸시 + 앱 열 때 재연결.
- 지금 데스크톱 알림은 클라이언트가 소켓에서 직접 감지해 osascript/notify-send를 부른다(`ui/mod.rs:523-542, 1581-1622`). 서버 쪽 알림은 없다.

### 서버 쪽 발송기 [결정 MD11]

- 새 모듈 `crates/jc-server/src/notify.rs`. 모양은 `Manager::wake_loop`(`instances.rs:682-814`, `is_wake_kind` 799)을 본뜨되, `subscription()`처럼 `sh.head` 감시를 따르고 커서를 `state.sqlite cursors`에 **저장**한다(`wake_loop`의 커서는 메모리이고, 처음 본 오케스트레이터는 그때 읽은 행의 마지막 seq에서 시작한다, `instances.rs:718-724`). seq로 중복을 막아 재시작해도 다시 보내지 않는다.
- **`wake_loop` 버그** [지금]: 쿼리가 매번 `seq > 0 … LIMIT 500`이다(`instances.rs:694-698`, `let from = 0i64`). 일지가 500줄을 넘으면 앞 500줄만 읽어 새 이벤트로 오케스트레이터를 깨우지 못한다. 발송기는 이 쿼리를 본뜨지 말고 커서부터 읽는다. `wake_loop`도 같이 고친다.
- **공유 분류기** `jc_proto::attention::classify(kind, body) -> Option<Class>`: `permission`(마감 있음), `question`, `escalation`, `human_procedure`, `review`(`msg.report_done`), `error`(`msg.error`, `instance.failed`, `turn_error`), `done`, `intake`. 푸시 발송기, `sync.state`, 데스크톱 알림이 같은 분류기를 써서 "나를 기다리는 것"이 어디서나 같다.
- 권한 푸시의 정확한 걸이 지점은 `decide_permission_task`의 `ask_human` 갈래(`instances.rs:1393-1408`). 묶지 않고 바로 보낸다. 마감 5분 전에 한 번 더(iOS `interruption-level: time-sensitive`).
- 기본값(`questions.md:354`): 질문·막힘(권한)·사람 절차 켬, 오류·보고·예산 끔. 여기에 "리뷰 준비됨"(`msg.report_done`)을 켬으로 더한다.
- 설정: `notify.prefs.get/set {device_id?, matrix: project × class}`. 지금 클라이언트 쪽 `notify_inbox`/`notify_done`(`ui/mod.rs:339-341, 1411-1412`, 저장은 `ui/prefs.rs`의 키-값 파일)을 대신한다.
- 접기·교체: 알림 id = `request_seq` 또는 질문 seq. 다른 곳에서 처리되면 같은 id로 "Mac에서 허용됨"을 보내 지우고 배지를 새 개수로. 배지는 데스크톱 창 제목 개수(`ui/mod.rs:2593-2602`)를 대신한다.
- 속도 제한: 카드 × 종류당 30초에 1회, 조용한 시간.
- 내용 수준 [라운드 C5]: 기본은 `{ws, seq, class, card, n}` + 짧은 일반 문구("권한 요청: Bash · <카드 제목>"). 도구 입력·메시지 본문은 넣지 않는다. 내용 없음(`{seq}`만) 선택지를 두고, iOS 알림 서비스 확장이 VPN이 살아 있으면 tailnet으로 자세한 내용을 가져온다.
- 행동 알림: iOS 범주 "permission"(거부, 허용은 `.authenticationRequired`, 열기), Android 알림 행동 + 짧은 작업. 짧은 배경 실행 시간 안에 `permission.resolve {op}`를 tailnet으로 부른다. VPN이 없으면 실패하고 앱을 연다(S16이 잰다) [라운드 C6].

### 중계 방식 후보

| | (가) 서버가 직접 (추천) | (나) 중계 서버 | (다) ntfy 임시 다리 |
|---|---|---|---|
| 모양 | jadecode 서버가 APNs(사용자의 `.p8`, 토큰 인증, HTTP/2), FCM HTTP v1(사용자의 Firebase 서비스 계정), UnifiedPush 끝점(ntfy 등)에 직접 보냄 | 공개 스토어 앱 하나를 여러 서버가 공유할 때 중간 서버가 키를 가짐(Happy의 Cloudflare Worker, Mastodon webpush-apn-relay) | 사용자가 ntfy 앱에서 jadecode가 보인 주제를 구독. 우리 앱 없이 알림만 |
| 조건 | 사용자가 직접 빌드·서명한 개인 앱. iOS는 유료 Apple Developer Program 필요(무료 Personal Team은 푸시 불가) | 공개 배포 | 앱 전에 바로 |
| 바깥 당사자 | Apple / Google(FCM일 때)뿐. UnifiedPush는 Google 없음 | 중계 운영자 | ntfy 서버 |
| 할 수 있는 것 | 행동 알림, 교체, 배지 | 같음 | 알림만, 승인은 Mac에서. iOS에서 자체 호스팅 ntfy는 즉시 알림에 ntfy.sh 상류 중계(`upstream-base-url`)가 필요한 것으로 안다 [확인 필요: 이번 조회에서 docs.ntfy.sh 접속 실패] |

- 비밀(`.p8`, 서비스 계정 키)은 `state.sqlite` 또는 옆의 0600 파일에 두고 이벤트 일지에는 절대 넣지 않는다.
- 공개 스토어 배포(중계 필요)는 범위 밖이다 [라운드 C10]. (다)는 사용자가 원할 때만 [라운드 C9].
- 나중: Live Activity("일하는 중 2 · 기다림 1", `apns-push-type: liveactivity`, SwiftUI/WidgetKit 전용).

## 8. 단계 계획

| 단계 | 내용 | 크기 | 산출물 | 완료 기준 |
|---|---|---|---|---|
| **M0a 데스크톱 정합성·보안 (지금)** | 6.2 보안 구멍, `ConnCtx`·Origin 거부·범위 틀(Unix는 전부), 멀티 바인드, head 경합, 두 줄 큐, ping, `events.unsubscribe`, `server.hello`·`workspace_id`·`epoch`, 종류 필터·정확 주제·프로필, 줄인 투영 + `events.get`, `inbox.list`·`sync.state`·`sync.changes`, `inbox.answer`·`reply_to`, 시간 초과 `source` 수정·재시작 닫기·`deadline_ts`, `state.sqlite`(`ops`·`cursors` 표), `op`·CAS, 행위자 찍기(로컬), `card.diff`, `wake_loop` 쿼리·`resolve_card` 수정 | M~L(약 2주) | 데스크톱 릴리스 | TCP 바인드에서도 에이전트가 돎. 201번째 이전 권한이 받은 일에 보임. 같은 `op` 두 번에 턴 하나. 색인 재생성 뒤에도 `state.sqlite`·`workspace_id` 그대로. S17 통과 |
| **M0b 코어 분리 (지금)** | `jc-proto`, `jc-client-core`, `embed` 기능, 다중화 연결 하나, 전송 열거형(Unix \| TCP+토큰), 재연결 대기, 캐시, 보낼 칸, CI 대상 검사. 데스크톱이 `card.diff`·`sync.state`·이어 받기로 바꿈 | M | 데스크톱 릴리스(소켓 하나) | `cargo check`가 `aarch64-apple-ios`·`aarch64-linux-android`에서 통과, `cargo tree`에 `rusqlite`·`jc-server` 없음. 기존 헤드리스 테스트(`board.rs:1048-1253`, `view_model.rs` 1454~) 통과 |
| **M1 원격 데스크톱** | S10 먼저. tailnet 리스너, whois, `state.sqlite`의 `devices`·`pairings` 표, `pairing.*`·`devices.*`, 토큰-노드 묶기, 범위 강제, 원격 켜면 LaunchAgent/systemd, Mac 설정 「기기」(QR), GPUI "다른 서버에 연결", `fs.list_repos`, 상대 경로 | M | 노트북 → Mac mini/Linux 서버를 tailnet으로 쓰기(문서상 "Linux 서버" 단계를 포함) | 두 번째 Mac이 짝지어 붙음. tailnet 밖·LAN IP에서 거절. 해지하면 연결이 4401로 닫힘. 다른 노드에서 같은 토큰 거절 |
| (M1.5 ntfy 다리, 선택) | 발송기 + UnifiedPush/ntfy 제공자만. 앱 없이 알림 | S | 알림만 | [라운드 C9]에서 "예"일 때 |
| **M2 첫 휴대폰 앱 (앞 화면)** | S12 먼저. `jc-mobile-ffi`, 셸(3절 화면), 캐시·보낼 칸, 앞 화면 배너 | L(코어 연결 며칠 + 셸 약 2주) | TestFlight 또는 사이드로드 APK | S12 기준 + 3절 흐름 2·3·4·5가 실기기에서 됨 |
| **M3 푸시** | S16 먼저. `notify.rs`, 공유 분류기, 서버 설정, 존재 억제, APNs 또는 FCM/UnifiedPush, 행동 알림, 교체, 마감 재알림, 배지. 데스크톱 알림도 공유 분류기로 | M | **M2 + M3 = 첫 모바일 릴리스**(매일 쓰는 판) | 흐름 1이 S16 기준으로 됨 |
| **M4 넓히기** | 다른 OS 휴대폰(코어·FFI 그대로), 파일별 diff, 접수함 분류·답장, 휴대폰에서 기기 목록, 태블릿 분할 레이아웃 | 각 M | 점진 | |
| M5 나중 | 휴대폰 터미널(일회용 티켓 WebSocket, `questions.md:70`), Live Activity·위젯, 내장 tsnet/libtailscale, GPUI 모바일·nsh 재평가 | | | 4절 재평가 조건 |

> **반영(2026-12-10, M2 첫걸음: nsh 휴대폰 앱)**: 휴대폰도 데스크톱과 같은 nsh 화면 코드(`crates/jc-app`)를 쓴다. 아래는 이 환경에서 시험으로 확인한 것과 확인하지 못한 것을 나눠 적는다.
>
> - 휴대폰 루트 `jc_app::mobile::root()`(`crates/jc-app/src/mobile.rs`): 앱 id `dev.jadewisemann.jadecode`, 받는 링크 스킴 `jadecode`, 어두운 모양. 단계는 짝짓기 → 붙는 중 → 셸이고, 저장한 짝으로 붙지 못하면 "다시 시도"·"짝 끊기" 화면을 보인다.
> - 짝짓기: `jadecode pair`의 QR을 카메라로 찍으면 `jadecode://pair` 링크로 앱이 열리고(`next_url_scheme_open`) 곧장 `jc_client_core::pair::pair`를 부른다. 주소를 붙여 넣어도 된다. 결과(서버 주소·기기 토큰)는 nsh 앱 데이터 폴더의 `paired.json`(unix 0600)에 두고 다음 실행부터 곧장 붙는다. 설정의 "짝 끊기"가 파일을 지운다(서버 쪽 기기는 `jadecode devices revoke`).
> - 좁은 화면 셸(`shell.rs`): 600pt 미만이면 사이드바 대신 위 막대(메뉴·화면 이름·프로젝트·찾기·새 일), 아래 탭(오케스트레이터·확인 요청·보드·설정, 배지), 왼쪽 서랍(사이드바 그대로)을 쓴다. 카드 패널은 보드를 통째로 덮는다. 안전 영역만큼 띄우고, 화면 키보드가 뜨면 탭을 숨기고 키보드 높이만큼 비운다(Android `adjustNothing`).
> - 원격 연결은 `act` 범위라 관리자 전용 화면(연결 설정, 프로젝트 추가, 지금 동기화)이 숨는다(앞 반영).
> - Android 묶음: `crates/jc-android`(cdylib `libjadecode.so`, `nsh_android::main!(jc_app::mobile::root())`), `tools/android-lib.sh`(NDK로 빌드해 `android/build/jniLibs/arm64-v8a/libnsh.so`로 두고, Cargo.lock과 같은 판의 nsh Java 소스를 복사), `android/`(Gradle, AGP 8.7.3, compileSdk 35, minSdk 26, arm64, `com.longbridge.nsh.AppActivity` + `com.longbridge.nsh.RUST` 메타데이터, `jadecode://pair` 링크, INTERNET, tailnet 위 `ws://`라 평문 허용). CI `.github/workflows/android.yml`이 디버그 APK를 아티팩트로 올린다. nsh 라이브러리 이름이 이미 `nsh`라서 우리 cdylib 이름을 `jadecode`로 두고 APK에 넣을 때 `libnsh.so`로 바꾼다.
> - 데스크톱에서 휴대폰 흐름 보기: `jadecode-app --phone`이 390x844 창에 휴대폰 루트를 띄운다(Linux). 스크린샷 `docs/screenshots/phone/`.
> - 시험: `crates/jc-app/tests/phone.rs`(좁은 셸·서랍·카드 패널, 확인 요청 배지, 키보드, 실제 서버와 짝짓기 → 다시 열어 곧장 붙기 → 짝 끊기, 카메라 링크로 짝짓기, 닿지 않는 서버). `mobile.rs` 단위 시험(저장 왕복, 0600).
> - 이 환경에서 확인한 것: `aarch64-linux-android`로 `jc-app`·`jc-android` clippy 통과(C 의존성은 호스트 clang으로 대신 컴파일, 링크는 안 함). 이 환경은 Android SDK·NDK를 받을 수 없어서(dl.google.com 차단) 빌드와 실행은 CI 결과로 본다.
> - CI에서 확인한 것: `apk` 작업이 NDK 링크(`libnsh.so` 22MB, 의존은 liblog·libandroid·libdl·libm·libc뿐)와 Gradle 조립(23MB 디버그 APK)을 통과한다. `emulator` 작업은 x86_64 APK(`ABIS=x86_64 tools/android-lib.sh`, `gradle assembleDebug -Pabis=x86_64`)를 API 34 에뮬레이터에 깔고 `tools/android-smoke.sh`를 돌린다. 러너에 서버를 띄우고(`--host 0.0.0.0 --no-tailscale`), 앱을 열고, `jadecode pair --host 10.0.2.2`가 준 `jadecode://pair` 링크를 VIEW 인텐트로 보내고(카메라가 QR을 읽은 것과 같은 길), 접근성 트리(`uiautomator dump`)에서 "보드" 탭을 찾아 누른다. 첫 실행(4007898)에서 앱이 콜드 스타트 2.6초로 떴고, 링크로 짝지어 서버 기기 목록에 `Android 휴대폰 · android · read,act · active`가 생겼고, 보드 탭을 찾아 눌렀다. 단계마다 찍은 스크린샷은 `docs/screenshots/android/`에 CI가 커밋한다(상태 표시줄은 데모 모드로 고정).
> - 토큰 보관: Android에서는 기기 토큰을 Keystore의 AES-256-GCM 키(`android/app/src/main/java/dev/jadewisemann/jadecode/Vault.java`, 별칭 `jadecode-device-token`)로 봉인해 `paired.json`에 `token_sealed`(16진수, `IV || 암호문+태그`)로만 쓴다. 키는 Keystore 밖으로 나오지 않으므로 파일만 빼 가서는 토큰을 쓸 수 없다. 엔진·tokio 스레드에서는 `FindClass`가 앱 클래스를 찾지 못하므로, `jc-android`가 `Native.runRust`를 직접 정의해 Java 스레드에서 클래스를 한 번 잡아 두고 `jc_app::mobile::set_vault`로 넘긴다. 봉인이 실패하면 예전처럼 그대로 쓰고(짝짓기가 저장소 고장으로 막히지 않게), 봉인 전에 쓴 파일이나 그렇게 쓴 파일은 다음에 붙는 데 성공한 뒤 봉인해 다시 쓴다. 여는 쪽은 둘을 가른다: 다시는 열 수 없는 값(키가 없거나 바뀜, `AEADBadTagException`·`InvalidKeyException`, 값이 깨짐)은 `Vault.open`이 null을 주고 짝짓기 화면으로 돌아간다. 저장소가 잠깐 답하지 않는 고장(`KeyStoreException`·`ProviderException` 등)은 예외로 와서 파일을 두고 "붙지 못함" 화면(다시 시도·짝 끊기)을 보인다. 그 자리에서 다시 짝지으면 서버에 쓰지 않는 기기 기록이 남기 때문이다. 데스크톱 `--phone`은 봉인 없이 쓴다. 시험은 `mobile.rs::sealed_token_stays_off_disk`(가짜 봉인)와 에뮬레이터 스모크(`run-as`로 파일에 `jcd_`가 없음을 보고, 앱을 강제 종료 후 다시 열어 봉인한 토큰으로 셸이 뜨는지 본다).
> - 앱 아이콘: `packaging/linux/jadecode.svg`와 같은 모양의 적응형 아이콘(벡터, 테마 아이콘용 단색 포함).
> - 보드 터치: 휴대폰 폭에서는 타일을 끌지 않는다(`pan_enabled`). 손가락으로 밀면 보드가 옆으로 넘어가야 하고, 놓을 열은 대개 화면 밖에 있기 때문이다. 대신 카드 패널의 단계 경로에서 지금 단계가 아닌 칸을 누르면 그 단계로 옮긴다(`MoveStage`, 접근성 이름 "구현 단계로 옮기기"). 같은 길을 데스크톱 키보드에서도 쓴다. 들어온 일은 패널의 "바로 카드로"·"오케스트레이터에게 맡기기"로 옮긴다. 보드 머리줄 단추는 휴대폰 폭에서 "기다림 N"과 "+"로 줄인다(에뮬레이터 스크린샷에서 오른쪽이 잘린 것을 보고 고쳤다). 시험은 `board.rs::phone_width_scrolls_instead_of_dragging`, `card.rs::stage_path_moves_the_card`, `phone.rs::narrow_window_uses_tabs_and_a_drawer`.
> - 릴리스 APK: 태그를 밀면 `release.yml`의 `android-arm64` 작업이 arm64 APK를 만들어 릴리스에 붙인다(versionCode는 태그 `MA.MI.PA`에서 `MA*10000+MI*100+PA`). 저장소 비밀 `ANDROID_KEYSTORE_BASE64`·`ANDROID_KEYSTORE_PASSWORD`·`ANDROID_KEY_ALIAS`·`ANDROID_KEY_PASSWORD`가 있으면 그 키로 서명하고, 없으면 디버그 키로 서명해 이름에 `-debugkey`를 붙인다(경고를 남긴다). `android.yml`의 `apk` 작업도 `assembleRelease`를 조립해 본다.
> - iOS 묶음: `crates/jc-ios`(실행 파일 `jadecode-ios`, `nsh_platform_ios::run_app`으로 `jc_app::mobile::root()`를 띄운다)와 `ios/Info.plist`(번들 id `dev.jadewisemann.jadecode`, iOS 15+, 장면 생명 주기, `jadecode` 링크 스킴, 어두운 모양, 로컬 네트워크 사용 설명). Xcode 프로젝트는 두지 않는다. 장면 설정은 nsh의 앱 대리자가 코드로 주므로 `tools/ios-app.sh [sim|device]`가 실행 파일과 Info.plist로 `jadecode.app`을 만들고 서명한다(시뮬레이터는 임시 서명, 실기기는 `IOS_SIGN_IDENTITY`·`IOS_PROFILE`). 기기 토큰은 Keychain의 일반 암호 항목(`AfterFirstUnlockThisDeviceOnly`, 이 기기에만, 백업으로 옮겨지지 않음)에 두고 `paired.json`에는 그 항목을 가리키는 표시만 쓴다. 항목이 없으면 짝짓기로 돌아가고, 잠긴 기기처럼 잠깐 읽지 못하면 "붙지 못함" 화면을 보인다(Android와 같은 나눔). 시뮬레이터는 권한을 코드 서명이 아니라 실행 파일의 `__TEXT,__entitlements` 섹션에서 읽으므로(Xcode가 "모사 권한"으로 넣는 것), `crates/jc-ios/build.rs`가 시뮬레이터 빌드에만 `ios/simulator.xcent`(`application-identifier`·`keychain-access-groups` = `FAKETEAMID.dev.jadewisemann.jadecode`)를 그 섹션에 링크한다(macOS에서는 DER 사본 `__ents_der`도). 없으면 Keychain이 -34018을 돌려주고, 권한을 임시 서명에 넣으면 시뮬레이터가 앱을 띄우지 않는다. 스모크 시험은 토큰이 Keychain에 들어가지 않으면 실패한다. "짝 끊기"는 `paired.json`과 함께 Keychain 항목도 지운다(`Vault::forget`. Android는 Keystore 키를 남겨 다음 짝에 다시 쓴다). 앱의 경고·오류는 nsh의 통합 로그 로거로 번들 id 아래에 남는다(`log show`, Console). CI `.github/workflows/ios.yml`(macos-15)이 실기기 타깃을 검사하고, 시뮬레이터 .app을 만들어 `tools/ios-smoke.sh`로 깔고, 러너의 서버와 짝지은 뒤 앱을 다시 열어 본다(`simctl openurl`은 사용자 정의 스킴에 "열겠습니까?" 창을 띄우고 멈추므로, 시뮬레이터 빌드만 읽는 `SIMCTL_CHILD_JADECODE_LINK`로 링크를 실행 때 넘긴다. 링크를 받은 뒤의 길은 QR을 찍었을 때와 같다)(스크린샷은 `docs/screenshots/ios/`). 이 환경에서는 Apple SDK가 없어서 C 의존성을 호스트 clang 대역으로 컴파일해 `aarch64-apple-ios-sim` clippy만 확인했다. 앱 아이콘(에셋 카탈로그)과 TestFlight 배포는 아직 없다.
> - 남은 일: 릴리스 서명 키를 만들어 비밀에 넣기(사람이 할 일), 실기기에서 손으로 써 보기, iOS 앱 아이콘과 TestFlight(Apple 개발자 계정이 필요하다).

- **충돌 해결**(푸시 시점): 동반 앱 제안은 앱 전 ntfy 다리, 공유 코어·서버 우선 제안은 앱 뒤 푸시였다. 만드는 순서는 앱(M2) → 푸시(M3)로 두되, 사용자가 매일 쓰는 첫 릴리스는 둘을 묶는다. 앱 전 다리는 선택으로 둔다.
- **충돌 해결**(M0 범위): 서버 우선 제안의 큰 P0를 정합성·보안(M0a)과 코어 분리(M0b)로 나눠 따로 내보낼 수 있게 한다.

### 지금 데스크톱 코드에서 바로 지킬 규칙 [결정 MD12]

1. 데스크톱 크레이트 밖에서 새 `std::process::Command`, `std::fs`(서버 머신 파일), `$HOME`을 쓰지 않는다. 서버 머신 파일이 필요하면 RPC로 만든다.
2. 클라이언트에서 서버 상태를 "최근 N개 이벤트 훑기"로 추정하지 않는다(`board.rs:386-410` 같은 것). 서버에 묻는다.
3. 새 화면의 로직은 코어(`vm`)에 테스트와 함께 두고 GPUI 파일은 그리기만 한다.
4. 새 목록 RPC는 `limit`/`cursor`를 받고 큰 본문은 `slim`/`max_body`를 따른다.
5. 바꾸는 새 RPC는 `op`를, 상태를 바꾸는 RPC는 `expect_*`를 받는다.
6. 새 이벤트는 서버가 `actor`를 찍는다. 사람의 답 경로는 `reply_to`를 가진다.
7. 사람이 보는 문자열은 코어의 `strings`에 둔다.
8. 0600이 아닌 리스너를 여는 변경은 6.2 보안 표가 끝난 뒤에만 들어간다.

## 9. 스파이크

| 스파이크 | 가설 | 통과 기준 | 예상 시간 | 언제 |
|---|---|---|---|---|
| **S10 Tailscale 원격 리스너(갱신)** | H1 서버 프로세스가 whois로 휴대폰 노드의 로그인·노드 안정 id를 얻는다: macOS App Store판, 독립판, Linux `tailscaled` 각각(LocalAPI 또는 `tailscale whois --json`). H2 실제 휴대폰에서 QR 짝짓기 왕복. H3 LAN IP·tailnet 밖에서 닿지 않음. H4 10분 일시 중지 뒤 앞으로 오면 Wi-Fi·LTE에서 `server.hello`까지 2초, Wi-Fi → 셀룰러 전환 5초 안에 복구. H5 iOS VPN On Demand(`*.ts.net`)가 연결 시도에 터널을 올림. H6 MagicDNS 이름이 셀룰러에서 풀림 | H1·H3 필수, whois 캐시 뒤 50ms 이하. H2 30초 안. H4·H5 실패면 사용자 설정 안내로 문서화 | 4시간(기존 2시간에서 늘림, 실기기 포함) | M1 전 |
| **S12 모바일 코어 빌드** | `jc-client-core` + `jc-mobile-ffi`가 `aarch64-apple-ios`·`aarch64-apple-ios-sim`·`aarch64-linux-android`로 빌드되고, 최소 SwiftUI·Compose 화면이 연결·구독·승인한다. iOS에서 tokio-tungstenite `ws://100.x`가 ATS 예외 없이 됨 | `cargo tree`에 `rusqlite`·`jc-server` 없음. ABI당 추가 크기 10MB 이하(`ui-framework.md` S12 H3은 8MB 이하를 기록만 함). 캐시로 첫 화면 300ms 이하. 필터된 1000개 따라잡기 LTE 1초 이하. 앞 화면 한가할 때 초당 깨움 1회 이하, 뒤에서는 소켓 활동 0. 한국어 IME(Gboard·iOS) 자모 누락 없음, 붙여넣기 됨, 조합 중 Enter는 조합만 확정하고, 보내기 버튼은 조합 중인 글자까지 확정해 보냄(`ui-framework.md` S7 기준 1) | 2일 | M2 전 |
| **S16 푸시 왕복·잠금 화면 승인** | 서버가 APNs(샌드박스 `.p8`)·FCM·UnifiedPush로 직접 보냄. 알림의 허용 행동이 배경에서 `permission.resolve`를 끝냄 | `permission.requested`에서 배너까지 p90 5초 이하(잠금·Doze 포함, 20회). 앱을 죽인 상태 + VPN On Demand에서 행동 성공 10회 중 9회 이상. 같은 알림 id 교체가 iOS·Android에서 지움. 실패는 앱 열기로 깔끔히 넘어감 | 1.5일 | M3 전 |
| **S17 동기화 예산** | `crates/jc-bench`로 바쁜 에이전트 3개 × 8시간을 흉내 냄 | `sync.changes(attention)` 따라잡기 200KB·2초 이하(400kbps, 300ms RTT). 1000개 재생 중 허용 왕복이 1 RTT + 100ms 이하(두 줄 큐 확인) | 1일 | M0a 중 |
| (UI 수단 맞대결) | `ui-framework.md` 7절의 S7 갱신(nsh 실기기, 5일)·S13(SwiftUI·Compose 기준선, 5일)·S14(nsh 업그레이드 관찰)를 따른다. 이 문서에서 따로 두지 않는다 | 그 문서의 기준 | 그 문서 | S12 뒤 |

## 10. 사용자가 정할 질문 (라운드 C)

### 라운드 C 답 (2026-12-10, 사용자)

| 질문 | 답 | 반영 |
|---|---|---|
| C1·U3 첫 OS | **Android** | 첫 휴대폰 앱은 Android. iPhone은 그 뒤. UI 맞대결(S7 갱신·S13)도 Android 실기기에서 먼저 한다 |
| C2·U1 휴대폰 UI 경로 | 1차: 모름. **2차: nsh** | 휴대폰 UI는 nsh(`ui-framework.md`의 D안)로 정한다. S7 갱신은 맞대결이 아니라 Android 실기기 검증으로 바꾸고, S13(네이티브 기준선)은 S7이 한국어 조합·내비게이션 기준에서 실패할 때만 돌린다 |
| C7·U2 휴대폰 범위 | **전부**(칸반 드래그, diff 전체, 터미널 포함). 더해서 서버 머신에서 띄운 개발 서버(브라우저로 보는 화면)를 휴대폰에서 열 수 있으면 좋다. Vercel `portless`처럼 이름 붙은 주소 | 3절 "하지 않는 일"의 칸반·diff·터미널 제외를 거둔다. 개발 서버 미리보기를 새 항목으로 둔다(아래) |
| C3 상시 서버 | 1차: 예. **2차: 워커 없이 앱 하나**(orca, herdr, T3 Code처럼). Linux는 화면 있는 PC용 앱(서버 포함)과 서버용(서버 + CLI)으로 나눈다 | MD4를 바꾼다(6.1 「서버 수명」). LaunchAgent를 쓰지 않는다. 앱이 메뉴 막대·트레이에 남아 서버를 계속 돌린다. 배포물은 Mac 앱, Linux 데스크톱 묶음(`jadecode-client` + `jadecode` + `jadecode-mcp`), Linux 서버 묶음(`jadecode` + `jadecode-mcp` + systemd 유닛, GPU·X11 의존 없음)의 셋이다. 지금 Linux tarball은 이 넷을 한 묶음에 넣는다(`.github/workflows/release.yml:51-52`) |
| C4~C6 푸시 | 1차: 되면 좋다. **2차: 우선 하지 않는다** | M3(푸시)과 S16을 첫 모바일 릴리스에서 뺀다. 첫 모바일 릴리스는 M2만이다. 휴대폰은 앞 화면일 때만 실시간으로 받는다. 나중에 넣을 때 Android 후보는 FCM과 UnifiedPush(ntfy)다 |
| U1 데스크톱 툴킷 | **nsh 전면**("걍 nsh로 하자") | 데스크톱(macOS·Linux)도 nsh로 옮긴다(`ui-framework.md` 7-1절 결정). 휴대폰과 데스크톱이 한 nsh 크레이트 `crates/jc-app`을 쓰므로 4.1의 `jc-mobile-ffi`(UniFFI)와 `apps/ios`·`apps/android` 네이티브 셸은 만들지 않는다. 휴대폰 빌드는 `jc-app`의 Android 대상이다 |
| C11 berth·S10 | 질문 뜻을 물음 | 다시 설명하고 묻는다. 개발 서버 미리보기는 berth의 `berth run`(이름 붙여 노출)과 같은 기능이라, berth는 "참고만"이 아니라 그 기능을 jadecode로 옮기는 쪽으로 다시 추천한다 |

**개발 서버 미리보기** [새, 라운드 C 답에서]

- 목표: 카드의 워크트리에서 에이전트가 띄운 개발 서버를 휴대폰 브라우저에서 이름으로 연다(예: `<카드>-web`). 앱 안이 아니라 시스템 브라우저(Android Chrome)로 열기 때문에 "웹뷰 금지"와 부딪히지 않는다.
- 참고: Vercel `portless`(`portless run next dev` → `http://myapp.localhost:1355`, 워크트리마다 하위 도메인). 단 `.localhost`는 그 머신 안에서만 풀리므로 휴대폰에는 그대로 쓸 수 없다.
- 후보: (가) jc-server가 tailnet 주소의 포트 하나에 역프록시를 열고 이름을 경로나 포트로 나눈다 (나) `tailscale serve`나 Tailscale의 이름 붙은 서비스로 노출 [확인 필요] (다) 머신에서는 portless를 그대로 쓰고 jc-server는 그 프록시만 tailnet에 내놓는다.
- 필요: 개발 서버 등록(`preview.*` RPC 또는 MCP 도구로 에이전트가 신고), 카드 상세의 "미리보기 열기", 범위는 `act`. 스파이크는 S10에 붙인다.
- **반영(후보 가)**: `crates/jc-server/src/preview.rs`.
  - 미리보기마다 서버 주소의 포트를 하나씩 연다(`--preview-base`, 기본 4800부터 64개, `--preview-host`로 주소를 바꾼다). 경로로 나누면 절대 경로 자산과 HMR 웹소켓이 깨지므로 포트로 나눈다. 같은 이름은 다시 등록해도, 서버를 다시 띄워도 같은 포트다(`state.sqlite`의 `previews`).
  - RPC: `preview.list`(read), `preview.register {name, port, card?, project?}`·`preview.remove {name}`·`preview.open {name}`(act). 등록·삭제는 카드 주제에 `preview.registered`·`preview.removed`를 남긴다. `hello.capabilities`에 `preview`.
  - 브라우저 인증: `preview.open`이 2분짜리 1회용 입장권 주소(`/__jc/enter?t=…`)를 준다. 입장하면 미리보기마다 다른 비밀을 `HttpOnly; SameSite=Lax` 쿠키(`jc_pv_<포트>`)로 심고 원래 경로로 보낸다. 쿠키가 없거나 틀리면 401이다. 개발 서버로 넘길 때 `jc_pv_` 쿠키는 모두 빼고 `Host`를 `localhost:<port>`로 바꾼다(Vite `allowedHosts` 통과). 웹소켓 업그레이드도 그대로 잇는다. 기기를 해지하면 모든 비밀을 바꾼다.
  - 에이전트: MCP 도구 `preview {port, name?, card?, remove?}`(이름 기본 `<카드>-web`). 사람: `jadecode preview [add|rm|open]`, `open`은 QR도 찍는다. 클라이언트: `Board::preview_open(name)`이 자기가 붙은 호스트로 주소를 만든다.
  - 앱: 카드 상세에 등록된 미리보기마다 "미리보기 · <이름>" 버튼이 있다. 누르면 `preview.open`으로 입장권을 받아, 앱이 접속한 서버 주소로 바꾼 뒤 브라우저에서 연다. 카드에 `preview.*` 이벤트가 쌓이면 목록을 다시 읽는다. 원격 기기(`act` 이하)에서는 관리자 전용 화면(연결 설정, 프로젝트 추가, 지금 동기화)을 숨긴다.
  - 남은 일: Tailscale `serve`로 HTTPS를 얹는 선택지.

`questions.md` 라운드 B 형식을 따른다. 추천안을 맨 앞에 둔다.

### C1. 모바일 순서: 휴대폰 먼저, 어느 OS부터

- 배경: 기존 문서의 순서는 "Android 프론트 → iPad 프론트"이고 휴대폰은 S10 H2 한 곳에만 나온다(`SPEC.md:171`, `spikes.md:170`). 같은 날 쓴 `ui-framework.md`(5절 6, U3)는 "Android 먼저, iPhone은 스파이크에만 넣고 정식 앱은 뒤에"를 추천한다. 이 문서의 추천과 다르므로 C1과 U3을 한 질문으로 묻는다. 모바일에서 실제 쓰임은 자리를 비웠을 때의 분류(승인·답·찌르기)라 휴대폰 모양이다. 비슷한 제품(Claude Code Remote Control, ChatGPT의 Codex, Happy, T3 Code)도 휴대폰 먼저다.
- **추천안**: 휴대폰 먼저, 사용자가 들고 다니는 OS부터. 정하지 않으면 iPhone(Mac 사용자일 가능성, 같은 앱으로 iPad). iPhone이면 유료 Apple Developer Program이 필요하다(푸시·TestFlight). Android는 계정 없이 사이드로드와 UnifiedPush가 된다. 태블릿은 휴대폰 앱의 넓은 레이아웃으로 나중에.
- 대안: 문서 그대로 Android 태블릿 → iPad.
- 물을 문장: "모바일은 태블릿보다 휴대폰을 먼저 하고, 지금 들고 다니시는 휴대폰 OS부터 만들까요? iPhone이면 Apple 개발자 프로그램(유료)이 필요합니다."

### C2. 모바일 UI 수단

- 배경: A2는 "nsh는 Android 단계에서 재평가"였다(`questions.md:61`). GPUI 모바일은 iOS 실험적·Android 포크뿐, nsh는 5주 동안 v0.4.0에서 v0.9.0까지 마이너 다섯 판이 바뀌었다. 우리 GPUI 입력창은 휴대폰에서 붙여넣기·줄바꿈이 안 된다(4절).
- 이 질문은 `ui-framework.md` U1과 같은 질문이다. 사용자에게는 U1 하나로 묻는다.
- **추천안**(U1과 같음): Mac은 GPUI 그대로, 휴대폰은 SwiftUI(iOS)·Compose(Android)를 같은 Rust 코어(UniFFI) 위에 두는 것을 기본값으로 한다. nsh는 `ui-framework.md`의 S7 갱신·S13 맞대결과 S14 관찰을 모두 넘으면 채택한다. 웹뷰는 어디에도 없다.
- 대안: GPUI 모바일이나 nsh가 익을 때까지 기다린다(첫 모바일이 늦어짐). 그 밖의 대안은 U1에 있다.
- 물을 문장: U1의 문장을 쓴다("Mac은 지금 GPUI를 그대로 두고, 휴대폰은 SwiftUI·Compose 네이티브를 기본으로 하되 nsh를 실기기 맞대결로 시험해 이기면 nsh로 가는 방향으로 할까요? 아니면 nsh를 바로 휴대폰 경로로 정할까요?").

### C3. 서버를 늘 켜 둘지

- 배경: 지금 앱은 서버를 앱 안에서 띄우고 앱을 닫으면 끝난다(`README.md:109-113`, `SPEC.md:170`). Q27은 LaunchAgent였다(`questions.md:347`). 휴대폰은 늘 켜진 서버가 있어야 한다. Mac이 잠들면 휴대폰은 "연결 안 됨"이 된다(에이전트도 멈추니 일관되기는 함).
- **추천안**: 로컬만 쓸 때는 지금처럼 앱 안. "휴대폰 접속 허용"을 켜면 LaunchAgent(Linux는 systemd)로 상시 서버로 옮긴다. 인스턴스가 도는 동안 잠자기 방지는 선택 설정으로.
- 대안: Linux 서버 단계를 앞당겨 원격은 Linux 상자만 권한다.
- 물을 문장: "휴대폰 접속을 켜면 서버를 앱과 따로 늘 돌게(앱을 닫아도 돎) 바꿀까요? 에이전트가 도는 동안 Mac이 잠들지 않게 하는 선택지도 둘까요?"

### C4. 푸시를 첫 모바일 릴리스에 넣을지, 제공자

- 배경: 푸시는 Android 단계로 미뤄져 있다(`questions.md:354`). 권한은 25분 뒤 자동 거부되고(`questions.md:263`), iOS·Android 모두 뒤에서는 소켓이 없다.
- **추천안**: 첫 모바일 릴리스에 넣는다. 서버가 직접 보낸다(중계 없음). iOS는 APNs(`.p8`), Android는 UnifiedPush(ntfy) 먼저, FCM은 선택.
- 대안: 첫 휴대폰 앱은 앞 화면 전용으로 내고 푸시는 다음.
- 물을 문장: "첫 휴대폰 앱부터 푸시를 넣을까요? 서버가 Apple·(Android면) UnifiedPush로 직접 보내고 중간 서버는 두지 않습니다."

### C5. 푸시에 담을 내용

- **추천안**: 카드 제목과 종류만("권한 요청: Bash · 로그인 고치기"). 명령·질문 본문은 넣지 않고 앱에서 tailnet으로 받는다. "내용 없음" 선택지를 둔다. 푸시 글은 Apple/Google을 지난다.
- 대안: 명령·질문 본문까지 / 아무 내용 없이.
- 물을 문장: "푸시 알림에는 카드 제목과 종류만 보이고, 명령이나 질문 내용은 앱을 열어야 보이게 할까요?"

### C6. 잠금 화면에서 승인

- **추천안**: 허용은 Face ID/지문을 거쳐야 하고, 미리보기가 잘렸거나 위험 도구(쓰기·실행 중 정해 둔 목록 밖)면 허용 버튼을 숨기고 앱을 열게 한다. 거부는 바로.
- 대안: 잠금 화면에서는 거부만 / 앱을 열어야만 결정.
- 물을 문장: "잠금 화면 알림에서 바로 '허용'을 누를 수 있게 할까요? 생체 인증을 거치고, 명령이 다 보이지 않거나 위험한 도구면 앱을 열어야 하게 하려 합니다."

### C7. 휴대폰이 할 수 있는 범위

- **추천안**: `read + act`. 인스턴스 시작(있는 봇만)·멈춤, 카드 만들기, 다음 단계·완료, 접수함 분류는 됨. 커넥터·프로젝트 추가·정책·기기 관리·이벤트 직접 쓰기는 Mac(Unix 소켓)에서만. "승인만" 휴대폰 프로필을 선택으로.
- 물을 문장: "휴대폰에서 봇 시작·카드 만들기·단계 넘기기까지 하고, 커넥터·프로젝트·정책 설정은 Mac에서만 하게 할까요?"

### C8. 여러 기기가 같은 권한에 답할 때

- **추천안**: 먼저 답한 쪽이 이긴다. 늦은 쪽은 "Mac에서 이미 허용됨"을 본다.
- 물을 문장: "Mac과 휴대폰이 같은 권한 요청에 답하면 먼저 답한 쪽을 따르고 다른 쪽에는 누가 이미 답했는지 보여 드릴까요?"

### C9. 앱 전에 ntfy로 알림만 먼저

- 배경: 앱 없이 ntfy 앱으로 "봇이 막혔다"만 먼저 받을 수 있다(S 크기). 웹뷰는 아니지만 우리 클라이언트가 아니고, 승인은 Mac에서 해야 한다. iOS에서는 ntfy.sh 상류 중계가 필요한 것으로 안다 [확인 필요].
- **추천안**: 하지 않는다. 다만 휴대폰 앱이 늦어지면 Android에서 임시로 켠다.
- 물을 문장: "휴대폰 앱이 나오기 전에 ntfy 앱으로 '봇이 기다린다' 알림만 먼저 받아 보실래요? 승인은 그때까지 Mac에서 합니다."

### C10. 배포 범위

- **추천안**: 개인 빌드만(TestFlight 또는 사이드로드). 서버가 푸시 키를 가지므로 중계가 필요 없다. 공개 스토어는 중계·여러 사용자 고려가 필요해 범위 밖.
- 물을 문장: "휴대폰 앱은 본인 기기용 빌드로만 쓰고 앱스토어 공개는 하지 않는 것으로 할까요?"

### C11. 남은 라운드 B와 문서 갱신

- **추천안**: B3(berth)은 모바일에 영향이 없으니 "흡수하지 않고 참고만"(B3의 대안 (다))으로 닫는다. B3의 기존 추천안 (가) 흡수를 뒤집는 것이다. Mac 클라이언트는 berth 없이 섰고 코드에도 흡수 흔적이 없다(`crates/jc-client/Cargo.toml:12-24`에 `alacritty_terminal` 등 berth 데스크톱 의존성 없음). B4의 S10은 원격 데스크톱 단계 전으로 앞당긴다. 결정 뒤 `SPEC.md:3, 27-28, 159, 171-173, 208`, `questions.md:41, 61, 335, 354, 403-423`, `candidates.md:249-267, 288-292`, `spikes.md:42, 167`, `docs/implementation.md:169`, `ui-framework.md`(순서·스파이크 번호)를 고친다.
- 물을 문장: "berth는 흡수하지 않고 참고만 하는 것으로 닫고, Tailscale 스파이크(S10)는 Android 전이 아니라 원격 데스크톱 작업 전에 돌릴까요?"

## 11. 출처

**jadecode 문서**: `SPEC.md`, `docs/architecture/questions.md`, `docs/architecture/candidates.md`, `docs/architecture/spikes.md`, `docs/architecture/spike-results.md`, `docs/architecture/ui-framework.md`, `docs/implementation.md`, `README.md`.

**jadecode 코드** (2026-12-10)
- 서버: `crates/jc-server/src/server.rs`(serve 356, MCP 소켓 399-406, accept 439-469, 큐 555, 디스패치 604-870, `events.append` 639-650, `server.info` 666-679, `events.tail` 916-963, `resolve_card` 974-1003, `cards.list` 1010-1033, `card.get` 1035-1054, `card.append_event` 1056-1076, `card.set_status` 1102-1134, `card.advance` 1137-1181, subscription 1208-1263, `instance.start` 1268-1313, `instance.send` 1316-1343, 커넥터 고리 1713-1772), `instances.rs`(대기 맵 187·300-308, resolve 437-443, `wake_loop` 682-791(쿼리 694-698), `is_wake_kind` 799, `build_spec` 1185(봇 경로 1194), 권한 1366-1432), `connectors.rs:247-270, 454-457`, `intake.rs:151-194, 261-359`, `rpc.rs:6-68`.
- 코어: `crates/jc-core/src/event.rs:6-13`, `index.rs:37-53, 69-70, 193-203`, `topic.rs:13-37, 56-80`, `workspace.rs:50`.
- MCP: `crates/jc-mcp/src/tools.rs:290-294`.
- 클라이언트: `crates/jc-client/Cargo.toml:19-30`, `src/lib.rs:9-16`, `board.rs`, `view_model.rs`, `local.rs:139-188`, `ui/mod.rs`, `ui/input.rs`, `ui/pages.rs`, `ui/board_view.rs`, `ui/prefs.rs`.
- CLI: `crates/jadecode-cli/src/main.rs:403-434, 472-479, 690-704`.

**YATT 참고** (`/home/user/yet-another-t3-code`, 읽기만): `server/internal/server/pairing.go:25, 62-159`, `auth.go:16-98`, `server.go:150-200`, `src/config.rs:84-135`, `src/rpc.rs:168-256`, `src/workspace/onboarding.rs:130-148`.

**외부** (2026-12-10 조회, 날짜는 출처에 적힌 것)
- zed-industries/zed#63068 `gpui_ios`(2026-10-14 병합): https://github.com/zed-industries/zed/pull/63068
- mikayla-maki/gpui-projects#3(2026-07-11): https://github.com/mikayla-maki/gpui-projects/issues/3
- itsbalamurali/gpui-mobile: https://github.com/itsbalamurali/gpui-mobile
- ilkersigirci/zed-android-port PR #33(2026-10-27), #67: https://github.com/ilkersigirci/zed-android-port
- longbridge/nsh 릴리스(v0.7.0, v0.9.0): https://github.com/longbridge/nsh/releases, 판 날짜는 https://crates.io/crates/nsh-core
- 공식 `gpui` 0.3.0, `gpui_platform_ios` 0.3.0(2026-12-09): https://crates.io/crates/gpui, https://crates.io/crates/gpui_platform_ios
- UniFFI CHANGELOG(v0.33.0, crates.io 2026-11-25): https://github.com/mozilla/uniffi-rs/blob/main/CHANGELOG.md
- matrix-sdk-ffi(Element X): https://docs.rs/crate/matrix-sdk-ffi/latest
- Compose Multiplatform 1.8.0(2025-05), 1.11.0(2026-05), 1.13.0(2026-12-01): https://blog.jetbrains.com/kotlin/, https://kotlinlang.org/docs/multiplatform/whats-new-compose-113.html, https://repo1.maven.org/maven2/org/jetbrains/compose/compose-gradle-plugin/
- Slint 1.17(2026-06-24), 최신 1.19.1(2026-11-24): https://slint.dev/blog/slint-1.17-released, https://crates.io/crates/slint, iOS 안내 https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/ios/
- Tailscale iOS VPN On Demand: https://tailscale.com/kb/1291/ios-vpn-on-demand
- Tailscale 신원(whois, 태그 노드): https://tailscale.com/docs/concepts/tailscale-identity
- Tailscale Android 앱별 분할 터널링: https://tailscale.com/kb/1444/android-app-split-tunneling
- tsnet-android(SOCKS5, MagicDNS 없음, ABI당 약 18MB): https://github.com/jacobtabak/tsnet-android
- Apple 개발자 포럼(무료 팀 푸시 불가): https://developer.apple.com/forums/thread/811929
- Apple 개발자 포럼(일시 중지 중 네트워크 없음, 무음 푸시 조절): https://developer.apple.com/forums/thread/750136, https://developer.apple.com/forums/thread/91625
- Android 전경 서비스 시간 상한: https://developer.android.com/develop/background-work/services/fgs/timeout
- ActivityKit 푸시: https://developer.apple.com/documentation/activitykit/starting-and-updating-live-activities-with-activitykit-push-notifications
- ntfy 휴대폰 구독, UnifiedPush: https://docs.ntfy.sh/subscribe/phone, https://f-droid.org/2022/12/18/unifiedpush.html
- Claude Code Remote Control: https://code.claude.com/docs/en/remote-control
- slopus/happy: https://github.com/slopus/happy
- pingdotgg/t3code `t3 pair --tailscale` PR #4955(2026-07-31): https://github.com/pingdotgg/t3code/pull/4955
- ChatGPT의 Codex 모바일(2026-05-14): https://9to5mac.com/2026/05/14/openai-brings-codex-control-to-chatgpt-for-iphone-and-android/
