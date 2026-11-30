#!/usr/bin/env bash
# Build a drag-to-install DMG: RPF2GLB.app + Applications shortcut on a styled background.
# Usage: scripts/make-dmg-macos.sh [arm64] [x86_64]
#   ->  releases/v<version>/RPF2GLB-<version>-macos-arm64.dmg (Apple Silicon)
#       releases/v<version>/RPF2GLB-<version>-macos-x86_64.dmg (Intel)
#   and refreshes releases/v<version>/SHA256SUMS.txt. releases/ is git-ignored and survives cargo clean.
#   No args builds both. SKIP_BUILD=1 reuses existing target/macos-<arch>/RPF2GLB.app.
#
# The Finder layout (background, icon size and positions) is written straight into the
# image's .DS_Store by dmgbuild. Scripting Finder with AppleScript is unreliable on recent
# macOS: it silently drops the background and icon settings.
set -euo pipefail
cd "$(dirname "$0")/.."

NAME="RPF2GLB"
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/version *= *"([^"]+)"/\1/')"
VOL="${NAME} ${VERSION}"
OUT="releases/v${VERSION}"
mkdir -p "$OUT"
BG="assets/dmg-background.tiff"   # 660x400 (+@2x); keep in sync with window_rect below
VENV="target/.dmgbuild-venv"
ARCHES="${*:-arm64 x86_64}"

if [ ! -x "$VENV/bin/dmgbuild" ]; then
  echo "▸ installing dmgbuild (one-time, into $VENV)"
  python3 -m venv "$VENV"
  "$VENV/bin/pip" install --quiet --disable-pip-version-check dmgbuild
fi

SETTINGS="$(mktemp -t dmgsettings).py"
trap 'rm -f "$SETTINGS"' EXIT

for ARCH in $ARCHES; do
  APP="target/macos-${ARCH}/${NAME}.app"
  DMG="${OUT}/${NAME}-${VERSION}-macos-${ARCH}.dmg"
  [ "${SKIP_BUILD:-0}" = 1 ] || scripts/bundle-macos.sh "$ARCH"
  [ -d "$APP" ] || { echo "✗ $APP not found"; exit 1; }

  cat > "$SETTINGS" <<PY
app = "${APP}"
format = "UDZO"
filesystem = "HFS+"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = "${APP}/Contents/Resources/${NAME}.icns"   # volume icon
background = "${BG}"
window_rect = ((200, 120), (660, 400))
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
arrange_by = None
icon_size = 112
text_size = 13
icon_locations = {"${NAME}.app": (165, 190), "Applications": (495, 190)}
PY

  echo "▸ building ${DMG}"
  rm -f "$DMG"
  "$VENV/bin/dmgbuild" -s "$SETTINGS" "$VOL" "$DMG" >/dev/null
  codesign --force --sign - "$DMG" >/dev/null 2>&1 || true
  echo "✓ ${DMG}  ($(du -h "$DMG" | cut -f1 | xargs))"
done

scripts/checksums.sh "$OUT"
