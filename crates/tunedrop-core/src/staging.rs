//! Work folder for unfinished files. Lives next to (never inside) the folder
//! iTunes watches, on the same drive, so finished files are moved in with a
//! single rename and nothing ever sees a half-written file.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const PREFIX: &str = ".tunedrop-staging-";
const LOCK: &str = "lock";

pub struct Staging {
    dir: PathBuf,
    lock: Option<File>,
}

impl Staging {
    /// Creates a fresh staging folder inside `parent`, removing stale ones
    /// left behind by a crash (those whose lock is no longer held).
    pub fn create(parent: &Path) -> io::Result<Staging> {
        fs::create_dir_all(parent)?;
        cleanup_stale(parent);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = parent.join(format!("{PREFIX}{}-{nanos}", std::process::id()));
        fs::create_dir(&dir)?;
        let lock = File::create(dir.join(LOCK))?;
        lock.try_lock().map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Staging { dir, lock: Some(lock) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A short path for job `n`; short names keep FFmpeg away from long-path limits.
    pub fn file(&self, n: usize, ext: &str) -> PathBuf {
        self.dir.join(format!("{n:04}.{ext}"))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // Close the lock first: Windows can't delete an open file.
        drop(self.lock.take());
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Removes staging folders in `parent` that no running Tunedrop holds.
pub fn cleanup_stale(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().starts_with(PREFIX) || !e.path().is_dir() {
            continue;
        }
        let lock_path = e.path().join(LOCK);
        // Opening fails on Windows while another process holds the file.
        let stale = match File::options().write(true).open(&lock_path) {
            Ok(f) => f.try_lock().is_ok(), // `f` closes here, before removal
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        };
        if stale {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Moves a finished file to its final place without ever replacing an
/// existing file. Falls back to copy + delete across drives.
pub fn move_into_place(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if to.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, to.display().to_string()));
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Different drive: copy under a temporary name, then rename.
            let tmp = to.with_extension("tunedrop-part");
            fs::copy(from, &tmp)?;
            fs::rename(&tmp, to).inspect_err(|_| {
                let _ = fs::remove_file(&tmp);
            })?;
            fs::remove_file(from)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_is_removed_on_drop_and_stale_ones_are_cleaned() {
        let root = tempfile::tempdir().unwrap();
        let dir = {
            let s = Staging::create(root.path()).unwrap();
            fs::write(s.file(1, "mp3"), b"partial").unwrap();
            s.dir().to_path_buf()
        };
        assert!(!dir.exists());

        // Simulate a crash: a staging folder without a held lock.
        let stale = root.path().join(format!("{PREFIX}999-1"));
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join(LOCK), b"").unwrap();
        let live = Staging::create(root.path()).unwrap();
        assert!(!stale.exists());
        // A live staging folder survives another cleanup.
        cleanup_stale(root.path());
        assert!(live.dir().exists());
    }

    #[test]
    fn move_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("sub/b");
        fs::write(&a, b"new").unwrap();
        move_into_place(&a, &b).unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"new");
        fs::write(&a, b"other").unwrap();
        assert_eq!(move_into_place(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"new");
    }
}
