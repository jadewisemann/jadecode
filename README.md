# jadecode

**말 한마디로 일을 맡기는 에이전트 작업 보드.** 오케스트레이터 봇이 카드를 만들고 워커를 붙인다.
워커는 카드마다 자기 git 워크트리에서 일하고, 사람은 승인과 질문에만 답한다.
Claude Code · OpenCode · omp · pi · Codex와 다른 ACP 에이전트를 한 보드에서 굴리는 네이티브(GPUI) 데스크톱 앱이다.

<p align="center">
  <img src="docs/screenshots/latest/05-card-thread.png" alt="보드와 카드 스레드" width="100%">
</p>

- 무엇을 하는가: [`SPEC.md`](SPEC.md)
- 무엇으로 만드는가: [`docs/architecture/`](docs/architecture/) (후보 비교, 스파이크 결과, 질문 목록)
- 지금 어디까지: [`docs/implementation.md`](docs/implementation.md)
- 랜딩 페이지(배포 전): [`site/index.html`](site/index.html). 실제 스크린샷 위에서 사이드바·카드·탭·버튼을 눌러 볼 수 있다.

서버 · 에이전트 백엔드(Claude Code·OpenCode·omp·pi·Codex·일반 ACP) · MCP 메시지 도구 · CLI · **GPUI 데스크톱 클라이언트**까지 들어 있다.

## 한눈에 보기

아래 그림은 모두 실제 앱(`jadecode-client`)을 데모 데이터로 띄워 **2배 픽셀**로 찍은 화면에서 요소를 잘라 낸 것이다.
위의 전체 화면보다 약 1.6배 크게 보인다. 다시 찍는 방법은 [스크린샷](#스크린샷)에 있다.

### 말하면 카드가 생긴다

오케스트레이터에게 부탁하면 카드를 만들고, 단계를 정하고, 워커를 붙인 뒤 무엇을 했는지 요약한다. 턴마다 토큰과 비용이 남는다.

<img src="docs/screenshots/zoom/orchestrator.png" alt="오케스트레이터가 만든 카드와 요약" width="880">

### 들어온 일부터 PR까지 한 보드에

왼쪽 "들어온 일"은 Slack·메모에서 온 바깥 일이고, 오른쪽 열들은 코드 단계다. 상태는 열이 아니라 배지(확인 필요 · 대기)로 보인다.

<img src="docs/screenshots/zoom/kanban.png" alt="칸반: 들어온 일과 단계 열" width="100%">

### 사람을 기다리는 일은 한곳에

규칙 밖 권한 요청, 단계 승인, 질문이 오래 기다린 순으로 모인다. <kbd>J</kbd>/<kbd>K</kbd>로 옮기고 <kbd>A</kbd> 승인, <kbd>D</kbd> 거절.

<img src="docs/screenshots/zoom/inbox.png" alt="확인 요청: 권한 요청과 승인·거절 단추" width="880">

### 카드 하나에 진행 · 대화 · 변경사항

<table>
<tr>
<td width="50%"><img src="docs/screenshots/zoom/card.png" alt="카드 머리: 상태 배지, 단계 진행, 붙은 봇"><br><sub>상태 배지 · 경로의 단계 진행 · 붙어 있는 봇(워커·리뷰어) · PR/폴더/터미널</sub></td>
<td width="50%"><img src="docs/screenshots/zoom/approval.png" alt="대화 안의 권한 요청과 질문"><br><sub>워커의 대화 안에서 바로 승인하거나 질문에 답한다</sub></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/zoom/diff.png" alt="카드 워크트리의 diff"><br><sub>카드마다 열린 <code>git worktree</code>의 변경사항: 구문 강조 · 줄 번호 · 보내기 전 코멘트</sub></td>
<td width="50%"><img src="docs/screenshots/zoom/palette.png" alt="명령 팔레트"><br><sub><kbd>⌘K</kbd> 명령 팔레트: 화면·카드·명령을 한 칸에서</sub></td>
</tr>
</table>

### 단계를 넘기기 전에 조건을 확인한다

`policy/stages.toml`에 단계마다 종료 조건(명령 · 완료 보고 · 리뷰 · 사람 승인)을 두면, 카드 패널의 단계 진행 아래에 점검표가 보인다. 사람 승인이 남았으면 그 줄의 "승인하기"로 바로 승인하고, 남은 조건이 있으면 "다음 단계"에 남은 수가 붙는다(눌러도 서버가 다시 확인해 무엇이 남았는지 알려 준다). 사람 승인을 기다리는 카드는 확인 요청에도 올라온다.

<img src="docs/screenshots/zoom/gate.png" alt="카드 패널의 종료 조건 점검표와 승인 단추" width="440">

### 변경사항을 코드 리뷰처럼 보고, 줄 코멘트를 워커에게

카드의 변경사항 탭은 워크트리의 diff를 파일 목록(상태 글자 · +/− 수)과 파일마다 접히는 hunk로 보인다. 원시 `diff --git` 머리 줄은 숨기고, 옛·새 줄 번호와 가벼운 구문 강조(rs · ts/js · py · go · md · toml · json · yaml)를 붙인다. 이름 바꿈 · 삭제 · 바이너리 · 권한 변경은 알약으로, 큰 파일과 잠금 파일은 접어 둔다. 줄 번호를 누르면 그 줄에 코멘트를 달고, 모은 코멘트는 "워커에게 보내기"로 `src/login.ts:42 — 코멘트` 꼴의 한 메시지가 되어 카드 대화로 간다.

<img src="docs/screenshots/zoom/review.png" alt="변경사항 탭: 파일 목록, hunk, 줄 코멘트 칸과 보내기 단추" width="772">

### PR은 카드에서 연다

카드 패널의 "PR"을 누르면 카드 제목을 채운 확인 줄이 열리고, "PR 열기"(또는 <kbd>Enter</kbd>)로 서버가 카드 브랜치를 올린 뒤 `gh pr create`로 PR을 연다. 본문은 카드의 목표와 마지막 완료 보고로 채운다. 열린 PR은 카드 칸과 패널에 번호와 체크 알약(통과 · 실패 · 진행 중 · 병합됨 · 닫힘)으로 보이고, 누르면 브라우저로 PR을 연다. 서버는 PR이 열려 있는 동안 체크를 다시 읽어 바뀐 요약만 남기고, 병합되거나 닫히면 멈춘다. 단계는 옮기지 않는다.

<table>
<tr>
<td width="50%"><img src="docs/screenshots/zoom/pr.png" alt="카드 패널의 PR 번호와 체크 알약"><br><sub>PR 번호 · 체크 알약 · 체크와 리뷰 요약</sub></td>
<td width="50%"><img src="docs/screenshots/zoom/pr-confirm.png" alt="PR 제목 확인 줄"><br><sub>두 번째 누름에서 열린다. 제목은 고칠 수 있다</sub></td>
</tr>
</table>

`gh`가 설치되고 `gh auth login`이 되어 있어야 한다. 다른 `gh`를 쓰려면 `JADECODE_GH=<경로>`, 다시 읽는 간격은 `JADECODE_PR_POLL_SEC`(기본 60초, `0`은 끔).

### 워크트리를 준비하고, 끝나면 치운다

같은 `policy/stages.toml`의 `[worktree]`에 셋업 명령(`pnpm install` 등), 공유 경로(`node_modules`, `.env.local`), 정리 방식(`cleanup = "on_done"`)을 적는다. 워커를 띄우기 전에 서버가 새 워크트리에서 셋업을 돌리고(API 키 없는 도구 환경, 명령마다 시간 상한, 출력은 `.jadecode/logs/worktree/`), 원본 체크아웃에서 추적하지 않는 공유 경로를 심볼릭 링크로 건다. 카드가 끝나면 깨끗하고 푸시·병합된 워크트리만 지우고, 커밋하지 않은 변경이나 푸시하지 않은 커밋이 있으면 남긴 채 이유를 카드 패널에 보인다. 끝난 카드에 아직 워커가 떠 있으면 남겼다가 워커가 멈출 때 다시 정리한다.

```toml
[worktree]
setup = ["pnpm install --frozen-lockfile"]   # 셸 없이 돌린다. 셸이 필요하면 ["sh", "-c", "…"]
setup_required = false                       # 참이면 셋업이 실패한 카드는 워커를 띄우지 않는다
shared = ["node_modules", ".env.local"]
cleanup = "on_done"                          # 기본은 "never"
```

### 어디서든 <kbd>⌘J</kbd>로 맡기기

<img src="docs/screenshots/zoom/quick-ask.png" alt="오케스트레이터에게 바로 맡기기" width="880">

### 역할은 봇, 일은 인스턴스

<img src="docs/screenshots/zoom/bots.png" alt="봇 목록: 오케스트레이터, 리서처" width="880">

<details>
<summary><b>모든 화면 보기 (23장)</b></summary>

| | |
|---|---|
| <img src="docs/screenshots/latest/00-welcome.png" alt="첫 실행"><br><sub>첫 실행</sub> | <img src="docs/screenshots/latest/01-orchestrator.png" alt="오케스트레이터"><br><sub>오케스트레이터</sub> |
| <img src="docs/screenshots/latest/02-quick-ask.png" alt="빠른 맡기기"><br><sub>⌘J 빠른 맡기기</sub> | <img src="docs/screenshots/latest/03-inbox.png" alt="확인 요청"><br><sub>확인 요청</sub> |
| <img src="docs/screenshots/latest/04-board.png" alt="보드"><br><sub>보드</sub> | <img src="docs/screenshots/latest/05-card-thread.png" alt="카드 대화"><br><sub>카드 · 대화</sub> |
| <img src="docs/screenshots/latest/06-card-changes.png" alt="카드 변경사항"><br><sub>카드 · 변경사항</sub> | <img src="docs/screenshots/latest/07-card-goal.png" alt="카드 목표"><br><sub>카드 · 목표</sub> |
| <img src="docs/screenshots/latest/08-intake-item.png" alt="들어온 일"><br><sub>들어온 일</sub> | <img src="docs/screenshots/latest/09-palette.png" alt="명령 팔레트"><br><sub>⌘K 명령 팔레트</sub> |
| <img src="docs/screenshots/latest/10-settings-general.png" alt="설정 일반"><br><sub>설정 · 일반</sub> | <img src="docs/screenshots/latest/11-settings-connectors.png" alt="설정 연결"><br><sub>설정 · 연결</sub> |
| <img src="docs/screenshots/latest/12-settings-agents.png" alt="설정 에이전트"><br><sub>설정 · 에이전트와 봇</sub> | <img src="docs/screenshots/latest/13-new-card.png" alt="새 카드"><br><sub>새 카드</sub> |
| <img src="docs/screenshots/latest/14-new-project.png" alt="새 프로젝트"><br><sub>새 프로젝트</sub> | <img src="docs/screenshots/latest/15-narrow.png" alt="좁은 창"><br><sub>좁은 창</sub> |
| <img src="docs/screenshots/latest/16-card-gate.png" alt="카드 종료 조건"><br><sub>카드 · 종료 조건과 승인</sub> | <img src="docs/screenshots/latest/17-inbox-gate.png" alt="확인 요청의 단계 승인"><br><sub>확인 요청 · 단계 승인</sub> |
| <img src="docs/screenshots/latest/18-card-review.png" alt="변경사항 줄 코멘트"><br><sub>카드 · 변경사항에 줄 코멘트</sub> | <img src="docs/screenshots/latest/19-card-pr.png" alt="열린 PR이 있는 카드"><br><sub>카드 · 열린 PR과 체크</sub> |
| <img src="docs/screenshots/latest/20-pr-confirm.png" alt="PR 확인 줄"><br><sub>카드 · PR 열기 확인</sub> | <img src="docs/screenshots/latest/21-card-worktree.png" alt="남긴 워크트리"><br><sub>카드 · 워크트리 셋업과 정리</sub> |
| <img src="docs/screenshots/latest/22-settings-remote.png" alt="설정 원격 접속"><br><sub>설정 · 원격 접속</sub> | |

</details>

## 설치

### macOS: 경고를 매번 겪지 않는 방법 (권장)

| 방법 | Gatekeeper 경고 | 비고 |
|---|---|---|
| **Homebrew** `brew install --cask jadewisemann/jadecode/jadecode` | **없음** | quarantine 이 안 붙는다. 이후 `brew upgrade` |
| `curl \| sh` 설치 | **없음** | curl 로 받으면 quarantine 이 안 붙는다 |
| `jadecode update` | **없음** | 한 번 설치한 뒤부터는 자동 업데이트 |
| 브라우저로 DMG 다운로드 | 있음 | 브라우저가 quarantine 을 붙인다 |

브라우저 DMG 는 macOS 가 "인터넷에서 받은 파일"로 표시하기 때문에 매번 걸린다.
**Homebrew 나 `curl` 로 설치하면 그 표시가 붙지 않아 매번 겪지 않는다.**
Apple Developer 인증서(연 $99)로 서명·공증하면 브라우저 설치도 경고가 없어진다.

### macOS (Apple Silicon) — DMG

1. [Releases](../../releases) 에서 `jadecode-*-macos-aarch64.dmg` 를 내려받아 엽니다.
2. **jadecode.app** 을 **Applications** 폴더로 끌어다 놓습니다.
3. Applications 에서 jadecode.app 을 엽니다.

**서명이 ad-hoc(자체 서명)이라 Apple Developer 인증서 공증이 없습니다.** 그래서 macOS가
"jadecode.app이 손상되었습니다" 또는 "확인되지 않은 개발자"라고 막을 수 있습니다.

한 번에 고치기(권장):

```sh
curl -fsSL https://raw.githubusercontent.com/jadewisemann/jadecode/main/tools/fix-macos.sh | sh
```

이 스크립트가 격리 표시를 지우고 ad-hoc 서명을 다시 붙입니다.

수동으로 하려면:

```sh
xattr -dr com.apple.quarantine /Applications/jadecode.app
codesign --force --deep --sign - /Applications/jadecode.app
open /Applications/jadecode.app
```

Finder에서 우클릭 → 열기도 됩니다.

서버를 따로 띄울 필요는 없습니다. 앱을 열면 떠 있는 서버에 먼저 붙고, 없으면 **앱 안에서 로컬
백엔드를 직접 띄웁니다**. 워크스페이스가 없으면 `~/jc/work`를 만들어 씁니다. 앱 번들에
`jadecode`·`jadecode-mcp`가 들어 있어서 에이전트 인스턴스도 앱만으로 동작합니다.

### 한 줄 (전 플랫폼)

```sh
curl -fsSL https://raw.githubusercontent.com/jadewisemann/jadecode/main/install.sh | sh
```

하는 일: 최신 릴리즈 내려받기 → **체크섬 검증** → `~/.local/bin`에 바이너리 →
macOS면 `/Applications/jadecode.app` 설치 + quarantine 해제 → `~/jc/work` 워크스페이스 생성.

옵션(환경변수):

```sh
JADECODE_VERSION=v0.1.1-alpha   # 특정 태그
JADECODE_PREFIX=$HOME/bin       # 바이너리 위치
JADECODE_WS=$HOME/jc/proj       # 워크스페이스 위치
JADECODE_NO_APP=1               # macOS 앱 설치 건너뛰기
JADECODE_NO_WS=1                # 워크스페이스 생성 건너뛰기
curl -fsSL .../install.sh | JADECODE_VERSION=v0.1.1-alpha sh
```

### 직접 내려받기

```sh
tar -xzf jadecode-*-<플랫폼>.tar.gz
cd jadecode-*-<플랫폼>
./install.sh            # 아카이브 안의 설치 스크립트
```

지원: `macos-aarch64`(Apple Silicon), `linux-x86_64`. 체크섬(`.sha256`)이 함께 올라간다.
Intel Mac·ARM 리눅스는 아직 빌드가 없다(소스 빌드만).

### macOS: Gatekeeper

이 빌드는 **코드서명·공증이 없다**(Apple Developer 인증서 필요). 설치 스크립트가 격리 표시를
지우지만, 직접 내려받았다면 다음을 한 번 실행한다:

```sh
xattr -dr com.apple.quarantine /Applications/jadecode.app
```

또는 Finder에서 우클릭 → 열기, 또는 시스템 설정 → 개인정보 보호 및 보안 → "그래도 열기".

## 처음 실행

```sh
open /Applications/jadecode.app    # macOS 앱 (또는 jadecode-client)
```

앱은 이렇게 백엔드를 고른다.

1. 워크스페이스: 인자 → `JADECODE_WORKSPACE` → 현재 폴더에서 위로 → `~/jc/work`(없으면 만든다).
2. 그 워크스페이스의 서버가 떠 있으면 거기 붙는다. 서비스로 뜬 서버면 사이드바 아래에 `연결됨 · 서비스`,
   직접 띄운 서버(`jadecode server`)면 `연결됨 · 서버`로 보인다. 붙은 서버는 앱을 닫아도 멈추지 않는다.
   서버는 CLI·MCP와 같은 차례로 찾는다(`JADECODE_SOCKET` → `server.json` → 기본 소켓, [RPC](#rpc) 참고).
3. 없으면 같은 프로세스 안에서 로컬 백엔드(`jc-server`)를 띄우고 붙는다. `연결됨 · 로컬 백엔드`로 보인다.
   같은 소켓을 열기 때문에 앱이 켜져 있는 동안 CLI·MCP도 그대로 붙는다. 앱을 닫으면 함께 끝난다.
4. 외부 서버만 쓰려면 `JADECODE_NO_EMBED=1`.

### 상주 실행 (앱을 닫아도 워커가 계속 돈다)

워크스페이스 서버를 로그인 서비스로 설치한다. macOS는 launchd LaunchAgent, 리눅스는 systemd 사용자 유닛이다.

```sh
jadecode service install --root ~/jc/work   # 설치하고 띄운다(다시 불러도 된다)
jadecode service status  --root ~/jc/work   # 유닛·상태·지금 답하는 서버
jadecode service logs    --root ~/jc/work   # .jadecode/logs/server.log 끝 50줄(-n 200)
jadecode service uninstall --root ~/jc/work # 내리고 유닛 파일을 지운다(워크스페이스를 지운 뒤에도 된다)
jadecode service list                       # 설치된 jadecode 서비스(워크스페이스가 없는 것은 표시)
jadecode service uninstall --id <이름>      # list에서 본 이름으로 내리기
```

- 워크스페이스마다 서비스 하나다. 이름은 정규화한 경로의 해시로 정한다(`jadecode-<폴더>-<해시 12자>`).
  유닛 파일은 `~/Library/LaunchAgents/dev.jadewisemann.<이름>.plist` 또는 `~/.config/systemd/user/<이름>.service`.
- 유닛은 워크스페이스(`jadecode.toml`)가 있는 동안만 서버를 다시 띄운다. 워크스페이스를 지우면 멈추고, 남은 유닛은 `service list`로 찾는다.
- 유닛은 지금 `jadecode`의 절대 경로로 `server --root <ws>`를 돌린다. 설치할 때의 `PATH`·`LANG`을 유닛에 적는다
  (서비스 관리자의 PATH는 짧아 `claude` 등을 못 찾는다). API 키 같은 다른 환경 변수는 넣지 않는다.
- 끝낼 때는 SIGTERM이 먼저다(launchd `ExitTimeOut` 30초, systemd `KillMode=mixed`·`TimeoutStopSec=30`).
  서버는 인스턴스를 멈추고 남은 줄을 확정한 뒤 143으로 끝난다.
- 같은 워크스페이스에 서버가 이미 돌면 두 번째 서버는 소켓·`server.json`을 건드리지 않고 75로 물러난다.
  서비스 관리자는 10초 뒤 다시 띄우므로, 먼저 돌던 서버가 끝나면 서비스가 이어받는다.
  서비스가 재시작하는 사이에 앱을 열면 앱은 로컬 백엔드를 띄우지 않고 서비스를 기다린다(최대 15초).
  붙어 있던 서버가 사라지고(CLI로 서비스를 지웠거나 직접 띄운 서버가 끝남) 다시 뜨지 않으면 앱은 로컬 백엔드로 이어 간다.
- 서비스 로그는 뜰 때 8MiB를 넘으면 `server.log.1`로 넘긴다. 서비스 관리자가 내리지 못하면 제거는 유닛을 남기고 실패한다.
- 앱의 설정 → 일반 → 백엔드에서도 설치·제거할 수 있다(같은 코드, `jc_server::service`). 로컬 백엔드로 돌던 앱은
  로컬 백엔드를 정상 종료해 넘기고(돌던 워커는 멈춘다) 같은 소켓으로 서비스에 다시 붙는다. 제거하면 로컬 백엔드로 돌아간다.
- 리눅스에서 로그아웃한 뒤에도 돌리려면 `loginctl enable-linger $USER`가 필요하다(설치가 알려 주지만 대신 하지는 않는다).
- `JADECODE_SERVICE_DRYRUN=1`이면 `launchctl`·`systemctl`을 부르지 않고 명령만 찍는다(유닛 파일은 쓴다).

에이전트는 각자 설치·로그인이 필요하다:

```sh
jadecode agents     # claude·opencode·omp·pi·codex 설치·버전 확인(일반 ACP는 봇마다)
```

## 원격 접속 (휴대폰)

이 컴퓨터에 게이트웨이를 하나 띄우면 휴대폰 브라우저에서 이 컴퓨터의 모든 워크스페이스를 본다.
워크스페이스마다 확인 요청(권한 허용·거절, 질문 답, 단계 승인), 오케스트레이터 대화, 보드(단계별 카드,
카드 대화 읽기와 그 봇에게 보내기), 카드 만들기를 한다. 허용한 폴더 아래에 새 워크스페이스도 만든다.

<table><tr>
<td width="33%"><img src="docs/screenshots/remote/remote-home.png" alt="휴대폰: 워크스페이스 목록과 기다리는 일 수"><br><sub>워크스페이스와 기다리는 일</sub></td>
<td width="33%"><img src="docs/screenshots/remote/remote-create.png" alt="휴대폰: 새 워크스페이스 만들기"><br><sub>새 워크스페이스(허용한 폴더 아래)</sub></td>
<td width="33%"><img src="docs/screenshots/remote/remote-inbox.png" alt="휴대폰: 권한·단계 승인·질문"><br><sub>확인: 권한 · 단계 승인 · 질문</sub></td>
</tr></table>

```sh
jadecode remote enable                    # 켜고 사용자 서비스(jadecode-remote)로 띄운다. 기본 127.0.0.1:7391
jadecode remote enable --url https://studio-mac.tail4c2e.ts.net   # 휴대폰이 여는 주소(연결 QR에 들어간다)
jadecode remote pair                      # 연결 코드와 QR(10분, 한 번만)
jadecode remote devices                   # 연결한 기기
jadecode remote revoke <기기>             # 기기 지우기(그 기기의 세션도 바로 끊긴다)
jadecode remote roots add ~/work          # 원격으로 워크스페이스를 만들 수 있는 폴더(기본 ~/jadecode)
jadecode remote status | disable
```

앱의 설정 → 원격 접속에서도 같은 일을 한다(켜기·주소·연결 QR·기기 목록·폴더).

<img src="docs/screenshots/latest/22-settings-remote.png" alt="설정 · 원격 접속" width="880">

**휴대폰에서 닿게 하기.** 게이트웨이는 기본으로 이 컴퓨터 안(127.0.0.1)에서만 받는다. 밖에서 열려면 둘 중 하나를 권한다.

- Tailscale Serve: `tailscale serve --bg 7391` 뒤 나온 `https://<기기>.<tailnet>.ts.net`을 `remote enable --url`(또는 앱의 휴대폰 주소)에 적는다. tailnet 안의 기기만 닿고 https다.
- ssh 터널: `ssh -L 7391:127.0.0.1:7391 <이 컴퓨터>` 뒤 휴대폰(또는 다른 컴퓨터)에서 `http://127.0.0.1:7391`.
- `--addr 0.0.0.0:7391`처럼 바깥 주소로 직접 받을 수도 있지만 같은 망의 누구나 페이지에 닿고 암호화되지 않는다. 켤 때 경고한다.

**어디에 무엇이 있나.** 설정과 기기는 워크스페이스가 아니라 사용자 설정 폴더(`$XDG_CONFIG_HOME/jadecode`, 없으면 `~/.config/jadecode`, macOS는 `~/Library/Application Support/jadecode`)에 있다.
`remote.toml`(설정), `remote-devices.json`(기기, 비밀은 솔트 붙인 해시만), `remote-pairing.json`(코드 해시), `workspaces.json`(워크스페이스 목록), `remote-state.json`(떠 있는 게이트웨이), `remote.log`. 파일은 0600, 폴더는 0700.
워크스페이스 목록에는 `jadecode init`, 앱으로 연 워크스페이스, `service install`, 휴대폰에서 만든 것이 들어간다. 설치된 워크스페이스 서비스도 찾아 보탠다.

**보안 모형.**

- 연결: `remote pair`(또는 앱의 QR)가 16자 코드를 보인다. 10분 동안 한 번만 쓴다. 휴대폰은 코드로 기기 비밀을 받아 쿠키(`HttpOnly`, `SameSite=Strict`, https면 `Secure`)에 두고, 저장소에는 솔트 붙인 SHA-256 해시만 남는다.
- 요청: 세션 쿠키 + CSRF 머리글, 쓰기는 `X-Jadecode`·JSON·같은 출처만 받는다. 모르는 Host는 421(DNS 리바인딩). 틀린 코드·쿠키는 주소마다·전체로 횟수를 제한한다(429). CSP는 페이지 안 스크립트의 해시만 허용한다.
- 에이전트는 못 쓴다: 루프백에서 온 연결의 프로세스를 찾아 게이트웨이나 워크스페이스 서버의 자손(에이전트·단계 명령)이면 403. 기기 쿠키 없이는 아무것도 못 한다. `jadecode remote`의 바꾸는 명령도 에이전트 안에서는 거절한다.
- 게이트웨이는 워크스페이스 서버에 유닉스 소켓으로 사람으로 붙지만, 정해 둔 RPC(`inbox.list`·`permission.resolve`·`card.approve`·`instance.send`·`instance.start`·`instances.list`·`projects.list`·`cards.list`·`events.tail`·`card.add`)만 부르고 그대로 넘기는 길은 없다.
- 일지: 휴대폰에서 한 일(`permission.resolved`·`card.approved`·`card.added`·`msg.human`·`workspace.created`)에는 `remote: {device, name}`이 붙는다. 없는 칸이라 예전 일지와 바이트가 같다.
- 새 워크스페이스는 허용한 폴더 바로 아래에만 만든다. 폴더 이름은 영문·숫자·`-`·`_`만(`..`·`/`·`.`으로 시작 거절), 심볼릭 링크로 빠져나가는 경로와 이미 있는 폴더도 거절한다. 복제는 `https://`·`ssh://`·`git@` 주소만(자격 증명이 든 주소·`file://` 거절). 만든 뒤 서버를 게이트웨이가 띄운다(`remote.toml`의 `workspace_services = true`면 워크스페이스 서비스로 설치).
- 같은 사용자 권한으로 도는 프로세스는 설정 파일을 직접 고칠 수 있다. 사용자 계정 자체를 믿는 모형이고, 그 이상은 범위 밖이다.

## 빠르게

```sh
cargo build --workspace --bins
cargo test --workspace                      # 500개 남짓. e2e 시나리오 17개 포함(2초 안쪽)
tools/gate.sh                               # 관문: fmt · clippy · 빌드 · 전체 테스트 · 키 순서 모드(--bench, --cov, --ui)

J=target/debug/jadecode
export JADECODE_MCP=$PWD/target/debug/jadecode-mcp   # 서버가 인스턴스에 붙일 MCP

$J init ~/jc/acme --name Acme        # 봇 4개(orchestrator/worker/reviewer/researcher)와 policy/가 생긴다
cd ~/jc/acme
$J server &                          # .jadecode/jadecode.sock (0600). 쓰기 프로세스는 하나만(flock, 두 번째는 75로 물러난다)
                                     # 경로가 길면 사용자 전용 폴더(보통 /tmp/jc-<uid>)의 jc-<이름>-<해시>.sock 으로 물러난다(macOS 104자 한도)
$J project add api
$J card add "로그인 throttle" --project api --path implement,verify
$J card list
$J instance start worker --project api --card <카드 폴더 이름>
$J instance list
$J top                               # 단계별 보드
$J tail --limit 10
$J permission list                   # 사람 답을 기다리는 권한 요청
$J permission allow 42 "merge ok"    # 그 요청 승인
$J card cleanup <카드>               # 카드 워크트리 정리(깨끗하고 푸시·병합된 것만, --force는 사람만)
$J check                             # 일지·색인 전수 대조
$J service install                   # 이 워크스페이스 서버를 launchd·systemd 서비스로(앱을 닫아도 돈다)

cargo build -p jc-client --features ui    # 클라이언트는 GPUI 기능을 켜서 빌드
jadecode-client                      # GPUI 창(서버가 없으면 앱 안에서 로컬 백엔드를 띄운다)
jadecode-client --dump               # 창 없이 보드 스냅숏 JSON
```

### 끝에서 끝까지 시험(LLM 없이)

`crates/jc-e2e`는 대본대로 움직이는 가짜 `claude`(`jc-fake-agent`)와 가짜 ACP 에이전트(`jc-fake-acp`)를 실제 서버·MCP·CLI에 붙여
시나리오를 처음부터 끝까지 돈다. 시나리오 하나가 워크스페이스 하나다(`crates/jc-e2e/scenarios/*.toml`).

| 시나리오 | 확인하는 것 |
|---|---|
| `worker_report` | 카드 → 워커 → 파일 쓰기 → 정책 밖 명령 권한 요청 → 사람 승인 → 보고 |
| `orchestrator_loop` | 사람 말 → 오케스트레이터가 카드와 워커를 만듦 → 보고 → 깨우기 다이제스트 → 단계 이동과 ack |
| `intake_triage` | 수집 항목 → 오케스트레이터 분류 → 카드와 워커 → 회신은 사람만 |
| `policy_and_deny` | 정책이 막는 명령은 묻지 않고 거절, 사람이 거절하면 워커가 막혔다고 보고 |
| `worker_crash_resume` | 워커가 턴 도중 죽으면 같은 세션으로 다시 붙어 일을 마침 |
| `crash_ack` | 쓰기 도중 kill -9를 반복해도 응답받은 seq가 하나도 사라지지 않음 |
| `restart_pending_permission` | 서버가 죽었다 뜨면 주인 없는 권한 요청과 인스턴스를 닫음 |
| `front_protection` | task.md 앞머리를 밖에서 바꾸면 되돌리고, 본문 편집은 둠 |
| `instance_stop` | 긴 턴 도중 사람이 멈추면 종료가 기록됨 |
| `cli_flow` | 사람이 CLI만으로 프로젝트·카드·워커·승인·단계 이동을 함 |
| `orchestrator_send` | 오케스트레이터의 지시(`msg.post`)가 워커 카드 대화에 한 번만 남음 |
| `stage_gates` | 명령 조건이 통과해야, 사람이 승인해야 다음 단계로 감 |
| `no_self_approval` | 오케스트레이터가 CLI로 워커의 권한 요청을 스스로 승인하면 서버가 거절함 |
| `agent_forgery` | 워커가 CLI로 `instance.started`를 꾸며 리뷰 관문을 열려 하면 `reserved`로 거절함 |
| `card_pr` | 앞선 커밋이 없으면 거절, 워커가 커밋하면 사람이 PR을 열고(로컬 bare 원격으로 푸시, 가짜 `gh`), 다시 열면 같은 PR, 체크가 바뀌면 기록, 병합되면 읽기를 멈추고 단계는 그대로 |
| `card_pr_agent` | 워커가 CLI로 워크트리를 `main`으로 바꿔 PR을 열거나 남의 카드 PR을 열면 거절(원격 `main`은 그대로), 자기 카드 PR은 초안으로 열림 |
| `acp_generic` | `agent = "acp"`, `command = [가짜 ACP 에이전트, ...]` 봇이 카드를 읽고 클라이언트 fs로 쓰고 권한을 받아 보고한 뒤 멈춤. 명령이 없거나 PATH에 없는 봇은 띄우기 전에 거절, `env`에 적은 변수만 넘어감 |

```sh
cargo test -p jc-e2e --test scenarios                 # 바이너리를 먼저 빌드해 둘 것
JC_E2E_KEEP=1 JC_E2E_REPORT=target/e2e cargo test -p jc-e2e --test scenarios   # 워크스페이스·단계 시간 남기기
tools/coverage.sh                                     # 자식 프로세스까지 센 줄 커버리지
```

실패한 시나리오는 워크스페이스를 지우지 않고 오류에 경로와 서버 로그 끝을 붙인다.
시험기가 띄운 서버의 `gh`는 늘 가짜(`tools/fake-gh.sh`, `JADECODE_GH`)라 진짜 `gh`나 네트워크에 닿지 않는다. 시나리오 맨 위 `env = {...}`는 서버에만 넘기고, `sh = "..."` 단계는 워크스페이스에서 셸 명령(로컬 git 준비 등)을 돌린다.

실제 Claude Code로 끝까지 돌려 보려면(구독 로그인 필요, 과금):

```sh
./tools/e2e.sh haiku        # 카드 생성 → 워커 작업 → report(done) → 단계 이동
./tools/wake.sh haiku       # 워커 이벤트 → 오케스트레이터 다이제스트 → ack
./tools/full.sh haiku       # 사람 발주 → 오케스트레이터 → 카드·워커 → 보고 → 깨우기(전체)
./tools/agents.sh           # 설치된 백엔드로 카드 하나씩(claude·opencode·omp·pi·codex, 각 에이전트 로그인 필요)
./tools/client.sh           # 클라이언트 스냅숏 + 창 생성 시험
./tools/crash-test.sh 12 100  # kill -9 반복 복구
JADECODE_LIVE=1 cargo test -p jc-driver --test live -- --test-threads=1   # 드라이버 계약
```

## 스크린샷

README와 랜딩 페이지의 그림은 스크립트 세 개로 다시 만든다. GPU가 없는 리눅스에서도 된다.

```sh
sudo apt-get install -y xvfb openbox imagemagick mesa-vulkan-drivers fonts-noto-cjk python3-pil
cargo build --release --workspace --features jc-client/ui --bins
tools/screenshots.sh docs/screenshots/latest 2 1440x900   # 데모 데이터로 화면 23장(2880x1800)
tools/crops.py docs/screenshots/latest docs/screenshots/zoom   # 요소 확대 조각
tools/site-assets.py                                       # site/assets/ (WebP)
tools/remote-shots.sh docs/screenshots/remote             # 휴대폰 원격 페이지(390x844, Playwright)
```

- lavapipe(소프트웨어 Vulkan)가 GPUI를 그린다. `GPUI_X11_SCALE_FACTOR=2`로 Retina와 같은 2배 픽셀이 나온다.
- **창 관리자(openbox)가 꼭 있어야 한다.** 없으면 GPUI X11 백엔드가 창이 보인다는 알림을 받지 못해 프레임
  루프를 시작하지 않고, 창이 검게 남는다(이전에 "이 컨테이너에서는 창이 검게 나온다"던 원인).
- 클라이언트의 `JADECODE_SHOTS=<폴더>` 순회가 화면을 차례로 띄우며 창 영역만 잘라 찍는다.
  `JADECODE_WINDOW=1440x900`으로 창 크기를 고정한다. 조각 좌표는 `tools/crops.py`의 표(논리 픽셀)에 있다.
- 데모 서버의 `gh`는 가짜(`tools/fake-gh.sh`)다. 데모 PR #42는 서버가 로컬 bare 원격으로 올리고 연 것이다.
- 같은 기계에서 여러 번 동시에 찍으면 디스플레이가 겹친다. `JADECODE_SHOTS_DISPLAY=:97`처럼 다른 번호를 준다.
- 리눅스에서 찍었으므로 글꼴은 Noto Sans CJK이고, macOS의 신호등 단추는 없다(랜딩 페이지는 그 자리에 단추를 그려 넣는다).

## 구조

```
crates/jc-core      일지(정본)·색인(재생성 가능)·task.md·레이아웃·봇 스캐폴드
                    src/proto: 프로토콜 한 곳(이벤트 종류·본문, RPC 메서드·인자·결과·오류)
crates/jc-rpc       RPC 클라이언트 하나(서버 찾기·응답 대기 한도·오류 서식). CLI·MCP·앱·e2e가 함께 쓴다
crates/jc-driver    에이전트 백엔드: claude stream-json · ACP(opencode·omp·codex·일반 ACP) · pi RPC, 자식 환경·프로세스 그룹(sys)
crates/jc-mcp       인스턴스용 MCP 서버(report/ask/propose/error, ack/send/reply는 msg.post, permission RPC)
crates/jc-server    JSON-RPC over WebSocket, 쓰기 스레드, 구독, 감시, 인스턴스·권한·깨우기
crates/jc-client    GPUI 데스크톱 클라이언트(보드·카드·대화·봇)
crates/jadecode-cli `jadecode` 바이너리
vendor/xattr        GPUI 빌드용 xattr 0.2 사본(최신 libc 호환 패치)
crates/jc-bench     성능 측정(일지·색인·구독·클라이언트 데이터 계층)
crates/jc-e2e       가짜 에이전트로 도는 끝에서 끝까지 시나리오(scenarios/*.toml)
tools/              e2e.sh · wake.sh · full.sh · agents.sh · client.sh · crash-test.sh
```

## 에이전트 백엔드

봇 정의(`bots/<name>/bot.toml`)의 `agent` 칸이 고른다.

| agent | 구동 | jadecode 도구 |
|---|---|---|
| `claude` | `claude -p` stream-json | MCP |
| `opencode` | `opencode acp` | ACP MCP |
| `omp` | `omp acp` | ACP MCP |
| `pi` | `pi --mode rpc` | **확장(extension)** — pi는 MCP를 지원하지 않는다 |
| `codex` | `codex-acp`(Codex의 ACP 어댑터, `npm i -g @agentclientprotocol/codex-acp`) | ACP MCP |
| `acp` | 봇 정의의 `command = [...]`(ACP를 말하는 아무 에이전트) | ACP MCP |

`opencode`·`omp`·`codex`는 ACP 명령의 기본값(프리셋)이다. 봇 정의에 `command`를 적으면 그것으로 바꾼다
(예: `agent = "codex"`, `command = ["npx", "-y", "@agentclientprotocol/codex-acp"]`).
`codex`는 실제 `codex-acp`로 돌려 보지 않았다(가짜 ACP 에이전트로만 시험했다).

일반 ACP 에이전트는 봇 정의에 명령을 argv 배열로 적는다. 셸을 거치지 않는다.

```toml
# bots/my/bot.toml
name = "my"
agent = "acp"
agent_name = "My Agent"                      # 화면에 보일 이름(선택)
command = ["my-agent", "--acp"]              # 첫 칸은 절대 경로나 PATH에 있는 이름
env = ["MY_AGENT_API_KEY"]                   # 서버 환경에서 넘길 변수 이름(값은 적지 않는다)
```

- `command`가 없거나, 첫 칸이 비었거나, 상대 경로(`./x`)이거나, PATH에서 찾지 못하면 `instance.start`가 띄우기 전에 거절한다.
- `codex`·`acp`는 인증 변수 목록(`ANTHROPIC_API_KEY` 등)을 통째로 받지 않는다. 화이트리스트(`HOME`·`PATH` 등)와
  프록시·CA, 그리고 `env`에 적은 이름만 받는다. `codex` 프리셋은 `CODEX_API_KEY`·`OPENAI_API_KEY`·`CODEX_HOME`을 넘긴다.
  부모 Claude Code 세션 변수는 적어도 넘기지 않는다. `env`는 다른 에이전트에도 쓸 수 있다(더 넘길 이름).
- 일반 ACP 에이전트도 같은 ACP 호스트를 쓴다: 권한은 `session/request_permission`, jadecode 도구는 `mcpServers`,
  `fs/write_text_file`로 쓰면 카드 폴더·워크트리 밖은 거절한다. 자기 도구로 직접 쓰는 에이전트(Codex 등)는 이 범위 밖이다.

```sh
jadecode agents                                  # 설치·버전·MCP 지원 확인(일반 ACP는 acp:<봇> 한 줄씩)
jadecode bot add fast --agent omp --model deepseek/deepseek-v4-flash
jadecode instance start fast --project api --card <카드> --agent omp
jadecode bot add cx --agent codex                # codex-acp 프리셋
jadecode bot add my --agent acp --agent-name "My Agent" --env MY_AGENT_API_KEY -- my-agent --acp
```

워크스페이스 모양(파일이 정본이다):

```
<workspace>/
  jadecode.toml
  AGENTS.md
  bots/<bot>/          bot.toml · instructions.md · memory/   (봇 정의)
  policy/              policy.toml · permissions/<bot>.json   (사람만 정하는 값)
  events/global.jsonl  봇·정책·전역
  work/<project>/
    project.toml
    events.jsonl       프로젝트 일지(오케스트레이터 대화·카드 생성)
    <card>/
      task.md          앞머리 `jadecode:` 칸은 서버 소유, 본문은 누구나
      events.jsonl     그 카드의 이벤트·메시지(덧붙이기만)
  .jadecode/           색인·소켓·인스턴스 설정·복구 메모(정본 아님, 지워도 된다)
```

## 지키는 규칙

스파이크(S1~S5, S9)가 실측으로 정한 것 중 코드가 지는 부분이다. 근거는 [`docs/architecture/candidates.md`](docs/architecture/candidates.md), [`docs/architecture/spike-results.md`](docs/architecture/spike-results.md).

- **쓰기 순서**: 단일 쓰기 스레드가 seq 부여 → 일지 덧붙이기 → fsync → 색인 커밋 → 그 뒤 응답·알림. 응답받은 seq는 이미 fsync됐다.
- **쓰기 프로세스는 하나**: 워크스페이스마다 `flock`. 서버가 돌면 CLI는 RPC로 우회한다.
- **색인은 투영**: 지우거나 깨져도 일지와 `task.md`에서 다시 만든다.
- **복구**: 찢긴 마지막 줄은 자르고 `.jadecode/recovery/torn.log`에 남긴다. seq 빈틈 뒤 줄은 미승인으로 `gap.log`로 옮긴다.
- **`task.md` 동시 편집**: 서버 쓰기는 비교 후 맞바꾸기(`renameat2(RENAME_EXCHANGE)`). 바깥 편집이 앞머리 `jadecode:` 칸을 바꾸면 되돌리고 `card.state_change_rejected`. 본문 변경은 받아들이고 `card.file_changed`.
- **구독**: 구독자별 버퍼가 없다. `from_seq` 뒤를 색인에서 읽어 보낸다. 주제는 마디 단위 앞부분 일치(`project/p1` ≠ `project/p10`).
- **인스턴스**: 하나당 `claude` 프로세스 하나, 세션 id는 서버가 만든 UUID. 죽으면 같은 폴더에서 `--resume`. 시작 `init`에 MCP가 `connected`가 아니면 즉시 재시작.
- **권한**: 정책은 `--settings`로 넣고, 규칙 밖은 `mcp__jadecode__permission` RPC로 온다. 사람 답 상한 25분(< CLI 1800초). RPC 클라이언트는 `permission.request`를 1560초(25분 + 1분) 기다린다. 막힘은 `permission.*` 일지가 정본.
- **깨우기**: 쓰기 스레드가 커밋한 뒤 올리는 head 알림을 받아 15ms 모은 다음, 오케스트레이터에게 다이제스트 사용자 턴으로 넣는다. 2초 주기 확인은 알림을 놓쳤을 때를 위한 안전망이다. 막힘 보고(`msg.report`의 `status: blocked`)는 깨우고, 도구 없는 턴의 자동 보고(`auto: true`)는 깨우지 않는다.
- **프로토콜은 한 곳**: 이벤트 종류와 본문, RPC 메서드와 인자·결과·오류는 `crates/jc-core/src/proto`에만 정의한다. 선 이름과 기존 종류의 일지 바이트는 바꾸지 않는다(`tests/proto_registry.rs`, `tests/journal_compat.rs`). `crates/*/src`에 종류·메서드 이름을 따옴표로 다시 적으면 `jc-core/tests/proto_lint.rs`가, 시나리오와 `tools/` 스크립트가 등록되지 않은 이름을 쓰면 `jc-e2e/tests/scenario_names.rs`가 실패한다.
- **에이전트의 말은 `msg.post`**: MCP 도구와 pi 확장은 말의 내용만 보낸다. 말한 쪽(`actor`)·주제·카드 상태는 서버가 연결의 프로세스로 정한다.
- **자식 환경은 좁게**: 에이전트·단계 명령·워크트리 셋업 명령·커넥터 MCP 서버는 빈 환경에 고른 변수만 받고 자기 프로세스 그룹에서 돈다. 단계 명령·셋업 명령·커넥터에는 에이전트 API 키가 없다.
- **일을 잃지 않게 치운다**: 카드 워크트리는 커밋하지 않은 변경이 없고 커밋이 다른 브랜치나 원격에 있을 때만 지운다. 아니면 남기고 `card.worktree_preserved`에 이유를 적는다. 강제로 지우는 것은 사람만 한다.

## 성능

`docs/performance.md`에 측정값과 병목을 적었다. 요약(카드 1,000·이벤트 10만, 이 컨테이너):

- 색인 재생성 0.67~0.71초, 전수 검사 0.54~0.90초, 재시작 복구 38~69ms, RSS 96MB
- 단건 덧붙이기 4,675~5,602건/s(기본 fsync), **10,274건/s**(`--fsync batch-group`)
- 클라이언트 스냅숏 복제 350~410us → **0.025us**(`SnapshotHandle`)
- 사람 말 → 오케스트레이터 응답(e2e, 가짜 에이전트) 중앙값 296ms → **99ms**(이벤트 방식 깨우기)

```sh
cargo build --release -p jc-bench
jc-bench all /tmp/bench --projects 12 --cards 1000 --events 100000
```

**GPU 렌더 병목은 이 환경에서 못 잰다**(virtio GPU + llvmpipe, GPUI는 Vulkan 필요). Mac에서 재는 절차는
`docs/performance.md` 끝에 있다.

## RPC

전송은 WebSocket(첫 버전은 유닉스 소켓 0600, `--port`로 루프백 TCP). `server.info`가 메서드 목록과 메서드별 인자 칸(`params`: 이름·필수·형)을 자기 서술한다.
메서드 표(이름·인자 형·결과 형·사람만·기다림)는 `jc_core::proto::method`에 하나만 있고, 서버 분배와 `server.info`가 그 표에서 나온다.

**서버 찾기.** CLI·MCP·앱·e2e는 모두 `jc_rpc::Endpoint::discover` 하나로 서버를 찾는다. 차례는

1. `JADECODE_SOCKET`(유닉스 소켓 경로),
2. `.jadecode/server.json`: 서버가 실제로 연 `socket`, 또는 TCP `endpoint.addr` + `endpoint.token`(`Authorization: Bearer`로 낸다),
3. 기본 소켓 `.jadecode/jadecode.sock`. 경로가 100자를 넘으면 사용자 전용 폴더(보통 `/tmp/jc-<uid>`)의 해시한 짧은 경로(`jc-<이름>-<해시>.sock`).

예외는 셋이다. CLI는 `--socket <p>`가 있으면 그 소켓을 쓰고, `server.json`의 TCP 주소·토큰은 `--tcp`를 줄 때만 쓴다(토큰은 같은 사용자의 에이전트도 읽을 수 있다. 서버는 TCP 상대도 프로세스로 가르지만 두 겹으로 막는다). `jadecode-mcp`와 pi 확장은 서버가 띄울 때 넘긴 `--socket`을 쓴다. e2e 하니스는 자기가 띄운 서버에만 붙도록 `JADECODE_SOCKET`을 보지 않는다.

**응답 대기 한도.** `JADECODE_RPC_TIMEOUT`(초, `0`은 끝없이)을 분명히 정하면 모든 메서드에 그 값을 쓴다. 정하지 않으면 메서드 표의 기다림을 따른다: 보통 30초, `permission.request`는 사람 답을 기다리므로 1560초, 바깥 서비스를 부르는 `intake.sync_github`·`connectors.sync`·`connectors.test`·`card.pr_open`·`card.pr_status`는 보통의 10배(300초), `card.advance`와 `instance.start`(새 워크트리의 셋업 명령)는 서버가 명령마다 `timeout_sec`로 끊으므로 끝없이. 붙기와 WebSocket 인사도 이 한도 안에 든다. 숫자가 아닌 값은 정하지 않은 것으로 본다.

| 메서드 | 하는 일 |
|---|---|
| `server.info` / `server.stats` | 이름·메서드 목록·인자 칸 / 쓰기 묶음·seq·구독·모양이 어긋난 본문 수(`malformed_bodies`) |
| `projects.list` / `project.add` | 프로젝트 목록 / 만들기 |
| `cards.list` `{project?, stage?}` | 카드 투영 목록 |
| `card.add` `{project,title,path?,repos?}` | 카드 만들기(색인 등록까지) |
| `card.get` `{card}` | `task.md` 원문 + 앞머리 + 색인 상태 |
| `card.set_status` / `card.advance` | 상태 칸 / 다음 단계(끝이면 `4000 path_end`) |
| `card.append_event` `{card,kind,body}` | 카드 일지에 메시지 |
| `events.append` / `events.subscribe` / `events.head` / `events.tail` | 일지 쓰기·구독·머리·최근 |
| `instances.list` / `instance.start` / `instance.send` / `instance.stop` | 봇 인스턴스(같은 id로 다시 띄우면 `4000 exists`) |
| `msg.post` `{msg}` | 에이전트의 말(`msg.kind`: `report`·`ask`·`propose`·`error`·`escalation`·`ack`·`reply`·`instruction`). 말한 쪽·주제는 서버가 정한다 |
| `permission.request` / `permission.resolve` | 권한 RPC(Claude Code가 부름) / 사람 답 |
| `permissions.pending` | 아직 답하지 않은 권한 요청 목록(인박스·`jadecode permission list`) |
| `inbox.list` | 사람을 기다리는 일 전부(권한·질문·단계 승인). 원격 게이트웨이의 확인 화면이 쓴다 |
| `card.approve` `{card,note?}` / `card.exit_status` `{card}` | 지금 단계의 사람 승인 / 단계 종료 조건 점검표(`policy/stages.toml`) |
| `card.pr_open` `{card,title?,body?,draft?,repo?}` / `card.pr_status` `{card}` | 카드 브랜치를 올리고 PR 열기(이미 열린 PR이 있으면 그것) / 체크를 다시 읽어 바뀌었으면 기록 |
| `card.worktree_cleanup` `{card,force?}` | 카드 워크트리 정리. 깨끗하고 푸시·병합된 것만 지우고 아니면 이유와 함께 남긴다. `force`는 사람만 |
| `bots.list` / `agents.list` / `policy.get` | 봇 정의 / 에이전트 백엔드 설치·버전 / 사람이 정한 값 |
| `intake.add` / `intake.list` / `intake.get` / `intake.triage` / `intake.close` / `intake.reply` / `intake.sync_github` | 수집함(`docs/implementation.md`의 바깥 사이클) |
| `connectors.list` / `connectors.presets` / `connectors.save` / `connectors.remove` / `connectors.sync` / `connectors.test` | 수집 커넥터(MCP) 설정·동기화 |

`card` 인자는 카드 폴더 이름, 상대 경로(`work/p/c`), ULID(앞부분) 중 아무거나 된다.

오류: JSON이 아니면 `-32700`(id `null`), 요청 모양이 틀리면(객체가 아님, `jsonrpc`가 `"2.0"`이 아님, `method`가 글이 아님) `-32600`이고 읽을 수 있는 id를 그대로 돌려준다. 인자 오류는 `-32602`이고 메시지가 칸을 가리킨다(`params.<칸> required`, `params.<칸>: <이유>`). 거절은 `4000`과 `data.reason`이다. 코드와 거절 이유는 `jc_core::proto::error`에 있고, 클라이언트는 모두 같은 `error_text`로 `코드: 메시지 (이유)`를 보인다.

`msg.post`는 부른 프로세스(또는 그 조상)가 서버가 띄운 살아 있는 인스턴스일 때만 받는다(아니면 `4000 instance`). 서버가 `actor {role, instance, card}`를 붙이고 주제를 정한다: 자기 말은 자기 카드 주제(카드가 없으면 프로젝트 주제), `reply`·`instruction`은 받는 인스턴스에 먼저 전하고(실패하면 `4000 instance`) 받는 쪽 주제에 남긴다. `report`는 카드 상태 칸도 바꾼다(`done` → `waiting_human`, `blocked` → `blocked`, `progress` → `working`). MCP 도구(`report`·`ask`·`propose`·`error`·`escalate`·`ack`·`send`·`reply`)와 pi 확장(`jadecode_report`·`jadecode_ask`·`jadecode_propose`)은 모두 이 길로 말한다. 그래서 부르는 쪽이 `actor`를 적어 보내도 서버는 무시한다.

`permission.resolve`, `intake.reply`, `connectors.save`, `connectors.remove`, `card.approve`와 `card.worktree_cleanup`의 `force`는 사람만 부를 수 있다.
서버는 소켓으로 붙은 프로세스가 자기 자손(에이전트)이면 `human_only`로 거절하고 `security.refused`를 남긴다.
루프백 TCP도 토큰만 보지 않는다. 상대 소켓을 가진 프로세스를 찾아(리눅스 `/proc`, macOS `lsof`) 같은 규칙으로 가르고, 찾지 못하면 에이전트로 본다.
사람 연결이 `permission.resolve`·`card.approve`·`card.add`·`instance.send`에 `remote: {device, name}`을 주면 일지에 그대로 남는다(원격 게이트웨이가 기기를 적는다). 에이전트 연결의 `remote`는 버린다.

`events.append`·`card.append_event`로 넣는 종류는 쓰는 쪽이 정해져 있다(`jc_core::proto::kind::writer`).

- 에이전트 연결은 에이전트 종류(`msg.report` 등)와 자유 메모(`msg`, `card.note`)만 넣을 수 있다. 서버 종류(`instance.*`, `card.stage_changed`, `permission.*`, `msg.human` 등)와 자동 보고(`msg.report`의 `auto:true`)는 `reserved`로 거절한다.
- 서버 전용 종류(`card.approved`, `card.exit_checked`, `security.refused`)는 사람이 넣어도 `reserved`로 거절한다. `card.pr_opened`·`card.pr_status`는 서버 종류라 에이전트 연결은 넣을 수 없다.
- `card.pr_open`·`card.pr_status`는 에이전트도 부를 수 있지만, 서버가 띄운 살아 있는 인스턴스여야 하고(아니면 `instance`) 워커는 자기 카드만, 오케스트레이터는 자기 프로젝트 카드만 찾는다(`not_found`). 에이전트가 여는 PR은 늘 초안이다. 병합은 사람이 한다.
- 서버가 올리는 것은 카드 브랜치뿐이다. 워크트리가 다른 브랜치에 있으면 `state`로 거절한다. 서버의 git은 레포 훅·fsmonitor를 돌리지 않고, 레포 설정에 명령을 띄우는 키(`core.sshCommand`, `credential.helper` 등)가 있으면 인증 정보를 든 git·gh를 띄우지 않는다. 그런 설정은 전역 설정에 둔다.
- `instance.send`는 사람 연결이 보낼 때만(`from`이 없거나 `"human"`) `msg.human`을 남긴다. 에이전트 연결이면 `from`과 상관없이 서버는 아무것도 남기지 않는다(봇끼리의 말은 MCP 도구가 `msg.instruction`·`msg.reply`로 남긴다).
- 에이전트 연결의 `intake.add`는 `connector`·`raw_id`(답장 대상)를 정할 수 없다(`human_only`).
- 에이전트 연결의 `intake.get`·`intake.triage`·`intake.close`는 자기 인스턴스의 프로젝트 항목만 찾는다(다른 프로젝트 항목은 `not_found`).
- 프로젝트 이름은 slug 규칙을 따른다. 영문·숫자로 시작하고 영문·숫자·`_`·`-`만, 128자 이내. `project.add`는 이름을 slug로 바꾼 뒤(영문·숫자는 소문자, 나머지는 `-`) 이 규칙에 안 맞으면 거절한다. `project`를 받는 메서드(`cards.list`, `card.add`, `intake.*`, `connectors.save`)도 같은 규칙으로 `-32602`를 낸다.
