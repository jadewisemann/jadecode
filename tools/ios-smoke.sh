#!/usr/bin/env bash
# iOS 시뮬레이터 스모크 시험: .app을 깔고, 이 기계에 jadecode 서버를 띄운 뒤
# QR 링크(jadecode://pair)로 앱을 열어 짝짓고 셸이 뜨는지 본다. 단계마다 스크린샷을 남긴다.
#
# 시뮬레이터는 이 기계의 네트워크를 그대로 쓰므로 서버 주소는 127.0.0.1이다. 서버는 0.0.0.0에
# 토큰 없이 뜨므로 짝짓지 않은 연결은 짝짓기만 할 수 있다.
#
# 사용: tools/ios-smoke.sh <jadecode.app> <jadecode 실행 파일> <결과 폴더>
set -euo pipefail
app_dir=$(cd "$1" && pwd)
jc=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
mkdir -p "$3"
out=$(cd "$3" && pwd)
bundle=dev.jadewisemann.jadecode
port=7799

# macOS에는 GNU timeout이 없을 수 있다(Homebrew coreutils는 gtimeout).
if ! command -v timeout > /dev/null; then
  if command -v gtimeout > /dev/null; then
    timeout() { gtimeout "$@"; }
  else
    timeout() { shift; "$@"; }
  fi
fi

step() { echo "[$(date +%T)] $*"; }
s() { timeout 180 xcrun simctl "$@"; }

shot() {
  s io "$udid" screenshot "$out/$1.png" > /dev/null
  step "스크린샷: $1"
}

finish() {
  local code=$?
  if [ -n "${udid:-}" ]; then
    timeout 60 xcrun simctl spawn "$udid" log show --last 10m --style compact \
      --predicate 'process == "jadecode"' > "$out/app-log.txt" 2>/dev/null || true
  fi
  # 실패하면 까닭을 작업 로그에 바로 찍는다(아티팩트를 받지 않고도 보이게).
  if [ "$code" != 0 ]; then
    echo "::group::앱 로그(끝 80줄)"
    tail -n 80 "$out/app-log.txt" 2>/dev/null || true
    echo "::endgroup::"
    echo "::group::서버 로그(끝 40줄)"
    tail -n 40 "$out/server.log" 2>/dev/null || true
    echo "::endgroup::"
    if [ -n "${udid:-}" ]; then
      echo "::group::앱 데이터 폴더"
      d=$(s get_app_container "$udid" "$bundle" data 2>/dev/null) && find "$d" -maxdepth 6 | sed "s|^$d|<data>|" | head -60
      echo "::endgroup::"
    fi
  fi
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

# 2. 시뮬레이터: 깔린 iPhone 중 가장 새 런타임의 첫 기기.
udid=$(xcrun simctl list devices available --json | python3 -c '
import json, re, sys
devs = json.load(sys.stdin)["devices"]
def ver(rt):
    return [int(x) for x in re.findall(r"\d+", rt.split("iOS")[-1])]
best = None
for rt, ds in devs.items():
    if "iOS" not in rt:
        continue
    for d in ds:
        if d["name"].startswith("iPhone") and (best is None or ver(rt) > ver(best[0])):
            best = (rt, d)
if best is None:
    sys.exit("iPhone 시뮬레이터가 없다")
print(best[1]["udid"])
print(best[1]["name"], best[0], file=sys.stderr)
')
step "시뮬레이터 $udid 부팅"
s boot "$udid" 2>/dev/null || true
s bootstatus "$udid" -b > /dev/null
# 상태 표시줄을 고정해 스크린샷이 실행마다 달라지지 않게 한다.
# 시각 고정은 이 Xcode의 simctl이 어떤 형식도 받지 않아(non-ISO date/time string) 따로 해 보고 넘어간다.
s status_bar "$udid" override --dataNetwork wifi --wifiBars 3 \
  --batteryState charged --batteryLevel 100 || true
s status_bar "$udid" override --time "2026-01-01T09:00:00Z" 2>/dev/null || true

# 3. 앱을 깔고 연다: 짝짓기 화면.
step "앱 설치"
s uninstall "$udid" "$bundle" 2>/dev/null || true
s install "$udid" "$app_dir"
step "앱 열기"
s launch "$udid" "$bundle" | tee "$out/launch.txt"
sleep 8
shot 1-launch

# 4. 카메라가 QR을 읽은 것처럼 링크로 연다.
step "짝짓기 코드"
uri=$(cd "$ws" && timeout 30 "$jc" pair --host 127.0.0.1 < /dev/null 2>&1 | grep -o "jadecode://pair[^ ]*" | head -1)
step "짝짓기 주소: ${uri%%#*}#code=…"
# `simctl openurl`은 사용자 정의 스킴에 "열겠습니까?" 창을 띄우고 거기서 멈춘다(누를 길이 없다).
# 그래서 앱을 다시 열며 링크를 환경 변수로 넘긴다(시뮬레이터 빌드만 읽는다). 링크를 받은 뒤의
# 길(짝짓기, 저장, 셸)은 카메라로 QR을 찍었을 때와 같다.
s terminate "$udid" "$bundle" || true
sleep 1
SIMCTL_CHILD_JADECODE_LINK="$uri" s launch "$udid" "$bundle"
# 짝짓기가 끝나 서버 기기 목록에 휴대폰이 생길 때까지 기다린다(최대 30초).
for _ in $(seq 1 30); do
  (cd "$ws" && timeout 30 "$jc" devices < /dev/null) > "$out/devices.txt" 2>&1 || true
  grep -qi "ios" "$out/devices.txt" && break
  sleep 1
done
sleep 2
shot 2-paired
step "서버의 기기 목록"
cat "$out/devices.txt"

# 5. 저장한 짝: 토큰이 Keychain에 들어갔으면 파일에는 표시만 있다.
step "저장한 짝 확인"
data=$(s get_app_container "$udid" "$bundle" data)
store=$(find "$data" -name paired.json | head -1)
[ -n "$store" ] || { echo "paired.json이 없다" >&2; exit 1; }
raw=$(cat "$store")
echo "$raw" | sed -E -e 's/jcd_[A-Za-z0-9_-]+/jcd_…/g' > "$out/paired.json"
cat "$out/paired.json"
case "$raw" in
  *'"token_sealed"'*) echo "keychain: sealed" | tee "$out/keychain.txt" ;;
  # Keychain에 넣지 못하면 앱은 예전처럼 파일에 둔다. 까닭(OSStatus)은 앱 로그에 있다.
  *)
    echo "keychain: plain (봉인하지 못해 파일에 그대로 두었다)" | tee "$out/keychain.txt"
    timeout 60 xcrun simctl spawn "$udid" log show --last 10m --style compact \
      --predicate 'process == "jadecode" AND (eventMessage CONTAINS "paired.json" OR eventMessage CONTAINS "Keychain")' \
      2>/dev/null | tail -n 20 | tee -a "$out/keychain.txt" || true
    sealed_ok=no
    ;;
esac

# 6. 앱을 다시 열면 저장한 짝으로 곧장 셸이 뜬다.
step "앱을 다시 연다"
s terminate "$udid" "$bundle" || true
sleep 1
s launch "$udid" "$bundle"
sleep 8
shot 3-resumed

s spawn "$udid" launchctl list | grep -q "$bundle" || { echo "앱이 죽었다" >&2; exit 1; }
grep -qi "ios" "$out/devices.txt" || { echo "서버에 짝지은 기기가 없다" >&2; exit 1; }
[ "${sealed_ok:-yes}" = yes ] || { echo "토큰을 Keychain에 넣지 못했다(위 keychain 줄 참고)" >&2; exit 1; }
step "스모크 시험 통과"
