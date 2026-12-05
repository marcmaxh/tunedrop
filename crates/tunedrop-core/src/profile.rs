//! Output formats, quality settings and conversion profiles.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Mp3,
    Aac,
    Alac,
    Flac,
    Wav,
    Aiff,
}

impl OutputFormat {
    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Mp3 => "mp3",
            OutputFormat::Aac | OutputFormat::Alac => "m4a",
            OutputFormat::Flac => "flac",
            OutputFormat::Wav => "wav",
            OutputFormat::Aiff => "aiff",
        }
    }

    pub fn is_lossless(self) -> bool {
        matches!(self, OutputFormat::Alac | OutputFormat::Flac | OutputFormat::Wav | OutputFormat::Aiff)
    }

    /// Whether iTunes for Windows can import this format.
    pub fn itunes_importable(self) -> bool {
        !matches!(self, OutputFormat::Flac)
    }
}

/// LAME VBR presets. Typical averages from the LAME documentation
/// (V0 ~245 kbit/s, V2 ~190 kbit/s) decide whether a preset fits a cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mp3Vbr {
    V0,
    V2,
}

impl Mp3Vbr {
    pub fn typical_kbps(self) -> u32 {
        match self {
            Mp3Vbr::V0 => 245,
            Mp3Vbr::V2 => 190,
        }
    }
    pub fn lame_quality(self) -> u8 {
        match self {
            Mp3Vbr::V0 => 0,
            Mp3Vbr::V2 => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LosslessQuality {
    /// Keep the source's bit depth and sample rate (24-bit max).
    MatchSource,
    /// 16-bit / 44.1 kHz.
    CdQuality,
}

/// Quality setting of a profile. Which variants are valid depends on the format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum Quality {
    /// Constant bitrate in kbit/s (MP3: 320, 192, 128; AAC: 256, 192, 128).
    Cbr(u32),
    Vbr(Mp3Vbr),
    Lossless(LosslessQuality),
}

impl Quality {
    /// Nominal bitrate used when comparing against a source.
    pub fn nominal_kbps(self) -> Option<u32> {
        match self {
            Quality::Cbr(k) => Some(k),
            Quality::Vbr(v) => Some(v.typical_kbps()),
            Quality::Lossless(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advanced {
    /// FLAC compression level 0–8.
    pub flac_compression: u8,
    /// DSD to lossless: allow 24-bit/176.4 kHz instead of the 88.2 kHz default.
    pub dsd_high_rate: bool,
}

impl Default for Advanced {
    fn default() -> Self {
        Self { flac_compression: 5, dsd_high_rate: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "path")]
pub enum Destination {
    /// The "Automatically Add to iTunes" folder from settings.
    #[serde(rename = "itunes")]
    ITunes,
    /// A folder, with `Artist/Album/01 Title` layout.
    Folder(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub format: OutputFormat,
    pub quality: Quality,
    #[serde(default)]
    pub advanced: Advanced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub built_in: bool,
    pub target: Target,
    /// `None` means "ask / use the last folder"; the app decides.
    pub destination: Option<Destination>,
}

impl Profile {
    pub fn built_ins() -> Vec<Profile> {
        let p = |id: &str, name: &str, format, quality| Profile {
            id: id.into(),
            name: name.into(),
            built_in: true,
            target: Target { format, quality, advanced: Advanced::default() },
            destination: Some(Destination::ITunes),
        };
        vec![
            // Default: LAME V0 sounds the same as 320 kbps for practically
            // everyone and is about a quarter smaller.
            p("mp3-best", "MP3 best (V0)", OutputFormat::Mp3, Quality::Vbr(Mp3Vbr::V0)),
            p("apple-lossless", "Apple Lossless", OutputFormat::Alac, Quality::Lossless(LosslessQuality::MatchSource)),
            p("mp3-smaller", "MP3 smaller (V2)", OutputFormat::Mp3, Quality::Vbr(Mp3Vbr::V2)),
            p("mp3-320", "MP3 320", OutputFormat::Mp3, Quality::Cbr(320)),
        ]
    }

    /// Quick lookup for the CLI: a built-in id, or a short spec such as
    /// `mp3-320`, `mp3-v0`, `aac-256`, `alac`, `alac-cd`, `flac`, `wav-cd`.
    pub fn from_spec(spec: &str) -> Option<Target> {
        if let Some(p) = Self::built_ins().into_iter().find(|p| p.id == spec) {
            return Some(p.target);
        }
        let (fmt, q) = spec.split_once('-').unwrap_or((spec, ""));
        let format = match fmt {
            "mp3" => OutputFormat::Mp3,
            "aac" => OutputFormat::Aac,
            "alac" => OutputFormat::Alac,
            "flac" => OutputFormat::Flac,
            "wav" => OutputFormat::Wav,
            "aiff" => OutputFormat::Aiff,
            _ => return None,
        };
        let quality = if format.is_lossless() {
            match q {
                "" | "match" => Quality::Lossless(LosslessQuality::MatchSource),
                "cd" => Quality::Lossless(LosslessQuality::CdQuality),
                _ => return None,
            }
        } else {
            match (format, q) {
                (OutputFormat::Mp3, "v0") => Quality::Vbr(Mp3Vbr::V0),
                (OutputFormat::Mp3, "v2") => Quality::Vbr(Mp3Vbr::V2),
                (OutputFormat::Mp3, "320" | "192" | "128") | (OutputFormat::Aac, "256" | "192" | "128") => {
                    Quality::Cbr(q.parse().ok()?)
                }
                _ => return None,
            }
        };
        Some(Target { format, quality, advanced: Advanced::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_is_mp3_v0_into_itunes() {
        let first = &Profile::built_ins()[0];
        assert_eq!(first.name, "MP3 best (V0)");
        assert_eq!(first.target.quality, Quality::Vbr(Mp3Vbr::V0));
        assert_eq!(Profile::from_spec("mp3-320").unwrap().quality, Quality::Cbr(320));
        assert_eq!(first.destination, Some(Destination::ITunes));
    }

    #[test]
    fn specs_parse() {
        assert_eq!(Profile::from_spec("mp3-v0").unwrap().quality, Quality::Vbr(Mp3Vbr::V0));
        assert_eq!(Profile::from_spec("alac-cd").unwrap().quality, Quality::Lossless(LosslessQuality::CdQuality));
        assert!(Profile::from_spec("aac-320").is_none());
        assert!(Profile::from_spec("ogg").is_none());
    }
}
