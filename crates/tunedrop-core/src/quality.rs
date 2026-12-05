//! Quality rules: decides how one source track is turned into the requested
//! target, without ever producing output that claims more quality than the
//! source has. Pure functions only; everything here is unit-tested.
//!
//! Summary of the rules (see the build prompt for the full text):
//! - Lossless: never raise bit depth, sample rate or channel count. MP3/AAC are
//!   limited to 48 kHz, resampled within the same family (44.1 or 48), and
//!   multichannel is mixed down to stereo. Every reduction in bit depth
//!   (to 16 or 24 bits) is dithered.
//! - Lossy: lossless outputs are refused. MP3/AAC sources (which iTunes plays)
//!   are kept unchanged unless the target is meaningfully *smaller*. Other
//!   codecs are capped at the next standard bitrate at or above
//!   source × factor (Opus 1.5; AAC, Vorbis, WMA, Musepack 1.25), max 320.
//! - DSD: lossless default 24/88.2 (24/176.4 under Advanced), MP3/AAC at
//!   44.1 kHz, ultrasonic noise filtered. Album gain is decided elsewhere.

use serde::{Deserialize, Serialize};

use crate::audio::{AudioInfo, Codec, SourceKind};
use crate::message::Message;
use crate::profile::{LosslessQuality, Mp3Vbr, OutputFormat, Quality, Target};

/// Standard MP3/AAC bitrates in kbit/s.
pub const STANDARD_KBPS: [u32; 14] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
pub const MAX_KBPS: u32 = 320;

/// A copied MP3/AAC is kept unless the target is below this share of what the
/// original is worth. Avoids re-encoding 192 kbps into "V2 (~190)".
const KEEP_THRESHOLD: f64 = 0.85;

/// Low-pass for DSD conversions to high sample rates, removing the
/// ultrasonic noise DSD carries above the audio band.
pub const DSD_LOWPASS_HZ: u32 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum RateControl {
    Cbr(u32),
    Vbr(Mp3Vbr),
    Lossless,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodeSpec {
    pub format: OutputFormat,
    pub rate: RateControl,
    pub sample_rate: u32,
    /// Output bit depth for lossless formats.
    pub bit_depth: Option<u8>,
    pub channels: u16,
    /// Apply triangular dither when converting to the output bit depth.
    pub dither: bool,
    /// Low-pass edge for the resampler, if a non-default one is needed.
    pub lowpass_hz: Option<u32>,
    pub from_dsd: bool,
    /// Album gain for DSD sources, in dB. Filled in by the album pass.
    pub gain_db: f64,
    pub flac_compression: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Action {
    /// This target makes no sense for this source; the reason is in `Decision::summary`.
    Refuse,
    /// Keep the audio unchanged (copy, or rewrap into the right container).
    Keep {
        codec: Codec,
    },
    Encode(EncodeSpec),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub action: Action,
    /// One short line shown before converting, e.g. "192 kbps (limit of the original)".
    pub summary: Message,
    /// Extra plain-language notes for the Check screen.
    pub notes: Vec<Message>,
}

impl Decision {
    pub fn output_extension(&self) -> Option<&'static str> {
        match &self.action {
            Action::Refuse => None,
            Action::Keep { codec: Codec::Aac } => Some("m4a"),
            Action::Keep { .. } => Some("mp3"),
            Action::Encode(spec) => Some(spec.format.extension()),
        }
    }
}

pub fn format_name(f: OutputFormat) -> &'static str {
    match f {
        OutputFormat::Mp3 => "MP3",
        OutputFormat::Aac => "AAC",
        OutputFormat::Alac => "Apple Lossless",
        OutputFormat::Flac => "FLAC",
        OutputFormat::Wav => "WAV",
        OutputFormat::Aiff => "AIFF",
    }
}

/// Plain quality label for the Check screen: "CD quality", "High resolution",
/// "Compressed, 192 kbps".
pub fn source_label(info: &AudioInfo) -> Message {
    match info.kind() {
        SourceKind::Dsd => Message::new("quality.dsd"),
        SourceKind::Lossless => {
            let depth = info.bit_depth.unwrap_or(16);
            if depth <= 16 && !info.float && info.sample_rate <= 48_000 {
                Message::new("quality.cd")
            } else {
                Message::new("quality.hires")
            }
        }
        SourceKind::Lossy => match info.bitrate_kbps {
            Some(k) => Message::new("quality.compressed").with("kbps", k),
            None => Message::new("quality.compressed_unknown"),
        },
    }
}

/// Smallest standard bitrate at or above `kbps`, never above 320.
pub fn round_up_standard(kbps: f64) -> u32 {
    STANDARD_KBPS.iter().copied().find(|&s| s as f64 >= kbps - 0.5).unwrap_or(MAX_KBPS)
}

/// How many kbit/s of MP3/AAC an original of this codec is "worth".
fn equivalence_factor(codec: Codec, target: OutputFormat) -> f64 {
    match (codec, target) {
        (Codec::Opus, _) => 1.5,
        (Codec::Aac, OutputFormat::Mp3) => 1.25,
        (Codec::Aac, _) => 1.0,
        (Codec::Vorbis | Codec::Wma | Codec::Musepack, _) => 1.25,
        _ => 1.0,
    }
}

/// Bitrate cap for re-encoding a lossy source into `target`.
pub fn lossy_cap_kbps(codec: Codec, source_kbps: u32, target: OutputFormat) -> u32 {
    round_up_standard(source_kbps as f64 * equivalence_factor(codec, target)).min(MAX_KBPS)
}

/// Sample rate for MP3/AAC output: never raised, at most 48 kHz, and
/// high rates go down within their family (88.2/176.4 → 44.1; 96/192 → 48).
pub fn lossy_sample_rate(source: u32) -> u32 {
    const MP3_RATES: [u32; 9] = [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000];
    if source > 48_000 {
        if source.is_multiple_of(44_100) { 44_100 } else { 48_000 }
    } else if MP3_RATES.contains(&source) {
        source
    } else {
        // Unusual rate: use the next lower one the encoders accept.
        MP3_RATES.iter().rev().copied().find(|&r| r < source).unwrap_or(8_000)
    }
}

pub fn decide(info: &AudioInfo, target: &Target) -> Decision {
    match info.kind() {
        SourceKind::Lossless => decide_lossless(info, target),
        SourceKind::Lossy => decide_lossy(info, target),
        SourceKind::Dsd => decide_dsd(info, target),
    }
}

fn lossy_summary(format: OutputFormat, rate: RateControl, capped: bool) -> Message {
    match rate {
        RateControl::Cbr(k) if capped => Message::new("plan.capped").with("kbps", k),
        RateControl::Cbr(k) => Message::new("plan.cbr").with("format", format_name(format)).with("kbps", k),
        RateControl::Vbr(v) => Message::new("plan.vbr").with(
            "preset",
            match v {
                Mp3Vbr::V0 => "V0",
                Mp3Vbr::V2 => "V2",
            },
        ),
        RateControl::Lossless => unreachable!("lossy summary for lossless output"),
    }
}

fn khz(rate: u32) -> String {
    let k = rate as f64 / 1000.0;
    if (k - k.round()).abs() < 0.001 { format!("{}", k.round()) } else { format!("{k:.1}") }
}

fn lossless_summary(format: OutputFormat, depth: u8, rate: u32) -> Message {
    Message::new("plan.lossless").with("format", format_name(format)).with("depth", depth).with("khz", khz(rate))
}

fn requested_rate(q: Quality) -> RateControl {
    match q {
        Quality::Cbr(k) => RateControl::Cbr(k),
        Quality::Vbr(v) => RateControl::Vbr(v),
        Quality::Lossless(_) => RateControl::Lossless,
    }
}

/// MP3/AAC output channels: mono stays mono, surround is mixed down to stereo.
fn stereo_at_most(info: &AudioInfo, notes: &mut Vec<Message>) -> u16 {
    if info.channels > 2 {
        notes.push(Message::new("note.downmix"));
    }
    info.channels.min(2)
}

fn decide_lossless(info: &AudioInfo, target: &Target) -> Decision {
    let mut notes = Vec::new();
    let format = target.format;
    if !format.is_lossless() {
        let sample_rate = lossy_sample_rate(info.sample_rate);
        let channels = stereo_at_most(info, &mut notes);
        let rate = requested_rate(target.quality);
        return Decision {
            summary: lossy_summary(format, rate, false),
            notes,
            action: Action::Encode(EncodeSpec {
                format,
                rate,
                sample_rate,
                bit_depth: None,
                channels,
                dither: false,
                lowpass_hz: None,
                from_dsd: false,
                gain_db: 0.0,
                flac_compression: target.advanced.flac_compression,
            }),
        };
    }

    // Floating point and 32-bit sources are treated as 24-bit at most.
    let source_depth = info.bit_depth.unwrap_or(if info.float { 24 } else { 16 });
    let (max_depth, sample_rate) = match target.quality {
        Quality::Lossless(LosslessQuality::CdQuality) => (16, info.sample_rate.min(44_100)),
        _ => (24, info.sample_rate),
    };
    let bit_depth = source_depth.min(max_depth);
    // Any loss of precision is dithered: 24/32-bit or float to 16-bit, and
    // 32-bit or float to 24-bit.
    let dither = bit_depth < source_depth || info.float;
    Decision {
        summary: lossless_summary(format, bit_depth, sample_rate),
        notes,
        action: Action::Encode(EncodeSpec {
            format,
            rate: RateControl::Lossless,
            sample_rate,
            bit_depth: Some(bit_depth),
            channels: info.channels,
            dither,
            lowpass_hz: None,
            from_dsd: false,
            gain_db: 0.0,
            flac_compression: target.advanced.flac_compression,
        }),
    }
}

fn decide_lossy(info: &AudioInfo, target: &Target) -> Decision {
    let format = target.format;
    if format.is_lossless() {
        return Decision {
            action: Action::Refuse,
            summary: Message::new("plan.refuse_lossy_to_lossless"),
            notes: vec![],
        };
    }
    let mut notes = Vec::new();
    if info.codec == Codec::Other {
        notes.push(Message::new("note.unknown_codec"));
    }
    let wanted = target.quality.nominal_kbps().expect("lossy target has a bitrate");
    let cap = info.bitrate_kbps.map(|s| lossy_cap_kbps(info.codec, s, format));

    // MP3 and AAC already work in iTunes: keep them unless asked for something smaller.
    if info.codec.itunes_lossy() {
        let keep = match cap {
            None => true,
            Some(cap) => wanted as f64 >= cap as f64 * KEEP_THRESHOLD,
        };
        if keep {
            let summary = match info.bitrate_kbps {
                Some(k) => Message::new("plan.keep").with("kbps", k),
                None => Message::new("plan.keep_unknown"),
            };
            let same_codec =
                matches!((info.codec, format), (Codec::Mp3, OutputFormat::Mp3) | (Codec::Aac, OutputFormat::Aac));
            if !same_codec {
                notes.push(
                    Message::new("note.kept_format")
                        .with("format", if info.codec == Codec::Mp3 { "MP3" } else { "AAC" }),
                );
            }
            return Decision { action: Action::Keep { codec: info.codec }, summary, notes };
        }
    }

    // Re-encode, capped at what the original is worth.
    notes.push(Message::new("note.lossy_to_lossy"));
    if cap.is_none() {
        notes.push(Message::new("note.unknown_bitrate"));
    }
    let (rate, capped) = match (target.quality, cap) {
        (Quality::Cbr(k), Some(cap)) if k > cap => (RateControl::Cbr(cap), true),
        (Quality::Vbr(v), Some(cap)) if v.typical_kbps() > cap => (RateControl::Cbr(cap), true),
        (q, _) => (requested_rate(q), false),
    };
    let sample_rate = lossy_sample_rate(info.sample_rate);
    let channels = stereo_at_most(info, &mut notes);
    Decision {
        summary: lossy_summary(format, rate, capped),
        notes,
        action: Action::Encode(EncodeSpec {
            format,
            rate,
            sample_rate,
            bit_depth: None,
            channels,
            dither: false,
            lowpass_hz: None,
            from_dsd: false,
            gain_db: 0.0,
            flac_compression: target.advanced.flac_compression,
        }),
    }
}

fn decide_dsd(info: &AudioInfo, target: &Target) -> Decision {
    let format = target.format;
    let mut notes = vec![];
    let (rate, sample_rate, bit_depth, channels, lowpass_hz, dither) = if format.is_lossless() {
        let (depth, sr) = match target.quality {
            Quality::Lossless(LosslessQuality::CdQuality) => (16, 44_100),
            _ if target.advanced.dsd_high_rate => (24, 176_400),
            _ => (24, 88_200),
        };
        let lowpass = (sr > 44_100).then_some(DSD_LOWPASS_HZ);
        // DSD decodes to floating point: always dithered to the output depth.
        (RateControl::Lossless, sr, Some(depth), info.channels, lowpass, true)
    } else {
        let channels = stereo_at_most(info, &mut notes);
        (requested_rate(target.quality), 44_100, None, channels, None, false)
    };
    // Never above what the DSD stream itself was decoded at.
    let sample_rate = sample_rate.min(info.sample_rate.max(44_100));
    notes.insert(0, Message::new("note.dsd").with("khz", khz(sample_rate)));
    let summary = match rate {
        RateControl::Lossless => lossless_summary(format, bit_depth.unwrap_or(24), sample_rate),
        r => lossy_summary(format, r, false),
    };
    Decision {
        summary,
        notes,
        action: Action::Encode(EncodeSpec {
            format,
            rate,
            sample_rate,
            bit_depth,
            channels,
            dither,
            lowpass_hz,
            from_dsd: true,
            gain_db: 0.0,
            flac_compression: target.advanced.flac_compression,
        }),
    }
}

/// Album gain for DSD sources: up to +6 dB, leaving at least 1 dB of headroom
/// below the loudest (true) peak of the whole album.
pub fn dsd_album_gain_db(album_peak_dbfs: f64) -> f64 {
    (-1.0 - album_peak_dbfs).clamp(0.0, 6.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Advanced, Profile};

    fn lossless(codec: Codec, depth: u8, rate: u32, ch: u16) -> AudioInfo {
        AudioInfo {
            codec,
            bit_depth: Some(depth),
            float: false,
            sample_rate: rate,
            channels: ch,
            bitrate_kbps: None,
            duration_secs: 200.0,
        }
    }
    fn lossy(codec: Codec, kbps: u32) -> AudioInfo {
        AudioInfo {
            codec,
            bit_depth: None,
            float: false,
            sample_rate: 44_100,
            channels: 2,
            bitrate_kbps: Some(kbps),
            duration_secs: 200.0,
        }
    }
    fn dsd(ch: u16) -> AudioInfo {
        AudioInfo {
            codec: Codec::Dsd,
            bit_depth: None,
            float: false,
            sample_rate: 352_800,
            channels: ch,
            bitrate_kbps: None,
            duration_secs: 200.0,
        }
    }
    fn t(spec: &str) -> Target {
        Profile::from_spec(spec).unwrap()
    }
    fn spec(d: &Decision) -> &EncodeSpec {
        match &d.action {
            Action::Encode(s) => s,
            other => panic!("expected encode, got {other:?}"),
        }
    }
    fn has_note(d: &Decision, key: &str) -> bool {
        d.notes.iter().any(|n| n.key == key)
    }

    // ---- helpers ----

    #[test]
    fn standard_rounding() {
        assert_eq!(round_up_standard(128.0), 128);
        assert_eq!(round_up_standard(129.0), 160);
        assert_eq!(round_up_standard(200.0), 224);
        assert_eq!(round_up_standard(400.0), 320);
        assert_eq!(round_up_standard(10.0), 32);
    }

    #[test]
    fn caps_follow_equivalence_factors() {
        // Opus 128 × 1.5 = 192
        assert_eq!(lossy_cap_kbps(Codec::Opus, 128, OutputFormat::Mp3), 192);
        // Opus 96 × 1.5 = 144 → 160
        assert_eq!(lossy_cap_kbps(Codec::Opus, 96, OutputFormat::Aac), 160);
        // Vorbis 160 × 1.25 = 200 → 224
        assert_eq!(lossy_cap_kbps(Codec::Vorbis, 160, OutputFormat::Mp3), 224);
        // AAC 256 × 1.25 = 320 into MP3
        assert_eq!(lossy_cap_kbps(Codec::Aac, 256, OutputFormat::Mp3), 320);
        // AAC 256 → AAC: same codec, no bonus
        assert_eq!(lossy_cap_kbps(Codec::Aac, 256, OutputFormat::Aac), 256);
        // MP3 into AAC: never more than the source
        assert_eq!(lossy_cap_kbps(Codec::Mp3, 192, OutputFormat::Aac), 192);
        // Never above 320
        assert_eq!(lossy_cap_kbps(Codec::Opus, 320, OutputFormat::Mp3), 320);
        // Musepack and WMA × 1.25; MP2 and AC3 × 1
        assert_eq!(lossy_cap_kbps(Codec::Musepack, 180, OutputFormat::Mp3), 256);
        assert_eq!(lossy_cap_kbps(Codec::Wma, 128, OutputFormat::Mp3), 160);
        assert_eq!(lossy_cap_kbps(Codec::Mp2, 192, OutputFormat::Mp3), 192);
        assert_eq!(lossy_cap_kbps(Codec::Ac3, 448, OutputFormat::Mp3), 320);
    }

    #[test]
    fn lossy_rates_stay_in_family_and_never_rise() {
        assert_eq!(lossy_sample_rate(44_100), 44_100);
        assert_eq!(lossy_sample_rate(48_000), 48_000);
        assert_eq!(lossy_sample_rate(88_200), 44_100);
        assert_eq!(lossy_sample_rate(176_400), 44_100);
        assert_eq!(lossy_sample_rate(352_800), 44_100);
        assert_eq!(lossy_sample_rate(96_000), 48_000);
        assert_eq!(lossy_sample_rate(192_000), 48_000);
        assert_eq!(lossy_sample_rate(22_050), 22_050);
        assert_eq!(lossy_sample_rate(37_800), 32_000);
    }

    // ---- lossless sources ----

    #[test]
    fn cd_flac_to_mp3_320_default_path() {
        let d = decide(&lossless(Codec::Flac, 16, 44_100, 2), &t("mp3-320"));
        let s = spec(&d);
        assert_eq!(s.rate, RateControl::Cbr(320));
        assert_eq!((s.sample_rate, s.channels), (44_100, 2));
        assert!(d.notes.is_empty());
        assert_eq!(d.summary.key, "plan.cbr");
    }

    #[test]
    fn hires_to_mp3_resamples_within_family() {
        assert_eq!(spec(&decide(&lossless(Codec::Flac, 24, 96_000, 2), &t("mp3-320"))).sample_rate, 48_000);
        assert_eq!(spec(&decide(&lossless(Codec::Flac, 24, 88_200, 2), &t("aac-256"))).sample_rate, 44_100);
        assert_eq!(spec(&decide(&lossless(Codec::Flac, 24, 192_000, 2), &t("aac-256"))).sample_rate, 48_000);
    }

    #[test]
    fn mono_stays_mono_and_surround_is_downmixed_with_note() {
        let d = decide(&lossless(Codec::Flac, 16, 44_100, 1), &t("mp3-320"));
        assert_eq!(spec(&d).channels, 1);
        let d = decide(&lossless(Codec::Flac, 24, 48_000, 6), &t("mp3-320"));
        assert_eq!(spec(&d).channels, 2);
        assert!(has_note(&d, "note.downmix"));
        // Lossless keeps all channels.
        assert_eq!(spec(&decide(&lossless(Codec::Flac, 24, 48_000, 6), &t("flac"))).channels, 6);
        // Mono to lossless stays mono.
        assert_eq!(spec(&decide(&lossless(Codec::Pcm, 16, 44_100, 1), &t("alac"))).channels, 1);
    }

    #[test]
    fn lossless_match_never_raises_anything() {
        for (depth, rate) in [(16, 44_100), (24, 96_000), (16, 22_050), (24, 192_000), (8, 8_000)] {
            for fmt in ["alac", "flac", "wav", "aiff"] {
                let s = spec(&decide(&lossless(Codec::Flac, depth, rate, 2), &t(fmt))).clone();
                assert_eq!(s.bit_depth, Some(depth), "{fmt} {depth}/{rate}");
                assert_eq!(s.sample_rate, rate);
                assert!(!s.dither);
            }
        }
    }

    #[test]
    fn real_32_bit_and_float_are_limited_to_24() {
        let s = spec(&decide(&lossless(Codec::Pcm, 32, 48_000, 2), &t("alac"))).clone();
        assert_eq!(s.bit_depth, Some(24));
        assert!(s.dither, "32 → 24 bit is dithered too");
        let mut f = lossless(Codec::Pcm, 32, 48_000, 2);
        f.bit_depth = None;
        f.float = true;
        assert_eq!(spec(&decide(&f, &t("flac"))).bit_depth, Some(24));
    }

    #[test]
    fn cd_quality_reduces_with_dither_but_never_raises() {
        let s = spec(&decide(&lossless(Codec::Flac, 24, 96_000, 2), &t("alac-cd"))).clone();
        assert_eq!((s.bit_depth, s.sample_rate, s.dither), (Some(16), 44_100, true));
        // 16/44.1 stays as is, no dither.
        let s = spec(&decide(&lossless(Codec::Flac, 16, 44_100, 2), &t("alac-cd"))).clone();
        assert_eq!((s.bit_depth, s.sample_rate, s.dither), (Some(16), 44_100, false));
        // 8-bit / 22.05 is not raised to CD quality.
        let s = spec(&decide(&lossless(Codec::Pcm, 8, 22_050, 1), &t("wav-cd"))).clone();
        assert_eq!((s.bit_depth, s.sample_rate), (Some(8), 22_050));
        // 48 kHz goes to 44.1 for CD quality.
        assert_eq!(spec(&decide(&lossless(Codec::Flac, 16, 48_000, 2), &t("flac-cd"))).sample_rate, 44_100);
    }

    #[test]
    fn source_labels() {
        assert_eq!(source_label(&lossless(Codec::Flac, 16, 44_100, 2)).key, "quality.cd");
        assert_eq!(source_label(&lossless(Codec::Flac, 24, 44_100, 2)).key, "quality.hires");
        assert_eq!(source_label(&lossless(Codec::Flac, 16, 96_000, 2)).key, "quality.hires");
        let l = source_label(&lossy(Codec::Mp3, 192));
        assert_eq!((l.key.as_str(), l.params["kbps"].as_str()), ("quality.compressed", "192"));
        assert_eq!(source_label(&dsd(2)).key, "quality.dsd");
    }

    // ---- lossy sources ----

    #[test]
    fn lossy_to_lossless_is_refused() {
        for fmt in ["alac", "flac", "wav", "aiff", "alac-cd"] {
            let d = decide(&lossy(Codec::Mp3, 320), &t(fmt));
            assert_eq!(d.action, Action::Refuse, "{fmt}");
            assert_eq!(d.summary.key, "plan.refuse_lossy_to_lossless");
        }
    }

    #[test]
    fn mp3_128_to_mp3_320_is_kept_not_inflated() {
        let d = decide(&lossy(Codec::Mp3, 128), &t("mp3-320"));
        assert_eq!(d.action, Action::Keep { codec: Codec::Mp3 });
        assert_eq!(d.summary.key, "plan.keep");
        assert_eq!(d.output_extension(), Some("mp3"));
    }

    #[test]
    fn mp3_192_to_v2_is_kept() {
        assert_eq!(decide(&lossy(Codec::Mp3, 192), &t("mp3-v2")).action, Action::Keep { codec: Codec::Mp3 });
    }

    #[test]
    fn mp3_320_to_128_is_re_encoded_smaller() {
        let d = decide(&lossy(Codec::Mp3, 320), &t("mp3-128"));
        assert_eq!(spec(&d).rate, RateControl::Cbr(128));
        assert!(has_note(&d, "note.lossy_to_lossy"));
        assert_eq!(d.summary.key, "plan.cbr");
    }

    #[test]
    fn mp3_and_aac_cross_conversions_keep_original_when_not_smaller() {
        // MP3 192 with an AAC 256 profile: AAC can't add anything; keep the MP3.
        let d = decide(&lossy(Codec::Mp3, 192), &t("aac-256"));
        assert_eq!(d.action, Action::Keep { codec: Codec::Mp3 });
        assert!(has_note(&d, "note.kept_format"));
        // AAC 256 with MP3 320: AAC 256 is worth 320 MP3; keep the AAC.
        let d = decide(&lossy(Codec::Aac, 256), &t("mp3-320"));
        assert_eq!(d.action, Action::Keep { codec: Codec::Aac });
        assert_eq!(d.output_extension(), Some("m4a"));
        // AAC 256 into MP3 128 is a real reduction.
        assert_eq!(spec(&decide(&lossy(Codec::Aac, 256), &t("mp3-128"))).rate, RateControl::Cbr(128));
    }

    #[test]
    fn unknown_bitrate_mp3_is_kept() {
        let mut i = lossy(Codec::Mp3, 0);
        i.bitrate_kbps = None;
        let d = decide(&i, &t("mp3-128"));
        assert_eq!(d.action, Action::Keep { codec: Codec::Mp3 });
        assert_eq!(d.summary.key, "plan.keep_unknown");
    }

    #[test]
    fn opus_and_vorbis_are_capped() {
        // Opus 96 → cap 160
        let d = decide(&lossy(Codec::Opus, 96), &t("mp3-320"));
        assert_eq!(spec(&d).rate, RateControl::Cbr(160));
        assert_eq!(d.summary.key, "plan.capped");
        assert_eq!(d.summary.params["kbps"], "160");
        assert!(has_note(&d, "note.lossy_to_lossy"));
        // Vorbis 192 → cap 240 → 256; 320 asked → 256
        assert_eq!(spec(&decide(&lossy(Codec::Vorbis, 192), &t("mp3-320"))).rate, RateControl::Cbr(256));
        // Below the cap: as asked, not flagged as capped.
        let d = decide(&lossy(Codec::Opus, 160), &t("aac-192"));
        assert_eq!(spec(&d).rate, RateControl::Cbr(192));
        assert_eq!(d.summary.key, "plan.cbr");
    }

    #[test]
    fn vbr_only_when_its_typical_average_fits() {
        // Opus 128 → cap 192: V2 (~190) fits, V0 (~245) doesn't.
        assert_eq!(spec(&decide(&lossy(Codec::Opus, 128), &t("mp3-v2"))).rate, RateControl::Vbr(Mp3Vbr::V2));
        let d = decide(&lossy(Codec::Opus, 128), &t("mp3-v0"));
        assert_eq!(spec(&d).rate, RateControl::Cbr(192));
        assert_eq!(d.summary.key, "plan.capped");
    }

    #[test]
    fn never_above_320_anywhere() {
        for codec in
            [Codec::Opus, Codec::Vorbis, Codec::Wma, Codec::Musepack, Codec::Mp2, Codec::Ac3, Codec::WavPackLossy]
        {
            for kbps in [32, 96, 128, 192, 256, 320, 500] {
                for fmt in ["mp3-320", "mp3-v0", "aac-256"] {
                    let d = decide(&lossy(codec, kbps), &t(fmt));
                    if let RateControl::Cbr(k) = spec(&d).rate {
                        assert!(k <= 320);
                        // Never more than the requested profile.
                        assert!(k <= t(fmt).quality.nominal_kbps().unwrap().max(245));
                    }
                }
            }
        }
    }

    #[test]
    fn opus_48k_is_not_raised_and_surround_ac3_downmixed() {
        let mut i = lossy(Codec::Opus, 128);
        i.sample_rate = 48_000;
        assert_eq!(spec(&decide(&i, &t("mp3-320"))).sample_rate, 48_000);
        let mut i = lossy(Codec::Ac3, 448);
        i.channels = 6;
        i.sample_rate = 48_000;
        let d = decide(&i, &t("aac-256"));
        assert_eq!(spec(&d).channels, 2);
        assert!(has_note(&d, "note.downmix"));
    }

    #[test]
    fn unknown_bitrate_non_itunes_codec_encodes_as_asked_with_note() {
        let mut i = lossy(Codec::Vorbis, 0);
        i.bitrate_kbps = None;
        let d = decide(&i, &t("mp3-320"));
        assert_eq!(spec(&d).rate, RateControl::Cbr(320));
        assert!(has_note(&d, "note.unknown_bitrate"));
    }

    // ---- DSD ----

    #[test]
    fn dsd_lossless_defaults_to_24_88() {
        let d = decide(&dsd(2), &t("alac"));
        let s = spec(&d);
        assert_eq!((s.bit_depth, s.sample_rate), (Some(24), 88_200));
        assert_eq!(s.lowpass_hz, Some(DSD_LOWPASS_HZ));
        assert!(s.from_dsd && s.dither);
        assert_eq!(d.notes[0].key, "note.dsd");
    }

    #[test]
    fn dsd_high_rate_under_advanced() {
        let mut target = t("flac");
        target.advanced = Advanced { dsd_high_rate: true, ..Advanced::default() };
        assert_eq!(spec(&decide(&dsd(2), &target)).sample_rate, 176_400);
    }

    #[test]
    fn dsd_to_mp3_is_44k_stereo() {
        let s = spec(&decide(&dsd(6), &t("mp3-320"))).clone();
        assert_eq!((s.sample_rate, s.channels, s.rate), (44_100, 2, RateControl::Cbr(320)));
        assert_eq!(s.lowpass_hz, None);
    }

    #[test]
    fn dsd_cd_quality_is_dithered() {
        let s = spec(&decide(&dsd(2), &t("alac-cd"))).clone();
        assert_eq!((s.bit_depth, s.sample_rate, s.dither), (Some(16), 44_100, true));
    }

    #[test]
    fn dsd_gain_limits() {
        assert_eq!(dsd_album_gain_db(-10.0), 6.0); // capped at +6
        assert_eq!(dsd_album_gain_db(-4.0), 3.0); // leaves 1 dB headroom
        assert_eq!(dsd_album_gain_db(-0.5), 0.0); // never negative
        assert_eq!(dsd_album_gain_db(-1.0), 0.0);
    }

    #[test]
    fn every_message_key_exists_in_english() {
        let cat = crate::message::Catalog::english();
        let infos = [
            lossless(Codec::Flac, 24, 96_000, 6),
            lossy(Codec::Mp3, 128),
            lossy(Codec::Opus, 96),
            lossy(Codec::Other, 128),
            dsd(2),
        ];
        for i in &infos {
            assert!(cat.contains(&source_label(i).key));
            for spec in ["mp3-320", "mp3-v0", "aac-256", "alac", "flac-cd"] {
                let d = decide(i, &t(spec));
                assert!(cat.contains(&d.summary.key), "{}", d.summary.key);
                for n in &d.notes {
                    assert!(cat.contains(&n.key), "{}", n.key);
                }
            }
        }
        let mut i = lossy(Codec::Vorbis, 0);
        i.bitrate_kbps = None;
        for n in decide(&i, &t("mp3-320")).notes {
            assert!(cat.contains(&n.key), "{}", n.key);
        }
    }
}
