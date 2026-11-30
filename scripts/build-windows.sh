#!/usr/bin/env bash
# Cross-build RPF2GLB.exe (x86_64 Windows) from macOS or Linux.
# Needs: rustup target add x86_64-pc-windows-gnu  and  mingw-w64 (brew install mingw-w64).
# Usage: scripts/build-windows.sh   ->  target/windows/RPF2GLB.exe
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
mkdir -p target/windows
cp "$EXE" target/windows/RPF2GLB.exe
echo "✓ target/windows/RPF2GLB.exe ($(du -h target/windows/RPF2GLB.exe | cut -f1))"
