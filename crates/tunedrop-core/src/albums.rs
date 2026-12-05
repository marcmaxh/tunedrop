//! Groups probed tracks into albums for the Check screen.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::probe::Probed;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    /// Stable id: the index of the first track.
    pub id: usize,
    /// Stable across tag edits and re-grouping: folder plus original album tag.
    pub key: String,
    pub title: String,
    /// Album artist, the one track artist, or `None` for mixed artists.
    pub artist: Option<String>,
    pub folder: PathBuf,
    /// Track indices into the probed list, in play order.
    pub tracks: Vec<usize>,
}

fn folder_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Groups by folder and album tag. Tracks are ordered by disc, track number, then path.
pub fn group(tracks: &[Probed]) -> Vec<Album> {
    let mut groups: BTreeMap<(PathBuf, String), Vec<usize>> = BTreeMap::new();
    for (i, t) in tracks.iter().enumerate() {
        let folder = t.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let album = t.tags.album.clone().unwrap_or_default().to_lowercase();
        groups.entry((folder, album)).or_default().push(i);
    }
    let mut albums: Vec<Album> = groups
        .into_iter()
        .map(|((folder, album_tag), mut idx)| {
            let key = format!("{}|{}", folder.display(), album_tag);
            idx.sort_by(|&a, &b| {
                let (ta, tb) = (&tracks[a].tags, &tracks[b].tags);
                (ta.disc.unwrap_or(1), ta.track.unwrap_or(u32::MAX), &tracks[a].path).cmp(&(
                    tb.disc.unwrap_or(1),
                    tb.track.unwrap_or(u32::MAX),
                    &tracks[b].path,
                ))
            });
            let first = &tracks[idx[0]].tags;
            let title = first.album.clone().unwrap_or_else(|| folder_name(&folder));
            let artist = first.album_artist.clone().or_else(|| {
                let a = first.artist.clone()?;
                idx.iter().all(|&i| tracks[i].tags.artist.as_deref() == Some(a.as_str())).then_some(a)
            });
            Album { id: *idx.iter().min().unwrap(), key, title, artist, folder, tracks: idx }
        })
        .collect();
    albums.sort_by(|a, b| (&a.folder, a.id).cmp(&(&b.folder, b.id)));
    albums
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioInfo, Codec};
    use crate::tags::TagSet;

    fn t(path: &str, album: Option<&str>, artist: &str, track: Option<u32>) -> Probed {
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
                duration_secs: 1.0,
            },
            tags: TagSet { album: album.map(Into::into), artist: Some(artist.into()), track, ..Default::default() },
            cover_stream: None,
            embedded_cue: None,
            chapters: vec![],
            codec_name: "flac".into(),
        }
    }

    #[test]
    fn groups_by_folder_and_album_and_orders_by_track() {
        let tracks = vec![
            t("/m/A/02.flac", Some("Alpha"), "X", Some(2)),
            t("/m/A/01.flac", Some("Alpha"), "X", Some(1)),
            t("/m/B/x.flac", None, "Y", None),
            t("/m/B/y.flac", None, "Z", None),
        ];
        let albums = group(&tracks);
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].title, "Alpha");
        assert_eq!(albums[0].artist.as_deref(), Some("X"));
        assert_eq!(albums[0].tracks, vec![1, 0]);
        assert_eq!(albums[1].title, "B");
        assert_eq!(albums[1].artist, None, "mixed artists");
    }

    #[test]
    fn same_folder_two_albums_stay_apart() {
        let tracks = vec![t("/m/x/1.flac", Some("One"), "A", Some(1)), t("/m/x/2.flac", Some("Two"), "A", Some(1))];
        assert_eq!(group(&tracks).len(), 2);
    }
}
