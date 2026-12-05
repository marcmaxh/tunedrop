//! MusicBrainz and Cover Art Archive lookups.
//!
//! MusicBrainz rules followed here: a User-Agent naming the app, its version
//! and a contact URL, and at most one request per second (spaced 1.1 s).
//! Results are only ever suggestions; nothing is applied automatically.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::error::{CoreError, Result};
use crate::tags::TagSet;

const MB: &str = "https://musicbrainz.org/ws/2";
const CAA: &str = "https://coverartarchive.org";
const SPACING: Duration = Duration::from_millis(1100);
const VARIOUS_ARTISTS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";
/// How many search results get a detailed lookup (one request each).
const DETAILED: usize = 4;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    last: Arc<Mutex<Option<Instant>>>,
    base: String,
}

fn offline(e: impl std::fmt::Display) -> CoreError {
    CoreError::new("error.lookup_failed", e.to_string())
}

impl Client {
    pub fn new() -> Result<Client> {
        Self::with_base(MB)
    }

    pub fn with_base(base: &str) -> Result<Client> {
        // Same TLS provider as Tauri's updater (ring); harmless if already
        // installed. Deprecated only in favour of aws-lc, which needs extra
        // build tools on Windows.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(offline)?;
        Ok(Client { http, last: Arc::new(Mutex::new(None)), base: base.trim_end_matches('/').to_owned() })
    }

    /// One MusicBrainz request, never closer than 1.1 s to the previous one.
    /// "Busy" answers (503) are retried a few times with growing pauses.
    async fn get<T: for<'de> Deserialize<'de>>(&self, path_and_query: &str) -> Result<T> {
        const BACKOFF: [u64; 4] = [2, 4, 8, 0];
        for pause in BACKOFF {
            {
                let mut last = self.last.lock().await;
                if let Some(t) = *last {
                    let wait = SPACING.saturating_sub(t.elapsed());
                    tokio::time::sleep(wait).await;
                }
                *last = Some(Instant::now());
            }
            let url = format!("{}{}", self.base, path_and_query);
            let resp = self.http.get(&url).header("Accept", "application/json").send().await.map_err(offline)?;
            if resp.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE && pause > 0 {
                tracing::info!("MusicBrainz busy, retrying in {pause}s");
                tokio::time::sleep(Duration::from_secs(pause)).await;
                continue;
            }
            let resp = resp.error_for_status().map_err(offline)?;
            return resp.json::<T>().await.map_err(offline);
        }
        Err(offline("MusicBrainz is busy"))
    }

    /// Searches for the album and returns editions, best match first.
    pub async fn find(&self, q: &AlbumQuery) -> Result<Vec<Candidate>> {
        let mut hits: Vec<SearchRelease> = match q.lucene() {
            Some(query) => {
                let path = format!("/release?fmt=json&limit=15&query={}", urlencode(&query));
                let found: SearchResult = self.get(&path).await?;
                found.releases.into_iter().filter(|r| r.score >= 50).collect()
            }
            None => self.releases_from_songs(q).await?,
        };
        // Prefer editions with the right number of tracks before spending requests.
        hits.sort_by_key(|r| (r.track_count != q.durations.len() as u32, std::cmp::Reverse(r.score)));
        let mut out = Vec::new();
        for hit in hits.into_iter().take(DETAILED) {
            let path =
                format!("/release/{}?fmt=json&inc=recordings+artist-credits+release-groups+genres+labels", hit.id);
            match self.get::<Release>(&path).await {
                Ok(r) => out.push(Candidate::from_release(r, hit.score, q)),
                Err(e) => tracing::warn!("release {}: {}", hit.id, e.detail),
            }
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(out)
    }

    /// Releases that contain several of the songs, most shared first.
    async fn releases_from_songs(&self, q: &AlbumQuery) -> Result<Vec<SearchRelease>> {
        let queries = q.recording_queries();
        let mut counts: std::collections::HashMap<String, (u32, u32)> = Default::default();
        let mut last_err = None;
        let mut answered = 0;
        for query in &queries {
            let path = format!("/recording?fmt=json&limit=10&query={}", urlencode(query));
            // One busy answer shouldn't sink the lookup: use the songs that did answer.
            let found: RecordingSearch = match self.get(&path).await {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("song search: {}", e.detail);
                    last_err = Some(e);
                    continue;
                }
            };
            answered += 1;
            let mut seen = std::collections::HashSet::new();
            for rec in found.recordings.into_iter().filter(|r| r.score >= 70) {
                for rel in rec.releases {
                    if seen.insert(rel.id.clone()) {
                        let e = counts.entry(rel.id).or_insert((0, rel.track_count));
                        e.0 += 1;
                    }
                }
            }
        }
        if answered == 0
            && let Some(e) = last_err
        {
            return Err(e);
        }
        let n = answered.max(1) as u32;
        let mut hits: Vec<SearchRelease> = counts
            .into_iter()
            .map(|(id, (c, track_count))| SearchRelease { id, score: 100 * c / n, track_count })
            .collect();
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(15);
        Ok(hits)
    }

    /// Front cover from the Cover Art Archive (`size` 250, 500 or 1200), if any.
    pub async fn front_cover(&self, release_id: &str, size: u32) -> Result<Option<Vec<u8>>> {
        let url = format!("{CAA}/release/{release_id}/front-{size}");
        let resp = self.http.get(&url).send().await.map_err(offline)?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let resp = resp.error_for_status().map_err(offline)?;
        Ok(Some(resp.bytes().await.map_err(offline)?.to_vec()))
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Escapes Lucene's special characters for a quoted phrase.
fn phrase(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

// ---- what we know locally ----

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlbumQuery {
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Durations of the local tracks in album order, in seconds.
    pub durations: Vec<f64>,
    /// Song titles in album order, from tags or file names.
    #[serde(default)]
    pub titles: Vec<Option<String>>,
}

impl AlbumQuery {
    /// Builds a query from the tracks' tags, falling back to the folder name
    /// (e.g. "Miles Davis - Kind of Blue (1959) [FLAC]").
    /// `file_names` are the files' names without extension ("03 - So What").
    pub fn new(tags: &[&TagSet], durations: Vec<f64>, folder_name: &str, file_names: &[String]) -> AlbumQuery {
        let hints: Vec<FileHint> = file_names.iter().map(|n| parse_file_name(n)).collect();
        let common = |f: fn(&TagSet) -> Option<String>| tags.iter().find_map(|t| f(t));
        let mut artist = common(|t| t.album_artist.clone()).or_else(|| {
            let a = tags.first().and_then(|t| t.artist.clone())?;
            tags.iter().all(|t| t.artist.as_deref() == Some(a.as_str())).then_some(a)
        });
        let mut album = common(|t| t.album.clone());
        if album.is_none() || artist.is_none() {
            let (fa, fb) = parse_folder_name(folder_name);
            if album.is_none() {
                album = fb;
            }
            if artist.is_none() {
                artist = fa;
            }
        }
        // "Artist - Title" file names, when every file names the same artist.
        if artist.is_none()
            && let Some(a) = hints.first().and_then(|h| h.artist.clone())
            && hints.iter().all(|h| h.artist.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&a)))
        {
            artist = Some(a);
        }
        let titles = (0..durations.len())
            .map(|i| tags.get(i).and_then(|t| t.title.clone()).or_else(|| hints.get(i).and_then(|h| h.title.clone())))
            .collect();
        AlbumQuery { artist, album, durations, titles }
    }

    /// Without an album name: search a few songs by title instead.
    fn recording_queries(&self) -> Vec<String> {
        self.titles
            .iter()
            .flatten()
            .filter(|t| t.chars().filter(|c| c.is_alphabetic()).count() >= 3)
            .take(3)
            .map(|t| {
                let mut q = format!("recording:{}", phrase(t));
                if let Some(a) = self.artist.as_deref().filter(|a| !a.trim().is_empty()) {
                    q.push_str(&format!(" AND artist:{}", phrase(a)));
                }
                q
            })
            .collect()
    }

    fn lucene(&self) -> Option<String> {
        let album = self.album.as_deref().filter(|a| !a.trim().is_empty())?;
        let mut q = format!("release:{}", phrase(album));
        if let Some(a) = self.artist.as_deref().filter(|a| !a.trim().is_empty()) {
            q.push_str(&format!(" AND artist:{}", phrase(a)));
        }
        Some(q)
    }
}

/// What a file name says about a song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileHint {
    pub track: Option<u32>,
    pub artist: Option<String>,
    pub title: Option<String>,
}

/// "03 - So What", "1-03 So What", "03. Miles Davis - So What", "Miles_Davis-So_What".
pub fn parse_file_name(stem: &str) -> FileHint {
    let s = strip_technical(stem);
    let s = s.trim();
    // Leading track number, possibly "1-03" / "103" style.
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    let (track, rest) = if digits.chars().any(|c| c.is_ascii_digit()) && digits.len() <= 5 {
        let last = digits.rsplit('-').find(|p| !p.is_empty()).unwrap_or("");
        let n = last.parse::<u32>().ok().map(|n| if last.len() >= 3 { n % 100 } else { n }).filter(|&n| n > 0);
        (n, s[digits.len()..].trim_start_matches([' ', '.', '-', '_', ')']).trim())
    } else {
        (None, s)
    };
    let parts: Vec<&str> = rest.split(" - ").map(str::trim).filter(|p| !p.is_empty()).collect();
    let (artist, title) = match parts.as_slice() {
        [] => (None, None),
        [t] => (None, Some(t.to_string())),
        [a, t] => (Some(a.to_string()), Some(t.to_string())),
        [a, .., t] => (Some(a.to_string()), Some(t.to_string())),
    };
    let title = title.filter(|t| !t.chars().all(|c| c.is_ascii_digit() || c.is_whitespace()));
    FileHint { track, artist, title }
}

/// Lower case letters and digits only, for comparing titles.
fn normalize(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn titles_match(a: &str, b: &str) -> bool {
    a == b || (a.len() >= 6 && b.len() >= 6 && (a.contains(b) || b.contains(a)))
}

/// "Artist - Album", "Artist - 1999 - Album", "1999 - Album", with bracketed
/// technical notes ("[FLAC]", "(24-96)", "{WEB}") removed.
pub fn parse_folder_name(name: &str) -> (Option<String>, Option<String>) {
    let cleaned = strip_technical(name);
    let parts: Vec<&str> = cleaned.split(" - ").map(str::trim).filter(|p| !p.is_empty()).collect();
    let is_year = |s: &str| s.len() == 4 && s.chars().all(|c| c.is_ascii_digit());
    let (artist, album) = match parts.as_slice() {
        [] => (None, None),
        [one] => (None, Some(one.to_string())),
        [y, album] if is_year(y) => (None, Some(album.to_string())),
        [artist, y, album] if is_year(y) => (Some(artist.to_string()), Some(album.to_string())),
        [artist, rest @ ..] => (Some(artist.to_string()), Some(rest.join(" - "))),
    };
    let album = album.map(|a| {
        // Trailing "(1959)" / "1959" year.
        let a = a.trim();
        let stripped = a.trim_end_matches([')', ']']).trim_end();
        if stripped.len() >= 4 && stripped[stripped.len() - 4..].chars().all(|c| c.is_ascii_digit()) {
            let before = stripped[..stripped.len() - 4].trim_end_matches(['(', '[', ' ', '-']).trim();
            if !before.is_empty() {
                return before.to_owned();
            }
        }
        a.to_owned()
    });
    (artist, album)
}

fn strip_technical(name: &str) -> String {
    const WORDS: [&str; 16] = [
        "flac", "mp3", "wav", "dsd", "dsf", "alac", "aac", "bit", "khz", "web", "cd", "vinyl", "hi-res", "hires", "24",
        "16",
    ];
    let mut out = String::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let close = match c {
            '[' => ']',
            '(' => ')',
            '{' => '}',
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
        let technical = lower
            .split(|ch: char| !ch.is_alphanumeric() && ch != '-')
            .any(|w| WORDS.contains(&w) || w.ends_with("bit") || w.ends_with("khz"));
        if !technical {
            out.push(c);
            out.push_str(&inner);
            out.push(close);
        }
    }
    out.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- MusicBrainz JSON ----

#[derive(Deserialize)]
struct SearchResult {
    #[serde(default)]
    releases: Vec<SearchRelease>,
}

#[derive(Deserialize)]
struct RecordingSearch {
    #[serde(default)]
    recordings: Vec<RecordingHit>,
}

#[derive(Deserialize)]
struct RecordingHit {
    #[serde(default)]
    score: u32,
    #[serde(default)]
    releases: Vec<SearchRelease>,
}

#[derive(Deserialize)]
struct SearchRelease {
    id: String,
    #[serde(default)]
    score: u32,
    #[serde(rename = "track-count", default)]
    track_count: u32,
}

#[derive(Deserialize, Clone, Default)]
struct Credit {
    name: String,
    #[serde(default)]
    joinphrase: String,
    #[serde(default)]
    artist: Option<ArtistRef>,
}

#[derive(Deserialize, Clone, Default)]
struct ArtistRef {
    id: String,
}

fn credit_text(c: &[Credit]) -> Option<String> {
    let s: String = c.iter().map(|c| format!("{}{}", c.name, c.joinphrase)).collect();
    (!s.trim().is_empty()).then(|| s.trim().to_owned())
}

#[derive(Deserialize)]
struct Release {
    id: String,
    title: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<Credit>,
    #[serde(rename = "release-group", default)]
    release_group: Option<ReleaseGroup>,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(rename = "label-info", default)]
    label_info: Vec<LabelInfo>,
    #[serde(default)]
    media: Vec<Medium>,
}

#[derive(Deserialize, Default)]
struct ReleaseGroup {
    #[serde(rename = "first-release-date", default)]
    first_release_date: Option<String>,
    #[serde(default)]
    genres: Vec<Genre>,
}

#[derive(Deserialize, Clone)]
struct Genre {
    name: String,
    #[serde(default)]
    count: u32,
}

#[derive(Deserialize)]
struct LabelInfo {
    #[serde(default)]
    label: Option<Label>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Medium {
    #[serde(default)]
    position: Option<u32>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    tracks: Vec<MbTrack>,
}

#[derive(Deserialize)]
struct MbTrack {
    #[serde(default)]
    position: Option<u32>,
    title: String,
    #[serde(default)]
    length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<Credit>,
}

// ---- candidates ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelTrack {
    pub disc: u32,
    pub position: u32,
    pub title: String,
    pub artist: Option<String>,
    pub length_secs: Option<f64>,
    /// Tracks on this disc.
    pub disc_tracks: u32,
}

/// One edition of the album, with everything needed to suggest tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    /// Original release year (release group), else this edition's year.
    pub year: Option<u32>,
    /// This edition's date and country, to tell editions apart.
    pub edition_date: Option<String>,
    pub country: Option<String>,
    pub format: String,
    pub label: Option<String>,
    pub genre: Option<String>,
    pub compilation: bool,
    pub disc_count: u32,
    pub tracks: Vec<RelTrack>,
    /// 0–100: how well it fits the local files.
    pub score: f64,
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Candidate {
    fn from_release(r: Release, mb_score: u32, q: &AlbumQuery) -> Candidate {
        let artist = credit_text(&r.artist_credit);
        let compilation = r.artist_credit.iter().any(|c| c.artist.as_ref().is_some_and(|a| a.id == VARIOUS_ARTISTS));
        let rg = r.release_group.unwrap_or_default();
        let year = rg
            .first_release_date
            .as_deref()
            .and_then(crate::tags::parse_year)
            .or_else(|| r.date.as_deref().and_then(crate::tags::parse_year));
        let mut genres = if r.genres.is_empty() { rg.genres } else { r.genres };
        genres.sort_by_key(|g| std::cmp::Reverse(g.count));
        let mut formats: Vec<String> = Vec::new();
        for m in &r.media {
            let f = m.format.clone().unwrap_or_else(|| "?".into());
            formats.push(f);
        }
        let format = match formats.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            many if many.iter().all(|f| f == &many[0]) => format!("{}×{}", many.len(), many[0]),
            many => many.join(" + "),
        };
        let disc_count = r.media.len() as u32;
        let mut tracks = Vec::new();
        for (i, m) in r.media.iter().enumerate() {
            let disc = m.position.unwrap_or(i as u32 + 1);
            let n = m.tracks.len() as u32;
            for (j, t) in m.tracks.iter().enumerate() {
                tracks.push(RelTrack {
                    disc,
                    position: t.position.unwrap_or(j as u32 + 1),
                    title: t.title.clone(),
                    artist: credit_text(&t.artist_credit),
                    length_secs: t.length.map(|ms| ms as f64 / 1000.0),
                    disc_tracks: n,
                });
            }
        }
        let mut c = Candidate {
            id: r.id,
            title: r.title,
            artist,
            year,
            edition_date: r.date,
            country: r.country,
            format,
            label: r.label_info.into_iter().find_map(|l| l.label.map(|l| l.name)),
            genre: genres.first().map(|g| title_case(&g.name)),
            compilation,
            disc_count,
            tracks,
            score: 0.0,
        };
        c.score = c.fit(mb_score, q);
        c
    }

    /// Combines MusicBrainz's text score with track count and durations.
    fn fit(&self, mb_score: u32, q: &AlbumQuery) -> f64 {
        let mut s = mb_score as f64 * 0.4;
        let local = q.durations.len();
        if local == self.tracks.len() {
            s += 30.0;
            let diffs: Vec<f64> = q
                .durations
                .iter()
                .zip(&self.tracks)
                .filter_map(|(d, t)| t.length_secs.map(|l| (d - l).abs()))
                .collect();
            if !diffs.is_empty() {
                let mean = diffs.iter().sum::<f64>() / diffs.len() as f64;
                s += 30.0 * (1.0 - mean / 10.0).max(0.0);
            }
        } else {
            s -= 5.0 * (local as f64 - self.tracks.len() as f64).abs().min(6.0);
        }
        // Song titles (from tags or file names) found in the track list.
        let known: Vec<String> = q.titles.iter().flatten().map(|t| normalize(t)).filter(|t| !t.is_empty()).collect();
        if !known.is_empty() {
            let theirs: Vec<String> = self.tracks.iter().map(|t| normalize(&t.title)).collect();
            let hits = known.iter().filter(|k| theirs.iter().any(|t| titles_match(k, t))).count();
            s += 15.0 * hits as f64 / known.len() as f64;
        }
        s.clamp(0.0, 100.0)
    }

    /// Suggested tags for each local track (same order as given). Tracks are
    /// matched by disc/track number when every file has one, otherwise by
    /// order when the counts agree, otherwise by nearest duration.
    pub fn suggest(&self, local: &[(TagSet, f64)]) -> Vec<Option<TagSet>> {
        let numbered = local.iter().all(|(t, _)| t.track.is_some());
        let matched: Vec<Option<&RelTrack>> = if numbered {
            local
                .iter()
                .map(|(t, _)| {
                    self.tracks.iter().find(|r| r.disc == t.disc.unwrap_or(1) && r.position == t.track.unwrap())
                })
                .collect()
        } else if local.len() == self.tracks.len() {
            self.tracks.iter().map(Some).collect()
        } else {
            let mut used = vec![false; self.tracks.len()];
            local
                .iter()
                .map(|(_, d)| {
                    let best = self
                        .tracks
                        .iter()
                        .enumerate()
                        .filter(|(i, r)| !used[*i] && r.length_secs.is_some_and(|l| (l - d).abs() < 3.0))
                        .min_by(|a, b| {
                            let da = (a.1.length_secs.unwrap() - d).abs();
                            let db = (b.1.length_secs.unwrap() - d).abs();
                            da.total_cmp(&db)
                        })?;
                    used[best.0] = true;
                    Some(best.1)
                })
                .collect()
        };
        matched
            .into_iter()
            .map(|m| {
                let r = m?;
                Some(TagSet {
                    title: Some(r.title.clone()),
                    artist: r.artist.clone().or_else(|| self.artist.clone()),
                    album: Some(self.title.clone()),
                    album_artist: self.artist.clone(),
                    track: Some(r.position),
                    track_total: Some(r.disc_tracks),
                    disc: Some(r.disc),
                    disc_total: Some(self.disc_count.max(1)),
                    year: self.year,
                    genre: self.genre.clone(),
                    compilation: self.compilation,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json() -> &'static str {
        r#"{
          "id":"r1","title":"Kind of Blue","date":"1997-03-25","country":"US",
          "artist-credit":[{"name":"Miles Davis","joinphrase":"","artist":{"id":"a1"}}],
          "release-group":{"first-release-date":"1959-08-17","genres":[{"name":"jazz","count":3}]},
          "genres":[],
          "label-info":[{"label":{"name":"Columbia"}}],
          "media":[{"position":1,"format":"CD","tracks":[
            {"position":1,"title":"So What","length":562000,"artist-credit":[{"name":"Miles Davis","joinphrase":""}]},
            {"position":2,"title":"Freddie Freeloader","length":586000,"artist-credit":[]},
            {"position":3,"title":"Blue in Green","length":337000}
          ]}]
        }"#
    }

    fn q(durations: Vec<f64>) -> AlbumQuery {
        AlbumQuery { artist: Some("Miles Davis".into()), album: Some("Kind of Blue".into()), durations, titles: vec![] }
    }

    #[test]
    fn parses_a_release_into_a_candidate() {
        let r: Release = serde_json::from_str(release_json()).unwrap();
        let c = Candidate::from_release(r, 100, &q(vec![562.0, 586.0, 337.0]));
        assert_eq!(c.year, Some(1959), "original year, not the reissue");
        assert_eq!(c.edition_date.as_deref(), Some("1997-03-25"));
        assert_eq!(c.genre.as_deref(), Some("Jazz"));
        assert_eq!(c.label.as_deref(), Some("Columbia"));
        assert_eq!(c.format, "CD");
        assert!(!c.compilation);
        assert_eq!(c.tracks.len(), 3);
        assert!(c.score > 95.0, "{}", c.score);
    }

    #[test]
    fn durations_and_counts_rank_editions() {
        let r1: Release = serde_json::from_str(release_json()).unwrap();
        let good = Candidate::from_release(r1, 90, &q(vec![562.0, 586.0, 337.0]));
        let r2: Release = serde_json::from_str(release_json()).unwrap();
        let off = Candidate::from_release(r2, 90, &q(vec![400.0, 300.0, 200.0]));
        let r3: Release = serde_json::from_str(release_json()).unwrap();
        let wrong_count = Candidate::from_release(r3, 90, &q(vec![562.0, 586.0]));
        assert!(
            good.score > off.score && off.score > wrong_count.score,
            "{} {} {}",
            good.score,
            off.score,
            wrong_count.score
        );
    }

    #[test]
    fn suggests_by_number_by_order_or_by_duration() {
        let r: Release = serde_json::from_str(release_json()).unwrap();
        let c = Candidate::from_release(r, 100, &q(vec![]));
        // By track number (files in any order).
        let numbered = vec![
            (TagSet { track: Some(3), ..Default::default() }, 337.0),
            (TagSet { track: Some(1), ..Default::default() }, 562.0),
        ];
        let s = c.suggest(&numbered);
        assert_eq!(s[0].as_ref().unwrap().title.as_deref(), Some("Blue in Green"));
        assert_eq!(s[1].as_ref().unwrap().title.as_deref(), Some("So What"));
        assert_eq!(s[1].as_ref().unwrap().track_total, Some(3));
        // By order when counts match and numbers are missing.
        let unnumbered = vec![(TagSet::default(), 1.0), (TagSet::default(), 1.0), (TagSet::default(), 1.0)];
        assert_eq!(c.suggest(&unnumbered)[1].as_ref().unwrap().title.as_deref(), Some("Freddie Freeloader"));
        // By duration otherwise; unknown lengths get no suggestion.
        let two = vec![(TagSet::default(), 586.5), (TagSet::default(), 100.0)];
        let s = c.suggest(&two);
        assert_eq!(s[0].as_ref().unwrap().title.as_deref(), Some("Freddie Freeloader"));
        assert!(s[1].is_none());
        // Track artist falls back to the album artist.
        assert_eq!(c.suggest(&unnumbered)[1].as_ref().unwrap().artist.as_deref(), Some("Miles Davis"));
    }

    #[test]
    fn various_artists_is_a_compilation() {
        let json = release_json().replace("\"id\":\"a1\"", &format!("\"id\":\"{VARIOUS_ARTISTS}\""));
        let r: Release = serde_json::from_str(&json).unwrap();
        assert!(Candidate::from_release(r, 100, &q(vec![])).compilation);
    }

    #[test]
    fn folder_names_are_understood() {
        let p = |s| parse_folder_name(s);
        assert_eq!(p("Miles Davis - Kind of Blue"), (Some("Miles Davis".into()), Some("Kind of Blue".into())));
        assert_eq!(
            p("Miles Davis - 1959 - Kind of Blue [FLAC 24-96]"),
            (Some("Miles Davis".into()), Some("Kind of Blue".into()))
        );
        assert_eq!(p("Kind of Blue (1959) (24bit-96kHz)"), (None, Some("Kind of Blue".into())));
        assert_eq!(p("1959 - Kind of Blue"), (None, Some("Kind of Blue".into())));
        assert_eq!(
            p("Oasis - (What's the Story) Morning Glory"),
            (Some("Oasis".into()), Some("(What's the Story) Morning Glory".into()))
        );
        assert_eq!(p("Daft_Punk - Discovery {WEB FLAC}"), (Some("Daft Punk".into()), Some("Discovery".into())));
    }

    #[test]
    fn query_uses_tags_then_folder() {
        let t = TagSet { album: Some("Blue".into()), artist: Some("Joni Mitchell".into()), ..Default::default() };
        let qq = AlbumQuery::new(&[&t], vec![1.0], "whatever", &[]);
        assert_eq!(qq.lucene().unwrap(), r#"release:"Blue" AND artist:"Joni Mitchell""#);
        let empty = TagSet::default();
        let qq = AlbumQuery::new(&[&empty], vec![], "Joni Mitchell - Blue (1971)", &[]);
        assert_eq!((qq.artist.as_deref(), qq.album.as_deref()), (Some("Joni Mitchell"), Some("Blue")));
        let qq = AlbumQuery::new(&[&empty], vec![], "", &[]);
        assert!(qq.lucene().is_none());
        assert!(qq.recording_queries().is_empty());
        assert_eq!(phrase(r#"Say "Hi""#), r#""Say \"Hi\"""#);
        assert_eq!(urlencode("a b&é"), "a%20b%26%C3%A9");
    }

    #[test]
    fn file_names_are_understood() {
        let p = |s| parse_file_name(s);
        assert_eq!(p("03 - So What"), FileHint { track: Some(3), artist: None, title: Some("So What".into()) });
        assert_eq!(p("1-03 So What"), FileHint { track: Some(3), artist: None, title: Some("So What".into()) });
        assert_eq!(p("103. So What"), FileHint { track: Some(3), artist: None, title: Some("So What".into()) });
        assert_eq!(
            p("03. Miles Davis - So What"),
            FileHint { track: Some(3), artist: Some("Miles Davis".into()), title: Some("So What".into()) }
        );
        assert_eq!(p("Miles_Davis - So_What [FLAC]").title.as_deref(), Some("So What"));
        assert_eq!(p("Track 01").title.as_deref(), Some("Track 01"));
        assert_eq!(p("07").title, None);
    }

    #[test]
    fn titles_from_file_names_drive_queries_and_ranking() {
        let empty = TagSet::default();
        let names =
            vec!["01 - So What".to_string(), "02 - Freddie Freeloader".to_string(), "03 - Blue in Green".to_string()];
        let qq = AlbumQuery::new(&[&empty, &empty, &empty], vec![562.0, 586.0, 337.0], "New folder (2)", &names);
        assert_eq!(qq.titles[1].as_deref(), Some("Freddie Freeloader"));
        let qq2 = AlbumQuery { album: None, ..qq.clone() };
        assert_eq!(qq2.recording_queries()[0], r#"recording:"So What""#);
        // Matching titles raise the score of an edition whose lengths are off.
        let r1: Release = serde_json::from_str(release_json()).unwrap();
        let with_titles = Candidate::from_release(r1, 60, &AlbumQuery { durations: vec![1.0, 1.0, 1.0], ..qq.clone() });
        let r2: Release = serde_json::from_str(release_json()).unwrap();
        let without =
            Candidate::from_release(r2, 60, &AlbumQuery { durations: vec![1.0, 1.0, 1.0], titles: vec![], ..qq });
        assert!(with_titles.score >= without.score + 14.0, "{} vs {}", with_titles.score, without.score);
    }

    /// Talks to the real MusicBrainz; run by hand with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_lookup() {
        let c = Client::new().unwrap();
        let q = AlbumQuery {
            artist: Some("Miles Davis".into()),
            album: Some("Kind of Blue".into()),
            durations: vec![562.0, 586.0, 337.0, 693.0, 566.0],
            titles: vec![],
        };
        let found = c.find(&q).await.unwrap();
        assert!(!found.is_empty());
        assert_eq!(found[0].title, "Kind of Blue");
        assert!(c.front_cover(&found[0].id, 250).await.unwrap().is_some());
    }

    /// Album found from song titles alone (no album name); run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_lookup_by_song_titles() {
        let c = Client::new().unwrap();
        let names = [
            "01 - So What",
            "02 - Freddie Freeloader",
            "03 - Blue in Green",
            "04 - All Blues",
            "05 - Flamenco Sketches",
        ]
        .map(String::from);
        let empty = TagSet::default();
        let durations = vec![562.0, 586.0, 337.0, 693.0, 566.0];
        let mut q = AlbumQuery::new(&[&empty; 5], durations, "", &names);
        q.artist = Some("Miles Davis".into());
        let found = c.find(&q).await.unwrap();
        assert!(
            found.iter().any(|f| f.title == "Kind of Blue"),
            "{:?}",
            found.iter().map(|f| &f.title).collect::<Vec<_>>()
        );
    }
}
