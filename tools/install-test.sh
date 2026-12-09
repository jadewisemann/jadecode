#!/usr/bin/env bash
# 설치 스크립트 시험: install.sh(한 줄 설치)와 tools/archive-install.sh(아카이브 안 install.sh).
# 네트워크 없이 가짜 릴리즈 폴더(file://)로 돌린다. GitHub Releases 는 건드리지 않는다.
#
# 확인하는 것
#   1. 두 스크립트의 install_bins 블록이 같다
#   2. 바이너리가 0755 로 들어가고 임시 파일이 남지 않는다
#   3. 복사·권한 설정이 중간에 실패하면 기존 바이너리를 하나도 바꾸지 않는다
#   4. 실행 중인 바이너리(ETXTBSY)도 바꿔 넣고, 돌던 프로세스는 계속 돈다
#      (sleep 이 멀티콜 바이너리여도 띄울 수 있다)
#   5. 아카이브에 바이너리가 빠졌으면 아무것도 바꾸지 않는다
#   6. 앱 번들 교체가 어느 단계에서 실패해도 옛 앱이 남고 임시 폴더가 남지 않는다
#   7. 한 줄 설치: 체크섬이 맞으면 설치, 틀리면 아무것도 바꾸지 않는다
#
# 사용: tools/install-test.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
ROOT_SH="$ROOT/install.sh"
ARCHIVE_SH="$ROOT/tools/archive-install.sh"
BINS="jadecode jadecode-mcp jadecode-client jc-bench"

T=$(mktemp -d)
SLEEPER=""
cleanup() {
  if [ -n "$SLEEPER" ]; then kill "$SLEEPER" 2>/dev/null || true; fi
  rm -rf "$T"
}
trap cleanup EXIT

pass=0
ok() { pass=$((pass + 1)); echo "ok   $*"; }
fail() { echo "FAIL $*" >&2; exit 1; }

# 가짜 바이너리: 버전 문자열만 찍는 셸 스크립트.
fake_bins() { # fake_bins <폴더> <버전>
  mkdir -p "$1"
  for b in $BINS; do
    printf '#!/bin/sh\necho %s-%s\n' "$b" "$2" > "$1/$b"
    chmod 0644 "$1/$b"
  done
}
# 대상 폴더에 임시 파일이 남았는지.
no_leftovers() { # no_leftovers <폴더> <설명>
  local left
  left=$(find "$1" -maxdepth 1 -name '.*.jadecode-new.*' | head -1)
  [ -z "$left" ] || fail "$2: 임시 파일이 남았다: $left"
}
mode_755() { # mode_755 <파일>
  local m
  m=$(ls -l "$1" | cut -c1-10)
  [ "$m" = "-rwxr-xr-x" ] || fail "$1 권한이 0755 가 아니다: $m"
}
same_bins() { # same_bins <원본> <대상>
  for b in $BINS; do cmp -s "$1/$b" "$2/$b" || fail "$2/$b 가 $1/$b 와 다르다"; done
}
# 백그라운드 프로세스가 exec 를 마칠 때까지 기다린다(/proc 가 없으면 잠깐 쉰다).
# 끝내 그 파일을 exec 하지 못했거나 죽었으면 바로 실패한다.
wait_exec() { # wait_exec <pid> <실행 파일>
  local i
  for i in $(seq 1 50); do
    kill -0 "$1" 2>/dev/null || fail "sleeper 가 뜨지 않았다: $2"
    if [ ! -d /proc ]; then
      sleep 0.3
      kill -0 "$1" 2>/dev/null || fail "sleeper 가 뜨지 않았다: $2"
      return
    fi
    [ "$(readlink "/proc/$1/exe" 2>/dev/null)" = "$2" ] && return
    sleep 0.05
  done
  fail "sleeper 가 $2 를 exec 하지 않았다"
}
# sleep 사본을 <파일> 이름으로 띄워 SLEEPER 에 pid 를 둔다.
# argv[0] 은 sleep 으로 준다. 멀티콜 coreutils(uutils, busybox)는 argv[0] 으로 명령을 고른다.
start_sleeper() { # start_sleeper <파일>
  (exec -a sleep "$1" 60) &
  SLEEPER=$!
  wait_exec "$SLEEPER" "$1"
}
block() { sed -n '/^# >>> install_bins/,/^# <<< install_bins/p' "$1"; }

# ---------- 1. 블록이 같다 ----------
[ -n "$(block "$ROOT_SH")" ] || fail "install.sh 에 install_bins 블록이 없다"
diff <(block "$ROOT_SH") <(block "$ARCHIVE_SH") >/dev/null \
  || fail "install.sh 와 tools/archive-install.sh 의 install_bins 블록이 다르다"
ok "install_bins 블록이 두 스크립트에서 같다"

# ---------- 2·3. 함수 단위 ----------
# shellcheck source=/dev/null
. <(block "$ARCHIVE_SH")

fake_bins "$T/v1" v1
fake_bins "$T/v2" v2
# shellcheck disable=SC2086
install_bins "$T/v1" "$T/unit" $BINS || fail "install_bins 실패"
same_bins "$T/v1" "$T/unit"
for b in $BINS; do mode_755 "$T/unit/$b"; done
no_leftovers "$T/unit" "정상 설치"
ok "install_bins: 0755, 임시 파일 없음"

# 원본에 없는 이름은 건너뛴다(한 줄 설치의 동작).
install_bins "$T/v2" "$T/unit-skip" jadecode not-there || fail "없는 이름에서 실패"
[ -f "$T/unit-skip/jadecode" ] && [ ! -e "$T/unit-skip/not-there" ] || fail "없는 이름을 건너뛰지 않았다"
ok "install_bins: 원본에 없는 이름은 건너뛴다"

# 마지막 바이너리의 chmod 가 실패하면: 반환 1, 기존 v1 그대로, 임시 파일 없음.
chmod() { case "$*" in *jc-bench*) return 1 ;; *) command chmod "$@" ;; esac; }
# shellcheck disable=SC2086
if install_bins "$T/v2" "$T/unit" $BINS 2>/dev/null; then fail "chmod 실패인데 성공했다"; fi
unset -f chmod
same_bins "$T/v1" "$T/unit"
no_leftovers "$T/unit" "chmod 실패"
ok "install_bins: chmod 실패 시 기존 바이너리 유지, 임시 파일 정리"

# 중간 바이너리의 cp 가 실패해도 같다.
cp() { case "$*" in *jadecode-client*) return 1 ;; *) command cp "$@" ;; esac; }
# shellcheck disable=SC2086
if install_bins "$T/v2" "$T/unit" $BINS 2>/dev/null; then fail "cp 실패인데 성공했다"; fi
unset -f cp
same_bins "$T/v1" "$T/unit"
no_leftovers "$T/unit" "cp 실패"
ok "install_bins: cp 실패 시 기존 바이너리 유지, 임시 파일 정리"

# ---------- 6. 앱 번들 교체(install_app) ----------
# macOS 경로는 여기서 못 돌리므로 /Applications 대신 임시 폴더로 함수만 본다.
fake_app() { # fake_app <.app 폴더> <버전>
  mkdir -p "$1/Contents/MacOS"
  echo "$2" > "$1/Contents/version"
}
app_ver() { cat "$1/Contents/version" 2>/dev/null || echo none; }
no_app_leftovers() { # no_app_leftovers <폴더> <설명>
  local left
  left=$(find "$1" -maxdepth 1 -name '.jadecode.app.*' | head -1)
  [ -z "$left" ] || fail "$2: 앱 임시 폴더가 남았다: $left"
}
apps="$T/Applications"
mkdir -p "$apps"
fake_app "$T/app-v1/jadecode.app" v1
fake_app "$T/app-v2/jadecode.app" v2

install_app "$T/app-v1/jadecode.app" "$apps/jadecode.app" || fail "install_app 새 설치 실패"
[ "$(app_ver "$apps/jadecode.app")" = v1 ] || fail "새 설치 후 앱이 v1 이 아니다"
no_app_leftovers "$apps" "앱 새 설치"
install_app "$T/app-v2/jadecode.app" "$apps/jadecode.app" || fail "install_app 교체 실패"
[ "$(app_ver "$apps/jadecode.app")" = v2 ] || fail "교체 후 앱이 v2 가 아니다"
[ ! -e "$apps/jadecode.app/jadecode.app" ] || fail "새 앱이 옛 앱 안으로 들어갔다"
no_app_leftovers "$apps" "앱 교체"
ok "install_app: 새 설치와 교체, 임시 폴더 없음"

# 복사가 실패하면: 반환 1, 옛 앱 그대로, 임시 폴더 없음.
cp() { case "$*" in *jadecode.app*) command cp "$@"; return 1 ;; *) command cp "$@" ;; esac; }
if install_app "$T/app-v1/jadecode.app" "$apps/jadecode.app" 2>/dev/null; then fail "앱 복사 실패인데 성공했다"; fi
unset -f cp
[ "$(app_ver "$apps/jadecode.app")" = v2 ] || fail "앱 복사 실패 후 옛 앱이 바뀌었다"
no_app_leftovers "$apps" "앱 복사 실패"

# 옛 앱을 치우지 못하면(예: 지울 수 없는 파일): 반환 1, 옛 앱 그대로, 임시 폴더 없음.
mv() { case "$2" in *.old.*) return 1 ;; *) command mv "$@" ;; esac; }
if install_app "$T/app-v1/jadecode.app" "$apps/jadecode.app" 2>/dev/null; then fail "옛 앱 치우기 실패인데 성공했다"; fi
unset -f mv
[ "$(app_ver "$apps/jadecode.app")" = v2 ] || fail "치우기 실패 후 옛 앱이 바뀌었다"
no_app_leftovers "$apps" "옛 앱 치우기 실패"

# 새 앱을 넣지 못하면: 반환 1, 치운 옛 앱을 되돌림, 임시 폴더 없음.
mv() { case "$1" in *.new.*) return 1 ;; *) command mv "$@" ;; esac; }
if install_app "$T/app-v1/jadecode.app" "$apps/jadecode.app" 2>/dev/null; then fail "새 앱 넣기 실패인데 성공했다"; fi
unset -f mv
[ "$(app_ver "$apps/jadecode.app")" = v2 ] || fail "넣기 실패 후 옛 앱이 되돌아오지 않았다"
no_app_leftovers "$apps" "새 앱 넣기 실패"
ok "install_app: 복사·치우기·넣기 중 무엇이 실패해도 옛 앱 유지, 임시 폴더 정리"

# 교체 도중 끊겨도(EXIT 트랩의 app_cleanup) 옛 앱이 되돌아온다.
(
  mv() {
    case "$1" in *.new.*) exit 130 ;; *) command mv "$@" ;; esac
  }
  trap 'app_cleanup' EXIT
  install_app "$T/app-v1/jadecode.app" "$apps/jadecode.app"
) 2>/dev/null || true
[ "$(app_ver "$apps/jadecode.app")" = v2 ] || fail "끊긴 뒤 옛 앱이 되돌아오지 않았다"
no_app_leftovers "$apps" "끊긴 교체"
ok "install_app: 교체 도중 끊기면 EXIT 트랩이 옛 앱을 되돌리고 임시 폴더를 지운다"

# ---------- 4. 아카이브 install.sh: 실행 중인 바이너리 ----------
# 진짜 실행 파일(sleep)을 jadecode 자리에 두고 띄운다. 셸 스크립트는 ETXTBSY 를 일으키지 않는다.
# INSTALL_TEST_SLEEP 로 다른 sleep 을 줄 수 있다(멀티콜 바이너리 시험용).
sleep_bin=${INSTALL_TEST_SLEEP:-$(command -v sleep)}

# 멀티콜 sleep 이어도 start_sleeper 가 돈다(argv[0] 을 보고 고르는 작은 바이너리로 본다).
if command -v cc >/dev/null 2>&1; then
  mkdir -p "$T/mc"
  cat > "$T/mc/mc.c" <<'C'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
  const char *n = strrchr(argv[0], '/');
  n = n ? n + 1 : argv[0];
  if (strcmp(n, "sleep") != 0) { fprintf(stderr, "%s: utility not found\n", n); return 1; }
  if (argc > 1) sleep((unsigned)atoi(argv[1]));
  return 0;
}
C
  if cc -o "$T/mc/multicall" "$T/mc/mc.c" 2>/dev/null; then
    install -m 0755 "$T/mc/multicall" "$T/mc/jadecode"
    if "$T/mc/jadecode" 0 2>/dev/null; then fail "멀티콜 흉내 바이너리가 argv[0] 을 보지 않는다"; fi
    start_sleeper "$T/mc/jadecode"
    kill "$SLEEPER" 2>/dev/null || true
    SLEEPER=""
    ok "start_sleeper: argv[0] 으로 고르는 멀티콜 sleep 도 띄운다"
  else
    echo "skip 멀티콜 sleep: cc 로 빌드하지 못했다"
  fi
else
  echo "skip 멀티콜 sleep: cc 가 없다"
fi

pkg="$T/pkg/jadecode-vtest-x"
fake_bins "$pkg" v2
install -m 0755 "$ARCHIVE_SH" "$pkg/install.sh"
dest="$T/prefix"
mkdir -p "$dest"
fake_bins "$dest" v1
install -m 0755 "$sleep_bin" "$dest/jadecode"
start_sleeper "$dest/jadecode"
# 예전 방식(cp 덮어쓰기)이 여기서 실패하는지 본다. 실패하지 않는 시스템이면 알리기만 한다.
if command cp "$pkg/jadecode" "$dest/jadecode" 2>/dev/null; then
  echo "note 이 시스템에서는 실행 중인 파일에 cp 덮어쓰기가 통한다(ETXTBSY 재현 안 됨)"
  command cp "$sleep_bin" "$dest/jadecode" 2>/dev/null || true
else
  ok "전제: 실행 중인 바이너리에 cp 덮어쓰기는 실패한다(ETXTBSY)"
fi
out=$(JADECODE_PREFIX="$dest" sh "$pkg/install.sh") || fail "아카이브 install.sh 실패: $out"
same_bins "$pkg" "$dest"
for b in $BINS; do mode_755 "$dest/$b"; done
no_leftovers "$dest" "아카이브 설치"
kill -0 "$SLEEPER" 2>/dev/null || fail "돌던 프로세스가 죽었다"
[ "$("$dest/jadecode")" = "jadecode-v2" ] || fail "새 jadecode 가 실행되지 않는다"
echo "$out" | grep -q "installed $dest/jc-bench" || fail "설치 메시지가 없다: $out"
kill "$SLEEPER" 2>/dev/null || true
SLEEPER=""
ok "아카이브 install.sh: 실행 중인 바이너리를 바꿔 넣고 돌던 프로세스는 유지"

# ---------- 5. 아카이브에 바이너리가 빠짐 ----------
broken="$T/pkg-broken/jadecode-vtest-x"
fake_bins "$broken" v3
rm "$broken/jc-bench"
install -m 0755 "$ARCHIVE_SH" "$broken/install.sh"
if JADECODE_PREFIX="$dest" sh "$broken/install.sh" >/dev/null 2>&1; then
  fail "바이너리가 빠진 아카이브인데 성공했다"
fi
same_bins "$pkg" "$dest"
no_leftovers "$dest" "빠진 아카이브"
ok "아카이브 install.sh: 바이너리가 빠지면 아무것도 바꾸지 않는다"

# ---------- 7. 한 줄 설치(file:// 릴리즈) ----------
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64 | Linux-amd64) platform=linux-x86_64 ;;
  Darwin-arm64 | Darwin-aarch64) platform=macos-aarch64 ;;
  *) platform="" ;;
esac
if [ -z "$platform" ] || ! command -v curl >/dev/null 2>&1; then
  echo "skip 한 줄 설치: 배포 플랫폼이 아니거나 curl 이 없다"
else
  tag=vtest
  rel="$T/release/$tag"
  name="jadecode-${tag}-${platform}"
  mkdir -p "$rel" "$T/stage"
  fake_bins "$T/stage/$name" v4
  tar -czf "$rel/$name.tar.gz" -C "$T/stage" "$name"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$rel" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
  else
    (cd "$rel" && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256")
  fi
  run_root() { # run_root <prefix>
    JADECODE_BASE_URL="file://$T/release" JADECODE_VERSION="$tag" JADECODE_PREFIX="$1" \
      JADECODE_NO_WS=1 JADECODE_NO_APP=1 sh "$ROOT_SH"
  }

  pre="$T/root-prefix"
  mkdir -p "$pre"
  fake_bins "$pre" v1
  install -m 0755 "$sleep_bin" "$pre/jadecode-mcp"
  start_sleeper "$pre/jadecode-mcp"
  out=$(run_root "$pre" 2>&1) || fail "한 줄 설치 실패: $out"
  same_bins "$T/stage/$name" "$pre"
  for b in $BINS; do mode_755 "$pre/$b"; done
  no_leftovers "$pre" "한 줄 설치"
  kill -0 "$SLEEPER" 2>/dev/null || fail "돌던 프로세스가 죽었다"
  kill "$SLEEPER" 2>/dev/null || true
  SLEEPER=""
  ok "한 줄 설치: 체크섬 확인 후 실행 중인 바이너리까지 바꿔 넣는다"

  # 체크섬이 틀리면 아무것도 바꾸지 않는다.
  echo "0000000000000000000000000000000000000000000000000000000000000000  $name.tar.gz" \
    > "$rel/$name.tar.gz.sha256"
  pre2="$T/root-prefix2"
  mkdir -p "$pre2"
  fake_bins "$pre2" v1
  if out=$(run_root "$pre2" 2>&1); then fail "체크섬이 틀렸는데 성공했다: $out"; fi
  echo "$out" | grep -q "체크섬 불일치" || fail "체크섬 오류 메시지가 없다: $out"
  same_bins "$T/v1" "$pre2"
  no_leftovers "$pre2" "체크섬 불일치"
  ok "한 줄 설치: 체크섬이 틀리면 아무것도 바꾸지 않는다"

  # 체크섬 파일이 없어도 설치하지 않는다.
  rm "$rel/$name.tar.gz.sha256"
  if run_root "$pre2" >/dev/null 2>&1; then fail "체크섬 파일 없이 설치했다"; fi
  same_bins "$T/v1" "$pre2"
  ok "한 줄 설치: 체크섬 파일이 없으면 설치하지 않는다"
fi

echo
echo "통과: $pass"
