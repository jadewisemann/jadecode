# 시장 비교 (2026-12)

질문은 이것이었다. "OpenBot이나 OpenClaw에 T3 Code를 붙인 조합, 또는 봇이 내장된 Orca 대신 jadecode를 고를 이유가 있는가? 사용성에서 큰 차이는 없는가?"
아래는 공개 저장소, 문서, 이슈 트래커 257곳을 읽고, 별도 검증 단계에서 과장된 주장을 걸러 낸 결과다. 반증된 주장은 본문에서 뺐고 끝에 따로 적었다.

## 이름 정리

- **T3**: pingdotgg/t3code(CLI `t3`)다. Electron 앱과 로컬 Node 서버로 되어 있고, 워크트리·diff·PR 흐름이 성숙했다. MIT 라이선스다.
- **오픈 봇**: Nightly Labs의 OpenBot(openbot.run, PolyForm Noncommercial)일 가능성과 OpenClaw(MIT, 채널 20개 이상)일 가능성이 비슷하다. 어느 쪽이든 실질은 같다. 상주 챗봇 하나와 T3 GUI를 사람이 손으로 엮는 두 앱 구성이다. 공식 연동은 없다. OpenClaw에서 T3로 가는 ACP 경로는 지금 일반 스레드에서 막혀 있고, 우회법과 수정 PR(t3code #35392)이 있다.
- **Orca**: stablyai/orca다. MIT Electron 앱이고 'Orca Bots'가 기본으로 켜져 있다. 봇이 Slack·Linear·GitHub·웹훅·일정으로 일을 받아 새 워크트리의 워커에게 넘기고 PR로 돌려준다. 에이전트는 34종 이상이고, 원격 서버, SSH, 모바일, 한국어 UI, 워크스페이스 칸반이 있다.

비교 범위에 꼭 넣어야 하는 제품이 더 있다. Claude Code in Slack(팀 요금제에서는 Claude Tag), Codex in Slack·Linear, Zed Parallel Agents(같은 GPUI 기반), Conductor, Emdash, Superset, Vibe Kanban(2026-04 이후 커뮤니티 유지), agtx다.

## 결론

**오늘(alpha) 시점에 대부분의 사용자는 Orca를 고를 것이다.** Claude Code 중심 팀이라면 다음 후보는 별도 앱이 필요 없는 1st-party Slack 연동이고, 그다음이 T3 Code다. jadecode를 고를 합리적인 사용자는 다음 조건을 모두 만족하는 좁은 층이다.

- macOS Apple Silicon이나 Linux x86_64를 쓴다.
- Claude Code, OpenCode, omp, pi 중 하나면 충분하다.
- 노트북을 켜 둔 동안만 일이 돌아가도 된다.
- diff와 PR 루프보다 '의도 → 카드 → 승인'으로 흐름을 관리하는 쪽이 중요하다.
- 서명되지 않은 alpha 빌드를 감수한다.

사용성 차이도 작지 않다. 아래 '막는 공백'의 두 항목(상주 실행, 구조화된 diff)은 위 제품을 쓰던 사람이 jadecode로 옮겼을 때 바로 부딪히는 문제다.

## 확인된 우위 (작지만 실재한다)

1. **한 인박스에서 모든 봇의 요청을 처리한다.** 권한 요청과 질문을 오래 기다린 순서로 모으고, J/K로 옮겨 다니며 A/D로 승인과 거절을 한다. 오른쪽에는 카드의 단계와 최근 대화가 함께 보인다. 대기에는 25분 상한이 있고, 요청과 결정은 일지에 남는다. T3에서는 승인이 스레드마다 흩어져 있고, Orca에서는 봇별 Home에 나뉘어 있다.
2. **수집에서 회신까지 한 데이터 모델에 있다.** 들어온 일 → 카드 → 단계 열 → 회신 대기 → 답장(사람 승인 뒤에만)이 한 보드에서 이어진다. 봇 + T3 조합에서는 'Slack 요청이 어느 스레드와 PR이 됐는가'를 사람이 기억해야 한다.
3. **task.md 파일이 정본이다.** 본문은 사람이나 에이전트가 자유롭게 고치고 git으로 다룰 수 있다. 앞머리의 `jadecode:` 칸은 서버가 비교 후 맞바꾸기로 지킨다. 데이터가 앱 안에 갇히지 않는다.
4. **하나의 로컬 앱이다.** 위 흐름이 실제 에이전트로 끝까지 돈다(`tools/full.sh`). 커넥터는 로컬 MCP 프로세스이고 비밀 값은 0600 파일에 있다.
5. **턴마다 토큰과 비용을 보여 준다.** 비교 표에서 빠졌지만 장점이 될 수 있다.

## 철회하거나 약해진 주장

- **한국어 UI**: 철회한다. T3와 Orca 모두 한국어를 포함해 10개 이상의 로캘을 지원한다. 남는 사실은 'GPUI에서 한글 IME 조합을 직접 고쳤다'는 구현뿐이고, 경쟁 제품보다 낫다는 근거는 없다.
- **칸반이 1급 화면이라는 점**: 철회한다. Orca 코드에 워크스페이스 칸반이 있다.
- **네이티브라서 가볍고 빠르다**: 측정하기 전까지 마케팅에서 뺀다. Zed가 같은 GPUI로 병렬 에이전트를 이미 제공하고, jadecode의 GUI 메모리와 프레임 시간은 아직 한 번도 재지 않았다. 서버 RSS 89MB와 T3의 516MiB(Electron 프로세스 다섯 개와 서버의 PSS 합)는 지표가 달라 나란히 둘 수 없다.
- **보수적인 기본 격리**: 약해졌다. 범위 밖 쓰기를 서버가 거부하는 장치는 ACP 백엔드(opencode, omp)에만 걸린다. 주 백엔드인 claude에는 정책 파일과 MCP 격리 정도만 적용된다.
- **충돌 복구가 증명됐다**: 약해졌다. `tools/crash-test.sh`는 응답을 버리고 색인 정합성과 seq 공백만 본다. '응답을 받은 seq는 사라지지 않는다'는 계약은 아직 시험하지 않았다.

## 막는 공백 (우선순위 순)

| 순위 | 공백 | 지금 상태 | 누가 더 잘하나 |
|---|---|---|---|
| 1 | 상주 실행과 원격 승인 | 앱을 닫으면 내장 백엔드와 워커가 함께 끝난다. `jadecode server`를 따로 띄울 수는 있지만 서비스 설치가 없고 원격·모바일 승인이 없다 | Orca, OpenBot, T3, OpenClaw |
| 2 | 단계 종료 조건과 사람 절차 강제 | SPEC의 핵심 약속인데 구현돼 있지 않다. `card.advance`는 경로만 따른다 | 아무도 1급 기능으로 하지 않는다(agtx, Orca 결정 게이트, T3 Workflows가 부분적) |
| 3 | 구조화된 diff와 라인 코멘트 | 원시 `git diff` 텍스트를 그대로 보여 준다 | T3, Orca, Cline Kanban, Zed |
| 4 | 네이티브 커밋·PR과 체크 상태 | 'PR' 버튼은 워커에게 프롬프트만 보낸다 | T3, Orca |
| 5 | 일반 ACP 드라이버와 Codex | 4종만 지원한다 | Orca(34종 이상), T3(ACP 레지스트리) |
| 6 | GUI 실측 | 프레임 시간과 GUI 메모리를 잰 적이 없다 | T3(회귀 하네스) |
| 7 | 배포 신뢰 | LICENSE 파일 없음, macOS 공증 없음, Windows·Intel Mac·ARM Linux 빌드 없음 | 전부 |
| 8 | 워크트리 수명 관리 | 셋업 스크립트, 공유 경로, 정리 규칙이 없다 | Orca, T3 |
| 9 | 실시간 양방향 채널 | Slack은 MCP 폴링(기본 60초, 최소 15초)이고 Node가 필요하다 | 1st-party Slack 연동, OpenClaw, Orca |
| 10 | 그 밖 | 내장 터미널, 체크포인트·되돌리기, 일정 자동화, 데스크톱 알림, 자기개선 고리 | T3, Orca |

2번은 jadecode가 유일하게 뚜렷이 차별화될 수 있는 개념이다. 다만 'Orca, T3, agtx에 1급 기능으로 없다'는 말은 각 제품의 1차 출처로 다시 확인한 뒤에만 쓴다.

## 측정 기준

비교에서 나온 기준과 그 기준을 어떻게 재는지는 [criteria.md](criteria.md)에 있다.

## 출처

주요 1차 출처만 적는다.

- T3 Code: https://github.com/pingdotgg/t3code, 권한 모드 문서 `docs/user/permission-modes.md`, 메모리 이슈 #16997, ACP 이슈 #35320
- OpenBot: https://github.com/nightly-labs/openbot
- OpenClaw: https://github.com/openclaw/openclaw, 문서 PR #189110
- Orca: https://github.com/stablyai/orca, 이슈 #53209(Windows, 닫힘), #29899(Windows, 열림)
- Zed Parallel Agents: https://zed.dev/docs/ai/parallel-agents
- Claude Code in Slack: https://code.claude.com/docs/en/slack
- Codex in Slack: https://developers.openai.com/codex/integrations/slack
- Vibe Kanban 종료 공지: https://vibekanban.com/blog/shutdown
