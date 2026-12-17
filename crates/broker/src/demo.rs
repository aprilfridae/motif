//! Deterministic on-disk "North" production workspace fixture generator.
//! Writes real synthesized playable WAVs, a real binary FL Studio `.flp` project,
//! a real glTF 2.0 3D scene with external texture references, documents, and a
//! second Archive root containing a byte-identical copy so every Milestone A
//! workflow (search, audition, timbre similarity, FLP/glTF links, moves, copies,
//! and offline drives) works against real files on disk!

use crate::{Broker, Result};
use catalog::{EdgeInput, SegmentInput};
use hound::{SampleFormat, WavSpec, WavWriter};
use reader_flp::builder::build_flp;
use rusqlite::params;
use serde_json::json;
use std::f32::consts::TAU;
use std::fs;
use std::path::Path;
use watch::OsVolumeProbe;

fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut w = WavWriter::create(path, spec).map_err(|e| crate::BrokerError::Invalid(e.to_string()))?;
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        w.write_sample((clamped * 32767.0) as i16)
            .map_err(|e| crate::BrokerError::Invalid(e.to_string()))?;
    }
    w.finalize()
        .map_err(|e| crate::BrokerError::Invalid(e.to_string()))?;
    Ok(())
}

fn synth_kick(sr: u32, base_hz: f32, dur_s: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_s) as usize;
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let freq = base_hz + 120.0 * (-t * 28.0).exp();
            phase += TAU * freq / sr as f32;
            let env = (-t * 9.5).exp();
            phase.sin() * env * 0.9
        })
        .collect()
}

fn synth_snare(sr: u32, tone_hz: f32, dur_s: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_s) as usize;
    let mut seed: u32 = 0x1234_5678;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((seed >> 8) as f32 / 8_388_608.0) - 1.0;
            let body = (TAU * tone_hz * t).sin() * (-t * 18.0).exp();
            let snap = noise * (-t * 14.0).exp();
            (body * 0.45 + snap * 0.55) * 0.85
        })
        .collect()
}

fn synth_hat(sr: u32, dur_s: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_s) as usize;
    let mut seed: u32 = 0x9E37_79B9;
    let mut prev = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((seed >> 8) as f32 / 8_388_608.0) - 1.0;
            let hp = noise - prev * 0.85;
            prev = noise;
            hp * (-t * 36.0).exp() * 0.65
        })
        .collect()
}

fn synth_chord_loop(sr: u32, freqs: &[f32], dur_s: f32, pulse_hz: f32) -> Vec<f32> {
    let n = (sr as f32 * dur_s) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let env = (1.0 - (-t * 12.0).exp())
                * (0.55 + 0.45 * (TAU * pulse_hz * t).sin().abs())
                * (1.0 - (t / dur_s).powi(4));
            let sum: f32 = freqs
                .iter()
                .enumerate()
                .map(|(k, &f)| {
                    let h1 = (TAU * f * t).sin();
                    let h2 = 0.25 * (TAU * f * 2.0 * t).sin();
                    (h1 + h2) / (1.0 + k as f32 * 0.15)
                })
                .sum();
            (sum / freqs.len() as f32) * env * 0.72
        })
        .collect()
}

/// Seeds a realistic on-disk "North" workspace across two enrolled roots:
/// - `studio` ("Studio SSD", online)
/// - `archive` ("Archive", online by default — can be toggled offline!)
pub fn seed_north_fixture(broker: &Broker, studio_dir: &Path, archive_dir: &Path) -> Result<()> {
    fs::create_dir_all(studio_dir.join("North/Audio"))?;
    fs::create_dir_all(studio_dir.join("North/Drums"))?;
    fs::create_dir_all(studio_dir.join("North/3D/textures"))?;
    fs::create_dir_all(studio_dir.join("North/Docs"))?;
    fs::create_dir_all(studio_dir.join("North/Delivery"))?;
    fs::create_dir_all(archive_dir.join("North/Backup"))?;

    // 1. Real playable WAVs (distinct timbres for audition + 90-d DSP similarity)
    write_wav(
        &studio_dir.join("North/Audio/Horizon mix.wav"),
        48000,
        &synth_chord_loop(48000, &[146.83, 174.61, 220.0, 293.66], 4.0, 1.53),
    )?;
    write_wav(
        &studio_dir.join("North/Audio/North • instrumental.wav"),
        44100,
        &synth_chord_loop(44100, &[146.83, 220.0, 261.63, 329.63], 3.2, 1.53),
    )?;
    write_wav(
        &studio_dir.join("North/Audio/Muted keys 04.wav"),
        48000,
        &synth_chord_loop(48000, &[293.66, 349.23, 440.0], 2.4, 1.50),
    )?;
    write_wav(
        &studio_dir.join("North/Audio/Felt piano loop.wav"),
        48000,
        &synth_chord_loop(48000, &[293.66, 349.23, 440.0, 523.25], 2.8, 1.43),
    )?;
    write_wav(
        &studio_dir.join("North/Audio/Morning pad.wav"),
        44100,
        &synth_chord_loop(44100, &[146.83, 220.0, 293.66, 440.0], 3.0, 0.73),
    )?;
    // Drum one-shots (< 2s!)
    write_wav(
        &studio_dir.join("North/Drums/Kick_017.wav"),
        48000,
        &synth_kick(48000, 54.0, 0.42),
    )?;
    write_wav(
        &studio_dir.join("North/Drums/Kick_punch_02.wav"),
        48000,
        &synth_kick(48000, 58.0, 0.38),
    )?;
    write_wav(
        &studio_dir.join("North/Drums/Snare_dry_04.wav"),
        48000,
        &synth_snare(48000, 195.0, 0.28),
    )?;
    let hat_bytes_path = studio_dir.join("North/Drums/Hat_crisp_02.wav");
    write_wav(&hat_bytes_path, 48000, &synth_hat(48000, 0.14))?;

    // Byte-identical copy on Archive drive (MUST stay a separate location without inheriting FLP backlink!)
    fs::copy(
        &hat_bytes_path,
        archive_dir.join("North/Backup/Hat_crisp_02_copy.wav"),
    )?;
    write_wav(
        &archive_dir.join("North/Backup/Horizon_vox_alt.wav"),
        44100,
        &synth_chord_loop(44100, &[220.0, 293.66, 349.23], 2.2, 1.53),
    )?;

    // 2. Real binary FL Studio 25.2.4 project referencing live samples + one missing sample
    let flp_bytes = build_flp(
        "25.2.4.100",
        92.0,
        "North mix",
        &[
            (1, "../Drums/Kick_017.wav"),
            (3, "../Drums/Hat_crisp_02.wav"),
            (7, "Muted keys 04.wav"),
            (9, "Missing_vox_take.wav"),
        ],
        true,
    );
    fs::write(studio_dir.join("North/Audio/North mix.flp"), flp_bytes)?;

    // 3. Real glTF 2.0 3D scene referencing textures & geometry
    let gltf_json = json!({
        "asset": { "version": "2.0", "generator": "Blender 4.5 LTS glTF 2.0 I/O" },
        "scene": 0,
        "scenes": [{ "name": "North Title", "nodes": [0, 1, 2] }],
        "nodes": [
            { "name": "Orbit • main mesh", "mesh": 0 },
            { "name": "Studio lights" },
            { "name": "Camera" }
        ],
        "meshes": [{
            "name": "OrbitKnot",
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "indices": 1,
                "material": 0,
                "mode": 4
            }]
        }],
        "materials": [
            { "name": "Brushed Alloy", "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 }, "metallicRoughnessTexture": { "index": 1 } } },
            { "name": "Studio Rim" }
        ],
        "textures": [
            { "source": 0 },
            { "source": 1 }
        ],
        "images": [
            { "uri": "textures/Alloy.png", "name": "Alloy" },
            { "uri": "textures/Roughness.png", "name": "Roughness" }
        ],
        "accessors": [
            { "componentType": 5126, "count": 14400, "type": "VEC3", "min": [-1.7, -1.7, -0.6], "max": [1.7, 1.7, 0.6] },
            { "componentType": 5125, "count": 129600, "type": "SCALAR" }
        ],
        "animations": [{ "name": "OrbitSlowSpin" }]
    });
    fs::write(
        studio_dir.join("North/3D/Orbit.gltf"),
        serde_json::to_vec_pretty(&gltf_json)?,
    )?;
    // Minimal 1x1 PNG texture files on disk so they resolve cleanly
    let tiny_png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0x60,
        0x60, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01, 0x27, 0x34, 0x27, 0x0A, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    fs::write(studio_dir.join("North/3D/textures/Alloy.png"), tiny_png)?;
    fs::write(studio_dir.join("North/3D/textures/Roughness.png"), tiny_png)?;
    fs::write(studio_dir.join("North/3D/Orbit_001.png"), tiny_png)?;

    // 4. Document + delivery placeholders so Library/Documents/Links mirror UI-0..UI-9
    fs::write(
        studio_dir.join("North/Docs/Production brief.md"),
        "# NORTH / 03 — Opening sequence\n\n\
         Hold the first wide shot until the ridge disappears into cloud. Let the piano enter before the title.\n\n\
         Delivery: 4K master (01:12) + 15s cut.\n\n\
         Review: Picture lock · Key D minor · 92 BPM.\n",
    )?;
    fs::write(
        studio_dir.join("North/Delivery/North edit.prproj"),
        b"MOTIF-FIXTURE-PRPROJ-NORTH-EDIT-V12",
    )?;

    // Enroll roots using real volume tokens
    let probe = OsVolumeProbe;
    let studio_tok = match watch::VolumeProbe::probe_volume(&probe, studio_dir) {
        watch::VolumeState::Online { volume_token } => volume_token,
        _ => "vol-studio".into(),
    };
    let archive_tok = match watch::VolumeProbe::probe_volume(&probe, archive_dir) {
        watch::VolumeState::Online { volume_token } => volume_token,
        _ => "vol-archive".into(),
    };

    let existing_roots = broker.all_root_ids()?;
    if !existing_roots.iter().any(|r| r == "studio") {
        broker.catalog().enroll_root(
            "studio",
            "Studio SSD",
            studio_dir.to_string_lossy().as_bytes(),
            &studio_tok,
            true,
        )?;
    }
    if !existing_roots.iter().any(|r| r == "archive") {
        broker.catalog().enroll_root(
            "archive",
            "Archive",
            archive_dir.to_string_lossy().as_bytes(),
            &archive_tok,
            true,
        )?;
    }

    // First scan captures source projects before two-phase export jobs!
    broker.scan_root("studio")?;
    broker.scan_root("archive")?;

    let rev_for = |rel: &str| -> Option<(String, String)> {
        broker
            .catalog()
            .conn()
            .query_row(
                "SELECT h.id, l.id FROM live_head h JOIN location l ON l.id = h.loc WHERE l.relpath = ?1",
                [rel.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    };

    // Two-phase verified export receipts: begin intent -> write output -> scan -> complete receipt!
    let final_export_job = rev_for("North/Delivery/North edit.prproj").and_then(|(edit_rev, _)| {
        broker
            .catalog()
            .begin_export_job(
                catalog::ExportSource::Project(&edit_rev),
                "studio",
                "North/Delivery/North • Final.mp4".as_bytes(),
            )
            .ok()
    });
    let orbit_export_job = rev_for("North/3D/Orbit.gltf").and_then(|(gltf_rev, _)| {
        broker
            .catalog()
            .begin_export_job(
                catalog::ExportSource::Project(&gltf_rev),
                "studio",
                "North/3D/Orbit_001.png".as_bytes(),
            )
            .ok()
    });
    fs::write(
        studio_dir.join("North/Delivery/North • Final.mp4"),
        b"MOTIF-FIXTURE-MP4-NORTH-FINAL-V12",
    )?;
    // Update Orbit_001.png with a new byte to simulate completed Blender render output
    let mut rendered_png = tiny_png.to_vec();
    rendered_png.extend_from_slice(b"RENDERED-V4");
    fs::write(studio_dir.join("North/3D/Orbit_001.png"), rendered_png)?;
    broker.scan_root("studio")?;

    // Annotate musical BPM/key & lyric segments + complete export receipts
    let set_audio_meta = |rel: &str, bpm: Option<f64>, key: Option<&str>| -> Result<()> {
        if let Some(dig) = broker
            .catalog()
            .conn()
            .query_row(
                "SELECT h.digest FROM live_head h JOIN location l ON l.id = h.loc WHERE l.relpath = ?1",
                [rel.as_bytes()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
        {
            broker.catalog().conn().execute(
                "UPDATE audio_features SET bpm = ?1, musical_key = ?2 WHERE digest = ?3",
                params![bpm, key, dig],
            )?;
        }
        Ok(())
    };
    set_audio_meta("North/Audio/Horizon mix.wav", Some(92.0), Some("D:min"))?;
    set_audio_meta("North/Audio/North • instrumental.wav", Some(92.0), Some("D:min"))?;
    set_audio_meta("North/Audio/Muted keys 04.wav", Some(90.0), Some("D:min"))?;
    set_audio_meta("North/Audio/Felt piano loop.wav", Some(86.0), Some("D:min"))?;
    set_audio_meta("North/Audio/Morning pad.wav", Some(88.0), Some("D:min"))?;

    if let Some((horizon_rev, horizon_loc)) = rev_for("North/Audio/Horizon mix.wav") {
        let _ = broker.catalog().replace_segments_for_recipe(
            &horizon_rev,
            "lyrics.v1",
            &[SegmentInput {
                kind: "lyric",
                locator: r#"{"start_ms":1800}"#,
                summary: "Leave before the morning",
                metadata_json: r#"{"start_ms":1800,"estimated":true}"#,
            }],
        );
        if let Some((flp_rev, _)) = rev_for("North/Audio/North mix.flp") {
            let _ = broker.catalog().record_edge(&EdgeInput {
                src: &horizon_rev,
                verb: "possible_source",
                target_loc: None,
                target_rev: Some(&flp_rev),
                raw_ref: None,
                origin: "audio.fingerprint",
                evidence: "Inferred acoustic match (92 BPM, D minor)",
                anchor: "00:00-00:04",
                status: "inferred",
            });
        }
        if let Some((edit_rev, _)) = rev_for("North/Delivery/North edit.prproj") {
            let _ = broker.catalog().record_edge(&EdgeInput {
                src: &edit_rev,
                verb: "references",
                target_loc: Some(&horizon_loc),
                target_rev: None,
                raw_ref: Some("../Audio/Horizon mix.wav"),
                origin: "host.premiere",
                evidence: "Timeline · 00:00",
                anchor: "A1:0",
                status: "recorded",
            });
            if let Some((_, orbit_png_loc)) = rev_for("North/3D/Orbit_001.png") {
                let _ = broker.catalog().record_edge(&EdgeInput {
                    src: &edit_rev,
                    verb: "references",
                    target_loc: Some(&orbit_png_loc),
                    target_rev: None,
                    raw_ref: Some("../3D/Orbit_001.png"),
                    origin: "host.premiere",
                    evidence: "Title overlay · V2",
                    anchor: "V2:12",
                    status: "recorded",
                });
            }
            if let (Some(job_id), Some((final_rev, _))) =
                (final_export_job, rev_for("North/Delivery/North • Final.mp4"))
            {
                let _ = broker
                    .catalog()
                    .complete_export_job(&job_id, &final_rev, true);
            }
        }
    }
    if let (Some(job_id), Some((orbit_png_rev, _))) =
        (orbit_export_job, rev_for("North/3D/Orbit_001.png"))
    {
        let _ = broker
            .catalog()
            .complete_export_job(&job_id, &orbit_png_rev, true);
    }

    Ok(())
}
