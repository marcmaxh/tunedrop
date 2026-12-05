//! Gapless playback info for AAC in MP4. FFmpeg writes the standard edit
//! list (`elst`); iTunes has long used Apple's own `iTunSMPB` tag instead.
//! This reads the edit list and builds the matching `iTunSMPB` value.

use std::path::Path;

/// (encoder delay, padding, real samples) from an MP4 file's audio track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gapless {
    pub priming: u64,
    pub padding: u64,
    pub samples: u64,
}

impl Gapless {
    /// The `----:com.apple.iTunes:iTunSMPB` value.
    pub fn itunsmpb(&self) -> String {
        format!(
            " 00000000 {:08X} {:08X} {:016X} 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000",
            self.priming, self.padding, self.samples
        )
    }
}

fn u32_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as u64)
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// Child boxes of `b` as (type, body).
fn boxes(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 8 <= b.len() {
        let Some(size32) = u32_at(b, i) else { break };
        let kind: [u8; 4] = b[i + 4..i + 8].try_into().unwrap();
        let (header, size) = match size32 {
            1 => match u64_at(b, i + 8) {
                Some(s) => (16, s as usize),
                None => break,
            },
            0 => (8, b.len() - i),
            s => (8, s as usize),
        };
        if size < header || i + size > b.len() {
            break;
        }
        out.push((kind, &b[i + header..i + size]));
        i += size;
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, _)| k == kind).map(|(_, body)| body)
}

/// (timescale, duration) from an `mvhd` or `mdhd` body.
fn header_times(body: &[u8]) -> Option<(u64, u64)> {
    match body.first()? {
        1 => Some((u32_at(body, 20)?, u64_at(body, 24)?)),
        _ => Some((u32_at(body, 12)?, u32_at(body, 16)?)),
    }
}

/// (segment duration in movie timescale, media time) of the first edit.
fn first_edit(elst: &[u8]) -> Option<(u64, i64)> {
    let version = *elst.first()?;
    if u32_at(elst, 4)? == 0 {
        return None;
    }
    match version {
        1 => Some((u64_at(elst, 8)?, u64_at(elst, 16)? as i64)),
        _ => Some((u32_at(elst, 8)?, u32_at(elst, 12)? as u32 as i32 as i64)),
    }
}

pub fn parse_mp4(data: &[u8]) -> Option<Gapless> {
    let moov = child(data, b"moov")?;
    let (movie_scale, _) = header_times(child(moov, b"mvhd")?)?;
    for (kind, trak) in boxes(moov) {
        if &kind != b"trak" {
            continue;
        }
        let mdia = child(trak, b"mdia")?;
        let hdlr = child(mdia, b"hdlr")?;
        if hdlr.get(8..12) != Some(b"soun") {
            continue;
        }
        let (media_scale, media_duration) = header_times(child(mdia, b"mdhd")?)?;
        let (segment, media_time) = first_edit(child(child(trak, b"edts")?, b"elst")?)?;
        // A coarser movie timescale (FFmpeg used milliseconds before 9.x)
        // can't give exact sample counts; a wrong iTunSMPB is worse than none.
        if media_time < 0 || movie_scale != media_scale {
            return None;
        }
        let samples = segment * media_scale / movie_scale;
        let priming = media_time as u64;
        let padding = media_duration.checked_sub(priming + samples)?;
        return Some(Gapless { priming, padding, samples });
    }
    None
}

pub fn read(path: &Path) -> Option<Gapless> {
    parse_mp4(&std::fs::read(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bn(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn reads_edit_list_into_itunsmpb() {
        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        let mut mdhd = vec![0u8; 20];
        mdhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mdhd[16..20].copy_from_slice(&(445u32 * 1024).to_be_bytes());
        let mut hdlr = vec![0u8; 12];
        hdlr[8..12].copy_from_slice(b"soun");
        let mut elst = vec![0u8; 8];
        elst[4..8].copy_from_slice(&1u32.to_be_bytes());
        elst.extend_from_slice(&454_230u32.to_be_bytes()); // 10.3 s in movie timescale
        elst.extend_from_slice(&1024u32.to_be_bytes());
        elst.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        let mdia = [bn(b"hdlr", &hdlr), bn(b"mdhd", &mdhd)].concat();
        let trak = [bn(b"edts", &bn(b"elst", &elst)), bn(b"mdia", &mdia)].concat();
        let moov = [bn(b"mvhd", &mvhd), bn(b"trak", &trak)].concat();
        let file = [bn(b"ftyp", b"M4A "), bn(b"moov", &moov)].concat();
        let g = parse_mp4(&file).unwrap();
        assert_eq!(g, Gapless { priming: 1024, padding: 445 * 1024 - 1024 - 454_230, samples: 454_230 });
        assert!(g.itunsmpb().starts_with(" 00000000 00000400 "));
        assert!(g.itunsmpb().contains("000000000006EE56"));
    }

    #[test]
    fn coarse_timescale_gives_no_tag() {
        let mut mvhd = vec![0u8; 20];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        let mut mdhd = vec![0u8; 20];
        mdhd[12..16].copy_from_slice(&44_100u32.to_be_bytes());
        mdhd[16..20].copy_from_slice(&(445u32 * 1024).to_be_bytes());
        let mut hdlr = vec![0u8; 12];
        hdlr[8..12].copy_from_slice(b"soun");
        let mut elst = vec![0u8; 8];
        elst[4..8].copy_from_slice(&1u32.to_be_bytes());
        elst.extend_from_slice(&10_300u32.to_be_bytes());
        elst.extend_from_slice(&1024u32.to_be_bytes());
        elst.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        let mdia = [bn(b"hdlr", &hdlr), bn(b"mdhd", &mdhd)].concat();
        let trak = [bn(b"edts", &bn(b"elst", &elst)), bn(b"mdia", &mdia)].concat();
        let moov = [bn(b"mvhd", &mvhd), bn(b"trak", &trak)].concat();
        assert!(parse_mp4(&bn(b"moov", &moov)).is_none());
    }

    #[test]
    fn garbage_is_none() {
        assert!(parse_mp4(b"not an mp4").is_none());
    }
}
