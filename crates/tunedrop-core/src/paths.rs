//! Output file names: safe on Windows (forbidden characters, reserved names,
//! trailing dots, length), normalized Unicode, `Artist/Album/01 Title` layout.

use std::path::{Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

use crate::tags::TagSet;

/// Per-component limit. Keeps `Artist/Album/01 Title.ext` well under the
/// classic 260-character Windows limit, even inside a long base folder.
pub const MAX_COMPONENT_CHARS: usize = 80;

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes one path component safe for Windows and Linux.
pub fn sanitize_component(name: &str, max_chars: usize) -> String {
    let nfc: String = name.nfc().collect::<String>().replace(": ", " - ");
    let mut out = String::with_capacity(nfc.len());
    for c in nfc.chars() {
        match c {
            '?' | '*' => {}
            '"' => out.push('\''),
            '<' => out.push('('),
            '>' => out.push(')'),
            ':' | '/' | '\\' | '|' => out.push('-'),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect();
    }
    // Windows drops trailing dots and spaces; leading dots hide files on Linux.
    let trimmed = out.trim_end_matches(['.', ' ']).trim_start_matches(['.', ' ']);
    let mut out = trimmed.to_owned();
    if out.is_empty() {
        out = "_".into();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        out.insert(0, '_');
    }
    out
}

/// `Artist/Album/01 Title.ext` (or `1-01 Title` on multi-disc albums,
/// `Compilations/Album/…` for compilations, like iTunes does).
pub fn library_path(tags: &TagSet, fallback_title: &str, fallback_album: &str, ext: &str) -> PathBuf {
    let artist = if tags.compilation {
        "Compilations".to_owned()
    } else {
        tags.album_artist.clone().or_else(|| tags.artist.clone()).unwrap_or_else(|| "Unknown Artist".into())
    };
    let album = tags.album.clone().unwrap_or_else(|| fallback_album.to_owned());
    let mut dir = PathBuf::new();
    dir.push(sanitize_component(&artist, MAX_COMPONENT_CHARS));
    dir.push(sanitize_component(&album, MAX_COMPONENT_CHARS));
    dir.join(file_name(tags, fallback_title, ext))
}

/// `01 Title.ext`, `1-01 Title.ext` for multi-disc, plain `Title.ext` without a track number.
pub fn file_name(tags: &TagSet, fallback_title: &str, ext: &str) -> String {
    let title = tags.title.clone().unwrap_or_else(|| fallback_title.to_owned());
    let prefix = match (tags.track, tags.disc, tags.disc_total) {
        (Some(t), Some(d), Some(dt)) if dt > 1 => format!("{d}-{t:02} "),
        (Some(t), _, _) => format!("{t:02} "),
        _ => String::new(),
    };
    let name = sanitize_component(&format!("{prefix}{title}"), MAX_COMPONENT_CHARS);
    format!("{name}.{ext}")
}

/// One flat file for iTunes's watched folder: `Artist - Album - 01 Title.ext`.
/// iTunes files songs by their tags; the name only has to be unique.
pub fn flat_name(tags: &TagSet, fallback_title: &str, fallback_album: &str, ext: &str) -> String {
    let artist = tags.album_artist.clone().or_else(|| tags.artist.clone()).unwrap_or_else(|| "Unknown Artist".into());
    let album = tags.album.clone().unwrap_or_else(|| fallback_album.to_owned());
    let file = file_name(tags, fallback_title, ext);
    let stem = file.strip_suffix(&format!(".{ext}")).unwrap_or(&file);
    let name = sanitize_component(&format!("{artist} - {album} - {stem}"), 2 * MAX_COMPONENT_CHARS);
    format!("{name}.{ext}")
}

/// `name (2).ext`, `name (3).ext`, … — for "keep both" when a file exists.
pub fn numbered_variant(path: &Path, n: u32) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem} ({n}){ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_characters_are_replaced() {
        assert_eq!(sanitize_component(r#"AC/DC: "Live" <1991>?*|\"#, 80), "AC-DC - 'Live' (1991)--");
        assert_eq!(sanitize_component("Why?", 80), "Why");
        assert_eq!(sanitize_component("Allegro: \"ma non troppo\"", 80), "Allegro - 'ma non troppo'");
        assert_eq!(sanitize_component("12:30", 80), "12-30");
        assert_eq!(sanitize_component("a\tb\nc", 80), "a b c");
    }

    #[test]
    fn reserved_names_and_trailing_dots() {
        assert_eq!(sanitize_component("CON", 80), "_CON");
        assert_eq!(sanitize_component("nul.txt", 80), "_nul.txt");
        assert_eq!(sanitize_component("Console", 80), "Console");
        assert_eq!(sanitize_component("Hello...", 80), "Hello");
        assert_eq!(sanitize_component("...", 80), "_");
        assert_eq!(sanitize_component(".hidden", 80), "hidden");
    }

    #[test]
    fn accents_are_kept_and_normalized_to_nfc() {
        // "é" as e + combining acute (NFD, as macOS writes it) → single é.
        let nfd = "Beyonce\u{301} – Déjà vu";
        let s = sanitize_component(nfd, 80);
        assert_eq!(s, "Beyoncé – Déjà vu");
        assert_eq!(s.chars().filter(|c| *c == '\u{301}').count(), 0);
        assert_eq!(sanitize_component("Dvořák Ščřž 日本", 80), "Dvořák Ščřž 日本");
    }

    #[test]
    fn long_names_are_cut_on_character_boundaries() {
        let long = "é".repeat(200);
        assert_eq!(sanitize_component(&long, 80).chars().count(), 80);
    }

    #[test]
    fn layout() {
        let mut t = TagSet {
            title: Some("So What".into()),
            artist: Some("Miles Davis".into()),
            album: Some("Kind of Blue".into()),
            track: Some(1),
            ..Default::default()
        };
        assert_eq!(library_path(&t, "x", "y", "mp3"), PathBuf::from("Miles Davis/Kind of Blue/01 So What.mp3"));
        t.disc = Some(2);
        t.disc_total = Some(2);
        assert_eq!(file_name(&t, "x", "mp3"), "2-01 So What.mp3");
        t.compilation = true;
        assert!(library_path(&t, "x", "y", "mp3").starts_with("Compilations/Kind of Blue"));
        let empty = TagSet::default();
        assert_eq!(
            library_path(&empty, "track 3", "My Folder", "m4a"),
            PathBuf::from("Unknown Artist/My Folder/track 3.m4a")
        );
    }

    #[test]
    fn flat_names_for_itunes() {
        let t = TagSet {
            title: Some("So What".into()),
            artist: Some("Miles Davis".into()),
            album: Some("Kind of Blue".into()),
            track: Some(1),
            ..Default::default()
        };
        assert_eq!(flat_name(&t, "x", "y", "mp3"), "Miles Davis - Kind of Blue - 01 So What.mp3");
        assert_eq!(flat_name(&TagSet::default(), "track", "Folder", "m4a"), "Unknown Artist - Folder - track.m4a");
    }

    #[test]
    fn album_artist_wins_over_track_artist() {
        let t = TagSet {
            artist: Some("Feat Guest".into()),
            album_artist: Some("Main".into()),
            album: Some("A".into()),
            ..Default::default()
        };
        assert!(library_path(&t, "x", "y", "mp3").starts_with("Main/A"));
    }

    #[test]
    fn numbered_variants() {
        assert_eq!(numbered_variant(Path::new("a/01 X.mp3"), 2), PathBuf::from("a/01 X (2).mp3"));
    }
}
