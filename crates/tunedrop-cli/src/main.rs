//! Command-line front end to the Tunedrop core. Used for development,
//! testing and debugging reports; Dad uses the desktop app.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tokio_util::sync::CancellationToken;
use tunedrop_core::batch::{self, Event, OnConflict, Outcome, RunOptions};
use tunedrop_core::ffmpeg::Tools;
use tunedrop_core::message::Catalog;
use tunedrop_core::profile::Profile;
use tunedrop_core::quality;

#[derive(Parser)]
#[command(name = "tunedrop", version, about = "Convert music for iTunes")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show what each file really contains.
    Probe {
        paths: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Show what would happen, without converting.
    Plan {
        #[arg(short, long, default_value = "mp3-best")]
        profile: String,
        #[arg(short, long)]
        out: PathBuf,
        paths: Vec<PathBuf>,
    },
    /// Convert files and folders.
    Convert {
        /// Built-in id (mp3-best = V0, apple-lossless, mp3-smaller, mp3-320) or a spec such
        /// as mp3-320, mp3-v0, mp3-v2, aac-256, alac, alac-cd, flac, wav-cd.
        #[arg(short, long, default_value = "mp3-best")]
        profile: String,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(short, long)]
        jobs: Option<usize>,
        #[arg(long, value_enum, default_value_t = Conflict::Skip)]
        on_conflict: Conflict,
        paths: Vec<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Conflict {
    Skip,
    KeepBoth,
    Replace,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let tools = Tools::locate().map_err(|e| anyhow::anyhow!(e.detail)).context("ffmpeg and ffprobe are needed")?;
    let cat = Catalog::english();
    let cancel = CancellationToken::new();
    {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                eprintln!("\nCancelling…");
                cancel.cancel();
            }
        });
    }
    let parallel = batch::default_parallelism();

    match cli.cmd {
        Cmd::Probe { paths, json } => {
            let report = batch::probe_all(&tools, &paths, parallel, &cancel).await;
            if json {
                println!("{}", serde_json::to_string_pretty(&report.probed)?);
            } else {
                for p in &report.probed {
                    let a = &p.audio;
                    let depth = a
                        .bit_depth
                        .map(|d| format!("{d}-bit"))
                        .unwrap_or_else(|| if a.float { "float".into() } else { "-".into() });
                    let kbps = a.bitrate_kbps.map(|k| format!("{k} kbps")).unwrap_or_default();
                    println!(
                        "{}\n    {} ({:?}) · {} · {} Hz · {} ch · {} · {:.1}s · cover: {}",
                        p.path.display(),
                        cat.render(&quality::source_label(a)),
                        a.codec,
                        depth,
                        a.sample_rate,
                        a.channels,
                        kbps,
                        a.duration_secs,
                        if p.cover_stream.is_some() { "yes" } else { "no" }
                    );
                    let t = &p.tags;
                    println!(
                        "    {} – {} – {} [{}/{}]",
                        t.artist.as_deref().unwrap_or("?"),
                        t.album.as_deref().unwrap_or("?"),
                        t.title.as_deref().unwrap_or("?"),
                        t.track.map(|n| n.to_string()).unwrap_or_default(),
                        t.track_total.map(|n| n.to_string()).unwrap_or_default()
                    );
                }
            }
            for (f, e) in &report.failed {
                eprintln!("{}: {} ({})", f.display(), cat.render(&e.message), e.detail);
            }
        }
        Cmd::Plan { profile, out, paths } => {
            let target = Profile::from_spec(&profile).with_context(|| format!("unknown profile {profile}"))?;
            let report = batch::probe_all(&tools, &paths, parallel, &cancel).await;
            for j in batch::plan(report.probed, &target, &out, batch::Layout::Library) {
                println!("{}", j.source.path.display());
                println!(
                    "    {} → {}{}",
                    cat.render(&j.decision.summary),
                    j.final_path.display(),
                    if j.conflict { "  (already exists)" } else { "" }
                );
                for n in &j.decision.notes {
                    println!("    · {}", cat.render(n));
                }
            }
            for (f, e) in &report.failed {
                eprintln!("{}: {}", f.display(), cat.render(&e.message));
            }
        }
        Cmd::Convert { profile, out, jobs, on_conflict, paths } => {
            let target = Profile::from_spec(&profile).with_context(|| format!("unknown profile {profile}"))?;
            if paths.is_empty() {
                bail!("nothing to convert");
            }
            let report = batch::probe_all(&tools, &paths, parallel, &cancel).await;
            for (f, e) in &report.failed {
                eprintln!("✗ {}: {}", f.display(), cat.render(&e.message));
            }
            let plan = batch::plan(report.probed, &target, &out, batch::Layout::Library);
            let names: Vec<String> = plan
                .iter()
                .map(|j| j.source.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
                .collect();
            let names = Arc::new(names);
            let cat2 = Arc::new(Catalog::english());
            let sink = {
                let (names, cat) = (names.clone(), cat2.clone());
                Arc::new(move |e: Event| match e {
                    Event::Finished { id, outcome } => match outcome {
                        Outcome::Done { path, notes } => {
                            println!("✓ {} → {}", names[id], path.display());
                            for n in notes {
                                println!("    · {}", cat.render(&n));
                            }
                        }
                        Outcome::Skipped { reason } => println!("– {}: {}", names[id], cat.render(&reason)),
                        Outcome::Failed { error, detail } => {
                            println!("✗ {}: {} ({detail})", names[id], cat.render(&error))
                        }
                        Outcome::Cancelled => {}
                    },
                    Event::Analysing { id } => eprintln!("  analysing {}", names[id]),
                    _ => {}
                })
            };
            let on_conflict = match on_conflict {
                Conflict::Skip => OnConflict::Skip,
                Conflict::KeepBoth => OnConflict::KeepBoth,
                Conflict::Replace => OnConflict::Replace,
            };
            std::fs::create_dir_all(&out)?;
            let opts = RunOptions { parallel: jobs.unwrap_or(parallel), on_conflict, staging_parent: out.clone() };
            let results = batch::run(&tools, plan, opts, cancel.clone(), sink).await;
            let failed =
                results.iter().filter(|(_, o)| matches!(o, Outcome::Failed { .. })).count() + report.failed.len();
            let done = results.iter().filter(|(_, o)| matches!(o, Outcome::Done { .. })).count();
            println!("\n{done} converted, {failed} failed.");
            if failed > 0 {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
