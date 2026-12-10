#!/usr/bin/env bash
# 리눅스 릴리즈 아카이브 두 가지를 만든다.
#
#   desktop: 앱(jadecode-app, nsh/GTK 4) + CLI + MCP 다리. 앱이 로컬 서버를 함께 띄운다.
#   server : CLI(서버 포함) + MCP 다리 + systemd 사용자 유닛. GUI 라이브러리가 필요 없다.
#
# 사용: tools/package-linux.sh <tag> <desktop|server> [바이너리 폴더, 기본 target/release]
# 결과: dist/jadecode-<kind>-<tag>-linux-<arch>.tar.gz (+ .sha256)
set -euo pipefail

TAG=${1:-}
KIND=${2:-}
BIN=${3:-target/release}
case "$KIND" in desktop|server) ;; *) echo "usage: tools/package-linux.sh <tag> <desktop|server> [bin-dir]" >&2; exit 2 ;; esac
[ -n "$TAG" ] || { echo "tag 가 필요하다" >&2; exit 2; }

HERE=$(cd "$(dirname "$0")/.." && pwd)
cd "$HERE"
arch=$(uname -m)
case "$arch" in x86_64|amd64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;; esac

if [ "$KIND" = desktop ]; then
  BINS="jadecode-app jadecode jadecode-mcp"
else
  BINS="jadecode jadecode-mcp"
fi
for b in $BINS; do
  [ -x "$BIN/$b" ] || { echo "$BIN/$b 없음: cargo build --release --bins 먼저" >&2; exit 3; }
done

NAME="jadecode-${KIND}-${TAG}-linux-${arch}"
OUT="dist/$NAME"
rm -rf "$OUT"
mkdir -p "$OUT"
for b in $BINS; do cp "$BIN/$b" "$OUT/"; done
cp README.md "$OUT/"

if [ "$KIND" = server ]; then
  cp packaging/linux/jadecode.service packaging/linux/server.env.example "$OUT/"
  cat > "$OUT/install.sh" <<'EOS'
#!/bin/sh
# jadecode 서버 설치: 바이너리를 ~/.local/bin 에, systemd 사용자 유닛을 ~/.config/systemd/user 에 둔다.
#   JADECODE_PREFIX  바이너리 위치(기본 ~/.local/bin)
#   JADECODE_WS      워크스페이스(기본 ~/jc/work, 없으면 만든다)
#   JADECODE_NO_UNIT 1이면 유닛을 두지 않는다
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
DEST="${JADECODE_PREFIX:-$HOME/.local/bin}"
WS="${JADECODE_WS:-$HOME/jc/work}"
mkdir -p "$DEST"
for b in jadecode jadecode-mcp; do
  cp "$HERE/$b" "$DEST/$b"; chmod +x "$DEST/$b"; echo "installed $DEST/$b"
done
[ -f "$WS/jadecode.toml" ] || "$DEST/jadecode" init "$WS"
if [ "${JADECODE_NO_UNIT:-0}" != 1 ]; then
  CONF="$HOME/.config/jadecode"
  mkdir -p "$CONF" "$HOME/.config/systemd/user"
  if [ ! -f "$CONF/server.env" ]; then
    sed "s|^JADECODE_WORKSPACE=.*|JADECODE_WORKSPACE=$WS|" "$HERE/server.env.example" > "$CONF/server.env"
    chmod 600 "$CONF/server.env"
    echo "설정: $CONF/server.env"
  fi
  cp "$HERE/jadecode.service" "$HOME/.config/systemd/user/jadecode.service"
  echo "유닛: ~/.config/systemd/user/jadecode.service"
  echo
  echo "다음:"
  echo "  systemctl --user daemon-reload && systemctl --user enable --now jadecode"
  echo "  loginctl enable-linger \"\$USER\"    # 로그인하지 않아도 계속 돌게"
  echo "  휴대폰에서 붙으려면 $CONF/server.env 에 JADECODE_ARGS 와 JADECODE_TOKEN 을 채운다."
fi
EOS
else
  cp packaging/linux/jadecode.desktop packaging/linux/jadecode.svg "$OUT/"
  cat > "$OUT/install.sh" <<'EOS'
#!/bin/sh
# jadecode 데스크톱 설치: 바이너리를 ~/.local/bin 에, 앱 실행 항목과 아이콘을 ~/.local/share 에 둔다.
# 실행에는 GTK 4.14 이상이 필요하다(우분투 24.04, 페도라 40 이상 기본).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
DEST="${JADECODE_PREFIX:-$HOME/.local/bin}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$DEST" "$DATA/applications" "$DATA/icons/hicolor/scalable/apps"
for b in jadecode-app jadecode jadecode-mcp; do
  cp "$HERE/$b" "$DEST/$b"; chmod +x "$DEST/$b"; echo "installed $DEST/$b"
done
sed "s|^Exec=.*|Exec=$DEST/jadecode-app|" "$HERE/jadecode.desktop" > "$DATA/applications/jadecode.desktop"
cp "$HERE/jadecode.svg" "$DATA/icons/hicolor/scalable/apps/jadecode.svg"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DATA/applications" || true
echo
echo "다음: 앱 목록에서 jadecode 를 연다(또는 jadecode-app). 서버가 없으면 앱이 로컬 서버를 함께 띄운다."
EOS
fi
chmod +x "$OUT/install.sh"
if [ "$KIND" = desktop ] && command -v ldd >/dev/null; then
  ldd "$BIN/jadecode-app" | awk '{print $1}' | sort -u > "$OUT/REQUIRES.txt" || true
fi
tar -C dist -czf "dist/${NAME}.tar.gz" "$NAME"
( cd dist && sha256sum "${NAME}.tar.gz" > "${NAME}.tar.gz.sha256" )
echo "dist/${NAME}.tar.gz"
