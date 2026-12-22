//! Getting music from YouTube with yt-dlp (plus Deno, which yt-dlp needs for
//! YouTube since 2025.11). Both are downloaded on first use, checked against
//! their published SHA-256 sums, and yt-dlp updates itself once a day.
//!
//! YouTube only has compressed audio: AAC ~128 kbps (format 140) and Opus
//! ~130–160 kbps (format 251). The AAC stream goes into iTunes unchanged; the
//! Opus stream is converted like any other file.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

use crate::error::{CoreError, Result};
use crate::ffmpeg::{self, Tools};
use crate::paths::sanitize_component;
use crate::tags::{self, Cover, TagSet};

const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
const EXE: &str = std::env::consts::EXE_SUFFIX;

fn yt_err(detail: impl std::fmt::Display) -> CoreError {
    CoreError::new("error.youtube_failed", detail.to_string())
}

// ------------------------------------------------------------ tools ----

#[derive(Debug, Clone)]
pub struct YtTools {
    pub yt_dlp: PathBuf,
    pub deno: PathBuf,
}

fn yt_dlp_asset() -> &'static str {
    if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp_linux" }
}

fn deno_asset() -> &'static str {
    if cfg!(windows) { "deno-x86_64-pc-windows-msvc.zip" } else { "deno-x86_64-unknown-linux-gnu.zip" }
}

/// The SHA-256 for `file` from a checksum list ("hash  name" lines), or the
/// only hash in a single-file sum (Deno's, which may be PowerShell-formatted).
pub fn find_sha256(sums: &str, file: &str) -> Option<String> {
    let is_hash = |w: &str| w.len() == 64 && w.chars().all(|c| c.is_ascii_hexdigit());
    for line in sums.lines() {
        let mut words = line.split_whitespace();
        if let (Some(h), Some(name)) = (words.next(), words.next())
            && is_hash(h)
            && name.trim_start_matches('*') == file
        {
            return Some(h.to_ascii_lowercase());
        }
    }
    let all: Vec<&str> = sums.split(|c: char| !c.is_ascii_hexdigit()).filter(|w| is_hash(w)).collect();
    (all.len() == 1).then(|| all[0].to_ascii_lowercase())
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = http.get(url).send().await.map_err(yt_err)?.error_for_status().map_err(yt_err)?;
    Ok(resp.bytes().await.map_err(yt_err)?.to_vec())
}

fn write_executable(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("download");
    std::fs::write(&tmp, data).map_err(yt_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(yt_err)?;
    }
    std::fs::rename(&tmp, path).map_err(yt_err)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStep {
    DownloadingYtDlp,
    DownloadingDeno,
    Updating,
}

/// Makes sure yt-dlp and Deno are in `dir`: downloads them the first time
/// (verified by SHA-256) and lets yt-dlp update itself once a day.
pub async fn ensure_tools(dir: &Path, step: impl Fn(ToolStep)) -> Result<YtTools> {
    std::fs::create_dir_all(dir).map_err(yt_err)?;
    let tools = YtTools { yt_dlp: dir.join(format!("yt-dlp{EXE}")), deno: dir.join(format!("deno{EXE}")) };
    let http = reqwest::Client::builder()
        .user_agent(crate::USER_AGENT)
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(yt_err)?;
    let _ = rustls_provider();

    if !tools.yt_dlp.is_file() {
        step(ToolStep::DownloadingYtDlp);
        let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
        let sums = String::from_utf8_lossy(&fetch(&http, &format!("{base}/SHA2-256SUMS")).await?).into_owned();
        let want = find_sha256(&sums, yt_dlp_asset()).ok_or_else(|| yt_err("no checksum for yt-dlp"))?;
        let bin = fetch(&http, &format!("{base}/{}", yt_dlp_asset())).await?;
        if sha256_hex(&bin) != want {
            return Err(yt_err("yt-dlp download is damaged (checksum mismatch)"));
        }
        write_executable(&tools.yt_dlp, &bin)?;
        touch_update_stamp(dir);
    }
    if !tools.deno.is_file() {
        step(ToolStep::DownloadingDeno);
        let base = "https://github.com/denoland/deno/releases/latest/download";
        let sums =
            String::from_utf8_lossy(&fetch(&http, &format!("{base}/{}.sha256sum", deno_asset())).await?).into_owned();
        let want = find_sha256(&sums, deno_asset()).ok_or_else(|| yt_err("no checksum for Deno"))?;
        let zip_bytes = fetch(&http, &format!("{base}/{}", deno_asset())).await?;
        if sha256_hex(&zip_bytes) != want {
            return Err(yt_err("Deno download is damaged (checksum mismatch)"));
        }
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).map_err(yt_err)?;
        let mut file = zip.by_name(&format!("deno{EXE}")).map_err(yt_err)?;
        let mut bin = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bin).map_err(yt_err)?;
        write_executable(&tools.deno, &bin)?;
    }
    if update_due(dir) {
        step(ToolStep::Updating);
        let mut cmd = no_window(&tools.yt_dlp);
        cmd.args(["-U", "--no-colors"]);
        match ffmpeg::run(cmd, &CancellationToken::new()).await {
            Ok(_) => tracing::info!("yt-dlp update check done"),
            Err(e) => tracing::warn!("yt-dlp update: {}", e.detail),
        }
        touch_update_stamp(dir);
    }
    Ok(tools)
}

fn rustls_provider() -> bool {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider().install_default().is_ok()
}

fn update_due(dir: &Path) -> bool {
    std::fs::metadata(dir.join("last-update"))
        .and_then(|m| m.modified())
        .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > UPDATE_EVERY)
        .unwrap_or(true)
}

fn touch_update_stamp(dir: &Path) {
    let _ = std::fs::write(dir.join("last-update"), b"");
}

fn no_window(program: &Path) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(program);
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

impl YtTools {
    fn command(&self) -> tokio::process::Command {
        let mut c = no_window(&self.yt_dlp);
        c.args(["--no-colors", "--no-warnings", "--js-runtimes"]);
        c.arg(format!("deno:{}", self.deno.display()));
        c
    }
}

// ---------------------------------------------------------- inspect ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Video,
    Playlist,
    /// A YouTube Music album (playlist id starting with OLAK5uy_).
    Album,
    Channel,
    Search,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub url: String,
    pub title: String,
    pub duration: Option<f64>,
    pub channel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub kind: Kind,
    pub title: String,
    pub channel: Option<String>,
    pub thumbnail: Option<String>,
    pub entries: Vec<Entry>,
    /// Audio streams of a single video: (format id, codec, kbps).
    pub audio: Vec<AudioStream>,
    /// A single video that holds a whole album: how many songs its chapters give.
    #[serde(default)]
    pub songs: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioStream {
    pub format_id: String,
    pub codec: String,
    pub kbps: Option<f64>,
}

/// A link, or else words to search for.
pub fn target(input: &str) -> (String, bool) {
    let s = input.trim();
    let is_link = s.starts_with("http://")
        || s.starts_with("https://")
        || s.contains("youtube.com/")
        || s.contains("youtu.be/")
        || s.contains("music.youtube.com");
    if is_link {
        let url = if s.starts_with("http") { s.to_owned() } else { format!("https://{s}") };
        (url, false)
    } else {
        (format!("ytsearch30:{s}"), true)
    }
}

#[derive(Deserialize)]
struct RawInfo {
    #[serde(rename = "_type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    url: Option<String>,
    webpage_url: Option<String>,
    channel: Option<String>,
    uploader: Option<String>,
    duration: Option<f64>,
    ie_key: Option<String>,
    #[serde(default)]
    thumbnails: Vec<RawThumb>,
    thumbnail: Option<String>,
    #[serde(default)]
    entries: Vec<RawInfo>,
    #[serde(default)]
    formats: Vec<RawFormat>,
    chapters: Option<Vec<RawChapter>>,
}

/// A chapter as yt-dlp reports it.
#[derive(Debug, Clone, Deserialize)]
pub struct RawChapter {
    #[serde(default)]
    start_time: f64,
    title: Option<String>,
}

#[derive(Deserialize)]
struct RawThumb {
    url: String,
}

#[derive(Deserialize)]
struct RawFormat {
    format_id: String,
    acodec: Option<String>,
    vcodec: Option<String>,
    abr: Option<f64>,
}

fn clean_channel(c: &str) -> String {
    c.trim_end_matches(" - Topic").trim().to_owned()
}

fn flatten(e: RawInfo, out: &mut Vec<Entry>) {
    if !e.entries.is_empty() {
        for c in e.entries {
            flatten(c, out);
        }
        return;
    }
    let Some(id) = e.id.clone() else { return };
    // Skip nested playlists/channels in flat listings; keep videos.
    if e.ie_key.as_deref().is_some_and(|k| k != "Youtube") {
        return;
    }
    out.push(Entry {
        url: e.webpage_url.clone().or(e.url.clone()).unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}")),
        title: e.title.unwrap_or_default(),
        duration: e.duration,
        channel: e.channel.or(e.uploader).map(|c| clean_channel(&c)),
        id,
    });
}

/// Reads yt-dlp's `-J --flat-playlist` output.
pub fn parse_found(json: &str, searched: bool) -> Result<Found> {
    let raw: RawInfo = serde_json::from_str(json).map_err(yt_err)?;
    let id = raw.id.clone().unwrap_or_default();
    let page = raw.webpage_url.clone().unwrap_or_default();
    let is_list = raw.kind.as_deref() == Some("playlist") || !raw.entries.is_empty();
    let kind = if searched {
        Kind::Search
    } else if !is_list {
        Kind::Video
    } else if id.starts_with("OLAK5uy_") || page.contains("list=OLAK5uy_") {
        Kind::Album
    } else if id.starts_with("UC") || page.contains("/@") || page.contains("/channel/") || page.contains("/c/") {
        Kind::Channel
    } else {
        Kind::Playlist
    };
    let thumbnail = raw.thumbnails.last().map(|t| t.url.clone()).or(raw.thumbnail.clone());
    let channel = raw.channel.clone().or(raw.uploader.clone()).map(|c| clean_channel(&c));
    let title = raw.title.clone().unwrap_or_default();
    let audio = raw
        .formats
        .iter()
        .filter(|f| f.vcodec.as_deref() == Some("none") && f.acodec.as_deref().is_some_and(|a| a != "none"))
        .map(|f| AudioStream {
            format_id: f.format_id.clone(),
            codec: f.acodec.clone().unwrap_or_default(),
            kbps: f.abr,
        })
        .collect();
    let songs = album_songs(raw.chapters.as_deref().unwrap_or_default(), raw.duration.unwrap_or(0.0), None).len();
    let mut entries = Vec::new();
    if is_list {
        for e in raw.entries {
            flatten(e, &mut entries);
        }
    } else {
        flatten(RawInfo { entries: vec![], formats: vec![], thumbnails: vec![], ..raw }, &mut entries);
    }
    let title = match kind {
        Kind::Channel => title.trim_end_matches(" - Videos").trim_end_matches(" - Topic").to_owned(),
        Kind::Search => String::new(),
        _ => title,
    };
    Ok(Found { kind, title, channel, thumbnail, entries, audio, songs })
}

/// What a link (or search) holds. A single video is looked at fully, to
/// see its actual audio streams.
pub async fn inspect(yt: &YtTools, input: &str, cancel: &CancellationToken) -> Result<Found> {
    let (url, searched) = target(input);
    let mut cmd = yt.command();
    cmd.args(["-J", "--flat-playlist", "--no-playlist"]);
    // `--no-playlist` only matters for watch?v=…&list=… links: treat those as the video.
    cmd.arg(&url);
    let out = ffmpeg::run(cmd, cancel)
        .await
        .map_err(|e| if e.is_cancelled() { e } else { CoreError::new("error.youtube_not_found", e.detail) })?;
    let json = String::from_utf8_lossy(&out.stdout);
    let mut found = parse_found(&json, searched)?;
    // A channel's main page lists its tabs (Videos, Shorts, …), not videos.
    if found.kind == Kind::Channel && found.entries.is_empty() {
        let videos = format!("{}/videos", url.trim_end_matches('/'));
        let mut cmd = yt.command();
        cmd.args(["-J", "--flat-playlist"]).arg(&videos);
        if let Ok(out) = ffmpeg::run(cmd, cancel).await
            && let Ok(tab) = parse_found(&String::from_utf8_lossy(&out.stdout), false)
        {
            found.entries = tab.entries;
        }
    }
    if found.kind == Kind::Video && found.audio.is_empty() {
        let mut cmd = yt.command();
        cmd.args(["-J", "--no-playlist"]).arg(&url);
        if let Ok(out) = ffmpeg::run(cmd, cancel).await
            && let Ok(full) = parse_found(&String::from_utf8_lossy(&out.stdout), false)
        {
            found.audio = full.audio;
            found.songs = full.songs;
        }
    }
    Ok(found)
}

// -------------------------------------------------------- qualities ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// AAC as YouTube has it (~128 kbps); iTunes takes it unchanged.
    Aac,
    /// The best stream (usually Opus ~130–160 kbps); converted when added.
    Best,
}

impl Choice {
    pub fn format(self) -> &'static str {
        match self {
            Choice::Aac => "140/bestaudio[ext=m4a]/bestaudio",
            Choice::Best => "251/bestaudio[acodec=opus]/bestaudio",
        }
    }
}

/// The offer for a single video, from its actual streams: (choice, kbps).
pub fn offers(audio: &[AudioStream]) -> Vec<(Choice, Option<f64>)> {
    let aac = audio.iter().filter(|a| a.codec.starts_with("mp4a")).filter_map(|a| a.kbps).fold(None, max);
    let opus = audio.iter().filter(|a| a.codec == "opus").filter_map(|a| a.kbps).fold(None, max);
    let mut out = Vec::new();
    if audio.is_empty() || aac.is_some() {
        out.push((Choice::Aac, aac));
    }
    if audio.is_empty() || opus.is_some() {
        out.push((Choice::Best, opus));
    }
    if out.is_empty() {
        out.push((Choice::Best, None));
    }
    out
}

fn max(acc: Option<f64>, x: f64) -> Option<f64> {
    Some(acc.map_or(x, |a| a.max(x)))
}

// ----------------------------------------------------------- tagging ----

#[derive(Deserialize, Default)]
pub struct Info {
    pub id: Option<String>,
    pub title: Option<String>,
    pub track: Option<String>,
    pub artist: Option<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub creators: Vec<String>,
    pub album: Option<String>,
    pub release_year: Option<u32>,
    pub upload_date: Option<String>,
    pub channel: Option<String>,
    pub uploader: Option<String>,
    pub playlist_index: Option<u32>,
    pub duration: Option<f64>,
    pub chapters: Option<Vec<RawChapter>>,
}

/// Words in brackets that are about the video, not the song.
const NOISE: [&str; 19] = [
    "official",
    "video",
    "audio",
    "lyric",
    "lyrics",
    "hd",
    "hq",
    "4k",
    "1080p",
    "visualizer",
    "visualiser",
    "mv",
    "m/v",
    "clip",
    "full song",
    "full album",
    "full ep",
    "high quality",
    "free download",
];

/// "Artist - Song (Official Video) [HD]" → (Some("Artist"), "Song").
pub fn split_title(title: &str) -> (Option<String>, String) {
    let s = clean_title(title);
    for sep in SEPARATORS {
        if let Some((a, t)) = s.split_once(sep)
            && !a.trim().is_empty()
            && !t.trim().is_empty()
        {
            return (Some(a.trim().to_owned()), t.trim().trim_matches('"').to_owned());
        }
    }
    // Old uploads: `Artist "Song"`.
    if let Some((a, rest)) = s.split_once('"')
        && let Some((t, after)) = rest.split_once('"')
        && !a.trim().is_empty()
        && !t.trim().is_empty()
    {
        let title = format!("{} {}", t.trim(), after.trim());
        return (Some(a.trim().to_owned()), title.trim().to_owned());
    }
    (None, s.trim_matches('"').to_owned())
}

/// The video title without bracketed or "| …" notes about the video itself.
fn clean_title(title: &str) -> String {
    let mut out = String::new();
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        let close = match c {
            '(' => ')',
            '[' => ']',
            _ => {
                out.push(c);
                continue;
            }
        };
        let mut inner = String::new();
        for d in chars.by_ref() {
            if d == close {
                break;
            }
            inner.push(d);
        }
        let lower = inner.to_lowercase();
        if !NOISE
            .iter()
            .any(|w| lower.split(|ch: char| !ch.is_alphanumeric() && ch != '/').any(|x| x == *w) || lower == *w)
        {
            out.push(c);
            out.push_str(&inner);
            out.push(close);
        }
    }
    // "… | Official Video" style suffixes.
    let mut s = out.trim().to_owned();
    if let Some((head, tail)) = s.rsplit_once(" | ")
        && NOISE.iter().any(|w| tail.to_lowercase().contains(w))
    {
        s = head.trim().to_owned();
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

const SEPARATORS: [&str; 5] = [" - ", " – ", " — ", " -- ", " ~ "];

/// The song title from a video title when the artist is already known: only
/// that artist is removed from the front ("Artist - Song"), so a title like
/// "Song - Remastered 2011" stays whole.
fn title_with_known_artist(raw: &str, artist: &str) -> String {
    let cleaned_whole = clean_title(raw);
    let lower = cleaned_whole.to_lowercase();
    let a = artist.to_lowercase();
    for sep in SEPARATORS {
        let prefix = format!("{a}{sep}");
        if lower.starts_with(&prefix) {
            return cleaned_whole[prefix.len()..].trim().trim_matches('"').to_owned();
        }
    }
    if let Some(rest) = lower.strip_prefix(&a)
        && rest.trim_start().starts_with('"')
    {
        return cleaned_whole[a.len()..].trim().trim_matches('"').to_owned();
    }
    cleaned_whole.trim_matches('"').to_owned()
}

/// Shorter videos with chapters are a song with sections, not an album.
const ALBUM_VIDEO_MIN_SECS: f64 = 10.0 * 60.0;
/// Chapters shorter than this on average are parts of songs, not songs.
const SONG_MIN_AVERAGE_SECS: f64 = 90.0;

/// The songs in a full-album video, from its chapters: (start, title). Empty
/// when the chapters don't look like songs.
pub fn album_songs(chapters: &[RawChapter], duration: f64, artist: Option<&str>) -> Vec<(f64, String)> {
    let mut list: Vec<&RawChapter> = chapters.iter().collect();
    // yt-dlp fills a gap before the first chapter with an untitled one.
    if list.len() > 1
        && list[0].title.as_deref().is_none_or(|t| t.starts_with("<Untitled"))
        && list[1].start_time < 30.0
    {
        list.remove(0);
    }
    if list.len() < 2 || duration < ALBUM_VIDEO_MIN_SECS || duration / (list.len() as f64) < SONG_MIN_AVERAGE_SECS {
        return vec![];
    }
    let raw = |c: &RawChapter| c.title.as_deref().unwrap_or_default().trim().to_owned();
    // "1. One", "02 - Two": numbers are only removed when they count the songs,
    // so "99 Luftballons" keeps its name.
    let unnumbered: Option<Vec<String>> =
        list.iter().enumerate().map(|(i, c)| without_number(&raw(c), i as u32 + 1)).collect();
    let titles = unnumbered.unwrap_or_else(|| list.iter().map(|c| raw(c)).collect());
    list.iter()
        .zip(titles)
        .enumerate()
        .map(|(i, (c, title))| {
            let title = match artist {
                Some(a) => title_with_known_artist(&title, a),
                None => title,
            };
            let title =
                if title.is_empty() || title.starts_with("<Untitled") { format!("Track {}", i + 1) } else { title };
            (if i == 0 { 0.0 } else { c.start_time }, title)
        })
        .collect()
}

/// "02. Two" → "Two" if the number is `n`.
fn without_number(title: &str, n: u32) -> Option<String> {
    let digits = title.chars().take_while(char::is_ascii_digit).count();
    if title[..digits].parse() != Ok(n) {
        return None;
    }
    let rest = title[digits..].trim_start_matches(|c: char| c.is_whitespace() || ".):-–—".contains(c));
    (!rest.is_empty() && rest.len() < title.len() - digits).then(|| rest.to_owned())
}

/// Tags for one download. `album` is set for albums and playlists.
pub fn tags_from_info(info: &Info, found: &Found, index: Option<u32>, total: Option<u32>) -> TagSet {
    let raw_title = info.title.as_deref().unwrap_or_default();
    let raw_channel = info.channel.clone().or(info.uploader.clone());
    let channel = raw_channel.as_deref().map(clean_channel);
    // The artist YouTube itself knows: music metadata, or an auto-generated
    // "Artist - Topic" channel. Only then is the title trusted as just the song.
    let known = if !info.artists.is_empty() {
        Some(info.artists.join(", "))
    } else {
        info.artist.clone().or_else(|| raw_channel.as_deref().filter(|c| c.ends_with(" - Topic")).map(clean_channel))
    };
    let (artist, title) = match &known {
        Some(a) => (Some(a.clone()), title_with_known_artist(raw_title, a)),
        None => {
            let (from_title, title) = split_title(raw_title);
            (from_title.or_else(|| info.creators.first().cloned()).or(channel.clone()), title)
        }
    };
    let song = info.track.clone().unwrap_or(title);
    // Release year if YouTube knows it, else a year in the title ("Song (1972)").
    // Never the upload date: old music is uploaded decades later.
    let year = info.release_year.or_else(|| info.title.as_deref().and_then(tags::parse_year));
    let mut t = TagSet { title: Some(song.clone()), artist: artist.clone(), year, ..Default::default() };
    match found.kind {
        Kind::Album => {
            t.album = info.album.clone().or(Some(found.title.clone()));
            t.album_artist = found.channel.clone().or(artist);
            t.track = index.or(info.playlist_index);
            t.track_total = total;
        }
        Kind::Playlist => {
            // A playlist mixes artists: one compilation, named after the playlist.
            t.album = Some(found.title.clone());
            t.album_artist = Some("Various Artists".into());
            t.compilation = true;
            t.track = index.or(info.playlist_index);
            t.track_total = total;
        }
        _ => {
            // A single song: its own album, as iTunes does for singles.
            t.album = info.album.clone().or(Some(format!("{song} - Single")));
            t.album_artist = artist;
            if info.album.is_none() {
                t.track = Some(1);
                t.track_total = Some(1);
            }
        }
    }
    t
}

/// A full-album video is an album of its own, also inside a playlist.
fn album_video_tags(t: TagSet) -> TagSet {
    TagSet {
        album: t.title.clone(),
        album_artist: t.artist.clone(),
        title: t.title,
        artist: t.artist,
        year: t.year,
        ..Default::default()
    }
}

/// Video thumbnails are 16:9 with the picture in the middle: take the centre square.
pub fn square_cover(bytes: &[u8]) -> Result<Cover> {
    let img = image::load_from_memory(bytes).map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let square = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let mut png = Vec::new();
    square
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
    Cover::prepare(&png)
}

// ---------------------------------------------------------- download ----

/// One song to download.
pub struct Request<'a> {
    pub entry: &'a Entry,
    pub found: &'a Found,
    pub choice: Choice,
    /// Position in the album/playlist and its size.
    pub index: Option<u32>,
    pub total: Option<u32>,
    pub dir: &'a Path,
}

/// Downloads one video's audio into `req.dir`, tags it and returns the file.
/// The result is a proper .m4a (AAC) or .opus (Ogg Opus) file; nothing
/// half-finished is ever left in the folder.
pub async fn download(
    yt: &YtTools,
    ffmpeg_tools: &Tools,
    req: &Request<'_>,
    cancel: &CancellationToken,
    mut progress: impl FnMut(f64),
) -> Result<(PathBuf, Option<Cover>)> {
    let Request { entry, found, choice, index, total, dir } = *req;
    std::fs::create_dir_all(dir).map_err(yt_err)?;
    let work = tempfile::Builder::new().prefix(".tunedrop-yt-").tempdir_in(dir).map_err(yt_err)?;
    let mut cmd = yt.command();
    cmd.args(["-f", choice.format(), "--no-playlist", "--write-info-json", "--write-thumbnail", "--no-mtime"]);
    cmd.args(["--newline", "--progress-template", "download:TDPROGRESS %(progress._percent_str)s"]);
    cmd.arg("-o").arg(work.path().join("%(id)s.%(ext)s"));
    cmd.arg(&entry.url);
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(yt_err)?;
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        let mut e = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut e).await;
        String::from_utf8_lossy(&e).into_owned()
    });
    let mut lines = BufReader::new(stdout).lines();
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    if let Some(p) = l.split("TDPROGRESS").nth(1).and_then(|v| v.trim().trim_end_matches('%').trim().parse::<f64>().ok()) {
                        progress((p / 100.0).clamp(0.0, 1.0));
                    }
                }
                _ => break,
            },
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(CoreError::cancelled());
            }
        }
    }
    let status = child.wait().await.map_err(yt_err)?;
    let stderr = err_task.await.unwrap_or_default();
    if !status.success() {
        let last = stderr.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("").to_owned();
        return Err(yt_err(format!("yt-dlp: {last}")));
    }

    // What came down: the audio, its info and the thumbnail.
    let mut media = None;
    let mut info = Info::default();
    let mut thumb = None;
    for e in std::fs::read_dir(work.path()).map_err(yt_err)?.flatten() {
        let p = e.path();
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if name.ends_with(".info.json") {
            info = serde_json::from_slice(&std::fs::read(&p).map_err(yt_err)?).unwrap_or_default();
        } else if [".webp", ".jpg", ".jpeg", ".png"].iter().any(|x| name.ends_with(x)) {
            thumb = Some(p);
        } else if !name.ends_with(".part") && !name.ends_with(".ytdl") {
            media = Some(p);
        }
    }
    let media = media.ok_or_else(|| yt_err("nothing was downloaded"))?;

    // Rewrap into a container iTunes / lofty handle well (no re-encoding).
    let codec_is_aac = media.extension().is_some_and(|e| e == "m4a" || e == "mp4");
    let (ext, fmt) = if codec_is_aac { ("m4a", "ipod") } else { ("opus", "ogg") };
    let fixed = work.path().join(format!("out.{ext}"));
    let mut cmd = ffmpeg_tools.ffmpeg_cmd();
    cmd.args(["-v", "error", "-i"]).arg(&media);
    cmd.args(["-map", "0:a:0", "-c", "copy", "-map_metadata", "-1", "-f", fmt]);
    if codec_is_aac {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.arg(&fixed);
    ffmpeg::run(cmd, cancel).await?;

    let mut tags = tags_from_info(&info, found, index, total);
    let songs = album_songs(
        info.chapters.as_deref().unwrap_or_default(),
        info.duration.or(entry.duration).unwrap_or(0.0),
        tags.artist.as_deref(),
    );
    if !songs.is_empty() {
        tags = album_video_tags(tags);
    }
    let cover = thumb.and_then(|t| std::fs::read(t).ok()).and_then(|b| square_cover(&b).ok());
    if codec_is_aac {
        tags::write(&fixed, crate::profile::OutputFormat::Aac, &tags, cover.as_ref())?;
    } else {
        tags::write_vorbis(&fixed, &tags, cover.as_ref())?;
    }

    // Final name; never overwrite.
    let stem = match (tags.track, found.kind) {
        (Some(n), Kind::Album | Kind::Playlist) => {
            format!("{n:02} {}", tags.title.clone().unwrap_or_default())
        }
        _ => format!("{} - {}", tags.artist.clone().unwrap_or_default(), tags.title.clone().unwrap_or_default()),
    };
    let base = dir.join(format!("{}.{ext}", sanitize_component(&stem, 120)));
    let mut final_path = base.clone();
    let mut n = 2;
    while final_path.exists() {
        final_path = crate::paths::numbered_variant(&base, n);
        n += 1;
    }
    crate::staging::move_into_place(&fixed, &final_path).map_err(yt_err)?;
    if !songs.is_empty() {
        // A cue sheet next to the file: found now and whenever the file is added again.
        let name = final_path.file_name().unwrap_or_default().to_string_lossy();
        if let Err(e) = std::fs::write(final_path.with_extension("cue"), crate::cue::from_chapters(&name, &songs)) {
            tracing::warn!("cue sheet for {name}: {e}");
        }
    }
    Ok((final_path, cover))
}

// ------------------------------------------------------------ listen ----

const LISTEN_SECS: f64 = 30.0;
/// Enough of the stream for the clip at up to about 160 kbps.
const LISTEN_BYTES: usize = 900_000;

#[derive(Deserialize)]
struct StreamInfo {
    url: String,
    #[serde(default)]
    http_headers: std::collections::BTreeMap<String, String>,
    duration: Option<f64>,
}

/// The audio address must be YouTube's own: nothing else is ever fetched.
fn is_youtube_stream(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some_and(|h| h.ends_with(".googlevideo.com") || h.ends_with(".youtube.com"))
    })
}

/// Half a minute of a song as an MP3, without downloading all of it.
pub async fn listen(yt: &YtTools, ffmpeg_tools: &Tools, entry: &Entry, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let mut cmd = yt.command();
    cmd.args(["-j", "--no-playlist", "-f", Choice::Aac.format()]).arg(&entry.url);
    let out = ffmpeg::run(cmd, cancel).await.map_err(|e| if e.is_cancelled() { e } else { yt_err(e.detail) })?;
    let info: StreamInfo = serde_json::from_slice(&out.stdout).map_err(yt_err)?;
    if !is_youtube_stream(&info.url) {
        return Err(yt_err("unexpected audio address"));
    }
    let start = tokio::select! {
        r = fetch_start(&info, LISTEN_BYTES) => r?,
        _ = cancel.cancelled() => return Err(CoreError::cancelled()),
    };
    let dir = tempfile::tempdir().map_err(yt_err)?;
    let file = dir.path().join("start");
    std::fs::write(&file, start).map_err(yt_err)?;
    // Skip a slow intro when the song is long enough.
    let from = if info.duration.or(entry.duration).unwrap_or(0.0) >= 90.0 { 10.0 } else { 0.0 };
    let clip = crate::split::clip(ffmpeg_tools, &file, from, LISTEN_SECS, cancel).await?;
    if clip.is_empty() { Err(yt_err("nothing to play")) } else { Ok(clip) }
}

/// The first `limit` bytes of a stream.
async fn fetch_start(info: &StreamInfo, limit: usize) -> Result<Vec<u8>> {
    let _ = rustls_provider();
    let http = reqwest::Client::builder().timeout(Duration::from_secs(30)).build().map_err(yt_err)?;
    let mut req = http.get(&info.url);
    for (k, v) in &info.http_headers {
        req = req.header(k, v);
    }
    let mut resp = req
        .header("Range", format!("bytes=0-{}", limit - 1))
        .send()
        .await
        .map_err(yt_err)?
        .error_for_status()
        .map_err(yt_err)?;
    let mut data = Vec::new();
    while data.len() < limit {
        match resp.chunk().await.map_err(yt_err)? {
            Some(c) => data.extend_from_slice(&c),
            None => break,
        }
    }
    Ok(data)
}

/// The folder for a download: `<root>/<Artist - Title>` for songs and
/// albums, `<root>/<Playlist>` for playlists.
pub fn folder_for(root: &Path, found: &Found, entry: &Entry) -> PathBuf {
    let name = match found.kind {
        Kind::Album => match &found.channel {
            Some(c) => format!("{c} - {}", found.title),
            None => found.title.clone(),
        },
        Kind::Playlist => found.title.clone(),
        _ => {
            let (artist, title) = split_title(&entry.title);
            match artist.or(entry.channel.clone()) {
                Some(a) => format!("{a} - {title}"),
                None => title,
            }
        }
    };
    root.join(sanitize_component(&name, 100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_from_both_formats() {
        let gnu = "aaaa\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  yt-dlp.exe\n\
                   fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210  yt-dlp_linux\n";
        assert_eq!(
            find_sha256(gnu, "yt-dlp_linux").unwrap(),
            "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"
        );
        let ps = "\nAlgorithm : SHA256\nHash      : CBA84B26E0DF5AE7F74FC66B86A95B866872A86292EBD84FA1E959927EDD93BF\nPath      : C:\\a\\deno.zip\n";
        assert_eq!(
            find_sha256(ps, "deno.zip").unwrap(),
            "cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf"
        );
        assert!(find_sha256("nothing here", "x").is_none());
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn links_and_searches() {
        assert_eq!(target("https://youtu.be/abc"), ("https://youtu.be/abc".into(), false));
        assert_eq!(target("www.youtube.com/watch?v=x"), ("https://www.youtube.com/watch?v=x".into(), false));
        assert_eq!(target("  rare finnish jazz 1972 "), ("ytsearch30:rare finnish jazz 1972".into(), true));
    }

    #[test]
    fn recognises_videos_albums_playlists_channels_and_searches() {
        let video = r#"{"_type":"video","id":"v1","title":"Band - Song (Official Video)","channel":"Band","duration":200,
            "webpage_url":"https://www.youtube.com/watch?v=v1",
            "formats":[{"format_id":"140","acodec":"mp4a.40.2","vcodec":"none","abr":129.5},
                       {"format_id":"251","acodec":"opus","vcodec":"none","abr":141.2},
                       {"format_id":"18","acodec":"mp4a.40.2","vcodec":"avc1","abr":96}]}"#;
        let f = parse_found(video, false).unwrap();
        assert_eq!(f.kind, Kind::Video);
        assert_eq!(f.entries.len(), 1);
        assert_eq!(f.audio.len(), 2, "video+audio formats are ignored");
        assert_eq!(offers(&f.audio), vec![(Choice::Aac, Some(129.5)), (Choice::Best, Some(141.2))]);

        let album = r#"{"_type":"playlist","id":"OLAK5uy_abc","title":"Lost Tapes","channel":"Obscure Band - Topic",
            "entries":[{"_type":"url","ie_key":"Youtube","id":"a","title":"One","duration":180},
                       {"_type":"url","ie_key":"Youtube","id":"b","title":"Two","duration":200}]}"#;
        let f = parse_found(album, false).unwrap();
        assert_eq!((f.kind, f.channel.as_deref(), f.entries.len()), (Kind::Album, Some("Obscure Band"), 2));
        assert_eq!(f.entries[0].url, "https://www.youtube.com/watch?v=a");

        let channel = r#"{"_type":"playlist","id":"UCxyz","title":"Some Label - Videos","webpage_url":"https://www.youtube.com/@label/videos",
            "entries":[{"_type":"url","ie_key":"Youtube","id":"c","title":"Track"},
                       {"_type":"url","ie_key":"YoutubeTab","id":"PLnested","title":"A playlist"}]}"#;
        let f = parse_found(channel, false).unwrap();
        assert_eq!((f.kind, f.title.as_str(), f.entries.len()), (Kind::Channel, "Some Label", 1));

        let playlist = r#"{"_type":"playlist","id":"PLabc","title":"Rare 70s funk","entries":[]}"#;
        assert_eq!(parse_found(playlist, false).unwrap().kind, Kind::Playlist);

        let search = r#"{"_type":"playlist","id":"rare funk","title":"rare funk",
            "entries":[{"_type":"url","ie_key":"Youtube","id":"d","title":"X","channel":"Y"}]}"#;
        let f = parse_found(search, true).unwrap();
        assert_eq!((f.kind, f.entries.len()), (Kind::Search, 1));
    }

    #[test]
    fn offers_without_stream_info_show_both() {
        assert_eq!(offers(&[]), vec![(Choice::Aac, None), (Choice::Best, None)]);
        let only_opus = [AudioStream { format_id: "251".into(), codec: "opus".into(), kbps: Some(150.0) }];
        assert_eq!(offers(&only_opus), vec![(Choice::Best, Some(150.0))]);
    }

    #[test]
    fn titles_never_carry_the_artist() {
        let i = |title: &str, channel: &str, artist: Option<&str>, track: Option<&str>| Info {
            title: Some(title.into()),
            channel: Some(channel.into()),
            artist: artist.map(Into::into),
            track: track.map(Into::into),
            ..Default::default()
        };
        let cases: Vec<(Info, &str, &str)> = vec![
            // Uploads by anyone: "Artist - Song".
            (
                i("Kalle Ruuskanen - Iltalaulu (1972) [HQ]", "vinylrips", None, None),
                "Kalle Ruuskanen",
                "Iltalaulu (1972)",
            ),
            (i("Kalle Ruuskanen – Iltalaulu", "vinylrips", None, None), "Kalle Ruuskanen", "Iltalaulu"),
            (i("Kalle Ruuskanen ~ Iltalaulu", "vinylrips", None, None), "Kalle Ruuskanen", "Iltalaulu"),
            (i("Kalle Ruuskanen \"Iltalaulu\" 1972", "vinylrips", None, None), "Kalle Ruuskanen", "Iltalaulu 1972"),
            // YouTube Music auto-uploads: plain song title, "Artist - Topic" channel.
            (i("Iltalaulu", "Kalle Ruuskanen - Topic", None, None), "Kalle Ruuskanen", "Iltalaulu"),
            (
                i("Iltalaulu - Remastered 2011", "Kalle Ruuskanen - Topic", None, None),
                "Kalle Ruuskanen",
                "Iltalaulu - Remastered 2011",
            ),
            // Music metadata present: the track field wins.
            (
                i("Kalle Ruuskanen - Iltalaulu (Official Audio)", "Label", Some("Kalle Ruuskanen"), Some("Iltalaulu")),
                "Kalle Ruuskanen",
                "Iltalaulu",
            ),
            // Artist known, title still starts with it.
            (
                i("Kalle Ruuskanen - Iltalaulu (Official Video)", "Label", Some("Kalle Ruuskanen"), None),
                "Kalle Ruuskanen",
                "Iltalaulu",
            ),
            (i("KALLE RUUSKANEN - Iltalaulu", "x", Some("Kalle Ruuskanen"), None), "Kalle Ruuskanen", "Iltalaulu"),
            // Artist known, title is only the song, with a dash inside.
            (i("Iltalaulu - Live", "Label", Some("Kalle Ruuskanen"), None), "Kalle Ruuskanen", "Iltalaulu - Live"),
            // Nothing to go on: the channel is the artist, the title stays whole.
            (i("Iltalaulu", "Kalle Ruuskanen", None, None), "Kalle Ruuskanen", "Iltalaulu"),
        ];
        let f = found(Kind::Search);
        for (info, artist, title) in cases {
            let t = tags_from_info(&info, &f, None, None);
            assert_eq!(
                (t.artist.as_deref(), t.title.as_deref()),
                (Some(artist), Some(title)),
                "for {:?} / {:?}",
                info.title,
                info.channel
            );
            assert!(!t.title.unwrap().to_lowercase().starts_with("kalle"), "artist in title");
        }
    }

    #[test]
    fn video_titles_become_song_titles() {
        assert_eq!(split_title("Band - Song (Official Video) [HD]"), (Some("Band".into()), "Song".into()));
        assert_eq!(
            split_title("Band – Song (Live at Roskilde 1979)"),
            (Some("Band".into()), "Song (Live at Roskilde 1979)".into())
        );
        assert_eq!(split_title("Song | Official Music Video"), (None, "Song".into()));
        assert_eq!(split_title("\"Song\" (Lyrics)"), (None, "Song".into()));
        assert_eq!(split_title("Song (Remastered 2009)"), (None, "Song (Remastered 2009)".into()));
    }

    fn found(kind: Kind) -> Found {
        Found {
            kind,
            title: "Lost Tapes".into(),
            channel: Some("Obscure Band".into()),
            thumbnail: None,
            entries: vec![],
            audio: vec![],
            songs: 0,
        }
    }

    fn chapters(list: &[(f64, &str)]) -> Vec<RawChapter> {
        list.iter().map(|(s, t)| RawChapter { start_time: *s, title: Some((*t).into()) }).collect()
    }

    #[test]
    fn full_album_videos_become_songs() {
        let c = chapters(&[(0.0, "1. Iltalaulu"), (200.0, "02 - Obscure Band - Satama"), (420.0, "3) 99 yötä")]);
        let titles = |v: Vec<(f64, String)>| v.into_iter().map(|(_, t)| t).collect::<Vec<_>>();
        let songs = album_songs(&c, 700.0, Some("Obscure Band"));
        assert_eq!(songs[1].0, 200.0);
        assert_eq!(titles(songs), ["Iltalaulu", "Satama", "99 yötä"]);
        // A number that isn't the track number belongs to the title.
        let c = chapters(&[(0.0, "99 Luftballons"), (300.0, "1979")]);
        assert_eq!(titles(album_songs(&c, 700.0, None)), ["99 Luftballons", "1979"]);
        // The gap before the first chapter isn't a song.
        let c = chapters(&[(0.0, "<Untitled Chapter 1>"), (4.0, "One"), (400.0, "Two")]);
        assert_eq!(album_songs(&c, 800.0, None), [(0.0, "One".to_owned()), (400.0, "Two".to_owned())]);
    }

    #[test]
    fn chapters_that_are_not_songs_are_ignored() {
        let c = chapters(&[(0.0, "Intro"), (30.0, "Verse"), (60.0, "Chorus")]);
        assert!(album_songs(&c, 240.0, None).is_empty(), "sections of one song");
        let many: Vec<(f64, &str)> = (0..30).map(|i| (i as f64 * 25.0, "Tip")).collect();
        assert!(album_songs(&chapters(&many), 750.0, None).is_empty(), "too short to be songs");
        assert!(album_songs(&chapters(&[(0.0, "All")]), 3000.0, None).is_empty());
    }

    #[test]
    fn a_video_with_chapters_says_how_many_songs() {
        let json = r#"{"_type":"video","id":"v","title":"Band - Tapes (Full Album)","duration":1200,
            "chapters":[{"start_time":0,"end_time":600,"title":"A"},{"start_time":600,"end_time":1200,"title":"B"}]}"#;
        assert_eq!(parse_found(json, false).unwrap().songs, 2);
        let none = r#"{"_type":"video","id":"v","title":"Song","duration":1200,"chapters":null}"#;
        assert_eq!(parse_found(none, false).unwrap().songs, 0);
        assert_eq!(split_title("Band - Tapes (Full Album)"), (Some("Band".into()), "Tapes".into()));
    }

    #[test]
    fn only_youtube_audio_is_fetched_for_listening() {
        assert!(is_youtube_stream("https://rr3---sn-abc.googlevideo.com/videoplayback?x=1"));
        assert!(!is_youtube_stream("http://rr3---sn-abc.googlevideo.com/videoplayback"));
        assert!(!is_youtube_stream("https://googlevideo.com.example.org/x"));
        assert!(!is_youtube_stream("file:///etc/passwd"));
    }

    #[test]
    fn tags_from_youtube_music_info() {
        let info = Info {
            title: Some("One".into()),
            track: Some("One".into()),
            artists: vec!["Obscure Band".into()],
            album: Some("Lost Tapes".into()),
            release_year: Some(1974),
            ..Default::default()
        };
        let t = tags_from_info(&info, &found(Kind::Album), Some(1), Some(9));
        assert_eq!(
            (t.title.as_deref(), t.artist.as_deref(), t.album.as_deref()),
            (Some("One"), Some("Obscure Band"), Some("Lost Tapes"))
        );
        assert_eq!(
            (t.track, t.track_total, t.year, t.album_artist.as_deref()),
            (Some(1), Some(9), Some(1974), Some("Obscure Band"))
        );
    }

    #[test]
    fn tags_from_an_ordinary_upload() {
        let info = Info {
            title: Some("Kalle Ruuskanen - Iltalaulu (1972) [HQ]".into()),
            channel: Some("vinylrips".into()),
            upload_date: Some("20130512".into()),
            ..Default::default()
        };
        let t = tags_from_info(&info, &found(Kind::Video), None, None);
        assert_eq!(t.artist.as_deref(), Some("Kalle Ruuskanen"));
        assert_eq!(t.title.as_deref(), Some("Iltalaulu (1972)"));
        assert_eq!(t.album.as_deref(), Some("Iltalaulu (1972) - Single"));
        assert_eq!((t.track, t.year), (Some(1), Some(1972)), "year from the title, not the 2013 upload");
        // No "Artist - " in the title: the channel is the artist.
        let info = Info {
            title: Some("Iltalaulu".into()),
            channel: Some("Kalle Ruuskanen - Topic".into()),
            ..Default::default()
        };
        assert_eq!(tags_from_info(&info, &found(Kind::Search), None, None).artist.as_deref(), Some("Kalle Ruuskanen"));
    }

    #[test]
    fn playlists_become_compilations() {
        let info = Info { title: Some("A - B".into()), ..Default::default() };
        let t = tags_from_info(&info, &found(Kind::Playlist), Some(3), Some(20));
        assert!(t.compilation);
        assert_eq!(
            (t.album.as_deref(), t.album_artist.as_deref(), t.track),
            (Some("Lost Tapes"), Some("Various Artists"), Some(3))
        );
    }

    #[test]
    fn thumbnails_become_square_covers() {
        let img = image::RgbImage::from_fn(1280, 720, |x, _| {
            if (280..1000).contains(&x) { image::Rgb([200, 0, 0]) } else { image::Rgb([0, 0, 0]) }
        });
        let mut webp = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let c = square_cover(&webp).unwrap();
        assert_eq!((c.width, c.height), (720, 720));
        let decoded = image::load_from_memory(&c.jpeg).unwrap().to_rgb8();
        assert!(decoded.get_pixel(5, 360)[0] > 150, "black side bars cropped away");
    }

    #[test]
    fn folders() {
        let e = Entry {
            id: "x".into(),
            url: String::new(),
            title: "Band - Song (Official Video)".into(),
            duration: None,
            channel: Some("Ch".into()),
        };
        assert_eq!(folder_for(Path::new("/m"), &found(Kind::Search), &e), PathBuf::from("/m/Band - Song"));
        assert_eq!(folder_for(Path::new("/m"), &found(Kind::Album), &e), PathBuf::from("/m/Obscure Band - Lost Tapes"));
        assert_eq!(folder_for(Path::new("/m"), &found(Kind::Playlist), &e), PathBuf::from("/m/Lost Tapes"));
    }
}
