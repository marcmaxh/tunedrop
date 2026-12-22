//! YouTube: look up a link or search, download chosen songs, then hand the
//! files to the normal Check → Convert → iTunes flow.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tunedrop_core::message::Message;
use tunedrop_core::youtube::{self, Choice, Entry, Kind, Request, ToolStep, YtTools};

use crate::State;

#[derive(Serialize, Clone)]
pub struct Offer {
    choice: Choice,
    kbps: Option<f64>,
}

#[derive(Serialize)]
pub struct FoundView {
    kind: Kind,
    title: String,
    channel: Option<String>,
    entries: Vec<Entry>,
    offers: Vec<Offer>,
    /// Pre-tick everything for albums and playlists, nothing for searches and channels.
    select_all: bool,
    /// Videos downloaded before.
    downloaded: Vec<String>,
    /// A full-album video: the number of songs it will be split into.
    songs: usize,
}

async fn tools(app: &AppHandle, state: &State<'_>) -> Result<YtTools, Message> {
    let dir = state.paths.tools.clone();
    let app2 = app.clone();
    youtube::ensure_tools(&dir, move |s: ToolStep| {
        let _ = app2.emit("youtube-setup", s);
    })
    .await
    .map_err(|e| {
        tracing::warn!("youtube tools: {}", e.detail);
        e.message
    })
}

#[tauri::command]
pub async fn youtube_inspect(app: AppHandle, state: State<'_>, input: String) -> Result<FoundView, Message> {
    let yt = tools(&app, &state).await?;
    let cancel = CancellationToken::new();
    state.inner.lock().await.yt_running = Some(cancel.clone());
    let result = youtube::inspect(&yt, &input, &cancel).await;
    let mut inner = state.inner.lock().await;
    inner.yt_running = None;
    let found = result.map_err(|e| {
        tracing::warn!("youtube inspect: {}", e.detail);
        e.message
    })?;
    tracing::info!(kind = ?found.kind, entries = found.entries.len(), "youtube found");
    let view = FoundView {
        kind: found.kind,
        title: found.title.clone(),
        channel: found.channel.clone(),
        entries: found.entries.clone(),
        offers: youtube::offers(&found.audio).into_iter().map(|(choice, kbps)| Offer { choice, kbps }).collect(),
        downloaded: found.entries.iter().filter(|e| inner.history.has_video(&e.id)).map(|e| e.id.clone()).collect(),
        songs: found.songs,
        select_all: matches!(found.kind, Kind::Album | Kind::Playlist | Kind::Video),
    };
    inner.yt_found = Some(found);
    Ok(view)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "snake_case", tag = "type")]
enum YtEvent {
    Progress { id: String, fraction: f64 },
    Done { id: String },
    Failed { id: String, message: Message },
}

#[derive(Serialize)]
pub struct DownloadResult {
    music: crate::view::MusicView,
    done: usize,
    failed: Vec<(String, Message)>,
    cancelled: bool,
}

/// Downloads the chosen songs (two at a time) and adds them to the list.
#[tauri::command]
pub async fn youtube_download(
    app: AppHandle,
    state: State<'_>,
    ids: Vec<String>,
    choice: Choice,
) -> Result<DownloadResult, Message> {
    let yt = tools(&app, &state).await?;
    let ffmpeg = state.tools.clone().map_err(|_| Message::new("error.ffmpeg_missing"))?;
    let cancel = CancellationToken::new();
    let found = {
        let mut inner = state.inner.lock().await;
        inner.yt_running = Some(cancel.clone());
        inner.yt_found.clone().ok_or_else(|| Message::new("error.youtube_not_found"))?
    };
    let root = {
        let inner = state.inner.lock().await;
        inner.settings.youtube_folder.clone().unwrap_or_else(|| state.paths.default_save.join("YouTube"))
    };
    let wanted: BTreeSet<String> = ids.into_iter().collect();
    let total = found.entries.len() as u32;
    let jobs: Vec<(u32, Entry)> = found
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| wanted.contains(&e.id))
        .map(|(i, e)| (i as u32 + 1, e.clone()))
        .collect();
    tracing::info!(songs = jobs.len(), ?choice, kind = ?found.kind, "youtube download");

    let found = Arc::new(found);
    let sem = Arc::new(Semaphore::new(2));
    let mut tasks = Vec::new();
    for (index, entry) in jobs {
        let (yt, ffmpeg, found, sem, cancel, app, root) =
            (yt.clone(), ffmpeg.clone(), found.clone(), sem.clone(), cancel.clone(), app.clone(), root.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await;
            if cancel.is_cancelled() {
                return (entry.id, Err(tunedrop_core::error::CoreError::cancelled()), None);
            }
            let dir = youtube::folder_for(&root, &found, &entry);
            let in_list = matches!(found.kind, Kind::Album | Kind::Playlist);
            let req = Request {
                entry: &entry,
                found: &found,
                choice,
                index: in_list.then_some(index),
                total: in_list.then_some(total),
                dir: &dir,
            };
            let id = entry.id.clone();
            let app2 = app.clone();
            let r = youtube::download(&yt, &ffmpeg, &req, &cancel, |f| {
                let _ = app2.emit("youtube", YtEvent::Progress { id: id.clone(), fraction: f });
            })
            .await;
            if let Ok((_, Some(cover))) = &r {
                // The folder's cover, for the Check screen and any song without its own.
                let cover_file = dir.join("cover.jpg");
                if !cover_file.exists() {
                    let _ = std::fs::write(&cover_file, &cover.jpeg);
                }
            }
            match &r {
                Ok(_) => {
                    let _ = app.emit("youtube", YtEvent::Done { id: entry.id.clone() });
                }
                Err(e) if !e.is_cancelled() => {
                    tracing::warn!(video = %entry.id, detail = %e.detail, "youtube download failed");
                    let _ = app.emit("youtube", YtEvent::Failed { id: entry.id.clone(), message: e.message.clone() });
                }
                Err(_) => {}
            }
            (entry.id, r.map(|(p, _)| p), Some(dir))
        }));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    let mut failed = Vec::new();
    let mut downloaded = Vec::new();
    for t in tasks {
        if let Ok((id, r, _)) = t.await {
            match r {
                Ok(p) => {
                    files.push(p);
                    downloaded.push(id);
                }
                Err(e) if !e.is_cancelled() => failed.push((id, e.message)),
                Err(_) => {}
            }
        }
    }
    {
        let mut inner = state.inner.lock().await;
        inner.yt_running = None;
        for id in &downloaded {
            inner.history.add_video(id);
        }
        if !downloaded.is_empty() {
            crate::commands::save_history(&state, &inner);
        }
    }
    let done = files.len();
    // Into the normal flow: the downloaded songs appear on the Check screen.
    let music = crate::commands::add_paths(app, state, files).await?;
    Ok(DownloadResult { music, done, failed, cancelled: cancel.is_cancelled() })
}

#[tauri::command]
pub async fn youtube_cancel(state: State<'_>) -> Result<(), Message> {
    if let Some(c) = &state.inner.lock().await.yt_running {
        c.cancel();
    }
    Ok(())
}

/// Half a minute of a song that was found, as an MP3 data URL to play. A new
/// request replaces one that is still loading; no id just stops it.
#[tauri::command]
pub async fn youtube_listen(app: AppHandle, state: State<'_>, id: Option<String>) -> Result<Option<String>, Message> {
    let cancel = CancellationToken::new();
    let entry = {
        let mut inner = state.inner.lock().await;
        if let Some(old) = inner.yt_listening.take() {
            old.cancel();
        }
        let Some(id) = id else { return Ok(None) };
        inner.yt_listening = Some(cancel.clone());
        inner
            .yt_found
            .as_ref()
            .and_then(|f| f.entries.iter().find(|e| e.id == id).cloned())
            .ok_or_else(|| Message::new("error.youtube_not_found"))?
    };
    let yt = tools(&app, &state).await?;
    let ffmpeg = state.tools.clone().map_err(|_| Message::new("error.ffmpeg_missing"))?;
    match youtube::listen(&yt, &ffmpeg, &entry, &cancel).await {
        Ok(mp3) => {
            let data = base64::engine::general_purpose::STANDARD.encode(mp3);
            Ok(Some(format!("data:audio/mpeg;base64,{data}")))
        }
        Err(e) if e.is_cancelled() => Ok(None),
        Err(e) => {
            tracing::warn!(video = %entry.id, detail = %e.detail, "youtube listen failed");
            Err(Message::new("error.youtube_listen"))
        }
    }
}
