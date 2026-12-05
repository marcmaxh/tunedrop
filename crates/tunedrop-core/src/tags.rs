//! Reading tags (via ffprobe, so every input format works the same way),
//! preparing cover art, and writing tags to the output with `lofty`.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::profile::OutputFormat;

/// The fields iTunes needs to group and show albums properly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSet {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track: Option<u32>,
    pub track_total: Option<u32>,
    pub disc: Option<u32>,
    pub disc_total: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    pub compilation: bool,
}

impl TagSet {
    /// Builds a tag set from ffprobe's `format.tags` and `stream.tags`
    /// (format first; stream tags fill gaps). Keys are matched without case.
    pub fn from_ffprobe(maps: &[&BTreeMap<String, String>]) -> TagSet {
        let mut merged: BTreeMap<String, String> = BTreeMap::new();
        for m in maps {
            for (k, v) in m.iter() {
                let v = v.trim();
                if !v.is_empty() {
                    merged.entry(k.to_ascii_lowercase()).or_insert_with(|| v.to_owned());
                }
            }
        }
        let get = |keys: &[&str]| keys.iter().find_map(|k| merged.get(*k).cloned());
        let (track, track_total_inline) = split_number(get(&["track", "tracknumber", "trck"]).as_deref());
        let (disc, disc_total_inline) = split_number(get(&["disc", "discnumber", "tpos", "disk"]).as_deref());
        let total = |keys: &[&str]| get(keys).and_then(|v| v.trim().parse::<u32>().ok()).filter(|&n| n > 0);
        TagSet {
            title: get(&["title"]),
            artist: get(&["artist"]),
            album: get(&["album"]),
            album_artist: get(&["album_artist", "albumartist", "album artist", "tpe2", "aart"]),
            track,
            track_total: track_total_inline.or_else(|| total(&["tracktotal", "totaltracks", "track_total"])),
            disc,
            disc_total: disc_total_inline.or_else(|| total(&["disctotal", "totaldiscs", "disc_total"])),
            year: get(&["date", "year", "tyer", "tdrc", "originaldate", "original_date"]).and_then(|d| parse_year(&d)),
            genre: get(&["genre"]),
            compilation: get(&["compilation", "cpil", "tcmp"])
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
        }
    }
}

/// "3/12" → (3, 12); "03" → (3, None).
fn split_number(v: Option<&str>) -> (Option<u32>, Option<u32>) {
    let Some(v) = v else { return (None, None) };
    let mut parts = v.splitn(2, '/');
    let n = parts.next().and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0);
    let t = parts.next().and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0);
    (n, t)
}

/// First plausible 4-digit year in a date string ("1959", "1959-08-17", "17.08.1959").
pub fn parse_year(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    (0..b.len().saturating_sub(3)).find_map(|i| {
        let w = &b[i..i + 4];
        let before_ok = i == 0 || !b[i - 1].is_ascii_digit();
        let after_ok = b.get(i + 4).is_none_or(|c| !c.is_ascii_digit());
        if before_ok && after_ok && w.iter().all(u8::is_ascii_digit) {
            let y: u32 = std::str::from_utf8(w).ok()?.parse().ok()?;
            (1000..=2999).contains(&y).then_some(y)
        } else {
            None
        }
    })
}

/// Cover art ready to embed: a reasonably sized JPEG.
#[derive(Debug, Clone)]
pub struct Cover {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub const COVER_MAX_PX: u32 = 1000;
pub const COVER_MAX_BYTES: usize = 500 * 1024;

impl Cover {
    /// Accepts any JPEG or PNG. Keeps a JPEG as is when it is already small
    /// enough; otherwise scales to at most 1000 px and re-encodes as JPEG.
    pub fn prepare(bytes: &[u8]) -> Result<Cover> {
        let fmt = image::guess_format(bytes).map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
        let img = image::load_from_memory_with_format(bytes, fmt)
            .map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
        let (w, h) = (img.width(), img.height());
        if fmt == image::ImageFormat::Jpeg
            && plain_jpeg(bytes)
            && w.max(h) <= COVER_MAX_PX
            && bytes.len() <= COVER_MAX_BYTES
        {
            return Ok(Cover { jpeg: bytes.to_vec(), width: w, height: h });
        }
        let img = if w.max(h) > COVER_MAX_PX {
            img.resize(COVER_MAX_PX, COVER_MAX_PX, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let rgb = img.to_rgb8();
        let mut out = Vec::new();
        let mut quality = 90;
        loop {
            out.clear();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), quality);
            rgb.write_with_encoder(enc).map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
            if out.len() <= COVER_MAX_BYTES || quality <= 60 {
                break;
            }
            quality -= 10;
        }
        Ok(Cover { jpeg: out, width: rgb.width(), height: rgb.height() })
    }
}

/// A small JPEG thumbnail (for the Check screen).
pub fn thumbnail(bytes: &[u8], px: u32) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes).map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
    let rgb = img.thumbnail(px, px).to_rgb8();
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), 85);
    rgb.write_with_encoder(enc).map_err(|e| CoreError::new("note.cover_unreadable", e.to_string()))?;
    Ok(out)
}

/// A baseline JPEG in YCbCr or greyscale. Progressive and CMYK JPEGs are
/// re-encoded: iTunes for Windows doesn't reliably show them.
fn plain_jpeg(b: &[u8]) -> bool {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            return false;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        match marker {
            0xC0 | 0xC1 => return matches!(b[i + 9], 1 | 3), // baseline: component count
            0xC2..=0xCF if marker != 0xC4 && marker != 0xC8 && marker != 0xCC => return false,
            _ => i += 2 + len,
        }
    }
    false
}

fn tag_type_for(format: OutputFormat) -> TagType {
    match format {
        OutputFormat::Mp3 | OutputFormat::Aiff | OutputFormat::Wav => TagType::Id3v2,
        OutputFormat::Aac | OutputFormat::Alac => TagType::Mp4Ilst,
        OutputFormat::Flac => TagType::VorbisComments,
    }
}

/// Ogg Opus / Vorbis files: the same Vorbis comments as FLAC.
pub fn write_vorbis(path: &Path, tags: &TagSet, cover: Option<&Cover>) -> Result<()> {
    write(path, OutputFormat::Flac, tags, cover)
}

/// Writes tags and cover to a finished output file. MP3 gets ID3v2.3, which
/// iTunes and older players read reliably.
pub fn write(path: &Path, format: OutputFormat, tags: &TagSet, cover: Option<&Cover>) -> Result<()> {
    let tag_type = tag_type_for(format);
    let mut tag = Tag::new(tag_type);
    let set = |tag: &mut Tag, key: ItemKey, v: &Option<String>| {
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
            tag.insert_text(key, v.to_owned());
        }
    };
    set(&mut tag, ItemKey::TrackTitle, &tags.title);
    set(&mut tag, ItemKey::TrackArtist, &tags.artist);
    set(&mut tag, ItemKey::AlbumTitle, &tags.album);
    set(&mut tag, ItemKey::AlbumArtist, &tags.album_artist);
    set(&mut tag, ItemKey::Genre, &tags.genre);
    if let Some(n) = tags.track {
        tag.set_track(n);
    }
    if let Some(n) = tags.track_total {
        tag.set_track_total(n);
    }
    if let Some(n) = tags.disc {
        tag.set_disk(n);
    }
    if let Some(n) = tags.disc_total {
        tag.set_disk_total(n);
    }
    if let Some(y) = tags.year {
        // lofty writes this as TYER for ID3v2.3, ©day for MP4, DATE for Vorbis.
        tag.insert_text(ItemKey::RecordingDate, y.to_string());
    }
    if tags.compilation {
        tag.insert_text(ItemKey::FlagCompilation, "1".into());
    }
    let picture = cover.map(|c| {
        Picture::unchecked(c.jpeg.clone()).pic_type(PictureType::CoverFront).mime_type(MimeType::Jpeg).build()
    });
    let options = WriteOptions::new().use_id3v23(true);
    let err =
        |e: lofty::error::FileEncodingError| CoreError::new("error.tag_failed", format!("{}: {e}", path.display()));
    if tag_type == TagType::Id3v2 {
        // One clean ID3v2.3 tag: leftover ID3v1/APE tags (in copied MP3s) confuse iTunes.
        if format == OutputFormat::Mp3 {
            let _ = TagType::Id3v1.remove_from_path(path, options);
            let _ = TagType::Ape.remove_from_path(path, options);
        }
        let mut id3 = lofty::id3::v2::Id3v2Tag::from(tag);
        if let Some(p) = picture {
            // Latin-1 description encoding, as iTunes and Mp3tag write it: Windows and
            // iTunes skip cover frames whose (empty) description is UTF-16.
            id3.insert(lofty::id3::v2::Frame::Picture(lofty::id3::v2::AttachedPictureFrame::new(
                lofty::TextEncoding::Latin1,
                p,
            )));
        }
        return id3.save_to_path(path, options).map_err(err);
    }
    if let Some(p) = picture {
        tag.push_picture(p);
    }
    if format == OutputFormat::Aac {
        // iTunes reads gapless info for AAC from iTunSMPB, which FFmpeg doesn't write.
        let mut ilst = lofty::mp4::Ilst::from(tag);
        if let Some(g) = crate::gapless::read(path) {
            ilst.replace_atom(lofty::mp4::Atom::new(
                lofty::mp4::AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: "iTunSMPB".into() },
                lofty::mp4::AtomData::UTF8(g.itunsmpb()),
            ));
        }
        return ilst.save_to_path(path, options).map_err(err);
    }
    tag.save_to_path(path, options).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn reads_id3_style_and_vorbis_style_keys() {
        let id3 = map(&[
            ("title", "So What"),
            ("track", "1/5"),
            ("disc", "1/1"),
            ("album_artist", "Miles Davis"),
            ("date", "1959"),
            ("compilation", "0"),
        ]);
        let t = TagSet::from_ffprobe(&[&id3]);
        assert_eq!(
            (t.track, t.track_total, t.disc, t.disc_total, t.year),
            (Some(1), Some(5), Some(1), Some(1), Some(1959))
        );
        assert_eq!(t.album_artist.as_deref(), Some("Miles Davis"));
        assert!(!t.compilation);

        let vorbis = map(&[
            ("TITLE", "Blue"),
            ("TRACKNUMBER", "03"),
            ("TRACKTOTAL", "10"),
            ("ALBUMARTIST", "Joni"),
            ("DATE", "1971-06-22"),
            ("COMPILATION", "1"),
        ]);
        let t = TagSet::from_ffprobe(&[&vorbis]);
        assert_eq!((t.track, t.track_total, t.year, t.compilation), (Some(3), Some(10), Some(1971), true));
        assert_eq!(t.album_artist.as_deref(), Some("Joni"));
    }

    #[test]
    fn format_tags_win_and_blanks_are_ignored() {
        let format = map(&[("title", "A"), ("artist", "  ")]);
        let stream = map(&[("title", "B"), ("artist", "C")]);
        let t = TagSet::from_ffprobe(&[&format, &stream]);
        assert_eq!(t.title.as_deref(), Some("A"));
        assert_eq!(t.artist.as_deref(), Some("C"));
    }

    #[test]
    fn year_parsing() {
        assert_eq!(parse_year("1959"), Some(1959));
        assert_eq!(parse_year("1959-08-17"), Some(1959));
        assert_eq!(parse_year("17.08.1959"), Some(1959));
        assert_eq!(parse_year("12345"), None);
        assert_eq!(parse_year("n/a"), None);
    }

    #[test]
    fn zero_track_numbers_are_treated_as_missing() {
        let t = TagSet::from_ffprobe(&[&map(&[("track", "0/0")])]);
        assert_eq!((t.track, t.track_total), (None, None));
    }

    #[test]
    fn large_png_cover_becomes_small_jpeg() {
        let img = image::RgbImage::from_fn(2000, 1500, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let c = Cover::prepare(&png).unwrap();
        assert_eq!((c.width, c.height), (1000, 750));
        assert!(c.jpeg.starts_with(&[0xFF, 0xD8]));
        assert!(c.jpeg.len() <= COVER_MAX_BYTES);
    }

    #[test]
    fn progressive_or_cmyk_jpegs_are_not_kept_as_they_are() {
        // SOI, then SOF0/SOF2 with 3 or 4 components.
        let sof = |marker: u8, comps: u8| {
            let mut v = vec![0xFF, 0xD8, 0xFF, marker, 0x00, 0x11, 8, 0, 16, 0, 16, comps];
            v.extend_from_slice(&[0u8; 12]);
            v
        };
        assert!(plain_jpeg(&sof(0xC0, 3)));
        assert!(plain_jpeg(&sof(0xC0, 1)));
        assert!(!plain_jpeg(&sof(0xC2, 3)), "progressive");
        assert!(!plain_jpeg(&sof(0xC0, 4)), "CMYK");
        // A real baseline JPEG from the encoder is kept byte for byte.
        let img = image::RgbImage::from_pixel(300, 300, image::Rgb([200, 30, 30]));
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        assert!(plain_jpeg(&jpg));
        assert_eq!(Cover::prepare(&jpg).unwrap().jpeg, jpg);
    }

    #[test]
    fn mp3_cover_frame_is_the_way_itunes_reads_it() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.mp3");
        // A minimal MPEG frame header is enough for lofty to accept the file,
        // plus an old ID3v1 tag that must disappear.
        let mut data = vec![0xFF, 0xFB, 0x90, 0x64];
        data.extend(std::iter::repeat_n(0u8, 413));
        data.extend_from_slice(b"TAG");
        data.extend(std::iter::repeat_n(0u8, 125));
        std::fs::write(&p, &data).unwrap();
        let img = image::RgbImage::from_pixel(64, 64, image::Rgb([1, 2, 3]));
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let cover = Cover::prepare(&jpg).unwrap();
        let tags = TagSet { title: Some("Ünïcode".into()), ..Default::default() };
        write(&p, OutputFormat::Mp3, &tags, Some(&cover)).unwrap();
        let out = std::fs::read(&p).unwrap();
        assert_eq!(&out[..4], b"ID3\x03");
        assert_ne!(&out[out.len() - 128..out.len() - 125], b"TAG", "ID3v1 removed");
        let apic = out.windows(4).position(|w| w == b"APIC").expect("cover frame");
        let body = &out[apic + 10..];
        assert_eq!(body[0], 0, "Latin-1 description encoding");
        assert!(body[1..].starts_with(b"image/jpeg\0\x03\0\xFF\xD8"), "mime, front cover, empty description, JPEG");
    }

    #[test]
    fn garbage_cover_is_an_error() {
        assert!(Cover::prepare(b"not an image").is_err());
    }
}
