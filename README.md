# Tunedrop

A simple music converter for Windows: drop albums in, click once, and find
correctly tagged songs in iTunes. Built for one person who should never have to
learn anything new. The main path is **FLAC → MP3 320 → iTunes → iPhone**.

> Status: all six milestones done, plus YouTube downloads (0.7) and a warning for songs already added (0.8). Possible
> later: AcoustID fingerprinting, Linux packages.

## What it does

- Identifies every file by its real codec (via `ffprobe`), never the extension.
- Converts with the bundled FFmpeg to MP3, AAC, Apple Lossless, FLAC, WAV or AIFF.
- Never produces a file that claims more quality than the original
  (see [`quality.rs`](crates/tunedrop-core/src/quality.rs)):
  - lossless: never raises bit depth, sample rate or channels;
  - MP3/AAC originals are kept unchanged unless you ask for something *smaller*
    (no "128 kbps → 320 kbps" inflation);
  - other compressed formats are capped at what the original is worth;
  - DSD is filtered, converted to 24-bit/88.2 kHz (or 44.1 kHz for MP3/AAC),
    and quiet albums get one gain value for the whole album.
- Keeps tags and cover art; writes ID3v2.3 for MP3 and everything iTunes needs
  to group albums.
- Converts in parallel; cancelling or a crash never leaves half-written files.
- Gets music from YouTube: paste a link (video, playlist, YouTube Music
  album, channel) or search, pick songs and a quality (AAC as on YouTube,
  kept unchanged, or the best Opus stream). Listen to half a minute before
  downloading; full-album videos with chapters are split into songs. Downloads are tagged, get a
  square cover and join the normal convert flow. Uses
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) (Unlicense) and
  [Deno](https://deno.com) (MIT), downloaded on first use and verified by
  SHA-256; yt-dlp updates itself daily. Only download what you're allowed to keep.
- Finds albums by name in the Downloads folder: type an artist, tick the
  folders, add them. No file dialog needed.
- Remembers what went to iTunes and what was downloaded, and says so before
  adding it twice.
- Never modifies source files; never overwrites an existing output without asking.

## Layout

| Path | What |
|---|---|
| `crates/tunedrop-core` | All logic. No UI dependency. |
| `crates/tunedrop-cli` | Command-line front end for development and debugging. |
| `app/` | Desktop app: Svelte UI (`app/src`) and Tauri shell (`app/src-tauri`). |
| `docs/` | [Release steps](docs/RELEASING.md), [manual checklist](docs/CHECKLIST.md). |
| `i18n/en.json` | Every user-facing string. |

## Development

Requires Rust (stable) and `ffmpeg` + `ffprobe` with libmp3lame and libsoxr on `PATH`
(or set `TUNEDROP_FFMPEG_DIR`).

```sh
cargo test --workspace                      # unit + end-to-end tests (generates its own audio)
cargo run -p tunedrop-cli -- probe ~/Music/SomeAlbum
cargo run -p tunedrop-cli -- plan    -o /tmp/out ~/Music/SomeAlbum
cargo run -p tunedrop-cli -- convert -o /tmp/out ~/Music/SomeAlbum           # MP3 320
cargo run -p tunedrop-cli -- convert -p alac -o /tmp/out ~/Music/SomeAlbum   # Apple Lossless
```

Profiles: `mp3-best` (V0, default), `apple-lossless`, `mp3-smaller` (V2), `mp3-320`, or
`mp3-v0`, `mp3-v2`, `mp3-192`, `mp3-128`, `aac-256`, `aac-192`, `aac-128`,
`alac`, `alac-cd`, `flac`, `flac-cd`, `wav`, `wav-cd`, `aiff`, `aiff-cd`.

Desktop app (Linux needs `webkit2gtk-4.1`):

```sh
cd app && npm install
npx tauri dev          # app with hot reload
npm run dev            # UI only, in a browser, with a mock backend
```

CI builds the small FFmpeg (cached), then runs every test on Linux and on
Windows with it as the FFmpeg Tunedrop uses, so the installer ships exactly
what was tested.

## License

GPL-3.0-or-later. Tunedrop bundles a small LGPL build of [FFmpeg](https://ffmpeg.org) 9.1
with [LAME](https://lame.sourceforge.io) and the [SoX Resampler](https://sourceforge.net/projects/soxr/),
built from their release sources by [`scripts/build-ffmpeg.sh`](scripts/build-ffmpeg.sh)
(only the audio formats Tunedrop uses, about 7 MB). Tests also use a full
FFmpeg to create test files.
