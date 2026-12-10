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

shot() {
  adb exec-out screencap -p > "$out/$1.png"
  echo "스크린샷: $1"
}

# 1. 서버: 프로젝트 하나와 카드 둘.
work=$(mktemp -d)
(cd "$work" && "$jc" init ws --name smoke >/dev/null)
ws="$work/ws"
(cd "$ws" && "$jc" project add shop >/dev/null &&
  "$jc" card add "로그인 버그 고치기" --project shop >/dev/null &&
  "$jc" card add "결제 화면 정리" --project shop >/dev/null)
(cd "$ws" && "$jc" server --port "$port" --host 0.0.0.0 --no-tailscale > "$out/server.log" 2>&1 &)
for _ in $(seq 1 50); do
  grep -q "listening" "$out/server.log" && break
  sleep 0.2
done

# 2. 앱을 깔고 연다: 짝짓기 화면.
adb install -r "$apk"
adb logcat -c
adb shell am start -W -n "$app/com.longbridge.nsh.AppActivity"
sleep 8
shot 1-launch
adb shell pidof "$app" > /dev/null || { echo "앱이 떠 있지 않다" >&2; adb logcat -d > "$out/logcat.txt"; exit 1; }

# 3. 카메라가 QR을 읽은 것처럼 링크로 연다.
uri=$(cd "$ws" && "$jc" pair --host 10.0.2.2 2>&1 | grep -o "jadecode://pair[^ ]*" | head -1)
echo "짝짓기 주소: ${uri%%#*}#code=…"
adb shell "am start -W -a android.intent.action.VIEW -d '$uri' $app"
sleep 8
shot 2-paired
(cd "$ws" && "$jc" devices) | tee "$out/devices.txt"

# 4. 보드 탭을 누른다. nsh는 Android 뷰로 그리므로 접근성 트리에서 "보드" 글자의 자리를 찾는다.
tap_text() {
  adb shell uiautomator dump /sdcard/ui.xml > /dev/null
  adb pull /sdcard/ui.xml "$out/ui.xml" > /dev/null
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
  adb shell input tap $xy
}
tap_text "보드"
sleep 3
shot 3-board

adb logcat -d > "$out/logcat.txt"
adb shell pidof "$app" > /dev/null || { echo "앱이 죽었다" >&2; exit 1; }
grep -qi "android" "$out/devices.txt" || { echo "서버에 짝지은 기기가 없다" >&2; exit 1; }
echo "스모크 시험 통과"
