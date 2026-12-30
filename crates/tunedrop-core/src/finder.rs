//! Finds albums and songs by name in the folder music usually arrives in
//! (Downloads), so they can be added without a file dialog.

use std::path::{Path, PathBuf};

use serde::Serialize;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// More than this is not worth reading; another word narrows it down.
const MAX_HITS: usize = 100;

/// Downloads holds all kinds of files, so unlike for dropped files the
/// extension decides what is worth suggesting. No video formats on purpose.
const MUSIC_EXTENSIONS: &[&str] = &[
    "flac", "mp3", "mp2", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wma", "wav", "w64", "aif", "aiff", "aifc", "ape",
    "wv", "tta", "tak", "shn", "dsf", "dff", "mpc", "mka", "ac3", "eac3", "caf", "au",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    /// A folder with music in it, or a single song.
    pub folder: bool,
    /// Music files in the folder, at any depth; 1 for a song.
    pub songs: usize,
    /// The folder it is in, relative to the searched one; empty when directly in it.
    pub inside: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Found {
    /// Folders first, then songs, each by name.
    pub hits: Vec<Hit>,
    /// How many were left out of `hits` because there are too many.
    pub more: usize,
}

/// Case, accents and punctuation don't matter: "Björk - Début" is "bjork debut".
fn plain(s: &str) -> String {
    let letters: String = s
        .nfkd()
        .filter(|c| !is_combining_mark(*c) && !matches!(c, '\'' | '’' | '‘' | '`'))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    letters.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_music(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| MUSIC_EXTENSIONS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
}

/// Folders and songs under `root` whose name contains every word of `query`,
/// in any order. Names of the folders around it count too, so "diamond hot"
/// finds `Neil Diamond/Hot August Night`. Nothing inside a folder that is
/// itself found is listed separately. `None` when `stop` said so.
pub fn find(root: &Path, query: &str, stop: impl Fn() -> bool) -> Option<Found> {
    let query = plain(query);
    let words: Vec<&str> = query.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Some(Found::default());
    }
    let mut hits: Vec<Hit> = Vec::new();
    // Folders to read, with the found folder they are part of, if any.
    let mut stack: Vec<(PathBuf, Option<usize>)> = vec![(root.to_path_buf(), None)];
    while let Some((dir, part_of)) = stack.pop() {
        if stop() {
            return None;
        }
        // Folders that can't be read (system folders, no permission) are left out.
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let inside = dir.strip_prefix(root).unwrap_or(Path::new("")).to_string_lossy().into_owned();
        let around = plain(&inside);
        for e in entries.flatten() {
            // Doesn't follow links, so a link to a parent folder can't loop.
            let Ok(kind) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !(kind.is_dir() || kind.is_file() && is_music(&name)) {
                continue;
            }
            if let Some(i) = part_of {
                if kind.is_dir() {
                    stack.push((e.path(), part_of));
                } else {
                    hits[i].songs += 1;
                }
                continue;
            }
            let title = if kind.is_dir() { plain(&name) } else { plain(&stem(&name)) };
            let found = words.iter().all(|w| title.contains(w) || around.contains(w));
            if found {
                hits.push(Hit {
                    path: e.path(),
                    name,
                    folder: kind.is_dir(),
                    songs: usize::from(!kind.is_dir()),
                    inside: inside.clone(),
                });
            }
            if kind.is_dir() {
                stack.push((e.path(), found.then(|| hits.len() - 1)));
            }
        }
    }
    hits.retain(|h| h.songs > 0);
    hits.sort_by_cached_key(|h| (!h.folder, plain(&h.name), h.path.clone()));
    let more = hits.len().saturating_sub(MAX_HITS);
    hits.truncate(MAX_HITS);
    Some(Found { hits, more })
}

fn stem(name: &str) -> String {
    Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn downloads(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for f in files {
            let p = dir.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"").unwrap();
        }
        dir
    }

    fn names(root: &Path, query: &str) -> Vec<String> {
        find(root, query, || false).unwrap().hits.into_iter().map(|h| h.name).collect()
    }

    #[test]
    fn finds_every_album_of_an_artist() {
        let d = downloads(&[
            "Neil Diamond - Moods (1972) [FLAC]/01 Song Sung Blue.flac",
            "Neil Diamond - Moods (1972) [FLAC]/cover.jpg",
            "neil_diamond.tap.root.manuscript/CD1/01.mp3",
            "neil_diamond.tap.root.manuscript/CD2/01.mp3",
            "1976 - Beautiful Noise - NEIL DIAMOND/01.m4a",
            "Neil Young - Harvest/01.flac",
            "Neil Diamond tickets/ticket.pdf",
            "Neil Diamond lyrics.pdf",
            "Neil Diamond - Sweet Caroline.mp3",
        ]);
        let found = find(d.path(), "Neil Diamond", || false).unwrap();
        let hits: Vec<_> = found.hits.iter().map(|h| (h.name.as_str(), h.folder, h.songs)).collect();
        assert_eq!(
            hits,
            [
                ("1976 - Beautiful Noise - NEIL DIAMOND", true, 1),
                ("Neil Diamond - Moods (1972) [FLAC]", true, 1),
                ("neil_diamond.tap.root.manuscript", true, 2),
                ("Neil Diamond - Sweet Caroline.mp3", false, 1),
            ]
        );
        assert_eq!(found.more, 0);
        assert_eq!(names(d.path(), "diam nei moo"), ["Neil Diamond - Moods (1972) [FLAC]"], "half-typed, any order");
    }

    #[test]
    fn looks_inside_other_folders() {
        let d = downloads(&["Old/Neil Diamond/Hot August Night/01 Prologue.flac", "Old/Neil Diamond/Moods/01.flac"]);
        let hits = find(d.path(), "neil", || false).unwrap().hits;
        assert_eq!(hits.len(), 1, "albums inside a found folder come with it");
        assert_eq!((hits[0].songs, hits[0].inside.as_str()), (2, "Old"));
        assert_eq!(names(d.path(), "neil hot"), ["Hot August Night"]);
        assert_eq!(names(d.path(), "prologue"), ["01 Prologue.flac"]);
    }

    #[test]
    fn case_accents_and_punctuation_do_not_matter() {
        let d = downloads(&["Björk - Début/1.flac", "Guns N’ Roses/1.flac", "AC-DC/1.flac"]);
        assert_eq!(names(d.path(), "bjork debut"), ["Björk - Début"]);
        assert_eq!(names(d.path(), "BJÖRK"), ["Björk - Début"]);
        assert_eq!(names(d.path(), "guns n' roses"), ["Guns N’ Roses"]);
        assert_eq!(names(d.path(), "AC/DC"), ["AC-DC"]);
    }

    #[test]
    fn nothing_to_find() {
        let d = downloads(&["A/1.flac", ".hidden/a.flac", "flac.txt"]);
        for q in ["", " - ", "zzz", "hidden", "flac"] {
            assert!(names(d.path(), q).is_empty(), "{q:?}");
        }
        assert!(names(&d.path().join("missing"), "a").is_empty());
        assert_eq!(find(d.path(), "a", || true), None, "stopped");
    }

    #[test]
    fn long_lists_are_cut() {
        let files: Vec<String> = (0..MAX_HITS + 5).map(|i| format!("Song {i}.mp3")).collect();
        let d = downloads(&files.iter().map(String::as_str).collect::<Vec<_>>());
        let found = find(d.path(), "song", || false).unwrap();
        assert_eq!((found.hits.len(), found.more), (MAX_HITS, 5));
    }
}
