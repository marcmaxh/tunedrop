//! Every text key used in Rust or the UI must exist in i18n/en.json, so the
//! user never sees a raw key like "ui.something".

use std::collections::BTreeSet;
use std::path::Path;

fn files(dir: &Path, exts: &[&str], out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if p.is_dir() {
            if !["node_modules", "target", "dist", "gen"].contains(&name.as_str()) {
                files(&p, exts, out);
            }
        } else if p.extension().is_some_and(|x| exts.contains(&x.to_string_lossy().as_ref())) {
            out.push(p);
        }
    }
}

/// Quoted strings that look like message keys: `"ui.x"`, `'error.y'`, …
fn keys_in(text: &str) -> BTreeSet<String> {
    const PREFIXES: [&str; 7] = ["ui.", "error.", "note.", "plan.", "quality.", "field.", "result."];
    let mut out = BTreeSet::new();
    for quote in ['"', '\''] {
        for part in text.split(quote).skip(1).step_by(2) {
            if PREFIXES.iter().any(|p| part.starts_with(p))
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                && !part.ends_with('.')
            {
                out.insert(part.to_owned());
            }
        }
    }
    out
}

#[test]
fn every_used_key_has_english_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let table: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(root.join("i18n/en.json")).unwrap()).unwrap();
    let mut sources = Vec::new();
    files(&root.join("crates"), &["rs"], &mut sources);
    files(&root.join("app/src-tauri/src"), &["rs"], &mut sources);
    files(&root.join("app/src"), &["ts", "svelte"], &mut sources);
    let mut missing = Vec::new();
    let mut used = BTreeSet::new();
    for f in &sources {
        if f.ends_with("i18n.rs") {
            continue;
        }
        for k in keys_in(&std::fs::read_to_string(f).unwrap()) {
            used.insert(k.clone());
            if !table.contains_key(&k) {
                missing.push(format!("{k} ({})", f.display()));
            }
        }
    }
    // Keys built at runtime: field.<name> and ui.split_source.<source>.
    for f in [
        "title",
        "artist",
        "album",
        "album_artist",
        "track",
        "track_total",
        "disc",
        "disc_total",
        "year",
        "genre",
        "compilation",
    ] {
        if !table.contains_key(&format!("field.{f}")) {
            missing.push(format!("field.{f}"));
        }
    }
    for s in ["cue_sheet", "chapters", "music_brainz", "silence", "manual"] {
        if !table.contains_key(&format!("ui.split_source.{s}")) {
            missing.push(format!("ui.split_source.{s}"));
        }
    }
    assert!(used.len() > 100, "the scan should find the keys in use, found {}", used.len());
    assert!(missing.is_empty(), "missing English text for:\n{}", missing.join("\n"));
}
