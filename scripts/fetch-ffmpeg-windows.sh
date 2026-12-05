#!/usr/bin/env bash
# Downloads the full BtbN FFmpeg build for Windows. Tests use it to create
# and check test files (the small bundled build can't make test tones or
# encode Vorbis, Opus, WMA, …). Sets TUNEDROP_FIXTURE_FFMPEG_DIR.
# Usage (Windows runner, bash): scripts/fetch-ffmpeg-windows.sh 9.1
set -euo pipefail
BRANCH="${1:?ffmpeg release branch, e.g. 9.1}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$ROOT/target/ffmpeg-full"
mkdir -p "$WORK"
gh release download latest -R BtbN/FFmpeg-Builds -p "ffmpeg-n${BRANCH}-*-win64-gpl-${BRANCH}.zip" -O "$WORK/ffmpeg.zip" --clobber
7z x -y -o"$WORK/x" "$WORK/ffmpeg.zip" > /dev/null
SRC="$(dirname "$(find "$WORK/x" -name ffmpeg.exe | head -1)")"
"$SRC/ffmpeg.exe" -hide_banner -version | head -1
echo "TUNEDROP_FIXTURE_FFMPEG_DIR=$(cygpath -w "$SRC")" >> "${GITHUB_ENV:-/dev/null}"
