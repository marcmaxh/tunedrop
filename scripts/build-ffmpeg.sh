#!/usr/bin/env bash
# Builds a small, audio-only FFmpeg + FFprobe with exactly what Tunedrop uses.
# LGPL (LAME and soxr are LGPL; nothing GPL-only is enabled).
#
#   scripts/build-ffmpeg.sh windows OUT_DIR   # cross-compile on Ubuntu (mingw-w64)
#   scripts/build-ffmpeg.sh linux   OUT_DIR   # native, using system LAME/soxr (for testing the component list)
#
# Keep the component lists in sync with what the core uses; the full test
# suite runs against the result in CI.
set -euo pipefail

TARGET="${1:?windows|linux}"
OUT="$(mkdir -p "${2:?output dir}" && cd "$2" && pwd)"
FFMPEG_VERSION="9.1"
LAME_VERSION="3.100"
SOXR_VERSION="0.1.3"
WORK="${WORK:-$(mktemp -d)}"
JOBS="$(nproc)"

fetch() { # url file
  for i in 1 2 3 4; do curl -fsSL --retry 3 -o "$2" "$1" && return 0; sleep $((i * 5)); done
  return 1
}

DEMUXERS="flac,mov,wav,w64,aiff,ape,wv,tta,tak,shorten,asf,dsf,iff,mp3,aac,ogg,matroska,mpc,mpc8,ac3,eac3,caf,au"
DECODERS="flac,alac,ape,wavpack,tta,tak,shorten,wmalossless,wmav1,wmav2,wmapro,dsd_lsbf,dsd_lsbf_planar,dsd_msbf,dsd_msbf_planar,dst,mp1,mp1float,mp2,mp2float,mp3,mp3float,aac,aac_fixed,aac_latm,vorbis,opus,musepack7,musepack8,ac3,ac3_fixed,eac3,pcm*"
ENCODERS="libmp3lame,aac,alac,flac,pcm_s16le,pcm_s24le,pcm_u8,pcm_s16be,pcm_s24be"
MUXERS="mp3,ipod,mp4,flac,wav,aiff,null,image2pipe,ogg"
PARSERS="flac,mpegaudio,aac,aac_latm,ac3,opus,vorbis,tak,dca,mlp"
FILTERS="aresample,aformat,anull,atrim,asetpts,volume,ebur128,astats,silencedetect,abuffer,abuffersink,highpass,lowpass"
BSFS="aac_adtstoasc"

COMMON=(
  --disable-everything --disable-autodetect --disable-network --disable-doc --disable-debug
  --disable-ffplay --disable-avdevice --disable-swscale
  --enable-ffmpeg --enable-ffprobe --enable-small
  --enable-protocol=file,pipe
  --enable-demuxer="$DEMUXERS" --enable-decoder="$DECODERS" --enable-encoder="$ENCODERS"
  --enable-muxer="$MUXERS" --enable-parser="$PARSERS" --enable-filter="$FILTERS" --enable-bsf="$BSFS"
  --enable-libmp3lame --enable-libsoxr
)

cd "$WORK"
fetch "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz" ffmpeg.tar.xz
tar xf ffmpeg.tar.xz

if [ "$TARGET" = windows ]; then
  HOST=x86_64-w64-mingw32
  DEPS="$WORK/deps"
  mkdir -p "$DEPS"
  fetch "https://downloads.sourceforge.net/project/lame/lame/${LAME_VERSION}/lame-${LAME_VERSION}.tar.gz" lame.tar.gz
  fetch "https://downloads.sourceforge.net/project/soxr/soxr-${SOXR_VERSION}-Source.tar.xz" soxr.tar.xz
  tar xf lame.tar.gz
  (cd "lame-${LAME_VERSION}" && ./configure --host=$HOST --prefix="$DEPS" --enable-static --disable-shared \
      --disable-frontend --disable-decoder --disable-gtktest >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
  tar xf soxr.tar.xz
  cat > toolchain.cmake <<EOF
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_C_COMPILER ${HOST}-gcc)
set(CMAKE_RC_COMPILER ${HOST}-windres)
set(CMAKE_FIND_ROOT_PATH /usr/${HOST})
EOF
  cmake -S "soxr-${SOXR_VERSION}-Source" -B soxr-build -DCMAKE_TOOLCHAIN_FILE="$WORK/toolchain.cmake" \
    -DCMAKE_INSTALL_PREFIX="$DEPS" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DBUILD_TESTS=OFF \
    -DWITH_OPENMP=OFF -DWITH_LSR_BINDINGS=OFF -DCMAKE_POLICY_VERSION_MINIMUM=3.5 >/dev/null
  cmake --build soxr-build -j"$JOBS" >/dev/null && cmake --install soxr-build >/dev/null
  cd "ffmpeg-${FFMPEG_VERSION}"
  PKG_CONFIG_PATH="$DEPS/lib/pkgconfig" ./configure "${COMMON[@]}" \
    --target-os=mingw32 --arch=x86_64 --cross-prefix=${HOST}- --pkg-config=pkg-config --pkg-config-flags=--static \
    --extra-cflags="-I$DEPS/include -DLIBSOXR_STATIC" --extra-ldflags="-L$DEPS/lib -static" --extra-libs="-lm" \
    --prefix="$WORK/install" >/dev/null
  make -j"$JOBS" >/dev/null
  ${HOST}-strip ffmpeg.exe ffprobe.exe
  cp ffmpeg.exe ffprobe.exe "$OUT/"
else
  cd "ffmpeg-${FFMPEG_VERSION}"
  ./configure "${COMMON[@]}" --prefix="$WORK/install" >/dev/null
  make -j"$JOBS" >/dev/null
  strip ffmpeg ffprobe
  cp ffmpeg ffprobe "$OUT/"
fi

ls -l "$OUT"
