//! Plans and runs a batch: several tracks in parallel, cancellable, each
//! finished file moved into place only when complete. One bad file never
//! stops the rest.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::audio::Codec;
use crate::encode::{self, Cut};
use crate::error::{CoreError, Result};
use crate::ffmpeg::Tools;
use crate::message::Message;
use crate::paths;
use crate::probe::{self, Probed};
use crate::profile::Target;
use crate::quality::{self, Action, Decision};
use crate::staging::{self, Staging};
use crate::tags::{self, Cover, TagSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: usize,
    pub source: Probed,
    pub decision: Decision,
    pub cut: Option<Cut>,
    /// Tags to write (the source's tags, possibly edited / confirmed).
    pub tags: TagSet,
    pub final_path: PathBuf,
    /// A file already exists at `final_path`.
    pub conflict: bool,
    /// This song went to iTunes before (see [`crate::history`]).
    #[serde(default)]
    pub already_added: bool,
    /// Cover picked on the review screen (raw image bytes); replaces the file's own.
    #[serde(skip)]
    pub cover: Option<std::sync::Arc<Vec<u8>>>,
}

/// What to do when a finished song's name is already taken. The UI asks the
/// user first; the default never touches existing files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnConflict {
    #[default]
    Skip,
    KeepBoth,
    /// Only after the user explicitly agreed.
    Replace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Outcome {
    Done { path: PathBuf, notes: Vec<Message> },
    Skipped { reason: Message },
    Failed { error: Message, detail: String },
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Event {
    Analysing { id: usize },
    Started { id: usize },
    Progress { id: usize, fraction: f64 },
    Finished { id: usize, outcome: Outcome },
}

/// Sources that could not be read are returned separately so the batch goes on.
pub struct ProbeReport {
    pub probed: Vec<Probed>,
    pub failed: Vec<(PathBuf, CoreError)>,
}

/// Expands dropped folders and probes every file in parallel.
pub async fn probe_all(tools: &Tools, inputs: &[PathBuf], parallel: usize, cancel: &CancellationToken) -> ProbeReport {
    let files = expand_inputs(inputs);
    let sem = Arc::new(Semaphore::new(parallel.max(1)));
    let mut tasks = Vec::new();
    for f in files {
        let (tools, sem, cancel) = (tools.clone(), sem.clone(), cancel.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let r = probe::probe(&tools, &f, &cancel).await;
            (f, r)
        }));
    }
    let mut report = ProbeReport { probed: vec![], failed: vec![] };
    for t in tasks {
        if let Ok((f, r)) = t.await {
            match r {
                Ok(p) => report.probed.push(p),
                Err(e) => report.failed.push((f, e)),
            }
        }
    }
    report.probed.sort_by(|a, b| a.path.cmp(&b.path));
    report
}

/// Files that are clearly not music are skipped silently; everything else
/// is probed, so the real codec decides (never the extension).
const IGNORED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "txt", "nfo", "log", "cue", "m3u", "m3u8", "pls", "pdf", "md5", "sfv",
    "ffp", "accurip", "ini", "db", "ds_store", "url", "html", "htm", "xml", "json", "wvc", "lrc",
];

pub fn expand_inputs(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<PathBuf> = inputs.to_vec();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                children.sort();
                stack.extend(children.into_iter().rev());
            }
        } else if p.is_file() {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if name.starts_with('.') || IGNORED_EXTENSIONS.contains(&ext.as_str()) {
                continue;
            }
            if seen.insert(p.clone()) {
                out.push(p);
            }
        }
    }
    out
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into())
}

fn parent_name(p: &Path) -> String {
    p.parent()
        .and_then(|d| d.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Unknown Album".into())
}

/// How finished files are arranged in the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// `Artist/Album/01 Title.ext`
    Library,
    /// `Artist - Album - 01 Title.ext`, all in one folder (iTunes's watched folder).
    Flat,
}

/// One song to convert: a whole file, or part of one (albums in one file).
#[derive(Debug, Clone)]
pub struct PlanItem {
    pub source: Probed,
    pub cut: Option<Cut>,
    pub tags: TagSet,
}

impl From<Probed> for PlanItem {
    fn from(p: Probed) -> Self {
        PlanItem { tags: p.tags.clone(), source: p, cut: None }
    }
}

/// Decides every track and its destination under `dest_root`.
pub fn plan(probed: Vec<Probed>, target: &Target, dest_root: &Path, layout: Layout) -> Vec<Job> {
    plan_items(probed.into_iter().map(PlanItem::from).collect(), target, dest_root, layout)
}

/// Like [`plan`], for songs that may be parts of files.
pub fn plan_items(items: Vec<PlanItem>, target: &Target, dest_root: &Path, layout: Layout) -> Vec<Job> {
    let mut used: HashSet<PathBuf> = HashSet::new();
    items
        .into_iter()
        .enumerate()
        .map(|(id, PlanItem { source, cut, tags })| {
            let decision = quality::decide(&source.audio, target);
            let mut tags = tags;
            if tags.title.is_none() {
                tags.title = Some(stem(&source.path));
            }
            let ext = decision.output_extension().unwrap_or("mp3");
            let rel = match layout {
                Layout::Library => paths::library_path(&tags, &stem(&source.path), &parent_name(&source.path), ext),
                Layout::Flat => paths::flat_name(&tags, &stem(&source.path), &parent_name(&source.path), ext).into(),
            };
            let base = dest_root.join(rel);
            let mut final_path = base.clone();
            // Two songs in this batch with the same name: number the later one.
            let mut n = 2;
            while used.contains(&final_path) {
                final_path = paths::numbered_variant(&base, n);
                n += 1;
            }
            used.insert(final_path.clone());
            let conflict = final_path.exists();
            Job { id, source, decision, cut, tags, final_path, conflict, already_added: false, cover: None }
        })
        .collect()
}

pub struct RunOptions {
    pub parallel: usize,
    pub on_conflict: OnConflict,
    /// Where the staging folder goes: the destination's parent, on the same drive.
    pub staging_parent: PathBuf,
}

pub fn default_parallelism() -> usize {
    std::thread::available_parallelism().map(|n| n.get().saturating_sub(1)).unwrap_or(1).clamp(1, 8)
}

type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

pub async fn run(
    tools: &Tools,
    mut jobs: Vec<Job>,
    opts: RunOptions,
    cancel: CancellationToken,
    on_event: EventSink,
) -> Vec<(usize, Outcome)> {
    let staging = match Staging::create(&opts.staging_parent) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            let err = CoreError::new("error.cannot_write", e.to_string());
            return jobs
                .iter()
                .map(|j| (j.id, Outcome::Failed { error: err.message.clone(), detail: err.detail.clone() }))
                .collect();
        }
    };

    apply_dsd_album_gain(tools, &mut jobs, opts.parallel, &cancel, &on_event).await;

    let sem = Arc::new(Semaphore::new(opts.parallel.max(1)));
    let mut tasks = Vec::new();
    for job in jobs {
        let (tools, sem, cancel, staging, on_event) =
            (tools.clone(), sem.clone(), cancel.clone(), staging.clone(), on_event.clone());
        let on_conflict = opts.on_conflict;
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            let id = job.id;
            let outcome = if cancel.is_cancelled() {
                Outcome::Cancelled
            } else {
                on_event(Event::Started { id });
                match run_job(&tools, &job, &staging, on_conflict, &cancel, &on_event).await {
                    Ok(o) => o,
                    Err(e) if e.is_cancelled() => Outcome::Cancelled,
                    Err(e) => {
                        tracing::warn!(path = %job.source.path.display(), detail = %e.detail, "job failed");
                        Outcome::Failed { error: e.message, detail: e.detail }
                    }
                }
            };
            on_event(Event::Finished { id, outcome: outcome.clone() });
            (id, outcome)
        }));
    }
    let mut results = Vec::new();
    for t in tasks {
        if let Ok(r) = t.await {
            results.push(r);
        }
    }
    results.sort_by_key(|(id, _)| *id);
    results
}

async fn run_job(
    tools: &Tools,
    job: &Job,
    staging: &Staging,
    on_conflict: OnConflict,
    cancel: &CancellationToken,
    on_event: &EventSink,
) -> Result<Outcome> {
    let ext = match job.decision.output_extension() {
        Some(e) => e,
        None => return Ok(Outcome::Skipped { reason: job.decision.summary.clone() }),
    };
    if job.already_added && on_conflict == OnConflict::Skip {
        return Ok(Outcome::Skipped { reason: Message::new("result.already_added") });
    }
    let mut final_path = job.final_path.clone();
    let mut replace = false;
    if final_path.exists() {
        match on_conflict {
            OnConflict::Skip => return Ok(Outcome::Skipped { reason: Message::new("error.output_exists") }),
            OnConflict::Replace => replace = true,
            OnConflict::KeepBoth => {
                let mut n = 2;
                while final_path.exists() {
                    final_path = paths::numbered_variant(&job.final_path, n);
                    n += 1;
                }
            }
        }
    }

    let mut notes = job.decision.notes.clone();
    let cover = match &job.cover {
        Some(bytes) => match Cover::prepare(bytes) {
            Ok(c) => Some(c),
            Err(_) => find_cover(tools, &job.source, cancel, &mut notes).await?,
        },
        None => find_cover(tools, &job.source, cancel, &mut notes).await?,
    };
    let tmp = staging.file(job.id, ext);
    let duration = expected_duration(job);

    match &job.decision.action {
        Action::Refuse => unreachable!("handled above"),
        Action::Keep { codec } => {
            let container_ok = match codec {
                Codec::Mp3 => job.source.container == "mp3",
                _ => job.source.container.contains("mp4") && job.source.container.contains("m4a"),
            };
            if container_ok && job.cut.is_none() {
                std::fs::copy(&job.source.path, &tmp)
                    .map_err(|e| CoreError::new("error.cannot_write", e.to_string()))?;
            } else {
                let input =
                    encode::Input { path: &job.source.path, sample_rate: job.source.audio.sample_rate, cut: job.cut };
                encode::remux(tools, &input, ext, &tmp, cancel).await?;
            }
            on_event(Event::Progress { id: job.id, fraction: 0.9 });
        }
        Action::Encode(spec) => {
            let id = job.id;
            let input =
                encode::Input { path: &job.source.path, sample_rate: job.source.audio.sample_rate, cut: job.cut };
            encode::encode(tools, &input, spec, &tmp, cancel, |secs| {
                if duration > 0.0 {
                    on_event(Event::Progress { id, fraction: (secs / duration).clamp(0.0, 0.99) });
                }
            })
            .await?;
        }
    }

    let format = match &job.decision.action {
        Action::Encode(spec) => spec.format,
        Action::Keep { codec: Codec::Aac } => crate::profile::OutputFormat::Aac,
        _ => crate::profile::OutputFormat::Mp3,
    };
    tags::write(&tmp, format, &job.tags, cover.as_ref())?;
    verify_output(tools, &tmp, duration, cancel).await?;

    if replace {
        std::fs::remove_file(&final_path).map_err(|e| CoreError::new("error.cannot_write", e.to_string()))?;
    }
    staging::move_into_place(&tmp, &final_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            CoreError::new("error.output_exists", e.to_string())
        } else {
            CoreError::new("error.cannot_write", e.to_string())
        }
    })?;
    Ok(Outcome::Done { path: final_path, notes })
}

pub(crate) fn expected_duration(job: &Job) -> f64 {
    match job.cut {
        Some(c) => {
            let rate = job.source.audio.sample_rate.max(1) as f64;
            let end = c.end_sample.map(|e| e as f64 / rate).unwrap_or(job.source.audio.duration_secs);
            end - c.start_sample as f64 / rate
        }
        None => job.source.audio.duration_secs,
    }
}

/// Re-reads the finished file before it is moved into place.
async fn verify_output(tools: &Tools, path: &Path, expected_secs: f64, cancel: &CancellationToken) -> Result<()> {
    let p = probe::probe(tools, path, cancel)
        .await
        .map_err(|e| CoreError::new("error.convert_failed", format!("output unreadable: {}", e.detail)))?;
    let got = p.audio.duration_secs;
    let tolerance = 0.5 + expected_secs * 0.01;
    if expected_secs > 0.0 && (got - expected_secs).abs() > tolerance {
        return Err(CoreError::new(
            "error.convert_failed",
            format!("output is {got:.2}s, expected {expected_secs:.2}s"),
        ));
    }
    Ok(())
}

const COVER_FILES: &[&str] = &["cover", "folder", "front", "albumart", "album"];

/// Embedded cover first, then an image file in the same folder.
pub async fn find_cover(
    tools: &Tools,
    source: &Probed,
    cancel: &CancellationToken,
    notes: &mut Vec<Message>,
) -> Result<Option<Cover>> {
    let mut raw: Option<Vec<u8>> = None;
    if let Some(stream) = source.cover_stream {
        match encode::extract_picture(tools, &source.path, stream, cancel).await {
            Ok(b) if !b.is_empty() => raw = Some(b),
            Err(e) if e.is_cancelled() => return Err(e),
            _ => {}
        }
    }
    if raw.is_none() {
        raw = folder_cover(&source.path).and_then(|p| std::fs::read(p).ok());
    }
    let Some(bytes) = raw else {
        notes.push(Message::new("note.no_cover"));
        return Ok(None);
    };
    match Cover::prepare(&bytes) {
        Ok(c) => Ok(Some(c)),
        Err(_) => {
            notes.push(Message::new("note.cover_unreadable"));
            Ok(None)
        }
    }
}

fn folder_cover(track: &Path) -> Option<PathBuf> {
    let dir = track.parent()?;
    let mut candidates: Vec<(usize, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
            if !matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
                return None;
            }
            let stem = p.file_stem()?.to_string_lossy().to_ascii_lowercase();
            let rank = COVER_FILES
                .iter()
                .position(|c| stem == *c || stem.starts_with(&format!("{c} ")) || stem.starts_with(&format!("{c}_")))?;
            Some((rank, p))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next().map(|(_, p)| p)
}

/// DSD albums often sound quiet. Measure the loudest peak of each album and
/// raise the whole album by one amount (max +6 dB, 1 dB headroom).
async fn apply_dsd_album_gain(
    tools: &Tools,
    jobs: &mut [Job],
    parallel: usize,
    cancel: &CancellationToken,
    on_event: &EventSink,
) {
    let mut albums: BTreeMap<(PathBuf, String), Vec<usize>> = BTreeMap::new();
    for (i, j) in jobs.iter().enumerate() {
        if let Action::Encode(s) = &j.decision.action
            && s.from_dsd
        {
            let key = (
                j.source.path.parent().map(Path::to_path_buf).unwrap_or_default(),
                j.tags.album.clone().unwrap_or_default(),
            );
            albums.entry(key).or_default().push(i);
        }
    }
    let sem = Arc::new(Semaphore::new(parallel.max(1)));
    for (_, idxs) in albums {
        let mut tasks = Vec::new();
        for &i in &idxs {
            let Action::Encode(spec) = jobs[i].decision.action.clone() else { continue };
            let (tools, sem, cancel, path, rate) = (
                tools.clone(),
                sem.clone(),
                cancel.clone(),
                jobs[i].source.path.clone(),
                jobs[i].source.audio.sample_rate,
            );
            on_event(Event::Analysing { id: jobs[i].id });
            tasks.push(tokio::spawn(async move {
                let _p = sem.acquire_owned().await;
                encode::measure_true_peak(&tools, &path, &spec, rate, &cancel).await
            }));
        }
        let mut peak = f64::NEG_INFINITY;
        let mut all_ok = true;
        for t in tasks {
            match t.await {
                Ok(Ok(p)) => peak = peak.max(p),
                _ => all_ok = false,
            }
        }
        // Without a complete measurement, play safe and add nothing.
        let gain = if all_ok && peak.is_finite() { quality::dsd_album_gain_db(peak) } else { 0.0 };
        if gain <= 0.0 {
            continue;
        }
        for &i in &idxs {
            if let Action::Encode(spec) = &mut jobs[i].decision.action {
                spec.gain_db = gain;
            }
            jobs[i].decision.notes.push(Message::new("note.dsd_gain").with("db", format!("{gain:.1}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_skips_images_and_hidden_and_dedups() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("Album");
        std::fs::create_dir(&sub).unwrap();
        for f in ["01.flac", "02.flac", "cover.jpg", ".DS_Store", "album.cue", "notes.txt"] {
            std::fs::write(sub.join(f), b"x").unwrap();
        }
        let files = expand_inputs(&[d.path().to_path_buf(), sub.join("01.flac")]);
        let names: Vec<_> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["01.flac", "02.flac"]);
    }

    #[test]
    fn folder_cover_prefers_cover_over_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Folder.JPG"), b"x").unwrap();
        std::fs::write(d.path().join("cover.png"), b"x").unwrap();
        std::fs::write(d.path().join("scan back.jpg"), b"x").unwrap();
        let c = folder_cover(&d.path().join("01.flac")).unwrap();
        assert_eq!(c.file_name().unwrap(), "cover.png");
    }
}
