//! The few things that differ between Windows and Linux. Kept small on purpose.

use std::path::{Path, PathBuf};

/// iTunes for Windows exists only on Windows; the iTunes options are hidden elsewhere.
pub fn itunes_supported() -> bool {
    cfg!(windows)
}

/// Whether iTunes (or the Apple Music app) is running, so it will pick up
/// new songs now rather than the next time it opens.
#[cfg(windows)]
pub async fn itunes_running() -> bool {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = tokio::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .await;
    match out {
        Ok(o) => {
            let list = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
            list.contains("\"itunes.exe\"") || list.contains("\"applemusic.exe\"")
        }
        Err(e) => {
            tracing::warn!("tasklist: {e}");
            false
        }
    }
}

#[cfg(not(windows))]
pub async fn itunes_running() -> bool {
    false
}

/// Default "Save to a folder" location: `Music/Tunedrop` in the user's profile.
pub fn default_save_folder(audio_dir: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    audio_dir.or_else(|| home.map(|h| h.join("Music"))).unwrap_or_else(|| PathBuf::from(".")).join("Tunedrop")
}

/// One-line description of the system for reports.
pub fn system_description() -> String {
    format!("{} {} ({})", std::env::consts::OS, os_version(), std::env::consts::ARCH)
}

#[cfg(windows)]
fn os_version() -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd")
        .args(["/C", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

#[cfg(not(windows))]
fn os_version() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| l[12..].trim_matches('"').to_owned()))
        .unwrap_or_default()
}

/// The folder to open after converting: the shared album folder if there is one.
pub fn common_parent(paths: &[PathBuf], fallback: &Path) -> PathBuf {
    let mut parents = paths.iter().filter_map(|p| p.parent());
    let Some(first) = parents.next() else { return fallback.to_path_buf() };
    let mut common = first.to_path_buf();
    for p in parents {
        while !p.starts_with(&common) {
            if !common.pop() {
                return fallback.to_path_buf();
            }
        }
    }
    if common.starts_with(fallback) { common } else { fallback.to_path_buf() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_parent_cases() {
        let root = Path::new("/m");
        assert_eq!(common_parent(&[], root), PathBuf::from("/m"));
        assert_eq!(common_parent(&["/m/A/B/1.mp3".into(), "/m/A/B/2.mp3".into()], root), PathBuf::from("/m/A/B"));
        assert_eq!(common_parent(&["/m/A/B/1.mp3".into(), "/m/C/D/2.mp3".into()], root), PathBuf::from("/m"));
    }
}
