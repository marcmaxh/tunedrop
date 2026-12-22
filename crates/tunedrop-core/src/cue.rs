//! Cue sheets: decoding (UTF-8, UTF-16 or legacy Windows code pages such as
//! 1250/1252), parsing, and finding the cue sheet that belongs to a file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// CD frames per second; cue times are `mm:ss:ff`.
pub const FRAMES_PER_SEC: u64 = 75;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueTrack {
    pub number: u32,
    pub title: Option<String>,
    pub performer: Option<String>,
    /// INDEX 00 (start of the pregap), in CD frames.
    pub index0: Option<u64>,
    /// INDEX 01 (start of the song proper), in CD frames.
    pub index1: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueFile {
    pub name: String,
    pub tracks: Vec<CueTrack>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub date: Option<String>,
    pub genre: Option<String>,
    pub disc: Option<u32>,
    pub disc_total: Option<u32>,
    /// Written by Tunedrop from a YouTube video's chapters.
    pub from_chapters: bool,
    pub files: Vec<CueFile>,
}

const CHAPTERS_SOURCE: &str = "YouTube chapters";

/// A cue sheet for `audio_name` with a song at each (start in seconds, title).
pub fn from_chapters(audio_name: &str, songs: &[(f64, String)]) -> String {
    let quoted = |s: &str| s.replace('"', "'").split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = format!("REM SOURCE \"{CHAPTERS_SOURCE}\"\nFILE \"{}\" WAVE\n", quoted(audio_name));
    for (i, (start, title)) in songs.iter().enumerate() {
        let frames = (start.max(0.0) * FRAMES_PER_SEC as f64).round() as u64;
        let (secs, ff) = (frames / FRAMES_PER_SEC, frames % FRAMES_PER_SEC);
        out += &format!("  TRACK {:02} AUDIO\n    TITLE \"{}\"\n", i + 1, quoted(title));
        out += &format!("    INDEX 01 {:02}:{:02}:{ff:02}\n", secs / 60, secs % 60);
    }
    out
}

/// Decodes cue sheet bytes: BOMs first, then UTF-8, then a guess among
/// legacy encodings (Windows-1250 for Central Europe, 1252 for Western, …).
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom_len..]).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    let enc = det.guess(None, chardetng::Utf8Detection::Allow);
    enc.decode_without_bom_handling(bytes).0.into_owned()
}

/// `mm:ss:ff` → frames.
fn parse_time(s: &str) -> Option<u64> {
    let mut p = s.trim().split(':');
    let (m, sec, f) = (p.next()?.parse::<u64>().ok()?, p.next()?.parse::<u64>().ok()?, p.next()?.parse::<u64>().ok()?);
    (sec < 60 && f < FRAMES_PER_SEC).then_some((m * 60 + sec) * FRAMES_PER_SEC + f)
}

/// The rest of a line as a value, without surrounding quotes.
fn value(rest: &str) -> String {
    let r = rest.trim();
    if let Some(stripped) = r.strip_prefix('"') {
        stripped.rsplit_once('"').map(|(v, _)| v).unwrap_or(stripped).to_owned()
    } else {
        r.to_owned()
    }
}

/// `FILE "name.wav" WAVE` → `name.wav`.
fn file_name(rest: &str) -> String {
    let r = rest.trim();
    if let Some(s) = r.strip_prefix('"') {
        s.split_once('"').map(|(v, _)| v.to_owned()).unwrap_or_default()
    } else {
        // Unquoted: everything but the last word (the file type).
        r.rsplit_once(' ').map(|(v, _)| v.to_owned()).unwrap_or_else(|| r.to_owned())
    }
}

pub fn parse(text: &str) -> Cue {
    let mut cue = Cue::default();
    let mut track: Option<CueTrack> = None;
    let flush = |cue: &mut Cue, track: &mut Option<CueTrack>| {
        if let (Some(t), Some(f)) = (track.take(), cue.files.last_mut()) {
            f.tracks.push(t);
        }
    };
    for line in text.lines() {
        let line = line.trim();
        let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match cmd.to_ascii_uppercase().as_str() {
            "FILE" => {
                flush(&mut cue, &mut track);
                cue.files.push(CueFile { name: file_name(rest), tracks: vec![] });
            }
            "TRACK" => {
                flush(&mut cue, &mut track);
                let number = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
                track = Some(CueTrack { number, ..Default::default() });
            }
            "TITLE" => match &mut track {
                Some(t) => t.title = Some(value(rest)),
                None => cue.title = Some(value(rest)),
            },
            "PERFORMER" => match &mut track {
                Some(t) => t.performer = Some(value(rest)),
                None => cue.performer = Some(value(rest)),
            },
            "INDEX" => {
                if let Some(t) = &mut track {
                    let mut p = rest.split_whitespace();
                    let n = p.next().and_then(|n| n.parse::<u32>().ok());
                    let time = p.next().and_then(parse_time);
                    match (n, time) {
                        (Some(0), Some(f)) => t.index0 = Some(f),
                        (Some(1), Some(f)) => t.index1 = f,
                        _ => {}
                    }
                }
            }
            "REM" => {
                let (key, v) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                match key.to_ascii_uppercase().as_str() {
                    "DATE" => cue.date = Some(value(v)),
                    "GENRE" => cue.genre = Some(value(v)),
                    "DISCNUMBER" => cue.disc = value(v).parse().ok(),
                    "SOURCE" => cue.from_chapters = value(v) == CHAPTERS_SOURCE,
                    "TOTALDISCS" => cue.disc_total = value(v).parse().ok(),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    flush(&mut cue, &mut track);
    cue
}

fn stem_lower(name: &str) -> String {
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name);
    n.rsplit_once('.').map(|(s, _)| s).unwrap_or(n).to_lowercase()
}

impl Cue {
    /// The part of the cue sheet for `audio`, matched by file name without
    /// extension (rips often point at "x.wav" next to "x.flac"). A cue with a
    /// single FILE also matches a single audio file of the same stem as the cue.
    pub fn file_for(&self, audio: &Path, cue_path: Option<&Path>) -> Option<&CueFile> {
        let stem = audio.file_stem()?.to_string_lossy().to_lowercase();
        if let Some(f) = self.files.iter().find(|f| stem_lower(&f.name) == stem) {
            return Some(f);
        }
        match (self.files.as_slice(), cue_path) {
            ([only], Some(c)) if c.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase() == stem) => {
                Some(only)
            }
            ([only], None) => Some(only), // embedded cue sheet
            _ => None,
        }
    }
}

/// Cue sheets next to `audio` that describe it.
pub fn find_for(audio: &Path) -> Option<(PathBuf, Cue)> {
    let dir = audio.parent()?;
    let mut cues: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue")))
        .collect();
    cues.sort();
    for c in cues {
        let Ok(bytes) = std::fs::read(&c) else { continue };
        if bytes.len() > 1_000_000 {
            continue;
        }
        let cue = parse(&decode(&bytes));
        if cue.file_for(audio, Some(&c)).is_some_and(|f| f.tracks.len() >= 2) {
            return Some((c, cue));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"REM GENRE Jazz
REM DATE 1959
REM DISCNUMBER 1
REM TOTALDISCS 2
PERFORMER "Miles Davis"
TITLE "Kind of Blue"
FILE "Miles Davis - Kind of Blue.wav" WAVE
  TRACK 01 AUDIO
    TITLE "So What"
    PERFORMER "Miles Davis"
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE "Freddie Freeloader"
    INDEX 00 09:20:50
    INDEX 01 09:22:10
  TRACK 03 AUDIO
    TITLE "Blue in Green"
    INDEX 01 19:08:00
"#;

    #[test]
    fn chapters_survive_a_round_trip() {
        let text = from_chapters("Band - Tapes.m4a", &[(0.0, "One \"live\"".into()), (6125.5, "Kesäyö".into())]);
        let c = parse(&text);
        assert!(c.from_chapters);
        assert_eq!(c.files[0].name, "Band - Tapes.m4a");
        assert_eq!(c.files[0].tracks[0].title.as_deref(), Some("One 'live'"));
        assert_eq!(c.files[0].tracks[1].title.as_deref(), Some("Kesäyö"));
        assert_eq!(c.files[0].tracks[1].index1, 6125 * 75 + 38);
        assert!(!parse(SHEET).from_chapters);
    }

    #[test]
    fn parses_a_typical_sheet() {
        let c = parse(SHEET);
        assert_eq!(c.title.as_deref(), Some("Kind of Blue"));
        assert_eq!(c.performer.as_deref(), Some("Miles Davis"));
        assert_eq!(
            (c.date.as_deref(), c.genre.as_deref(), c.disc, c.disc_total),
            (Some("1959"), Some("Jazz"), Some(1), Some(2))
        );
        assert_eq!(c.files.len(), 1);
        let t = &c.files[0].tracks;
        assert_eq!(t.len(), 3);
        assert_eq!(t[1].title.as_deref(), Some("Freddie Freeloader"));
        assert_eq!(t[1].index0, Some((9 * 60 + 20) * 75 + 50));
        assert_eq!(t[1].index1, (9 * 60 + 22) * 75 + 10);
        assert_eq!(t[0].performer.as_deref(), Some("Miles Davis"));
    }

    #[test]
    fn decodes_windows_1250_and_1252_and_utf8_bom() {
        // "Dvořák – Slovanské tance" in Windows-1250.
        let (cz, _, _) = encoding_rs::WINDOWS_1250.encode("TITLE \"Dvořák: Slovanské tance, Česká suita\"");
        assert!(decode(&cz).contains("Dvořák: Slovanské tance, Česká suita"));
        // "Café Brasileiro – Ação" in Windows-1252.
        let (pt, _, _) = encoding_rs::WINDOWS_1252.encode("TITLE \"Café Brasileiro, Ação e Coração\"");
        assert!(decode(&pt).contains("Café Brasileiro, Ação e Coração"));
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("TITLE \"Ünïcödé\"".as_bytes());
        assert_eq!(decode(&bom), "TITLE \"Ünïcödé\"");
        // UTF-16 with BOM (Windows tools sometimes write it).
        let mut u16 = vec![0xFF, 0xFE];
        for unit in "TITLE \"Ž\"".encode_utf16() {
            u16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode(&u16), "TITLE \"Ž\"");
    }

    #[test]
    fn multi_file_sheets_and_matching() {
        let c = parse(
            "FILE \"CD1.flac\" WAVE\n TRACK 01 AUDIO\n  INDEX 01 00:00:00\n TRACK 02 AUDIO\n  INDEX 01 04:00:00\nFILE \"CD2.flac\" WAVE\n TRACK 03 AUDIO\n  INDEX 01 00:00:00\n",
        );
        assert_eq!(c.files.len(), 2);
        assert_eq!(c.files[1].tracks[0].number, 3);
        assert_eq!(c.file_for(Path::new("/x/cd1.FLAC"), None).unwrap().tracks.len(), 2);
        assert!(c.file_for(Path::new("/x/other.flac"), Some(Path::new("/x/a.cue"))).is_none());
        // A single-FILE cue whose FILE name is stale still matches by the cue's own name.
        let single = parse(SHEET);
        assert!(single.file_for(Path::new("/x/album.flac"), Some(Path::new("/x/album.cue"))).is_some());
        assert!(single.file_for(Path::new("/x/album.flac"), Some(Path::new("/x/other.cue"))).is_none());
        assert!(
            single.file_for(Path::new("/x/Miles Davis - Kind of Blue.flac"), Some(Path::new("/x/z.cue"))).is_some()
        );
    }

    #[test]
    fn tolerates_junk_and_unquoted_values() {
        let c = parse(
            "TITLE Unquoted Album\nFILE album.wav WAVE\nTRACK 1 AUDIO\nINDEX 01 99:99:99\nINDEX 01 01:00:00\nGARBAGE\n",
        );
        assert_eq!(c.title.as_deref(), Some("Unquoted Album"));
        assert_eq!(c.files[0].name, "album.wav");
        assert_eq!(c.files[0].tracks[0].index1, 60 * 75);
    }

    #[test]
    fn finds_the_cue_next_to_the_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Album.cue"), SHEET.replace("Miles Davis - Kind of Blue.wav", "Album.wav"))
            .unwrap();
        std::fs::write(d.path().join("Other.cue"), "FILE \"x.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n").unwrap();
        let (path, cue) = find_for(&d.path().join("Album.flac")).unwrap();
        assert!(path.ends_with("Album.cue"));
        assert_eq!(cue.files[0].tracks.len(), 3);
        assert!(find_for(&d.path().join("Nothing.flac")).is_none());
    }
}
