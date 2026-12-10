# 구현 기록

명세(`SPEC.md`)와 아키텍처(`docs/architecture/`)를 코드로 옮긴 순서와, 지금 코드가 어디까지인지.

## 지금 있는 것 (2026-11-11)

`feat/server-core` 브랜치.

| 크레이트 | 내용 |
|---|---|
| `jc-core` | 일지(`events.jsonl`, 정본) + 색인(SQLite WAL, 투영) 쓰기·복구, `task.md` 앞머리·해시·비교 후 맞바꾸기 쓰기, 주제(마디 단위 일치), ULID/UUID, 워크스페이스 레이아웃, 기본 봇·정책 스캐폴드 |
| `jc-driver` | A2 드라이버: `claude -p` stream-json 상주, 격리 플래그, 화이트리스트 환경, interrupt, SIGTERM→SIGKILL(프로세스 그룹), 봇 spec·권한 정책 |
| `jc-mcp` | 인스턴스용 MCP 서버(stdio): `report`/`ask`/`propose`/`error`/`read_card`, 오케스트레이터용 `ack`/`send`/`reply`/`escalate`/`read_event`, `permission` RPC |
| `jc-server` | JSON-RPC 2.0 over WebSocket(Unix 0600 / 루프백 TCP), 단일 쓰기 스레드, 구독, `task.md` 감시, 인스턴스 관리자, 권한 게이트, 오케스트레이터 깨우기, 컴퓨터 하나에 하나인 원격 게이트웨이(`gateway/`) |
| `jc-client` | **GPUI 데스크톱 클라이언트**: 보드(프로젝트별/전체 칸반), 카드 상세(경로 진행·메시지·task.md), 오케스트레이터 대화 + 권한 승인, 봇·인스턴스 화면. `--dump`로 창 없이 스냅숏 확인 |
| `jadecode-cli` | `init` `project add` `card add/list/show/status/next` `server` `service install/uninstall/status/logs/list` `remote enable/disable/status/pair/devices/revoke/roots/serve` `rpc` `rpc-stream` `tail` `check` `bot list/add` `agents` `instance list/start/send/stop` `permission list/allow/deny` `policy` `top` |

테스트 95개(`cargo test`) + 실제 에이전트로 도는 시험 스크립트 5종.

실측(2026-11-11, 이 컨테이너):

| 시험 | 결과 |
|---|---|
| `cargo test` | 95 통과 |
| `tools/crash-test.sh 12 100` | `kill -9` 12회 × 100건 = 303줄, `check` 어긋남 0 |
| `tools/e2e.sh haiku` | 워커가 `greet.sh` 생성+실행권한, `report(done)`, 카드 상태 `waiting_human`, 단계 `implement→verify`, `check` ok |
| `tools/wake.sh haiku` | 깨우기 다이제스트 1건, 오케스트레이터 `ack(upto=이벤트 seq)`, `ok: true` |
| `tools/full.sh haiku` | 사람 발주 → 오케스트레이터가 카드 생성·워커 발주 → 워커가 `hello.txt` 작성·`report(done)` → 오케스트레이터 깨우기·`ack(27)` → `check` ok. 이벤트 38건 |
| live 계약(드라이버) | 두 턴 같은 프로세스, 세션 id 고정, `--resume` 이력 유지, 턴별 사용량, 사용자 MCP 격리 통과 |
| `tools/agents.sh` | **claude·opencode·omp·pi 네 백엔드 모두** 카드 하나를 파일 생성 + `report(done)`까지 완료(2026-11-11) |
| `tools/client.sh` | 스냅숏(프로젝트 1·카드 5·메시지 183·head 429) + 1280x820 창 생성 확인 |

## 아키텍처 문서 → 코드 대응

| 결정 | 코드 | 비고 |
|---|---|---|
| ② B2 파일 정본 + 카드별 일지 + 재생성 색인 | `jc-core/src/store.rs`, `index.rs` | 쓰기 규칙 1~6 반영 |
| B2-1 쓰기 순서·승인 | `Store::append` | 응답 seq는 fsync·색인 커밋 뒤 |
| B2-2 복구 | `Store::open` | 찢긴 줄 자르기, 빈틈 뒤 줄 격리, 색인 재생성 |
| B2-4 맞바꾸기 쓰기 | `store::write_cas` | `renameat2(RENAME_EXCHANGE)`, macOS는 `renamex_np` 자리만 |
| B2-5 감시 | `jc-server::server::start_watcher` | 비재귀, 읽기 알림 무시, 해시로 자기 쓰기 거르기 |
| B2-6 오프라인 변경 | `Store::open`(투영), `check_card` | `card.reconciled` / `card.state_change_rejected` |
| ④ P1 JSON-RPC over WebSocket | `jc-server/src/rpc.rs`, `server.rs` | Unix 소켓 + 루프백 TCP |
| S5 구독(seq, 마디 단위 일치) | `topic::topic_matches`, `subscription` | 구독자별 버퍼 없음 |
| A2 드라이버 계약 | `jc-driver/src/proc.rs`, `spec.rs` | 격리 플래그·화이트리스트 환경·세션 id 규칙·interrupt·종료 |
| S2 권한 무인 실행 | `crates/jc-server/src/instances.rs`, `permission.request` | 25분 상한, 장애 시 도구 오류, MCP 미연결이면 재시작 |
| S3 메시지·깨우기 | `jc-mcp/src/tools.rs` → `msg.post`, `Manager::wake_loop` | head 알림 뒤 15ms 모아 다이제스트, ack, 자동 보고는 깨우지 않음 |
| C1 봇 = 폴더 | `jc-core/src/scaffold.rs`, `jc-driver/src/spec.rs` | 봇 4개 기본, 정책은 `policy/`(봇 밖) |
| 다중 에이전트(R2) | `jc-driver/src/agent.rs`, `acp.rs`, `pi.rs` | claude·opencode·omp·pi·codex·일반 ACP. ACP는 명령 하나(프리셋 3개 + 봇 정의의 `command`), pi 확장 |
| ④ D1 Mac GPUI | `jc-client/src/{board,format,ui}.rs` | 명세 첫 화면 5가지 |
| 프로토콜 한 곳 | `jc-core/src/proto`, `jc-rpc` | 종류·본문·메서드·인자·오류 표 하나, 클라이언트 하나([아래](#프로토콜-한-곳)) |

### 스파이크가 정한 규칙 중 코드가 지키는 것

- 인스턴스당 `claude` 프로세스 하나. 죽으면 같은 카드 폴더에서 `--resume`, 같은 세션 id.
- 시작 `init`의 `mcp_servers[]`에 `jadecode`가 `connected`가 아니면 즉시 다시 띄운다(S2 H2: 그대로 두면 첫 권한 요청에서 `result` 없이 죽는다).
- 권한 막힘의 정본은 서버의 `permission.requested`/`permission.resolved` 일지다. `permission_denials`에 기대지 않는다.
- 처리기 상한(기본 25분) < CLI 무응답 중단(1800초).
- `AskUserQuestion`은 권한 RPC에서 `msg.ask`로 바꾼다.
- 도구 없는 턴의 자동 `report(auto)`는 깨우지 않는다(헛 깨우기 7건 관측).
- `--setting-sources "" --strict-mcp-config` + 화이트리스트 환경으로 사용자 전역 지침·훅·커넥터 MCP를 뺀다.
- `mcp__jadecode*`와 `ToolSearch`는 기본 허용(안 하면 도구 호출마다 사람 승인이 필요해 턴이 멈춘다 — 구현 중 발견).

## 에이전트 백엔드 (실측 2026-11-11)

| 에이전트 | 구동 | 구조화 출력 | jadecode 도구 | 파일 쓰기 | 확인 |
|---|---|---|---|---|---|
| Claude Code 2.1.322 | `claude -p --input-format stream-json` | stream-json | MCP(stdio) | 에이전트 자기 도구 | 통과 |
| OpenCode 2.1.1 | `opencode acp` | ACP | ACP `mcpServers` | **클라이언트 fs** | 통과 |
| omp 18.12.2 | `omp acp` | ACP | ACP `mcpServers` | **클라이언트 fs** | 통과 |
| pi 0.73.1 | `pi --mode rpc` | 자체 JSONL | **없음 → 확장(extension)** | 에이전트 자기 도구 | 통과 |
| Codex(`codex-acp`) | `codex-acp` | ACP | ACP `mcpServers` | 에이전트 자기 도구 | 실기 미확인(가짜 ACP로만) |
| 일반 ACP | 봇 정의의 `command` | ACP | ACP `mcpServers` | 에이전트에 따라 | e2e `acp_generic`(가짜 ACP) |

- OpenCode·omp는 파일을 직접 만지지 않는다. `fs/read_text_file`·`fs/write_text_file`을 클라이언트가 처리하므로 **카드 폴더·워크트리 밖 쓰기는 서버가 거부**한다(`acp::in_scope`).
- ACP 권한은 `session/request_permission`으로 온다. 사람/정책 답을 `optionId`(allow_once/reject_once)로 돌려준다.
- pi에는 MCP가 없다("does not include built-in MCP"). 그래서 `pi.registerTool()` 확장 파일을 생성해 `jadecode_report`/`ask`/`propose`/`read_card`를 주입하고, 도구 구현은 `jadecode rpc` CLI를 부른다(절대 경로 + `--socket`). `report`·`ask`·`propose`는 `msg.post`로 말의 내용만 보낸다(말한 쪽·주제·카드 상태는 서버가 정한다). 메서드 이름은 `jc_core::proto`에서 만들어 확장 파일에 넣는다.
- 인증 환경변수(`ANTHROPIC_API_KEY`·`OPENAI_API_KEY`·`DEEPSEEK_API_KEY` 등)만 자식에 넘긴다. `CLAUDECODE*`는 계속 차단한다. 모든 백엔드를 `jc_driver::sys::isolated_command`로 빈 환경(`sys::child_env`: 화이트리스트 + 인증 변수. Codex·일반 ACP는 적은 인증 변수만)에서 자기 프로세스 그룹으로 띄운다. 도구 환경은 아래 [자식 환경](#자식-환경)에 있다.
- 봇의 `agent` 칸이 백엔드를 고른다. `instance.start --agent`로 덮어쓸 수 있다. `jadecode agents`가 설치·버전·MCP 지원을 보여 준다.

### ACP 명령: 프리셋과 일반 ACP

ACP 백엔드는 모두 `jc_driver::agent::AcpLaunch` 하나로 띄운다. 봇 정의(`bot.toml`)의 칸:

| 칸 | 뜻 |
|---|---|
| `agent` | `opencode`·`omp`·`codex`(프리셋) 또는 `acp`(일반) |
| `command` | argv 배열. 셸을 거치지 않는다. `acp`는 꼭 있어야 하고, 프리셋은 기본 명령 대신 쓴다(`codex`를 `["npx", "-y", "@agentclientprotocol/codex-acp"]`로 바꾸는 식) |
| `env` | 서버 환경에서 넘길 변수 이름(값은 적지 않는다). 모든 종류에 쓸 수 있다 |
| `agent_name` | 화면 이름(에이전트 화면·봇 목록). `name`은 봇 이름이라 따로 둔다 |
| `bin` | 명령의 첫 칸(프로그램)만 바꾼다(예전과 같다) |

- 프리셋: `opencode` → `opencode acp`, `omp` → `omp acp`, `codex` → `codex-acp`. Codex의 ACP 어댑터는 `@agentclientprotocol/codex-acp`(npm, 실행 파일 `codex-acp`, `npx -y @agentclientprotocol/codex-acp`로도 된다. 예전 `@zed-industries/codex-acp`에서 옮겨 갔다). 인자 없이 stdio ACP로 뜨고 `--version`을 받는다. 인증은 `CODEX_API_KEY`(우선)·`OPENAI_API_KEY` 또는 ChatGPT 로그인(`CODEX_HOME`, 기본 `~/.codex`)이다. 이 컨테이너에서는 실제 `codex-acp`를 돌려 보지 않았다.
- 봇의 `command`·`env`·`agent_name`은 봇이 적은 종류로 띄울 때만 쓴다. `instance.start --agent codex`로 다른 봇을 Codex로 띄우면 프리셋을 쓴다. `--agent acp`는 봇 정의에 `command`가 있어야 한다.
- 확인(`agent::check_bot`, `instance.start`와 `jadecode bot add`가 부른다): `acp`인데 `command`가 없음, 첫 칸이 빔, NUL, ACP가 아닌 종류(`claude`·`pi`)에 `command`, 변수 이름이 아닌 `env` 항목, 세션 변수(`CLAUDECODE*` 등), 빈·여러 줄·64자 넘는 `agent_name`. 사람이 적은 `command`의 프로그램은 절대 경로면 실행 파일인지, 이름이면 서버 PATH에 있는지 본다. 상대 경로(`./x`)는 받지 않는다. 못 찾으면 띄우기 전에 `invalid_params`로 거절한다(글에 "실행 파일을 찾을 수 없다"가 있어 `failure_code`는 `not_found`). 프리셋 실행 파일이 없으면 예전처럼 띄울 때 `instance.failed{code:"not_found"}`.
- 환경: `codex`·`acp`는 인증 변수 목록을 통째로 받지 않는다(아래 [자식 환경](#자식-환경)). 다른 종류의 API 키가 Codex나 모르는 에이전트에 새지 않게 하려는 것이다.
- 일지: `instance.started`의 `agent`에 `codex`·`acp`, `protocol`에 `acp`가 새 값으로 들어간다. 형식은 그대로다.
- `agents.list`: 정해진 종류(claude·opencode·omp·pi·codex)는 예전처럼 `--version`을 2초 한도로 본다. 일반 ACP는 `agent = "acp"` 봇마다 한 줄(`bot`·`name`·`command`·`binary`·`available`)이고 실행 파일이 있는지만 본다(명령의 뜻을 모르므로 다른 인자로 돌리지 않는다). 실행 파일 찾기는 이제 셸(`command -v`) 없이 PATH를 직접 본다.
- 한계: 봇 지침(`instructions.md`)은 ACP 에이전트에 아직 넘기지 않는다(OpenCode·omp와 같다. 첫 브리프만 간다). 일반 ACP 에이전트가 `fs/write_text_file`이 아니라 자기 도구로 쓰면 쓰기 범위(G9)는 그 에이전트에 달려 있다. ACP `session/load`는 쓰지 않으므로 다시 띄우면 새 세션이다.

## 클라이언트 (GPUI)

화면 구성(2026-11-24, PoC → 실사용 수준으로 다시 짰다):

| 자리 | 내용 |
|---|---|
| 사이드바 | 수집함 · 확인 요청(승인·질문 수) · 오케스트레이터 · 보드 · 에이전트 · 연결, 프로젝트 목록(+ 새 프로젝트), 새 판 알림, 연결 상태 |
| 가운데 | 카드 **목록**(확인 필요 → 진행 중 → 대기 → 끝남) 또는 **칸반**(수집 · 단계 열 · 회신 대기, 가로 스크롤, 카드를 끌어 경로 안의 다른 단계로 옮긴다). `⌘L`로 전환 |
| 오른쪽 | 카드 스레드: 단계 진행과 그 아래 지금 단계의 종료 조건(사람 승인 단추), 워커 시작·멈추기·에이전트 고르기, **대화**(에이전트 출력·도구 호출 묶음·권한 승인 버튼·사람 말) / **task.md**(마크다운) / **변경사항**(카드 워크트리 diff를 코드 리뷰처럼, 아래 참고) |
| 입력 | 카드 스레드 입력: 워커가 있으면 그 워커에게, 없으면 워커를 띄워 첫 지시로 보낸다. 오케스트레이터 입력: 없으면 띄운다 |
| 첫 실행 | 프로젝트가 없으면 환영 화면에서 바로 만들고, 에이전트 설치 상태를 보여 준다 |

- **텍스트 입력**(`ui/input.rs`): GPUI 예제 입력기를 바탕으로 IME(한글 조합 밑줄·후보 창 위치), 단어 이동,
  복사·붙여넣기, 긴 글 가로 밀기, Enter/Esc 이벤트를 붙였다. 예제의 조합 선택 범위 계산 오류를 고쳤다.
  여러 줄 칸(`multiline(n)`)은 칸 너비에서 줄을 바꾸고 n줄까지 자란다(`⇧Enter` 줄바꿈, 위아래 화살표, 붙여넣기 줄 유지).
  비밀 칸(`secret()`)은 •로 가리고 복사를 막는다(Slack 토큰).
- **단축키·메뉴**: `⌘N` 새 카드, `⇧⌘N` 새 프로젝트, `⌘1~6` 화면(수집함·확인 요청·오케스트레이터·보드·에이전트·연결),
  `⌘L` 목록/칸반, `⌘K` 입력칸, `⌘R` 새로고침, `Esc` 닫기, `⌘Q` 종료.
  jadecode(정보·업데이트 확인)·파일·편집·보기·도움말(문제 보고·로그 폴더) 메뉴.
- **레포와 워크트리**(`jc-server/src/worktree.rs`): 프로젝트를 만들 때 코드 레포 폴더를 고르면(`project.add {repo_path}`)
  `project.toml`의 `[[repos]]`에 `path`가 남고, 새 카드는 그 레포를 갖는다. 워커를 시작하면
  `<카드>/<레포>`에 `git worktree add -b jc/<카드 폴더>`를 열고, 레포가 하나면 워커의 cwd가 그 워크트리다
  (카드 폴더는 함께 연다). 그래서 사람의 작업 폴더는 건드리지 않고, 변경사항 탭과 PR 버튼이 바로 동작한다.
  새 워크트리의 셋업 명령·공유 경로·카드가 끝난 뒤의 정리는 [워크트리 수명](#워크트리-수명)에 있다.
- **변경사항 탭**(`diff.rs`·`syntax.rs`·`ui/diff_view.rs`): `view_model::collect_diff`가 워크트리마다
  `git diff HEAD`(접두어·경로 이스케이프·외부 diff 설정과 상관없도록 옵션을 고정)와 추적하지 않는 새 파일의
  내용(`git diff --no-index /dev/null`, 30개·256KB까지, 넘으면 `?? 경로`만)을 모은다. `diff::parse`가 이를
  파일(옛·새 경로, 새 파일·삭제·이름 바꿈·복사·수정, 바이너리, 권한, +/− 수)과 hunk(범위, 줄마다 종류와 옛·새 줄 번호)로
  나눈다. 따옴표 경로, `\ No newline`, CRLF, 바이너리 패치, 잘린 출력을 견딘다. 나누기와 구문 강조는 동작 스레드에서
  한 번만 한다. 화면은 왼쪽에 파일 목록(폴더는 흐리게, 상태 글자, 줄 수), 오른쪽에 파일마다 접히는 상자와 hunk 머리,
  옛·새 줄 번호 칸, 더한·지운 줄 바탕을 그린다. 원시 `diff --git`·`index`·`---`/`+++` 줄은 보이지 않는다.
  400줄 넘는 파일, 잠금 파일 같은 생성 파일, 처음 2,000줄을 넘긴 뒤의 파일은 접어 두고 "펼치기"로 연다.
  구문 강조는 확장자로 고른 작은 토크나이저다(rs, ts/js/tsx, py, go, md, toml, json, yaml). 변경사항 탭에서는
  카드 패널이 보드 칸의 64%(440~940px)로 넓어지고, 700px보다 좁으면 파일 목록을 diff 위에 쌓는다.
- **줄 코멘트**: 줄 번호 칸을 누르면(마우스를 올리면 `+`가 보인다) 그 줄 아래에 코멘트 칸이 열린다. 더한 줄·문맥은 새 파일
  번호, 지운 줄은 옛 파일 번호에 "(지운 줄)"을 붙인다. 모은 코멘트는 아래 칸에 모이고 하나씩 지울 수 있다.
  "워커에게 보내기"는 `diff::format_review`로 `src/login.ts:42 — 코멘트` 줄을 묶은 한 메시지를 카드 대화 입력과 같은 길
  (`say_to_card`: 붙은 봇에게, 쉬고 있으면 깨워서)로 보내고 코멘트를 비운다. 보내기 전 코멘트는 앱 메모리에만 있다(일지에 남지 않고, 앱을 끄면 사라진다).
- **로그·오류**: 터미널에서 띄우지 않으면 표준 오류를 `~/Library/Logs/jadecode/jadecode.log`(리눅스는
  `~/.local/state/jadecode/`)로 돌린다(5MB에서 한 번 돌림). 시작 실패와 화면 스레드 패닉은 시스템 대화상자로
  알린다. 쓰기 동작 하나가 패닉해도 동작 스레드는 살아남는다. 도움말 → 문제 보고는 판·운영체제를 채운 이슈 양식을 연다.
- **판 번호·업데이트**: 릴리즈 빌드는 `JADECODE_VERSION`을 넣어 빌드한다(`jc_core::version`). 앱은 시작할 때
  GitHub 최신 릴리즈와 비교해 새 판이 있으면 사이드바에 알리고, 누르면 함께 설치된 `jadecode update`로 갈아 끼운다.
- **데이터**: 화면이 그릴 값은 `view_model.rs`의 순수 함수가 만든다(묶기·받은편지함·스레드 합치기·마크다운), diff는 `diff.rs`·`syntax.rs` — GPUI 없이 테스트한다.
  스냅숏의 `recent`(최근 이벤트 1,000건)와 `events.tail`로 받은 주제별 이력을 합쳐 스레드를 그린다.
- **연결**: 구독이 끊기면 2초마다 다시 붙는다. 사이드바 아래 점이 빨갛게 바뀐다. 쓰기 스레드도 끊기면 다시 연다.
- **서버 변경**: `instance.send`가 사람 말을 `msg.human` 이벤트로 남긴다(대화 앞뒤가 이력에 이어진다).
  봇이 보낸 말(`from`)은 남기지 않고 받는 쪽 주제를 돌려준다. 봇끼리의 말은 MCP `send`·`reply`가 `msg.post`(`instruction`·`reply`)로 보낸다.
  서버가 받는 인스턴스에 전하고 받는 쪽 주제(카드 대화)에 `msg.instruction`·`msg.reply`를 한 번 남긴다.
- 쓰기 동작은 별도 스레드·별도 연결로 실행한다(GPUI 실행기와 tokio를 섞지 않는다). 결과는 80ms 주기로 화면에 반영한다.
- **로컬 백엔드**(`jc-client::local`): 떠 있는 서버(서비스든 직접 띄운 서버든)가 없을 때만 앱 프로세스 안의 백그라운드 스레드에서 `jc_server::serve_until`을 돌리고 그 소켓에 붙는다. 붙은 서버는 앱을 닫아도 멈추지 않는다([상주 실행](#상주-실행서비스)). 워크스페이스가 없으면 `~/jc/work`를 만든다. macOS 앱은 PATH가 짧아 로그인 셸 PATH와 흔한 설치 위치(`/opt/homebrew/bin` 등)를 붙인다. `JADECODE_NO_EMBED=1`이면 띄우지 않는다.
- `jadecode-client --dump`는 창 없이 스냅숏을 JSON으로 낸다(CI·헤드리스 시험용).
- **이 컨테이너에서는 창이 검게 나온다**: Vulkan 드라이버가 없어(`/dev/dri` 없음) 렌더 결과가 화면에 오지 않는다. lavapipe(소프트웨어 Vulkan)+Xvfb에서도 창은 뜨지만 픽셀은 검다. 실제 픽셀 확인은 Mac(또는 GPU 있는 리눅스)에서 해야 한다.
- GPUI 0.2.2가 끌어오는 `zed-async-tar`가 `xattr 0.2`를 고정하는데 그 판이 최신 libc(aarch64)에서 `libc::ENOATTR`로 깨진다 → `vendor/xattr`에 상수만 고친 사본을 두고 `[patch.crates-io]`로 쓴다.

## 바깥 사이클: 수집함과 커넥터

안쪽 사이클(카드·워커·단계)과 별도로, 코드 밖에서 들어온 해야 할 일을 모아 일로 만드는 바깥 사이클이 있다.

- **수집함** — 토픽 `project/<p>/intake`. 이벤트 `intake.received`(외부 id로 중복 제거) → `intake.triaged`(카드로 만들거나 보관) → 카드가 끝나면 상태가 `reply_pending`(회신 대기) → `intake.replied`/`intake.closed`. 상태는 이벤트를 접어 계산한다(`jc-server/src/intake.rs`).
- **컨텍스트를 작게 옮긴다** — 카드로 만들 때 원문 전체 대신 짧은 brief + done_when + 원문 링크만 카드 본문에 넣는다. 워커는 원문이 필요하면 링크를 연다.
- **오케스트레이터** — `intake.received`가 깨우기 사유이고, MCP 도구 `intake_list`·`intake_get`·`intake_triage`로 분류할 수 있다.
- **칸반** — 왼쪽 "수집"(바깥·들어온 일), 가운데 단계 열(안쪽·코드), 오른쪽 "회신 대기"(바깥·돌려줄 일)의 세 구역으로 두 사이클을 한 화면에 보인다.

### 커넥터 (MCP)

출처마다 MCP 서버(stdio)를 하나씩 띄워 가져오기 도구를 부르고, 결과를 필드 경로로 수집 항목에 대응시킨다(`jc-server/src/connectors.rs`). 설정은 `.jadecode/connectors.toml`(권한 0600)에만 있고, RPC 응답에서는 비밀 값이 가려진다. 서버는 10초마다 확인해 연결마다 `interval_sec`(최소 15초) 간격으로 동기화한다(`JADECODE_NO_CONNECTORS=1`이면 끈다). 답장은 사람이 앱에서 승인해 보낼 때만 `reply` 도구로 나간다. 커넥터 MCP 서버는 도구 환경과 그 커넥터의 `[connector.env]`만 받고 자기 프로세스 그룹에서 돈다(서버의 API 키는 없다, [자식 환경](#자식-환경)). 시험·가져오기·답장이 실패하면 `test_failed`·`fetch_failed`·`reply_failed` 거절의 `data`(동기화 결과와 상태에도)에 실패 종류 `kind`(`not_found`·`permission_denied`·`spawn_failed`·`timeout`·`closed`·`mcp_error`·`tool_failed`·`other`)와 실행 명령 `command`를 싣는다. 앱은 이 두 칸으로 한국어 글을 만들고(`view_model::connector_error_text`, 예: `npx 명령을 찾지 못했습니다 · Node.js를 설치하세요`), 종류가 없는 예전 서버면 원문을 보인다.

첫 프리셋은 Slack(`@modelcontextprotocol/server-slack`, Node.js 필요)이다. 다른 출처는 `custom`으로 직접 적는다.

```toml
[[connector]]
name = "mail"
project = "web"
preset = "custom"
command = "npx"
args = ["-y", "some-mail-mcp"]
interval_sec = 120
[connector.env]
MAIL_TOKEN = "…"
[connector.fetch]
tool = "list_unread"          # 가져오기 도구
args = { limit = 20 }
items = "messages"            # 결과 JSON에서 목록 경로
id = "id"                     # 항목별 필드 경로
title = "subject"
body = "snippet"
from = "from"
url = "https://mail.example/{id}"
skip_if = ""                  # 이 필드가 있으면 건너뜀(예: 봇 메시지)
[connector.reply]             # 선택: 없으면 답장 불가
tool = "send_reply"
args = { message_id = "{id}", text = "{text}" }
```

RPC: `intake.add|list|get|triage|close|reply|sync_github`, `connectors.list|presets|save|remove|sync|test`.

## 프로토콜 한 곳

이벤트 종류와 본문, RPC 메서드와 인자·결과·오류를 `crates/jc-core/src/proto`에 하나만 둔다. 서버·CLI·MCP·pi 확장·앱·e2e가 모두 이 정의를 쓰고, 선 이름과 기존 종류의 일지 바이트는 예전 그대로다.

| 파일 | 내용 |
|---|---|
| `proto/kind.rs` | 종류 표(`kind::ALL`): 이름, 쓰는 쪽 등급(`writer`), 깨우기(`wakes`), 대화 미리보기·스레드·묶음·이름표. 등록하지 않는 시험용 종류는 `TEST_ONLY`, 기본 종류는 `DEFAULT_APPEND`(`msg`) |
| `proto/body/` | 종류별 본문 형(`EventBody`). 서버가 쓰는 본문은 이 형으로 만든다. `events.append`·`card.append_event`로 들어온 본문이 형과 어긋나면 막지 않고 `server.stats`의 `malformed_bodies`로 센다 |
| `proto/method.rs` | 메서드 표: 이름·인자 형·결과 형·사람만·기다림(`Wait`). `Method::ALL`이 `server.info` 순서이고, 서버 분배는 `for_each_method!`로 이 표를 펼친다 |
| `proto/params.rs` | 메서드별 인자·결과 형과 인자 칸 설명(`server.info`의 `params`). 모르는 칸은 거절하지 않는다 |
| `proto/error.rs` | 오류 코드(`-32700`·`-32600`·`-32602`·`4000` 등), 거절 이유(`data.reason`), `error_text`. 앱은 코드·이유 이름을 보이지 않고 이유를 한국어로 옮긴다(`view_model::rpc_error_text`). 단계 거절(`stale`·`not_on_path`·`path_end`)은 `data.stage`(`stale`은 `expected`도)를 싣는다 |
| `proto/status.rs` | 카드 상태, 보고 상태, 인스턴스 상태, 역할 등 문자열 값 |

`tests/proto_registry.rs`가 선 이름을, `tests/journal_compat.rs`가 일지 줄 바이트를 고정한다. 골든 시험은 `cargo test -p jc-core --features test-preserve-order`로 키 순서를 지키는 모드에서도 돈다(`tools/gate.sh`, CI).

### 다시 흩어지지 않게 (린트)

- `crates/jc-core/tests/proto_lint.rs`: `crates/*/src`에서 `jc-core/src/proto` 밖, `#[cfg(test)]` 앞에 등록된 종류나 메서드와 같은 따옴표 글이 있으면 실패한다. 새 종류·메서드는 표에 넣고 상수로 쓴다.
- `crates/jc-e2e/tests/scenario_names.rs`: `scenarios/*.toml`의 종류(`kind`, `wait.kind`)와 메서드(`rpc`, `cli = ["rpc", "<m>"]`), MCP 도구 이름(`mcp`), `tools/*.sh`·`tools/*.py`의 `rpc <m>`과 `"kind": "<k>"`가 표(와 `TEST_ONLY`)에 있는지 본다.

둘 다 `cargo test --workspace`에 든다.

### RPC 클라이언트 하나 (`jc-rpc`)

CLI·`jadecode-mcp`·앱·e2e 하니스·서버 통합 시험이 같은 클라이언트를 쓴다. 요청 id 맞추기, 호출 도중 온 알림 모으기, 한도, 오류 서식이 한 곳에 있다. 동기 코드는 `BlockingClient`(런타임은 처음 한 번 만들고 호출마다 연결을 연다), 비동기 코드는 `Client`를 쓴다.

서버 찾기(`Endpoint::discover`)는 모든 클라이언트가 같다.

1. `JADECODE_SOCKET`
2. `.jadecode/server.json`: 서버가 연 `socket`, 없으면 TCP `endpoint.addr` + `endpoint.token`(`Authorization: Bearer`)
3. `jc_core::workspace::default_socket`: `.jadecode/jadecode.sock`, 100자를 넘으면 사용자 전용 폴더의 해시한 짧은 경로

예전에는 앱이 마지막에 `.jadecode/jadecode.sock`을 고정으로 써 긴 경로의 서버를 못 찾았고, CLI는 `server.json`과 `JADECODE_SOCKET`을 보지 않았고, e2e는 경로를 고정했다. 어느 클라이언트도 TCP + 토큰으로 붙지 못했다. 다른 점은 세 군데만 남는다.

- CLI: `--socket <p>`가 먼저다. `server.json`의 TCP 주소는 `--tcp`를 줄 때만 쓴다(토큰은 에이전트도 읽는다, [사람만 하는 일](#사람만-하는-일)).
- `jadecode-mcp`·pi 확장: 서버가 띄울 때 넘긴 `--socket`을 쓴다.
- e2e 하니스: 자기가 띄운 서버만 보도록 `JADECODE_SOCKET`을 보지 않는다(`server.json` → 기본 소켓).

응답 대기 한도(`Timeout::for_method`). 붙기와 WebSocket 인사도 한도 안에 든다.

- `JADECODE_RPC_TIMEOUT`(초)을 분명히 정하면 모든 메서드에 그 값을 쓴다. `0`은 끝없이. pi 확장은 호출마다 이 값을 넘겨 자기 한도(보통 30초, 권한 1560초)를 지킨다.
- 정하지 않았거나 숫자가 아니면 메서드 표의 기다림을 따른다. 보통 30초. `permission.request`는 사람 답을 기다리므로 1560초(서버 처리 상한 25분 + 1분, CLI 무응답 중단 1800초보다 짧다). 바깥 서비스를 부르는 `intake.sync_github`·`connectors.sync`·`connectors.test`는 보통의 10배(300초). `card.advance`와 `instance.start`는 끝없이 기다린다(단계 명령과 새 워크트리의 셋업 명령은 서버가 `timeout_sec`로 끊는다. 부른 쪽이 먼저 끊으면 서버는 일을 마쳤는데 부른 쪽은 실패로 안다).

예전에는 CLI만 30초 한도가 있어 pi의 권한 요청이 30초 뒤 거절로 끝났고, MCP와 e2e는 멈춘 서버를 끝없이 기다렸다.

### 에이전트의 말 (`msg.post`)

MCP 도구 `report`·`ask`·`propose`·`error`·`escalate`·`ack`·`send`·`reply`와 pi 확장의 `jadecode_report`·`jadecode_ask`·`jadecode_propose`는 `msg.post {msg}`로 말의 내용만 보낸다(`msg.kind`로 갈린다). 서버가 연결의 프로세스에서 말한 인스턴스를 찾아(찾지 못하면 `instance` 거절)

- `actor {role, instance, card}`를 붙이고(부르는 쪽이 적은 `actor`는 무시한다),
- 주제를 정하고(자기 카드 주제, 카드가 없으면 프로젝트 주제. `reply`·`instruction`은 받는 인스턴스에 먼저 전하고 받는 쪽 주제),
- `report`면 카드 상태 칸을 바꾼다(`done` → `waiting_human`, `blocked` → `blocked`, `progress` → `working`).

그래서 본문 모양을 아는 곳은 서버 하나다. 예전에는 MCP와 pi가 따로 본문을 만들고 상태 칸을 따로 바꿨다(pi는 TS 안에 상태 대응표가 있었다).

### 자식 환경

에이전트, 단계 명령, 워크트리 셋업 명령, 커넥터 MCP 서버, `--version` 확인(아래 표의 다섯 가지)은 `jc_driver::sys::isolated_command`로 빈 환경에 고른 변수만 넣고 새 프로세스 그룹에서 띄운다(S1·S4). 끝낼 때는 그룹째 치워 자손이 남지 않는다.

| 자식 | 환경 |
|---|---|
| 에이전트(claude·opencode·omp·pi) | `sys::child_env`: 화이트리스트(`HOME`·`PATH`·`LANG`·`USER`·`SHELL`·`TERM`·`TMPDIR`) + 인증 변수(`AUTH_ENV`) + 봇 정의의 `env` + 서버가 정한 값 |
| 에이전트(codex·일반 ACP) | `sys::agent_env(auth=false)`: 화이트리스트 + 프록시·CA(`NETWORK_ENV`) + 프리셋 목록(codex: `CODEX_API_KEY`·`OPENAI_API_KEY`·`CODEX_HOME`) + 봇 정의의 `env` + 서버가 정한 값. 인증 변수는 적은 것만 |
| 단계 명령(`policy/stages.toml`) | `sys::tool_env`: 화이트리스트 + 빌드 도구(`CARGO_HOME`·`GOPATH`·`JAVA_HOME`·`VIRTUAL_ENV`·`CC` 등) + 네트워크(`HTTP(S)_PROXY`·`NO_PROXY`·CA 파일) + `LC_*` + 그 단계의 `env` 목록 |
| 워크트리 셋업 명령(`[worktree] setup`) | `sys::tool_env`(더 넘기는 변수 없음) |
| 커넥터 MCP 서버 | `sys::tool_env` + 그 커넥터의 `[connector.env]` |
| `--version` 확인 | `sys::tool_env` |
| 카드 PR의 `git`·`gh`(`jc-server/src/pr.rs`) | `sys::git_env`: `tool_env` + git·gh 인증(`GIT_AUTH_ENV`: `GH_TOKEN`·`GITHUB_TOKEN`·`GH_HOST`·`GH_CONFIG_DIR`·`XDG_CONFIG_HOME`·`SSH_AUTH_SOCK`·`GIT_SSH_COMMAND`·`GIT_CONFIG_GLOBAL`·작성자 이름과 메일 등) + 묻지 않기(`GIT_TERMINAL_PROMPT=0`·`GH_PROMPT_DISABLED=1`). 에이전트 API 키는 없다 |

그 밖의 자식은 아직 서버 환경을 그대로 물려받는다: `git`(워크트리 열기·정리, `jc-server/src/worktree.rs`·`worktree_life.rs`), `gh`(`intake.sync_github`), 리눅스 밖에서 부모 pid를 보는 `ps`(`jc-server/src/caller.rs`). 이들에게는 서버의 API 키와 세션 변수가 보인다.

도구 환경에는 에이전트 API 키가 없다. 단계 명령에 키가 필요하면 `stages.toml`의 그 단계에 `env = ["이름"]`으로 적는다. 부모 Claude Code 세션 변수(`CLAUDECODE*`·`CLAUDE_CODE_*`, 인증 변수는 빼고)는 어디에도 넘기지 않고, `env`에 적으면 `exit_config`로 거절한다. 예전에는 단계 명령과 커넥터가 서버 환경을 통째로 물려받아 서버의 API 키와 세션 변수가 그대로 보였다.

## 단계 종료 조건과 사람만 하는 일

카드를 다음 단계로 옮기기 전에 서버가 지금 단계의 종료 조건을 확인한다(기준 C1). 조건은 사람만 고치는 `policy/stages.toml`에 둔다. 프로젝트 폴더(`work/`)에 두면 봇이 파일을 고쳐 관문을 풀 수 있기 때문이다. `jadecode init`은 모두 주석인 예시를 쓴다. 기본으로는 관문이 없고, 조건이 없으면 `card.advance`는 예전과 똑같이 움직인다(`jc-server/src/stages.rs`).

```toml
[stage.verify]                     # 모든 프로젝트
exit = [ { command = "cargo test", timeout_sec = 600 } ]
env = ["DATABASE_URL"]             # 명령에 더 넘길 서버 환경변수(선택)
[stage.pr]
exit = [ { human = true } ]
[project.api.stage.implement]      # 프로젝트 api에서는 stage.implement 대신 이것
exit = [ { report = "done" }, { review = "reviewer" } ]
```

- `command` — 카드 작업 폴더(첫 레포 워크트리, 없으면 카드 폴더)에서 `sh -c`로 돌린다. 종료 코드 0이면 통과. 시간 상한 기본 600초, 넘기면 프로세스 그룹째 죽인다. 출력 끝 2KB를 남긴다. stdin은 비어 있고, 환경은 도구 환경과 그 단계의 `env` 목록뿐이다([자식 환경](#자식-환경)).
- `env = ["이름", …]` — 단계 항목에 두는 선택 칸. 서버 환경에서 명령에 더 넘길 변수 이름이다(`DATABASE_URL`, 테스트용 토큰 등). 프로젝트 항목(`[project.<p>.stage.<s>]`)이 전역 항목을 대신하면 `env`도 그 항목의 것만 쓴다. 이름이 아닌 값(`A=B`, 빈 글, 배열이 아님)과 부모 Claude Code 세션 변수(`CLAUDECODE*`·`CLAUDE_CODE_*`, 인증 변수는 빼고)는 `exit_config`로 거절한다. 서버에 없는 변수는 그냥 빠진다.
- `report` — 카드가 지금 단계에 들어온 뒤(마지막 `card.stage_changed`, 없으면 `card.created`) 그 상태의 보고가 있으면 통과.
- `review = "<봇>"` — 같은 기간에 이 카드에서 그 봇으로 띄운 인스턴스(카드 주제의 `instance.started`, 그 `bot`)가 `msg.report_done`을 남겼으면 통과. 다른 카드나 앞 단계에서 띄운 리뷰 봇은 세지 않는다. 같은 id를 다시 띄울 수 있으므로 보고 바로 앞의 마지막 `instance.started`로 봇을 정한다(보고 뒤에 같은 id로 띄운 리뷰 봇, 리뷰 봇이 끝난 뒤 같은 id로 띄운 다른 봇의 보고는 세지 않는다).
- `human = true` — 같은 기간에 그 단계의 `card.approved`가 있으면 통과. `card.approved`는 사람만 부를 수 있는 `card.approve`로만 생긴다.

`card.advance`는 앞으로 옮길 때만 확인한다. 하나라도 못 채우면 옮기지 않고 `card.exit_checked {stage, ok:false, results}`를 남긴 뒤 이유 `exit_unmet`으로 거절한다. 메시지에 못 채운 조건이 적히고, 오류 `data.results`에 조건별 결과가 있다. 통과하면 `card.exit_checked(ok:true)`를 남기고 확인한 단계에서만 옮긴다(그새 다른 이동이 있었으면 `stale`). 조건이 있는 단계를 `to`로 건너뛰는 이동은 거절하고, 뒤로 옮기는 것은 막지 않는다. `stages.toml`이 깨져 있으면 관문을 여는 대신 `exit_config`로 거절한다. `card.exit_status`는 명령을 돌리지 않고 조건 목록과 지금 상태를 돌려준다(명령은 이 단계의 마지막 `card.exit_checked` 결과, 없으면 "not run"). CLI는 `jadecode card approve <card> [note]`, `jadecode card gates <card>`.

앱(`jc-client`)은 카드 패널의 단계 진행선 아래에 지금 단계의 조건을 점검표로 그린다(`card.exit_status`, 결과 형은 `jc_core::proto::params::CardExitStatusResult`). 줄마다 통과·대기·실패·아직 안 돌림과 종류(명령·완료 보고·리뷰·사람 승인), 상태 설명을 보인다. 명령 결과는 서버의 영어 설명(`exit 1`, `timed out after 600s`, `failed to start: …`)을 셋업 명령과 같은 짧은 한국어로 옮기고(`view_model::run_result_text`), 실패한 명령은 출력 마지막 줄을, 시작하지 못한 명령은 io 오류 종류(`error_kind`)의 까닭을 한 줄 덧붙인다. 일지 조건은 `받음`·`승인됨`으로 적고 일지 번호는 붙이지 않는다. 조건이 없으면 그리지 않고, 모두 채웠으면 한 줄로 접는다. 못 채운 조건이 있을 때 채운 줄이 둘 이상이면 한 줄 요약(`✓ 명령 · 완료 보고`)으로 접어 패널을 덜 차지한다(`view_model::gate_lines`). 사람 승인이 남았으면 그 줄에 "승인하기" 단추가 붙는다(`card.approve`). 보내고 답이 올 때까지는 "승인 중…"으로 막아 두 번 보내지 않는다. 명령 말고도 못 채운 조건이 있으면 "다음 단계"를 흐리게 그리고 남은 수를 붙인다. 읽어 둔 목록이 낡았을 수 있으므로(예: 사람이 `stages.toml`을 고치면 이벤트가 없다) 누르는 것은 막지 않는다. 서버가 다시 확인하고, 거절하면 점검표도 다시 읽는다. `exit_unmet` 거절은 오류 글 대신 못 채운 조건을 알린다(`board::exit_unmet`, `view_model::refusal_text`). 점검표는 카드를 고를 때와, 고른 카드 주제에 조건을 바꿀 수 있는 이벤트(`card.exit_checked`·`card.approved`·`card.stage_changed`·`card.reconciled`·`msg.report`·`msg.report_done`·`instance.started`, `view_model::gate_refetch`)가 올 때만 다시 읽는다. 읽는 중에 또 오면 끝난 뒤 한 번만 더 읽는다. 읽기는 한 번에 하나라서, 동작 스레드는 연결 실패·패닉으로 끝난 읽기에도 늘 답(`GateFailed`)을 보내 다음 읽기가 막히지 않게 한다. 마지막 확인(`card.exit_checked`)에서 사람 승인이 빠진 카드는 승인하거나 단계가 바뀔 때까지 확인 요청에 "단계 승인"으로 올라오고(`view_model::gate_waits`, <kbd>A</kbd> 승인, 아래 입력칸에 쓴 말은 승인 메모, <kbd>D</kbd>는 승인하지 않고 봇에게 말하는 칸으로), 보드에서 "확인 필요"로 묶인다. 스냅숏은 카드마다 기다리는 마지막 확인을 최근 일지와 따로 둔다(`BoardSnapshot::gate_checks`): 출력이 쏟아져 최근 일지 1,000건에서 밀려나도 받은함에서 빠지지 않는다. 다만 연결할 때 읽는 꼬리(200건)보다 오래된 확인은 모르므로, 그 전에 막힌 카드는 다시 확인될 때까지 카드 패널에만 보인다. 확인 요청의 점검표는 카드 패널이 같은 카드·단계를 읽어 두었으면 그 목록을, 아니면 마지막 확인 결과를 "N분 전 확인한 결과"라고 적어 보인다.

`card.approved`는 오케스트레이터를 깨운다(사람이 승인했으니 카드를 옮기면 된다). `card.exit_checked`는 깨우지 않는다. 거절은 `card.advance`를 부른 쪽이 응답으로 바로 받고, 오케스트레이터 자신의 거절로 다시 깨우면 같은 이동을 되풀이하는 고리가 생긴다.

### 사람만 하는 일

`permission.resolve`, `intake.reply`, `connectors.save`, `connectors.remove`, `card.approve`는 사람만 부를 수 있다(기준 C2, `jc-server/src/caller.rs`). `card.worktree_cleanup`은 누구나 부르지만 `force`(커밋하지 않은 작업도 지운다)는 사람만 쓴다. 에이전트 연결이 `force`를 주면 `human_only`로 거절하고 `security.refused`를 남긴다. 오케스트레이터 정책이 `Bash(jadecode:*)`를 허용하므로, 정책만으로는 오케스트레이터가 `jadecode permission allow <seq>`로 워커나 자기 권한 요청을 승인할 수 있었다. 그래서 서버가 연결 상대를 본다.

- 유닉스 소켓 연결은 상대 pid를 읽는다. 서버 자신(앱이 서버를 품은 경우)이거나 서버 프로세스의 자손이 아니면 사람, 자손이면 에이전트다. 에이전트가 띄운 셸·`jadecode` CLI·`jadecode-mcp`는 모두 서버의 자손이다. 부모는 리눅스에서 `/proc/<pid>/stat`, 그 밖에서 `ps -o ppid=`로 거슬러 올라가고 64단까지 본다(넘으면 에이전트로 본다). pid를 모르면 사람으로 보고 한 번 기록한다.
- TCP 연결도 토큰만으로 사람으로 보지 않는다. 토큰은 `server.json`(0600)에 있어 같은 사용자로 도는 에이전트도 읽을 수 있다. 예전에는 토큰을 낸 TCP 연결을 사람으로 봐서, 에이전트가 토큰을 읽어 TCP로 붙으면 `permission.resolve`·`card.approve`가 통했다(C2 구멍). 이제 서버가 상대 소켓을 가진 프로세스를 찾는다. 리눅스는 `/proc/net/tcp`·`tcp6`에서 로컬 주소가 상대 주소, 원격 주소가 서버 쪽 주소인 소켓의 inode를 찾고 `/proc/<pid>/fd`에서 그 소켓을 연 프로세스를 찾는다. macOS는 `lsof -nP -iTCP@<상대 주소> -Fpn`의 `상대->서버` 줄을 읽는다. 찾은 프로세스 중 하나라도 서버의 자손이면 에이전트, 모두 아니면 사람이다. 찾지 못하면(다른 기계, 다른 사용자, 이미 끝남) 에이전트로 본다(닫힌 쪽으로, 한 번 기록). 거절 기록의 `pid`는 찾은 프로세스다. 시험 `tcp_token_does_not_make_an_agent_human`(서버의 자손으로 띄운 자식 프로세스가 토큰으로 붙는다). `jadecode` CLI는 그래도 `server.json`의 TCP 주소·토큰을 저절로 쓰지 않고 `--tcp`를 줄 때만 쓴다(두 겹).
- 분류는 사람·에이전트를 가려야 할 때(사람만 하는 메서드, 서버 등급 종류·자동 보고·`actor`가 있는 append, `from`이 사람인 `instance.send`, 답장 대상이 있는 `intake.add`) 처음 한 번 하고 연결 동안 기억한다. 에이전트·자유 등급 append는 분류하지 않는다. 사람만 하는 메서드를 에이전트가 부르면 이유 `human_only`로 거절하고 `global` 주제에 `security.refused {method, pid}`를 남긴다.
- 일지 종류마다 쓰는 쪽이 정해져 있다(`jc_core::proto::kind::writer`). `events.append`·`card.append_event`는 이 등급을 본다.
  - 서버 전용(`card.approved`·`card.exit_checked`·`security.refused`): 누가 넣든 `reserved`로 거절한다. 사람 승인을 흉내 내지 못하게 하려는 것이다.
  - 서버(`instance.*`, `card.stage_changed`·`card.status_changed` 등 `card.*` 상태, `permission.*`, `msg.human`, `intake.*`, `project.created`): 사람 연결은 넣을 수 있고(손으로 고치는 길), 에이전트 연결은 `reserved`로 거절한다. 그렇지 않으면 워커가 `instance.started {bot:"reviewer"}`를 꾸며 `review` 조건을 채울 수 있었다. 자동 보고(`msg.report`의 `auto:true`)도 서버가 쓰는 것이라 에이전트 연결이면 거절한다.
  - 에이전트(`msg.report`·`msg.report_done`·`msg.ask` 등)와 자유 메모(`msg`, `card.note`): 누구나.
  - 본문에 `actor`가 있으면(어느 종류든, `null`은 없는 것으로 본다) 에이전트 연결은 자기 인스턴스만 적을 수 있다. `msg.post`처럼 연결의 프로세스로 부른 인스턴스를 찾고, `actor.instance`가 그 id여야 하며 적은 칸(`role`·`card`)도 `msg.post`가 찍을 값과 같아야 한다. 다르거나 부른 쪽이 인스턴스가 아니면 `reserved`로 거절하고 `global` 주제에 `security.refused {method, pid, reason:"reserved"}`를 남긴다. 그렇지 않으면 워커가 진짜 리뷰 봇의 id(`instances.list`·`events.tail`로 보인다)로 `msg.report_done`을 지어 `review` 조건을 채울 수 있었다. 사람 연결은 그대로 넣을 수 있다.
- `instance.send`는 사람 연결이 보낼 때만(`from`이 없거나 `"human"`) `msg.human`을 남긴다. `from`은 부르는 쪽이 정하므로 에이전트 연결이면 무시하고 아무것도 남기지 않는다. 에이전트가 사람 말을 지어내 오케스트레이터를 움직이지 못하게 하려는 것이다.
- 에이전트 연결의 `intake.add`는 `connector`·`raw_id`를 정할 수 없다(`human_only`). 이 둘이 `intake.reply`가 답을 보낼 곳을 정하기 때문이다.
- 에이전트 연결의 `intake.get`·`intake.triage`·`intake.close`는 부른 인스턴스의 프로젝트 수집함에서만 찾는다. 다른 프로젝트 항목은 `not_found`로 거절하고, 인스턴스로 이어지지 않는 에이전트 연결은 `instance`로 거절한다. 예전에는 모든 프로젝트에서 id로 찾아 p1 워커가 p2 항목을 카드로 만들거나 닫을 수 있었다.
- `msg.post`는 말한 인스턴스를 연결의 프로세스로 정한다. 상대 pid부터 부모를 거슬러 올라가(`Peer::ancestor_pids`) 살아 있는 인스턴스의 pid(`instances.list`의 `pid`)를 찾고, 서버가 `actor {role, instance, card}`와 주제를 붙인다. 찾지 못하면 `instance`로 거절한다.
- 프로젝트 이름은 slug 규칙을 따른다: 영문·숫자로 시작하고 영문·숫자·`_`·`-`만, 128자 이내(`jc_core::names::check_project`). 이름이 주제·환경 변수·프롬프트로 흘러가므로 경로 칸보다 좁다. `project.add`는 이름을 `slugify`(영문·숫자는 소문자, 나머지는 `-`)한 뒤 맞지 않으면 거절하고, `project`를 받는 다른 메서드(`cards.list`, `card.add`, `intake.*`, `connectors.save`)는 바꾸지 않고 `-32602`로 거절한다.

한계: 이 장치는 지시를 따르는 에이전트가 자기 요청을 승인하는 것을 막는다. 일부러 서버의 프로세스 트리에서 빠져나가는 프로세스(이중 fork 뒤 init에 입양되기, launchd·systemd에 맡기기)는 막지 못하고, 범위 밖이다. `review` 조건은 보고의 `actor`로 리뷰 봇을 찾는다. 에이전트 연결이 넣는 `actor`는 부른 인스턴스로 강제하므로(위) 워커가 리뷰 봇인 척할 수 없다. 다만 에이전트도 `instance.start`로 리뷰 봇을 띄우고 `instance.send`로 말을 걸 수 있으므로, 리뷰가 독립적인지는 리뷰 봇이 워커의 지시를 따르지 않는 데 달려 있다. `report` 조건은 누가 보고했는지 보지 않으므로 카드의 어느 에이전트든 채울 수 있다. 서버가 꺼져 있을 때 CLI의 `card next`는 지금 단계에 종료 조건이 있으면(또는 `stages.toml`을 읽지 못하면) 옮기지 않는다. 조건을 확인할 서버가 없기 때문이다. claude 백엔드는 쓰기 범위를 가두지 않으므로(G9) `policy/`를 쓰지 못하게 막는 것은 아직 권한 정책에 달려 있다.

## 상주 실행(서비스)

기준 C3. 앱이 띄우는 로컬 백엔드는 앱을 닫으면 함께 끝나므로, 워커를 밤새 돌리려면 서버를 따로 띄워야 했다. 이제 워크스페이스 서버를 로그인 서비스로 설치한다(`jc-server/src/service.rs`, CLI `jadecode service`, 앱 설정 → 일반 → 백엔드).

| 운영체제 | 유닛 | 올리기 / 내리기 |
|---|---|---|
| macOS | `~/Library/LaunchAgents/dev.jadewisemann.<id>.plist`(LaunchAgent: `RunAtLoad`, `KeepAlive`의 `PathState`로 `<ws>/jadecode.toml`이 있는 동안만, `ThrottleInterval` 10, `ExitTimeOut` 30) | `launchctl enable` + `bootstrap gui/<uid> <plist>` / (올라가 있으면) `bootout gui/<uid>/<label>` |
| 리눅스 | `~/.config/systemd/user/<id>.service`(`XDG_CONFIG_HOME` 따름. `ConditionPathExists=<ws>/jadecode.toml`, `Restart=on-failure`, `RestartSec=10`, `KillMode=mixed`, `TimeoutStopSec=30`, `SuccessExitStatus=130 143`, `WantedBy=default.target`) | `daemon-reload` + `enable --now` / `disable --now` + 파일 삭제 + `daemon-reload` |

- **이름**: `<id>` = `jadecode-<폴더 이름 소문자 16자>-<정규화한 루트 경로 sha256 앞 12자>`(`service::service_id`). 같은 폴더는 늘 같은 서비스, 이름만 같은 다른 폴더는 다른 서비스다.
- **명령**: 지금 `jadecode`의 절대 경로로 `server --root <ws>`. 작업 폴더는 루트, 출력(표준 출력·오류)은 `<ws>/.jadecode/logs/server.log`. 환경은 `JADECODE_SERVICE=<id>`와 설치할 때의 `PATH`·`LANG`뿐이다(API 키 등은 넣지 않는다. 유닛 파일은 평문이다). 서버는 `JADECODE_SERVICE`를 읽고 바로 환경에서 지운다(`service::take_service_env`): 자식(에이전트, 단계 명령, git)이 물려받아 제가 띄운 서버를 서비스라고 적지 않게.
- **워크스페이스를 지우면**: 유닛은 `jadecode.toml`이 있는 동안만 서버를 (다시) 띄운다. 지우거나 옮긴 뒤 `open_root` 실패를 10초마다 되풀이하지 않는다. 남은 유닛은 `service uninstall --root <옛 경로>`(폴더가 없으면 부모만 정규화해 같은 이름을 낸다, `service::canonical_root`)나 `service list`(유닛 폴더의 `jadecode-*`를 읽어 `WorkingDirectory`와 워크스페이스가 남았는지 보인다) → `service uninstall --id <id>`로 치운다. 워크스페이스를 요구하는 것은 `install`뿐이다.
- **로그 돌리기**: 서비스로 뜬 서버는 시작할 때 로그가 8MiB(`LOG_MAX_BYTES`)를 넘으면 `server.log.1`로 복사하고 비운다. 서비스 관리자가 연 서술자는 `O_APPEND`라 비운 파일 앞에서부터 이어 쓴다. 오래 도는 서버는 다시 뜰 때까지 돌리지 않는다.
- **글은 순수 함수**: `Spec::unit_text`(`plist_text`·`systemd_text`)가 값만으로 글을 만든다. XML은 `&<>"'`를, systemd는 따옴표 인자 안의 `\`·`"`·`%`·`$`를 옮겨 적는다. 따옴표 없이 쓰는 경로(`WorkingDirectory=` 등)에 줄바꿈이 들어가면 지시어를 끼워 넣을 수 있으므로, 루트·실행 파일·환경에 제어 문자가 있으면 설치를 거절한다(`service::check`). 골든 시험은 `crates/jc-server/tests/golden/service.{plist,unit}`.
- **부르기는 주입**: `launchctl`·`systemctl`은 `service::Runner`로만 부른다. `SystemRunner`가 실제로 부르고, `DryRun`은 명령을 모아 두고(답은 시험이 정한다) 성공으로 답한다. `JADECODE_SERVICE_DRYRUN=1`이면 CLI와 앱이 `DryRun`을 써서 `dry-run: <명령>`만 찍는다. `JADECODE_SERVICE_PLATFORM=launchd|systemd`로 플랫폼을 정할 수 있다(리눅스에서 plist 길을 시험할 때). 시험은 실제 서비스 관리자를 부르지 않는다.
- **다시 설치**: 유닛 글이 같고 이미 올라가 있으면 아무것도 하지 않는다. 글이 바뀌었으면 새 글을 쓰고 launchd는 `bootout` 뒤 `bootstrap`(막 내린 서비스는 잠시 다시 못 올리므로 400ms 간격으로 5번 더 해 본다), systemd는 `restart`. 없는 폴더(`LaunchAgents`, `systemd/user`, 로그 폴더)는 만든다. 루트에 `jadecode.toml`이 없거나 실행 파일이 절대 경로로 없으면 아무것도 쓰지 않고 거절한다.
- **내리기**: launchd는 올라가 있을 때만 `bootout`하고, systemd는 `disable --now`. 이 부르기가 실패하면(사용자 버스가 없음 등) 유닛 파일을 남기고 오류를 낸다(서버가 계속 도는데 지웠다고 하지 않게). 유닛 파일이 없으면 오류가 아니다.
- **상태**: `launchctl print gui/<uid>/<label>`의 `state`·`pid`, `systemctl --user show -p UnitFileState -p ActiveState -p MainPID`. `Status::starting`은 곧 다시 띄울 서비스다(launchd: 올라가 있는데 안 돎, systemd: `activating`). `jadecode service status`는 여기에 `server.json`과 실제 연결로 지금 답하는 서버(이 서비스, 다른 서비스, 직접 띄운 서버 또는 앱의 로컬 백엔드)를 덧붙인다. `service logs [-n N]`은 로그 끝 N줄(기본 50, 끝 256KB만 읽는다).
- **정상 종료**: 서버는 SIGTERM을 받으면(`serve_until`의 `shutdown_signal`) 인스턴스를 프로세스 그룹째 멈추고, 쓰기 스레드가 남은 줄을 확정·색인을 clean으로 닫고, 자기 `server.json`·소켓을 지운 뒤 143으로 끝난다. 유닛은 그 시간을 30초까지 주고 그 뒤에야 SIGKILL을 보낸다. systemd는 `KillMode=mixed`라 SIGTERM은 서버에만 가고 에이전트는 서버가 거둔다.
- **두 번째 서버**: 쓰기 잠금(`.jadecode/writer.lock`)을 못 잡으면 `Store::open`이 `jc_core::store::WriterLocked`로 실패한다. 이것은 소켓을 열기 전이라 먼저 돌던 서버의 소켓·`server.json`은 그대로다. `jadecode server`는 이 오류를 가려 "이미 서버가 돈다(서비스 이름·pid·주소)"를 찍고 75(EX_TEMPFAIL)로 끝난다. 서비스 관리자는 10초 뒤 다시 띄우므로 직접 띄운 서버나 앱의 로컬 백엔드가 끝나면 서비스가 이어받는다.
- **서비스 표시**: 서버는 `ServerConfig::service`(CLI는 `JADECODE_SERVICE`에서 읽는다)를 `server.json`의 `service`에 남긴다. 일지·RPC는 바뀌지 않는다.
- **앱**(`jc-client::local`): 떠 있는 서버가 있으면 늘 붙고(`local::pick`), `server.json`에 `service`가 있으면 `BackendKind::Service`, 없으면 `External`이다. 붙은 서버는 앱을 닫아도 멈추지 않는다(정상 종료·인스턴스 멈춤은 이 프로세스의 로컬 백엔드만). 사이드바 아래 연결 표시가 `서비스`·`서버`·`로컬 백엔드`를 보인다. 설정 → 일반 → 백엔드는 지금 붙은 백엔드, 서비스 상태(`백그라운드 서비스 · 실행 중`, 흐린 줄에 서비스 관리자와 pid), 설치됐으면 로그 경로와 "서비스로 설치"/"서비스 제거" 단추를 보인다. 단추는 CLI와 같은 `jc_server::service`를 부르고(셸 명령을 만들지 않는다), 유닛이 돌릴 실행 파일은 앱과 함께 깔린 `jadecode`(`JADECODE_BIN` → 앱 옆 → PATH)다.
  - 로컬 백엔드로 돌던 앱에서 설치하면: 끊겼을 때 로컬 백엔드를 다시 띄우지 않게 막고(`Backend::embed`), 로컬 백엔드를 정상 종료해 쓰기 잠금을 넘긴 뒤 설치한다. 서비스는 같은 기본 소켓을 열므로 구독은 2초 주기 다시 붙기로 서비스에 붙는다. 설치가 실패하면 로컬 백엔드를 다시 띄울 수 있게 둔다. 돌던 워커는 멈춘다(화면에 미리 적는다).
  - 서비스에 붙은 앱에서 제거하면: 서비스가 멈춘 뒤 다시 붙을 때 로컬 백엔드를 띄운다.
  - 앱을 열 때 서버가 안 붙는데 이 워크스페이스의 서비스가 돌거나 곧 다시 뜨면(`Status::up_or_coming`, 유닛 파일이 없으면 서비스 관리자를 부르지 않는다) 로컬 백엔드를 띄우지 않고 최대 15초 기다려 붙는다(`Pick::Wait`). 재시작 간격에 앱을 열어 잠금을 잡고, 서비스가 앱을 닫을 때까지 75로 물러나는 일을 막는다.
  - 서비스·직접 띄운 서버에 붙어 있다가 끊기면 2초마다 다시 붙어 보고, 3번(`TAKEOVER_MISSES`) 못 붙었는데 서비스가 돌지도 곧 뜨지도 않고 소켓도 답하지 않으면 로컬 백엔드로 이어 간다(`local::take_over`, `Backend::revive(misses)`). CLI로 서비스를 지웠거나 직접 띄운 서버가 끝난 경우다. 서비스가 잠시 재시작하는 동안에는 가로채지 않는다.
- **시험**: 단위(유닛 골든, 이스케이프, 제어 문자 거절, 상태 출력 읽기·재시작 간격, 다시 설치·바뀐 유닛·`bootstrap` 다시 해 보기·거절, 관리자 실패 때 유닛을 남김, 지운 워크스페이스의 유닛 찾기·내리기, `WorkingDirectory` 읽기, 환경 지우기, 로그 돌리기, `DryRun` 명령 목록), 서버(`tests/service.rs`: 두 번째 서버는 `WriterLocked`, 첫 서버는 그대로 답함, `server.json`의 `service`), CLI(`jadecode-cli/tests/service.rs`: 임시 HOME과 dry-run으로 설치·상태·다시 설치·제거, 워크스페이스가 아니면 거절, 워크스페이스를 지운 뒤 `list`·`status`·`uninstall --root`·`uninstall --id`, 로그 끝, 실제 `jadecode server --root`가 큰 로그를 돌리고 두 번째 서버를 75로 물리며 SIGTERM에 143으로 끝남), 앱(`local::pick`·`take_over` 표, `jc-client/tests/service_backend.rs`: 가짜 서비스 관리자가 이 프로세스 안에 서비스 서버를 띄우는 동안 로컬 백엔드 → 서비스 → 로컬 백엔드로 넘어감, CLI로 지운 서비스를 3번 뒤 이어받음, 재시작 간격의 서비스를 기다려 붙음).

남은 것: 실제 launchd·systemd에서 돌려 본 적은 없다(이 컨테이너에는 사용자 systemd가 없고 Mac이 없다. `PathState`·`ConditionPathExists`가 재시작을 멈추는지도 실기에서 봐야 한다). 로그는 서비스가 뜰 때만 돌린다. linger는 켜 주지 않고 알리기만 한다. 앱 번들을 옮기거나 지우면 유닛이 옛 경로를 가리키므로 다시 설치해야 한다(`jadecode update`는 같은 경로에 갈아 끼우므로 괜찮다). 로컬 백엔드로 도는 앱이 있을 때 CLI로 서비스를 설치하면 서비스는 앱을 닫을 때까지 75로 물러난다(설치가 알린다. 앱의 설치 단추는 넘겨준다). 서비스에 붙은 앱은 서비스가 재시작하는 동안 "다시 연결하는 중…"으로 기다린다.

## 원격 접속 게이트웨이 (C4)

기준 C4. 휴대폰 브라우저에서 이 컴퓨터의 모든 워크스페이스를 보고 사람 일(권한·질문·단계 승인, 대화, 카드)을 한다. 워크스페이스마다가 아니라 **사용자 하나·컴퓨터 하나에 게이트웨이 하나**다. 코드는 `jc-server/src/gateway/`, CLI `jadecode remote`, 앱 설정 → 원격 접속(`jc-client/src/remote.rs`).

**프로세스.** 게이트웨이는 따로 도는 프로세스다(`jadecode remote serve`). `remote enable`(또는 앱의 켜기)은 `service.rs`의 같은 코드로 사용자 서비스 `jadecode-remote`를 설치한다(`Spec::gateway`: 명령 `remote serve --config <설정 폴더>`, 로그 `remote.log`, `remote.toml`이 있는 동안만 다시 띄움, `service list`에는 나오지 않음). 앱은 게이트웨이를 자식으로 띄우지 않는다. 앱의 내장 서버 아래 자식은 에이전트로 분류되기 때문이다.

**설정 폴더.** `store::Paths::from_env`: macOS `~/Library/Application Support/jadecode`, 그 밖은 `$XDG_CONFIG_HOME/jadecode`(없으면 `~/.config/jadecode`). 앱의 `prefs.json`과 같은 곳이다. 폴더 0700, 파일 0600(`write_private`: 임시 파일 → rename).

| 파일 | 내용 |
|---|---|
| `remote.toml` | `enabled`, `addr`(기본 `127.0.0.1:7391`), `url`(휴대폰이 여는 주소), `roots`(비었으면 `~/jadecode`), `workspace_services` |
| `remote-devices.json` | 기기 id·이름·솔트·`sha256(salt‖secret)`·만든 때·마지막 접속 |
| `remote-pairing.json` | 연결 코드의 솔트·해시·만료(10분). 쓰면 지운다 |
| `workspaces.json` | 워크스페이스 목록(경로·이름·더한 때). `jadecode init`, 앱이 연 워크스페이스, `service install`, 원격으로 만든 것 |
| `remote-state.json` | 떠 있는 게이트웨이의 pid·주소(앱·CLI 상태 표시용) |

워크스페이스 목록에 더해 설치된 워크스페이스 서비스(`service::list`의 `WorkingDirectory`)도 찾아 보탠다. 워크스페이스 id는 정규화한 경로의 해시 앞부분이다(`store::workspace_id`).

**HTTP.** 손으로 쓴 HTTP/1.1(`http.rs`, `httparse`): 연결 하나에 요청 하나, 머리 16KB·본문 64KB 상한, 읽기 시간 상한. 길은 정해져 있다(`api.rs`).

- `GET /` 페이지 하나(`page.html`, 바깥 자원 없음). `POST /api/pair`·`/api/login`·`/api/forget`.
- `GET /api/home`(워크스페이스·상태·기다리는 일 수·허용 폴더), `POST /api/workspaces`(만들기).
- `/api/ws/<id>/`: `start`, `inbox`, `resolve`, `approve`, `answer`, `projects`, `chat`(GET·POST), `board`, `card`, `card/send`, `cards`. 그 밖은 404.

**인증.**

- 연결 코드: 16자(`23456789ABCDEFGHJKLMNPQRSTUVWXYZ`, 80비트), 10분, 한 번. 새 코드를 내면 앞 코드는 무효. 화면(CLI·앱 QR)에만 보이고 저장소에는 솔트 붙인 해시만 둔다. 비교는 상수 시간(`ct_eq`).
- 코드를 낸 휴대폰은 기기 id와 256비트 비밀을 받는다. 쿠키 `jc_d=<id>.<비밀>`(`Path=/api/login`, `HttpOnly`, `SameSite=Strict`, `X-Forwarded-Proto: https`나 `url`이 https면 `Secure`, 400일). 이 쿠키로 `login`해 12시간짜리 세션 쿠키 `jc_s`(`Path=/api`, 메모리에만)와 CSRF 토큰을 받는다.
- 쓰기 요청은 세션 + `X-CSRF` + `X-Jadecode: 1` + JSON + `Origin`이 `Host`와 같음 + `Sec-Fetch-Site`가 `same-origin`/`none`이어야 받는다.
- `Host`가 IP 글자·`localhost`·`*.ts.net`·`url`의 호스트가 아니면 421(DNS 리바인딩).
- 틀린 코드·쿠키는 주소마다 10분에 5번, 전체 30번을 넘으면 429. 보안 사건은 횟수를 제한해 `remote.log`에 한 줄씩 남긴다.
- 응답 머리: CSP(`default-src 'none'`, 페이지 안 스크립트·스타일은 sha256 해시만), `nosniff`, `no-referrer`, `X-Frame-Options: DENY`, `no-store`.
- 기기를 지우면(`remote revoke`, 앱, 휴대폰의 "이 기기 잊기") 그 기기의 세션도 바로 버린다.
- `remote.toml`의 `enabled = false`면 모든 요청에 503.

**에이전트는 못 쓴다.** 루프백에서 온 연결은 상대 소켓의 프로세스를 찾는다(`caller.rs`의 TCP 분류와 같은 길). 그 pid가 게이트웨이 자신의 자손이거나, 알려진 워크스페이스 서버(또는 그 자손)이면 403과 보안 로그. 찾지 못한 pid는 막지 않는다(브라우저·Tailscale·ssh 터널). 어차피 기기 쿠키 없이 할 수 있는 것은 연결 코드 내기뿐이고, 코드는 사람이 화면에서 본다. `jadecode remote`의 바꾸는 명령(`enable`·`pair`·`revoke`·`roots` 등)은 조상에 워크스페이스 서버나 게이트웨이, `jadecode server|remote`, `jadecode-client`, `jadecode-mcp`가 있으면 거절한다(`gateway::inside_agent`).

**워크스페이스 서버에 붙기.** 게이트웨이는 각 워크스페이스의 유닉스 소켓(`endpoint_of`)에 붙는다. 게이트웨이는 서버의 자손이 아니므로 서버는 사람 연결로 본다. 그래서 부를 수 있는 RPC를 고정해 둔다(`ALLOWED_RPC`: `inbox.list`, `permission.resolve`, `card.approve`, `instance.send`, `instance.start`, `instances.list`, `projects.list`, `cards.list`, `events.tail`, `card.add`). 길마다 인자를 다시 만들고 메서드 이름을 받아 넘기는 길은 없다. 사람 행동에는 `remote: {device, name}`을 붙인다(`proto::RemoteFrom`, 없는 칸은 쓰지 않아 예전 일지와 바이트가 같다). 서버는 사람 연결이 준 `remote`만 일지에 남긴다.

- 확인: `inbox.list`(새 메서드, 규칙은 `jc_core::inbox`로 옮겨 앱과 같다). 권한 허용·거절, 단계 승인, 질문 답(그 인스턴스에 `instance.send`).
- 대화: 프로젝트의 오케스트레이터 인스턴스 주제를 `events.tail`로 읽고, 보내기는 `instance.send`(없으면 `instance.start` 뒤).
- 보드: `cards.list`를 단계별로. 카드 대화는 읽기만 하고, 보내기는 그 카드의 봇 인스턴스로.
- 카드 만들기: `card.add`.

**서버 띄우기.** 서버가 안 도는 워크스페이스는 휴대폰에서 "서버 켜기"(`start`). `Launch::Process(exe)`는 `exe server --root <ws>`를 자기 프로세스 그룹으로 띄우고(로그 `<ws>/.jadecode/logs/server.log`) 게이트웨이가 끝날 때 거둔다. `workspace_services = true`면 대신 워크스페이스 서비스를 설치한다. 시험은 `Launch::InProcess`(같은 프로세스 안 서버).

**워크스페이스 만들기**(`create.rs`, 사람 기기만). 이름, 폴더 이름(영문·숫자·`-`·`_`, `.`·`-`로 시작 거절, 64자), 허용 폴더 하나, 시작(빈 git 저장소·복제·git 없이).

- 허용 폴더는 `remote.toml`의 `roots`를 정규화한 것과 글자 그대로 같아야 한다. 대상은 `<root>/<폴더>` 하나뿐이고 이미 있으면 거절한다. 만든 뒤 다시 정규화해 root 아래인지 확인한다(심볼릭 링크로 빠져나가기 거절).
- 복제는 `https://`·`ssh://`·`git@` 주소만, 자격 증명이 든 주소와 `-`로 시작하는 주소는 거절. `git clone`은 `--` 뒤에 주소를 두고, `ext`·`file` 프로토콜과 대화형 인증(`GIT_TERMINAL_PROMPT=0`)을 끄고, 시간 상한을 둔다.
- 뼈대는 `jadecode init`과 같은 `jc_core` 코드, 그 뒤 목록 등록, 서버 띄우기, 새 워크스페이스 일지에 `workspace.created {name, path, clone?, git_init?, remote}`(서버 종류).

**앱.** 설정 → 원격 접속: 켜기·끄기(게이트웨이 서비스 설치·제거), 받을 주소와 휴대폰 주소, 연결 QR(`qrcodegen`, 코드 글자도 함께), 기기 목록·지우기, 허용 폴더 더하기·빼기. 앱은 연 워크스페이스를 목록에 더한다. 스크린샷 투어는 `remote::demo()`를 보인다(`22-settings-remote`). 휴대폰 화면은 `tools/remote-shots.sh`(Playwright, 390×844, 임시 HOME·XDG_CONFIG_HOME).

**시험**(모두 임시 HOME·`XDG_CONFIG_HOME`, 실제 사용자 설정을 건드리지 않는다).

- `jc-server/tests/gateway.rs`: 연결 코드 한 번만, 설정 폴더와 워크스페이스 전체를 훑어 비밀·코드 평문이 없음, 파일 0600; 틀린 코드 429; 세션·CSRF·Host·Origin·CSP; 만들기(허용 폴더 밖, `..`, `../`, `a/b`, `file://`, 자격 증명 주소, 미리 놓은 심볼릭 링크 거절; 올바른 만들기와 `workspace.created`의 `remote`); 새 워크스페이스에서 휴대폰이 카드 만들기 → 보드 → 권한 허용 → 카드 대화 보내기, 일지의 `remote` 표시; 서버 자손 프로세스의 요청 403; 기기 지우기 뒤 401; 정해진 길 밖 404.
- `jc-server` 단위: 게이트웨이 서비스 유닛(`gateway_unit_runs_remote_serve`, dry-run 러너), 기기 비밀은 해시로만 확인, Host 검사, CSP, `ALLOWED_RPC`에 위험한 메서드 없음, 횟수 제한, 기기를 지우면 세션도 끝남, 폴더 이름·복제 주소 검사.
- `jadecode-cli/tests/remote.rs`: dry-run 러너로 `enable`(유닛 파일 `jadecode-remote.service`)·`pair`·`devices`·`revoke`·`disable`, `init`이 목록에 더함, 워크스페이스 서버 아래에서 돈 `remote pair`는 거절.
- `jc-server/tests/instances.rs`: `inbox.list`가 권한 요청을 보이고 `remote` 표시가 일지에 남음.

남은 것: 데스크톱 앱이 다른 컴퓨터의 게이트웨이에 붙는 것(지금은 휴대폰 페이지만. 앱은 원격 워크스페이스를 소켓 백엔드처럼 다룰 수 없어 게이트웨이용 백엔드가 따로 필요하다), 실제 launchd·systemd에서 게이트웨이 서비스 돌려 보기, 휴대폰 페이지의 실시간 갱신(지금은 화면이 보일 때 4초마다 다시 읽는다), 같은 사용자 권한의 프로세스가 설정 파일을 직접 고치는 것은 범위 밖.

## 카드 PR (C6)

`card.pr_open {card, title?, body?, draft?, repo?}`가 카드 브랜치를 올리고 PR을 연다(`jc-server/src/pr.rs`). 카드마다 잠금을 잡고 차례로 한다.

1. 카드의 레포 워크트리를 고른다(`repo`, 없으면 첫 레포). 워크트리가 없으면 `no_repo`. 올릴 브랜치는 카드에 정해진 것(`worktree::branch_for`: 앞머리 `repos[].branch`, 없으면 `jc/<카드>`)뿐이다. 워크트리가 다른 브랜치(기준 브랜치 포함)나 detached HEAD에 있거나, 카드 브랜치가 기준과 같으면 `state`로 거절하고 아무것도 올리지 않는다. 그렇지 않으면 에이전트가 워크트리를 `main`으로 바꿔 커밋한 뒤 PR을 열어 서버가 기준 브랜치에 바로 올리게 할 수 있었다.
2. `gh pr view <브랜치> --json …`으로 이미 열린 PR을 찾는다. 있으면 그것을 돌려준다(`existing:true`). 번호가 기록과 다를 때만 `card.pr_opened`를 다시 남긴다.
3. 기준 브랜치(카드 앞머리 `repos`의 `base` → `origin/HEAD` → `main`·`master`)보다 앞선 커밋이 없으면 `no_commits`로 거절한다. 커밋하지 않은 변경이 있으면 메시지에 적는다.
4. `git push --no-verify -u origin refs/heads/<브랜치>:refs/heads/<브랜치>`(HEAD가 아니라 이름을 정한 refspec, 실패하면 `push_failed`), `gh pr create --head --base --title --body [--draft]`(실패하면 `gh_failed`, 실행 파일이 없으면 `gh_missing`과 `gh auth login` 안내). 두 실패는 `data`에 `command`와 출력 마지막 줄 `stderr_tail`을 싣고, git·gh가 시간 안에 끝나지 않으면 `timeout`(`data`에 `command`·`timeout_sec`)으로 거절한다. 예전 서버는 gh 시간 초과를 `gh_failed`로, git 시간 초과를 내부 오류(-32603)로 냈다. `timeout`을 모르는 예전 CLI·MCP 호출자는 이를 모르는 이유(`Reason::Other`)로 읽으므로, 이유로 갈래를 나누는 쪽은 `gh_failed`와 `timeout`을 함께 본다. 앱은 한국어 머리 뒤에 도구 출력 마지막 줄만 붙인다.
5. 출력의 주소에서 번호를 읽어 `card.pr_opened {number, url, branch, base, repo, draft}`를 남기고, 바로 한 번 상태를 읽는다.

제목은 카드 제목, 본문은 카드 `task.md`의 `## 목표` 절과 마지막 `msg.report_done` 요약, 카드 꼬리표로 채운다. `git`·`gh`는 `isolated_command`(빈 환경 + `git_env`, 새 프로세스 그룹, stdin 없음)로 띄우고 시간 상한(push 120초, gh 60초, 그 밖의 git 20초)을 넘기면 그룹째 죽인다. `gh`는 서버 설정 → `JADECODE_GH` → PATH 순으로 찾는다.

인증 변수(`GH_TOKEN`·`GITHUB_TOKEN`·`SSH_AUTH_SOCK` 등)는 원격에 닿는 `git push`·`git fetch`와 `gh`에만 준다. 브랜치·커밋 수·`status`를 보는 로컬 git은 도구 환경만 받는다. 워크트리와 공유 git 폴더는 에이전트가 쓸 수 있으므로, 서버의 git에는 `GIT_CONFIG_COUNT`로 `core.hooksPath=/dev/null`·`core.fsmonitor=false`·`protocol.ext.allow=never`를 늘 덮어쓴다(명령줄 `-c`와 같은 우선순위이고, `gh`가 띄우는 git에도 간다). 그래서 레포에 심은 `pre-push`·`reference-transaction` 훅이나 fsmonitor는 돌지 않는다. 사람이 둔 훅도 돌지 않으므로 git-lfs 레포는 서버의 push로 LFS 객체가 올라가지 않는다. 레포·워크트리 범위 설정에 명령을 띄우는 키(`core.sshCommand`·`core.askPass`·`core.gitProxy`, `credential.*helper`, `remote.*.uploadpack`·`receivepack`, git-lfs가 아닌 `filter.*`)가 있으면 `state`로 거절한다(`risky_config`). 전역·시스템 설정은 사람 것이라 보지 않는다. 한계: 확인과 실행 사이에 에이전트가 설정을 바꾸는 틈, 그리고 `url.*.insteadOf`처럼 명령을 띄우지 않고 원격만 바꾸는 키는 막지 않는다. 서버 git이 지금도 전체 환경을 물려받는 `worktree.rs`(워크트리 열기)는 이 정리 밖이다.

`card.pr_status {card}`는 `gh pr view <주소> --json number,url,state,isDraft,mergeable,statusCheckRollup,reviewDecision`을 읽어 체크를 통과·실패·진행 중으로 센다(CheckRun은 `status`·`conclusion`, StatusContext는 `state`). 요약(상태·초안·체크 수·리뷰·병합 가능)이 마지막 기록과 다를 때만 `card.pr_status`를 남긴다. 서버는 PR이 열려 있는 카드를 `JADECODE_PR_POLL_SEC`(기본 60초, `0`은 끔)마다 같은 식으로 읽는다. 실패하면 그 카드만 간격을 두 배씩(최대 16배) 늘리고, 병합·닫힘을 기록하면 더 읽지 않는다. 병합을 보고 단계를 옮기지는 않는다. 그런 규칙은 아직 없고, 단계 이동은 종료 조건과 사람·오케스트레이터 몫이다. 두 종류 모두 서버 종류(writer=Server)라 에이전트는 꾸밀 수 없다. `card.pr_opened`는 카드 대화에 남고, `card.pr_status`는 조용하다(오케스트레이터를 깨우지 않는다). `cards.list`의 줄마다 `pr`(두 종류를 접은 `PrInfo`)이 붙는다.

**사람만 하는 일인가.** 아니다. 일을 끝낸 워커가 스스로 PR을 여는 흐름이 흔하고, PR을 여는 것은 되돌릴 수 있다(병합이 아니다). 대신 에이전트 연결은 서버가 띄운 살아 있는 인스턴스여야 하고(`instance`), 워커는 자기가 붙은 카드만, 오케스트레이터는 자기 프로젝트 카드만 다룬다(그 밖은 `not_found`, `pr::agent_may`). 여는 PR은 `draft`와 상관없이 늘 초안이다. 단계는 보지 않는다. 단계 이름은 프로젝트마다 정하는 것이라 "PR 단계"를 서버가 알 수 없다. 병합은 사람이 GitHub에서 한다. 메서드 표에는 `human=false`, 기다림 `Long`(300초)으로 적혀 있다. 에이전트 정책은 여전히 `git push`를 막는다. 브랜치를 올리는 것은 서버다.

앱은 "PR"을 누르면 카드 제목을 채운 확인 줄을 열고, "PR 열기"나 <kbd>Enter</kbd>로 `card.pr_open`을 보낸다(<kbd>Esc</kbd>·"취소"로 닫는다). 답이 올 때까지 "PR 여는 중…"으로 막는다. 열린 PR이 있으면 단추 대신 카드 칸 발과 패널 머리에 `#번호`와 알약을 그리고, 누르면 브라우저로 연다. 주소는 `http(s)://`일 때만 연다(`view_model::pr_link`, 서버도 gh가 준 주소 중 http(s)만 남긴다. `pr::web_url`)(`view_model::pr_pill`·`pr_hint`·`pr_refusal_text`, 스냅숏은 두 종류를 seq 순으로 접는다). 거절 이유마다 할 일을 알린다(커밋하라, 워커를 시작하라, `gh auth login` 등).

시험: 서버 시험 `jc-server/tests/pr.rs`(가짜 `gh` 스크립트 + 로컬 bare 원격: 새 PR, 초안·제목, 기존 PR, 앞선 커밋 없음, `gh` 없음, `gh` 실패·워크트리 없음, 바뀐 요약만 기록, 병합에서 읽기 멈춤, 실패 시 늦춤, 인스턴스가 아닌 에이전트 연결, 카드 브랜치가 아닌 워크트리에서 아무것도 올리지 않음, 카드 브랜치가 기준과 같음, 레포에 심은 훅·fsmonitor가 돌지 않고 명령 설정이 있으면 거절, PR을 연 카드가 끝나면 `cleanup = "on_done"`으로 워크트리가 지워지고 그 뒤에도 상태를 읽음), 순수 함수 단위 시험(에이전트 범위, 위험한 설정, 주소), e2e `card_pr`·`card_pr_agent`(워커가 CLI로 기준 브랜치에 올리기·남의 카드 PR을 시도하면 거절, 자기 카드는 초안)(e2e 서버의 `gh`는 늘 `tools/fake-gh.sh`), 데모 데이터의 PR #42(`tools/demo-seed.py`, 서버 `gh`가 워크스페이스의 가짜일 때만).

남은 것: 병합으로 단계 옮기기, 초안을 리뷰 요청으로 바꾸기, 이미 연 PR에 새 커밋 올리기(`card.pr_open`은 열린 PR이 있으면 푸시하지 않는다), 여러 레포 카드에서 레포를 고르는 화면(RPC의 `repo`만 있다), GitHub 밖의 호스트(`gh`가 지원하는 GitHub Enterprise만).

## 워크트리 수명

카드 워크트리를 열 때 준비하고, 카드가 끝나면 치운다(기준 C10, `jc-server/src/worktree_life.rs`). 설정은 단계 종료 조건과 같은 `policy/stages.toml`에 둔다. 셋업이 명령을 돌리므로 봇이 고칠 수 있는 `work/<p>/project.toml`에는 두지 않는다. `[worktree]`는 모든 프로젝트에, `[project.<p>.worktree]`는 그 프로젝트에서 적은 칸만 바꾼다(단계 항목과 달리 통째로 대신하지 않는다). 없으면 셋업·공유 없음, 정리 안 함이고 예전과 똑같이 움직인다.

```toml
[worktree]
setup = ["pnpm install --frozen-lockfile", ["cargo", "fetch"]]
timeout_sec = 600
setup_required = false
shared = ["node_modules", ".env.local"]
cleanup = "on_done"                  # 또는 "never"(기본)
[project.api.worktree]
setup_required = true
```

- **언제** — `instance.start`가 워커를 띄우기 전에 카드의 레포 워크트리를 열고(`worktree::open_card`) 준비한다. 셋업은 이번에 새로 만든 워크트리, 또는 그 레포의 마지막 `card.worktree_setup`이 실패한 워크트리에서만 돌린다(다음 시작이 다시 시도한다). 카드마다 잠금을 두어 셋업과 정리가 겹치지 않는다. 그래서 `instance.start`는 `card.advance`처럼 끝없이 기다린다(명령마다 서버가 한도를 둔다).
- **셋업 명령** — 항목은 인자 배열이거나 문자열이다. 문자열은 `shlex`로 셸 규칙대로 나눌 뿐 셸로 돌리지 않는다(`&&`·`|`·`$VAR`는 그대로 인자다). 셸이 필요하면 `["sh", "-c", "…"]`로 적는다. `sys::isolated_command`로 워크트리에서, 도구 환경(API 키 없음)·빈 stdin·자기 프로세스 그룹으로 돌리고, 명령마다 `timeout_sec`(기본 600초)을 넘기면 그룹째 죽인다. 명령이 제때 끝나도 그룹에 남은 배경 자손은 죽인다(셋업이 프로세스를 흘리지 않는다). 실패한 단계에서 멈춘다. 출력은 파이프가 아니라 `.jadecode/logs/worktree/<프로젝트>/<카드>/<레포>.log`로 바로 가고(매번 새로 쓴다), 그래서 자손이 출력을 쥐고 있어도 단계는 명령이 끝날 때 끝난다.
- **결과** — `card.worktree_setup {repo, ok, required, steps:[{cmd, exit_code, ms, detail, error_kind?}], shared:[{path, ok, detail, code?}], log}`(서버가 쓴다, 카드 스레드에 보인다). `error_kind`는 명령을 시작·기다리지 못한 io 오류 종류(`not_found` 등), `code`는 공유 경로를 걸지 못한 까닭(`refused_path`·`not_in_main`·`outside_repo`·`tracked`·`outside_worktree`·`exists`·`no_main`·`io`)이다. 화면 글은 클라이언트가 이 칸으로 만들고, 없는 예전 줄은 영어 `detail`을 읽는다. 셋업이 실패해도 워크트리는 지우지 않는다. `setup_required`면 워커를 띄우지 않고 `setup_failed`로 거절한다(메시지에 실패한 명령과 로그 경로, `data`에 첫 실패의 `repo`·`log`). 아니면 워커는 그대로 뜬다. 설정 파일이 깨져 있으면 `exit_config`로 거절한다.
- **공유 경로** — 원본 체크아웃(`project.toml`의 `path`, 없으면 `repository/<레포>`)에 그 경로가 있고 git이 추적하지 않으면 워크트리의 같은 자리에 심볼릭 링크를 건다. 워커를 띄울 때마다 확인하고, 이미 같은 링크면 그대로 둔다. 절대 경로·`..`·`.`·`.git`, 원본에서 레포 밖으로 풀리는 경로(링크된 조상 포함), 워크트리 밖으로 풀리는 자리, 워크트리에 이미 다른 것이 있는 자리는 경로마다 거절하고 결과에 이유를 적는다. 공통 `info/exclude`는 원본 체크아웃과 모든 워크트리가 함께 읽으므로, 원본에서 이미 무시하는 경로(`git check-ignore`)일 때만 `/<경로>`를 한 번 더한다. `node_modules/`처럼 폴더에만 맞는 규칙은 심볼릭 링크를 못 가리므로 이 줄이 링크를 추적하지 않는 파일로 보이거나 `git add -A`로 커밋되는 것을 막는다. 원본의 `git status`는 그대로다(원래 무시하던 경로다). 원본에서 무시하지 않는 경로는 exclude를 건드리지 않고, 그 링크는 워크트리에서 추적하지 않는 파일로 보인다(정리는 링크를 세지 않는다).
- **정리** — `cleanup = "on_done"`이면 서버가 head 알림을 따라가다 카드가 `done`이 되면(`card.status_changed`, 파일을 고쳐 생긴 `card.reconciled`) 레포마다 판단한다. 이미 `done`이던 카드를 고친 것(`from`·`prev.status`가 `done`)은 다시 보지 않는다. 감시는 시작 복구가 남긴 `card.reconciled`부터 보므로 서버가 꺼진 동안 `done`이 된 카드도 정리한다. 카드에 살아 있는 인스턴스(한가한 워커 포함)가 있으면 `running`으로 남기고, 그 카드의 인스턴스가 끝나면(`instance.exited`, 다시 띄우는 `process_end`는 빼고) 카드가 아직 `done`이고 마지막 정리 결과가 `running`일 때 다시 정리한다. 공유 경로 자리에 링크가 아닌 진짜 파일·폴더가 있으면(git이 무시해도, 설정에서 빠져 exclude 표시만 남은 경로도) `dirty`, 공유 링크 말고 커밋하지 않은 변경·추적하지 않는 파일이 있으면 `dirty`, 브랜치의 커밋이 다른 로컬 브랜치나 원격 추적 브랜치 어디에도 없으면(`git rev-list HEAD --not --exclude=<브랜치> --branches --remotes`) `unpushed`, git으로 확인하지 못하면 `error`로 남기고 `card.worktree_preserved {repo, path, reason, detail, trigger}`를 쓴다. `detail`은 영어 한 줄이고, 클라이언트가 한국어 글을 만들도록 있을 때만 `files`(앞 세 개)·`count`·`shared_not_link`(dirty), `branch`·`commits`(unpushed)를 더 싣는다. 정리 결과 줄(`card.worktree_cleanup`)도 같은 칸을 싣는다. 모두 통과하면 공유 링크를 걷고 `git worktree remove`, `git worktree prune` 뒤 `card.worktree_removed {repo, path, forced, trigger}`. git이 지우기를 거절하면(잠긴 워크트리 등) 걷은 링크를 다시 건다. 브랜치는 지우지 않는다.
- **손으로** — `card.worktree_cleanup {card, force?}`(CLI `jadecode card cleanup <card> [--force]`)는 설정과 상관없이 같은 판단으로 정리하고 레포마다 `{repo, removed, reason?, detail}`을 돌려준다. `force`는 `dirty`·`unpushed`를 넘어 `git worktree remove --force`로 지운다(사람만). `running`과 `error`는 `force`로도 넘지 않는다.
- **앱** — 카드 패널의 단계 진행 아래(종료 조건 상자 다음)에 레포마다 마지막 셋업·정리 결과를 한 줄로 보인다(`view_model::worktree_lines`): 셋업 완료(명령 수·걸린 시간·공유 수), 셋업 실패(실패한 명령과 종료 코드·시간 초과, 필수면 "워커를 띄우지 않습니다", 둘째 줄에 로그 경로), 남김(이유, 끝난 카드의 봇 때문에 남겼으면 "봇이 끝나면 다시 정리합니다"), 정리함. 같은 줄이 카드 대화에도 시스템 줄로 남는다.
- **PR과 함께** — PR을 열면 카드 브랜치가 원격에 올라가므로, 커밋하지 않은 변경이 없으면 카드가 끝날 때 워크트리가 지워진다. 그 뒤 PR 상태 읽기(`card.pr_status`, 서버의 주기 읽기)는 워크트리 대신 카드 폴더에서 PR 주소로 `gh pr view`를 부른다. 워크트리를 지운 뒤 PR을 새로 열려고 하면 `no_repo`로 거절한다(워커를 다시 띄우면 워크트리가 다시 열린다).

한계: 정리는 카드가 `done`이 될 때와 손으로 부를 때만 한다. 이 코드에는 카드 보관·삭제가 없어서 그때의 정리도 없다. squash 병합처럼 커밋이 그대로 들어가지 않은 병합은 `unpushed`로 보고 남긴다(잃는 쪽보다 남기는 쪽을 고른다). 앱의 워크트리 줄은 카드 대화 이력(최근 600건)에서 읽으므로, 출력이 아주 많은 카드에서는 오래된 셋업 결과가 밀려 보이지 않을 수 있다. 셋업이 실패했어도 필수가 아니면 워커가 뜨고, 다음 시작마다 셋업을 다시 돈다. 카드 패널의 워크트리 줄은 한 줄이라, 좁은 패널(대화 탭)에서는 긴 이유의 끝이 잘린다(변경사항 탭처럼 넓으면 다 보이고, 아래 자세히 줄은 남는다).

## 명세 대비 남은 것

- **사람 절차 검사** — `policy.toml`의 `human_procedures`(병합·배포 등)는 아직 봇 지침과 `propose`에 맡긴다. 단계 종료 조건과 사람만 하는 RPC는 들어갔다(아래 절).
- **봇 버전 관리(git 커밋)·자기개선(RSI)** — 사용자가 범위에서 뺐다. 봇은 폴더 + 기억(`memory/`)까지만.
- **클라이언트 다음 단계** — 내장 터미널 패널(PTY). (서버가 여는 PR과 체크 알약, 여러 줄 입력, 칸반 끌어 놓기, 데스크톱 알림은 들어갔다.)
- **GPU 프레임 병목** — 이 환경에서 못 잰다(`docs/performance.md` 참고). Mac에서 Metal System Trace로
  재야 한다. 클라이언트 데이터 계층은 이미 고쳤다(스냅숏 869us → 0.025us).
- **재시작 비용** — `Store::open`이 매번 `task.md` 1,000개를 읽어 해시를 비교한다(1.5초).
  mtime/size 선비교로 줄일 수 있다.
- **구독 팬아웃** — 구독자마다 같은 구간을 읽는다. 최근 512건 링버퍼를 공유하면 줄어든다.
- **원격** — 휴대폰 페이지는 들어갔다(위 절, 기준 C4). 데스크톱 앱이 다른 컴퓨터의 게이트웨이에 붙는 것은 아직.
- **터미널로 넘기기(사람 붙기)** — 대화 화면(이벤트 그리기)이 첫 버전, PTY 넘기기는 2차.

## 구현 중 확인 (Mac이 필요한 것)

- `renameat2` 대신 macOS `renamex_np(RENAME_SWAP)` — `store::exchange`가 `false`를 돌려 rename으로 물러난다(동시 편집 보호가 약해짐).
- FSEvents 지연·합침, APFS `fsync` vs `F_FULLFSYNC`.
- 카드 1,000개·이벤트 10만 건 재구성 시간(S5 Linux: 0.46~2.0초).

## CI · 릴리즈

`.github/workflows/ci.yml`(push·PR): 리눅스·macOS에서 server(GPUI 없이)·client(GPUI 포함)
빌드+테스트, fmt+clippy. 다섯 잡 모두 통과(2026-11-11).

`.github/workflows/release.yml`(태그 `v*` 또는 수동): `linux-x86_64`·`macos-aarch64`
바이너리를 아카이브로 만들어 Draft Release에 붙인다(설치 스크립트·체크섬 포함).

- 첫 릴리즈: **v0.1.0-alpha** — `jadecode-v0.1.0-alpha-{linux-x86_64,macos-aarch64}.tar.gz`(12MB/7MB)
- 릴리즈 프로파일에서 debug 심볼을 빼고 strip+thin LTO → 로컬 609MB → 26MB
- GPUI는 `jc-client`의 `ui` feature 뒤에 있다. 기본 빌드는 데이터 계층만이라 X11/Vulkan 없이도 된다.
- CI에서 고친 것: macOS 유닉스 소켓 경로 한도, 테스트 임시 경로 충돌, `/bin/false` 이식성,
  `jc-bench`→`jc-client`(GPUI) 의존으로 인한 링크 실패, `macos-14` 라벨 미지원 → `macos-latest`.

## macOS 앱 번들 (.app)

`tools/make-app.sh`가 `jadecode-client` 바이너리로 `jadecode.app`을 만든다.
`release.yml`의 macOS 잡과 `tools/package.sh`(Darwin에서만)가 같은 스크립트를 부른다.

```
jadecode.app/Contents/
  Info.plist            CFBundleName/DisplayName=jadecode, id=dev.jadewisemann.jadecode,
                        CFBundleExecutable=jadecode-client, CFBundlePackageType=APPL,
                        CFBundleShortVersionString=태그의 숫자 부분, LSMinimumSystemVersion=14.0
  MacOS/jadecode-client 실행 권한 있는 바이너리
  Resources/            아이콘 자리. assets/jadecode.icns 가 있으면 자동으로 넣는다.
```

- **아카이브는 tar.gz 하나로 유지한다.** `.app`은 디렉터리지만 tar는 실행 권한·심볼릭 링크·
  번들 구조를 그대로 보존하고, 이름 규칙(`jadecode-<tag>-macos-aarch64.tar.gz`)도 안 깨진다.
  zip을 따로 내면 사용자가 두 파일을 받아야 하고 체크섬·설치 스크립트도 둘로 늘어난다.
  `install.sh`가 아카이브 안의 `.app`을 `/Applications`로 복사한다(쓸 수 없으면 안내만).
- **`--check` 모드**: 맥이 없어도 번들 구조·실행 권한·`Info.plist`(python3 `plistlib`)를 검사한다.
  CI의 macOS 클라이언트 잡이 빌드 직후 이 검사를 돌린다.
- **버전**: 태그 `v0.1.0-alpha` → `CFBundleShortVersionString` `0.1.0`. Apple은 숫자·점만 받으므로
  `-alpha` 같은 꼬리는 버린다(원래 값이 다르면 로그에 남긴다).
- 이 환경(리눅스 aarch64)에서 확인한 것: `bash -n` 두 스크립트, plist 파싱, 구조 검사,
  GPUI 바이너리가 없을 때 안내 후 종료(코드 3). 맥 실기 실행은 CI에서만 확인된다.

### 서명·공증 (자리만 있음)

지금은 서명하지 않으므로 Gatekeeper 경고가 뜬다(첫 실행: 우클릭 → 열기).
실제 배포에는 Apple Developer Program 인증서가 필요하다. 스크립트는 환경변수가 있을 때만 서명한다.

```sh
# 1. 인증서를 키체인에 넣고 이름 확인
security find-identity -v -p codesigning

# 2. 서명 (make-app.sh 안에서 codesign --deep --force --options runtime --timestamp)
CODESIGN_IDENTITY="Developer ID Application: 이름 (TEAMID)" tools/make-app.sh

# 3. 공증 자격을 한 번만 키체인에 저장 (앱 암호 = appleid.apple.com 에서 발급)
xcrun notarytool store-credentials jadecode \
  --apple-id <id> --team-id <TEAMID> --password <앱 암호>

# 4. 공증 + 스테이플 (스크립트가 ditto 로 zip 을 만들어 submit --wait, stapler staple)
NOTARY_PROFILE=jadecode CODESIGN_IDENTITY="Developer ID Application: 이름 (TEAMID)" tools/make-app.sh
```

CI에서는 `CODESIGN_IDENTITY`·`NOTARY_PROFILE` 저장소 비밀로 같은 일을 한다. 인증서(`.p12`)를
러너 키체인에 넣는 단계는 아직 없다. **남은 일: 인증서·앱 암호 발급, 릴리즈 워크플로에
키체인 가져오기 단계 추가, 실제 공증 통과 확인.**

## macOS에서 발견한 것 (CI 첫 실행)

- **유닉스 소켓 경로 길이**: macOS는 `sun_path[104]`라 경로가 104바이트를 넘으면 `bind`가 실패한다.
  GitHub Actions의 임시 폴더(`/var/folders/XX/…/T`)는 약 50자라 테스트 경로가 116자가 되어
  통합 테스트 8개가 전부 실패했다(리눅스에서는 108자라 통과).
  → `jc_core::short_temp_root()`(`/tmp/jc<번호>`)로 테스트 경로를 짧게 하고,
  서버는 경로가 한도를 넘으면 **원인이 담긴 오류**로 끝나게 했으며(`"유닉스 소켓 경로가 너무 길다(N자 > 103자)"`),
  기본 소켓이 너무 길면 사용자 전용 폴더(보통 `/tmp/jc-<uid>`)의 `jc-<워크스페이스>-<해시>.sock`으로 자동 물러난다.
  클라이언트는 모두 `JADECODE_SOCKET` 다음으로 `.jadecode/server.json`의 `socket` 값을 본다(서버가 실제로 연 곳, [서버 찾기](#rpc-클라이언트-하나-jc-rpc)).
- 실측: 121자 경로에서 `jadecode server`가 사용자 전용 폴더의 `jc-<이름>-<해시>.sock`으로 뜨고 RPC가 동작한다(예전에는 공유 `/tmp`의 `jc-<이름>.sock`이었다).

## 이 컨테이너에서 발견한 것

- `claude --session-id`는 진짜 UUID를 요구한다(ULID 문자열은 `Invalid session ID`). `jc_core::ulid::uuid4()`를 쓴다.
- 워크스페이스에 쓰기 프로세스는 하나여야 한다. 서버가 도는 동안 CLI가 직접 쓰면 서로 다른 `next_seq`로 색인에 써서 `UNIQUE constraint failed: events.seq`가 난다 → `flock` 잠금 + 서버가 살아 있으면 CLI가 RPC로 우회.
- MCP 도구 호출에서 런타임을 매번 새로 만들면 연결이 죽는다. 호출마다 연결을 새로 여는 단순 방식이 안전하다. 지금은 `jc_rpc::BlockingClient`가 런타임을 한 번만 만들고 호출마다 연결을 연다.
- 권한 대기를 관리자 루프 안에서 하면 깨우기·메시지가 멈춘다. 별도 태스크로 뺐다.
