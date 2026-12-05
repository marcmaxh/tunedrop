//! Locating and running the bundled `ffmpeg` / `ffprobe`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

const EXE: &str = std::env::consts::EXE_SUFFIX;

impl Tools {
    /// Looks in `$TUNEDROP_FFMPEG_DIR`, then next to the running program
    /// (where the installer puts them), then on `PATH`.
    pub fn locate() -> Result<Tools> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(d) = std::env::var_os("TUNEDROP_FFMPEG_DIR") {
            dirs.push(d.into());
        }
        if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            dirs.push(d);
        }
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        for dir in dirs {
            let ffmpeg = dir.join(format!("ffmpeg{EXE}"));
            let ffprobe = dir.join(format!("ffprobe{EXE}"));
            if ffmpeg.is_file() && ffprobe.is_file() {
                return Ok(Tools { ffmpeg, ffprobe });
            }
        }
        Err(CoreError::new("error.ffmpeg_missing", "ffmpeg/ffprobe not found"))
    }

    pub fn ffmpeg_cmd(&self) -> Command {
        let mut c = command(&self.ffmpeg);
        c.args(["-hide_banner", "-nostdin"]);
        c
    }

    pub fn ffprobe_cmd(&self) -> Command {
        command(&self.ffprobe)
    }
}

/// A child process that never opens a console window and dies with us.
fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Runs to completion, collecting output. Cancelling kills the process.
pub async fn run(mut cmd: Command, cancel: &CancellationToken) -> Result<Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let program = format!("{:?}", cmd.as_std().get_program());
    let mut child = cmd.spawn().map_err(|e| CoreError::new("error.ffmpeg_missing", format!("{program}: {e}")))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let collect = async {
        let mut o = Vec::new();
        let mut e = Vec::new();
        let (r1, r2) = tokio::join!(out.read_to_end(&mut o), err.read_to_end(&mut e));
        r1.and(r2).map(|_| (o, e))
    };
    let (o, e) = tokio::select! {
        r = collect => r.map_err(|e| CoreError::new("error.convert_failed", e.to_string()))?,
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err(CoreError::cancelled());
        }
    };
    let status = child.wait().await.map_err(|e| CoreError::new("error.convert_failed", e.to_string()))?;
    let stderr = String::from_utf8_lossy(&e).into_owned();
    if !status.success() {
        return Err(CoreError::new(
            "error.convert_failed",
            format!("{program} exited with {status}: {}", tail(&stderr)),
        ));
    }
    Ok(Output { stdout: o, stderr })
}

/// Runs ffmpeg with `-progress pipe:1`, reporting the position in seconds.
pub async fn run_with_progress(
    mut cmd: Command,
    cancel: &CancellationToken,
    mut on_progress: impl FnMut(f64),
) -> Result<String> {
    cmd.args(["-progress", "pipe:1", "-nostats"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| CoreError::new("error.ffmpeg_missing", e.to_string()))?;
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let err_task = tokio::spawn(async move {
        let mut e = Vec::new();
        let _ = stderr.read_to_end(&mut e).await;
        String::from_utf8_lossy(&e).into_owned()
    });
    let mut lines = BufReader::new(stdout).lines();
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    if let Some(us) = l.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                        on_progress(us / 1_000_000.0);
                    }
                }
                _ => break,
            },
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(CoreError::cancelled());
            }
        }
    }
    let status = child.wait().await.map_err(|e| CoreError::new("error.convert_failed", e.to_string()))?;
    let stderr = err_task.await.unwrap_or_default();
    if !status.success() {
        return Err(CoreError::new("error.convert_failed", format!("ffmpeg exited with {status}: {}", tail(&stderr))));
    }
    Ok(stderr)
}

fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().rev().take(8).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}
