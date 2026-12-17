//! End-to-end integration test proving opaque-filename multi-format audio semantic
//! search ("distorted bass" finding opaque .wav & .aiff bass files with zero tags!),
//! MIDI parsing, Design palette extraction, and Flate PDF text search through Broker.

use broker::{Broker, SearchParams};
use flate2::{write::ZlibEncoder, Compression};
use std::f32::consts::TAU;
use std::fs;
use std::io::Write;
use std::path::Path;
use tempfile::tempdir;

fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) {
    let bytes = query::encode_mono_to_wav_bytes(samples, sample_rate);
    fs::write(path, bytes).unwrap();
}

fn riff_chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn write_wav_with_info_tags(
    path: &Path,
    samples: &[f32],
    sample_rate: u32,
    tags: &[(&[u8; 4], &str)],
) {
    let base = query::encode_mono_to_wav_bytes(samples, sample_rate);
    let mut info = Vec::new();
    info.extend_from_slice(b"INFO");
    for (id, text) in tags {
        let mut payload = text.as_bytes().to_vec();
        payload.push(0);
        info.extend_from_slice(&riff_chunk(*id, &payload));
    }
    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(&base[12..36]); // fmt chunk
    body.extend_from_slice(&riff_chunk(b"LIST", &info));
    body.extend_from_slice(&base[36..]); // data chunk + samples
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    fs::write(path, out).unwrap();
}

/// Build a valid big-endian 16-bit mono AIFF file so Symphonia decodes it end-to-end.
fn write_aiff(path: &Path, samples: &[f32], sample_rate: u32) {
    let n_frames = samples.len() as u32;
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        pcm.extend_from_slice(&q.to_be_bytes());
    }
    // 80-bit IEEE 754 extended float for 44100 Hz: 0x400E, 0xAC44000000000000
    assert_eq!(sample_rate, 44100);
    let sr_ext: [u8; 10] = [0x40, 0x0E, 0xAC, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

    let mut comm = Vec::new();
    comm.extend_from_slice(b"COMM");
    comm.extend_from_slice(&18u32.to_be_bytes());
    comm.extend_from_slice(&1u16.to_be_bytes()); // mono
    comm.extend_from_slice(&n_frames.to_be_bytes());
    comm.extend_from_slice(&16u16.to_be_bytes()); // 16-bit
    comm.extend_from_slice(&sr_ext);

    let ssnd_size = 8 + pcm.len() as u32;
    let mut ssnd = Vec::new();
    ssnd.extend_from_slice(b"SSND");
    ssnd.extend_from_slice(&ssnd_size.to_be_bytes());
    ssnd.extend_from_slice(&0u32.to_be_bytes()); // offset
    ssnd.extend_from_slice(&0u32.to_be_bytes()); // block size
    ssnd.extend_from_slice(&pcm);
    if ssnd.len() % 2 == 1 {
        ssnd.push(0);
    }

    let form_size = 4 + comm.len() as u32 + ssnd.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&form_size.to_be_bytes());
    out.extend_from_slice(b"AIFF");
    out.extend_from_slice(&comm);
    out.extend_from_slice(&ssnd);
    fs::write(path, out).unwrap();
}

fn synth_distorted_808(sr: u32, secs: f32) -> Vec<f32> {
    let n = (sr as f32 * secs) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let env = (t / 0.004).min(1.0) * (-t * 1.1).exp();
            let raw = (TAU * 55.0 * t).sin() + 0.45 * (TAU * 110.0 * t).sin();
            let sat = (raw * 9.0).tanh();
            let fuzz = ((TAU * 165.0 * t).sin() * 4.0).tanh() * 0.25;
            (sat * 0.85 + fuzz) * env
        })
        .collect()
}

fn synth_distorted_reese(sr: u32, secs: f32) -> Vec<f32> {
    let n = (sr as f32 * secs) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let saw1 = 2.0 * ((55.0 * t) % 1.0) - 1.0;
            let saw2 = 2.0 * ((56.3 * t) % 1.0) - 1.0;
            let env = (t / 0.015).min(1.0) * (1.0 - t / secs).max(0.0).powf(0.25);
            ((saw1 + saw2) * 5.0).tanh() * env * 0.9
        })
        .collect()
}

fn synth_clean_sub(sr: u32, secs: f32) -> Vec<f32> {
    let n = (sr as f32 * secs) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let env = (t / 0.03).min(1.0) * ((secs - t) / 0.05).clamp(0.0, 1.0);
            (TAU * 50.0 * t).sin() * env * 0.6
        })
        .collect()
}

fn synth_bright_hihat(sr: u32, secs: f32) -> Vec<f32> {
    let n = (sr as f32 * secs) as usize;
    let mut state: u32 = 0x1234_5678;
    let mut prev = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let white = ((state >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
            let hp = white - prev; // simple 1st-order high-pass
            prev = white;
            let env = (t / 0.002).min(1.0) * (-t * 28.0).exp();
            (hp * 0.6 * env).clamp(-1.0, 1.0)
        })
        .collect()
}

fn write_midi_140_f_minor(path: &Path) {
    let mut track = Vec::new();
    // Track name: "Aggressive Subline"
    let name = b"Aggressive Subline";
    track.extend_from_slice(&[0x00, 0xFF, 0x03, name.len() as u8]);
    track.extend_from_slice(name);
    // Tempo 140 BPM => 428571 us/qn = 0x068A1B
    track.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, 0x06, 0x8A, 0x1B]);
    // Key signature F minor: sf = -4 (0xFC), mi = 1
    track.extend_from_slice(&[0x00, 0xFF, 0x59, 0x02, 0xFC, 0x01]);
    // Note on/off
    track.extend_from_slice(&[0x00, 0x90, 41, 110, 0x83, 0x60, 0x80, 41, 0]);
    track.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);

    let mut smf = Vec::new();
    smf.extend_from_slice(b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x01\xE0");
    smf.extend_from_slice(b"MTrk");
    smf.extend_from_slice(&(track.len() as u32).to_be_bytes());
    smf.extend_from_slice(&track);
    fs::write(path, smf).unwrap();
}

fn write_blue_png(path: &Path) {
    let img = image::RgbaImage::from_fn(32, 32, |_, _| image::Rgba([30, 110, 235, 255]));
    img.save(path).unwrap();
}

fn write_flate_pdf(path: &Path, text: &str) {
    let content = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(content.as_bytes()).unwrap();
    let compressed = enc.finish().unwrap();

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    pdf.extend_from_slice(b"1 0 obj << /Type /Page >> endobj\n");
    pdf.extend_from_slice(
        format!(
            "2 0 obj << /Filter /FlateDecode /Length {} >>\nstream\n",
            compressed.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&compressed);
    pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    fs::write(path, pdf).unwrap();
}

#[test]
fn opaque_filename_semantic_audio_midi_design_pdf_e2e() {
    let dir = tempdir().unwrap();
    let sr = 44100;

    // Deliberately OPAQUE filenames — ZERO clues about sound character, color, or PDF content!
    write_wav(&dir.path().join("x01.wav"), &synth_distorted_808(sr, 1.8), sr);
    write_aiff(&dir.path().join("x02.aiff"), &synth_distorted_reese(sr, 2.0), sr);
    write_wav(&dir.path().join("x03.wav"), &synth_clean_sub(sr, 1.8), sr);
    write_wav(&dir.path().join("x04.wav"), &synth_bright_hihat(sr, 0.35), sr);
    write_midi_140_f_minor(&dir.path().join("x05.mid"));
    write_blue_png(&dir.path().join("x06.png"));
    write_flate_pdf(
        &dir.path().join("x07.pdf"),
        "North production brief midnight sequence",
    );

    let broker = Broker::open_in_memory().unwrap();
    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, dir.path()) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    broker
        .catalog()
        .enroll_root(
            "r1",
            "Studio",
            dir.path().to_string_lossy().as_bytes(),
            &token,
            true,
        )
        .unwrap();
    let summary = broker.scan_root("r1").unwrap();
    assert!(
        summary.audio_analyzed >= 5,
        "expected WAV + AIFF + MIDI all analyzed, got {}",
        summary.audio_analyzed
    );
    assert_eq!(summary.docs_indexed, 1);

    let grant = broker.desktop_grant().unwrap();

    // 1. "distorted bass" MUST find opaque x01.wav & x02.aiff at the top!
    let res = broker
        .search(
            &grant,
            &SearchParams {
                q: "distorted bass".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    let top_names: Vec<&str> = res.items.iter().take(2).map(|i| i.display_name.as_str()).collect();
    assert!(
        top_names.contains(&"x01.wav") && top_names.contains(&"x02.aiff"),
        "expected distorted 808 (x01.wav) and distorted Reese (x02.aiff) in top-2 for 'distorted bass', got {:?}",
        res.items
            .iter()
            .map(|i| (&i.display_name, &i.why))
            .collect::<Vec<_>>()
    );
    assert!(
        res.items[0].why.iter().any(|w| w.contains("acoustic:")),
        "expected acoustic match explanation in why, got {:?}",
        res.items[0].why
    );
    assert!(
        res.items[0]
            .audio
            .as_ref()
            .map(|a| !a.acoustic_tags.is_empty())
            .unwrap_or(false),
        "expected populated acoustic_tags on AudioMetaDto"
    );

    // 2. "clean sub bass" MUST rank opaque x03.wav #1!
    let clean = broker
        .search(
            &grant,
            &SearchParams {
                q: "clean sub bass".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        clean.items.first().map(|i| i.display_name.as_str()),
        Some("x03.wav"),
        "expected clean sub x03.wav #1, got {:?}",
        clean.items.iter().map(|i| &i.display_name).collect::<Vec<_>>()
    );

    // 3. "bright crisp hi hat" MUST rank opaque x04.wav #1!
    let hat = broker
        .search(
            &grant,
            &SearchParams {
                q: "bright crisp hi hat".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        hat.items.first().map(|i| i.display_name.as_str()),
        Some("x04.wav")
    );

    // 4. MIDI track name search finds x05.mid with 140 BPM & F minor metadata!
    let midi_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "Aggressive Subline".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        midi_res.items.first().map(|i| i.display_name.as_str()),
        Some("x05.mid")
    );
    let midi_key = midi_res.items[0]
        .metadata
        .get("musical_key")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        midi_key == "F minor" || midi_key == "F:min",
        "expected F minor / F:min, got {midi_key:?}"
    );

    // 5. Image dominant color search finds opaque x06.png!
    let blue = broker
        .search(
            &grant,
            &SearchParams {
                q: "blue".into(),
                kind: Some("design".into()),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        blue.items.first().map(|i| i.display_name.as_str()),
        Some("x06.png")
    );

    // 6. PDF FlateDecode text search finds opaque x07.pdf with excerpt!
    let pdf = broker
        .search(
            &grant,
            &SearchParams {
                q: "midnight sequence".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        pdf.items.first().map(|i| i.display_name.as_str()),
        Some("x07.pdf")
    );
    assert!(
        pdf.items[0]
            .matched_excerpt
            .as_deref()
            .unwrap_or("")
            .contains("midnight sequence")
    );

    // 7. allow_excerpts = false suppresses matched_excerpt on PDF matches.
    let mut no_excerpt_grant = grant.clone();
    no_excerpt_grant.allow_excerpts = false;
    let redacted = broker
        .search(
            &no_excerpt_grant,
            &SearchParams {
                q: "midnight sequence".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        redacted.items.first().map(|i| i.display_name.as_str()),
        Some("x07.pdf")
    );
    assert!(redacted.items.iter().all(|i| i.matched_excerpt.is_none()));

    // 8. Structured key:Fm search finds the F minor MIDI file.
    for key_query in ["key:Fm", "key:F:min", "key:F minor"] {
        let key_res = broker
            .search(
                &grant,
                &SearchParams {
                    q: key_query.into(),
                    limit: 20,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            key_res
                .items
                .iter()
                .any(|i| i.display_name == "x05.mid"),
            "expected {key_query:?} to find F minor x05.mid, got {:?}",
            key_res.items.iter().map(|i| &i.display_name).collect::<Vec<_>>()
        );
    }
}

#[test]
fn digest_cache_hit_republishes_lyrics_and_key_filter_matches_audio() {
    let dir = tempdir().unwrap();
    let sr = 44100;
    let samples = synth_clean_sub(sr, 0.4);
    let a = dir.path().join("copy_a.wav");
    write_wav_with_info_tags(
        &a,
        &samples,
        sr,
        &[
            (b"ILYR", "neon harbor serenade"),
            (b"IKEY", "Fm"),
            (b"INAM", "Night Drive"),
        ],
    );
    let b = dir.path().join("copy_b.wav");
    fs::copy(&a, &b).unwrap();
    write_midi_140_f_minor(&dir.path().join("x05.mid"));

    let broker = Broker::open_in_memory().unwrap();
    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, dir.path()) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    broker
        .catalog()
        .enroll_root(
            "r1",
            "Studio",
            dir.path().to_string_lossy().as_bytes(),
            &token,
            true,
        )
        .unwrap();
    broker.scan_root("r1").unwrap();
    let grant = broker.desktop_grant().unwrap();

    // Both byte-identical copies (same digest) must appear in lyric search.
    let lyric = broker
        .search(
            &grant,
            &SearchParams {
                q: "\"neon harbor serenade\"".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    let names: Vec<&str> = lyric.items.iter().map(|i| i.display_name.as_str()).collect();
    assert!(
        names.contains(&"copy_a.wav") && names.contains(&"copy_b.wav"),
        "both identical copies must appear in lyric search, got {names:?}"
    );

    // allow_excerpts = false -> no excerpts on lyric matches either.
    let mut restricted = grant.clone();
    restricted.allow_excerpts = false;
    let redacted = broker
        .search(
            &restricted,
            &SearchParams {
                q: "\"neon harbor serenade\"".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!redacted.items.is_empty());
    assert!(redacted.items.iter().all(|i| i.matched_excerpt.is_none()));

    // key:Fm / key:F:min / key:F minor match both the audio file and MIDI file.
    for key_query in ["key:Fm", "key:F:min", "key:F minor"] {
        let res = broker
            .search(
                &grant,
                &SearchParams {
                    q: key_query.into(),
                    limit: 20,
                    ..Default::default()
                },
            )
            .unwrap();
        let names: Vec<&str> = res.items.iter().map(|i| i.display_name.as_str()).collect();
        assert!(
            names.contains(&"copy_a.wav")
                && names.contains(&"copy_b.wav")
                && names.contains(&"x05.mid"),
            "expected {key_query:?} to find F minor audio + MIDI, got {names:?}"
        );
    }
    let param_res = broker
        .search(
            &grant,
            &SearchParams {
                q: String::new(),
                key: Some("F minor".into()),
                limit: 20,
                ..Default::default()
            },
        )
        .unwrap();
    let names: Vec<&str> = param_res
        .items
        .iter()
        .map(|i| i.display_name.as_str())
        .collect();
    assert!(names.contains(&"copy_a.wav") && names.contains(&"x05.mid"));
}

#[cfg(unix)]
#[test]
fn preview_rejects_symlink_escape_inside_enrolled_root() {
    let dir = tempdir().unwrap();
    write_blue_png(&dir.path().join("escape.png"));

    let broker = Broker::open_in_memory().unwrap();
    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, dir.path()) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    broker
        .catalog()
        .enroll_root(
            "r1",
            "Studio",
            dir.path().to_string_lossy().as_bytes(),
            &token,
            true,
        )
        .unwrap();
    broker.scan_root("r1").unwrap();
    let grant = broker.desktop_grant().unwrap();

    let res = broker
        .search(
            &grant,
            &SearchParams {
                q: "escape.png".into(),
                limit: 5,
                ..Default::default()
            },
        )
        .unwrap();
    let rev_id = res.items[0].revision_id.clone();
    assert!(broker.preview_file(&grant, &rev_id).is_ok());
    assert!(broker.preview_audio(&grant, &rev_id).is_ok());

    let path = dir.path().join("escape.png");
    fs::remove_file(&path).unwrap();
    let outside_dir = tempdir().unwrap();
    let outside_secret = outside_dir.path().join("secret.png");
    fs::write(&outside_secret, b"outside secret").unwrap();
    let target = if Path::new("/etc/hostname").exists() {
        Path::new("/etc/hostname").to_path_buf()
    } else {
        outside_secret
    };
    std::os::unix::fs::symlink(&target, &path).unwrap();

    assert!(matches!(
        broker.preview_audio(&grant, &rev_id),
        Err(broker::BrokerError::Unavailable)
    ));
    assert!(matches!(
        broker.preview_file(&grant, &rev_id),
        Err(broker::BrokerError::Unavailable)
    ));
}
