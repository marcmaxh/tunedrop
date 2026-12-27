//! CD numbers for albums that come as one file per CD. Without them the
//! songs of every CD end up as track 1, 2, 3… of the same disc in iTunes.

use std::collections::BTreeMap;
use std::path::Path;

use crate::split::SplitPlan;
use crate::tags::TagSet;

/// A file that will be split into songs.
pub struct DiscFile<'a> {
    pub path: &'a Path,
    /// The file's own (or edited) tags.
    pub tags: &'a TagSet,
    pub plan: &'a SplitPlan,
}

impl DiscFile<'_> {
    fn disc(&self) -> Option<u32> {
        self.tags.disc.or(self.plan.album.disc)
    }

    fn disc_total(&self) -> Option<u32> {
        self.tags.disc_total.or(self.plan.album.disc_total)
    }

    fn album(&self) -> Option<&str> {
        self.tags.album.as_deref().or(self.plan.album.album.as_deref())
    }

    fn stem(&self) -> String {
        self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn folder(&self) -> String {
        self.path.parent().and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Files with the same key belong to the same album: artist and title
    /// without "CD 1", or the folder when the title isn't known.
    fn album_key(&self) -> (String, String) {
        let Some(album) = self.album() else {
            return (String::new(), self.path.parent().map(|p| p.display().to_string()).unwrap_or_default());
        };
        let title = match find_marker(album) {
            Some((_, range)) => format!("{} {}", &album[..range.start], &album[range.end..]),
            None => album.to_owned(),
        };
        let artist = self.plan.tags(0, self.tags).album_artist.unwrap_or_default();
        (plain(&artist), plain(&title))
    }

    /// The same recording twice (another rip or edition) rather than another CD.
    fn same_music(&self, other: &DiscFile) -> bool {
        let (a, b) = (self.plan, other.plan);
        let n = a.tracks.len();
        if n == b.tracks.len() && (0..n).all(|i| (a.duration_secs(i) - b.duration_secs(i)).abs() < 2.0) {
            return true;
        }
        let titles = |p: &SplitPlan| -> Vec<String> {
            p.tracks.iter().filter_map(|t| t.title.as_deref()).map(plain).filter(|t| !t.is_empty()).collect()
        };
        let (ta, tb) = (titles(a), titles(b));
        let shared = ta.iter().filter(|t| tb.contains(t)).count();
        shared > 0 && shared * 2 >= ta.len().min(tb.len())
    }
}

fn plain(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// "CD1", "cd 02", "Disc 2", "disk-3" as a separate word: the number, and where it stands.
fn find_marker(s: &str) -> Option<(u32, std::ops::Range<usize>)> {
    // ASCII only, so byte positions stay those of `s`.
    let lower = s.to_ascii_lowercase();
    let mut found: Option<(u32, std::ops::Range<usize>)> = None;
    for word in ["cd", "disc", "disk"] {
        for (at, _) in lower.match_indices(word) {
            if lower[..at].chars().next_back().is_some_and(char::is_alphanumeric) {
                continue;
            }
            let rest = &lower[at + word.len()..];
            let number = rest.trim_start_matches([' ', '.', '_', '-', '#']);
            let digits = number.len() - number.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let after = &number[digits..];
            if !(1..=2).contains(&digits) || after.starts_with(char::is_alphanumeric) {
                continue;
            }
            // "CD 16-44" and "CD 16 bit" are about quality.
            let next = after.trim_start_matches(|c: char| !c.is_alphanumeric());
            if ["44", "48", "bit"].iter().any(|q| next.starts_with(q)) {
                continue;
            }
            let n: u32 = number[..digits].parse().unwrap_or(0);
            let end = s.len() - after.len();
            if n > 0 && found.as_ref().is_none_or(|(_, r)| at < r.start) {
                found = Some((n, at..end));
            }
        }
    }
    found
}

/// CD number and number of CDs for each file, in the given order.
///
/// Numbers already in the tags or cue sheet always win. Otherwise they come
/// from "CD 1" or "Disc 1" in the file name, album title or folder name, and
/// failing that from the order of the files, when several clearly are
/// different CDs of one album.
pub fn number(files: &[DiscFile]) -> Vec<(Option<u32>, Option<u32>)> {
    let mut albums: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        albums.entry(f.album_key()).or_default().push(i);
    }
    let mut out: Vec<(Option<u32>, Option<u32>)> = files.iter().map(|f| (f.disc(), f.disc_total())).collect();
    for mut group in albums.into_values() {
        group.sort_by_key(|&i| files[i].path);

        let sources: [fn(&DiscFile) -> Option<u32>; 3] = [
            |f| find_marker(&f.stem()).map(|m| m.0),
            |f| f.album().and_then(find_marker).map(|m| m.0),
            |f| find_marker(&f.folder()).map(|m| m.0),
        ];
        for source in sources {
            let marks: Vec<Option<u32>> = group.iter().map(|&i| source(&files[i])).collect();
            for (k, &i) in group.iter().enumerate() {
                let Some(n) = marks[k] else { continue };
                // A number that several files share (one folder "CD1") says nothing.
                let unique = marks.iter().filter(|m| **m == Some(n)).count() == 1;
                if out[i].0.is_none() && unique && !group.iter().any(|&j| out[j].0 == Some(n)) {
                    out[i].0 = Some(n);
                }
            }
        }

        let unknown: Vec<usize> = group.iter().copied().filter(|&i| out[i].0.is_none()).collect();
        let repeated = unknown.iter().any(|&i| group.iter().any(|&j| i != j && files[i].same_music(&files[j])));
        if group.len() > 1 && !repeated {
            for i in unknown {
                out[i].0 = (1..).find(|n| !group.iter().any(|&j| out[j].0 == Some(*n)));
            }
        }

        let highest = group.iter().filter_map(|&i| out[i].0).max();
        let several = group.iter().any(|&i| out[i].0.is_some() && out[i].0 != highest);
        let known_total = group.iter().filter_map(|&i| out[i].1).max();
        for &i in &group {
            if out[i].0.is_some() && out[i].1.is_none() {
                out[i].1 = if several { known_total.max(highest) } else { known_total };
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::split::{SplitSource, SplitTrack};

    fn plan(album: Option<&str>, titles: &[&str], song_secs: u64) -> SplitPlan {
        SplitPlan {
            source: SplitSource::CueSheet,
            sample_rate: 100,
            total_samples: titles.len() as u64 * song_secs * 100,
            tracks: titles
                .iter()
                .enumerate()
                .map(|(i, t)| SplitTrack {
                    start: i as u64 * song_secs * 100,
                    title: Some(t.to_string()),
                    performer: None,
                })
                .collect(),
            album: TagSet { album: album.map(Into::into), album_artist: Some("Band".into()), ..Default::default() },
        }
    }

    fn run(files: &[(&str, SplitPlan)]) -> Vec<(Option<u32>, Option<u32>)> {
        let tags = TagSet::default();
        let files: Vec<DiscFile> =
            files.iter().map(|(p, plan)| DiscFile { path: Path::new(p), tags: &tags, plan }).collect();
        number(&files)
    }

    fn one(album: Option<&str>) -> SplitPlan {
        plan(album, &["A", "B"], 200)
    }

    fn two(album: Option<&str>) -> SplitPlan {
        plan(album, &["C", "D", "E"], 180)
    }

    const BOTH: [(Option<u32>, Option<u32>); 2] = [(Some(1), Some(2)), (Some(2), Some(2))];

    #[test]
    fn markers() {
        let m = |s| find_marker(s).map(|(n, _)| n);
        for s in ["CD2", "Album CD 2", "Album (Disc 2)", "Album - disk_02", "cd-2 of 3", "Été [CD2]"] {
            assert_eq!(m(s), Some(2), "{s}");
        }
        for s in ["Album", "2CD", "ACDC 2", "Disco 2", "CD 2008", "Album [CD 16-44]", "Album CD 16 bit", "CD", "CD0"] {
            assert_eq!(m(s), None, "{s}");
        }
    }

    #[test]
    fn from_file_names() {
        let a = Some("Live");
        assert_eq!(run(&[("/m/Live CD1.flac", one(a)), ("/m/Live CD2.flac", two(a))]), BOTH);
        // The name decides, not the order; also without an album title.
        let swapped = run(&[("/m/CD2.flac", one(None)), ("/m/CD1.flac", two(None))]);
        assert_eq!(swapped, [(Some(2), Some(2)), (Some(1), Some(2))]);
    }

    #[test]
    fn from_folders_and_album_titles() {
        let a = Some("Live");
        assert_eq!(run(&[("/m/Live/CD1/x.flac", one(a)), ("/m/Live/CD2/x.flac", two(a))]), BOTH);
        let titles = [("/m/a.flac", one(Some("Live (Disc 1)"))), ("/m/b.flac", two(Some("Live (Disc 2)")))];
        assert_eq!(run(&titles), BOTH);
    }

    #[test]
    fn from_order_when_nothing_says_which() {
        let a = Some("Live");
        assert_eq!(run(&[("/m/Live a.flac", one(a)), ("/m/Live b.flac", two(a))]), BOTH);
        assert_eq!(run(&[("/m/CD1/a.flac", one(a)), ("/m/CD1/b.flac", two(a))]), BOTH, "shared folder name");
        assert_eq!(run(&[("/m/Live.flac", one(a)), ("/m/Live CD2.flac", two(a))]), BOTH);
    }

    #[test]
    fn a_cd_added_on_its_own_keeps_its_number() {
        assert_eq!(run(&[("/m/Live CD2.flac", two(Some("Live")))]), [(Some(2), None)]);
        assert_eq!(run(&[("/m/Live.flac", two(Some("Live")))]), [(None, None)]);
    }

    #[test]
    fn other_albums_and_second_copies_are_left_alone() {
        let none = [(None, None), (None, None)];
        assert_eq!(run(&[("/m/a.flac", one(Some("Live"))), ("/m/b.flac", two(Some("Studio")))]), none);
        let mut other_artist = two(Some("Live"));
        other_artist.album.album_artist = Some("Someone".into());
        assert_eq!(run(&[("/m/a.flac", one(Some("Live"))), ("/m/b.flac", other_artist)]), none);
        let a = Some("Live");
        assert_eq!(run(&[("/m/16/a.flac", one(a)), ("/m/24/a.flac", one(a))]), none, "same rip twice");
        let bonus = plan(a, &["A", "B", "Bonus"], 190);
        assert_eq!(run(&[("/m/a.flac", one(a)), ("/m/remaster.flac", bonus)]), none, "another edition");
    }

    #[test]
    fn known_numbers_win() {
        let (mut a, b) = (one(Some("Live")), two(Some("Live")));
        a.album.disc = Some(2);
        a.album.disc_total = Some(3);
        assert_eq!(run(&[("/m/x CD1.flac", a), ("/m/y.flac", b)]), [(Some(2), Some(3)), (Some(1), Some(3))]);
    }
}
