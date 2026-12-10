#!/usr/bin/env bash
# Android 에뮬레이터 스모크 시험: APK를 깔고, 이 기계에 jadecode 서버를 띄운 뒤
# QR 링크(jadecode://pair)로 앱을 열어 짝짓고 셸이 뜨는지 본다. 단계마다 스크린샷을 남긴다.
#
# 에뮬레이터 안에서 이 기계는 10.0.2.2다. 서버는 0.0.0.0에 토큰 없이 뜨므로 짝짓기만 받는다.
#
# 사용: tools/android-smoke.sh <apk> <jadecode 실행 파일> <결과 폴더>
set -euo pipefail
apk=$1
jc=$(realpath "$2")
out=$(realpath -m "$3")
mkdir -p "$out"
app=dev.jadewisemann.jadecode
port=7799

# 단계마다 시각을 찍고, adb 한 번이 멈춰도 시험 전체가 걸리지 않게 시간을 둔다.
step() { echo "[$(date +%T)] $*"; }
a() { timeout 120 adb "$@"; }

shot() {
  a exec-out screencap -p > "$out/$1.png"
  step "스크린샷: $1"
}

finish() {
  a logcat -d > "$out/logcat.txt" 2>/dev/null || true
  [ -n "${server_pid:-}" ] && kill "$server_pid" 2>/dev/null || true
}
trap finish EXIT

# 1. 서버: 프로젝트 하나와 카드 둘.
work=$(mktemp -d)
(cd "$work" && "$jc" init ws --name smoke >/dev/null)
ws="$work/ws"
(cd "$ws" && "$jc" project add shop >/dev/null &&
  "$jc" card add "로그인 버그 고치기" --project shop >/dev/null &&
  "$jc" card add "결제 화면 정리" --project shop >/dev/null)
step "서버를 띄운다"
(cd "$ws" && exec "$jc" server --port "$port" --host 0.0.0.0 --no-tailscale) \
  < /dev/null > "$out/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 50); do
  grep -q "listening" "$out/server.log" && break
  sleep 0.2
done

# 2. 앱을 깔고 연다: 짝짓기 화면.
step "APK 설치"
a wait-for-device
a install -r "$apk"
a logcat -c
# 상태 표시줄 시계와 알림을 고정해 스크린샷이 실행마다 달라지지 않게 한다.
a shell settings put global sysui_demo_allowed 1
a shell am broadcast -a com.android.systemui.demo -e command enter > /dev/null
a shell am broadcast -a com.android.systemui.demo -e command clock -e hhmm 0900 > /dev/null
a shell am broadcast -a com.android.systemui.demo -e command notifications -e visible false > /dev/null
step "앱 열기"
a shell am start -n "$app/com.longbridge.nsh.AppActivity"
sleep 10
shot 1-launch
a shell pidof "$app" > /dev/null || { echo "앱이 떠 있지 않다" >&2; exit 1; }

# 3. 카메라가 QR을 읽은 것처럼 링크로 연다.
step "짝짓기 코드"
uri=$(cd "$ws" && timeout 30 "$jc" pair --host 10.0.2.2 < /dev/null 2>&1 | grep -o "jadecode://pair[^ ]*" | head -1)
step "짝짓기 주소: ${uri%%#*}#code=…"
a shell "am start -a android.intent.action.VIEW -d '$uri' $app"
sleep 10
shot 2-paired
(cd "$ws" && timeout 30 "$jc" devices < /dev/null) | tee "$out/devices.txt"

# 4. 보드 탭을 누른다. nsh는 Android 뷰로 그리므로 접근성 트리에서 "보드" 글자의 자리를 찾는다.
tap_text() {
  a shell uiautomator dump /sdcard/ui.xml > /dev/null
  a pull /sdcard/ui.xml "$out/ui.xml" > /dev/null
  xy=$(python3 - "$out/ui.xml" "$1" <<'PY'
import re, sys, xml.etree.ElementTree as ET
want = sys.argv[2]
hits = [n for n in ET.parse(sys.argv[1]).iter("node")
        if want in (n.get("text"), n.get("content-desc"))]
if not hits:
    sys.exit(1)
# 같은 글자가 여럿이면(위 막대 제목 등) 화면 맨 아래 것이 탭이다.
x1, y1, x2, y2 = map(int, re.findall(r"\d+", max(hits, key=lambda n: int(re.findall(r"\d+", n.get("bounds"))[1])).get("bounds")))
print((x1 + x2) // 2, (y1 + y2) // 2)
PY
  ) || { echo "\"$1\"를 화면에서 찾지 못했다" >&2; return 1; }
  a shell input tap $xy
}
tap_text "보드"
sleep 3
shot 3-board

# 5. 토큰은 Keystore 키로 봉인해서만 파일에 있다. 앱을 다시 열면 그 짝으로 곧장 셸이 뜬다.
step "저장한 짝 확인"
store=$(a shell run-as "$app" find files -name paired.json | tr -d '\r' | head -1)
[ -n "$store" ] || { echo "paired.json이 없다" >&2; exit 1; }
raw=$(a shell run-as "$app" cat "$store")
# 남기는 사본에서는 봉인한 값도, 혹시 있을 날 토큰도 가린다.
echo "$raw" | sed -E -e 's/("token_sealed": *")([0-9a-f]{16})[0-9a-f]*/\1\2…/' \
  -e 's/jcd_[A-Za-z0-9_-]+/jcd_…/g' > "$out/paired.json"
cat "$out/paired.json"
case "$raw" in *jcd_*) echo "토큰이 파일에 그대로 있다" >&2; exit 1 ;; esac
case "$raw" in *'"token_sealed"'*) ;; *) echo "토큰이 봉인되지 않았다" >&2; exit 1 ;; esac
step "앱을 다시 연다"
a shell am force-stop "$app"
a shell am start -n "$app/com.longbridge.nsh.AppActivity"
sleep 10
shot 4-resumed
tap_text "보드"

a shell pidof "$app" > /dev/null || { echo "앱이 죽었다" >&2; exit 1; }
grep -qi "android" "$out/devices.txt" || { echo "서버에 짝지은 기기가 없다" >&2; exit 1; }
step "스모크 시험 통과"
