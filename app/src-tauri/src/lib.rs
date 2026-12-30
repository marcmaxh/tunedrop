//! Desktop app: holds state and forwards commands to `tunedrop-core`.
//! No conversion logic lives here.

mod commands;
mod lookup;
mod platform;
mod splits;
mod view;
mod youtube;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::Manager;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tunedrop_core::batch::Outcome;
use tunedrop_core::ffmpeg::Tools;
use tunedrop_core::probe::Probed;
use tunedrop_core::settings::Settings;

pub struct Paths {
    pub settings: PathBuf,
    pub history: PathBuf,
    pub logs: PathBuf,
    pub default_save: PathBuf,
    pub music_dir: PathBuf,
    /// yt-dlp and Deno, downloaded on first use.
    pub tools: PathBuf,
    /// The user's Downloads folder (where the pickers open by default).
    pub downloads: PathBuf,
}

#[derive(Default)]
pub struct Inner {
    pub tracks: Vec<Probed>,
    /// Files that could not be read: (path, message key, detail).
    pub problems: Vec<(PathBuf, tunedrop_core::message::Message, String)>,
    pub settings: Settings,
    /// What went to iTunes or came from YouTube before.
    pub history: tunedrop_core::history::History,
    pub running: Option<CancellationToken>,
    pub covers: std::collections::HashMap<PathBuf, Option<String>>,
    /// Last batch, for the report.
    pub last_results: Vec<(PathBuf, Outcome)>,
    /// Tags chosen on the review screen, per file (the files themselves are never touched).
    pub edits: std::collections::HashMap<PathBuf, tunedrop_core::tags::TagSet>,
    /// MusicBrainz lookups per album key.
    pub lookups: std::collections::HashMap<String, lookup::Lookup>,
    /// Covers chosen on the review screen, per album key.
    pub album_covers: std::collections::HashMap<String, Arc<Vec<u8>>>,
    /// Albums whose suggestions were accepted, edited or declined.
    pub reviewed: std::collections::HashSet<String>,
    /// Albums in one file: where to split, per file.
    pub splits: std::collections::HashMap<PathBuf, splits::SplitState>,
    /// The last YouTube lookup, and a running YouTube job.
    pub yt_found: Option<tunedrop_core::youtube::Found>,
    pub yt_running: Option<CancellationToken>,
    /// The song being fetched to listen to.
    pub yt_listening: Option<CancellationToken>,
    /// The running search in the Downloads folder.
    pub searching: Option<CancellationToken>,
    /// Cover thumbnails of MusicBrainz releases (data URLs), per release id.
    pub release_thumbs: std::collections::HashMap<String, Option<String>>,
}

impl Inner {
    /// The tags that will be written for track `i`: edits if any, else the file's own.
    pub fn tags(&self, i: usize) -> &tunedrop_core::tags::TagSet {
        let t = &self.tracks[i];
        self.edits.get(&t.path).unwrap_or(&t.tags)
    }

    /// Tracks with their effective tags, ready for planning.
    pub fn effective_tracks(&self) -> Vec<Probed> {
        (0..self.tracks.len())
            .map(|i| {
                let mut t = self.tracks[i].clone();
                t.tags = self.tags(i).clone();
                t
            })
            .collect()
    }
}

pub struct AppState {
    pub paths: Paths,
    pub tools: Result<Tools, String>,
    pub mb: Result<tunedrop_core::musicbrainz::Client, String>,
    pub inner: Mutex<Inner>,
}

pub type State<'a> = tauri::State<'a, Arc<AppState>>;

fn init_logging(dir: &std::path::Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("tunedrop")
        .filename_suffix("log")
        .max_log_files(7)
        .build(dir)
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(writer).with_ansi(false).init();
    Some(guard)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let path = app.path();
            let config = path.app_config_dir()?;
            let logs = path.app_log_dir()?;
            let _ = std::fs::create_dir_all(&logs);
            if let Some(guard) = init_logging(&logs) {
                // Keep the log writer alive for the whole run.
                app.manage(guard);
            }
            let paths = Paths {
                settings: config.join("settings.json"),
                history: config.join("history.json"),
                logs,
                default_save: platform::default_save_folder(path.audio_dir().ok(), path.home_dir().ok()),
                music_dir: path.audio_dir().or_else(|_| path.home_dir().map(|h| h.join("Music"))).unwrap_or_default(),
                tools: path.app_local_data_dir()?.join("tools"),
                downloads: path
                    .download_dir()
                    .or_else(|_| path.home_dir().map(|h| h.join("Downloads")))
                    .unwrap_or_default(),
            };
            let settings = Settings::load(&paths.settings);
            let history = tunedrop_core::history::History::load(&paths.history);
            let tools = Tools::locate().map_err(|e| e.detail);
            tracing::info!(version = env!("CARGO_PKG_VERSION"), system = %platform::system_description(), ffmpeg = ?tools, "started");
            app.manage(Arc::new(AppState {
                paths,
                tools,
                mb: tunedrop_core::musicbrainz::Client::new().map_err(|e| e.detail),
                inner: Mutex::new(Inner { settings, history, ..Default::default() }),
            }));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::add_paths,
            commands::search_downloads,
            commands::remove_album,
            commands::clear,
            commands::album_cover,
            commands::preview,
            commands::convert,
            commands::cancel,
            commands::open_folder,
            commands::save_profile,
            commands::rename_profile,
            commands::delete_profile,
            commands::set_default_profile,
            commands::set_save_folder,
            commands::save_report,
            commands::set_add_to_itunes,
            commands::set_profile_folder,
            commands::set_pick_folder,
            commands::choose_itunes_folder,
            lookup::review,
            lookup::apply_review,
            lookup::skip_review,
            lookup::release_cover,
            splits::split_suggest,
            splits::split_apply,
            splits::split_disable,
            splits::split_preview,
            youtube::youtube_inspect,
            youtube::youtube_download,
            youtube::youtube_cancel,
            youtube::youtube_listen,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tunedrop");
}
