#!/usr/bin/env bash
# Downloads the BtbN GPL FFmpeg build for Windows, checks it has what
# Tunedrop needs, and places ffmpeg/ffprobe where Tauri bundles them.
# Usage (on a Windows runner, bash): scripts/fetch-ffmpeg-windows.sh 9.1
set -euo pipefail
BRANCH="${1:?ffmpeg release branch, e.g. 9.1}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$ROOT/target/ffmpeg-win"
BIN_DIR="$ROOT/app/src-tauri/binaries"
TRIPLE="x86_64-pc-windows-msvc"

mkdir -p "$WORK" "$BIN_DIR"
gh release download latest -R BtbN/FFmpeg-Builds -p "ffmpeg-n${BRANCH}-*-win64-gpl-${BRANCH}.zip" -O "$WORK/ffmpeg.zip" --clobber
7z x -y -o"$WORK/x" "$WORK/ffmpeg.zip" > /dev/null
SRC="$(dirname "$(find "$WORK/x" -name ffmpeg.exe | head -1)")"

"$SRC/ffmpeg.exe" -hide_banner -version | head -1
for lib in libmp3lame libsoxr; do
  "$SRC/ffmpeg.exe" -hide_banner -buildconf | grep -q -- "--enable-$lib" || { echo "::error::FFmpeg lacks $lib"; exit 1; }
done
for dec in dsd_lsbf_planar dsd_msbf dst; do
  "$SRC/ffmpeg.exe" -hide_banner -decoders | grep -qw "$dec" || { echo "::error::FFmpeg lacks decoder $dec"; exit 1; }
done

cp "$SRC/ffmpeg.exe" "$BIN_DIR/ffmpeg-$TRIPLE.exe"
cp "$SRC/ffprobe.exe" "$BIN_DIR/ffprobe-$TRIPLE.exe"
# Also usable directly by tests.
echo "TUNEDROP_FFMPEG_DIR=$(cygpath -w "$SRC")" >> "${GITHUB_ENV:-/dev/null}"
cygpath -w "$SRC" >> "${GITHUB_PATH:-/dev/null}"
