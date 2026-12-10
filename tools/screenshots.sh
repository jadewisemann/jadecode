#!/usr/bin/env bash
# 리눅스(GPU 없이)에서 클라이언트 화면을 실제 픽셀로 찍는다.
#
#   tools/screenshots.sh [출력 폴더] [배율] [창 크기]
#   tools/screenshots.sh docs/screenshots/latest 2 1440x900
#
# 필요한 것(우분투): xvfb openbox imagemagick mesa-vulkan-drivers fonts-noto-cjk
#   sudo apt-get install -y xvfb openbox imagemagick mesa-vulkan-drivers fonts-noto-cjk
#
# 어떻게 찍히는가
# - lavapipe(소프트웨어 Vulkan)로 GPUI가 그린다. GPU가 없어도 된다.
# - **창 관리자(openbox)가 꼭 있어야 한다.** 없으면 GPUI X11 백엔드가 창이 보인다는 알림을
#   받지 못해 프레임 루프를 시작하지 않고, 창이 검게 남는다.
# - `GPUI_X11_SCALE_FACTOR`로 배율을 정한다(2 = Retina와 같은 2배 픽셀).
# - 클라이언트의 `JADECODE_SHOTS` 순회가 화면을 하나씩 띄우며 창 영역만 잘라 찍는다.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/docs/screenshots/latest}"
SCALE="${2:-2}"
WIN="${3:-1440x900}"
BIN="${JADECODE_BIN:-$ROOT/target/release}"
DISP="${JADECODE_SHOTS_DISPLAY:-:91}"

for t in Xvfb openbox import python3; do
  command -v "$t" >/dev/null || { echo "필요: $t" >&2; exit 2; }
done
ICD=/usr/share/vulkan/icd.d/lvp_icd.json
[ -f "$ICD" ] || { echo "필요: mesa-vulkan-drivers (lavapipe)" >&2; exit 2; }
[ -x "$BIN/jadecode-client" ] || {
  echo "먼저 빌드: cargo build --release --workspace --features jc-client/ui --bins" >&2
  exit 2
}

W="${WIN%x*}"; H="${WIN#*x}"
SW=$(( (W + 160) * SCALE )); SH=$(( (H + 160) * SCALE ))
TMP="$(mktemp -d "${TMPDIR:-/tmp}/jcshots.XXXXXX")"
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  rm -rf "$TMP"
}
trap cleanup EXIT
# 사용자 설정(워크스페이스 목록·원격 접속)은 임시 폴더 것을 쓴다.
export XDG_CONFIG_HOME="$TMP/config"

Xvfb "$DISP" -screen 0 "${SW}x${SH}x24" -nolisten tcp >/dev/null 2>&1 &
PIDS+=($!)
for _ in $(seq 1 50); do [ -e "/tmp/.X11-unix/X${DISP#:}" ] && break; sleep 0.1; done
export DISPLAY="$DISP" VK_ICD_FILENAMES="$ICD" GPUI_X11_SCALE_FACTOR="$SCALE"
openbox >/dev/null 2>&1 &
PIDS+=($!)
sleep 0.5

shoot() { # <워크스페이스> <출력 폴더>
  JADECODE_SHOTS="$2" JADECODE_WINDOW="$WIN" JADECODE_NO_CONNECTORS=1 JADECODE_LOG=1 \
    timeout 240 "$BIN/jadecode-client" "$1" || true
}

mkdir -p "$OUT"
rm -f "$OUT"/*.png

# 첫 실행 화면(빈 워크스페이스, 앱 안 로컬 백엔드)
"$BIN/jadecode" init "$TMP/empty" --name empty >/dev/null
shoot "$TMP/empty" "$TMP/empty-shots"
cp "$TMP/empty-shots/01-orchestrator.png" "$OUT/00-welcome.png" 2>/dev/null || true

# 데모 워크스페이스(떠 있는 서버에 붙는다)
# 서버의 gh는 가짜다(tools/fake-gh.sh). 데모 PR은 로컬 bare 원격으로만 올라간다.
WS="$TMP/ws"
"$BIN/jadecode" init "$WS" --name demo >/dev/null
mkdir -p "$WS/.e2e" && install -m 755 "$ROOT/tools/fake-gh.sh" "$WS/.e2e/gh"
( cd "$WS" && JADECODE_NO_CONNECTORS=1 JADECODE_GH="$WS/.e2e/gh" JADECODE_PR_POLL_SEC=0 \
    exec "$BIN/jadecode" server >"$TMP/server.log" 2>&1 ) &
PIDS+=($!)
for _ in $(seq 1 50); do [ -S "$WS/.jadecode/jadecode.sock" ] && break; sleep 0.2; done
python3 "$ROOT/tools/demo-seed.py" "$WS" "$BIN/jadecode"
shoot "$WS" "$OUT"

ls -1 "$OUT"
