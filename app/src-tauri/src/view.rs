//! Data sent to the window. Text is sent as message keys, rendered by the UI.

use std::path::PathBuf;

use serde::Serialize;
use tunedrop_core::albums;
use tunedrop_core::message::Message;
use tunedrop_core::profile::Profile;
use tunedrop_core::quality;

use crate::Inner;

#[derive(Serialize)]
pub struct TrackView {
    pub id: usize,
    pub title: String,
    pub artist: Option<String>,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub duration: f64,
    pub quality: Message,
    pub file: String,
}

#[derive(Serialize)]
pub struct AlbumView {
    pub id: usize,
    pub title: String,
    pub artist: Option<String>,
    pub year: Option<u32>,
    pub folder: PathBuf,
    /// Shared quality label, or `None` when tracks differ.
    pub quality: Option<Message>,
    pub tracks: Vec<TrackView>,
    pub missing_tags: bool,
}

#[derive(Serialize)]
pub struct ProblemView {
    pub file: String,
    pub path: PathBuf,
    pub message: Message,
}

#[derive(Serialize)]
pub struct MusicView {
    pub albums: Vec<AlbumView>,
    pub problems: Vec<ProblemView>,
    pub track_count: usize,
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn music(inner: &Inner) -> MusicView {
    let tracks = &inner.tracks;
    let albums = albums::group(tracks)
        .into_iter()
        .map(|a| {
            let labels: Vec<Message> = a.tracks.iter().map(|&i| quality::source_label(&tracks[i].audio)).collect();
            let shared = labels.iter().all(|l| l == &labels[0]).then(|| labels[0].clone());
            let missing_tags = a.tracks.iter().any(|&i| {
                let t = &tracks[i].tags;
                t.title.is_none() || t.artist.is_none() || t.album.is_none() || t.track.is_none()
            });
            AlbumView {
                id: a.id,
                year: a.tracks.iter().find_map(|&i| tracks[i].tags.year),
                title: a.title,
                artist: a.artist,
                folder: a.folder,
                quality: shared,
                missing_tags,
                tracks: a
                    .tracks
                    .iter()
                    .zip(labels)
                    .map(|(&i, quality)| {
                        let t = &tracks[i];
                        TrackView {
                            id: i,
                            title: t.tags.title.clone().unwrap_or_else(|| {
                                t.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
                            }),
                            artist: t.tags.artist.clone(),
                            number: t.tags.track,
                            disc: t.tags.disc,
                            duration: t.audio.duration_secs,
                            quality,
                            file: file_name(&t.path),
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    MusicView {
        albums,
        problems: inner
            .problems
            .iter()
            .map(|(p, m, _)| ProblemView { file: file_name(p), path: p.clone(), message: m.clone() })
            .collect(),
        track_count: tracks.len(),
    }
}

#[derive(Serialize)]
pub struct ProfileView {
    #[serde(flatten)]
    pub profile: Profile,
    pub is_default: bool,
}

#[derive(Serialize)]
pub struct TrackPlanView {
    pub id: usize,
    pub summary: Message,
    pub notes: Vec<Message>,
    pub refused: bool,
    pub conflict: bool,
}

#[derive(Serialize)]
pub struct PreviewView {
    pub tracks: Vec<TrackPlanView>,
    /// Distinct notes across all tracks, for the "needs attention" list.
    pub notes: Vec<Message>,
    pub refused: usize,
    pub conflicts: usize,
    pub destination: DestinationView,
    /// The "Add to iTunes" switch; absent where iTunes doesn't exist (Linux).
    pub itunes_option: Option<ItunesOption>,
}

#[derive(Serialize)]
pub struct ItunesOption {
    pub on: bool,
    /// iTunes can import this profile's format.
    pub possible: bool,
    pub folder: Option<PathBuf>,
}

#[derive(Serialize, Clone)]
pub struct ItunesResult {
    pub running: bool,
    pub added: usize,
    pub not_added: Vec<String>,
    pub pending: usize,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum DestinationView {
    Itunes { path: PathBuf },
    ItunesNotSet { fallback: PathBuf },
    Folder { path: PathBuf },
}

#[derive(Serialize, Clone)]
pub struct ConvertSummary {
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub folder: PathBuf,
    pub failures: Vec<FailureView>,
    pub itunes: Option<ItunesResult>,
}

#[derive(Serialize, Clone)]
pub struct FailureView {
    pub file: String,
    pub message: Message,
}
