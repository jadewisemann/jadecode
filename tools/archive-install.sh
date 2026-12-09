#!/bin/sh
# jadecode 설치: 아카이브 안의 바이너리를 $JADECODE_PREFIX(기본 ~/.local/bin)에 둔다.
# macOS 아카이브에 jadecode.app 이 있으면 /Applications 에도 둔다.
# release.yml 과 tools/package.sh 가 이 파일을 아카이브에 install.sh 로 넣는다.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
DEST="${JADECODE_PREFIX:-$HOME/.local/bin}"
BINS="jadecode jadecode-mcp jadecode-client jc-bench"

# >>> install_bins (install.sh 와 tools/archive-install.sh 에 같게 둔다. tools/install-test.sh 가 확인한다)
# 바이너리를 대상 폴더 안에 임시 이름으로 모두 복사해 둔 뒤에야 이름을 바꿔 넣는다.
# 실행 중인 바이너리에 cp 로 덮어쓰면 ETXTBSY 로 실패하거나 반쯤 쓴 파일이 남는다.
# 같은 폴더 안의 mv(rename)는 원자적이고, 돌고 있는 프로세스는 옛 파일을 계속 쓴다.
# 사용: install_bins <원본 폴더> <대상 폴더> <이름...>  (원본에 없는 이름은 건너뛴다)
STAGE_DIR=""
STAGE_NAMES=""
stage_tmp() { printf '%s/.%s.jadecode-new.%s' "$1" "$2" "$$"; }
stage_cleanup() {
  [ -n "$STAGE_DIR" ] || return 0
  for sb in $STAGE_NAMES; do rm -f "$(stage_tmp "$STAGE_DIR" "$sb")"; done
  STAGE_DIR=""
  STAGE_NAMES=""
}
install_bins() {
  ib_src=$1
  ib_dest=$2
  shift 2
  mkdir -p "$ib_dest" || return 1
  STAGE_DIR=$ib_dest
  STAGE_NAMES=""
  # 1) 전부 임시 이름으로 둔다. 하나라도 실패하면 임시 파일만 지우고 기존 것은 그대로 둔다.
  for ib in "$@"; do
    [ -f "$ib_src/$ib" ] || continue
    STAGE_NAMES="$STAGE_NAMES $ib"
    ib_tmp=$(stage_tmp "$ib_dest" "$ib")
    if ! cp "$ib_src/$ib" "$ib_tmp" || ! chmod 0755 "$ib_tmp"; then
      printf '오류: %s 를 %s 에 둘 수 없다\n' "$ib" "$ib_dest" >&2
      stage_cleanup
      return 1
    fi
  done
  # 2) 모두 준비된 뒤에 이름을 바꿔 넣는다.
  for ib in $STAGE_NAMES; do
    if ! mv -f "$(stage_tmp "$ib_dest" "$ib")" "$ib_dest/$ib"; then
      printf '오류: %s 교체 실패\n' "$ib_dest/$ib" >&2
      stage_cleanup
      return 1
    fi
  done
  STAGE_DIR=""
  STAGE_NAMES=""
}

# 앱 번들(폴더)은 rename 한 번으로 바꿀 수 없다. 새 것을 옆에 다 복사하고, 옛 것을 옆으로 치우고,
# 새 것을 넣은 뒤에야 옛 것을 지운다. 중간에 실패하면 임시 폴더를 지우고 옛 앱을 되돌린다.
# 사용: install_app <원본 .app> <대상 .app>
APP_DEST=""
APP_TMP=""
APP_OLD=""
app_cleanup() {
  if [ -n "$APP_TMP" ]; then rm -rf "$APP_TMP"; fi
  if [ -n "$APP_OLD" ] && [ -e "$APP_OLD" ]; then
    # 새 것을 넣지 못했으면 옛 앱을 제자리로, 넣었으면 옛 앱을 지운다.
    if [ -e "$APP_DEST" ]; then rm -rf "$APP_OLD"; else mv "$APP_OLD" "$APP_DEST"; fi
  fi
  APP_DEST=""
  APP_TMP=""
  APP_OLD=""
  return 0
}
install_app() {
  APP_DEST=$2
  APP_TMP="$(dirname "$2")/.$(basename "$2").new.$$"
  APP_OLD="$(dirname "$2")/.$(basename "$2").old.$$"
  rm -rf "$APP_TMP" "$APP_OLD"
  if ! cp -R "$1" "$APP_TMP"; then
    printf '오류: %s 복사 실패\n' "$2" >&2
    app_cleanup
    return 1
  fi
  if [ -e "$2" ] && ! mv "$2" "$APP_OLD"; then
    printf '오류: 기존 %s 를 치울 수 없다\n' "$2" >&2
    app_cleanup
    return 1
  fi
  if ! mv "$APP_TMP" "$2"; then
    printf '오류: %s 교체 실패\n' "$2" >&2
    app_cleanup
    return 1
  fi
  APP_TMP=""
  if [ -e "$APP_OLD" ] && ! rm -rf "$APP_OLD"; then
    printf '경고: 옛 앱을 다 지우지 못했다: %s\n' "$APP_OLD" >&2
  fi
  APP_DEST=""
  APP_OLD=""
}
# <<< install_bins

trap 'stage_cleanup; app_cleanup' EXIT
trap 'exit 130' INT TERM

# 아카이브에는 네 바이너리가 다 있어야 한다. 하나라도 없으면 아무것도 바꾸지 않는다.
for b in $BINS; do
  [ -f "$HERE/$b" ] || { echo "오류: 아카이브에 $b 가 없다" >&2; exit 1; }
done
# shellcheck disable=SC2086 # 이름 목록은 공백으로 나눠 넘긴다
install_bins "$HERE" "$DEST" $BINS || exit 1
for b in $BINS; do echo "installed $DEST/$b"; done

# 앱도 옆에 다 복사한 뒤 바꿔 넣는다(어느 단계가 실패해도 기존 앱이 남는다).
if [ -d "$HERE/jadecode.app" ]; then
  if [ -w /Applications ]; then
    install_app "$HERE/jadecode.app" /Applications/jadecode.app || exit 1
    echo "installed /Applications/jadecode.app"
  else
    echo "건너뜀: /Applications 에 쓸 수 없다. $HERE/jadecode.app 을 직접 옮겨라."
  fi
fi

# 서명되지 않은 빌드라 Gatekeeper 가 격리 표시를 붙인다. 이 빌드는 사용자 본인용이므로
# 격리 표시를 지우는 방법을 안내한다(배포용으로는 유료 인증서 서명·공증이 필요하다).
if [ "$(uname -s)" = "Darwin" ]; then
  echo
  echo "참고: 이 빌드는 코드서명·공증이 없어 첫 실행에서 Gatekeeper 경고가 뜬다."
  echo "      무시하고 열려면(본인용 빌드):"
  echo "        xattr -dr com.apple.quarantine \"$DEST/jadecode\" \"$DEST/jadecode-mcp\" \"$DEST/jadecode-client\""
  if [ -d /Applications/jadecode.app ]; then
    echo "        xattr -dr com.apple.quarantine /Applications/jadecode.app"
  fi
  echo "      또는 Finder 에서 우클릭 → 열기, 또는 시스템 설정 → 개인정보 보호 및 보안 → \"그래도 열기\""
  echo
  echo "다음: open /Applications/jadecode.app (서버가 없으면 앱이 로컬 백엔드를 띄운다)"
else
  echo
  echo "다음: jadecode-client (서버가 없으면 앱이 로컬 백엔드를 띄운다)"
fi
