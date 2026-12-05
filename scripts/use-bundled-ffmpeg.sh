#!/usr/bin/env bash
# Puts the small FFmpeg build where Tauri bundles it, checks it has what
# Tunedrop needs, and makes the tests use it (TUNEDROP_FFMPEG_DIR).
# Usage: scripts/use-bundled-ffmpeg.sh DIR   (DIR holds ffmpeg[.exe], ffprobe[.exe])
set -euo pipefail
DIR="$(cd "${1:?dir}" && pwd)"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EXE=""; [ -f "$DIR/ffmpeg.exe" ] && EXE=".exe"
chmod +x "$DIR/ffmpeg$EXE" "$DIR/ffprobe$EXE" || true
"$DIR/ffmpeg$EXE" -hide_banner -version | head -1
for enc in libmp3lame aac alac flac; do
  "$DIR/ffmpeg$EXE" -hide_banner -encoders | grep -qw "$enc" || { echo "::error::bundled FFmpeg lacks encoder $enc"; exit 1; }
done
for dec in dsd_lsbf_planar dsd_msbf dst flac alac ape wavpack mp3float aac vorbis opus wmav2; do
  "$DIR/ffmpeg$EXE" -hide_banner -decoders | grep -qw "$dec" || { echo "::error::bundled FFmpeg lacks decoder $dec"; exit 1; }
done
"$DIR/ffmpeg$EXE" -hide_banner -buildconf | grep -q -- "--enable-libsoxr" || { echo "::error::bundled FFmpeg lacks soxr"; exit 1; }
if [ -n "$EXE" ]; then
  mkdir -p "$ROOT/app/src-tauri/binaries"
  cp "$DIR/ffmpeg.exe" "$ROOT/app/src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe"
  cp "$DIR/ffprobe.exe" "$ROOT/app/src-tauri/binaries/ffprobe-x86_64-pc-windows-msvc.exe"
  WIN_DIR="$(cygpath -w "$DIR")"
else
  WIN_DIR="$DIR"
fi
echo "TUNEDROP_FFMPEG_DIR=$WIN_DIR" >> "${GITHUB_ENV:-/dev/null}"
ls -l "$DIR"
