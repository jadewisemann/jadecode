#!/usr/bin/env python3
"""화면 확인용 데모 데이터를 넣는다(떠 있는 서버에 RPC로).

사용: tools/demo-seed.py <워크스페이스> <jadecode 바이너리>

- 데모 git 레포를 만들고 그 레포에 연결한 프로젝트를 만든다.
- 단계·상태가 섞인 카드 여러 장, 한 카드에는 대화·도구 호출·권한 요청·질문 이력과 워크트리 변경사항을 넣는다.
- 검증 단계 종료 조건(policy/stages.toml)을 붙이고, 그 조건 일부를 채운 카드가 사람 승인을 기다리게 한다.
- 서버의 gh가 가짜(`<ws>/.e2e/gh`, tools/fake-gh.sh)면 한 카드의 PR을 실제로 열고(로컬 bare 원격) 체크 통과를 기록한다.
- PR을 연 끝난 카드에는 커밋하지 않은 잠금 파일 변경을 두고, 그래서 워크트리를 남겼다는 기록을 넣는다.
"""
import json
import os
import subprocess
import sys

# main()이 채운다. 시험은 모듈로 읽어 직접 채운다(crates/jc-e2e/tests/demo_seed.rs).
ws, jc = None, None
env = dict(os.environ, GIT_AUTHOR_NAME="demo", GIT_AUTHOR_EMAIL="demo@example.com",
           GIT_COMMITTER_NAME="demo", GIT_COMMITTER_EMAIL="demo@example.com")


def rpc(method, params, refused=None):
    """`refused`: 이 이유(`data.reason`)의 거절은 바라던 결과다. 오류를 돌려주고 찍지 않는다."""
    out = subprocess.run([jc, "rpc", method, json.dumps(params)], cwd=ws,
                         capture_output=True, text=True)
    if out.returncode != 0 and refused:
        try:
            err = json.loads(out.stdout).get("error", {})
        except Exception:
            err = {}
        if (err.get("data") or {}).get("reason") == refused:
            return {"error": err}
    if out.returncode != 0:
        # `jadecode rpc`는 오류 프레임을 stdout에 쓴다. 둘 다 찍어야 까닭이 보인다.
        print("rpc fail", method, out.stdout.strip(), out.stderr.strip(), file=sys.stderr)
        return {}
    try:
        v = json.loads(out.stdout)
    except Exception:
        print("bad json", out.stdout, file=sys.stderr)
        return {}
    return v.get("result", v)


def git(d, *a):
    subprocess.run(["git", "-C", d, *a], check=True, env=env, capture_output=True)


def project_of(rel):
    return rel.split("/")[1]


def card_topic(rel):
    p = rel.split("/")
    return f"project/{p[1]}/card/{p[2]}"


# 본문은 실제 생산자(서버·MCP 도구)가 쓰는 모양 그대로 만든다(jc_core::proto::body).
# 모양이 어긋나면 화면이 줄을 버리고 server.stats의 malformed_bodies가 는다.
def started(inst, role, bot, card=None, project=None):
    # 서버 instances.rs의 instance.started. 데모라 세션·pid는 지어낸 값이다.
    b = {"instance": inst, "role": role, "bot": bot, "bot_model": None,
         "session_id": f"demo-{inst}", "pid": 0, "agent": "claude",
         "protocol": "claude-stream-json", "cwd": ws, "card": card, "policy": None}
    if project:
        b["project"] = project
    return b


def output(who, text):
    return {"instance": who["instance"], "bot": who["bot"], "kind": "text", "text": text}


def tool_use(who, tool, input):
    return {"instance": who["instance"], "bot": who["bot"], "tool": tool, "input": input}


def turn_end(who, turn, inp, out, cost):
    return {"instance": who["instance"], "turn": turn, "num_turns": 1, "is_error": False,
            "usage": {"input": inp, "output": out, "cache_create": 0, "cache_read": 0,
                      "cost_usd": cost, "model": None},
            "text": None}


def human(who, text):
    return {"instance": who["instance"], "text": text, "from": "human"}


def actor(who):
    return {"role": who["role"], "instance": who["instance"], "card": who.get("card")}


# webapp의 검증 단계 종료 조건. 명령·완료 보고는 채우고 리뷰·사람 승인은 남긴다.
GATE_POLICY = """
# 데모(tools/demo-seed.py): webapp 카드는 검증을 넘기려면 아래를 모두 채워야 한다.
[project.webapp.stage.verify]
exit = [
  { command = "git diff --check", timeout_sec = 60 },
  { report = "done" },
  { review = "reviewer" },
  { human = true },
]
"""


def write(root, rel, text):
    path = os.path.join(root, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    mode = "wb" if isinstance(text, bytes) else "w"
    with open(path, mode) as f:
        f.write(text)


# 데모 레포의 첫 커밋.
BASE_FILES = {
    "README.md": "# demo-app\n\n로그인과 결제 화면 예제.\n",
    "package.json": '{\n  "name": "demo-app",\n  "version": "1.4.2",\n  "scripts": {\n'
                    '    "test": "vitest run"\n  }\n}\n',
    "package-lock.json": '{\n  "name": "demo-app",\n  "version": "1.4.2",\n  "lockfileVersion": 3,\n'
                         '  "requires": true\n}\n',
    "src/login.ts": """import { track } from "./analytics";
import { isEmail } from "./util";

export interface LoginForm {
  email: HTMLInputElement;
  password: HTMLInputElement;
}

export function canSubmit(form: HTMLFormElement) {
  return form.checkValidity();
}

export async function submit(form: HTMLFormElement, fields: LoginForm) {
  if (!canSubmit(form)) {
    return false;
  }
  if (!isEmail(fields.email.value)) {
    fields.email.focus();
    return false;
  }
  track("login_submit");
  const res = await fetch("/api/login", { method: "POST", body: new FormData(form) });
  return res.ok;
}
""",
    "src/util.ts": """// 폼 입력 검사 도우미.
export function isEmail(v: string) {
  return /^[^@\\s]+@[^@\\s]+$/.test(v);
}

export function isBlank(v: string) {
  return v.trim().length === 0;
}

export function minLength(v: string, n: number) {
  return v.length >= n;
}
""",
    "src/legacy-submit.js": """// 예전 제출 처리. login.ts로 옮겼다.
export function legacySubmit(form) {
  form.submit();
}
""",
}


def safari_changes(wt):
    """Safari 카드 워크트리의 변경사항: 수정·새 파일·이름 바꿈·삭제·바이너리·생성 파일이 섞인 diff."""
    write(wt, "src/login.ts", BASE_FILES["src/login.ts"]
          .replace('from "./util"', 'from "./form/validity"')
          .replace("export function canSubmit(form: HTMLFormElement) {\n",
                   "// Safari는 :invalid 계산이 늦다. 첫 제출에서만 다시 확인한다.\n"
                   "let firstSubmit = true;\n\n"
                   "export function canSubmit(form: HTMLFormElement) {\n"
                   "  if (firstSubmit) {\n    firstSubmit = false;\n    form.reportValidity();\n  }\n")
          .replace('track("login_submit");', 'track("login_submit", { safari: isSafari() });')
          + "\nfunction isSafari() {\n"
            "  return /^((?!chrome|android).)*safari/i.test(navigator.userAgent);\n}\n")
    os.makedirs(os.path.join(wt, "src", "form"), exist_ok=True)
    git(wt, "mv", "src/util.ts", "src/form/validity.ts")
    write(wt, "src/form/validity.ts", BASE_FILES["src/util.ts"].replace(".test(v);", ".test(v.trim());"))
    git(wt, "rm", "-q", "src/legacy-submit.js")
    write(wt, "README.md", BASE_FILES["README.md"]
          + "\n## 지원 브라우저\n\n- Safari 16 이상 (15는 폴리필 필요)\n- Chrome·Edge 최신 두 판\n")
    for rel in ("package.json", "package-lock.json"):
        write(wt, rel, BASE_FILES[rel].replace("1.4.2", "1.4.3"))
    write(wt, "src/login.test.ts", """import { describe, expect, it, vi } from "vitest";
import { canSubmit } from "./login";

describe("canSubmit", () => {
  it("첫 제출에서 reportValidity를 부른다", () => {
    const form = { reportValidity: vi.fn(), checkValidity: () => true };
    expect(canSubmit(form as unknown as HTMLFormElement)).toBe(true);
    expect(form.reportValidity).toHaveBeenCalledTimes(1);
  });
});
""")
    # 바이너리 새 파일(PNG 머리 + 0 바이트).
    write(wt, "public/safari-pinned-tab.png", b"\x89PNG\r\n\x1a\n" + bytes(64))


def gate_card(src):
    """단계 종료 조건이 걸린 카드: 검증 단계에서 사람 승인을 기다린다.

    다른 카드를 다 옮긴 뒤 policy/stages.toml에 조건을 붙인다(먼저 붙이면 위의 card.advance가 막힌다).
    그다음 카드를 넘겨 보면 서버가 명령을 돌리고 card.exit_checked(ok=false)를 남긴 채 거절한다.
    """
    title = "비밀번호 재설정 메일 링크 만료"
    r = rpc("card.add", {"project": "webapp", "title": title,
                         "body": f"## 목표\n\n{title}: 재설정 링크가 30분 뒤 만료되게 한다.\n\n"
                                 "## 완료 조건\n\n- [x] 만료 시간 검사\n- [x] 테스트\n- [ ] 리뷰와 승인\n"})
    rel = r.get("path")
    if not rel:
        return
    for _ in range(2):  # 구체화 → 구현 → 검증
        rpc("card.advance", {"card": rel})
    slug = rel.split("/")[2]
    wt = os.path.join(ws, rel, "demo-app")
    git(src, "worktree", "add", "-q", "-b", "jc/" + slug, wt)
    with open(os.path.join(wt, "src", "reset.ts"), "w") as f:
        f.write("export const RESET_TTL_MS = 30 * 60 * 1000;\n\n"
                "export function expired(issuedAt: number, now = Date.now()) {\n"
                "  return now - issuedAt > RESET_TTL_MS;\n}\n")
    w = {"instance": "w-01kx3", "role": "worker", "bot": "worker", "card": rel}
    rv = {"instance": "w-01kx9", "role": "worker", "bot": "reviewer", "card": rel}
    for kind, body in [
        ("instance.started", started(w["instance"], "worker", "worker", card=rel, project="webapp")),
        ("instance.output", output(w, "만료 검사를 넣고 테스트를 통과했습니다. 검증 단계 조건대로 완료 보고를 남기고 리뷰를 요청하겠습니다.")),
        ("msg.report_done", {"status": "done", "summary": "재설정 링크가 30분 뒤 만료됩니다. 단위 테스트 3건을 더했습니다.",
                             "actor": actor(w)}),
        ("instance.started", started(rv["instance"], "worker", "reviewer", card=rel, project="webapp")),
        ("instance.output", output(rv, "리뷰어입니다. 만료 시각을 서버 시간으로 계산하는지 보고 있습니다.")),
    ]:
        rpc("events.append", {"topic": card_topic(rel), "kind": kind, "body": body})
    with open(os.path.join(ws, "policy", "stages.toml"), "a") as f:
        f.write(GATE_POLICY)
    # 리뷰와 사람 승인이 남아 거절된다(바라던 결과). 명령 결과는 card.exit_checked에 남는다.
    rpc("card.advance", {"card": rel}, refused="exit_unmet")


def pr_card(src, rel, title):
    """열린 PR이 있는 카드: 서버가 브랜치를 올리고 gh로 PR을 연 뒤 체크 통과를 기록한다.

    서버의 gh가 워크스페이스의 가짜(`.e2e/gh`)일 때만 한다. 진짜 gh는 부르지 않는다.
    가짜 gh는 옆 폴더 `gh-state/`의 파일로 움직인다(번호·`gh pr view` 답).
    """
    if not rel or not os.path.exists(os.path.join(ws, ".e2e", "gh")):
        return
    state = os.path.join(ws, ".e2e", "gh-state")
    os.makedirs(state, exist_ok=True)
    remote = src + ".git"
    if not os.path.exists(remote):
        subprocess.run(["git", "clone", "-q", "--bare", src, remote], check=True, env=env,
                       capture_output=True)
        git(src, "remote", "add", "origin", remote)
        git(src, "fetch", "-q", "origin")
    slug = rel.split("/")[2]
    wt = os.path.join(ws, rel, "demo-app")
    git(src, "worktree", "add", "-q", "-b", "jc/" + slug, wt)
    with open(os.path.join(wt, "package.json"), "w") as f:
        f.write('{\n  "name": "demo-app",\n  "dependencies": { "undici": "6.21.1" }\n}\n')
    git(wt, "add", ".")
    git(wt, "commit", "-qm", "의존성 보안 업데이트")
    with open(os.path.join(state, "number"), "w") as f:
        f.write("42\n")
    rpc("card.pr_open", {"card": rel, "title": title})
    ok = {"status": "COMPLETED", "conclusion": "SUCCESS"}
    with open(os.path.join(state, "view.json"), "w") as f:
        json.dump({"number": 42, "url": "https://example.invalid/demo/app/pull/42", "state": "OPEN",
                   "isDraft": False, "mergeable": "MERGEABLE", "reviewDecision": "APPROVED",
                   "statusCheckRollup": [ok, ok, ok]}, f)
    rpc("card.pr_status", {"card": rel})


def kept_card(rel):
    """PR을 연 끝난 카드: 브랜치는 올라갔지만 커밋하지 않은 잠금 파일 변경이 남아 워크트리를 남겼다.

    정리(cleanup = "on_done")는 올라간 커밋만 있는 워크트리는 지우므로, 남길 이유는 커밋하지 않은 파일이다.
    """
    if not rel:
        return
    wt = os.path.join(ws, rel, "demo-app")
    if os.path.isdir(wt):
        with open(os.path.join(wt, "package-lock.json"), "w") as f:
            f.write('{\n  "name": "demo-app",\n  "lockfileVersion": 3\n}\n')
    rpc("events.append", {"topic": card_topic(rel), "kind": "card.worktree_preserved",
                          "body": {"repo": "demo-app", "path": f"{rel}/demo-app", "reason": "dirty",
                                   "detail": "1 uncommitted or untracked file: package-lock.json",
                                   "trigger": "done", "files": ["package-lock.json"], "count": 1}})


def main():
    global ws, jc
    ws, jc = sys.argv[1], sys.argv[2]
    # 모양이 어긋난 본문 수. 끝에서 늘지 않았는지 본다.
    malformed = rpc("server.stats", {}).get("malformed_bodies", 0)
    src = os.path.join(os.path.dirname(os.path.abspath(ws)), "demo-app")
    os.makedirs(os.path.join(src, "src"), exist_ok=True)
    git(src, "init", "-q", "-b", "main")
    for rel, text in BASE_FILES.items():
        write(src, rel, text)
    git(src, "add", ".")
    git(src, "commit", "-qm", "init")

    rpc("project.add", {"name": "webapp", "repo_path": src})
    rpc("project.add", {"name": "docs-site"})

    # 오케스트레이터 대화: 들어온 일 → 사람의 부탁 → 오케스트레이터의 답과 행동.
    orch = {"instance": "o-01kp3", "role": "orchestrator", "bot": "orchestrator"}
    rpc("intake.add", {"project": "webapp", "title": "결제 페이지에서 쿠폰이 두 번 적용돼요",
                       "body": "모바일 결제 페이지에서 쿠폰을 한 번 눌렀는데 할인이 두 번 들어갔다는 문의입니다.",
                       "source": "slack", "from": "김하늘"})
    for kind, body in [
        ("instance.started", started(orch["instance"], "orchestrator", "orchestrator", project="webapp")),
        ("msg.human", human(orch, "사파리 로그인 문의랑 결제 영수증 문구 건, 카드로 만들어서 진행해 줘.")),
        ("instance.output", output(orch, "확인했습니다. Safari 로그인 문제는 재현 경로가 분명해서 바로 카드로 만들고 워커를 붙이겠습니다. 결제 영수증 문구는 구체화 단계에 두겠습니다.")),
        ("instance.tool_use", tool_use(orch, "mcp__jadecode__card_add", {"title": "Safari 로그인 버튼이 눌리지 않음"})),
    ]:
        rpc("events.append", {"topic": "project/webapp", "kind": kind, "body": body})

    cards = [
        ("webapp", "Safari 로그인 버튼이 눌리지 않음", "working", 1),
        ("webapp", "결제 영수증 메일 문구 다듬기", "idle", 0),
        ("webapp", "API rate limit 429 응답 처리", "blocked", 2),
        ("webapp", "의존성 보안 업데이트", "done", 3),
        ("webapp", "다크 모드 대비 개선", "idle", 0),
        ("docs-site", "설치 가이드 스크린샷 교체", "working", 1),
        ("docs-site", "검색 결과 정렬 버그", "failed", 2),
    ]
    first = None
    rels = {}
    for project, title, status, steps in cards:
        r = rpc("card.add", {"project": project, "title": title,
                             "body": f"## 목표\n\n{title}.\n\n## 완료 조건\n\n- [ ] 재현 확인\n- [ ] 수정과 테스트\n- [ ] PR\n"})
        rel = r.get("path")
        if not rel:
            continue
        for _ in range(steps):
            rpc("card.advance", {"card": rel})
        rpc("card.set_status", {"card": rel, "status": status})
        rels[title] = rel
        if first is None:
            first = rel

    if first:
        parts = first.split("/")
        topic = f"project/{parts[1]}/card/{parts[2]}"
        # 워크트리와 변경사항
        wt = os.path.join(ws, first, "demo-app")
        git(src, "worktree", "add", "-q", "-b", "jc/" + parts[2], wt)
        safari_changes(wt)
        me = {"instance": "w-01kq7", "role": "worker", "bot": "worker", "card": first}
        rv = {"instance": "w-01kr2", "role": "worker", "bot": "reviewer", "card": first}
        npm = {"instance": me["instance"], "tool": "Bash", "tool_use_id": "toolu_demo_1",
               "input": {"command": "npm test -- login"}, "mode": "ask_human"}
        for kind, body in [
            # 워커를 띄우기 전에 서버가 새 워크트리를 준비한다(policy/stages.toml의 [worktree]).
            ("card.worktree_setup", {"repo": "demo-app", "ok": True, "required": False,
                                     "steps": [{"cmd": "pnpm install --frozen-lockfile", "exit_code": 0,
                                                "ms": 8421, "detail": "exit 0"}],
                                     "shared": [{"path": ".env.local", "ok": True, "detail": "linked"}],
                                     "log": f".jadecode/logs/worktree/{parts[1]}/{parts[2]}/demo-app.log"}),
            ("instance.started", started(me["instance"], "worker", "worker", card=first, project="webapp")),
            ("msg.human", human(me, "iOS 17 사파리에서 로그인 버튼이 안 눌린다는 문의가 왔어요. 재현부터 해 주세요.")),
            ("instance.output", output(me, "재현해 보겠습니다. 먼저 로그인 폼 코드를 읽습니다.")),
            ("instance.tool_use", tool_use(me, "Read", {"file_path": "src/login.ts"})),
            ("instance.tool_use", tool_use(me, "Grep", {"pattern": "checkValidity"})),
            ("instance.output", output(me, "원인을 찾았습니다. Safari는 `:invalid` 상태를 늦게 계산해서 첫 제출 때 `checkValidity()`가 false를 돌려줍니다. 제출 직전에 `reportValidity()`를 먼저 부르도록 고치겠습니다.")),
            ("instance.tool_use", tool_use(me, "Edit", {"file_path": "src/login.ts"})),
            ("instance.file_written", {"instance": me["instance"], "path": "src/login.test.ts", "ok": True}),
            ("instance.turn_end", turn_end(me, 1, 18234, 1410, 0.071)),
            ("permission.requested", npm),
            # 첫 요청은 사람이 허용한 것으로 닫는다. 같은 요청이 인박스에 두 번 남지 않게 한다.
            ("permission.resolved", {"instance": me["instance"], "tool": "Bash", "decision": "allow",
                                     "source": "human", "message": ""}),
            ("instance.started", started(rv["instance"], "worker", "reviewer", card=first, project="webapp")),
            ("instance.output", output(rv, "리뷰어입니다. 변경 내용을 봤습니다. `reportValidity()`는 오류 말풍선을 띄우니, 사용자가 이미 고친 입력에도 말풍선이 한 번 더 뜰 수 있습니다. 첫 제출에서만 부르는 편이 안전합니다.")),
            ("instance.tool_use", tool_use(rv, "Read", {"file_path": "src/login.ts"})),
            ("msg.human", human(me, "좋은 지적이에요. 워커가 그렇게 고쳐 주세요.")),
            ("instance.output", output(me, "첫 제출에서만 부르도록 바꾸고 테스트를 돌리겠습니다.")),
            ("permission.requested", {**npm, "tool_use_id": "toolu_demo_2"}),
            ("msg.ask", {"question": "Safari 15도 지원 대상인가요? 지원한다면 폴리필을 넣어야 합니다.", "actor": actor(me)}),
        ]:
            if kind == "permission.resolved":
                body = {**body, "request_seq": last_seq}
            r = rpc("events.append", {"topic": topic, "kind": kind, "body": body})
            last_seq = r.get("seq", 0) if isinstance(r, dict) else 0

    if first:
        for kind, body in [
            ("instance.tool_use", tool_use(orch, "mcp__jadecode__instance_start", {"card": first, "bot": "worker"})),
            ("instance.output", output(orch, "Safari 로그인 카드에 워커를 붙였습니다. 결제 영수증 문구와 다크 모드 대비는 구체화 단계에 두었고, 지금 일하는 카드가 끝나면 이어서 붙이겠습니다.\n\n- 진행 중: Safari 로그인 버튼\n- 막힘: API rate limit 429 (스테이징 키 만료)")),
            ("instance.turn_end", turn_end(orch, 1, 9120, 612, 0.031)),
            ("msg.human", human(orch, "다크 모드 대비도 이번 주 안에 챙겨줘. 급하진 않아.")),
            ("instance.output", output(orch, "알겠습니다. 기준은 WCAG AA(본문 4.5:1)로 잡고, 이번 주 목요일까지 끝내도록 순서를 잡겠습니다.")),
        ]:
            rpc("events.append", {"topic": "project/webapp", "kind": kind, "body": body})

    # 다른 카드에도 짧은 대화를 남겨 목록 미리보기가 보이게 한다.
    t429, tshot, tsort, tdeps = ("API rate limit 429 응답 처리", "설치 가이드 스크린샷 교체",
                                 "검색 결과 정렬 버그", "의존성 보안 업데이트")

    def worker(inst, bot, title):
        return {"instance": inst, "role": "worker", "bot": bot, "card": rels.get(title)}

    w429, wshot = worker("w-01ks4", "worker", t429), worker("w-01kt8", "worker", tshot)
    wsort, wdeps = worker("w-01kv1", "researcher", tsort), worker("w-01kw0", "worker", tdeps)
    others = {
        t429: [
            ("msg.human", human(w429, "429가 오면 재시도하도록 해 주세요.")),
            ("instance.output", output(w429, "Retry-After 헤더를 따르는 백오프를 넣었습니다. 다만 스테이징 키가 만료돼서 통합 테스트가 막혔습니다.")),
            ("msg.ask", {"question": "새 스테이징 키를 받을 수 있을까요?", "actor": actor(w429)}),
        ],
        tshot: [
            ("instance.output", output(wshot, "macOS 15 화면으로 7장 중 4장을 바꿨습니다. 나머지 3장을 찍는 중입니다.")),
        ],
        tsort: [
            ("instance.output", output(wsort, "정렬 기준이 로케일마다 달라서 생긴 문제입니다. Intl.Collator로 바꾸는 안을 정리했습니다.")),
            ("msg.error", {"message": "빌드가 실패했습니다: docs 빌드 캐시가 깨졌습니다.", "actor": actor(wsort)}),
        ],
        tdeps: [
            ("msg.report_done", {"status": "done", "summary": "보안 공지 2건에 해당하는 패키지를 올리고 테스트를 통과했습니다. PR #42를 열었습니다.",
                                 "actor": actor(wdeps)}),
        ],
    }
    starts = {t429: w429, tshot: wshot, tsort: wsort, tdeps: wdeps}
    for title, evs in others.items():
        rel = rels.get(title)
        if not rel:
            continue
        # 실제 서버처럼 말하기 전에 instance.started를 남긴다(화면이 봇 이름을 여기서 읽는다).
        w = starts[title]
        evs = [("instance.started", started(w["instance"], "worker", w["bot"], card=rel, project=project_of(rel)))] + evs
        for kind, body in evs:
            rpc("events.append", {"topic": card_topic(rel), "kind": kind, "body": body})

    pr_card(src, rels.get(tdeps), tdeps)
    kept_card(rels.get(tdeps))
    gate_card(src)

    print("seeded", first)
    grew = rpc("server.stats", {}).get("malformed_bodies", 0) - malformed
    if grew:
        print(f"malformed_bodies +{grew}: 본문 모양이 생산자와 다르다", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
