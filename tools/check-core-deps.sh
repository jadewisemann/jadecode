#!/usr/bin/env bash
# jc-client-core가 휴대폰(Android·iOS)으로도 빌드되는지, 데스크톱·서버 의존성이 새어 들지 않았는지 본다.
#
# 사용: tools/check-core-deps.sh [--no-targets]
#   --no-targets  교차 타깃 검사를 건너뛴다(의존성 나무만 본다)
set -euo pipefail
cd "$(dirname "$0")/.."

# 코어에 들어오면 안 되는 크레이트: 화면 도구, SQLite, 서버, 서버 코어.
forbidden='^(gpui|nsh-[a-z-]+|rusqlite|libsqlite3-sys|jc-core|jc-server|jc-driver|jc-mcp|notify|serde_yaml)$'
deps=$(cargo tree -p jc-client-core -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)
bad=$(echo "$deps" | grep -E "$forbidden" || true)
if [ -n "$bad" ]; then
  echo "jc-client-core 의존성 나무에 들어오면 안 되는 크레이트가 있다:" >&2
  echo "$bad" | sed 's/^/  - /' >&2
  exit 1
fi
echo "의존성 나무 ok ($(echo "$deps" | wc -l | tr -d ' ')개 크레이트)"

if [ "${1:-}" != "--no-targets" ]; then
  for t in aarch64-linux-android aarch64-apple-ios; do
    rustup target add "$t" >/dev/null 2>&1 || true
    cargo check -q -p jc-client-core --target "$t"
    echo "$t ok"
  done
fi
