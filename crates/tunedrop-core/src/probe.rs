//! Identifies what a file really contains, using ffprobe (never the extension).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::audio::{AudioInfo, Codec, SourceKind};
use crate::error::{CoreError, Result};
use crate::ffmpeg::{self, Tools};
use crate::tags::TagSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Probed {
    pub path: PathBuf,
    pub container: String,
    pub audio: AudioInfo,
    pub tags: TagSet,
    /// Index of an embedded picture stream (front cover preferred).
    pub cover_stream: Option<usize>,
    /// Embedded cue sheet text (FLAC/WavPack/APE `CUESHEET` tag), if any.
    pub embedded_cue: Option<String>,
    /// Chapter marks (some single-file albums carry them instead of a cue sheet).
    #[serde(default)]
    pub chapters: Vec<crate::split::Chapter>,
    /// FFmpeg's codec name, for reports.
    pub codec_name: String,
}

// ---- ffprobe JSON ----

#[derive(Deserialize)]
struct FfJson {
    #[serde(default)]
    streams: Vec<FfStream>,
    format: Option<FfFormat>,
    #[serde(default)]
    chapters: Vec<FfChapter>,
}

#[derive(Deserialize)]
struct FfChapter {
    start_time: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct FfStream {
    index: usize,
    codec_type: Option<String>,
    codec_name: Option<String>,
    sample_fmt: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    bits_per_sample: Option<u32>,
    bits_per_raw_sample: Option<String>,
    bit_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    disposition: BTreeMap<String, i64>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct FfFormat {
    format_name: Option<String>,
    duration: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

fn num<T: std::str::FromStr>(s: &Option<String>) -> Option<T> {
    s.as_deref().and_then(|v| v.trim().parse().ok())
}

pub async fn probe(tools: &Tools, path: &Path, cancel: &CancellationToken) -> Result<Probed> {
    let mut cmd = tools.ffprobe_cmd();
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"]);
    cmd.arg(path);
    let out = ffmpeg::run(cmd, cancel)
        .await
        .map_err(|e| if e.is_cancelled() { e } else { CoreError::new("error.probe_failed", e.detail) })?;
    let json: FfJson = serde_json::from_slice(&out.stdout)
        .map_err(|e| CoreError::new("error.probe_failed", format!("bad ffprobe json: {e}")))?;
    let mut probed = interpret(path, json)?;
    refine_bit_depth(tools, path, &mut probed, cancel).await?;
    Ok(probed)
}

fn interpret(path: &Path, json: FfJson) -> Result<Probed> {
    let format = json.format.ok_or_else(|| CoreError::new("error.probe_failed", "no format section"))?;
    let stream = json
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .ok_or_else(|| CoreError::new("error.no_audio", "no audio stream"))?;
    let sample_rate: u32 = num(&stream.sample_rate).unwrap_or(0);
    let channels = stream.channels.unwrap_or(0);
    if sample_rate == 0 || channels == 0 {
        return Err(CoreError::new("error.probe_failed", "audio stream without sample rate or channels"));
    }
    let codec_name = stream.codec_name.clone().unwrap_or_default();
    let mut codec = Codec::from_ffmpeg(&codec_name);
    if codec == Codec::WavPack && wavpack_is_lossy(path) {
        codec = Codec::WavPackLossy;
    }
    let sample_fmt = stream.sample_fmt.as_deref().unwrap_or("");
    let float = codec.kind() == Some(SourceKind::Lossless)
        && (sample_fmt.starts_with("flt") || sample_fmt.starts_with("dbl") || codec_name.starts_with("pcm_f"));
    let bit_depth = if codec.kind() == Some(SourceKind::Lossless) && !float {
        let raw = num::<u8>(&stream.bits_per_raw_sample).filter(|&b| b > 0);
        let from_codec = codec_name
            .strip_prefix("pcm_")
            .and_then(|r| r[1..].trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse::<u8>().ok());
        let from_fmt = match sample_fmt.trim_end_matches('p') {
            "u8" => Some(8),
            "s16" => Some(16),
            _ => None,
        };
        raw.or(from_codec).or(stream.bits_per_sample.map(|b| b as u8).filter(|&b| b > 0)).or(from_fmt)
    } else {
        None
    };
    let duration = num::<f64>(&stream.duration).or_else(|| num(&format.duration)).unwrap_or(0.0);
    let bitrate_kbps = if codec.kind() == Some(SourceKind::Lossy) || codec == Codec::Other {
        num::<f64>(&stream.bit_rate)
            .or_else(|| num(&format.bit_rate))
            .map(|b| (b / 1000.0).round() as u32)
            .filter(|&k| k > 0)
    } else {
        None
    };
    let pictures: Vec<&FfStream> = json
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("video") && s.disposition.get("attached_pic") == Some(&1))
        .collect();
    let cover_stream = pictures
        .iter()
        .find(|s| s.tags.get("comment").is_some_and(|c| c.eq_ignore_ascii_case("Cover (front)")))
        .or(pictures.first())
        .map(|s| s.index);
    let embedded_cue = format
        .tags
        .iter()
        .chain(stream.tags.iter())
        .find(|(k, _)| k.eq_ignore_ascii_case("cuesheet"))
        .map(|(_, v)| v.clone());

    Ok(Probed {
        path: path.to_path_buf(),
        container: format.format_name.clone().unwrap_or_default(),
        audio: AudioInfo { codec, bit_depth, float, sample_rate, channels, bitrate_kbps, duration_secs: duration },
        tags: with_file_name_hints(TagSet::from_ffprobe(&[&format.tags, &stream.tags]), path),
        cover_stream,
        embedded_cue,
        chapters: json
            .chapters
            .iter()
            .filter_map(|c| {
                Some(crate::split::Chapter {
                    start_secs: num(&c.start_time)?,
                    title: c.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case("title")).map(|(_, v)| v.clone()),
                })
            })
            .collect(),
        codec_name,
    })
}

/// Untagged files are often named "Artist - Title" or "03 - Title": fill a
/// missing title, artist or track number from the name. Real tags always win.
fn with_file_name_hints(mut tags: TagSet, path: &Path) -> TagSet {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let hint = crate::musicbrainz::parse_file_name(&stem);
    if tags.title.is_none() {
        tags.title = hint.title;
        if tags.artist.is_none() {
            tags.artist = hint.artist;
        }
        if tags.track.is_none() {
            tags.track = hint.track;
        }
    }
    tags
}

/// A 32-bit container may hold 24-bit (or 16-bit) audio. Read the real
/// depth: first from the WAV header, otherwise by measuring the samples.
async fn refine_bit_depth(tools: &Tools, path: &Path, p: &mut Probed, cancel: &CancellationToken) -> Result<()> {
    if p.audio.bit_depth.is_none_or(|b| b <= 24) {
        return Ok(());
    }
    if let Some(valid) = wav_valid_bits(path).filter(|&b| b > 0 && b < 32) {
        p.audio.bit_depth = Some(valid);
        return Ok(());
    }
    if let Some(measured) = measure_bit_depth(tools, path, cancel).await? {
        p.audio.bit_depth = Some(measured.min(32));
    }
    Ok(())
}

/// Effective bit depth from the first minute, using FFmpeg's `astats`.
pub async fn measure_bit_depth(tools: &Tools, path: &Path, cancel: &CancellationToken) -> Result<Option<u8>> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "info", "-t", "60", "-i"]).arg(path);
    cmd.args(["-map", "0:a:0", "-af", "astats=measure_perchannel=none:measure_overall=Bit_depth", "-f", "null", "-"]);
    let out = ffmpeg::run(cmd, cancel).await?;
    Ok(parse_astats_bit_depth(&out.stderr))
}

/// `Bit depth: 20/24/24/24` → 24 (the second figure is the depth in use).
fn parse_astats_bit_depth(log: &str) -> Option<u8> {
    let line = log.lines().rev().find(|l| l.contains("Bit depth:"))?;
    let values = line.split("Bit depth:").nth(1)?.trim();
    let mut parts = values.split('/');
    let first = parts.next()?;
    parts.next().unwrap_or(first).trim().parse().ok()
}

/// `wValidBitsPerSample` from a WAVE_FORMAT_EXTENSIBLE header.
fn wav_valid_bits(path: &Path) -> Option<u8> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    let buf = &buf[..n];
    if buf.len() < 12 || !(buf.starts_with(b"RIFF") || buf.starts_with(b"RF64")) || &buf[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12;
    while pos + 8 <= buf.len() {
        let id = &buf[pos..pos + 4];
        let size = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().ok()?) as usize;
        let data = pos + 8;
        if id == b"fmt " {
            let fmt = buf.get(data..data + size.min(40))?;
            let tag = u16::from_le_bytes(fmt.get(0..2)?.try_into().ok()?);
            if tag == 0xFFFE && fmt.len() >= 20 {
                return Some(u16::from_le_bytes(fmt[18..20].try_into().ok()?) as u8);
            }
            return None;
        }
        pos = data + size + (size & 1);
    }
    None
}

/// WavPack hybrid files are lossy unless their `.wvc` correction file is next to them.
fn wavpack_is_lossy(path: &Path) -> bool {
    const HYBRID_FLAG: u32 = 0x8;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = [0u8; 32];
    if f.read_exact(&mut h).is_err() || &h[0..4] != b"wvpk" {
        return false;
    }
    let flags = u32::from_le_bytes(h[24..28].try_into().unwrap());
    flags & HYBRID_FLAG != 0 && !path.with_extension("wvc").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn astats_parsing() {
        assert_eq!(parse_astats_bit_depth("[Parsed_astats_0 @ 0x1] Bit depth: 20/24/24/24\n"), Some(24));
        assert_eq!(parse_astats_bit_depth("[x] Bit depth: 12/16/16/16"), Some(16));
        assert_eq!(parse_astats_bit_depth("[x] Bit depth: 16"), Some(16));
        assert_eq!(parse_astats_bit_depth("nothing"), None);
    }

    #[test]
    fn interprets_alac_in_m4a_by_codec_not_extension() {
        let json: FfJson = serde_json::from_str(r#"{
            "streams":[{"index":0,"codec_type":"audio","codec_name":"alac","sample_fmt":"s32p","sample_rate":"96000","channels":2,"bits_per_raw_sample":"24","duration":"10.0"},
                       {"index":1,"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"10.0","bit_rate":"2000000","tags":{"title":"T","track":"2/9"}}}"#).unwrap();
        let p = interpret(Path::new("x.m4a"), json).unwrap();
        assert_eq!(p.audio.codec, Codec::Alac);
        assert_eq!(p.audio.bit_depth, Some(24));
        assert_eq!(p.audio.bitrate_kbps, None);
        assert_eq!(p.cover_stream, Some(1));
        assert_eq!((p.tags.track, p.tags.track_total), (Some(2), Some(9)));
    }

    #[test]
    fn interprets_aac_in_m4a_as_lossy_with_bitrate() {
        let json: FfJson = serde_json::from_str(r#"{
            "streams":[{"index":0,"codec_type":"audio","codec_name":"aac","sample_fmt":"fltp","sample_rate":"44100","channels":2,"bit_rate":"256000","duration":"10.0"}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"10.0"}}"#).unwrap();
        let p = interpret(Path::new("x.m4a"), json).unwrap();
        assert_eq!(p.audio.codec, Codec::Aac);
        assert_eq!(p.audio.bitrate_kbps, Some(256));
        assert_eq!(p.audio.bit_depth, None);
    }

    #[test]
    fn pcm_depth_from_codec_name_and_float_detection() {
        let mk = |codec: &str, fmt: &str| -> Probed {
            let json: FfJson = serde_json::from_str(&format!(r#"{{"streams":[{{"index":0,"codec_type":"audio","codec_name":"{codec}","sample_fmt":"{fmt}","sample_rate":"48000","channels":2}}],"format":{{"format_name":"wav"}}}}"#)).unwrap();
            interpret(Path::new("x.wav"), json).unwrap()
        };
        assert_eq!(mk("pcm_s24le", "s32").audio.bit_depth, Some(24));
        assert_eq!(mk("pcm_s16be", "s16").audio.bit_depth, Some(16));
        assert_eq!(mk("pcm_s32le", "s32").audio.bit_depth, Some(32));
        let f = mk("pcm_f32le", "flt");
        assert!(f.audio.float);
        assert_eq!(f.audio.bit_depth, None);
    }

    #[test]
    fn reads_valid_bits_from_extensible_wav_header() {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&0xFFFEu16.to_le_bytes()); // WAVE_FORMAT_EXTENSIBLE
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&48_000u32.to_le_bytes());
        fmt.extend_from_slice(&(48_000u32 * 8).to_le_bytes());
        fmt.extend_from_slice(&8u16.to_le_bytes());
        fmt.extend_from_slice(&32u16.to_le_bytes()); // container bits
        fmt.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        fmt.extend_from_slice(&24u16.to_le_bytes()); // valid bits
        fmt.extend_from_slice(&[0u8; 20]);
        let mut wav = b"RIFF\0\0\0\0WAVE".to_vec();
        wav.extend_from_slice(b"LIST");
        wav.extend_from_slice(&3u32.to_le_bytes());
        wav.extend_from_slice(b"abc\0"); // odd size + pad byte
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        wav.extend_from_slice(&fmt);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.wav");
        std::fs::write(&p, &wav).unwrap();
        assert_eq!(wav_valid_bits(&p), Some(24));
        std::fs::write(&p, b"not a wav").unwrap();
        assert_eq!(wav_valid_bits(&p), None);
    }

    #[test]
    fn untagged_files_get_title_artist_and_track_from_their_name() {
        let t = with_file_name_hints(TagSet::default(), Path::new("/x/Miles Davis - So What.flac"));
        assert_eq!((t.title.as_deref(), t.artist.as_deref()), (Some("So What"), Some("Miles Davis")));
        let t = with_file_name_hints(TagSet::default(), Path::new("/x/03 - Blue in Green.flac"));
        assert_eq!((t.title.as_deref(), t.artist, t.track), (Some("Blue in Green"), None, Some(3)));
        let t = with_file_name_hints(TagSet::default(), Path::new("/x/04. Miles Davis - All Blues.mp3"));
        assert_eq!(
            (t.title.as_deref(), t.artist.as_deref(), t.track),
            (Some("All Blues"), Some("Miles Davis"), Some(4))
        );
        // Real tags always win; the name isn't used at all then.
        let tagged = TagSet { title: Some("Tagged".into()), ..Default::default() };
        let t = with_file_name_hints(tagged, Path::new("/x/Someone - Else.flac"));
        assert_eq!((t.title.as_deref(), t.artist), (Some("Tagged"), None));
        // A title with a dash inside, but no artist in front, stays whole.
        let t = with_file_name_hints(TagSet::default(), Path::new("/x/Intro.flac"));
        assert_eq!(t.title.as_deref(), Some("Intro"));
    }

    #[test]
    fn empty_audio_stream_is_an_error() {
        let json: FfJson = serde_json::from_str(r#"{"streams":[{"index":0,"codec_type":"audio","codec_name":"flac","sample_rate":"0","channels":0}],"format":{"format_name":"flac"}}"#).unwrap();
        assert_eq!(interpret(Path::new("x.flac"), json).unwrap_err().message.key, "error.probe_failed");
    }

    #[test]
    fn no_audio_stream_is_an_error() {
        let json: FfJson = serde_json::from_str(
            r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264"}],"format":{"format_name":"mp4"}}"#,
        )
        .unwrap();
        assert_eq!(interpret(Path::new("x.mp4"), json).unwrap_err().message.key, "error.no_audio");
    }
}
