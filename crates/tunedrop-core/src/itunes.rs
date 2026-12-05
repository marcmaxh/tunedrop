//! iTunes "Automatically Add to iTunes" folder: checking the folder the user
//! picked, and finding out afterwards which songs iTunes took and which it
//! moved to "Not Added". No platform calls here; the app decides whether
//! iTunes is running.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

/// Folder names iTunes (and the newer Apple Music app) watch.
pub const AUTO_ADD_NAMES: [&str; 2] = ["Automatically Add to iTunes", "Automatically Add to Music"];
pub const NOT_ADDED: &str = "Not Added";

fn is_auto_add(p: &Path) -> bool {
    p.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| AUTO_ADD_NAMES.iter().any(|a| n.eq_ignore_ascii_case(a)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderCheck {
    pub path: PathBuf,
    /// The folder is (or contains) iTunes's watched folder.
    pub looks_right: bool,
}

/// Accepts the watched folder itself, or a parent of it ("iTunes",
/// "iTunes Media", "Music") — people often pick one level too high.
pub fn check_folder(chosen: &Path) -> FolderCheck {
    if is_auto_add(chosen) {
        return FolderCheck { path: chosen.to_path_buf(), looks_right: true };
    }
    for sub in ["", "iTunes Media", "iTunes/iTunes Media", "Music/iTunes Media"] {
        for name in AUTO_ADD_NAMES {
            let candidate = chosen.join(sub).join(name);
            if candidate.is_dir() {
                return FolderCheck { path: candidate, looks_right: true };
            }
        }
    }
    FolderCheck { path: chosen.to_path_buf(), looks_right: false }
}

/// A suggestion for where the folder picker should start (Music/iTunes/iTunes Media).
pub fn picker_start(music_dir: &Path) -> PathBuf {
    let media = music_dir.join("iTunes").join("iTunes Media");
    if media.is_dir() { media } else { music_dir.to_path_buf() }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportStatus {
    /// Gone from the folder and not in "Not Added": iTunes took them.
    pub added: Vec<PathBuf>,
    /// Moved to "Not Added" by iTunes.
    pub not_added: Vec<PathBuf>,
    /// Still waiting in the folder.
    pub pending: Vec<PathBuf>,
}

fn rejected_names(folder: &Path, since: SystemTime) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![folder.join(NOT_ADDED)];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m >= since - Duration::from_secs(2)) {
                // Older files in "Not Added" are from earlier imports.
                out.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    out
}

/// Where each delivered file is now.
pub fn status(folder: &Path, delivered: &[PathBuf], since: SystemTime) -> ImportStatus {
    let rejected = rejected_names(folder, since);
    let mut s = ImportStatus::default();
    for f in delivered {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if f.exists() {
            s.pending.push(f.clone());
        } else if rejected.contains(&name) {
            s.not_added.push(f.clone());
        } else {
            s.added.push(f.clone());
        }
    }
    s
}

/// Polls until iTunes has handled every file or `timeout` passes.
pub async fn wait_for_import(
    folder: &Path,
    delivered: &[PathBuf],
    since: SystemTime,
    timeout: Duration,
) -> ImportStatus {
    let start = Instant::now();
    loop {
        let s = status(folder, delivered, since);
        if s.pending.is_empty() || start.elapsed() >= timeout {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(750)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_folder_or_finds_it_below_a_parent() {
        let d = tempfile::tempdir().unwrap();
        let media = d.path().join("Music/iTunes/iTunes Media");
        let auto = media.join("Automatically Add to iTunes");
        std::fs::create_dir_all(&auto).unwrap();
        assert_eq!(check_folder(&auto), FolderCheck { path: auto.clone(), looks_right: true });
        assert_eq!(check_folder(&media).path, auto);
        assert_eq!(check_folder(&d.path().join("Music/iTunes")).path, auto);
        assert_eq!(check_folder(&d.path().join("Music")).path, auto);
        let other = d.path().join("Elsewhere");
        std::fs::create_dir(&other).unwrap();
        assert_eq!(check_folder(&other), FolderCheck { path: other, looks_right: false });
        assert_eq!(picker_start(&d.path().join("Music")), media);
    }

    #[test]
    fn apple_music_folder_name_is_accepted_too() {
        let d = tempfile::tempdir().unwrap();
        let auto = d.path().join("Automatically Add to Music");
        std::fs::create_dir(&auto).unwrap();
        assert!(check_folder(&auto).looks_right);
    }

    #[test]
    fn status_tells_added_rejected_and_pending_apart() {
        let d = tempfile::tempdir().unwrap();
        let auto = d.path().join("Automatically Add to iTunes");
        std::fs::create_dir_all(auto.join(NOT_ADDED).join("2026-12-05 10.00")).unwrap();
        let since = SystemTime::now();
        let files: Vec<PathBuf> = ["a.mp3", "b.mp3", "c.mp3"].iter().map(|n| auto.join(n)).collect();
        // a: taken by iTunes (gone); b: rejected; c: still waiting.
        std::fs::write(auto.join(NOT_ADDED).join("2026-12-05 10.00").join("b.mp3"), b"x").unwrap();
        std::fs::write(&files[2], b"x").unwrap();
        let s = status(&auto, &files, since);
        assert_eq!(s.added, vec![files[0].clone()]);
        assert_eq!(s.not_added, vec![files[1].clone()]);
        assert_eq!(s.pending, vec![files[2].clone()]);
    }

    #[tokio::test]
    async fn waiting_returns_as_soon_as_nothing_is_pending() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.mp3");
        std::fs::write(&f, b"x").unwrap();
        let f2 = f.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::remove_file(f2).unwrap();
        });
        let t = Instant::now();
        let s = wait_for_import(d.path(), std::slice::from_ref(&f), SystemTime::now(), Duration::from_secs(10)).await;
        assert_eq!(s.added, vec![f]);
        assert!(t.elapsed() < Duration::from_secs(5));
        // With nothing happening, it gives up after the timeout.
        let g = d.path().join("g.mp3");
        std::fs::write(&g, b"x").unwrap();
        let s =
            wait_for_import(d.path(), std::slice::from_ref(&g), SystemTime::now(), Duration::from_millis(500)).await;
        assert_eq!(s.pending, vec![g]);
    }
}
