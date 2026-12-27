//! Albums in one file: detecting them, the split editor, and turning a
//! split into separate songs when converting.

use std::path::PathBuf;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tunedrop_core::batch::PlanItem;
use tunedrop_core::discs::{self, DiscFile};
use tunedrop_core::message::Message;
use tunedrop_core::musicbrainz::AlbumQuery;
use tunedrop_core::probe::Probed;
use tunedrop_core::split::{self, SplitPlan, SplitSource, SplitTrack};
use tunedrop_core::{cue, tags::TagSet};

use crate::{Inner, State};

pub struct SplitState {
    pub plan: SplitPlan,
    /// Split when converting. On by default only for reliable sources.
    pub enabled: bool,
}

fn total_samples(p: &Probed) -> u64 {
    (p.audio.duration_secs * p.audio.sample_rate as f64).round() as u64
}

/// A reliable split from a cue sheet (next to the file or embedded) or chapters.
pub fn detect(p: &Probed) -> Option<SplitPlan> {
    let (rate, total) = (p.audio.sample_rate, total_samples(p));
    if let Some(text) = &p.embedded_cue {
        let sheet = cue::parse(text);
        if let Some(plan) = sheet.file_for(&p.path, None).and_then(|f| split::from_cue(&sheet, f, rate, total)) {
            return Some(plan);
        }
    }
    if let Some((cue_path, sheet)) = cue::find_for(&p.path)
        && let Some(plan) =
            sheet.file_for(&p.path, Some(&cue_path)).and_then(|f| split::from_cue(&sheet, f, rate, total))
    {
        return Some(plan);
    }
    split::from_chapters(&p.chapters, rate, total)
}

/// Looks for cue sheets / chapters in newly added files.
pub fn detect_new(inner: &mut Inner) {
    for t in &inner.tracks {
        if inner.splits.contains_key(&t.path) {
            continue;
        }
        if let Some(plan) = detect(t) {
            tracing::info!(file = %t.path.display(), songs = plan.tracks.len(), source = ?plan.source, "split found");
            inner.splits.insert(t.path.clone(), SplitState { plan, enabled: true });
        }
    }
}

/// A single long file alone in its folder (and not already split).
pub fn maybe_album(inner: &Inner, i: usize) -> bool {
    let t = &inner.tracks[i];
    let folder = t.path.parent();
    let siblings = inner.tracks.iter().filter(|o| o.path.parent() == folder).count();
    split::looks_like_album(t.audio.duration_secs, siblings)
}

/// Whether track `i` is (or may be) an album in one file; such albums aren't
/// looked up per file on MusicBrainz.
pub fn is_single_file_album(inner: &Inner, i: usize) -> bool {
    inner.splits.contains_key(&inner.tracks[i].path) || maybe_album(inner, i)
}

/// Gives albums with one file per CD their CD numbers.
fn number_discs(inner: &Inner, tracks: &mut [Probed]) {
    let (which, files): (Vec<usize>, Vec<DiscFile>) = tracks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let s = inner.splits.get(&t.path).filter(|s| s.enabled)?;
            Some((i, DiscFile { path: &t.path, tags: &t.tags, plan: &s.plan }))
        })
        .unzip();
    let numbers = discs::number(&files);
    for (i, (disc, total)) in which.into_iter().zip(numbers) {
        tracks[i].tags.disc = disc;
        tracks[i].tags.disc_total = total;
    }
}

/// The songs to convert: split files become several parts. Returns the items
/// and, for each, the index of the file it comes from.
pub fn plan_items(inner: &Inner) -> (Vec<PlanItem>, Vec<usize>) {
    let mut items = Vec::new();
    let mut origin = Vec::new();
    let mut tracks = inner.effective_tracks();
    number_discs(inner, &mut tracks);
    for (i, t) in tracks.into_iter().enumerate() {
        match inner.splits.get(&t.path).filter(|s| s.enabled) {
            Some(s) => {
                for (n, cut) in s.plan.cuts().into_iter().enumerate() {
                    items.push(PlanItem { tags: s.plan.tags(n, &t.tags), source: t.clone(), cut: Some(cut) });
                    origin.push(i);
                }
            }
            None => {
                items.push(PlanItem::from(t));
                origin.push(i);
            }
        }
    }
    (items, origin)
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Song {
    pub start: f64,
    pub title: Option<String>,
    #[serde(default)]
    pub duration: f64,
}

#[derive(Serialize)]
pub struct SplitView {
    pub source: SplitSource,
    pub reliable: bool,
    pub enabled: bool,
    pub songs: Vec<Song>,
}

pub fn songs(plan: &SplitPlan) -> Vec<Song> {
    (0..plan.tracks.len())
        .map(|i| Song {
            start: plan.start_secs(i),
            title: plan.tracks[i].title.clone(),
            duration: plan.duration_secs(i),
        })
        .collect()
}

pub fn view(inner: &Inner, i: usize) -> Option<SplitView> {
    let s = inner.splits.get(&inner.tracks[i].path)?;
    Some(SplitView {
        source: s.plan.source,
        reliable: s.plan.source.reliable(),
        enabled: s.enabled,
        songs: songs(&s.plan),
    })
}

#[derive(Serialize)]
pub struct EditorView {
    source: SplitSource,
    reliable: bool,
    duration: f64,
    songs: Vec<Song>,
}

fn editor_view(p: &Probed, plan: &SplitPlan) -> EditorView {
    EditorView {
        source: plan.source,
        reliable: plan.source.reliable(),
        duration: p.audio.duration_secs,
        songs: songs(plan),
    }
}

/// Split points for the editor: the existing split if there is one,
/// otherwise MusicBrainz track lengths (refined with silences), otherwise
/// silences alone.
#[tauri::command]
pub async fn split_suggest(state: State<'_>, track_id: usize) -> Result<EditorView, Message> {
    let (track, tags) = {
        let inner = state.inner.lock().await;
        let t = inner.tracks.get(track_id).ok_or_else(|| Message::new("ui.album_gone"))?.clone();
        if let Some(s) = inner.splits.get(&t.path) {
            return Ok(editor_view(&t, &s.plan));
        }
        let tags = inner.tags(track_id).clone();
        (t, tags)
    };
    let tools = state.tools.clone().map_err(|_| Message::new("error.ffmpeg_missing"))?;
    let cancel = CancellationToken::new();
    let silences = split::detect_silences(&tools, &track.path, &cancel).await.unwrap_or_default();
    let (rate, total) = (track.audio.sample_rate, total_samples(&track));
    let duration = track.audio.duration_secs;

    let mut plan = None;
    if let Ok(client) = state.mb.clone() {
        let folder = track.path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let query = AlbumQuery::new(&[&tags], vec![], folder.as_deref().unwrap_or(""), &[]);
        match client.find(&query).await {
            Ok(found) => {
                // An edition whose total length matches the file (within 1 % or 10 s).
                let fits = found.into_iter().find(|c| {
                    let len: f64 = c.tracks.iter().filter_map(|t| t.length_secs).sum();
                    c.tracks.len() >= 2
                        && c.tracks.iter().all(|t| t.length_secs.is_some())
                        && (len - duration).abs() <= (duration * 0.01).max(10.0)
                });
                if let Some(c) = fits {
                    let lengths: Vec<(f64, Option<String>)> =
                        c.tracks.iter().map(|t| (t.length_secs.unwrap_or(0.0), Some(t.title.clone()))).collect();
                    let mut p = split::from_lengths(&lengths, &silences, rate, total);
                    p.album = TagSet {
                        album: Some(c.title.clone()),
                        album_artist: c.artist.clone(),
                        year: c.year,
                        genre: c.genre.clone(),
                        compilation: c.compilation,
                        ..Default::default()
                    };
                    for (t, r) in p.tracks.iter_mut().zip(&c.tracks) {
                        t.performer = r.artist.clone();
                    }
                    tracing::info!(release = %c.title, songs = p.tracks.len(), "split from MusicBrainz");
                    plan = Some(p);
                }
            }
            Err(e) => tracing::warn!("split lookup: {}", e.detail),
        }
    }
    let plan = plan.unwrap_or_else(|| split::from_silences(&silences, rate, total));
    let view = editor_view(&track, &plan);
    state.inner.lock().await.splits.insert(track.path.clone(), SplitState { plan, enabled: false });
    Ok(view)
}

/// Uses the songs as edited on screen. Times that weren't changed keep their
/// exact sample position.
#[tauri::command]
pub async fn split_apply(
    state: State<'_>,
    track_id: usize,
    songs: Vec<Song>,
) -> Result<crate::view::MusicView, Message> {
    let mut inner = state.inner.lock().await;
    let t = inner.tracks.get(track_id).ok_or_else(|| Message::new("ui.album_gone"))?.clone();
    let rate = t.audio.sample_rate;
    let total = total_samples(&t);
    let old = inner.splits.get(&t.path).map(|s| s.plan.clone());
    let mut sorted = songs;
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut changed = old.as_ref().is_none_or(|o| o.tracks.len() != sorted.len());
    let tracks: Vec<SplitTrack> = sorted
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let exact = old
                .as_ref()
                .and_then(|o| o.tracks.iter().find(|ot| (ot.start as f64 / rate as f64 - s.start).abs() < 0.0005));
            if exact.is_none() {
                changed = true;
            }
            SplitTrack {
                start: if i == 0 {
                    0
                } else {
                    exact.map(|e| e.start).unwrap_or((s.start * rate as f64).round() as u64)
                },
                title: s.title.clone().filter(|t| !t.trim().is_empty()),
                performer: exact.and_then(|e| e.performer.clone()),
            }
        })
        .collect();
    let plan = SplitPlan {
        source: if changed {
            SplitSource::Manual
        } else {
            old.as_ref().map(|o| o.source).unwrap_or(SplitSource::Manual)
        },
        sample_rate: rate,
        total_samples: total,
        tracks,
        album: old.map(|o| o.album).unwrap_or_default(),
    };
    if !plan.is_valid() {
        return Err(Message::new("ui.split_invalid"));
    }
    tracing::info!(file = %t.path.display(), songs = plan.tracks.len(), source = ?plan.source, "split confirmed");
    inner.splits.insert(t.path.clone(), SplitState { plan, enabled: true });
    Ok(crate::view::music(&inner))
}

/// "Don't split": convert the file as one song.
#[tauri::command]
pub async fn split_disable(state: State<'_>, track_id: usize) -> Result<crate::view::MusicView, Message> {
    let mut inner = state.inner.lock().await;
    let path: Option<PathBuf> = inner.tracks.get(track_id).map(|t| t.path.clone());
    if let Some(s) = path.and_then(|p| inner.splits.get_mut(&p)) {
        s.enabled = false;
    }
    Ok(crate::view::music(&inner))
}

/// A few seconds around a split point, as an MP3 data URL to play.
#[tauri::command]
pub async fn split_preview(state: State<'_>, track_id: usize, at: f64) -> Result<String, Message> {
    let path = {
        let inner = state.inner.lock().await;
        inner.tracks.get(track_id).ok_or_else(|| Message::new("ui.album_gone"))?.path.clone()
    };
    let tools = state.tools.clone().map_err(|_| Message::new("error.ffmpeg_missing"))?;
    let mp3 = split::preview(&tools, &path, at, &CancellationToken::new()).await.map_err(|e| e.message)?;
    Ok(format!("data:audio/mpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(mp3)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tunedrop_core::audio::{AudioInfo, Codec};

    fn whole_cd(path: &str, cue: &str) -> Probed {
        Probed {
            path: path.into(),
            container: "flac".into(),
            audio: AudioInfo {
                codec: Codec::Flac,
                bit_depth: Some(16),
                float: false,
                sample_rate: 44_100,
                channels: 2,
                bitrate_kbps: None,
                duration_secs: 600.0,
            },
            tags: TagSet::default(),
            cover_stream: None,
            embedded_cue: Some(cue.into()),
            chapters: vec![],
            codec_name: "flac".into(),
        }
    }

    #[test]
    fn two_cds_of_one_album_do_not_overlap() {
        let sheet = |second: &str| {
            format!(
                "PERFORMER \"Band\"\nTITLE \"Live\"\nFILE \"x.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
                 TRACK 02 AUDIO\nINDEX 01 {second}\n"
            )
        };
        let mut inner = Inner {
            tracks: vec![
                whole_cd("/m/Live CD1.flac", &sheet("04:00:00")),
                whole_cd("/m/Live CD2.flac", &sheet("05:00:00")),
            ],
            ..Default::default()
        };
        detect_new(&mut inner);
        let numbers = |inner: &Inner| -> Vec<_> {
            plan_items(inner).0.iter().map(|i| (i.tags.disc, i.tags.disc_total, i.tags.track)).collect()
        };
        let song = |disc, track| (Some(disc), Some(2), Some(track));
        assert_eq!(numbers(&inner), [song(1, 1), song(1, 2), song(2, 1), song(2, 2)]);
    }
}
