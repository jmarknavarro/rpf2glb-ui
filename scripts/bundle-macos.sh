#!/usr/bin/env bash
# Build RPF2GLB.app (icon, name, version and copyright in Finder, Dock and About).
# Usage: scripts/bundle-macos.sh [arm64|x86_64]   ->  target/macos-<arch>/RPF2GLB.app
#   default arch: this Mac's (Apple Silicon can cross-build Intel; needs
#   `rustup target add x86_64-apple-darwin`).
set -euo pipefail
cd "$(dirname "$0")/.."

NAME="RPF2GLB"
BUNDLE_ID="com.johnmarknavarro.rpf2glb"
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/version *= *"([^"]+)"/\1/')"
COPYRIGHT="© 2026 John Mark Navarro · MIT License"
ARCH="${1:-$(uname -m)}"
case "$ARCH" in
  arm64|aarch64) ARCH=arm64; TRIPLE=aarch64-apple-darwin ;;
  x86_64|intel)  ARCH=x86_64; TRIPLE=x86_64-apple-darwin ;;
  *) echo "✗ unknown arch: $ARCH (use arm64 or x86_64)"; exit 1 ;;
esac
APP="target/macos-${ARCH}/${NAME}.app"
# Match LSMinimumSystemVersion below so the binary runs on every macOS the bundle claims.
export MACOSX_DEPLOYMENT_TARGET=11.0

echo "▸ building release binary (${ARCH})"
cargo build --release --bin "$NAME" --target "$TRIPLE"

echo "▸ rendering icon"
[ -f assets/icon.png ] || cargo run --release --example make_icon
ICONSET="$(mktemp -d)/${NAME}.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) assets/icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done

echo "▸ assembling ${APP}"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/${TRIPLE}/release/${NAME}" "$APP/Contents/MacOS/${NAME}"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/${NAME}.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>${NAME}</string>
  <key>CFBundleDisplayName</key><string>${NAME}</string>
  <key>CFBundleExecutable</key><string>${NAME}</string>
  <key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
  <key>CFBundleIconFile</key><string>${NAME}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>NSHumanReadableCopyright</key><string>${COPYRIGHT}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.graphics-design</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

echo "▸ ad-hoc signing"
codesign --force --deep --sign - "$APP" >/dev/null 2>&1

echo "✓ ${APP}  (v${VERSION}, $(lipo -archs "$APP/Contents/MacOS/${NAME}"))"
