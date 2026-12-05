//! Album details from MusicBrainz: background lookups after music is added,
//! the review screen, and applying what the user chose. Nothing is ever
//! applied without the user's click.

use std::sync::Arc;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tunedrop_core::albums::{self, Album};
use tunedrop_core::batch;
use tunedrop_core::message::Message;
use tunedrop_core::metadata::{self, ALBUM_FIELDS, Field, FieldRow, TRACK_FIELDS};
use tunedrop_core::musicbrainz::{AlbumQuery, Candidate};
use tunedrop_core::tags::{self, TagSet};

use crate::{AppState, Inner, State};

/// Album-wide fields on the review screen. Tracks-per-disc differs between
/// discs, so it is reviewed per song.
const REVIEW_ALBUM: [Field; 6] =
    [Field::Album, Field::AlbumArtist, Field::Year, Field::Genre, Field::DiscTotal, Field::Compilation];
const REVIEW_TRACK: [Field; 5] = [Field::Track, Field::TrackTotal, Field::Title, Field::Artist, Field::Disc];

/// Below this, a "match" is more likely wrong than right; offer nothing.
const MIN_SCORE: f64 = 60.0;

pub enum Lookup {
    Searching,
    Found(Vec<Candidate>),
    NoMatch,
    Failed(Message),
}

#[derive(Serialize)]
pub struct LookupView {
    /// none | searching | found | no_match | failed
    pub state: &'static str,
    /// The best match would fill empty fields, and the user hasn't decided yet.
    pub needs_review: bool,
    pub reviewed: bool,
}

fn album_tags<'a>(inner: &'a Inner, a: &Album) -> Vec<(&'a TagSet, f64)> {
    a.tracks.iter().map(|&i| (inner.tags(i), inner.tracks[i].audio.duration_secs)).collect()
}

/// Suggested tags per track of `a` from candidate `c`.
fn suggestions(inner: &Inner, a: &Album, c: &Candidate) -> Vec<Option<TagSet>> {
    let local: Vec<(TagSet, f64)> = album_tags(inner, a).into_iter().map(|(t, d)| (t.clone(), d)).collect();
    c.suggest(&local)
}

fn needs_review(inner: &Inner, a: &Album, c: &Candidate) -> bool {
    let all = [ALBUM_FIELDS.as_slice(), TRACK_FIELDS.as_slice()].concat();
    suggestions(inner, a, c)
        .iter()
        .zip(&a.tracks)
        .any(|(s, &i)| s.as_ref().is_some_and(|s| metadata::needs_review(&metadata::rows(inner.tags(i), s, &all))))
}

pub fn view(inner: &Inner, a: &Album) -> LookupView {
    let reviewed = inner.reviewed.contains(&a.key);
    let (state, needs) = match inner.lookups.get(&a.key) {
        None => ("none", false),
        Some(Lookup::Searching) => ("searching", false),
        Some(Lookup::Found(c)) => ("found", !reviewed && needs_review(inner, a, &c[0])),
        Some(Lookup::NoMatch) => ("no_match", false),
        Some(Lookup::Failed(_)) => ("failed", false),
    };
    LookupView { state, needs_review: needs, reviewed }
}

fn has_gaps(inner: &Inner, a: &Album) -> bool {
    a.tracks.iter().any(|&i| {
        let t = inner.tags(i);
        t.title.is_none()
            || t.artist.is_none()
            || t.album.is_none()
            || t.album_artist.is_none()
            || t.track.is_none()
            || t.track_total.is_none()
            || t.year.is_none()
            || t.genre.is_none()
    }) || a.tracks.iter().all(|&i| inner.tracks[i].cover_stream.is_none())
}

/// Starts lookups for albums that have gaps and weren't looked up yet.
/// Requests are spaced by the client, so albums are handled one after another.
pub fn start_lookups(app: &AppHandle, state: Arc<AppState>, inner: &mut Inner) {
    let Ok(client) = state.mb.clone() else { return };
    let mut queue = Vec::new();
    for a in albums::group(&inner.tracks) {
        let single_file_album = a.tracks.iter().any(|&i| crate::splits::is_single_file_album(inner, i));
        if inner.lookups.contains_key(&a.key) || single_file_album || !has_gaps(inner, &a) {
            continue;
        }
        let tags: Vec<&TagSet> = a.tracks.iter().map(|&i| inner.tags(i)).collect();
        let durations = a.tracks.iter().map(|&i| inner.tracks[i].audio.duration_secs).collect();
        let folder = a.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let names: Vec<String> = a
            .tracks
            .iter()
            .map(|&i| inner.tracks[i].path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
            .collect();
        queue.push((a.key.clone(), AlbumQuery::new(&tags, durations, &folder, &names)));
        inner.lookups.insert(a.key, Lookup::Searching);
    }
    if queue.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for (key, query) in queue {
            let result = client.find(&query).await;
            let lookup = match result {
                Ok(c) if c.first().is_some_and(|b| b.score >= MIN_SCORE) => {
                    tracing::info!(album = %key, best = %c[0].title, score = c[0].score, "match");
                    Lookup::Found(c.into_iter().filter(|c| c.score >= MIN_SCORE / 2.0).collect())
                }
                Ok(_) => Lookup::NoMatch,
                Err(e) => {
                    tracing::warn!(album = %key, detail = %e.detail, "lookup failed");
                    Lookup::Failed(e.message)
                }
            };
            state.inner.lock().await.lookups.insert(key.clone(), lookup);
            let _ = app.emit("metadata", &key);
        }
    });
}

// ---- review screen ----

#[derive(Serialize)]
pub struct EditionView {
    id: String,
    title: String,
    artist: Option<String>,
    year: Option<u32>,
    date: Option<String>,
    country: Option<String>,
    format: String,
    label: Option<String>,
    tracks: usize,
    score: f64,
}

#[derive(Serialize)]
pub struct TrackReview {
    id: usize,
    file: String,
    /// All current values, so every field can be edited by hand.
    current: TagSet,
    rows: Vec<FieldRow>,
}

#[derive(Serialize)]
pub struct ReviewView {
    key: String,
    title: String,
    editions: Vec<EditionView>,
    selected: Option<String>,
    /// Album-wide fields; `current` is `None` when tracks disagree.
    album_rows: Vec<FieldRow>,
    /// Current album-wide values (for editing by hand).
    album_current: Vec<(Field, Option<String>)>,
    tracks: Vec<TrackReview>,
    cover_current: Option<String>,
    cover_proposed: bool,
    lookup: &'static str,
}

fn find_album(inner: &Inner, key: &str) -> Result<Album, Message> {
    albums::group(&inner.tracks).into_iter().find(|a| a.key == key).ok_or_else(|| Message::new("ui.album_gone"))
}

fn shared(inner: &Inner, a: &Album, f: Field) -> Option<String> {
    let first = f.get(inner.tags(a.tracks[0]));
    a.tracks.iter().all(|&i| f.get(inner.tags(i)) == first).then_some(first).flatten()
}

/// What the review screen shows for album `key` with edition `edition`
/// (default: the best match). Without a match, it's a plain editor.
#[tauri::command]
pub async fn review(state: State<'_>, key: String, edition: Option<String>) -> Result<ReviewView, Message> {
    let inner = state.inner.lock().await;
    let a = find_album(&inner, &key)?;
    let candidates: &[Candidate] = match inner.lookups.get(&key) {
        Some(Lookup::Found(c)) => c,
        _ => &[],
    };
    let chosen = match &edition {
        Some(id) => candidates.iter().find(|c| &c.id == id),
        None => candidates.first(),
    };
    let sugg = chosen.map(|c| suggestions(&inner, &a, c)).unwrap_or_else(|| vec![None; a.tracks.len()]);

    // Album rows: compare the shared current value with the suggestion.
    let mut album_current_tags = TagSet::default();
    for f in REVIEW_ALBUM {
        f.set(&mut album_current_tags, shared(&inner, &a, f).as_deref());
    }
    let album_sugg = sugg.iter().flatten().next().cloned().unwrap_or_default();
    let album_rows = metadata::rows(&album_current_tags, &album_sugg, &REVIEW_ALBUM);
    let tracks = a
        .tracks
        .iter()
        .zip(&sugg)
        .map(|(&i, s)| {
            let current = inner.tags(i).clone();
            TrackReview {
                id: i,
                file: inner.tracks[i].path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                rows: s.as_ref().map(|s| metadata::rows(&current, s, &REVIEW_TRACK)).unwrap_or_default(),
                current,
            }
        })
        .collect();
    let has_cover =
        inner.album_covers.contains_key(&key) || a.tracks.iter().any(|&i| inner.tracks[i].cover_stream.is_some());
    Ok(ReviewView {
        title: shared(&inner, &a, Field::Album).unwrap_or(a.title.clone()),
        selected: chosen.map(|c| c.id.clone()),
        editions: candidates
            .iter()
            .map(|c| EditionView {
                id: c.id.clone(),
                title: c.title.clone(),
                artist: c.artist.clone(),
                year: c.year,
                date: c.edition_date.clone(),
                country: c.country.clone(),
                format: c.format.clone(),
                label: c.label.clone(),
                tracks: c.tracks.len(),
                score: c.score.round(),
            })
            .collect(),
        album_rows,
        album_current: REVIEW_ALBUM.iter().map(|&f| (f, shared(&inner, &a, f))).collect(),
        tracks,
        cover_current: inner.covers.get(&a.folder).cloned().flatten(),
        cover_proposed: !has_cover,
        lookup: view(&inner, &a).state,
        key,
    })
}

/// Cover of a MusicBrainz release as a small data URL (cached).
#[tauri::command]
pub async fn release_cover(state: State<'_>, id: String) -> Result<Option<String>, Message> {
    if let Some(c) = state.inner.lock().await.release_thumbs.get(&id) {
        return Ok(c.clone());
    }
    let client = state.mb.clone().map_err(|_| Message::new("error.lookup_failed"))?;
    let url = match client.front_cover(&id, 250).await {
        Ok(Some(bytes)) => tags::thumbnail(&bytes, 240)
            .ok()
            .map(|j| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(j))),
        Ok(None) => None,
        Err(e) => {
            tracing::warn!("cover {id}: {}", e.detail);
            return Ok(None);
        }
    };
    state.inner.lock().await.release_thumbs.insert(id, url.clone());
    Ok(url)
}

#[derive(Deserialize)]
pub struct ChosenTrack {
    id: usize,
    tags: TagSet,
}

/// Stores the user's choices for an album. Values are checked so a filled
/// field never ends up empty. `cover_from` downloads that release's cover.
#[tauri::command]
pub async fn apply_review(
    app: AppHandle,
    state: State<'_>,
    key: String,
    tracks: Vec<ChosenTrack>,
    cover_from: Option<String>,
) -> Result<crate::view::MusicView, Message> {
    let cover = match &cover_from {
        Some(id) => {
            let client = state.mb.clone().map_err(|_| Message::new("error.lookup_failed"))?;
            match client.front_cover(id, 1200).await {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!("cover {id}: {}", e.detail);
                    None
                }
            }
        }
        None => None,
    };
    let mut inner = state.inner.lock().await;
    for t in tracks {
        let Some(track) = inner.tracks.get(t.id) else { continue };
        let path = track.path.clone();
        let current = inner.tags(t.id).clone();
        let final_tags = metadata::finalize(&current, &t.tags);
        if final_tags != track.tags {
            inner.edits.insert(path, final_tags);
        } else {
            inner.edits.remove(&path);
        }
    }
    if let Some(bytes) = cover {
        let a = find_album(&inner, &key)?;
        if let Ok(thumb) = tags::thumbnail(&bytes, 240) {
            let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(thumb));
            inner.covers.insert(a.folder.clone(), Some(url));
        }
        inner.album_covers.insert(key.clone(), Arc::new(bytes));
    }
    tracing::info!(album = %key, cover = cover_from.is_some(), "details applied");
    inner.reviewed.insert(key);
    let _ = app.emit("metadata", ());
    Ok(crate::view::music(&inner))
}

/// "Keep what I have": no changes, and don't ask again for this album.
#[tauri::command]
pub async fn skip_review(state: State<'_>, key: String) -> Result<crate::view::MusicView, Message> {
    let mut inner = state.inner.lock().await;
    inner.reviewed.insert(key);
    Ok(crate::view::music(&inner))
}

/// Covers chosen on the review screen, per job, for converting.
pub fn attach_covers(inner: &Inner, jobs: &mut [batch::Job], origin: &[usize]) {
    for a in albums::group(&inner.tracks) {
        if let Some(c) = inner.album_covers.get(&a.key) {
            for j in jobs.iter_mut().filter(|j| a.tracks.contains(&origin[j.id])) {
                j.cover = Some(c.clone());
            }
        }
    }
}
