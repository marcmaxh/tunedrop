//! Plain description of a source's audio, independent of how it was probed.
//! The quality rules work only on this type, so they can be unit-tested
//! without files or FFmpeg.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Lossless,
    Lossy,
    Dsd,
}

/// Codec families the rules care about. Identified from FFmpeg's codec name,
/// never from the file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    // lossless
    Flac,
    Alac,
    Pcm,
    Ape,
    WavPack,
    Tta,
    Tak,
    Shorten,
    WmaLossless,
    // DSD
    Dsd,
    Dst,
    // lossy
    Mp3,
    Aac,
    Vorbis,
    Opus,
    Wma,
    Musepack,
    Mp2,
    Ac3,
    /// WavPack hybrid file without its correction (.wvc) file.
    WavPackLossy,
    Other,
}

impl Codec {
    /// Maps an FFmpeg `codec_name` to a codec family.
    pub fn from_ffmpeg(name: &str) -> Codec {
        match name {
            "flac" => Codec::Flac,
            "alac" => Codec::Alac,
            n if n.starts_with("pcm_") => Codec::Pcm,
            "ape" => Codec::Ape,
            "wavpack" => Codec::WavPack,
            "tta" => Codec::Tta,
            "tak" => Codec::Tak,
            "shorten" => Codec::Shorten,
            "wmalossless" => Codec::WmaLossless,
            "dsd_lsbf" | "dsd_lsbf_planar" | "dsd_msbf" | "dsd_msbf_planar" => Codec::Dsd,
            "dst" => Codec::Dst,
            "mp3" | "mp3float" => Codec::Mp3,
            "aac" | "aac_latm" => Codec::Aac,
            "vorbis" => Codec::Vorbis,
            "opus" => Codec::Opus,
            "wmav1" | "wmav2" | "wmapro" | "wmavoice" => Codec::Wma,
            "musepack7" | "musepack8" => Codec::Musepack,
            "mp2" | "mp2float" | "mp1" => Codec::Mp2,
            "ac3" | "eac3" => Codec::Ac3,
            _ => Codec::Other,
        }
    }

    pub fn kind(self) -> Option<SourceKind> {
        use Codec::*;
        match self {
            Flac | Alac | Pcm | Ape | WavPack | Tta | Tak | Shorten | WmaLossless => Some(SourceKind::Lossless),
            Dsd | Dst => Some(SourceKind::Dsd),
            Mp3 | Aac | Vorbis | Opus | Wma | Musepack | Mp2 | Ac3 | WavPackLossy => Some(SourceKind::Lossy),
            Other => None,
        }
    }

    /// Lossy codecs iTunes plays directly, so they can be copied unchanged.
    pub fn itunes_lossy(self) -> bool {
        matches!(self, Codec::Mp3 | Codec::Aac)
    }
}

/// Audio facts about one track, as needed by the quality rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioInfo {
    pub codec: Codec,
    /// Real bit depth for PCM-type sources (after checking padded containers).
    /// `None` for lossy and DSD.
    pub bit_depth: Option<u8>,
    /// True for floating-point PCM.
    pub float: bool,
    /// Sample rate as decoded. For DSD this is the DSD rate (e.g. 2_822_400).
    pub sample_rate: u32,
    pub channels: u16,
    /// Average bitrate in kbit/s (lossy sources).
    pub bitrate_kbps: Option<u32>,
    pub duration_secs: f64,
}

impl AudioInfo {
    pub fn kind(&self) -> SourceKind {
        self.codec.kind().unwrap_or(SourceKind::Lossy)
    }
}
