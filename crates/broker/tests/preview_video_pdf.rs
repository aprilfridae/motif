//! Integration tests for video/PDF preview URLs, preview authorization checks,
//! and multi-format audio indexing progress.

use broker::{Broker, BrokerError, Grant, SearchParams};
use std::fs;
use std::path::Path;
use tempfile::tempdir;

fn enroll_and_scan(broker: &Broker, id: &str, dir: &Path) {
    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, dir) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    broker
        .catalog()
        .enroll_root(
            id,
            "Test",
            dir.to_string_lossy().as_bytes(),
            &token,
            true,
        )
        .unwrap();
    broker.scan_root(id).unwrap();
}

fn items_by_name(broker: &Broker, grant: &Grant) -> std::collections::HashMap<String, broker::SearchItemDto> {
    let res = broker
        .search(
            grant,
            &SearchParams {
                q: String::new(),
                limit: 100,
                ..Default::default()
            },
        )
        .unwrap();
    res.items
        .into_iter()
        .map(|i| (i.display_name.clone(), i))
        .collect()
}

#[test]
fn hydrate_item_returns_video_and_pdf_preview_urls() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("clip.mp4"), b"mp4 bytes").unwrap();
    fs::write(dir.path().join("clip.mov"), b"mov bytes").unwrap();
    fs::write(dir.path().join("clip.webm"), b"webm bytes").unwrap();
    fs::write(dir.path().join("doc.pdf"), b"%PDF-1.4\n%%EOF\n").unwrap();
    fs::write(dir.path().join("pic.png"), b"png bytes").unwrap();
    fs::write(dir.path().join("note.txt"), b"note bytes").unwrap();

    let broker = Broker::open_in_memory().unwrap();
    enroll_and_scan(&broker, "r1", dir.path());
    let grant = broker.desktop_grant().unwrap();
    let items = items_by_name(&broker, &grant);

    for name in ["clip.mp4", "clip.mov", "clip.webm"] {
        let item = items.get(name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(
            item.preview_url,
            Some(format!("/api/v1/preview/video/{}", item.revision_id)),
            "wrong preview URL for {name}"
        );
    }

    let pdf = items.get("doc.pdf").unwrap();
    assert_eq!(
        pdf.preview_url,
        Some(format!("/api/v1/preview/file/{}", pdf.revision_id))
    );
    let png = items.get("pic.png").unwrap();
    assert_eq!(
        png.preview_url,
        Some(format!("/api/v1/preview/file/{}", png.revision_id))
    );
    let txt = items.get("note.txt").unwrap();
    assert_eq!(txt.preview_url, None);

    // Preview resolvers enforce the right extension classes.
    let mp4 = items.get("clip.mp4").unwrap();
    assert!(broker.preview_video(&grant, &mp4.revision_id).is_ok());
    assert!(matches!(
        broker.preview_file(&grant, &mp4.revision_id),
        Err(BrokerError::Unavailable)
    ));
    assert!(matches!(
        broker.preview_audio(&grant, &mp4.revision_id),
        Err(BrokerError::Unavailable)
    ));
    assert!(broker.preview_file(&grant, &pdf.revision_id).is_ok());
    assert!(matches!(
        broker.preview_video(&grant, &pdf.revision_id),
        Err(BrokerError::Unavailable)
    ));
    assert!(broker.preview_file(&grant, &png.revision_id).is_ok());
    assert!(broker.preview_audio(&grant, &png.revision_id).is_ok());
    assert!(matches!(
        broker.preview_video(&grant, &png.revision_id),
        Err(BrokerError::Unavailable)
    ));
}

#[cfg(unix)]
#[test]
fn preview_video_and_pdf_reject_symlinks_and_revoked_or_out_of_scope_grants() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("clip.mp4"), b"0123456789abcdef").unwrap();
    fs::write(dir.path().join("doc.pdf"), b"%PDF-1.4\n0123456789\n%%EOF\n").unwrap();

    let broker = Broker::open_in_memory().unwrap();
    enroll_and_scan(&broker, "r1", dir.path());
    let other_root = tempdir().unwrap();
    enroll_and_scan(&broker, "r2", other_root.path());
    let grant = broker.desktop_grant().unwrap();
    let items = items_by_name(&broker, &grant);
    let mp4 = items.get("clip.mp4").unwrap();
    let pdf = items.get("doc.pdf").unwrap();

    // Revoked grant is rejected.
    let mut revoked = grant.clone();
    revoked.revoked = true;
    assert!(matches!(
        broker.preview_video(&revoked, &mp4.revision_id),
        Err(BrokerError::Unavailable)
    ));
    assert!(matches!(
        broker.preview_file(&revoked, &pdf.revision_id),
        Err(BrokerError::Unavailable)
    ));

    // Out-of-scope grant (root not allowed) is rejected.
    let mut out_of_scope = grant.clone();
    out_of_scope.allowed_roots = vec!["r2".into()];
    assert!(matches!(
        broker.preview_video(&out_of_scope, &mp4.revision_id),
        Err(BrokerError::Unavailable)
    ));
    assert!(matches!(
        broker.preview_file(&out_of_scope, &pdf.revision_id),
        Err(BrokerError::Unavailable)
    ));

    // Symlinked video/PDF leaves are rejected even inside an enrolled root.
    let outside = tempdir().unwrap();
    let outside_mp4 = outside.path().join("secret.mp4");
    let outside_pdf = outside.path().join("secret.pdf");
    fs::write(&outside_mp4, b"outside video secret").unwrap();
    fs::write(&outside_pdf, b"%PDF-1.4\noutside secret\n%%EOF\n").unwrap();

    let mp4_path = dir.path().join("clip.mp4");
    fs::remove_file(&mp4_path).unwrap();
    std::os::unix::fs::symlink(&outside_mp4, &mp4_path).unwrap();
    assert!(matches!(
        broker.preview_video(&grant, &mp4.revision_id),
        Err(BrokerError::Unavailable)
    ));

    let pdf_path = dir.path().join("doc.pdf");
    fs::remove_file(&pdf_path).unwrap();
    std::os::unix::fs::symlink(&outside_pdf, &pdf_path).unwrap();
    assert!(matches!(
        broker.preview_file(&grant, &pdf.revision_id),
        Err(BrokerError::Unavailable)
    ));
}

#[test]
fn status_counts_all_decodable_audio_not_only_wav() {
    let dir = tempdir().unwrap();
    let samples: Vec<f32> = (0..4410)
        .map(|i| (i as f32 * 0.05).sin() * 0.4)
        .collect();
    fs::write(
        dir.path().join("tone.wav"),
        query::encode_mono_to_wav_bytes(&samples, 44100),
    )
    .unwrap();
    // Classified as audio, decodable format extension, but unreadable bytes so
    // it stays pending instead of being analyzed.
    fs::write(dir.path().join("broken.mp3"), b"not an mp3").unwrap();
    // MIDI is classified as audio but is not PCM-decodable, so excluded.
    fs::write(dir.path().join("empty.mid"), b"").unwrap();

    let broker = Broker::open_in_memory().unwrap();
    enroll_and_scan(&broker, "r1", dir.path());
    let grant = broker.desktop_grant().unwrap();
    let status = broker.status(&grant).unwrap();
    let audio_stage = status
        .indexing
        .stages
        .iter()
        .find(|s| s.name == "Audio peaks & timbre")
        .unwrap();
    assert_eq!(audio_stage.completed, 1);
    assert_eq!(audio_stage.remaining, 1);
    assert_eq!(status.indexing.percent, 50);
}
