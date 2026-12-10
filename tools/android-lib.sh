#!/usr/bin/env bash
# Android 앱의 Rust 쪽을 준비한다.
#
# 1. jc-android(libjadecode.so)를 ABI마다 NDK로 빌드해 android/build/jniLibs/<abi>/libnsh.so로 둔다.
#    nsh의 Java 쪽이 System.loadLibrary("nsh")로 이 이름을 찾는다.
# 2. Cargo.lock에 적힌 판의 nsh-platform-android Java 소스를 android/build/nsh-java로 복사한다.
#
# 그다음 android/에서 `gradle assembleDebug`하면 APK가 나온다.
#
# 사용: tools/android-lib.sh                  (release, arm64-v8a)
#       PROFILE=dev tools/android-lib.sh
#       ABIS=arm64-v8a,x86_64 tools/android-lib.sh   (에뮬레이터용 x86_64도)
# 필요: ANDROID_NDK_HOME(또는 ANDROID_NDK_LATEST_HOME·ANDROID_NDK_ROOT), rustup target aarch64-linux-android
set -euo pipefail
cd "$(dirname "$0")/.."

ndk="${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_ROOT:-}}}"
if [ -z "$ndk" ] || [ ! -d "$ndk" ]; then
  echo "NDK를 찾지 못했다: ANDROID_NDK_HOME을 정하라" >&2
  exit 1
fi
case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;;
  *) host=linux-x86_64 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
api=26

profile="${PROFILE:-release}"
dir="$profile"
[ "$profile" = dev ] && dir=debug
# ABIS: 넣을 ABI들(쉼표로). 기본은 휴대폰용 arm64-v8a, 에뮬레이터 시험에는 x86_64를 더한다.
IFS=, read -ra abis <<< "${ABIS:-arm64-v8a}"
for abi in "${abis[@]}"; do
  case "$abi" in
    arm64-v8a) triple=aarch64-linux-android ;;
    x86_64) triple=x86_64-linux-android ;;
    *) echo "모르는 ABI: $abi" >&2; exit 1 ;;
  esac
  var=$(echo "$triple" | tr 'a-z-' 'A-Z_')
  cc="$bin/$triple$api-clang"
  export "CC_${triple//-/_}=$cc"
  export "AR_${triple//-/_}=$bin/llvm-ar"
  export "CARGO_TARGET_${var}_LINKER=$cc"
  rustup target add "$triple" >/dev/null 2>&1 || true
  cargo build -p jc-android --profile "$profile" --target "$triple"

  out="android/build/jniLibs/$abi"
  mkdir -p "$out"
  cp "target/$triple/$dir/libjadecode.so" "$out/libnsh.so"
  echo "$abi libnsh.so: $(du -h "$out/libnsh.so" | cut -f1)"
  "$bin/llvm-readelf" -d "$out/libnsh.so" | grep NEEDED || true
done

src=$(cargo metadata --format-version 1 --filter-platform aarch64-linux-android |
  python3 -c 'import json,sys
m=json.load(sys.stdin)
print(next(p["manifest_path"] for p in m["packages"] if p["name"]=="nsh-platform-android").rsplit("/",1)[0])')
rm -rf android/build/nsh-java
cp -r "$src/java" android/build/nsh-java
echo "nsh Java 소스: $src/java"
