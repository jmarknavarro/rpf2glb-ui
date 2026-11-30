#!/usr/bin/env bash
# Cross-build RPF2GLB.exe (x86_64 Windows) from macOS or Linux.
# Needs: rustup target add x86_64-pc-windows-gnu  and  mingw-w64 (brew install mingw-w64).
# Usage: scripts/build-windows.sh   ->  releases/v<version>/RPF2GLB-<version>-windows-x64.exe
#   and refreshes releases/v<version>/SHA256SUMS.txt. releases/ is git-ignored and survives cargo clean.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET="x86_64-pc-windows-gnu"
GXX="x86_64-w64-mingw32-g++"
command -v "$GXX" >/dev/null || { echo "missing $GXX: brew install mingw-w64" >&2; exit 1; }
rustup target list --installed | grep -q "$TARGET" || rustup target add "$TARGET"

echo "▸ staging static C++ runtime"
mkdir -p target/win-static
for lib in libstdc++.a libwinpthread.a; do
  src="$("$GXX" -print-file-name="$lib")"
  [ -f "$src" ] && cp "$src" target/win-static/
done

echo "▸ building release .exe"
cargo build --release --target "$TARGET" --bin RPF2GLB

EXE="target/$TARGET/release/RPF2GLB.exe"
if x86_64-w64-mingw32-objdump -p "$EXE" | grep -qiE "DLL Name: (libstdc|libgcc|libwinpthread)"; then
  echo "✗ $EXE still depends on MinGW runtime DLLs" >&2
  exit 1
fi
VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/version *= *"([^"]+)"/\1/')"
OUT="releases/v${VERSION}"
DEST="${OUT}/RPF2GLB-${VERSION}-windows-x64.exe"
mkdir -p "$OUT"
cp "$EXE" "$DEST"
echo "✓ ${DEST} ($(du -h "$DEST" | cut -f1))"

scripts/checksums.sh "$OUT"
