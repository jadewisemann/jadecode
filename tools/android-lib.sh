#!/usr/bin/env bash
# Android 앱의 Rust 쪽을 준비한다.
#
# 1. jc-android(libjadecode.so, arm64)를 NDK로 빌드해 android/build/jniLibs/arm64-v8a/libnsh.so로 둔다.
#    nsh의 Java 쪽이 System.loadLibrary("nsh")로 이 이름을 찾는다.
# 2. Cargo.lock에 적힌 판의 nsh-platform-android Java 소스를 android/build/nsh-java로 복사한다.
#
# 그다음 android/에서 `gradle assembleDebug`하면 APK가 나온다.
#
# 사용: tools/android-lib.sh            (release)
#       PROFILE=dev tools/android-lib.sh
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
export CC_aarch64_linux_android="$bin/aarch64-linux-android$api-clang"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"

profile="${PROFILE:-release}"
dir="$profile"
[ "$profile" = dev ] && dir=debug
rustup target add aarch64-linux-android >/dev/null 2>&1 || true
cargo build -p jc-android --profile "$profile" --target aarch64-linux-android

out=android/build/jniLibs/arm64-v8a
mkdir -p "$out"
cp "target/aarch64-linux-android/$dir/libjadecode.so" "$out/libnsh.so"
echo "libnsh.so: $(du -h "$out/libnsh.so" | cut -f1)"
"$bin/llvm-readelf" -d "$out/libnsh.so" | grep NEEDED || true

src=$(cargo metadata --format-version 1 --filter-platform aarch64-linux-android |
  python3 -c 'import json,sys
m=json.load(sys.stdin)
print(next(p["manifest_path"] for p in m["packages"] if p["name"]=="nsh-platform-android").rsplit("/",1)[0])')
rm -rf android/build/nsh-java
cp -r "$src/java" android/build/nsh-java
echo "nsh Java 소스: $src/java"
