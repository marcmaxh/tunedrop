# Tunedrop

A simple music converter for Windows: drop albums in, click once, and find
correctly tagged songs in iTunes. Built for one person who should never have to
learn anything new. The main path is **FLAC → MP3 320 → iTunes → iPhone**.

> Status: **Milestone 5** — desktop app with profiles, automatic updates,
> iTunes auto-add, album details from MusicBrainz, and splitting albums
> stored as one file. Next: DSD tuning and polish.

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

Profiles: `mp3-best` (default), `apple-lossless`, `mp3-smaller`, or `mp3-320`,
`mp3-v0`, `mp3-v2`, `mp3-192`, `mp3-128`, `aac-256`, `aac-192`, `aac-128`,
`alac`, `alac-cd`, `flac`, `flac-cd`, `wav`, `wav-cd`, `aiff`, `aiff-cd`.

Desktop app (Linux needs `webkit2gtk-4.1`):

```sh
cd app && npm install
npx tauri dev          # app with hot reload
npm run dev            # UI only, in a browser, with a mock backend
```

CI runs the tests on Linux and on Windows with the same BtbN FFmpeg 9.1 build
that will be bundled with the app.

## License

GPL-3.0-or-later. Tunedrop bundles a GPL build of [FFmpeg](https://ffmpeg.org)
([source](https://github.com/BtbN/FFmpeg-Builds)).
