//! "Save report for Marc": a zip with logs, settings and file details.
//! Never includes audio.

use std::io::Write;
use std::path::Path;

use zip::write::SimpleFileOptions;

/// Writes `entries` (name, text) plus every `*.log` file in `log_dir`.
pub fn write_report(out: &Path, log_dir: Option<&Path>, entries: &[(&str, String)]) -> std::io::Result<()> {
    let tmp = out.with_extension("zip.tmp");
    let file = std::fs::File::create(&tmp)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in entries {
        zip.start_file(*name, opts).map_err(std::io::Error::other)?;
        zip.write_all(text.as_bytes())?;
    }
    if let Some(dir) = log_dir
        && let Ok(rd) = std::fs::read_dir(dir)
    {
        let mut logs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        logs.sort();
        for p in logs {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            if !name.contains(".log") {
                continue;
            }
            // Only the tail of very large logs.
            let bytes = std::fs::read(&p)?;
            let start = bytes.len().saturating_sub(5 * 1024 * 1024);
            zip.start_file(format!("logs/{name}"), opts).map_err(std::io::Error::other)?;
            zip.write_all(&bytes[start..])?;
        }
    }
    zip.finish().map_err(std::io::Error::other)?;
    std::fs::rename(&tmp, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_contains_entries_and_logs_only() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        std::fs::write(logs.join("tunedrop.log.2026-12-05"), "hello").unwrap();
        std::fs::write(logs.join("song.flac"), "audio!").unwrap();
        let out = d.path().join("report.zip");
        write_report(&out, Some(&logs), &[("system.txt", "Windows 11".into())]).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        let mut names: Vec<String> =
            (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["logs/tunedrop.log.2026-12-05", "system.txt"]);
    }
}
