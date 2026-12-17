use broker::{Broker, SearchParams};
use image::{Rgb, RgbImage};
use neural::{ModelManager, GEMMA_SPACE_ID};
use std::path::Path;
use tempfile::tempdir;

#[test]
fn real_embeddinggemma2_onnx_end_to_end_multimodal_search() {
    let models_root = Path::new("/tmp/motif-live/data/models");
    if !models_root
        .join("embeddinggemma-2-q4")
        .join("onnx")
        .join("model_q4.onnx")
        .is_file()
    {
        eprintln!("skipping real EmbeddingGemma 2 broker E2E (weights not installed)");
        return;
    }

    let tmp = tempdir().unwrap();
    let root_dir = tmp.path().join("vault");
    std::fs::create_dir_all(&root_dir).unwrap();

    // 1. Opaque image A: bright red circle on white background
    let mut red_img = RgbImage::new(240, 240);
    for (x, y, px) in red_img.enumerate_pixels_mut() {
        let dx = x as f32 - 120.0;
        let dy = y as f32 - 120.0;
        if dx * dx + dy * dy < 72.0 * 72.0 {
            *px = Rgb([240, 25, 25]);
        } else {
            *px = Rgb([245, 245, 245]);
        }
    }
    red_img.save(root_dir.join("ASSET_001.png")).unwrap();

    // 2. Opaque image B: deep blue ocean under light blue sky
    let mut blue_img = RgbImage::new(240, 240);
    for (_x, y, px) in blue_img.enumerate_pixels_mut() {
        if y < 120 {
            *px = Rgb([120, 195, 255]);
        } else {
            *px = Rgb([15, 75, 190]);
        }
    }
    blue_img.save(root_dir.join("ASSET_002.png")).unwrap();

    // 3. Opaque text document A: Mars (no filename hints)
    std::fs::write(
        root_dir.join("NOTE_A.txt"),
        "Mars, known for its dusty reddish iron-oxide surface, is famously referred to as the Red Planet in our solar system.",
    )
    .unwrap();

    // 4. Opaque text document B: sourdough baking
    std::fs::write(
        root_dir.join("NOTE_B.txt"),
        "Fermenting wild yeast starter with flour and water produces crusty artisan sourdough loaves with tangy flavor.",
    )
    .unwrap();

    let mut broker = Broker::open_in_memory().unwrap();
    let models = ModelManager::new_sync_load(models_root.to_path_buf());
    assert!(
        models.gemma().is_some(),
        "EmbeddingGemma 2 ONNX engine should be loaded"
    );
    broker.set_models(models);

    let probe = watch::OsVolumeProbe;
    let token = match watch::VolumeProbe::probe_volume(&probe, &root_dir) {
        watch::VolumeState::Online { volume_token } => volume_token,
        other => panic!("unexpected probe state: {other:?}"),
    };
    broker
        .catalog()
        .enroll_root(
            "r1",
            "Studio",
            root_dir.to_string_lossy().as_bytes(),
            &token,
            true,
        )
        .unwrap();
    let _summary = broker.scan_root("r1").unwrap();

    // Verify all 4 files (2 images + 2 docs) got 768-d EmbeddingGemma 2 embeddings in SQLite!
    let ge_count: i64 = broker
        .catalog()
        .conn()
        .query_row(
            "SELECT count(*) FROM neural_embedding WHERE space_id = ?1 AND dim = 768",
            [GEMMA_SPACE_ID],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        ge_count, 4,
        "expected 4 EmbeddingGemma 2 768-d embeddings in SQLite"
    );

    let grant = broker.desktop_grant().unwrap();

    // Visual Query 1: red circle on white background -> ASSET_001.png #1!
    let r_red = broker
        .search(
            &grant,
            &SearchParams {
                q: "bright red circle on white background".into(),
                kind: Some("design".into()),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!r_red.items.is_empty(), "expected design search results");
    assert_eq!(
        r_red.items[0].display_name, "ASSET_001.png",
        "expected ASSET_001.png #1 for red circle, got {:?}",
        r_red.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );
    assert!(
        r_red.items[0].why.iter().any(|w| w.starts_with("neural:gemma")),
        "expected neural:gemma match reason, got {:?}",
        r_red.items[0].why
    );

    // Visual Query 2: blue ocean under sky -> ASSET_002.png #1!
    let r_blue = broker
        .search(
            &grant,
            &SearchParams {
                q: "blue ocean water under light blue sky".into(),
                kind: Some("design".into()),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        r_blue.items[0].display_name, "ASSET_002.png",
        "expected ASSET_002.png #1 for blue ocean, got {:?}",
        r_blue.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );

    // Semantic Document Query: zero shared words with "baking bread recipe" -> NOTE_B.txt #1!
    let r_bread = broker
        .search(
            &grant,
            &SearchParams {
                q: "how to bake homemade bread".into(),
                kind: Some("document".into()),
                limit: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        r_bread.items[0].display_name, "NOTE_B.txt",
        "expected NOTE_B.txt #1 for bread baking query, got {:?}",
        r_bread.items.iter().map(|i| (&i.display_name, &i.why)).collect::<Vec<_>>()
    );

    // Multimodal Find Similar on an image (ASSET_001.png) works via EmbeddingGemma 2!
    let sim = broker
        .audio_similar(&grant, &r_red.items[0].revision_id, 5)
        .unwrap();
    assert!(
        !sim.items.is_empty(),
        "expected EmbeddingGemma 2 multimodal Find Similar results for an image"
    );
    assert!(
        sim.items[0].why.iter().any(|w| w.starts_with("gemma:")),
        "expected gemma: similarity reason, got {:?}",
        sim.items[0].why
    );
}
