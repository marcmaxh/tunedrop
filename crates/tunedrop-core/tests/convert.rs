//! End-to-end conversions on generated files, verified with ffprobe.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use tokio_util::sync::CancellationToken;
use tunedrop_core::audio::Codec;
use tunedrop_core::batch::{self, Event, OnConflict, Outcome, RunOptions};
use tunedrop_core::quality::Action;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// The main path: tagged FLAC with a large embedded cover → MP3 320 with
/// ID3v2.3, all iTunes fields, a resized cover and the right length.
#[tokio::test(flavor = "multi_thread")]
async fn flac_to_mp3_320_keeps_every_tag_and_cover() {
    let d = tmp();
    let cover = d.path().join("big.png");
    gen_cover(&cover, 1600);
    let plain = d.path().join("plain.flac");
    tone(&plain, 44_100, 3.0, 2, &["-c:a", "flac"]);
    let src = d.path().join("in.flac");
    ffmpeg(&[
        "-i",
        plain.to_str().unwrap(),
        "-i",
        cover.to_str().unwrap(),
        "-map",
        "0",
        "-map",
        "1",
        "-c",
        "copy",
        "-disposition:v",
        "attached_pic",
        "-metadata",
        "title=Déjà Vu: \"Live\"",
        "-metadata",
        "artist=Beyoncé feat. Jay-Z",
        "-metadata",
        "album=B'Day",
        "-metadata",
        "album_artist=Beyoncé",
        "-metadata",
        "track=3/10",
        "-metadata",
        "disc=1/2",
        "-metadata",
        "date=2006-09-01",
        "-metadata",
        "genre=R&B",
        "-metadata",
        "compilation=1",
        src.to_str().unwrap(),
    ]);
    let out = d.path().join("out");
    let (_, path) = convert_one(&src, "mp3-320", &out).await;

    // iTunes-style compilation layout, disc prefix, safe name.
    assert_eq!(path, out.join("Compilations/B'Day/1-03 Déjà Vu - 'Live'.mp3"));
    let c = Checked::of(&path);
    assert_eq!(c.codec(), "mp3");
    assert_eq!(c.rate(), 44_100);
    assert_eq!(c.channels(), 2);
    assert_eq!(c.kbps(), 320);
    assert!((c.duration() - 3.0).abs() < 0.1, "duration {}", c.duration());
    assert_eq!(&std::fs::read(&path).unwrap()[..4], b"ID3\x03", "ID3v2.3");
    assert_eq!(c.tag("title").as_deref(), Some("Déjà Vu: \"Live\""));
    assert_eq!(c.tag("artist").as_deref(), Some("Beyoncé feat. Jay-Z"));
    assert_eq!(c.tag("album").as_deref(), Some("B'Day"));
    assert_eq!(c.tag("album_artist").as_deref(), Some("Beyoncé"));
    assert_eq!(c.tag("track").as_deref(), Some("3/10"));
    assert_eq!(c.tag("disc").as_deref(), Some("1/2"));
    assert_eq!(c.tag("date").as_deref(), Some("2006"));
    assert_eq!(c.tag("genre").as_deref(), Some("R&B"));
    assert_eq!(c.tag("compilation").as_deref(), Some("1"));
    let (w, h) = c.cover().expect("cover embedded");
    assert_eq!((w, h), (1000, 1000));
}

#[tokio::test(flavor = "multi_thread")]
async fn m4a_outputs_carry_itunes_tags_and_cover_from_folder() {
    let d = tmp();
    let album = d.path().join("Some Album");
    std::fs::create_dir(&album).unwrap();
    gen_cover(&album.join("folder.jpg"), 600);
    let src = album.join("01.flac");
    tone(
        &src,
        48_000,
        2.0,
        2,
        &[
            "-c:a",
            "flac",
            "-metadata",
            "title=One",
            "-metadata",
            "artist=A",
            "-metadata",
            "album=Some Album",
            "-metadata",
            "track=1/2",
            "-metadata",
            "date=1999",
        ],
    );
    for spec in ["aac-256", "alac"] {
        let out = d.path().join(spec);
        let (_, path) = convert_one(&src, spec, &out).await;
        assert_eq!(path.extension().unwrap(), "m4a");
        let c = Checked::of(&path);
        assert_eq!(c.codec(), if spec == "alac" { "alac" } else { "aac" });
        assert_eq!(c.tag("title").as_deref(), Some("One"));
        assert_eq!(c.tag("track").as_deref(), Some("1/2"));
        assert_eq!(c.tag("date").as_deref(), Some("1999"));
        assert_eq!(c.cover(), Some((600, 600)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hires_lossless_is_never_raised_and_reduced_correctly() {
    let d = tmp();
    let src = d.path().join("hr.flac");
    tone(&src, 96_000, 2.0, 2, &["-c:a", "flac", "-sample_fmt", "s32"]);

    let (_, p) = convert_one(&src, "alac", &d.path().join("a")).await;
    let c = Checked::of(&p);
    assert_eq!((c.codec().as_str(), c.bits(), c.rate()), ("alac", 24, 96_000));

    let (_, p) = convert_one(&src, "alac-cd", &d.path().join("b")).await;
    let c = Checked::of(&p);
    assert_eq!((c.bits(), c.rate()), (16, 44_100));

    let (_, p) = convert_one(&src, "mp3-320", &d.path().join("c")).await;
    assert_eq!(Checked::of(&p).rate(), 48_000);

    let src = d.path().join("hr88.flac");
    tone(&src, 88_200, 2.0, 2, &["-c:a", "flac", "-sample_fmt", "s32"]);
    let (_, p) = convert_one(&src, "aac-256", &d.path().join("d")).await;
    assert_eq!(Checked::of(&p).rate(), 44_100);

    // CD-quality FLAC to "match source" ALAC stays 16-bit.
    let src = d.path().join("cd.flac");
    tone(&src, 44_100, 2.0, 2, &["-c:a", "flac"]);
    let (_, p) = convert_one(&src, "alac", &d.path().join("e")).await;
    assert_eq!(Checked::of(&p).bits(), 16);
}

#[tokio::test(flavor = "multi_thread")]
async fn padded_32_bit_wav_is_read_as_its_real_depth() {
    let d = tmp();
    let s24 = d.path().join("s24.wav");
    tone(&s24, 48_000, 2.0, 2, &["-c:a", "pcm_s24le"]);
    let s32 = d.path().join("s32.wav");
    ffmpeg(&["-i", s24.to_str().unwrap(), "-c:a", "pcm_s32le", s32.to_str().unwrap()]);
    let (job, p) = convert_one(&s32, "flac", &d.path().join("o")).await;
    assert_eq!(job.source.audio.bit_depth, Some(24));
    assert_eq!(Checked::of(&p).bits(), 24);
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_mono_kept_surround_downmixed() {
    let d = tmp();
    let mono = d.path().join("mono.wav");
    tone(&mono, 44_100, 2.0, 1, &["-c:a", "pcm_s16le"]);
    let (_, p) = convert_one(&mono, "mp3-320", &d.path().join("a")).await;
    assert_eq!(Checked::of(&p).channels(), 1);

    let six = d.path().join("six.flac");
    tone(&six, 48_000, 2.0, 6, &["-c:a", "flac"]);
    let (job, p) = convert_one(&six, "mp3-320", &d.path().join("b")).await;
    assert_eq!(Checked::of(&p).channels(), 2);
    assert!(job.decision.notes.iter().any(|n| n.key == "note.downmix"));
    let (_, p) = convert_one(&six, "flac", &d.path().join("c")).await;
    assert_eq!(Checked::of(&p).channels(), 6);
}

/// Every input format FFmpeg can create, identified by codec, converted to MP3.
#[tokio::test(flavor = "multi_thread")]
async fn input_formats_are_identified_by_codec_not_extension() {
    let d = tmp();
    let cases: Vec<(&str, Vec<&str>, Codec)> = vec![
        ("a.flac", vec!["-c:a", "flac"], Codec::Flac),
        ("b.wav", vec!["-c:a", "pcm_s16le"], Codec::Pcm),
        ("c.aiff", vec!["-c:a", "pcm_s24be"], Codec::Pcm),
        ("d.m4a", vec!["-c:a", "alac"], Codec::Alac),
        ("e.m4a", vec!["-c:a", "aac", "-b:a", "128k"], Codec::Aac),
        ("f.wv", vec!["-c:a", "wavpack"], Codec::WavPack),
        ("g.tta", vec!["-c:a", "tta"], Codec::Tta),
        ("h.mka", vec!["-c:a", "flac"], Codec::Flac),
        ("i.ogg", vec!["-c:a", "libvorbis", "-b:a", "128k"], Codec::Vorbis),
        ("j.opus", vec!["-c:a", "libopus", "-b:a", "96k"], Codec::Opus),
        ("k.wma", vec!["-c:a", "wmav2", "-b:a", "128k"], Codec::Wma),
        ("l.mp2", vec!["-c:a", "mp2", "-b:a", "192k"], Codec::Mp2),
        ("m.ac3", vec!["-c:a", "ac3", "-b:a", "192k"], Codec::Ac3),
        ("n.mp3", vec!["-c:a", "libmp3lame", "-b:a", "128k"], Codec::Mp3),
        // A FLAC stream with a misleading extension.
        ("o.mp3", vec!["-c:a", "flac", "-f", "flac"], Codec::Flac),
    ];
    let mut inputs = Vec::new();
    for (name, args, _) in &cases {
        let p = d.path().join(name);
        tone(&p, 44_100, 2.0, 2, args);
        inputs.push(p);
    }
    let out = d.path().join("out");
    let results = convert(&inputs, &target("mp3-320"), &out, OnConflict::KeepBoth).await;
    assert_eq!(results.len(), cases.len());
    for (job, outcome) in &results {
        let name = job.source.path.file_name().unwrap().to_str().unwrap();
        let expected = cases.iter().find(|c| c.0 == name).unwrap().2;
        assert_eq!(job.source.audio.codec, expected, "{name}");
        let Outcome::Done { path, .. } = outcome else { panic!("{name}: {outcome:?}") };
        let c = Checked::of(path);
        assert!(c.codec() == "mp3" || (c.codec() == "aac" && expected == Codec::Aac), "{name} → {}", c.codec());
        assert!((c.duration() - 2.0).abs() < 0.15, "{name}: {}", c.duration());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lossy_rules_end_to_end() {
    let d = tmp();
    // MP3 128 into MP3 320: the audio is copied bit for bit.
    let mp3 = d.path().join("128.mp3");
    tone(&mp3, 44_100, 2.0, 2, &["-c:a", "libmp3lame", "-b:a", "128k", "-metadata", "title=Low"]);
    let (job, p) = convert_one(&mp3, "mp3-320", &d.path().join("a")).await;
    assert!(matches!(job.decision.action, Action::Keep { .. }));
    assert_eq!(audio_packets_md5(&p), audio_packets_md5(&mp3));
    assert_eq!(Checked::of(&p).tag("title").as_deref(), Some("Low"));

    // AAC in a raw ADTS stream is rewrapped as .m4a without re-encoding.
    let adts = d.path().join("x.aac");
    tone(&adts, 44_100, 2.0, 2, &["-c:a", "aac", "-b:a", "256k"]);
    let (job, p) = convert_one(&adts, "mp3-320", &d.path().join("b")).await;
    assert!(matches!(job.decision.action, Action::Keep { .. }));
    assert_eq!(p.extension().unwrap(), "m4a");
    assert_eq!(Checked::of(&p).codec(), "aac");

    // Opus 96 to MP3 320 is capped at 160.
    let opus = d.path().join("x.opus");
    tone(&opus, 48_000, 2.0, 2, &["-c:a", "libopus", "-b:a", "96k"]);
    let (job, p) = convert_one(&opus, "mp3-320", &d.path().join("c")).await;
    let cap = job.decision.summary.params["kbps"].parse::<u32>().unwrap();
    assert!((128..=192).contains(&cap), "cap {cap}");
    assert_eq!(Checked::of(&p).kbps(), cap);

    // MP3 to a lossless format is refused, the file is skipped, nothing written.
    let r = convert(std::slice::from_ref(&mp3), &target("alac"), &d.path().join("e"), OnConflict::Skip).await;
    assert!(matches!(&r[0].1, Outcome::Skipped { reason } if reason.key == "plan.refuse_lossy_to_lossless"));
    assert!(batch::expand_inputs(&[d.path().join("e")]).is_empty());

    // MP3 320 to 128 is a real reduction.
    let hi = d.path().join("320.mp3");
    tone(&hi, 44_100, 2.0, 2, &["-c:a", "libmp3lame", "-b:a", "320k"]);
    let (_, p) = convert_one(&hi, "mp3-128", &d.path().join("f")).await;
    assert_eq!(Checked::of(&p).kbps(), 128);
}

#[tokio::test(flavor = "multi_thread")]
async fn dsf_to_alac_is_24_88_lowpassed_with_album_gain() {
    let d = tmp();
    let album = d.path().join("DSD Album");
    std::fs::create_dir(&album).unwrap();
    // Two tracks at different levels: one album gain for both, from the louder.
    write_dsf(&album.join("01.dsf"), 2.0, 2, 0.5);
    write_dsf(&album.join("02.dsf"), 2.0, 2, 0.25);
    let out = d.path().join("out");
    let results = convert(std::slice::from_ref(&album), &target("alac"), &out, OnConflict::Skip).await;
    let mut gains = Vec::new();
    let mut peaks = Vec::new();
    for (job, outcome) in &results {
        assert_eq!(job.source.audio.codec, Codec::Dsd);
        let Outcome::Done { path, notes } = outcome else { panic!("{outcome:?}") };
        let c = Checked::of(path);
        assert_eq!((c.codec().as_str(), c.bits(), c.rate()), ("alac", 24, 88_200));
        assert!((c.duration() - 2.0).abs() < 0.1);
        gains.push(notes.iter().find(|n| n.key == "note.dsd_gain").map(|n| n.params["db"].clone()));
        peaks.push(true_peak(path));
    }
    assert!(gains[0].is_some(), "quiet DSD gets gain");
    assert_eq!(gains[0], gains[1], "same gain for the whole album");
    let gain: f64 = gains[0].as_ref().unwrap().parse().unwrap();
    assert!(gain > 0.0 && gain <= 6.0);
    let loudest = peaks.iter().cloned().fold(f64::MIN, f64::max);
    assert!(loudest <= -0.9, "keeps 1 dB headroom, got {loudest}");
    assert!(peaks[1] < peaks[0] - 3.0, "relative loudness kept: {peaks:?}");

    let (_, p) = convert_one(&album.join("01.dsf"), "mp3-320", &d.path().join("mp3")).await;
    let c = Checked::of(&p);
    assert_eq!((c.rate(), c.channels()), (44_100, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn dff_converts() {
    let d = tmp();
    let src = d.path().join("x.dff");
    write_dff(&src, 1.0, 0.5);
    let (job, p) = convert_one(&src, "flac", &d.path().join("o")).await;
    assert_eq!(job.source.audio.codec, Codec::Dsd);
    let c = Checked::of(&p);
    assert_eq!((c.codec().as_str(), c.bits(), c.rate()), ("flac", 24, 88_200));
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_outputs_are_never_overwritten_without_asking() {
    let d = tmp();
    let src = d.path().join("t.flac");
    tone(&src, 44_100, 1.0, 2, &["-c:a", "flac", "-metadata", "title=T"]);
    let out = d.path().join("out");
    let (_, first) = convert_one(&src, "mp3-320", &out).await;
    let before = std::fs::read(&first).unwrap();

    let r = convert(std::slice::from_ref(&src), &target("mp3-v2"), &out, OnConflict::Skip).await;
    assert!(r[0].0.conflict);
    assert!(matches!(&r[0].1, Outcome::Skipped { reason } if reason.key == "error.output_exists"));
    assert_eq!(std::fs::read(&first).unwrap(), before);

    let r = convert(std::slice::from_ref(&src), &target("mp3-v2"), &out, OnConflict::KeepBoth).await;
    let Outcome::Done { path, .. } = &r[0].1 else { panic!() };
    assert!(path.to_string_lossy().ends_with("T (2).mp3"));
    assert_eq!(std::fs::read(&first).unwrap(), before);

    let r = convert(std::slice::from_ref(&src), &target("mp3-128"), &out, OnConflict::Replace).await;
    assert!(matches!(&r[0].1, Outcome::Done { .. }));
    assert_eq!(Checked::of(&first).kbps(), 128);
}

#[tokio::test(flavor = "multi_thread")]
async fn source_files_are_never_touched() {
    let d = tmp();
    let src = d.path().join("s.flac");
    tone(&src, 44_100, 1.0, 2, &["-c:a", "flac", "-metadata", "title=S"]);
    let before = std::fs::read(&src).unwrap();
    let modified = std::fs::metadata(&src).unwrap().modified().unwrap();
    convert_one(&src, "mp3-320", &d.path().join("o")).await;
    assert_eq!(std::fs::read(&src).unwrap(), before);
    assert_eq!(std::fs::metadata(&src).unwrap().modified().unwrap(), modified);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_file_does_not_stop_the_batch() {
    let d = tmp();
    let good = d.path().join("good.flac");
    tone(&good, 44_100, 1.0, 2, &["-c:a", "flac"]);
    std::fs::write(d.path().join("bad.flac"), b"fLaC but not really").unwrap();
    std::fs::write(d.path().join("empty.mp3"), b"").unwrap();
    let tools = tools();
    let report = batch::probe_all(&tools, &[d.path().to_path_buf()], 2, &CancellationToken::new()).await;
    assert_eq!(report.probed.len(), 1);
    assert_eq!(report.failed.len(), 2);
    let r = convert(&[d.path().to_path_buf()], &target("mp3-320"), &d.path().join("out"), OnConflict::Skip).await;
    assert_eq!(r.len(), 1);
    assert!(matches!(r[0].1, Outcome::Done { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_leaves_no_partial_files() {
    let d = tmp();
    let mut inputs = Vec::new();
    for i in 0..4 {
        let p = d.path().join(format!("{i}.wav"));
        tone(&p, 96_000, 120.0, 2, &["-c:a", "pcm_s24le"]);
        inputs.push(p);
    }
    let tools = tools();
    let cancel = CancellationToken::new();
    let report = batch::probe_all(&tools, &inputs, 4, &cancel).await;
    let out = d.path().join("out");
    let jobs = batch::plan(report.probed, &target("mp3-v0"), &out, batch::Layout::Library);
    let c2 = cancel.clone();
    let sink = Arc::new(move |e: Event| {
        if let Event::Progress { fraction, .. } = e
            && fraction > 0.05
        {
            c2.cancel();
        }
    });
    let opts = RunOptions { parallel: 2, on_conflict: OnConflict::Skip, staging_parent: out.clone() };
    let results = batch::run(&tools, jobs, opts, cancel, sink).await;
    assert!(results.iter().any(|(_, o)| matches!(o, Outcome::Cancelled)));
    // Whatever finished is complete; nothing else, and no staging folder, remains.
    let leftovers: Vec<PathBuf> = walk(&out);
    for f in &leftovers {
        assert!(
            results.iter().any(|(_, o)| matches!(o, Outcome::Done { path, .. } if path == f)),
            "leftover {}",
            f.display()
        );
    }
    assert!(
        std::fs::read_dir(&out)
            .map(|rd| rd.flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".tunedrop")))
            .unwrap_or(true)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn long_paths_and_accented_names_work() {
    let d = tmp();
    let mut deep = d.path().to_path_buf();
    for i in 0..6 {
        deep.push(format!("Ünïcödé földer {i} {}", "x".repeat(40)));
    }
    std::fs::create_dir_all(&deep).unwrap();
    let src = deep.join("Ŝöñg – 日本語.flac");
    tone(
        &src,
        44_100,
        1.0,
        2,
        &["-c:a", "flac", "-metadata", &format!("title={}", "Ĺöñg tîtlé ".repeat(20)), "-metadata", "artist=Ærtist"],
    );
    assert!(src.to_string_lossy().len() > 260);
    let out = deep.join("out");
    let (_, p) = convert_one(&src, "mp3-320", &out).await;
    assert!(p.to_string_lossy().len() > 260);
    assert!(p.exists());
    let name = p.file_name().unwrap().to_string_lossy();
    assert!(name.chars().count() <= 80 + 4);
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// Delivery into iTunes's watched folder: flat names, prepared next to (not
/// inside) the folder, and nothing but finished files ever appears in it.
#[tokio::test(flavor = "multi_thread")]
async fn itunes_delivery_is_flat_and_complete() {
    use tunedrop_core::itunes;
    let d = tmp();
    let media = d.path().join("iTunes Media");
    let auto = media.join("Automatically Add to iTunes");
    std::fs::create_dir_all(auto.join(itunes::NOT_ADDED)).unwrap();
    let album = d.path().join("Album");
    std::fs::create_dir(&album).unwrap();
    for (i, title) in ["One", "Two"].iter().enumerate() {
        tone(
            &album.join(format!("{i}.flac")),
            44_100,
            1.0,
            2,
            &[
                "-c:a",
                "flac",
                "-metadata",
                &format!("title={title}"),
                "-metadata",
                "artist=A",
                "-metadata",
                "album=B",
                "-metadata",
                &format!("track={}", i + 1),
            ],
        );
    }
    let tools = tools();
    let cancel = CancellationToken::new();
    let report = batch::probe_all(&tools, std::slice::from_ref(&album), 2, &cancel).await;
    let jobs = batch::plan(report.probed, &target("mp3-best"), &auto, batch::Layout::Flat);
    // Watch the folder while converting: only complete .mp3 files may ever show up.
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (seen2, auto2) = (seen.clone(), auto.clone());
    let watcher = tokio::spawn(async move {
        for _ in 0..200 {
            if let Ok(rd) = std::fs::read_dir(&auto2) {
                for e in rd.flatten() {
                    seen2.lock().unwrap().push(e.file_name().to_string_lossy().into_owned());
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    let since = std::time::SystemTime::now();
    let opts = RunOptions { parallel: 2, on_conflict: OnConflict::Skip, staging_parent: media.clone() };
    let results = batch::run(&tools, jobs, opts, cancel, Arc::new(|_: Event| {})).await;
    watcher.await.unwrap();
    let delivered: Vec<PathBuf> = results
        .iter()
        .map(|(_, o)| match o {
            Outcome::Done { path, .. } => path.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    let names: Vec<String> = delivered.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["A - B - 01 One.mp3", "A - B - 02 Two.mp3"]);
    assert!(delivered.iter().all(|p| p.parent() == Some(auto.as_path())));
    for name in seen.lock().unwrap().iter() {
        assert!(name == itunes::NOT_ADDED || names.contains(name), "unexpected file in iTunes folder: {name}");
    }
    // No staging folder left next to it.
    assert!(
        std::fs::read_dir(&media).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".tunedrop"))
    );

    // Simulate iTunes: takes the first, rejects the second.
    std::fs::remove_file(&delivered[0]).unwrap();
    std::fs::rename(&delivered[1], auto.join(itunes::NOT_ADDED).join(&names[1])).unwrap();
    let s = itunes::status(&auto, &delivered, since);
    assert_eq!(s.added, vec![delivered[0].clone()]);
    assert_eq!(s.not_added, vec![delivered[1].clone()]);
}

/// Details chosen on the review screen (tags and a downloaded cover) are what
/// gets written, while the source file stays untouched.
#[tokio::test(flavor = "multi_thread")]
async fn reviewed_tags_and_cover_are_written() {
    use tunedrop_core::metadata;
    let d = tmp();
    let src = d.path().join("t.flac");
    tone(&src, 44_100, 1.0, 2, &["-c:a", "flac", "-metadata", "title=Track 1"]);
    let before = std::fs::read(&src).unwrap();
    let png = d.path().join("c.png");
    gen_cover(&png, 1400);
    let tools = tools();
    let cancel = CancellationToken::new();
    let mut report = batch::probe_all(&tools, std::slice::from_ref(&src), 1, &cancel).await;
    // As if the user pressed "Accept all missing" for a MusicBrainz match.
    let suggested = tunedrop_core::tags::TagSet {
        title: Some("Part I".into()),
        album: Some("Live".into()),
        album_artist: Some("Keith Jarrett".into()),
        artist: Some("Keith Jarrett".into()),
        track: Some(1),
        track_total: Some(2),
        year: Some(1975),
        ..Default::default()
    };
    let chosen = metadata::accept_missing(&report.probed[0].tags, &suggested);
    report.probed[0].tags = metadata::finalize(&report.probed[0].tags, &chosen);
    let out = d.path().join("out");
    let mut jobs = batch::plan(report.probed, &target("mp3-320"), &out, batch::Layout::Library);
    jobs[0].cover = Some(Arc::new(std::fs::read(&png).unwrap()));
    let opts = RunOptions { parallel: 1, on_conflict: OnConflict::Skip, staging_parent: out.clone() };
    let results = batch::run(&tools, jobs, opts, cancel, Arc::new(|_: Event| {})).await;
    let Outcome::Done { path, .. } = &results[0].1 else { panic!("{:?}", results[0].1) };
    assert_eq!(path, &out.join("Keith Jarrett/Live/01 Track 1.mp3"), "existing title kept");
    let c = Checked::of(path);
    assert_eq!(c.tag("title").as_deref(), Some("Track 1"));
    assert_eq!(c.tag("album").as_deref(), Some("Live"));
    assert_eq!(c.tag("track").as_deref(), Some("1/2"));
    assert_eq!(c.tag("date").as_deref(), Some("1975"));
    assert_eq!(c.cover(), Some((1000, 1000)));
    assert_eq!(std::fs::read(&src).unwrap(), before);
}

/// Raw 16-bit PCM of a whole file (decoded by FFmpeg, gapless info honoured).
fn pcm(path: &std::path::Path) -> Vec<u8> {
    let t = fixture_tools();
    let out = std::process::Command::new(&t.ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a", "-f", "s16le", "-ac", "2", "-"])
        .output()
        .unwrap();
    assert!(out.status.success());
    out.stdout
}

async fn split_album(spec: &str) -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    use tunedrop_core::{cue, split};
    let d = tmp();
    let album = d.path().join("Live 1975");
    std::fs::create_dir(&album).unwrap();
    // A continuous recording: a sweep never repeats, so any gap or overlap shows.
    let src = album.join("Live 1975.flac");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "aevalsrc=0.4*sin(2*PI*(200+40*t)*t)|0.4*sin(2*PI*(300+30*t)*t):s=44100:d=30",
        "-c:a",
        "flac",
        "-sample_fmt",
        "s16",
        src.to_str().unwrap(),
    ]);
    std::fs::write(
        album.join("Live 1975.cue"),
        "PERFORMER \"Band\"\nTITLE \"Live 1975\"\nFILE \"Live 1975.wav\" WAVE\n\
         TRACK 01 AUDIO\nTITLE \"One\"\nINDEX 01 00:00:00\n\
         TRACK 02 AUDIO\nTITLE \"Two\"\nINDEX 00 00:09:70\nINDEX 01 00:10:13\n\
         TRACK 03 AUDIO\nTITLE \"Three\"\nINDEX 01 00:20:40\n",
    )
    .unwrap();
    let tools = tools();
    let cancel = CancellationToken::new();
    let report = batch::probe_all(&tools, std::slice::from_ref(&src), 1, &cancel).await;
    let probed = report.probed.into_iter().next().unwrap();
    let (_, sheet) = cue::find_for(&src).expect("cue found");
    let file = sheet.file_for(&src, None).unwrap();
    let total = (probed.audio.duration_secs * probed.audio.sample_rate as f64).round() as u64;
    let plan = split::from_cue(&sheet, file, probed.audio.sample_rate, total).expect("valid split");
    let items: Vec<batch::PlanItem> = plan
        .cuts()
        .into_iter()
        .enumerate()
        .map(|(i, cut)| batch::PlanItem { tags: plan.tags(i, &probed.tags), source: probed.clone(), cut: Some(cut) })
        .collect();
    let out = d.path().join("out");
    let jobs = batch::plan_items(items, &target(spec), &out, batch::Layout::Library);
    let opts = RunOptions { parallel: 3, on_conflict: OnConflict::Skip, staging_parent: out.clone() };
    let results = batch::run(&tools, jobs, opts, cancel, Arc::new(|_: Event| {})).await;
    let paths = results
        .into_iter()
        .map(|(_, o)| match o {
            Outcome::Done { path, .. } => path,
            other => panic!("{other:?}"),
        })
        .collect();
    (d, src, paths)
}

#[tokio::test(flavor = "multi_thread")]
async fn cue_split_is_sample_exact_for_lossless() {
    let (_d, src, parts) = split_album("flac").await;
    let names: Vec<String> = parts.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["01 One.flac", "02 Two.flac", "03 Three.flac"]);
    let c = Checked::of(&parts[1]);
    assert_eq!(c.tag("album").as_deref(), Some("Live 1975"));
    assert_eq!(c.tag("artist").as_deref(), Some("Band"));
    // Song 2 starts at INDEX 01 = 10 s + 13 frames; its pregap stays with song 1.
    let first = pcm(&parts[0]);
    assert_eq!(first.len(), (10 * 44_100 + 13 * 588) * 4);
    // Joined back together, the songs are exactly the original recording.
    let joined: Vec<u8> = parts.iter().flat_map(|p| pcm(p)).collect();
    assert_eq!(joined.len(), pcm(&src).len());
    assert!(joined == pcm(&src), "split must be bit-exact");
}

#[tokio::test(flavor = "multi_thread")]
async fn cue_split_to_mp3_keeps_exact_length_for_gapless_playback() {
    let (_d, src, parts) = split_album("mp3-320").await;
    // The LAME header records encoder delay and padding; decoders that honour
    // it (iTunes, FFmpeg) get exactly the original number of samples back.
    let lens: Vec<usize> = parts.iter().map(|p| pcm(p).len() / 4).collect();
    assert_eq!(lens[0], 10 * 44_100 + 13 * 588);
    assert_eq!(lens.iter().sum::<usize>(), pcm(&src).len() / 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn aac_split_has_exact_length_and_itunes_gapless_tag() {
    let (_d, src, parts) = split_album("aac-256").await;
    // What players use: the edit list and iTunSMPB must describe exactly the
    // original samples. (Older FFmpeg builds ignore the edit list when
    // decoding, so decoded lengths aren't compared here.)
    let mut total = 0u64;
    for p in &parts {
        let g = tunedrop_core::gapless::read(p).expect("edit list");
        assert_eq!(g.priming, 1024);
        let smpb = Checked::of(p).tag("iTunSMPB").expect("iTunSMPB written");
        assert!(smpb.contains(&format!("{:016X}", g.samples)), "{smpb}");
        total += g.samples;
    }
    assert_eq!(total as usize, pcm(&src).len() / 4);
    assert_eq!(tunedrop_core::gapless::read(&parts[0]).unwrap().samples, 10 * 44_100 + 13 * 588);
}

/// Level (dBFS RMS) of a file after an audio filter, measured with the full FFmpeg.
fn rms_db(path: &std::path::Path, filter: &str) -> f64 {
    let t = fixture_tools();
    let af = format!("{filter}astats=measure_perchannel=none:measure_overall=RMS_level");
    let out = std::process::Command::new(&t.ffmpeg)
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args(["-af", &af, "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    let line = log.lines().find(|l| l.contains("RMS level dB:")).expect("astats output");
    let v = line.split("RMS level dB:").nth(1).unwrap().trim();
    if v == "-inf" { f64::NEG_INFINITY } else { v.parse().unwrap() }
}

/// DSD carries strong noise above the audio band (noise shaping). The
/// conversion must filter it out rather than pass it to amplifiers.
#[tokio::test(flavor = "multi_thread")]
async fn dsd_ultrasonic_noise_is_filtered() {
    let d = tmp();
    let src = d.path().join("n.dsf");
    write_dsf(&src, 3.0, 2, 0.5);
    let (_, p) = convert_one(&src, "flac", &d.path().join("o")).await;
    let signal = rms_db(&p, "");
    let ultrasonic = rms_db(&p, "highpass=f=36000:poles=2,highpass=f=36000:poles=2,");
    eprintln!("signal {signal:.1} dBFS, above 36 kHz {ultrasonic:.1} dBFS");
    assert!(signal > -12.0, "the 1 kHz tone survives: {signal}");
    assert!(ultrasonic < signal - 60.0, "ultrasonic noise removed: {ultrasonic} vs {signal}");
}

/// Untagged files named "Artist - Title" / "03 - Title": the artist and the
/// track number must not end up inside the song title.
#[tokio::test(flavor = "multi_thread")]
async fn untagged_files_named_artist_title_are_tagged_properly() {
    let d = tmp();
    let album = d.path().join("Some Album");
    std::fs::create_dir(&album).unwrap();
    for name in ["Miles Davis - So What", "03 - Blue in Green", "04. Miles Davis - All Blues"] {
        tone(&album.join(format!("{name}.flac")), 44_100, 1.0, 2, &["-c:a", "flac"]);
    }
    let out = d.path().join("out");
    let results = convert(std::slice::from_ref(&album), &target("mp3-best"), &out, OnConflict::Skip).await;
    let mut got = Vec::new();
    for (_, o) in &results {
        let Outcome::Done { path, .. } = o else { panic!("{o:?}") };
        let c = Checked::of(path);
        got.push((
            c.tag("title").unwrap_or_default(),
            c.tag("artist").unwrap_or_default(),
            c.tag("track").unwrap_or_default(),
        ));
    }
    got.sort();
    assert_eq!(
        got,
        vec![
            ("All Blues".to_string(), "Miles Davis".to_string(), "4".to_string()),
            ("Blue in Green".to_string(), String::new(), "3".to_string()),
            ("So What".to_string(), "Miles Davis".to_string(), String::new()),
        ]
    );
}

/// iTunes takes songs out of its folder, so only the history can tell that
/// they were added before.
#[tokio::test(flavor = "multi_thread")]
async fn songs_added_to_itunes_before_are_recognised() {
    use tunedrop_core::history::History;
    let d = tmp();
    let tags = ["-c:a", "flac", "-metadata", "title=One", "-metadata", "artist=A", "-metadata", "album=B"];
    let src = d.path().join("one.flac");
    tone(&src, 44_100, 2.0, 2, &tags);
    let untagged = d.path().join("x1.flac");
    tone(&untagged, 44_100, 2.0, 2, &["-c:a", "flac"]);
    let out = d.path().join("auto");
    std::fs::create_dir(&out).unwrap();
    let tools = tools();
    let cancel = CancellationToken::new();
    let plan = async |inputs: &[PathBuf]| {
        let report = batch::probe_all(&tools, inputs, 2, &cancel).await;
        batch::plan(report.probed, &target("mp3-best"), &out, batch::Layout::Flat)
    };
    let mut history = History::default();
    let mut jobs = plan(&[src.clone(), untagged.clone()]).await;
    history.mark(&mut jobs);
    assert!(jobs.iter().all(|j| !j.already_added));
    // The untagged file gets its details on the review screen.
    for j in jobs.iter_mut() {
        j.tags.artist = Some("A".into());
        j.tags.album = Some("B".into());
        history.add(j);
    }

    let mut again = plan(&[src.clone(), untagged]).await;
    history.mark(&mut again);
    assert!(again.iter().all(|j| j.already_added), "also the file that is still untagged");

    // Another rip of the same song counts; a much longer (live) version doesn't.
    let (rip, live) = (d.path().join("rip.flac"), d.path().join("rip-live.flac"));
    tone(&rip, 48_000, 2.5, 2, &tags);
    tone(&live, 44_100, 9.0, 2, &tags);
    let mut other = plan(&[rip, live]).await;
    history.mark(&mut other);
    let marks: Vec<bool> = other.iter().map(|j| j.already_added).collect();
    let live_first = other[0].source.path.ends_with("rip-live.flac");
    assert_eq!(marks, if live_first { [false, true] } else { [true, false] });

    let run = async |jobs: Vec<batch::Job>, on_conflict| {
        let opts = RunOptions { parallel: 2, on_conflict, staging_parent: d.path().to_path_buf() };
        batch::run(&tools, jobs, opts, cancel.clone(), Arc::new(|_: Event| {})).await
    };
    let skipped = run(again.clone(), OnConflict::Skip).await;
    assert!(skipped.iter().all(|(_, o)| matches!(o, Outcome::Skipped { .. })), "{skipped:?}");
    let added = run(again, OnConflict::KeepBoth).await;
    assert!(added.iter().all(|(_, o)| matches!(o, Outcome::Done { .. })), "{added:?}");
}

/// An AAC or MP3 album in one file is cut without re-encoding.
#[tokio::test(flavor = "multi_thread")]
async fn compressed_albums_are_split_without_converting() {
    use tunedrop_core::{cue, split};
    for (ext, codec) in [("m4a", "aac"), ("mp3", "libmp3lame")] {
        let d = tmp();
        let src = d.path().join(format!("Tapes.{ext}"));
        tone(&src, 44_100, 30.0, 2, &["-c:a", codec, "-b:a", "128k", "-metadata", "artist=Band"]);
        let songs = [(0.0, "One".to_owned()), (10.2, "Two".to_owned()), (20.0, "Three".to_owned())];
        std::fs::write(d.path().join("Tapes.cue"), cue::from_chapters(&format!("Tapes.{ext}"), &songs)).unwrap();
        let tools = tools();
        let cancel = CancellationToken::new();
        let probed = batch::probe_all(&tools, std::slice::from_ref(&src), 1, &cancel).await.probed.remove(0);
        let (_, sheet) = cue::find_for(&src).unwrap();
        let total = (probed.audio.duration_secs * 44_100.0) as u64;
        let plan = split::from_cue(&sheet, sheet.file_for(&src, None).unwrap(), 44_100, total).unwrap();
        assert_eq!(plan.source, split::SplitSource::Chapters);
        let items = (plan.cuts().into_iter().enumerate())
            .map(|(i, c)| batch::PlanItem { tags: plan.tags(i, &probed.tags), source: probed.clone(), cut: Some(c) })
            .collect();
        let out = d.path().join("out");
        let jobs = batch::plan_items(items, &target("mp3-best"), &out, batch::Layout::Library);
        let opts = RunOptions { parallel: 3, on_conflict: OnConflict::Skip, staging_parent: out.clone() };
        let results = batch::run(&tools, jobs, opts, cancel, Arc::new(|_: Event| {})).await;
        let original = packets(&src);
        for ((_, o), want) in results.iter().zip([10.2, 9.8, 10.0]) {
            let Outcome::Done { path, .. } = o else { panic!("{ext}: {o:?}") };
            assert_eq!(path.extension().unwrap(), ext);
            let c = Checked::of(path);
            assert!((c.duration() - want).abs() < 0.1, "{ext}: {} instead of {want}", c.duration());
            assert_eq!(c.tag("artist").as_deref(), Some("Band"));
            let part = packets(path);
            let same = part.iter().filter(|p| original.contains(*p)).count();
            assert!(same + 2 >= part.len(), "{ext}: {same} of {} packets are the original's", part.len());
        }
    }
}

/// Checksums of the audio packets in a file.
fn packets(path: &std::path::Path) -> Vec<String> {
    let t = fixture_tools();
    let mut cmd = t.ffprobe_cmd().into_std();
    cmd.args(["-v", "error", "-select_streams", "a:0", "-show_packets", "-show_data_hash", "md5"]);
    let out = cmd.args(["-show_entries", "packet=data_hash", "-of", "csv=p=0"]).arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim_end_matches(',').to_owned()).collect()
}

/// Listening uses only the start of YouTube's (fragmented) audio file.
#[tokio::test(flavor = "multi_thread")]
async fn a_clip_plays_from_the_start_of_a_cut_off_stream() {
    let d = tmp();
    let full = d.path().join("full.m4a");
    let args = ["-c:a", "aac", "-b:a", "128k", "-movflags", "+frag_keyframe+empty_moov+default_base_moof"];
    tone(&full, 44_100, 120.0, 2, &[&args[..], &["-frag_duration", "5000000", "-f", "mp4"]].concat());
    let bytes = std::fs::read(&full).unwrap();
    let start = d.path().join("start");
    std::fs::write(&start, &bytes[..bytes.len() / 2]).unwrap();
    let mp3 = tunedrop_core::split::clip(&tools(), &start, 10.0, 30.0, &CancellationToken::new()).await.unwrap();
    let out = d.path().join("clip.mp3");
    std::fs::write(&out, mp3).unwrap();
    assert!((Checked::of(&out).duration() - 30.0).abs() < 0.5);
}

/// A whole download with a stand-in for yt-dlp: a full-album video arrives
/// with a cue sheet, so it is split when added now or later.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_full_album_video_downloads_with_its_songs() {
    use std::os::unix::fs::PermissionsExt;
    use tunedrop_core::{cue, youtube as yt};
    let d = tmp();
    let audio = d.path().join("audio.m4a");
    tone(&audio, 44_100, 5.0, 2, &["-c:a", "aac"]);
    let info = r#"{"id":"v1","title":"Obscure Band - Tapes (Full Album) 1974","channel":"vinylrips","duration":1200,
        "chapters":[{"start_time":0,"title":"1. One"},{"start_time":600,"title":"2. Two"}]}"#;
    std::fs::write(d.path().join("info"), info).unwrap();
    let script = d.path().join("yt-dlp");
    let p = d.path().display();
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nwhile [ \"$1\" != -o ]; do shift; done\ndir=$(dirname \"$2\")\n\
             cp '{p}/audio.m4a' \"$dir/v1.m4a\"\ncp '{p}/info' \"$dir/v1.info.json\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ytools = yt::YtTools { yt_dlp: script, deno: PathBuf::from("deno") };
    let json = r#"{"_type":"video","id":"v1","title":"Obscure Band - Tapes (Full Album) 1974","duration":1200}"#;
    let found = yt::parse_found(json, false).unwrap();
    let dir = d.path().join("out");
    let choice = yt::Choice::Aac;
    let req = yt::Request { entry: &found.entries[0], found: &found, choice, index: None, total: None, dir: &dir };
    let (file, _) = yt::download(&ytools, &tools(), &req, &CancellationToken::new(), |_| {}).await.unwrap();
    assert_eq!(Checked::of(&file).tag("album").as_deref(), Some("Tapes 1974"));
    let (_, sheet) = cue::find_for(&file).expect("cue sheet next to the download");
    let titles: Vec<_> = sheet.files[0].tracks.iter().map(|t| t.title.clone().unwrap()).collect();
    assert_eq!(titles, ["One", "Two"]);
    assert_eq!(sheet.files[0].tracks[1].index1, 600 * 75);
}
