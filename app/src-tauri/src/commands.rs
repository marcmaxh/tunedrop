//! Tauri commands. Each one is a thin wrapper around `tunedrop-core`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;
use tokio_util::sync::CancellationToken;
use tunedrop_core::batch::{self, Event, Layout, OnConflict, Outcome, RunOptions};
use tunedrop_core::ffmpeg::Tools;
use tunedrop_core::message::Message;
use tunedrop_core::profile::{Destination, Profile};
use tunedrop_core::quality::Action;
use tunedrop_core::settings::{ProfileError, ResolvedDestination};
use tunedrop_core::{finder, itunes, report, tags};

use crate::view::{
    self, ConvertSummary, DestinationView, FailureView, ItunesOption, ItunesResult, PreviewView, ProfileView,
    TrackPlanView,
};
use crate::{Inner, State, platform};

type CmdResult<T> = Result<T, Message>;

fn tools(state: &State<'_>) -> CmdResult<Tools> {
    state.tools.clone().map_err(|_| Message::new("error.ffmpeg_missing"))
}

fn profile_error(e: ProfileError) -> Message {
    Message::new(match e {
        ProfileError::BuiltIn => "ui.profile_builtin",
        ProfileError::NotFound => "ui.profile_missing",
        ProfileError::BadName => "ui.profile_bad_name",
    })
}

fn save_settings(state: &State<'_>, inner: &Inner) -> CmdResult<()> {
    inner.settings.save(&state.paths.settings).map_err(|e| {
        tracing::error!("saving settings: {e}");
        Message::new("error.cannot_save_settings")
    })
}

#[derive(Serialize)]
pub struct AppInfo {
    version: &'static str,
    itunes_supported: bool,
    profiles: Vec<ProfileView>,
    save_folder: PathBuf,
    /// Where the song/folder pickers always open, and what the search looks through.
    pick_start: PathBuf,
    itunes_folder: Option<PathBuf>,
    /// Where the iTunes folder picker opens.
    itunes_picker_start: PathBuf,
    music: view::MusicView,
    ffmpeg_ok: bool,
}

fn pick_start(state: &State<'_>, inner: &Inner) -> PathBuf {
    inner.settings.pick_folder.clone().filter(|p| p.is_dir()).unwrap_or_else(|| state.paths.downloads.clone())
}

fn app_info_from(state: &State<'_>, inner: &Inner) -> AppInfo {
    let default = inner.settings.default_profile().id;
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        itunes_supported: platform::itunes_supported(),
        profiles: inner
            .settings
            .profiles()
            .into_iter()
            .map(|p| ProfileView { is_default: p.id == default, profile: p })
            .collect(),
        save_folder: inner.settings.save_folder.clone().unwrap_or_else(|| state.paths.default_save.clone()),
        pick_start: pick_start(state, inner),
        itunes_folder: inner.settings.itunes_folder.clone(),
        itunes_picker_start: itunes::picker_start(&state.paths.music_dir),
        music: view::music(inner),
        ffmpeg_ok: state.tools.is_ok(),
    }
}

#[tauri::command]
pub async fn app_info(state: State<'_>) -> CmdResult<AppInfo> {
    let inner = state.inner.lock().await;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn add_paths(app: AppHandle, state: State<'_>, paths: Vec<PathBuf>) -> CmdResult<view::MusicView> {
    let tools = tools(&state)?;
    tracing::info!(count = paths.len(), "adding paths");
    let report = batch::probe_all(&tools, &paths, batch::default_parallelism() + 1, &CancellationToken::new()).await;
    let mut inner = state.inner.lock().await;
    let known: BTreeSet<PathBuf> = inner.tracks.iter().map(|t| t.path.clone()).collect();
    for p in report.probed {
        if !known.contains(&p.path) {
            inner.tracks.push(p);
        }
    }
    inner.tracks.sort_by(|a, b| a.path.cmp(&b.path));
    for (path, err) in report.failed {
        tracing::warn!(path = %path.display(), detail = %err.detail, "unreadable file");
        if !inner.problems.iter().any(|(p, _, _)| p == &path) {
            inner.problems.push((path, err.message, err.detail));
        }
    }
    crate::splits::detect_new(&mut inner);
    crate::lookup::start_lookups(&app, tauri::State::inner(&state).clone(), &mut inner);
    Ok(view::music(&inner))
}

/// Albums and songs by name in the folder the pickers open in. A new search
/// replaces one that is still running, which then returns nothing.
#[tauri::command]
pub async fn search_downloads(state: State<'_>, query: String) -> CmdResult<Option<finder::Found>> {
    let cancel = CancellationToken::new();
    let root = {
        let mut inner = state.inner.lock().await;
        if let Some(old) = inner.searching.replace(cancel.clone()) {
            old.cancel();
        }
        pick_start(&state, &inner)
    };
    tauri::async_runtime::spawn_blocking(move || finder::find(&root, &query, || cancel.is_cancelled())).await.map_err(
        |e| {
            tracing::error!("searching downloads: {e}");
            Message::new("error.search_failed")
        },
    )
}

#[tauri::command]
pub async fn remove_album(state: State<'_>, track_ids: Vec<usize>) -> CmdResult<view::MusicView> {
    let mut inner = state.inner.lock().await;
    let remove: BTreeSet<usize> = track_ids.into_iter().collect();
    let tracks = std::mem::take(&mut inner.tracks);
    inner.tracks = tracks.into_iter().enumerate().filter(|(i, _)| !remove.contains(i)).map(|(_, t)| t).collect();
    Ok(view::music(&inner))
}

#[tauri::command]
pub async fn clear(state: State<'_>) -> CmdResult<view::MusicView> {
    let mut inner = state.inner.lock().await;
    inner.tracks.clear();
    inner.problems.clear();
    inner.covers.clear();
    inner.edits.clear();
    inner.lookups.clear();
    inner.album_covers.clear();
    inner.reviewed.clear();
    inner.splits.clear();
    Ok(view::music(&inner))
}

/// Cover thumbnail of a track's album as a data URL.
#[tauri::command]
pub async fn album_cover(state: State<'_>, track_id: usize) -> CmdResult<Option<String>> {
    let tools = tools(&state)?;
    let track = {
        let inner = state.inner.lock().await;
        let Some(t) = inner.tracks.get(track_id) else { return Ok(None) };
        let key = t.path.parent().map(PathBuf::from).unwrap_or_default();
        if let Some(c) = inner.covers.get(&key) {
            return Ok(c.clone());
        }
        t.clone()
    };
    let mut notes = Vec::new();
    let cover = batch::find_cover(&tools, &track, &CancellationToken::new(), &mut notes).await.ok().flatten();
    let url = cover
        .and_then(|c| tags::thumbnail(&c.jpeg, 240).ok())
        .map(|jpeg| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)));
    let key = track.path.parent().map(PathBuf::from).unwrap_or_default();
    state.inner.lock().await.covers.insert(key, url.clone());
    Ok(url)
}

/// Where a profile's songs go, and how they are laid out there.
struct Dest {
    root: PathBuf,
    layout: Layout,
    /// Unfinished files are prepared here: same drive, never inside iTunes's folder.
    staging_parent: PathBuf,
    view: DestinationView,
    itunes: bool,
}

fn destination(state: &State<'_>, inner: &Inner, profile: &Profile) -> Dest {
    match inner.settings.resolve_destination(profile, platform::itunes_supported(), &state.paths.default_save) {
        ResolvedDestination::ITunes(p) => Dest {
            staging_parent: p.parent().map(PathBuf::from).unwrap_or_else(|| p.clone()),
            root: p.clone(),
            layout: Layout::Flat,
            view: DestinationView::Itunes { path: p },
            itunes: true,
        },
        ResolvedDestination::ITunesNotSet { fallback } => Dest {
            root: fallback.clone(),
            staging_parent: fallback.clone(),
            layout: Layout::Flat,
            view: DestinationView::ItunesNotSet { fallback },
            itunes: true,
        },
        ResolvedDestination::Folder(p) => Dest {
            root: p.clone(),
            staging_parent: p.clone(),
            layout: Layout::Library,
            view: DestinationView::Folder { path: p },
            itunes: false,
        },
    }
}

fn find_profile(inner: &Inner, id: &str) -> CmdResult<Profile> {
    inner.settings.profile(id).ok_or_else(|| Message::new("ui.profile_missing"))
}

#[tauri::command]
pub async fn preview(state: State<'_>, profile_id: String) -> CmdResult<PreviewView> {
    let inner = state.inner.lock().await;
    let profile = find_profile(&inner, &profile_id)?;
    let dest = destination(&state, &inner, &profile);
    let (items, origin) = crate::splits::plan_items(&inner);
    let mut jobs = batch::plan_items(items, &profile.target, &dest.root, dest.layout);
    if dest.itunes {
        inner.history.mark(&mut jobs);
    }
    let mut notes: Vec<Message> = Vec::new();
    for j in &jobs {
        for n in &j.decision.notes {
            if !notes.iter().any(|m| m.key == n.key) {
                notes.push(n.clone());
            }
        }
    }
    Ok(PreviewView {
        refused: jobs.iter().filter(|j| j.decision.action == Action::Refuse).count(),
        conflicts: jobs.iter().filter(|j| j.conflict).count(),
        already_added: jobs
            .iter()
            .filter(|j| j.already_added && !j.conflict && j.decision.action != Action::Refuse)
            .count(),
        notes,
        itunes_option: platform::itunes_supported().then(|| ItunesOption {
            on: profile.destination == Some(Destination::ITunes),
            possible: profile.target.format.itunes_importable(),
            folder: inner.settings.itunes_folder.clone(),
        }),
        destination: dest.view,
        tracks: jobs
            .into_iter()
            .map(|j| TrackPlanView {
                id: origin[j.id],
                refused: j.decision.action == Action::Refuse,
                conflict: j.conflict,
                summary: j.decision.summary,
                notes: j.decision.notes,
            })
            .collect(),
    })
}

#[tauri::command]
pub async fn convert(
    app: AppHandle,
    state: State<'_>,
    profile_id: String,
    on_conflict: OnConflict,
) -> CmdResult<ConvertSummary> {
    let tools = tools(&state)?;
    let cancel = CancellationToken::new();
    let (jobs, dest) = {
        let mut inner = state.inner.lock().await;
        if inner.running.is_some() {
            return Err(Message::new("ui.already_converting"));
        }
        let profile = find_profile(&inner, &profile_id)?;
        let dest = destination(&state, &inner, &profile);
        if matches!(dest.view, DestinationView::ItunesNotSet { .. }) {
            return Err(Message::new("ui.itunes_choose_first"));
        }
        inner.running = Some(cancel.clone());
        tracing::info!(profile = %profile.name, destination = %dest.root.display(), tracks = inner.tracks.len(), "convert");
        let (items, origin) = crate::splits::plan_items(&inner);
        let mut jobs = batch::plan_items(items, &profile.target, &dest.root, dest.layout);
        crate::lookup::attach_covers(&inner, &mut jobs, &origin);
        if dest.itunes {
            inner.history.mark(&mut jobs);
        }
        (jobs, dest)
    };
    let root = dest.root.clone();
    if let Err(e) = std::fs::create_dir_all(&root) {
        tracing::error!("creating {}: {e}", root.display());
        state.inner.lock().await.running = None;
        return Err(Message::new("error.cannot_write"));
    }
    let names: Vec<(PathBuf, String)> = jobs
        .iter()
        .map(|j| (j.source.path.clone(), j.source.path.file_name().unwrap_or_default().to_string_lossy().into_owned()))
        .collect();
    let sink = {
        let app = app.clone();
        Arc::new(move |e: Event| {
            let _ = app.emit("convert", e);
        })
    };
    let planned = jobs.clone();
    let started = std::time::SystemTime::now();
    let opts =
        RunOptions { parallel: batch::default_parallelism(), on_conflict, staging_parent: dest.staging_parent.clone() };
    let results = batch::run(&tools, jobs, opts, cancel.clone(), sink).await;

    let mut summary = ConvertSummary {
        done: 0,
        failed: 0,
        skipped: 0,
        cancelled: cancel.is_cancelled(),
        folder: root.clone(),
        failures: vec![],
        itunes: None,
    };
    let mut done_paths = Vec::new();
    for (id, outcome) in &results {
        let (path, file) = &names[*id];
        match outcome {
            Outcome::Done { path: out, .. } => {
                summary.done += 1;
                done_paths.push(out.clone());
            }
            Outcome::Skipped { .. } => summary.skipped += 1,
            Outcome::Failed { error, detail } => {
                summary.failed += 1;
                tracing::warn!(source = %path.display(), %detail, "failed");
                summary.failures.push(FailureView { file: file.clone(), message: error.clone() });
            }
            Outcome::Cancelled => {}
        }
    }
    summary.folder = platform::common_parent(&done_paths, &root);
    if dest.itunes && !done_paths.is_empty() {
        let it = watch_itunes(&app, &root, &done_paths, started).await;
        if !it.not_added.is_empty() {
            summary.folder = root.join(itunes::NOT_ADDED);
        }
        remember(&state, &planned, &results, &it.not_added).await;
        summary.itunes = Some(it);
    }
    tracing::info!(
        done = summary.done,
        failed = summary.failed,
        skipped = summary.skipped,
        cancelled = summary.cancelled,
        "finished"
    );
    let mut inner = state.inner.lock().await;
    inner.running = None;
    inner.last_results = results.into_iter().map(|(id, o)| (names[id].0.clone(), o)).collect();
    Ok(summary)
}

/// Adds the songs iTunes has (or will take when it opens) to the history.
async fn remember(state: &State<'_>, jobs: &[batch::Job], results: &[(usize, Outcome)], not_added: &[String]) {
    let mut inner = state.inner.lock().await;
    for (id, outcome) in results {
        if let Outcome::Done { path, .. } = outcome
            && !path.file_name().is_some_and(|n| not_added.iter().any(|r| *r == n.to_string_lossy()))
        {
            inner.history.add(&jobs[*id]);
        }
    }
    save_history(state, &inner);
}

/// Forgetting a song only means no warning next time, so errors are just logged.
pub fn save_history(state: &State<'_>, inner: &Inner) {
    if let Err(e) = inner.history.save(&state.paths.history) {
        tracing::error!("saving history: {e}");
    }
}

/// After delivering songs to iTunes's folder: if iTunes is running, wait
/// (up to a minute) to see which songs it took and which it rejected.
async fn watch_itunes(
    app: &AppHandle,
    folder: &std::path::Path,
    delivered: &[PathBuf],
    since: std::time::SystemTime,
) -> ItunesResult {
    let running = platform::itunes_running().await;
    let file = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if !running {
        tracing::info!(count = delivered.len(), "iTunes not running; songs wait in the folder");
        return ItunesResult { running, added: 0, not_added: vec![], pending: delivered.len() };
    }
    let _ = app.emit("itunes-wait", delivered.len());
    let s = itunes::wait_for_import(folder, delivered, since, std::time::Duration::from_secs(60)).await;
    tracing::info!(added = s.added.len(), not_added = s.not_added.len(), pending = s.pending.len(), "iTunes import");
    ItunesResult {
        running,
        added: s.added.len(),
        not_added: s.not_added.iter().map(file).collect(),
        pending: s.pending.len(),
    }
}

/// Where "Choose songs…" and "Choose a folder…" always open.
#[tauri::command]
pub async fn set_pick_folder(state: State<'_>, path: PathBuf) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.pick_folder = Some(path);
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

/// Gives a profile its own folder ("Save to a folder" for that choice only).
#[tauri::command]
pub async fn set_profile_folder(state: State<'_>, profile_id: String, path: PathBuf) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.set_destination(&profile_id, Some(Destination::Folder(path))).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn set_add_to_itunes(state: State<'_>, profile_id: String, on: bool) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    let dest = on.then_some(Destination::ITunes);
    inner.settings.set_destination(&profile_id, dest).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

/// Stores the "Automatically Add to iTunes" folder. If the chosen folder
/// doesn't look like it (and isn't a parent of it), asks for confirmation
/// first by returning `ui.itunes_folder_wrong`; `force` stores it anyway.
#[tauri::command]
pub async fn choose_itunes_folder(state: State<'_>, path: PathBuf, force: bool) -> CmdResult<AppInfo> {
    let check = itunes::check_folder(&path);
    if !check.looks_right && !force {
        return Err(Message::new("ui.itunes_folder_wrong"));
    }
    tracing::info!(folder = %check.path.display(), looks_right = check.looks_right, "iTunes folder chosen");
    let mut inner = state.inner.lock().await;
    inner.settings.itunes_folder = Some(check.path);
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn cancel(state: State<'_>) -> CmdResult<()> {
    if let Some(c) = &state.inner.lock().await.running {
        tracing::info!("cancel requested");
        c.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn open_folder(app: AppHandle, path: PathBuf) -> CmdResult<()> {
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(|e| {
        tracing::warn!("open folder: {e}");
        Message::new("error.open_folder")
    })
}

#[derive(serde::Deserialize)]
pub struct NewProfile {
    name: String,
    target: tunedrop_core::profile::Target,
    destination: Option<Destination>,
}

#[tauri::command]
pub async fn save_profile(state: State<'_>, profile: NewProfile) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    let p = Profile {
        id: String::new(),
        name: profile.name,
        built_in: false,
        target: profile.target,
        destination: profile.destination,
    };
    inner.settings.add_profile(p).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn rename_profile(state: State<'_>, id: String, name: String) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.rename_profile(&id, &name).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn delete_profile(state: State<'_>, id: String) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.delete_profile(&id).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn set_default_profile(state: State<'_>, id: String) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.set_default(&id).map_err(profile_error)?;
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn set_save_folder(state: State<'_>, path: PathBuf) -> CmdResult<AppInfo> {
    let mut inner = state.inner.lock().await;
    inner.settings.save_folder = Some(path);
    save_settings(&state, &inner)?;
    Ok(app_info_from(&state, &inner))
}

#[tauri::command]
pub async fn save_report(state: State<'_>, path: PathBuf) -> CmdResult<()> {
    let inner = state.inner.lock().await;
    let ffmpeg = match &state.tools {
        Ok(t) => {
            let mut cmd = t.ffmpeg_cmd();
            cmd.arg("-version");
            match tunedrop_core::ffmpeg::run(cmd, &CancellationToken::new()).await {
                Ok(o) => String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_owned(),
                Err(e) => format!("ffmpeg failed: {}", e.detail),
            }
        }
        Err(e) => format!("ffmpeg missing: {e}"),
    };
    let system = format!(
        "Tunedrop {}\n{}\n{ffmpeg}\nsave folder: {}\n",
        env!("CARGO_PKG_VERSION"),
        platform::system_description(),
        inner.settings.save_folder.clone().unwrap_or(state.paths.default_save.clone()).display()
    );
    let problems: Vec<_> = inner.problems.iter().map(|(p, m, d)| (p, &m.key, d)).collect();
    let splits: Vec<_> = inner
        .splits
        .iter()
        .map(|(p, s)| (p, s.enabled, s.plan.source, s.plan.tracks.iter().map(|t| t.start).collect::<Vec<_>>()))
        .collect();
    let entries = [
        ("system.txt", system),
        ("settings.json", to_json(&inner.settings)),
        ("tracks.json", to_json(&inner.tracks)),
        ("unreadable.json", to_json(&problems)),
        ("last-conversion.json", to_json(&inner.last_results)),
        ("edited-tags.json", to_json(&inner.edits)),
        ("splits.json", to_json(&splits)),
    ];
    report::write_report(&path, Some(&state.paths.logs), &entries).map_err(|e| {
        tracing::error!("report: {e}");
        Message::new("error.cannot_write")
    })
}

fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}
