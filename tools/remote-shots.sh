#!/usr/bin/env bash
# 휴대폰 원격 접속 페이지를 실제 브라우저(Playwright 크로미움)로 찍는다.
#
#   tools/remote-shots.sh [출력 폴더]      기본 docs/screenshots/remote
#
# 필요: node와 playwright(크로미움). jadecode는 target/debug(또는 JADECODE_BIN 폴더)의 것을 쓴다.
# HOME·XDG_CONFIG_HOME을 임시 폴더로 바꿔 돌린다(실제 사용자 설정은 건드리지 않는다).
# 워크스페이스 셋(데모 데이터를 넣은 것, 조용한 것, 서버가 꺼진 것)과 게이트웨이를 띄우고
# 휴대폰 크기(390x844, 배율 1)로 첫 화면·새 워크스페이스·확인 요청을 찍는다.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/docs/screenshots/remote}"
BIN="${JADECODE_BIN:-$ROOT/target/debug}"
J="$BIN/jadecode"
PORT="${JADECODE_REMOTE_PORT:-7399}"
[ -x "$J" ] || { echo "먼저 빌드: cargo build --bins" >&2; exit 2; }
command -v node >/dev/null || { echo "필요: node + playwright" >&2; exit 2; }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/jcremote.XXXXXX")"
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  sleep 1
  rm -rf "$TMP"
}
trap cleanup EXIT
export HOME="$TMP/home" XDG_CONFIG_HOME="$TMP/config" JADECODE_NO_CONNECTORS=1
mkdir -p "$HOME/jadecode"

serve() { # <워크스페이스>
  ( cd "$1" && exec "$J" server >"$1.log" 2>&1 ) &
  PIDS+=($!)
  for _ in $(seq 1 50); do [ -S "$1/.jadecode/jadecode.sock" ] && break; sleep 0.2; done
}

"$J" init "$HOME/jadecode/shop" --name "쇼핑몰" >/dev/null
serve "$HOME/jadecode/shop"
python3 "$ROOT/tools/demo-seed.py" "$HOME/jadecode/shop" "$J" >/dev/null
"$J" init "$HOME/jadecode/infra" --name "인프라" >/dev/null
serve "$HOME/jadecode/infra"
"$J" init "$HOME/jadecode/blog" --name "블로그" >/dev/null

"$J" remote enable --no-service --addr "127.0.0.1:$PORT" --root "$HOME/jadecode" >/dev/null
"$J" remote serve >"$TMP/remote.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do
  (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null && break
  sleep 0.2
done
CODE="$("$J" remote pair | sed -n 's/^코드: //p' | tr -d -)"
mkdir -p "$OUT"
node "$ROOT/tools/remote-shots.cjs" "http://127.0.0.1:$PORT" "$CODE" "$OUT"
ls -1 "$OUT"
