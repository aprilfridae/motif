use broker::{Broker, SearchParams};
use hound::{SampleFormat, WavSpec, WavWriter};
use neural::{ModelManager, CLAP_SPACE_ID};
use std::path::Path;
use tempfile::tempdir;

fn write_wav(path: &Path, sr: u32, samples: &[f32]) {
    let spec = WavSpec {
        channels: 1,
        sample_rate: sr,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut w = WavWriter::create(path, spec).unwrap();
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

#[test]
fn real_clap_onnx_end_to_end_opaque_audio_retrieval() {
    let models_root = Path::new("/tmp/motif-live/data/models");
    if !models_root
        .join("clap-music-speech-v1")
        .join("audio_model_quantized.onnx")
        .is_file()
    {
        eprintln!("skipping real CLAP broker E2E (weights not installed)");
        return;
    }

    let tmp = tempdir().unwrap();
    let root_dir = tmp.path().join("vault");
    std::fs::create_dir_all(&root_dir).unwrap();

    let sr = 48_000u32;
    let n = (sr * 2) as usize;

    // 1. Opaque filename: heavy distorted 808 bass
    let distorted_bass: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            let s = (std::f32::consts::TAU * 55.0 * t).sin()
                + 0.4 * (std::f32::consts::TAU * 110.0 * t).sin();
            (s * 7.0).tanh() * 0.9
        })
        .collect();
    write_wav(&root_dir.join("FILE_001.wav"), sr, &distorted_bass);

    // 2. Opaque filename: bright metallic hi-hat hits
    let mut hihat = vec![0.0f32; n];
    let mut state: u32 = 0x1234_5678;
    let mut prev = 0.0f32;
    let step = sr as usize / 4;
    for i in 0..n {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let white = ((state >> 8) as f32 / 8_388_608.0) - 1.0;
        let hp = white - prev;
        prev = white;
        let pos = i % step;
        let env = (-(pos as f32) / (sr as f32 * 0.035)).exp();
        hihat[i] = hp * env * 0.6;
    }
    write_wav(&root_dir.join("FILE_002.wav"), sr, &hihat);

    // 3. Opaque filename: clean pure 440 Hz tone
    let sine: Vec<f32> = (0..n)
        .map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / sr as f32).sin())
        .collect();
    write_wav(&root_dir.join("FILE_003.wav"), sr, &sine);

    let mut broker = Broker::open_in_memory().unwrap();
    let models = ModelManager::new_sync_load(models_root.to_path_buf());
    assert!(models.clap().is_some(), "CLAP ONNX engine should be loaded");
    broker.set_models(models);

    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, &root_dir) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    let root_bytes = root_dir.to_string_lossy().as_bytes().to_vec();
    broker
        .catalog()
        .enroll_root("r1", "Studio", &root_bytes, &token, true)
        .unwrap();
    let summary = broker.scan_root("r1").unwrap();
    assert_eq!(summary.audio_analyzed, 3);

    // Verify neural embeddings are stored in SQLite
    let ne_count: i64 = broker
        .catalog()
        .conn()
        .query_row(
            "SELECT count(*) FROM neural_embedding WHERE space_id = ?1",
            [CLAP_SPACE_ID],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ne_count, 3, "expected 3 CLAP window embeddings in SQLite");

    let grant = broker.desktop_grant().unwrap();

    // Query 1: distorted bass
    let r_bass = broker
        .search(
            &grant,
            &SearchParams {
                q: "heavy distorted bass".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!r_bass.items.is_empty());
    assert_eq!(
        r_bass.items[0].display_name, "FILE_001.wav",
        "expected FILE_001.wav first for heavy distorted bass, got {:?}",
        r_bass.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );
    assert!(
        r_bass.items[0].why.iter().any(|w| w.starts_with("neural:clap")),
        "expected neural:clap match reason, got {:?}",
        r_bass.items[0].why
    );

    // Query 2: bright metallic hi-hat
    let r_hat = broker
        .search(
            &grant,
            &SearchParams {
                q: "bright metallic hi-hat cymbal".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!r_hat.items.is_empty());
    assert_eq!(
        r_hat.items[0].display_name, "FILE_002.wav",
        "expected FILE_002.wav first for hi-hat, got {:?}",
        r_hat.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );

    // Query 3: clean pure sine wave tone
    let r_sine = broker
        .search(
            &grant,
            &SearchParams {
                q: "clean pure sine wave tone".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!r_sine.items.is_empty());
    assert_eq!(
        r_sine.items[0].display_name, "FILE_003.wav",
        "expected FILE_003.wav first for pure sine wave, got {:?}",
        r_sine.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );
}
