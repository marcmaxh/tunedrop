//! What was added to iTunes and downloaded from YouTube before, so Tunedrop
//! can say "you already have this". iTunes moves songs out of its watched
//! folder, so looking for the file there can't tell.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::batch::Job;
use crate::tags::TagSet;

/// Two songs with the same details are the same recording if their lengths
/// differ by less than this (a live version is usually longer or shorter).
const SAME_LENGTH_SECS: f64 = 3.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AddedSong {
    /// Artist, album, disc, track and title; `None` when too little is known.
    pub song: Option<String>,
    /// The original file (name, size and position in it), so it is recognised
    /// even before its missing details are filled in again.
    pub file: Option<String>,
    pub secs: f64,
    /// Seconds since 1970.
    pub at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// Songs handed to iTunes.
    pub added: Vec<AddedSong>,
    /// YouTube video id → when it was downloaded.
    pub downloaded: BTreeMap<String, u64>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// Case, spacing and punctuation don't make it another song.
fn plain(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Needs title, artist and album: "Track 1" alone could be anything.
fn song_key(t: &TagSet) -> Option<String> {
    let title = t.title.as_deref()?;
    let artist = t.artist.as_deref().or(t.album_artist.as_deref())?;
    let album = t.album.as_deref()?;
    Some(format!(
        "{}|{}|{}|{}|{}",
        plain(artist),
        plain(album),
        t.disc.unwrap_or(1),
        t.track.unwrap_or(0),
        plain(title)
    ))
}

fn file_key(job: &Job) -> Option<String> {
    let path = &job.source.path;
    let size = std::fs::metadata(path).ok()?.len();
    let start = job.cut.map(|c| c.start_sample).unwrap_or(0);
    Some(format!("{}|{size}|{start}", path.file_name()?.to_string_lossy()))
}

fn entry(job: &Job) -> AddedSong {
    AddedSong { song: song_key(&job.tags), file: file_key(job), secs: crate::batch::expected_duration(job), at: now() }
}

impl History {
    pub fn load(path: &Path) -> History {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Writes atomically: a crash never leaves a half-written file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).expect("history serializes"))?;
        std::fs::rename(&tmp, path)
    }

    /// Marks the jobs whose song went to iTunes before.
    pub fn mark(&self, jobs: &mut [Job]) {
        if self.added.is_empty() {
            return;
        }
        let mut songs: HashMap<&str, Vec<f64>> = HashMap::new();
        let mut files: HashMap<&str, Vec<f64>> = HashMap::new();
        for a in &self.added {
            if let Some(k) = &a.song {
                songs.entry(k).or_default().push(a.secs);
            }
            if let Some(k) = &a.file {
                files.entry(k).or_default().push(a.secs);
            }
        }
        for job in jobs {
            let e = entry(job);
            let hit = |map: &HashMap<&str, Vec<f64>>, key: &Option<String>| {
                key.as_deref()
                    .and_then(|k| map.get(k))
                    .is_some_and(|l| l.iter().any(|s| (s - e.secs).abs() < SAME_LENGTH_SECS))
            };
            job.already_added = hit(&songs, &e.song) || hit(&files, &e.file);
        }
    }

    /// Remembers a song that went to iTunes.
    pub fn add(&mut self, job: &Job) {
        let e = entry(job);
        self.added.retain(|a| !(a.song == e.song && a.file == e.file && (a.secs - e.secs).abs() < SAME_LENGTH_SECS));
        self.added.push(e);
    }

    pub fn has_video(&self, id: &str) -> bool {
        self.downloaded.contains_key(id)
    }

    pub fn add_video(&mut self, id: &str) {
        self.downloaded.insert(id.to_owned(), now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_song_whatever_the_spelling() {
        let t = |artist: &str, title: &str, track| TagSet {
            artist: Some(artist.into()),
            album: Some("Live".into()),
            title: Some(title.into()),
            track: Some(track),
            ..Default::default()
        };
        assert_eq!(song_key(&t("AC/DC", "Let's Go!", 1)), song_key(&t("ac-dc", "Let’s  go", 1)));
        assert_ne!(song_key(&t("A", "Untitled", 1)), song_key(&t("A", "Untitled", 2)));
        assert_eq!(song_key(&TagSet { title: Some("Track 1".into()), ..Default::default() }), None);
    }

    #[test]
    fn save_load_and_tolerate_garbage() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("sub/history.json");
        let mut h = History::default();
        h.add_video("abc");
        h.save(&path).unwrap();
        assert_eq!(History::load(&path), h);
        assert!(h.has_video("abc") && !h.has_video("x"));
        std::fs::write(&path, b"{ broken").unwrap();
        assert_eq!(History::load(&path), History::default());
    }
}
