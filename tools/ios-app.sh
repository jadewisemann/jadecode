#!/usr/bin/env bash
# jadecode iOS 앱 묶음(.app)을 만든다. macOS에서 Xcode 명령줄 도구로 돈다.
#
#   tools/ios-app.sh [sim|device] [출력 폴더]
#
# - sim(기본): aarch64-apple-ios-sim 실행 파일, 임시 서명(-). 시뮬레이터에 그대로 깐다.
# - device: aarch64-apple-ios 실행 파일. 실기기에 깔려면 IOS_SIGN_IDENTITY와 프로비저닝
#   프로필(IOS_PROFILE)이 있어야 한다. 없으면 서명하지 않은 묶음만 만든다.
#
# Xcode 프로젝트는 두지 않는다: 장면 설정은 nsh가 코드로 주고, Info.plist는 ios/Info.plist다.
# 판 번호는 JADECODE_VERSION(예: v0.1.7-alpha)에서 읽고, 없으면 Cargo의 판을 쓴다.
set -euo pipefail

kind="${1:-sim}"
out="${2:-build/ios}"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

case "$kind" in
  sim) target=aarch64-apple-ios-sim; platform=iPhoneSimulator ;;
  device) target=aarch64-apple-ios; platform=iPhoneOS ;;
  *) echo "사용: $0 [sim|device] [출력 폴더]" >&2; exit 2 ;;
esac

profile="${IOS_BUILD_PROFILE:-release}"
cargo build -p jc-ios --target "$target" $([ "$profile" = release ] && echo --release)
exe="target/$target/$profile/jadecode-ios"

version="${JADECODE_VERSION:-}"
version="${version#v}"
version="${version%%-*}"
if [ -z "$version" ]; then
  version=$(cargo metadata --no-deps --format-version 1 \
    | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="jc-ios"))')
fi
IFS=. read -r ma mi pa <<<"$version"
build=$(( ${ma:-0} * 10000 + ${mi:-0} * 100 + ${pa:-0} ))

app="$out/jadecode.app"
rm -rf "$app"
mkdir -p "$app"
cp "$exe" "$app/jadecode"
sed -e "s/__VERSION__/$version/" -e "s/__BUILD__/$build/" -e "s/__PLATFORM__/$platform/" \
  ios/Info.plist > "$app/Info.plist"
plutil -lint "$app/Info.plist"
printf 'APPL????' > "$app/PkgInfo"

if [ "$kind" = sim ]; then
  # Keychain은 실행 파일의 모사 권한 섹션을 읽는다(crates/jc-ios/build.rs). 빠졌으면 여기서 멈춘다.
  otool -l "$app/jadecode" | grep -c "sectname __entitlements" > /dev/null \
    || { echo "실행 파일에 __TEXT,__entitlements 섹션이 없다" >&2; exit 1; }
  # 권한은 서명에 넣지 않는다: 임시 서명에 application-identifier가 있으면 시뮬레이터가 띄우지 않는다.
  codesign --force --sign - --timestamp=none "$app"
elif [ -n "${IOS_SIGN_IDENTITY:-}" ] && [ -n "${IOS_PROFILE:-}" ]; then
  cp "$IOS_PROFILE" "$app/embedded.mobileprovision"
  security cms -D -i "$IOS_PROFILE" > "$out/profile.plist"
  /usr/libexec/PlistBuddy -x -c 'Print :Entitlements' "$out/profile.plist" > "$out/entitlements.plist"
  codesign --force --sign "$IOS_SIGN_IDENTITY" --entitlements "$out/entitlements.plist" "$app"
else
  echo "경고: IOS_SIGN_IDENTITY·IOS_PROFILE이 없어 서명하지 않았다(실기기에는 깔 수 없다)" >&2
fi
echo "$app ($version, $build, $target)"
