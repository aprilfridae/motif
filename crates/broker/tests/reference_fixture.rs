//! End-to-end Milestone A integration test (`reference_fixture`):
//! - Enrolls two roots (Studio SSD + Archive)
//! - Scans real WAVs, FLP project, glTF 2.0 scene, and Markdown brief
//! - Verifies exact search, FTS5 phrase search, FLP & glTF reverse backlinks
//!   for present and absent assets, duplicate-copy separation, file move preserving
//!   raw_ref, offline drive availability, and 90-d DSP timbre similarity!

use broker::{seed_north_fixture, Broker, SearchParams};
use std::fs;
use tempfile::tempdir;

#[test]
fn reference_fixture() {
    let tmp = tempdir().expect("tempdir");
    let studio = tmp.path().join("studio_ssd");
    let archive = tmp.path().join("archive_usb");
    let broker = Broker::open_in_memory().expect("broker");

    seed_north_fixture(&broker, &studio, &archive).expect("seed north");
    let grant = broker.desktop_grant().expect("grant");

    // 1. Exact lookup for Kick_017.wav (literal priority)
    let res = broker
        .search(
            &grant,
            &SearchParams {
                q: "Kick_017".into(),
                ..Default::default()
            },
        )
        .expect("search kick");
    assert!(!res.items.is_empty());
    assert_eq!(res.items[0].display_name, "Kick_017.wav");
    assert!(res.items[0].audio.is_some());
    assert_eq!(res.items[0].audio.as_ref().unwrap().peaks_64.len(), 64);

    // 2. FLP backlinks: Kick_017.wav is referenced by North mix.flp!
    let kick_detail = broker
        .inspect(&grant, &res.items[0].revision_id)
        .expect("inspect kick");
    assert!(
        kick_detail
            .incoming
            .iter()
            .any(|e| e.peer_display == "North mix.flp" && e.status == "recorded"),
        "expected recorded backlink from North mix.flp, got {:?}",
        kick_detail.incoming
    );

    // 3. Duplicate copy separation: Hat_crisp_02.wav has FLP backlink, Hat_crisp_02_copy.wav does NOT!
    let hat_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "Hat_crisp_02.wav".into(),
                ..Default::default()
            },
        )
        .expect("search hat");
    let copy_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "Hat_crisp_02_copy.wav".into(),
                ..Default::default()
            },
        )
        .expect("search hat copy");
    assert_eq!(hat_res.items[0].digest, copy_res.items[0].digest);
    assert_ne!(hat_res.items[0].location_id, copy_res.items[0].location_id);
    let hat_detail = broker
        .inspect(&grant, &hat_res.items[0].revision_id)
        .expect("hat detail");
    let copy_detail = broker
        .inspect(&grant, &copy_res.items[0].revision_id)
        .expect("copy detail");
    assert!(hat_detail
        .incoming
        .iter()
        .any(|e| e.peer_display == "North mix.flp"));
    assert!(copy_detail.incoming.is_empty());

    // 4. Absent asset reference preserved on North mix.flp
    let flp_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "North mix.flp".into(),
                ..Default::default()
            },
        )
        .expect("search flp");
    let flp_detail = broker
        .inspect(&grant, &flp_res.items[0].revision_id)
        .expect("flp detail");
    assert!(
        flp_detail
            .outgoing
            .iter()
            .any(|e| !e.peer_resolved && e.raw_ref.as_deref() == Some("Missing_vox_take.wav")),
        "expected unresolved Missing_vox_take.wav ref, got {:?}",
        flp_detail.outgoing
    );

    // 5. glTF texture backlink: Alloy.png is referenced by Orbit.gltf
    let alloy_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "Alloy.png".into(),
                ..Default::default()
            },
        )
        .expect("search alloy");
    let alloy_detail = broker
        .inspect(&grant, &alloy_res.items[0].revision_id)
        .expect("alloy detail");
    assert!(alloy_detail
        .incoming
        .iter()
        .any(|e| e.peer_display == "Orbit.gltf" && e.status == "recorded"));

    // 6. Move Hat_crisp_02.wav on disk -> rescan preserves location & backlink while keeping raw_ref!
    let moved_dir = studio.join("North/Drums/Moved");
    fs::create_dir_all(&moved_dir).unwrap();
    fs::rename(
        studio.join("North/Drums/Hat_crisp_02.wav"),
        moved_dir.join("Hat_crisp_02.wav"),
    )
    .unwrap();
    broker.scan_root("studio").expect("rescan after move");
    let moved_detail = broker
        .inspect(&grant, &hat_res.items[0].revision_id)
        .expect("moved detail");
    assert_eq!(moved_detail.item.relpath, "North/Drums/Moved/Hat_crisp_02.wav");
    assert!(moved_detail
        .incoming
        .iter()
        .any(|e| e.peer_display == "North mix.flp"
            && e.raw_ref.as_deref() == Some("../Drums/Hat_crisp_02.wav")));
    assert!(!moved_detail.path_history.is_empty());

    // 7. Offline drive: marking archive offline keeps cached results searchable, marks offline, blocks preview!
    broker.set_root_online("archive", false).expect("offline");
    let offline_copy = broker
        .search(
            &grant,
            &SearchParams {
                q: "Hat_crisp_02_copy.wav".into(),
                ..Default::default()
            },
        )
        .expect("search offline");
    assert_eq!(offline_copy.items.len(), 1);
    assert!(!offline_copy.items[0].online);
    assert_eq!(offline_copy.items[0].availability, "offline");
    assert!(broker
        .preview_audio(&grant, &offline_copy.items[0].revision_id)
        .is_err());

    // 8. 90-d DSP timbre similarity: Kick_017 finds Kick_punch_02 at Rank 1!
    let sim = broker
        .audio_similar(&grant, &res.items[0].revision_id, 5)
        .expect("similar");
    assert!(!sim.items.is_empty());
    assert_eq!(sim.items[0].display_name, "Kick_punch_02.wav");

    // 9. FTS5 phrase search across documents & lyrics
    let lyric_res = broker
        .search(
            &grant,
            &SearchParams {
                q: "\"Leave before the morning\"".into(),
                ..Default::default()
            },
        )
        .expect("lyric search");
    assert_eq!(lyric_res.items[0].display_name, "Horizon mix.wav");
}
