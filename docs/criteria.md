# 기준

jadecode를 고칠 때 맞춰 보는 기준이다. 근거는 [market.md](market.md)의 비교다. 기준은 세 층으로 나눈다.

- **관문(gate)**: 결정적으로 잴 수 있고, `tools/gate.sh`와 CI가 매번 단언한다. 하나라도 어기면 병합하지 않는다.
- **실측(device)**: 실기기에서 사람이 재는 값이다. 노이즈가 커서 CI 단언에 넣지 않고 `docs/performance.md`에 기록한다.
- **기능(capability)**: 있고 없음을 가리는 항목이다. 경쟁 제품과의 사용성 차이를 줄이는 순서로 정렬했다.

각 항목의 '도구' 칸은 그 기준을 재는 수단이 지금 있는지를 적는다. 수단이 없는 기준은 먼저 수단부터 만든다.

## 원칙

- 절대 시간 기준은 이 컨테이너(aarch64 4코어, virtio 디스크) 같은 느린 환경에서 깜빡인다. 그래서 성능 관문은 **같은 기계에서 잰 기준선 대비 상대값**으로 단언한다. 허용 폭은 +20%다.
- LLM 응답 시간이 들어가는 값은 관문에 넣지 않는다. 결정적인 가짜 에이전트로 **서버 경로가 더하는 시간**만 잰다.
- 경쟁 제품과 숫자를 비교할 때는 지표를 맞춘다. 메모리는 macOS `phys_footprint`, Linux PSS로 통일하고, 같은 시나리오(빈 워크스페이스 유휴, 스레드 4개와 12턴 뒤)에서 잰다.
- 이미 충족한 기준은 '회귀 방지'라고 표시한다. 개선 목표와 섞지 않는다.

## 관문

| # | 기준 | 임계값 | 도구 | 지금 |
|---|---|---|---|---|
| G1 | 빌드, 테스트, 서식 | `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`(`--features jc-client/ui` 포함), `cargo fmt --check` 모두 통과 | 있음(ci.yml) | 통과 |
| G2 | 커버리지 | 줄 커버리지가 `docs/coverage-baseline.txt` 아래로 내려가지 않는다(래칫). 장기 목표 80% | `tools/coverage.sh`(e2e 자식 프로세스 포함), CI coverage 잡 | 85.12%(60.34% → 75.00% → 85.12%, 기준선 84.5%) |
| G3 | e2e 시나리오 | `crates/jc-e2e/scenarios/` 아래 모든 시나리오가 가짜 에이전트로 처음부터 끝까지 통과한다 | `cargo test -p jc-e2e`, CI server 잡 | 17개 통과(일반 ACP `acp_generic` 포함) |
| G4 | 응답한 seq의 내구성 | 서버를 쓰기 도중 kill -9로 끊는 동안 클라이언트가 받은 ack seq를 모두 기록하고, 재시작 뒤 일지에 전부 있는지 대조한다. 유실 0, `jadecode check` 어긋남 0 | 시나리오 `crash_ack`(12라운드) | 통과 |
| G5 | 쓰기 경로 성능 | `jc-bench append`(batch 1, 100)와 `rebuild`, `check`, `subscribe`, `client`가 기준선 대비 +20% 이내 | `tools/gate.sh --bench`, `tools/bench-compare.py` | 통과. 기준선을 2026-12-09 값으로 갱신(첫 기준선 대비 모든 지표 6~37% 빠름) |
| G6 | 서버 경로 지연 | 가짜 에이전트에서 `msg.human` 덧붙임부터 워커 `instance.started`까지 서버가 더하는 시간 p95. 권한 요청부터 인박스 구독 수신까지 p95 | e2e 하네스 `span` 단계 | 중앙값만 잼(6회): 사람 말 → 워커 시작 47ms, 사람 말 → 오케스트레이터 응답 99ms(tick 방식 296ms). p95는 표본이 적어 아직 없음 |
| G7 | 승인 요청 유실 없음 | 서버가 죽었다 다시 뜨면 주인 없는 요청을 `permission.resolved(source=restart)`로 닫아 인박스에 유령이 남지 않는다. 상한을 넘으면 `source=timeout`으로 닫는다 | 시나리오 `restart_pending_permission` | 통과(e2e가 찾은 결함을 고침) |
| G8 | 앞머리 보호 | task.md를 밖에서 고쳐 `jadecode:` 칸을 바꾸면 100% 되돌리고 `card.state_change_rejected`를 남긴다. 본문 편집은 그대로 둔다 | 시나리오 `front_protection`, 단위 테스트 | 통과 |
| G9 | ACP 쓰기 범위 | ACP 백엔드가 카드 폴더와 워크트리 밖에 쓰려 하면 100% 거절한다(심볼릭 링크 포함). claude 백엔드는 이 장치가 없다는 점을 문서에 적는다 | 단위 테스트 있음 | 통과. `fs/write_text_file`로 쓰는 경우만이다. Codex처럼 자기 도구로 쓰는 ACP 에이전트는 claude처럼 이 장치 밖이다 |
| G10 | 고아 워크트리 | e2e 시나리오가 끝난 뒤 정리 규칙에 맞지 않게 남은 워크트리 0개, 커밋되지 않은 변경이 있는 워크트리 삭제 0건 | e2e 시나리오 | 정리 기능은 C10에서 들어옴(단위 테스트로 더러운 워크트리 보존 확인). e2e 시나리오 끝에서 남은 워크트리 수를 세는 검사는 아직 없음 |
| G11 | 색 대비 | 테마의 글자색과 배경 조합이 WCAG AA를 만족한다(본문과 MUTED 4.5:1, FAINT와 색 글자 3:1, 상태 알약 4.5:1) | `ui::theme::contrast_tests` | 통과(회귀 방지). 가장 낮은 값은 HOVER 위 FAINT 4.15:1 |
| G12 | 화면 회귀 | 1440×900과 1024×640에서 투어 스크린샷이 찍히고, 단계 열 전부에 가로 스크롤이나 접힘으로 접근할 수 있다 | tools/screenshots.sh | 1440×900만 |

## 실측

| # | 기준 | 목표 | 재는 법 |
|---|---|---|---|
| D1 | 유휴 클라이언트 메모리 | 카드 1,000장·이벤트 10만 건 워크스페이스를 연 뒤 30초, 내장 백엔드 포함. macOS `phys_footprint` 250MB 이하 | `footprint -p <pid>`. T3·Orca도 같은 시나리오로 재서 행을 맞춘다 |
| D2 | 장시간 스트리밍 | 가짜 에이전트 8개가 30분 스트리밍하는 동안, 처음 5분 이후 메모리 증가 50MB 이하 | 1분마다 footprint 기록 |
| D3 | 프레임 시간 | 카드 1,000장 보드 스크롤 p95 8.3ms(120Hz), 스트리밍 중 p95 16.7ms | `JADECODE_FRAME_LOG`(추가 필요), Instruments Metal System Trace |
| D4 | 입력 지연 | 스트리밍 중 키 입력에서 글자가 그려질 때까지 p95 16ms. 실제 한글 IME 조합으로 잰다 | 화면 녹화 프레임 계산 |
| D5 | 콜드 스타트 | 앱 실행부터 보드 첫 프레임까지 1.5초 이하(M 시리즈). 서버 따뜻한 재시작 500ms 이하 | FRAME_LOG 첫 프레임, `jc-bench rebuild` |
| D6 | 한글 IME | 조합 중 밑줄과 커서, 후보 창 위치, 확정 누락 0 | 수동 시나리오(입력칸, 빠른 질문, 카드 대화) |
| D7 | 실제 에이전트 계약 | 지원한다고 표시한 백엔드가 카드 하나를 파일 생성과 `report(done)`까지 끝낸다 | `tools/agents.sh`, 주 1회 |

## 기능

market.md의 공백 순위를 따른다. '완료' 조건은 사람이 한 번 써 보고 판단할 수 있게 적었다.

| # | 기능 | 완료 조건 | 지금 |
|---|---|---|---|
| C1 | 단계 종료 조건 | `project.toml`의 단계마다 command(종료 코드 0), reviewer(리뷰 봇 판정), human(사람 승인) 조건을 둘 수 있다. 못 채우면 `card.advance`가 이유와 함께 거절하고, 카드 화면에 조건 목록이 보인다 | 서버 쪽 완료: 조건은 봇이 고칠 수 없게 `project.toml` 대신 `policy/stages.toml`(전역·프로젝트별)에 둔다. command·report·review·human, `exit_unmet` 거절과 `card.exit_checked`, `card.exit_status`. 카드 화면에 점검표·승인 버튼·남은 조건 수, 확인 요청에 `단계 승인` 항목. e2e `stage_gates` |
| C2 | 사람 절차 강제 | 정책이 사람 승인을 요구하는 단계는 오케스트레이터나 워커가 스스로 넘길 수 없다. 승인은 사람 연결에서만 받는다 | 됨: 서버 자손 프로세스(에이전트)의 `permission.resolve`·`card.approve`·`intake.reply`·`connectors.save/remove`를 `human_only`로 거절하고 `security.refused`를 남긴다. 승인 이벤트는 RPC로 흉내 낼 수 없다. 루프백 TCP도 토큰만 보지 않고 상대 소켓의 프로세스로 가른다(예전에는 `server.json`의 토큰을 읽은 에이전트가 TCP로 붙으면 사람이 됐다. 시험 `tcp_token_does_not_make_an_agent_human`). 트리를 벗어나는 적대적 프로세스는 범위 밖. e2e `no_self_approval` |
| C3 | 상주 실행 | `jadecode service install`로 launchd·systemd 유닛을 설치하고, 앱은 이 데몬에 붙는다. 앱을 닫아도 워커가 계속 돈다 | 됨(실기 미확인): `jadecode service install`·`uninstall`·`status`·`logs`가 워크스페이스마다 launchd LaunchAgent·systemd 사용자 유닛을 쓰고 올린다(다시 설치해도 같음, 워크스페이스가 아니면 거절). 유닛은 SIGTERM 먼저(30초 뒤에야 강제 종료), 같은 루트의 두 번째 서버는 75로 물러난다. 앱은 떠 있는 서버(서비스·직접 띄운 서버)에 붙고 닫아도 멈추지 않으며, 설정 → 일반에서 백엔드 종류를 보이고 설치·제거한다(로컬 백엔드 → 서비스로 넘김). 워크스페이스를 지우면 유닛이 다시 띄우기를 멈추고(launchd `PathState`, systemd `ConditionPathExists`), 남은 유닛은 `service list`·`uninstall --root <옛 경로>`·`uninstall --id`로 치운다. 관리자가 내리지 못하면 제거는 실패하고 유닛을 남긴다. 경로의 제어 문자는 거절, 서버는 `JADECODE_SERVICE`를 자식에게 넘기지 않고, 로그는 뜰 때 8MiB를 넘으면 돌린다. 앱은 재시작 간격의 서비스를 기다려 붙고, 붙어 있던 서버가 사라지면 3번 뒤 로컬 백엔드로 이어 간다. 시험은 dry-run 러너와 임시 HOME. 남은 것: 실제 launchctl·systemctl에서 돌려 보기(`PathState`·`ConditionPathExists` 포함), 오래 도는 서버의 로그는 다시 뜰 때만 돌림, linger는 안내만 |
| C4 | 원격 승인 | 인박스 승인과 거절만이라도 다른 기기에서 할 수 있다 | 됨(휴대폰 브라우저): 컴퓨터 하나에 게이트웨이 하나(`jadecode remote serve`, 사용자 서비스 `jadecode-remote`, 설정은 워크스페이스가 아니라 사용자 설정 폴더). 한 번 연결한 기기가 이 컴퓨터의 모든 워크스페이스(목록: `init`·앱·`service install`·설치된 서비스)를 보고, 워크스페이스마다 권한 허용·거절, 질문 답, 단계 승인, 오케스트레이터 대화, 보드와 카드 대화(읽기·봇에게 보내기), 카드 만들기를 한다. 허용한 폴더 바로 아래에 새 워크스페이스를 만들고(`jadecode init`과 같은 뼈대, 빈 저장소·복제·git 없이) 서버를 띄운다. 연결 코드는 10분·한 번, 기기 비밀과 코드는 솔트 붙인 해시만 저장. 세션·CSRF·Host·Origin 검사, 횟수 제한, 기본 127.0.0.1(Tailscale Serve·ssh 터널 안내, 바깥 주소는 경고). 워크스페이스 서버에는 정해 둔 RPC 10개만 부르고, 휴대폰에서 한 일은 일지에 `remote: {device, name}`. 서버·게이트웨이의 자손(에이전트)이 붙으면 403, `jadecode remote`의 바꾸는 명령도 에이전트 안에서 거절. 앱 설정 → 원격 접속(켜기·주소·QR·기기·허용 폴더). 시험 `jc-server/tests/gateway.rs`(9개)·`jadecode-cli/tests/remote.rs`, 휴대폰 화면 `docs/screenshots/remote/`. 안 된 것: 데스크톱 앱이 다른 컴퓨터의 게이트웨이에 붙기, 실제 launchd·systemd에서 돌려 보기, 실시간 갱신(4초마다 다시 읽음), e2e 시나리오 |
| C5 | 구조화된 diff | 파일 트리, hunk 접기, 구문 강조, 원시 `diff --git` 헤더 숨김, 줄 코멘트를 모아 워커에게 보내기 | 됨: 변경사항 탭이 `diff::parse`로 나눈 파일 목록(폴더 흐리게·상태 글자·+/−), 파일·hunk 접기, 옛·새 줄 번호, 가벼운 구문 강조(rs·ts/js·py·go·md·toml·json·yaml), 원시 머리 줄 숨김, 큰 파일·생성 파일 접기("펼치기"), 추적하지 않는 새 파일의 내용을 보인다. 줄 번호를 눌러 코멘트를 모으고 "워커에게 보내기"로 `경로:줄 — 코멘트` 한 메시지를 카드 봇에게 보낸다. 안 된 것: 트리는 폴더 접기 없는 평평한 목록, 가로 스크롤 대신 줄 바꿈, 좌우 나란히 보기 없음, 보내기 전 코멘트는 앱을 끄면 사라지고 일지에 남지 않음, 워커가 고친 뒤 코멘트가 해결됐는지 추적하지 않음, 단어 단위 강조 없음 |
| C6 | 네이티브 PR | 카드에서 클릭 두 번 이하로 PR을 열고, PR 번호와 체크 상태가 카드에 보인다 | 됨: "PR" → 제목 확인 → "PR 열기"(두 번)로 서버가 `git push -u`와 `gh pr create`를 한다(`card.pr_open`, 이미 열린 PR이 있으면 그것, 앞선 커밋이 없으면 `no_commits`, `gh`가 없으면 `gh_missing`). 카드 칸·패널에 `#번호`와 체크 알약(통과·실패·진행 중·병합됨·닫힘, 누르면 브라우저). 서버가 열린 PR을 60초마다 다시 읽어 바뀐 요약만 `card.pr_status`로 남기고(실패하면 늦춤) 병합·닫힘에서 멈춘다. 에이전트도 부를 수 있으나 워커는 자기 카드만(오케스트레이터는 자기 프로젝트), 늘 초안. 올리는 것은 카드 브랜치뿐이고(워크트리가 다른 브랜치에 있으면 거절, 이름을 정한 refspec), 서버 git은 훅·fsmonitor를 끄고 명령을 띄우는 레포 설정이 있으면 거절한다. 브라우저로는 http(s) 주소만 연다. 서버 시험 13개(가짜 gh + 로컬 bare 원격), e2e `card_pr`·`card_pr_agent`. 안 된 것: 병합으로 단계 옮기기, 초안→리뷰 요청 전환, 이미 연 PR에 새 커밋 올리기(워커나 사람이 푸시), 여러 레포 카드에서 레포 고르기 UI(RPC의 `repo`만), 서버 push에서 LFS 객체 올리기(훅을 끄므로), 설정 확인과 실행 사이의 틈 |
| C7 | 에이전트 폭 | 일반 ACP 드라이버(`agent = "acp"`, `command = [...]`)와 Codex | 됨(Codex는 실기 미확인): 봇 정의에 `agent = "acp"`, `command = ["실행 파일", ...]`(argv, 셸 없음), 선택으로 `env = ["이름", ...]`(서버 환경에서 넘길 이름만)와 화면 이름 `agent_name`. 다른 ACP 백엔드와 같은 호스트(클라이언트 fs, 권한, `mcpServers`)와 `isolated_command`로 띄운다. `instance.start`가 띄우기 전에 빈 command·상대 경로·PATH에 없는 실행 파일·세션 변수·잘못된 이름을 거절한다. `codex`는 같은 길의 프리셋(`codex-acp`, `@agentclientprotocol/codex-acp`)이고 `command`로 바꿀 수 있다(npx 등). Codex·일반 ACP는 인증 변수를 통째로 받지 않고 적은 것만 받는다(codex 프리셋은 `CODEX_API_KEY`·`OPENAI_API_KEY`·`CODEX_HOME`). `agents.list`·에이전트 화면이 codex를 `--version`(2초 한도)으로 보고, 일반 ACP 봇은 봇마다 명령과 실행 파일 유무를 보인다. CLI `bot add --agent acp -- <명령>`. 시험: 설정·프리셋 단위 시험, 셸로 만든 가짜 ACP를 일반 종류와 codex 프리셋으로 돌리는 드라이버 시험, e2e `acp_generic`(가짜 ACP 에이전트 `jc-fake-acp`로 시작·쓰기·권한·보고·멈춤, 넘긴 변수 확인). 남은 것: 실제 `codex-acp`로 `tools/agents.sh` 돌려 보기(설치·로그인 필요), 봇 지침이 ACP 에이전트에 가지 않음(OpenCode·omp와 같음), `session/load` 없음(다시 띄우면 새 세션) |
| C8 | 데스크톱 알림 | 사람 입력이 필요한 요청이 생기면 OS 알림을 띄운다 | 됨: 확인 요청(권한·질문·단계 승인)이 새로 생기면 macOS `osascript`, 리눅스 `notify-send`로 알린다 |
| C9 | 배포 신뢰 | LICENSE 파일, macOS 서명과 공증 | LICENSE 추가함, 공증 없음 |
| C10 | 워크트리 수명 | 셋업 스크립트, 공유 경로, 카드 종료 시 정리(더러운 워크트리는 보존) | 서버 쪽 완료: 사람만 고치는 `policy/stages.toml`의 `[worktree]`(`setup`·`timeout_sec`·`setup_required`·`shared`·`cleanup`). 새 워크트리에서 셸 없이 셋업(도구 환경, 시간 상한, 로그), `card.worktree_setup`, 필수면 `setup_failed`로 워커를 막음. 추적하지 않는 공유 경로 링크(밖으로 나가는 경로 거절). `done`이면 깨끗하고 푸시·병합된 것만 지우고 아니면 `card.worktree_preserved`(dirty·unpushed·running). 끝난 카드의 워커가 멈추면 다시 정리, 서버가 꺼진 동안 `done`이 된 카드도 시작 때 정리, 공유 경로 자리의 진짜 파일·폴더는 dirty로 지킴, 공통 exclude는 원본에서 이미 무시하는 경로만. `card.worktree_cleanup {force?}`(force는 사람만). 카드 패널에 셋업 상태와 남긴 이유(화면 `21-card-worktree`). PR을 연 카드는 끝나면 워크트리가 지워지고 PR 상태는 카드 폴더에서 계속 읽는다(`tests/pr.rs`). 서버 시험 17개. 없음: 카드 보관·삭제 때 정리(보관·삭제 기능이 없다), e2e 시나리오 |
