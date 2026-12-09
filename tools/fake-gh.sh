#!/bin/sh
# 시험·데모용 가짜 gh. 네트워크나 계정에 닿지 않는다.
#
# 서버는 자식 환경을 비우므로 변수 대신 자기 옆 폴더(`gh-state/`)의 파일로 움직인다.
# - `log`: 부른 인자를 한 줄씩 남긴다.
# - `number`: 있으면 `gh pr create`가 쓸 PR 번호(없으면 1).
# - `view.json`: 있으면 `gh pr view`가 그대로 찍는다. 없으면 "no pull requests found"로 실패한다.
# - `gh pr create`는 체크 하나가 도는 `view.json`을 만들고 주소를 찍는다.
#
# 쓰는 곳: e2e 시험기(`jc_e2e::FAKE_GH`, `.e2e/gh`), `tools/screenshots.sh`의 데모 서버.
d="$(dirname "$0")/gh-state"
mkdir -p "$d"
echo "$*" >> "$d/log"
case "$1 $2" in
  "pr view")
    if [ -f "$d/view.json" ]; then cat "$d/view.json"; exit 0; fi
    echo "no pull requests found for branch \"$3\"" >&2
    exit 1;;
  "pr create")
    draft=false
    for a in "$@"; do [ "$a" = "--draft" ] && draft=true; done
    n=$(cat "$d/number" 2>/dev/null || echo 1)
    url="https://example.invalid/demo/app/pull/$n"
    cat > "$d/view.json" <<J
{"number":$n,"url":"$url","state":"OPEN","isDraft":$draft,"headRefName":"h","baseRefName":"main","mergeable":"MERGEABLE","reviewDecision":"","statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""}]}
J
    echo "$url"
    exit 0;;
esac
echo "fake gh: unsupported: $*" >&2
exit 2
