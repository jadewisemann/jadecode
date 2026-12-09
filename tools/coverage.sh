#!/usr/bin/env bash
# 줄 커버리지(기준 G2). e2e 시나리오가 띄우는 서버·MCP·가짜 에이전트 자식 프로세스까지 센다.
#
# 사용: tools/coverage.sh [json 출력 경로]
# `cargo llvm-cov`만 쓰면 시험 대상이 아닌 패키지의 실행 파일(jadecode, jadecode-mcp)이 계측 폴더에
# 만들어지지 않는다. 그래서 계측 환경을 켜고 바이너리부터 직접 빌드한다.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
cd "$HERE"
OUT=${1:-target/coverage.json}
export CARGO_TARGET_DIR="$HERE/target/llvm-cov-target"
# shellcheck disable=SC1090
source <(cargo llvm-cov show-env --export-prefix)
cargo llvm-cov clean --workspace
cargo build --workspace --bins
cargo test --workspace
mkdir -p "$(dirname "$OUT")"
cargo llvm-cov report --summary-only --json --output-path "$OUT"
cargo llvm-cov report --summary-only | tail -1
python3 -c "import json; print('lines', round(json.load(open('$OUT'))['data'][0]['totals']['lines']['percent'],2))"
