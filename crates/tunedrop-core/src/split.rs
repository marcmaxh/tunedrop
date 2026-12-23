//! Albums stored as one file: where to cut, and what each song is called.
//!
//! Split points come from, in order of trust: a cue sheet (or the file's
//! chapters), MusicBrainz track lengths refined with silence detection, or
//! silence detection alone. Only cue sheets and chapters count as reliable;
//! everything else is shown to the user for checking before it is used.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::cue::{Cue, CueFile, FRAMES_PER_SEC};
use crate::encode::Cut;
use crate::error::Result;
use crate::ffmpeg::{self, Tools};
use crate::tags::{TagSet, parse_year};

/// A file at least this long, alone in its folder, may be a whole album.
pub const ALBUM_MIN_SECS: f64 = 20.0 * 60.0;
/// Silence-only splitting ignores pauses that would make songs shorter than this.
pub const MIN_TRACK_SECS: f64 = 30.0;
/// How far a silence may be from a MusicBrainz track boundary to snap to it.
pub const SNAP_SECS: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitSource {
    CueSheet,
    Chapters,
    MusicBrainz,
    Silence,
    /// Edited by hand on the split screen.
    Manual,
}

impl SplitSource {
    pub fn reliable(self) -> bool {
        matches!(self, SplitSource::CueSheet | SplitSource::Chapters | SplitSource::Manual)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitTrack {
    /// First sample of the song.
    pub start: u64,
    pub title: Option<String>,
    pub performer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitPlan {
    pub source: SplitSource,
    pub sample_rate: u32,
    pub total_samples: u64,
    pub tracks: Vec<SplitTrack>,
    /// Album-level details (from the cue sheet or the matched release).
    pub album: TagSet,
}

fn frames_to_samples(frames: u64, rate: u32) -> u64 {
    // Exact for every standard rate (44.1k → 588 samples per frame, …).
    frames * rate as u64 / FRAMES_PER_SEC
}

fn secs_to_samples(secs: f64, rate: u32) -> u64 {
    (secs * rate as f64).round().max(0.0) as u64
}

impl SplitPlan {
    pub fn start_secs(&self, i: usize) -> f64 {
        self.tracks[i].start as f64 / self.sample_rate as f64
    }

    pub fn duration_secs(&self, i: usize) -> f64 {
        let end = self.tracks.get(i + 1).map(|t| t.start).unwrap_or(self.total_samples);
        end.saturating_sub(self.tracks[i].start) as f64 / self.sample_rate as f64
    }

    /// At least two songs, in order, each at least a second long, inside the file.
    pub fn is_valid(&self) -> bool {
        let rate = self.sample_rate as u64;
        self.tracks.len() >= 2
            && self.tracks[0].start < self.total_samples
            && self.tracks.windows(2).all(|w| w[1].start >= w[0].start + rate)
            && self.tracks.last().is_some_and(|t| t.start + rate <= self.total_samples)
    }

    /// Sample-exact cuts: each song runs to the next one's start, so pregaps
    /// stay with the song before (as CD players and iTunes expect).
    pub fn cuts(&self) -> Vec<Cut> {
        (0..self.tracks.len())
            .map(|i| Cut { start_sample: self.tracks[i].start, end_sample: self.tracks.get(i + 1).map(|t| t.start) })
            .collect()
    }

    /// Tags for song `i`: the file's own album details, filled in from the
    /// cue sheet / release, then this song's title, artist and number.
    pub fn tags(&self, i: usize, file_tags: &TagSet) -> TagSet {
        let a = &self.album;
        let t = &self.tracks[i];
        TagSet {
            title: t.title.clone().or_else(|| Some(format!("Track {}", i + 1))),
            artist: t.performer.clone().or_else(|| a.album_artist.clone()).or_else(|| file_tags.artist.clone()),
            album: file_tags.album.clone().or_else(|| a.album.clone()),
            album_artist: file_tags
                .album_artist
                .clone()
                .or_else(|| a.album_artist.clone())
                .or_else(|| file_tags.artist.clone()),
            track: Some(i as u32 + 1),
            track_total: Some(self.tracks.len() as u32),
            disc: file_tags.disc.or(a.disc),
            disc_total: file_tags.disc_total.or(a.disc_total),
            year: file_tags.year.or(a.year),
            genre: file_tags.genre.clone().or_else(|| a.genre.clone()),
            compilation: file_tags.compilation || a.compilation,
        }
    }
}

/// From a cue sheet: song 1 starts at the very beginning (any lead-in stays
/// with it), the others at INDEX 01.
pub fn from_cue(cue: &Cue, file: &CueFile, sample_rate: u32, total_samples: u64) -> Option<SplitPlan> {
    let tracks = file
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| SplitTrack {
            start: if i == 0 { 0 } else { frames_to_samples(t.index1, sample_rate) },
            title: t.title.clone(),
            performer: t.performer.clone().or_else(|| cue.performer.clone()),
        })
        .collect();
    let album = TagSet {
        album: cue.title.clone(),
        album_artist: cue.performer.clone(),
        year: cue.date.as_deref().and_then(parse_year),
        genre: cue.genre.clone(),
        disc: cue.disc,
        disc_total: cue.disc_total,
        ..Default::default()
    };
    let source = if cue.from_chapters { SplitSource::Chapters } else { SplitSource::CueSheet };
    let plan = SplitPlan { source, sample_rate, total_samples, tracks, album };
    plan.is_valid().then_some(plan)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub start_secs: f64,
    pub title: Option<String>,
}

pub fn from_chapters(chapters: &[Chapter], sample_rate: u32, total_samples: u64) -> Option<SplitPlan> {
    let tracks = chapters
        .iter()
        .enumerate()
        .map(|(i, c)| SplitTrack {
            start: if i == 0 { 0 } else { secs_to_samples(c.start_secs, sample_rate) },
            title: c.title.clone(),
            performer: None,
        })
        .collect();
    let plan =
        SplitPlan { source: SplitSource::Chapters, sample_rate, total_samples, tracks, album: TagSet::default() };
    plan.is_valid().then_some(plan)
}

/// Where a silence ends (minus a breath), i.e. just before the next song starts.
fn silence_boundary(s: &(f64, f64)) -> f64 {
    (s.1 - 0.25).max(s.0)
}

/// From MusicBrainz track lengths, each boundary moved to a nearby silence
/// when there is one (live and gapless albums have none; those keep the
/// MusicBrainz time).
pub fn from_lengths(
    lengths: &[(f64, Option<String>)],
    silences: &[(f64, f64)],
    sample_rate: u32,
    total_samples: u64,
) -> SplitPlan {
    let mut tracks = Vec::new();
    let mut at = 0.0;
    for (i, (len, title)) in lengths.iter().enumerate() {
        let start = if i == 0 {
            0.0
        } else {
            silences
                .iter()
                .map(silence_boundary)
                .filter(|b| (b - at).abs() <= SNAP_SECS)
                .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
                .unwrap_or(at)
        };
        tracks.push(SplitTrack { start: secs_to_samples(start, sample_rate), title: title.clone(), performer: None });
        at += len;
    }
    SplitPlan { source: SplitSource::MusicBrainz, sample_rate, total_samples, tracks, album: TagSet::default() }
}

/// From silences alone: unreliable for live and gapless albums.
pub fn from_silences(silences: &[(f64, f64)], sample_rate: u32, total_samples: u64) -> SplitPlan {
    let total = total_samples as f64 / sample_rate as f64;
    let mut starts = vec![0.0];
    for s in silences {
        let b = silence_boundary(s);
        if b - starts.last().unwrap() >= MIN_TRACK_SECS && total - b >= MIN_TRACK_SECS {
            starts.push(b);
        }
    }
    SplitPlan {
        source: SplitSource::Silence,
        sample_rate,
        total_samples,
        tracks: starts
            .into_iter()
            .map(|s| SplitTrack { start: secs_to_samples(s, sample_rate), title: None, performer: None })
            .collect(),
        album: TagSet::default(),
    }
}

/// A single long file alone in its folder may well be a whole album.
pub fn looks_like_album(duration_secs: f64, audio_files_in_folder: usize) -> bool {
    duration_secs >= ALBUM_MIN_SECS && audio_files_in_folder == 1
}

/// `silence_start: 12.3` / `silence_end: 14.1 | …` pairs from FFmpeg's log.
pub fn parse_silencedetect(log: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut start: Option<f64> = None;
    for line in log.lines() {
        if let Some(v) = line.split("silence_start:").nth(1) {
            start = v.split_whitespace().next().and_then(|n| n.parse().ok());
        } else if let Some(v) = line.split("silence_end:").nth(1)
            && let (Some(s), Some(e)) = (start.take(), v.split_whitespace().next().and_then(|n| n.parse::<f64>().ok()))
        {
            out.push((s.max(0.0), e));
        }
    }
    out
}

/// Finds pauses of at least 0.8 s below -50 dB.
pub async fn detect_silences(tools: &Tools, path: &Path, cancel: &CancellationToken) -> Result<Vec<(f64, f64)>> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "info", "-nostats", "-i"]).arg(path);
    cmd.args(["-map", "0:a:0", "-af", "silencedetect=noise=-50dB:d=0.8", "-f", "null", "-"]);
    let out = ffmpeg::run(cmd, cancel).await?;
    Ok(parse_silencedetect(&out.stderr))
}

/// A few seconds around `at_secs` as a small MP3, for listening to a split point.
pub async fn preview(tools: &Tools, path: &Path, at_secs: f64, cancel: &CancellationToken) -> Result<Vec<u8>> {
    clip(tools, path, (at_secs - 3.0).max(0.0), 6.0, cancel).await
}

/// `secs` seconds from `from` as a small MP3, for playing in the window.
pub async fn clip(tools: &Tools, path: &Path, from: f64, secs: f64, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "error", "-ss", &format!("{from:.3}"), "-t", &format!("{secs:.3}"), "-i"]).arg(path);
    cmd.args(["-map", "0:a:0", "-ac", "2", "-ar", "44100", "-c:a", "libmp3lame", "-b:a", "128k", "-f", "mp3", "-"]);
    Ok(ffmpeg::run(cmd, cancel).await?.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cue::parse;

    const RATE: u32 = 44_100;

    fn sheet() -> Cue {
        parse(
            "PERFORMER \"Band\"\nTITLE \"Live\"\nREM DATE 1975\nFILE \"live.wav\" WAVE\n\
             TRACK 01 AUDIO\nTITLE \"Intro\"\nINDEX 00 00:00:00\nINDEX 01 00:02:00\n\
             TRACK 02 AUDIO\nTITLE \"Song\"\nPERFORMER \"Guest\"\nINDEX 00 03:58:00\nINDEX 01 04:00:37\n\
             TRACK 03 AUDIO\nTITLE \"Encore\"\nINDEX 01 08:00:00\n",
        )
    }

    #[test]
    fn cue_points_are_sample_exact_and_keep_pregaps_with_the_previous_song() {
        let cue = sheet();
        let total = 600 * RATE as u64;
        let plan = from_cue(&cue, &cue.files[0], RATE, total).unwrap();
        assert_eq!(plan.tracks[0].start, 0, "lead-in stays with song 1");
        // 04:00:37 = 240 s + 37 frames = 240*44100 + 37*588 samples.
        assert_eq!(plan.tracks[1].start, 240 * 44_100 + 37 * 588);
        assert_eq!(plan.tracks[2].start, 480 * 44_100);
        let cuts = plan.cuts();
        assert_eq!(cuts[0].end_sample, Some(plan.tracks[1].start), "pregap of song 2 ends song 1");
        assert_eq!(cuts[1].start_sample, plan.tracks[1].start);
        assert_eq!(cuts[2].end_sample, None);
        // Cuts tile the whole file without gaps or overlaps.
        for w in cuts.windows(2) {
            assert_eq!(w[0].end_sample, Some(w[1].start_sample));
        }
    }

    #[test]
    fn cue_frames_convert_exactly_at_other_rates() {
        assert_eq!(frames_to_samples(75, 48_000), 48_000);
        assert_eq!(frames_to_samples(1, 96_000), 1_280);
        assert_eq!(frames_to_samples(1, 352_800), 4_704); // decoded DSD64
    }

    #[test]
    fn tags_for_split_songs() {
        let cue = sheet();
        let plan = from_cue(&cue, &cue.files[0], RATE, 600 * RATE as u64).unwrap();
        let file_tags = TagSet { genre: Some("Rock".into()), ..Default::default() };
        let t = plan.tags(1, &file_tags);
        assert_eq!(t.title.as_deref(), Some("Song"));
        assert_eq!(t.artist.as_deref(), Some("Guest"));
        assert_eq!(t.album.as_deref(), Some("Live"));
        assert_eq!(t.album_artist.as_deref(), Some("Band"));
        assert_eq!((t.track, t.track_total, t.year), (Some(2), Some(3), Some(1975)));
        assert_eq!(t.genre.as_deref(), Some("Rock"), "the file's own tags win");
        assert_eq!(plan.tags(0, &file_tags).artist.as_deref(), Some("Band"));
    }

    #[test]
    fn invalid_sheets_are_rejected() {
        let cue = parse("FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 20:00:00\n");
        assert!(from_cue(&cue, &cue.files[0], RATE, 60 * RATE as u64).is_none(), "track beyond the end");
        let one = parse("FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n");
        assert!(from_cue(&one, &one.files[0], RATE, 60 * RATE as u64).is_none(), "nothing to split");
        let backwards = parse(
            "FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:30:00\nTRACK 03 AUDIO\nINDEX 01 00:10:00\n",
        );
        assert!(from_cue(&backwards, &backwards.files[0], RATE, 60 * RATE as u64).is_none());
    }

    #[test]
    fn musicbrainz_lengths_snap_to_nearby_silence_only() {
        let lengths = vec![(100.0, Some("A".into())), (100.0, Some("B".into())), (100.0, Some("C".into()))];
        // A pause right before 102 s; none near 200 s (gapless there).
        let silences = vec![(101.0, 102.5)];
        let p = from_lengths(&lengths, &silences, RATE, 300 * RATE as u64);
        assert_eq!(p.start_secs(1), 102.25);
        assert_eq!(p.start_secs(2), 200.0);
        assert_eq!(p.tracks[2].title.as_deref(), Some("C"));
        assert!(!p.source.reliable());
    }

    #[test]
    fn silences_alone_skip_short_gaps_and_the_ends() {
        let silences = vec![(0.0, 1.0), (10.0, 11.0), (100.0, 102.0), (250.0, 252.0), (290.0, 300.0)];
        let p = from_silences(&silences, RATE, 300 * RATE as u64);
        let starts: Vec<f64> = (0..p.tracks.len()).map(|i| p.start_secs(i)).collect();
        assert_eq!(starts, vec![0.0, 101.75, 251.75]);
        assert_eq!(p.source, SplitSource::Silence);
    }

    #[test]
    fn silencedetect_log_parsing() {
        let log = "[silencedetect @ 0x1] silence_start: 99.5\n[silencedetect @ 0x1] silence_end: 101.25 | silence_duration: 1.75\n\
                   [silencedetect @ 0x1] silence_start: -0.01\n[silencedetect @ 0x1] silence_end: 0.9 | silence_duration: 0.9\n";
        assert_eq!(parse_silencedetect(log), vec![(99.5, 101.25), (0.0, 0.9)]);
    }

    #[test]
    fn album_detection_needs_a_long_lonely_file() {
        assert!(looks_like_album(45.0 * 60.0, 1));
        assert!(!looks_like_album(45.0 * 60.0, 3), "a long track among others");
        assert!(!looks_like_album(8.0 * 60.0, 1));
    }
}
