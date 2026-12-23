//! Turns an [`EncodeSpec`] into FFmpeg arguments and runs one track.

use std::ffi::OsString;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::error::Result;
use crate::ffmpeg::{self, Tools};
use crate::profile::OutputFormat;
use crate::quality::{EncodeSpec, RateControl};

/// Optional cut of the source (for albums in one file), in samples at the
/// source rate so splits are sample-accurate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Cut {
    pub start_sample: u64,
    pub end_sample: Option<u64>,
}

/// The audio filter chain: cut, album gain, then one high-quality soxr pass
/// for rate, low-pass and dithered bit-depth reduction.
pub fn filter_chain(spec: &EncodeSpec, source_rate: u32, cut: Option<Cut>) -> String {
    let mut f: Vec<String> = Vec::new();
    if let Some(c) = cut {
        let mut s = format!("atrim=start_sample={}", c.start_sample);
        if let Some(end) = c.end_sample {
            s.push_str(&format!(":end_sample={end}"));
        }
        f.push(s);
        f.push("asetpts=PTS-STARTPTS".into());
    }
    if spec.gain_db.abs() > 0.001 {
        f.push(format!("volume={:.2}dB", spec.gain_db));
    }
    let mut r = vec!["resampler=soxr".to_owned(), "precision=28".to_owned(), format!("osr={}", spec.sample_rate)];
    if let Some(lp) = spec.lowpass_hz {
        let cutoff = (lp as f64 / (spec.sample_rate as f64 / 2.0)).clamp(0.1, 0.99);
        r.push(format!("cutoff={cutoff:.3}"));
    }
    if let Some(fmt) = sample_format(spec) {
        r.push(format!("osf={fmt}"));
    }
    if spec.dither {
        r.push("dither_method=triangular".into());
        // 24-bit output travels as 32-bit samples; dither at the 24th bit, not the 32nd.
        if spec.bit_depth == Some(24) {
            r.push("dither_scale=256".into());
        }
    }
    let needs_resampler =
        spec.sample_rate != source_rate || spec.lowpass_hz.is_some() || spec.dither || sample_format(spec).is_some();
    if needs_resampler {
        f.push(format!("aresample={}", r.join(":")));
    }
    f.join(",")
}

/// Sample format the encoder needs for the requested bit depth.
fn sample_format(spec: &EncodeSpec) -> Option<&'static str> {
    let depth = spec.bit_depth?;
    Some(match spec.format {
        OutputFormat::Alac if depth > 16 => "s32p",
        OutputFormat::Alac => "s16p",
        OutputFormat::Wav if depth <= 8 => "u8",
        _ if depth > 16 => "s32",
        _ => "s16",
    })
}

pub fn ffmpeg_args(
    input: &Path,
    spec: &EncodeSpec,
    source_rate: u32,
    cut: Option<Cut>,
    output: &Path,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |s: &str| a.push(s.into());
    push("-v");
    push("error");
    push("-i");
    a.push(input.into());
    let mut push = |s: &str| a.push(s.into());
    for s in ["-map", "0:a:0", "-map_metadata", "-1", "-map_chapters", "-1", "-fflags", "+bitexact"] {
        push(s);
    }
    let chain = filter_chain(spec, source_rate, cut);
    if !chain.is_empty() {
        push("-af");
        push(&chain);
    }
    push("-ac");
    push(&spec.channels.to_string());
    match spec.format {
        OutputFormat::Mp3 => {
            push("-c:a");
            push("libmp3lame");
            match spec.rate {
                RateControl::Cbr(k) => {
                    push("-b:a");
                    push(&format!("{k}k"));
                }
                RateControl::Vbr(v) => {
                    push("-q:a");
                    push(&v.lame_quality().to_string());
                }
                RateControl::Lossless => {}
            }
            // Tags are written afterwards as ID3v2.3; the LAME/Xing header
            // (with gapless info) is kept.
            for s in ["-id3v2_version", "0", "-write_xing", "1", "-f", "mp3"] {
                push(s);
            }
        }
        OutputFormat::Aac => {
            push("-c:a");
            push("aac");
            if let RateControl::Cbr(k) = spec.rate {
                push("-b:a");
                push(&format!("{k}k"));
            }
            // Sample-exact edit list (gapless), whatever FFmpeg's default timescale.
            for s in ["-movie_timescale", &spec.sample_rate.to_string(), "-movflags", "+faststart", "-f", "ipod"] {
                push(s);
            }
        }
        OutputFormat::Alac => {
            for s in [
                "-c:a",
                "alac",
                "-movie_timescale",
                &spec.sample_rate.to_string(),
                "-movflags",
                "+faststart",
                "-f",
                "ipod",
            ] {
                push(s);
            }
        }
        OutputFormat::Flac => {
            push("-c:a");
            push("flac");
            push("-compression_level");
            push(&spec.flac_compression.min(8).to_string());
            if let Some(d) = spec.bit_depth.filter(|&d| d > 16) {
                push("-bits_per_raw_sample");
                push(&d.to_string());
            }
            push("-f");
            push("flac");
        }
        OutputFormat::Wav => {
            let codec = match spec.bit_depth.unwrap_or(16) {
                0..=8 => "pcm_u8",
                9..=16 => "pcm_s16le",
                _ => "pcm_s24le",
            };
            for s in ["-c:a", codec, "-rf64", "auto", "-f", "wav"] {
                push(s);
            }
        }
        OutputFormat::Aiff => {
            let codec = if spec.bit_depth.unwrap_or(16) > 16 { "pcm_s24be" } else { "pcm_s16be" };
            for s in ["-c:a", codec, "-f", "aiff"] {
                push(s);
            }
        }
    }
    if spec.format == OutputFormat::Alac
        && let Some(d) = spec.bit_depth.filter(|&d| d > 16)
    {
        push("-bits_per_raw_sample");
        push(&d.to_string());
    }
    a.push(output.into());
    a
}

/// The part of a source file to encode.
pub struct Input<'a> {
    pub path: &'a Path,
    pub sample_rate: u32,
    pub cut: Option<Cut>,
}

/// Encodes one track into `output` (a staging path).
pub async fn encode(
    tools: &Tools,
    input: &Input<'_>,
    spec: &EncodeSpec,
    output: &Path,
    cancel: &CancellationToken,
    on_progress: impl FnMut(f64),
) -> Result<()> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(ffmpeg_args(input.path, spec, input.sample_rate, input.cut, output));
    ffmpeg::run_with_progress(cmd, cancel, on_progress).await.map(|_| ())
}

/// Rewraps MP3/AAC audio unchanged into the container iTunes expects. A cut
/// is made between audio frames (about 1/40 s), so nothing is re-encoded.
pub async fn remux(
    tools: &Tools,
    input: &Input<'_>,
    ext: &str,
    output: &Path,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "error"]);
    if let Some(cut) = input.cut {
        let secs = |samples: u64| format!("{:.6}", samples as f64 / input.sample_rate.max(1) as f64);
        cmd.args(["-ss", &secs(cut.start_sample)]);
        if let Some(end) = cut.end_sample {
            cmd.args(["-t", &secs(end.saturating_sub(cut.start_sample))]);
        }
    }
    cmd.arg("-i").arg(input.path);
    cmd.args(["-map", "0:a:0", "-map_metadata", "-1", "-map_chapters", "-1"]);
    cmd.args(["-c:a", "copy", "-fflags", "+bitexact"]);
    if ext == "mp3" {
        cmd.args(["-id3v2_version", "0", "-f", "mp3"]);
    } else {
        cmd.args(["-movie_timescale", &input.sample_rate.to_string(), "-movflags", "+faststart", "-f", "ipod"]);
    }
    cmd.arg(output);
    ffmpeg::run(cmd, cancel).await.map(|_| ())
}

/// Extracts an embedded picture stream as raw bytes.
pub async fn extract_picture(
    tools: &Tools,
    input: &Path,
    stream: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>> {
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "error", "-i"]).arg(input);
    cmd.args(["-map", &format!("0:{stream}"), "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "-"]);
    Ok(ffmpeg::run(cmd, cancel).await?.stdout)
}

/// Loudest true peak (dBFS) after the same rate conversion as the real
/// encode, used for DSD album gain.
pub async fn measure_true_peak(
    tools: &Tools,
    input: &Path,
    spec: &EncodeSpec,
    source_rate: u32,
    cancel: &CancellationToken,
) -> Result<f64> {
    let mut probe_spec = spec.clone();
    probe_spec.gain_db = 0.0;
    probe_spec.bit_depth = None;
    probe_spec.dither = false;
    let mut chain = filter_chain(&probe_spec, source_rate, None);
    if !chain.is_empty() {
        chain.push(',');
    }
    chain.push_str("ebur128=peak=true:framelog=quiet");
    let mut cmd = tools.ffmpeg_cmd();
    cmd.args(["-v", "info", "-nostats", "-i"]).arg(input);
    cmd.args(["-map", "0:a:0", "-af", &chain, "-f", "null", "-"]);
    let out = ffmpeg::run(cmd, cancel).await?;
    Ok(parse_true_peak(&out.stderr).unwrap_or(0.0))
}

fn parse_true_peak(log: &str) -> Option<f64> {
    let mut in_true_peak = false;
    for line in log.lines() {
        let l = line.trim();
        if l.starts_with("True peak:") {
            in_true_peak = true;
        } else if in_true_peak && l.starts_with("Peak:") {
            return l.trim_start_matches("Peak:").trim().trim_end_matches("dBFS").trim().parse().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Mp3Vbr;

    fn spec(format: OutputFormat, rate: RateControl, sr: u32, depth: Option<u8>) -> EncodeSpec {
        EncodeSpec {
            format,
            rate,
            sample_rate: sr,
            bit_depth: depth,
            channels: 2,
            dither: false,
            lowpass_hz: None,
            from_dsd: false,
            gain_db: 0.0,
            flac_compression: 5,
        }
    }
    fn args(s: &EncodeSpec, src: u32) -> String {
        ffmpeg_args(Path::new("in.flac"), s, src, None, Path::new("out"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn plain_cd_to_mp3_has_no_filter() {
        let a = args(&spec(OutputFormat::Mp3, RateControl::Cbr(320), 44_100, None), 44_100);
        assert!(a.contains("-c:a libmp3lame -b:a 320k"));
        assert!(!a.contains("-af"));
        assert!(a.contains("-id3v2_version 0"));
    }

    #[test]
    fn vbr_uses_lame_quality() {
        assert!(args(&spec(OutputFormat::Mp3, RateControl::Vbr(Mp3Vbr::V2), 44_100, None), 44_100).contains("-q:a 2"));
    }

    #[test]
    fn hires_to_cd_alac_resamples_with_dither() {
        let mut s = spec(OutputFormat::Alac, RateControl::Lossless, 44_100, Some(16));
        s.dither = true;
        let chain = filter_chain(&s, 96_000, None);
        assert_eq!(chain, "aresample=resampler=soxr:precision=28:osr=44100:osf=s16p:dither_method=triangular");
    }

    #[test]
    fn dsd_chain_has_gain_and_lowpass() {
        let mut s = spec(OutputFormat::Flac, RateControl::Lossless, 88_200, Some(24));
        s.lowpass_hz = Some(30_000);
        s.gain_db = 4.5;
        let c = filter_chain(&s, 352_800, None);
        assert!(c.starts_with("volume=4.50dB,aresample="));
        assert!(c.contains("cutoff=0.680"));
        assert!(c.contains("osf=s32"));
        assert!(args(&s, 352_800).contains("-bits_per_raw_sample 24"));
    }

    #[test]
    fn dither_to_24_bit_works_at_the_24th_bit() {
        let mut s = spec(OutputFormat::Alac, RateControl::Lossless, 96_000, Some(24));
        s.dither = true;
        assert!(filter_chain(&s, 96_000, None).ends_with("osf=s32p:dither_method=triangular:dither_scale=256"));
        s.bit_depth = Some(16);
        assert!(!filter_chain(&s, 96_000, None).contains("dither_scale"));
    }

    #[test]
    fn cut_is_sample_accurate() {
        let s = spec(OutputFormat::Mp3, RateControl::Cbr(320), 44_100, None);
        let c = filter_chain(&s, 44_100, Some(Cut { start_sample: 588, end_sample: Some(1_000_000) }));
        assert_eq!(c, "atrim=start_sample=588:end_sample=1000000,asetpts=PTS-STARTPTS");
    }

    #[test]
    fn true_peak_parsing() {
        let log = "  Integrated loudness:\n    I: -20 LUFS\n  True peak:\n    Peak:      -21.1 dBFS\n";
        assert_eq!(parse_true_peak(log), Some(-21.1));
    }
}
