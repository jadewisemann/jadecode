#!/bin/sh
# jadecode 설치 스크립트 (macOS / Linux)
#
#   curl -fsSL https://raw.githubusercontent.com/jadewisemann/jadecode/main/install.sh | sh
#
# 하는 일
#   1. 플랫폼을 판별해 GitHub Release 아카이브를 내려받는다
#   2. 체크섬(.sha256)을 검증한다
#   3. ~/.local/bin 에 바이너리를, macOS면 /Applications 에 jadecode.app 을 둔다
#   4. macOS에서 서명이 없어 붙는 격리 표시(quarantine)를 지운다(본인용 빌드)
#   5. 워크스페이스가 없으면 만든다
#
# 환경변수
#   JADECODE_VERSION  설치할 태그 (기본: 최신)
#   JADECODE_PREFIX   바이너리 설치 위치 (기본: ~/.local/bin)
#   JADECODE_NO_APP   1이면 .app 설치를 건너뛴다 (macOS)
#   JADECODE_NO_WS    1이면 워크스페이스 생성을 건너뛴다
#   JADECODE_WS       워크스페이스 경로 (기본: ~/jc/work)
#   JADECODE_BASE_URL 릴리즈 자산 위치 (기본: GitHub Releases. 미러나 file:// 시험용)
set -eu

REPO="jadewisemann/jadecode"
PREFIX="${JADECODE_PREFIX:-$HOME/.local/bin}"
WS="${JADECODE_WS:-$HOME/jc/work}"
TMP=$(mktemp -d 2>/dev/null || mktemp -d -t jadecode)

say() { printf '%s\n' "$*"; }
die() { printf '오류: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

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

trap 'stage_cleanup; app_cleanup; rm -rf "$TMP"' EXIT
trap 'exit 130' INT TERM

# ---------- 플랫폼 ----------
os=$(uname -s)
case "$os" in
  Darwin) os=macos ;;
  Linux) os=linux ;;
  *) die "지원하지 않는 OS: $os (macOS 또는 Linux)" ;;
esac

arch=$(uname -m)
case "$arch" in
  arm64|aarch64) arch=aarch64 ;;
  x86_64|amd64) arch=x86_64 ;;
  *) die "지원하지 않는 CPU: $arch" ;;
esac

# 이 저장소가 지금 배포하는 조합만 있다.
platform="${os}-${arch}"
case "$platform" in
  macos-aarch64|linux-x86_64) ;;
  macos-x86_64) die "Intel Mac 빌드는 아직 없다(Apple Silicon만 배포). 소스에서 빌드하려면 https://github.com/$REPO" ;;
  linux-aarch64) die "linux-aarch64 빌드는 아직 없다. 소스에서 빌드하려면 https://github.com/$REPO" ;;
  *) die "빌드가 없는 플랫폼: $platform" ;;
esac

have curl || die "curl 이 필요하다"
have tar || die "tar 가 필요하다"

# ---------- 버전 ----------
tag="${JADECODE_VERSION:-}"
if [ -z "$tag" ]; then
  say "최신 릴리즈 확인 중…"
  tag=$(curl -fsSL "https://api.github.com/repos/$REPO/releases" 2>/dev/null \
        | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -1)
  [ -n "$tag" ] || die "릴리즈를 찾을 수 없다. JADECODE_VERSION=v0.1.1-alpha 처럼 지정해 보라."
fi
say "설치 버전: $tag ($platform)"

# ---------- 내려받기 ----------
name="jadecode-${tag}-${platform}"
base="${JADECODE_BASE_URL:-https://github.com/$REPO/releases/download}/$tag"
say "내려받는 중… ${name}.tar.gz"
curl -fsSL -o "$TMP/a.tgz" "$base/${name}.tar.gz" || die "내려받기 실패: $base/${name}.tar.gz"
curl -fsSL -o "$TMP/a.sha" "$base/${name}.tar.gz.sha256" || die "체크섬 내려받기 실패"

# ---------- 체크섬 ----------
expected=$(awk '{print $1; exit}' "$TMP/a.sha")
if [ -z "$expected" ]; then die "체크섬 파일이 비었다"; fi
if have sha256sum; then
  actual=$(sha256sum "$TMP/a.tgz" | awk '{print $1}')
elif have shasum; then
  actual=$(shasum -a 256 "$TMP/a.tgz" | awk '{print $1}')
else
  die "sha256sum 또는 shasum 이 필요하다(체크섬 검증 없이 설치하지 않는다)"
fi
if [ "$actual" != "$expected" ]; then
  die "체크섬 불일치(받은 파일이 손상됐거나 변조됐다)"
fi
say "체크섬 OK"

# ---------- 풀기 ----------
tar -xzf "$TMP/a.tgz" -C "$TMP"
src="$TMP/$name"
[ -d "$src" ] || die "아카이브 구조가 예상과 다르다: $name"

# ---------- 바이너리 ----------
install_bins "$src" "$PREFIX" jadecode jadecode-mcp jadecode-client jc-bench \
  || die "바이너리 설치 실패(기존 바이너리는 그대로 두었다): $PREFIX"
say "바이너리 설치: $PREFIX"

# PATH 안내
case ":$PATH:" in
  *":$PREFIX:"*) ;;
  *) say "  참고: $PREFIX 가 PATH 에 없다. 셸 설정에 넣어라:"
     say "        export PATH=\"$PREFIX:\$PATH\"" ;;
esac

# ---------- macOS 앱 ----------
if [ "$os" = "macos" ] && [ "${JADECODE_NO_APP:-0}" != "1" ] && [ -d "$src/jadecode.app" ]; then
  dest="/Applications/jadecode.app"
  if [ -w /Applications ]; then
    # 옆에 다 복사한 뒤 바꿔 넣는다(어느 단계가 실패해도 기존 앱이 남는다).
    install_app "$src/jadecode.app" "$dest" || die "앱 설치 실패(기존 앱은 그대로 두었다): $dest"
    say "앱 설치: $dest"
    # 서명이 없는 본인용 빌드라 격리 표시를 지운다. 지우지 않으면 첫 실행이 차단된다.
    if have xattr; then
      xattr -dr com.apple.quarantine "$dest" 2>/dev/null || true
    fi
  else
    say "  건너뜀: /Applications 에 쓸 수 없다. 직접 옮겨라: $src/jadecode.app"
    dest="$src/jadecode.app"
  fi
  if have xattr; then
    for b in jadecode jadecode-mcp jadecode-client jc-bench; do
      [ -f "$PREFIX/$b" ] && xattr -dr com.apple.quarantine "$PREFIX/$b" 2>/dev/null || true
    done
  fi
fi

# ---------- 워크스페이스 ----------
if [ "${JADECODE_NO_WS:-0}" != "1" ]; then
  if [ ! -f "$WS/jadecode.toml" ]; then
    mkdir -p "$(dirname "$WS")"
    if "$PREFIX/jadecode" init "$WS" --name "$(basename "$WS")" >/dev/null 2>&1; then
      say "워크스페이스 생성: $WS"
    else
      say "  워크스페이스 생성 실패. 나중에 직접: $PREFIX/jadecode init $WS"
    fi
  else
    say "워크스페이스 있음: $WS"
  fi
fi

# ---------- 다음 ----------
say ""
say "다음 단계:"
say "  export PATH=\"$PREFIX:\$PATH\""
if [ "$os" = "macos" ] && [ -d "/Applications/jadecode.app" ]; then
  say "  open /Applications/jadecode.app"
else
  say "  jadecode-client            # GUI (서버가 없으면 앱이 로컬 백엔드를 띄운다)"
fi
say ""
say "에이전트(claude·opencode·omp·pi)는 각자 설치·로그인이 필요하다: jadecode agents"
