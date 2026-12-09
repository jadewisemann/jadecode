#!/usr/bin/env bash
# 기준 관문(docs/criteria.md의 G1~G5). 하나라도 어기면 종료 코드 1.
#
# 사용: tools/gate.sh [--bench] [--cov] [--ui]
#   기본    서식, clippy, 빌드, 전체 테스트(e2e 시나리오 포함)
#   --ui    클라이언트(GPUI) 기능까지 clippy
#   --bench jc-bench를 돌려 docs/bench-baseline.jsonl과 비교(+20%)
#   --cov   cargo llvm-cov로 줄 커버리지를 재서 docs/coverage-baseline.txt 아래로 내려가면 실패
set -uo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
cd "$HERE"
BENCH=0; COV=0; UI=0
for a in "$@"; do
  case "$a" in
    --bench) BENCH=1;; --cov) COV=1;; --ui) UI=1;;
    *) echo "unknown flag $a" >&2; exit 2;;
  esac
done
FAILED=()
run() { local name=$1; shift; echo "== $name"; if ! "$@"; then FAILED+=("$name"); fi; }

run "G1 fmt" cargo fmt --all -- --check
run "G1 clippy" cargo clippy --workspace --all-targets -- -D warnings
if [ "$UI" = 1 ]; then
  run "G1 clippy(ui)" cargo clippy -p jc-client --features ui --all-targets -- -D warnings
fi
run "G1 build" cargo build --workspace --bins
run "G1+G3 test" cargo test --workspace
run "G1 test(preserve-order)" cargo test -p jc-core --features test-preserve-order

if [ "$BENCH" = 1 ]; then
  echo "== G5 bench"
  cargo build --release -p jc-bench >/dev/null 2>&1
  D=$(mktemp -d "${TMPDIR:-/tmp}/jc-gate-XXXXXX")
  OUT="$D/now.jsonl"
  target/release/jc-bench all "$D/ws" >"$OUT" 2>/dev/null
  if [ -f docs/bench-baseline.jsonl ]; then
    python3 tools/bench-compare.py docs/bench-baseline.jsonl "$OUT" || FAILED+=("G5 bench")
  else
    cp "$OUT" docs/bench-baseline.jsonl
    echo "기준선이 없어 이번 값을 docs/bench-baseline.jsonl로 저장했다"
  fi
  rm -rf "$D"
fi

if [ "$COV" = 1 ]; then
  echo "== G2 coverage"
  # 시나리오가 띄우는 서버·MCP·가짜 에이전트도 계측 바이너리여야 하므로 bins를 먼저 만든다.
  cargo llvm-cov clean --workspace >/dev/null 2>&1
  PCT=$(cargo llvm-cov --workspace --summary-only --json 2>/dev/null \
        | python3 -c 'import json,sys; print(round(json.load(sys.stdin)["data"][0]["totals"]["lines"]["percent"],2))')
  BASE=$(cat docs/coverage-baseline.txt 2>/dev/null || echo 0)
  echo "줄 커버리지 ${PCT}% (기준선 ${BASE}%)"
  python3 -c "import sys; sys.exit(0 if float('$PCT') + 0.05 >= float('$BASE') else 1)" || FAILED+=("G2 coverage")
fi

if [ ${#FAILED[@]} -gt 0 ]; then
  echo "관문 실패: ${FAILED[*]}"
  exit 1
fi
echo "관문 통과"
