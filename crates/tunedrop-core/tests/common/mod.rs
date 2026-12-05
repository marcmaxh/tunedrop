//! Test fixtures generated on the fly with FFmpeg (and, for DSD, written
//! directly). No copyrighted audio is used or committed.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use tunedrop_core::batch::{self, Event, Job, OnConflict, Outcome, RunOptions};
use tunedrop_core::ffmpeg::Tools;
use tunedrop_core::profile::{Profile, Target};

/// The FFmpeg under test: what Tunedrop itself runs (`TUNEDROP_FFMPEG_DIR`,
/// e.g. the small bundled build).
pub fn tools() -> Tools {
    Tools::locate().expect("ffmpeg and ffprobe must be installed to run integration tests")
}

/// A full FFmpeg for making test files and checking results
/// (`TUNEDROP_FIXTURE_FFMPEG_DIR`), defaulting to the one under test.
pub fn fixture_tools() -> Tools {
    match std::env::var_os("TUNEDROP_FIXTURE_FFMPEG_DIR") {
        Some(dir) => {
            let dir = std::path::PathBuf::from(dir);
            let exe = std::env::consts::EXE_SUFFIX;
            Tools { ffmpeg: dir.join(format!("ffmpeg{exe}")), ffprobe: dir.join(format!("ffprobe{exe}")) }
        }
        None => tools(),
    }
}

/// Runs ffmpeg with `args`, panicking with its output on failure.
pub fn ffmpeg(args: &[&str]) {
    let t = fixture_tools();
    let out =
        Command::new(&t.ffmpeg).args(["-hide_banner", "-nostdin", "-v", "error", "-y"]).args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// A sine tone generator input for ffmpeg.
pub fn sine(rate: u32, secs: f32) -> String {
    format!("sine=f=997:d={secs}:sample_rate={rate}")
}

/// Generates `path` from a sine tone, with `channels` and encoder `args`.
pub fn tone(path: &Path, rate: u32, secs: f32, channels: u32, args: &[&str]) {
    let lavfi = sine(rate, secs);
    let ch = channels.to_string();
    let mut a = vec!["-f", "lavfi", "-i", &lavfi, "-ac", &ch];
    a.extend_from_slice(args);
    let p = path.to_str().unwrap();
    a.push(p);
    ffmpeg(&a);
}

/// A small JPEG cover of `size`×`size`.
pub fn gen_cover(path: &Path, size: u32) {
    let spec = format!("color=c=0x3366aa:s={size}x{size}");
    ffmpeg(&["-f", "lavfi", "-i", &spec, "-frames:v", "1", path.to_str().unwrap()]);
}

pub fn ffprobe(path: &Path) -> Value {
    let t = fixture_tools();
    let out = Command::new(&t.ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "ffprobe failed on {}", path.display());
    serde_json::from_slice(&out.stdout).unwrap()
}

pub struct Checked {
    pub json: Value,
}

impl Checked {
    pub fn of(path: &Path) -> Checked {
        Checked { json: ffprobe(path) }
    }
    fn audio(&self) -> &Value {
        self.json["streams"].as_array().unwrap().iter().find(|s| s["codec_type"] == "audio").unwrap()
    }
    pub fn codec(&self) -> String {
        self.audio()["codec_name"].as_str().unwrap().to_owned()
    }
    pub fn rate(&self) -> u32 {
        self.audio()["sample_rate"].as_str().unwrap().parse().unwrap()
    }
    pub fn channels(&self) -> u64 {
        self.audio()["channels"].as_u64().unwrap()
    }
    pub fn bits(&self) -> u32 {
        self.audio()["bits_per_raw_sample"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .filter(|&b| b > 0)
            .unwrap_or_else(|| self.audio()["bits_per_sample"].as_u64().unwrap_or(0) as u32)
    }
    pub fn kbps(&self) -> u32 {
        let b = self.audio()["bit_rate"].as_str().or(self.json["format"]["bit_rate"].as_str()).unwrap();
        (b.parse::<f64>().unwrap() / 1000.0).round() as u32
    }
    pub fn duration(&self) -> f64 {
        self.json["format"]["duration"].as_str().unwrap().parse().unwrap()
    }
    pub fn tag(&self, key: &str) -> Option<String> {
        let tags = self.json["format"]["tags"].as_object()?;
        tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str().unwrap().to_owned())
    }
    /// (width, height) of the embedded cover.
    pub fn cover(&self) -> Option<(u64, u64)> {
        self.json["streams"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["codec_type"] == "video")
            .map(|s| (s["width"].as_u64().unwrap(), s["height"].as_u64().unwrap()))
    }
}

/// Probes `inputs`, plans for `target` into `out`, runs, and returns jobs + outcomes.
pub async fn convert(inputs: &[PathBuf], target: &Target, out: &Path, on_conflict: OnConflict) -> Vec<(Job, Outcome)> {
    let tools = tools();
    let cancel = CancellationToken::new();
    let report = batch::probe_all(&tools, inputs, 4, &cancel).await;
    let jobs = batch::plan(report.probed, target, out, batch::Layout::Library);
    let opts = RunOptions { parallel: 4, on_conflict, staging_parent: out.to_path_buf() };
    let results = batch::run(&tools, jobs.clone(), opts, cancel, Arc::new(|_: Event| {})).await;
    jobs.into_iter().zip(results).map(|(j, (_, o))| (j, o)).collect()
}

pub fn target(spec: &str) -> Target {
    Profile::from_spec(spec).unwrap()
}

/// Converts one file and returns the output path, panicking on anything but success.
pub async fn convert_one(input: &Path, spec: &str, out: &Path) -> (Job, PathBuf) {
    let mut r = convert(&[input.to_path_buf()], &target(spec), out, OnConflict::Skip).await;
    assert_eq!(r.len(), 1);
    let (job, outcome) = r.remove(0);
    match outcome {
        Outcome::Done { path, .. } => (job, path),
        other => panic!("{} → {spec}: {other:?}", input.display()),
    }
}

/// MD5 of the raw audio packets (ignores tags), to prove audio was not re-encoded.
pub fn audio_packets_md5(path: &Path) -> String {
    let t = fixture_tools();
    let out = Command::new(&t.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// True peak in dBFS of a file.
pub fn true_peak(path: &Path) -> f64 {
    let t = fixture_tools();
    let out = Command::new(&t.ffmpeg)
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args(["-af", "ebur128=peak=true:framelog=quiet", "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    let mut in_tp = false;
    for l in log.lines().map(str::trim) {
        if l.starts_with("True peak:") {
            in_tp = true;
        } else if in_tp && l.starts_with("Peak:") {
            return l.trim_start_matches("Peak:").trim().trim_end_matches("dBFS").trim().parse().unwrap();
        }
    }
    panic!("no true peak in log");
}

// ---------------------------------------------------------------- DSD ----

/// 1-bit DSD stream of a sine at `amplitude` (0..0.5) via a 2nd-order
/// sigma-delta modulator. Returns one Vec<bool> per channel.
fn sigma_delta(rate: u32, secs: f32, channels: u16, amplitude: f64) -> Vec<Vec<bool>> {
    let n = (rate as f64 * secs as f64) as usize;
    (0..channels)
        .map(|ch| {
            let (mut i1, mut i2, mut y) = (0.0f64, 0.0f64, 0.0f64);
            let f = 1000.0 + ch as f64 * 250.0;
            (0..n)
                .map(|k| {
                    let x = amplitude * (2.0 * std::f64::consts::PI * f * k as f64 / rate as f64).sin();
                    i1 += x - y;
                    i2 += i1 - y;
                    y = if i2 >= 0.0 { 1.0 } else { -1.0 };
                    y > 0.0
                })
                .collect()
        })
        .collect()
}

const DSD64: u32 = 2_822_400;

/// Writes a DSF file (Sony DSD Stream File): LSB-first, 4096-byte blocks per channel.
pub fn write_dsf(path: &Path, secs: f32, channels: u16, amplitude: f64) {
    const BLOCK: usize = 4096;
    let bits = sigma_delta(DSD64, secs, channels, amplitude);
    let samples = bits[0].len();
    let bytes_per_ch = samples.div_ceil(8);
    let blocks = bytes_per_ch.div_ceil(BLOCK);
    let mut data = Vec::with_capacity(blocks * BLOCK * channels as usize);
    for b in 0..blocks {
        for ch in bits.iter() {
            for i in 0..BLOCK {
                let byte_idx = b * BLOCK + i;
                let mut v = 0u8;
                if byte_idx < bytes_per_ch {
                    for bit in 0..8 {
                        if ch.get(byte_idx * 8 + bit).copied().unwrap_or(false) {
                            v |= 1 << bit; // LSB first
                        }
                    }
                } else {
                    v = 0x69; // DSD idle pattern
                }
                data.push(v);
            }
        }
    }
    let data_chunk = 12 + data.len() as u64;
    let total = 28 + 52 + data_chunk;
    let mut f = Vec::new();
    f.extend_from_slice(b"DSD ");
    f.extend_from_slice(&28u64.to_le_bytes());
    f.extend_from_slice(&total.to_le_bytes());
    f.extend_from_slice(&0u64.to_le_bytes()); // no metadata
    f.extend_from_slice(b"fmt ");
    f.extend_from_slice(&52u64.to_le_bytes());
    f.extend_from_slice(&1u32.to_le_bytes()); // version
    f.extend_from_slice(&0u32.to_le_bytes()); // DSD raw
    f.extend_from_slice(&(if channels == 1 { 1u32 } else { 2u32 }).to_le_bytes()); // channel type
    f.extend_from_slice(&(channels as u32).to_le_bytes());
    f.extend_from_slice(&DSD64.to_le_bytes());
    f.extend_from_slice(&1u32.to_le_bytes()); // bits per sample: LSB first
    f.extend_from_slice(&(samples as u64).to_le_bytes());
    f.extend_from_slice(&(BLOCK as u32).to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(b"data");
    f.extend_from_slice(&data_chunk.to_le_bytes());
    f.extend_from_slice(&data);
    std::fs::write(path, f).unwrap();
}

/// Writes an uncompressed DSDIFF (.dff) file: big-endian, MSB-first, byte-interleaved.
pub fn write_dff(path: &Path, secs: f32, amplitude: f64) {
    let bits = sigma_delta(DSD64, secs, 2, amplitude);
    let bytes_per_ch = bits[0].len() / 8;
    let mut data = Vec::with_capacity(bytes_per_ch * 2);
    for i in 0..bytes_per_ch {
        for ch in &bits {
            let mut v = 0u8;
            for bit in 0..8 {
                if ch[i * 8 + bit] {
                    v |= 0x80 >> bit; // MSB first
                }
            }
            data.push(v);
        }
    }
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut c = id.to_vec();
        c.extend_from_slice(&(body.len() as u64).to_be_bytes());
        c.extend_from_slice(body);
        if body.len() % 2 == 1 {
            c.push(0);
        }
        c
    }
    let fver = chunk(b"FVER", &0x0105_0000u32.to_be_bytes());
    let fs = chunk(b"FS  ", &DSD64.to_be_bytes());
    let mut chnl_body = 2u16.to_be_bytes().to_vec();
    chnl_body.extend_from_slice(b"SLFTSRGT");
    let chnl = chunk(b"CHNL", &chnl_body);
    let mut cmpr_body = b"DSD ".to_vec();
    let name = b"not compressed";
    cmpr_body.push(name.len() as u8);
    cmpr_body.extend_from_slice(name);
    let cmpr = chunk(b"CMPR", &cmpr_body);
    let mut prop_body = b"SND ".to_vec();
    prop_body.extend(fs);
    prop_body.extend(chnl);
    prop_body.extend(cmpr);
    let prop = chunk(b"PROP", &prop_body);
    let dsd = chunk(b"DSD ", &data);
    let mut form = b"DSD ".to_vec();
    form.extend(fver);
    form.extend(prop);
    form.extend(dsd);
    std::fs::write(path, chunk(b"FRM8", &form)).unwrap();
}
