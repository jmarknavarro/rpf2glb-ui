#!/usr/bin/env bash
# Write SHA256SUMS.txt for every release file in a folder.
# Usage: scripts/checksums.sh releases/v1.0.0
set -euo pipefail
DIR="${1:?usage: scripts/checksums.sh <release dir>}"
cd "$DIR"
shopt -s nullglob
files=(*.dmg *.exe *.zip)
[ ${#files[@]} -gt 0 ] || { echo "✗ no release files in $DIR" >&2; exit 1; }
shasum -a 256 "${files[@]}" > SHA256SUMS.txt
echo "✓ $DIR/SHA256SUMS.txt (${#files[@]} files)"
