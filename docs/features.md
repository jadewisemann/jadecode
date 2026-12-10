# 기능 깃발

jadecode에는 하나씩 켜고 끄는 선택 기능이 있다. **모든 깃발의 기본값은 꺼짐이다.** 모두 꺼져 있으면
앱과 서버는 깃발이 생기기 전과 똑같이 동작한다. 필요 없는 기능은 꺼 두면 그만이다.

테마·글자 크기 같은 외형은 깃발이 아니라 기기마다 두는 설정이다([`appearance.md`](appearance.md)).

깃발은 두 묶음이다.

- **Cursor Projects 풍**: Cursor Projects의 생각(오래가는 프로젝트, 조정만 하는 조정자, 공유 맥락,
  검토로 돌아오는 일, 구독, 여러 사람)을 jadecode 보드에 옮긴 것이다.
- **다른 ADE에서 온 기능**: Orca·Conductor·Vibe Kanban·Claude Squad·T3 Code 같은 다른 에이전트 개발
  환경에서 가져온 것이다.

## 어디에 두는가

깃발 값은 **서버가 한 곳에 둔다**: 워크스페이스의 `.jadecode/features.json`.

```json
{
  "features": {
    "fan_out": true,
    "pr_links": false
  }
}
```

- 파일이 없거나 깨졌으면 모두 꺼짐으로 본다. 모르는 이름은 읽을 때 버린다(옛 판·새 판이 섞여도 깨지지 않는다).
- 화면만 바꾸는 깃발(아래 표의 "화면")도 서버에 둔다. 그래서 휴대폰과 데스크톱이 같은 값을 본다.
  화면마다 다른 값을 두고 싶은 일은 아직 없어서 `prefs.rs`에는 두지 않았다.
- 서버는 시작할 때 파일을 한 번 읽고, `features.set`이 바꾸면 파일과 메모리를 같이 고친다.
  서버가 떠 있는 동안 파일을 손으로 고치면 서버를 다시 띄워야 반영된다.

## 켜고 끄는 법

- **앱**: 설정 › 기능. 묶음마다 스위치가 한 줄씩 있다. 바꾸는 것은 관리자 연결(서버 머신의 앱)만
  할 수 있고, 짝지은 휴대폰은 값을 볼 수만 있다.
- **CLI**: `jadecode features` (목록), `jadecode features on <id>`, `jadecode features off <id>`.
  서버가 떠 있으면 서버에 보내고, 아니면 파일에 바로 쓴다.
- **RPC**:
  - `features.get` (읽기 범위) → `{"features": {id: bool, ...}, "registry": [{id, name, desc, group, scope, default}]}`
  - `features.set` (관리자 범위) — `{"id": "fan_out", "on": true}` 또는 `{"features": {"fan_out": true, "pr_links": false}}`.
    모르는 이름이 하나라도 있으면 아무것도 바꾸지 않고 `-32602`로 거절한다.
    값이 실제로 바뀌면 `global` 주제에 `features.changed`(`{"features": 바뀐 뒤 값 전부, "changed": {id: bool}}`)를 남긴다.
    이 종류는 서버만 쓸 수 있다(에이전트가 `events.append`로 꾸밀 수 없다).
  - `server.hello`의 `capabilities`에 `features`가 있으면 이 서버가 깃발을 안다. 옛 서버면 클라이언트는 모두 꺼짐으로 본다.

## 코드에서 가르는 법

| 어디 | 쓰는 것 |
|---|---|
| 목록·이름 | `jc_proto::features` — `ALL`, `find(id)`, `in_group(g)`, `ids::*` 상수, `FeatureSet` (`jc_core::features`로도 보인다) |
| 파일 | `jc_core::features::{load, save, path}` |
| 서버 | `sh.features.on(ids::FAN_OUT)` (`Shared::features: jc_server::Features`). `Shared`가 없는 곳은 `jc_server::features::is_on(&root, ids::FAN_OUT)` 또는 `Features::for_root(&root)` — 같은 워크스페이스면 같은 값을 가리킨다 |
| 클라이언트 코어 | `Action::LoadFeatures`, `Action::SetFeature { id, on }` → `Outcome::Features(FeatureSet)`. 실패하면 `FEATURE_SET_FAILED`로 시작하는 `Outcome::Error`. `Board::features()`, `Board::set_feature()`, `view_model::latest_features(snap)` |
| 앱 | `s.feature(ids::X)` (구독하며 읽는다: `when(move \|\| s.feature(ids::X), ..)`), `s.set_feature(id, on)`, 시그널 `s.features` |

앱은 시작할 때와 다시 붙을 때 `LoadFeatures`를 보내고, 실시간으로는 `features.changed` 이벤트를 따라간다.

새 기능을 붙일 때는 깃발이 꺼져 있으면 예전 길을 그대로 지나가게 한다. 화면은 깃발이 꺼져 있으면 새
단추·탭·줄을 그리지 않는다.

## 목록

"쪽"은 그 깃발이 무엇을 가르는지다. "서버"는 서버 상태·동작이 필요하고, "화면"은 화면만 바꾼다.

### Cursor Projects 풍

| id | 이름 | 하는 일 | 쪽 |
|---|---|---|---|
| `project_context` | 프로젝트 맥락 파일 | 명세·조사·규칙을 프로젝트 파일로 모은다. 봇들이 읽고 보태며, 앱에서 보고 고치고 더한다 | 서버 |
| `strict_coordinator` | 조정만 하는 오케스트레이터 | 오케스트레이터는 계획하고 맡기기만 하고 코드는 고치지 않는다 | 서버 |
| `fan_out` | 하위 카드로 쪼개기 | 카드를 하위 카드로 나누고, 부모 카드에 하위 카드 진행을 모아 보인다 | 서버 |
| `review_return` | 완료 후 검토 대기 | 워커가 끝낸 일은 스스로 다음 단계로 가지 않고 검토 단계·확인 요청으로 돌아와 사람을 기다린다 | 서버 |
| `automations` | 자동 실행 | 프로젝트마다 일정·조건을 정해 오케스트레이터에게 지시를 보낸다 | 서버 |
| `coordinator_mail` | 오케스트레이터끼리 메시지 | 다른 프로젝트의 오케스트레이터와 말을 주고받는다. 사람에게는 읽기 전용으로 보이고 믿지 않는 에이전트 입력으로 표시된다 | 서버 |
| `task_owners` | 담당자·인수인계 | 카드에 담당자를 둔다. 내 일만 보기, 메모와 함께 다른 사람에게 넘기기 | 서버 |
| `pr_links` | PR 연결 | 카드가 PR 주소와 상태를 기억하고 보드에 칩과 열기 단추를 보인다 | 서버 |

### 다른 ADE에서 온 기능

| id | 이름 | 하는 일 | 쪽 |
|---|---|---|---|
| `best_of_n` | 여러 에이전트로 비교 | 한 카드를 여러 에이전트에게 따로 워크트리를 주어 맡기고, 변경사항을 비교해 하나를 남긴다 | 서버 |
| `diff_notes` | 변경 줄 메모 | 변경사항의 줄에 메모를 달아 에이전트에게 돌려보낸다 | 서버 |
| `git_actions` | 커밋·푸시·PR | 변경사항 탭에서 커밋 메시지 초안을 받아 커밋·푸시하고 PR을 연다 | 서버 |
| `ci_feedback` | CI·리뷰 되먹임 | 실패한 검사와 PR 리뷰 댓글을 에이전트에게 돌려보낸다 | 서버 |
| `checkpoints` | 체크포인트 | 에이전트가 한 번 일할 때마다 워크트리를 저장한다. 목록을 보고 되돌린다 | 서버 |
| `auto_approve` | 자동 승인 | 프로젝트·카드마다 권한 요청을 자동으로 승인한다. 막을 목록에 걸리면 사람에게 묻는다 | 서버 |
| `launch_profiles` | 실행 프로필 | 에이전트·모델·인자를 이름 붙여 두고 워커를 시작할 때 고른다 | 서버 |
| `pause_resume` | 일시정지·재개 | 하던 일을 커밋해 두고 멈췄다가 나중에 맥락과 함께 이어서 한다 | 서버 |
| `agent_switch` | 에이전트 바꿔 넘기기 | 카드의 일을 요약과 함께 다른 에이전트에게 넘긴다 | 서버 |
| `run_scripts` | 준비·실행 스크립트 | 프로젝트마다 워크트리를 만들 때 돌릴 준비 스크립트와, 개발 서버를 띄우는 실행 단추를 둔다 | 서버 |
| `open_in_editor` | 편집기로 열기 | 카드 워크트리를 편집기로 연다(명령은 바꿀 수 있다) | 화면 |
| `worktree_cleanup` | 워크트리 정리 | 주인 없는 워크트리와 끝난 카드의 워크트리를 찾아 지운다 | 서버 |
| `file_browser` | 파일 보기 | 워크트리 파일을 둘러보고 마크다운·그림·글을 미리 본다 | 서버 |
| `attachments` | 파일 첨부 | 입력칸에 파일과 그림을 붙여 보낸다 | 서버 |
| `bot_memory` | 봇 기억 파일 | 봇의 기억 마크다운을 보고 고친다 | 서버 |
| `raw_output` | 원본 출력 보기 | 카드 대화를 에이전트의 원본 출력·로그로 바꿔 본다 | 화면 |
| `usage_meter` | 사용량 | 인스턴스마다 토큰·비용·시간과 합계를 보인다 | 서버 |
| `keyboard_nav` | 키보드 탐색 | j/k로 카드·항목을 옮기고 Enter로 열고 `[` `]`로 탭을 바꾼다 | 화면 |
| `split_view` | 나란히 보기 | 데스크톱에서 카드 둘을 나란히 연다 | 화면 |
| `issue_import` | 이슈에서 시작 | 연결한 GitHub·Linear 이슈를 보고 골라 카드로 시작한다 | 서버 |

## 어떻게 동작하는가

여기 적은 것은 모두 깃발이 켜져 있을 때의 일이다. 꺼져 있으면 아래 RPC·MCP 도구는 `feature_off`로
거절되거나 아예 보이지 않고, 화면에도 아무것도 붙지 않는다. 서버 쪽은 `jc_server::projects`,
화면 쪽은 `jc_app::projects`에 모았다.

### `project_context` — 프로젝트 맥락 파일

- 파일은 `work/<프로젝트>/context/*.md`에 둔다. 카드 파일(`task.md`)이 없으므로 보드는 이 폴더를
  카드로 보지 않는다. 이름은 영문·숫자·`-`·`_`·`.`·공백(→`-`)만 받고 `.md`를 붙인다. 한 파일은
  256KB까지다. 쓰기는 임시 파일에 쓰고 바꿔 끼우므로 반쯤 쓴 파일이 보이지 않는다.
- RPC: `context.list {project}` → `{files: [{name, title, bytes, modified_ms}]}` (제목은 첫 `#` 줄),
  `context.get {project, name}` → `{name, text}`, `context.put {project, name, text, append?}`
  (행동 범위). 쓰면 프로젝트 주제에 `context.changed {name, bytes, append}`를 남긴다.
- 봇: MCP 서버가 `--features project_context`로 뜨면 워커·오케스트레이터 모두 `context_list`,
  `context_read`, `context_write`(기본은 덧붙이기) 도구를 받는다. 지시문에는 "프로젝트 맥락" 묶음이
  붙어 지금 있는 파일과 "일하기 전에 읽고, 알게 된 규칙·결정은 보태라"를 알린다. 카드 워커는
  맥락 폴더를 읽을 수 있는 폴더(`add_dirs`)로도 받는다.
- 앱: 오케스트레이터 머리의 "맥락" 단추(또는 ⌘K "프로젝트 맥락 파일")가 맥락 창을 연다. 왼쪽 목록에서
  고르면 글을 읽어 오고, 고쳐서 저장하면 덮어쓴다. "새 파일"은 이름 칸을 보인다. 좁은 화면에서는
  목록과 글이 위아래로 놓인다.

### `strict_coordinator` — 조정만 하는 오케스트레이터

- 오케스트레이터를 시작할 때 권한 정책에서 `Write`·`Edit`·`MultiEdit`·`NotebookEdit`와 `git add`·
  `git commit`을 허용 목록에서 빼고 거부 목록에 넣는다. 기본 모드도 `default`로 돌린다.
- 권한 요청 길(`permission_prompt` · ACP 훅)에서도 한 번 더 막는다: 오케스트레이터가 고치기 도구나
  `Bash`, ACP의 edit·delete·move·execute를 부르면 사람에게 묻지 않고 거절한다. 기록에는
  `permission.requested`(mode `coordinator_deny`)와 `permission.resolved`(source `coordinator`)가 남는다.
- 지시문에 "조정만 한다" 묶음이 붙어 카드를 만들고 워커에게 맡기라고 알린다. `policy.get`은
  `coordinator {strict, denied, note}`를 함께 준다.
- 앱: 오케스트레이터 머리에 "조정만" 알약이 붙는다.

### `fan_out` — 하위 카드로 쪼개기

- 카드 앞머리의 `parent`(이미 있던 칸)를 부모 관계로 쓴다. `card.add`의 `parent`는 카드 경로·id·
  id 앞부분(6자 이상)을 받아 경로로 바꾼다. 없는 카드면 거절한다(꺼져 있으면 예전처럼 그대로 둔다).
- RPC: `card.split {card, children: ["제목" | {title, body}]}`(최대 20장, 행동 범위)는 부모와 같은
  프로젝트·경로에 하위 카드를 만들고 부모 주제에 `card.split {children}`을 남긴다.
  `cards.links` → `{links: [{card, parent}]}`.
- 하위 카드가 모두 `done`이 되면 부모 주제에 `card.children_done`이 남고, 이 종류는 오케스트레이터를
  깨운다. 오케스트레이터는 `card_split` 도구와 `card_add`의 `parent` 칸을 받는다.
- 앱: 깃발이 켜지면 `cards.links`를 읽고, `card.split`·부모 있는 `card.created`가 오면 다시 읽는다.
  보드 타일과 작업 줄에 "하위 n/m" 칩, 카드 머리에 상위 카드 줄과 "하위 카드 n/m" 묶음(펼치면 하위 카드
  목록과 쪼개기 칸, 줄마다 제목 하나)이 붙는다.

### `review_return` — 완료 후 검토 대기

- 워커가 `report`로 끝냈다고 알리면(`msg.report_done`) 서버가 그 카드에 검토 질문을 연다:
  `msg.ask {question: "검토해 주세요: …", options: ["받기", "돌려보내기"], review: true, summary}`.
  확인 요청 목록에 보통 질문처럼 뜬다.
- 이때 오케스트레이터는 `msg.report_done`으로 깨어나지 않고, 검토가 열려 있는 동안 에이전트의
  `card.advance`는 `review_pending`으로 거절된다. 스스로 다음 단계로 넘기지 못한다.
- 사람이 "받기"로 답하면 다음 단계로 옮기고(마지막 단계면 `done`) `card.review_accepted`를 남긴다.
  "돌려보내기[: 메모]"로 답하면 메모를 붙여 워커에게 다시 맡기고(떠 있는 워커가 없으면 새로 띄운다)
  카드를 `working`으로 돌리며 `card.review_returned`를 남긴다.
- 앱: 카드 머리에 검토 막대(요약, "받기", "돌려보내기" → 메모 칸), 보드 타일·작업 줄에 "검토 대기"
  칩이 붙는다. 답하면 "받았습니다 · 다음 단계: …" 또는 "돌려보냈습니다 · 워커가 다시 봅니다"를 띄운다.
