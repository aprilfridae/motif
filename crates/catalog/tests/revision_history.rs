use catalog::*;

fn setup() -> Catalog {
    let db = Catalog::open_in_memory().unwrap();
    db.enroll_root("ssd", "Studio", b"/studio", "volume1", true)
        .unwrap();
    db.enroll_root("usb", "Samples", b"/samples", "volume2", false)
        .unwrap();
    db
}

fn entry(path: &str, key: u8) -> EntryInput {
    EntryInput {
        relpath: path.as_bytes().to_vec(),
        fs_key: Some(vec![key]),
        kind: None,
    }
}

fn stat(hash: &str) -> FileStat {
    FileStat {
        bytes: 5,
        mtime_ns: 1,
        digest: Some(hash.into()),
        observed_ns: 2,
        metadata_json: None,
    }
}

fn count(db: &Catalog, sql: &str) -> i64 {
    db.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn revision_history() -> Result<()> {
    let db = setup();
    let roots = vec!["ssd".into(), "usb".into()];
    let s = db.observe("usb", &entry("hat.wav", 1), &stat("same"))?;
    let c = db.observe("usb", &entry("copy.wav", 2), &stat("same"))?;
    assert_ne!(s.location_id, c.location_id);
    assert_ne!(s.revision_id, c.revision_id);
    assert_eq!(count(&db, "SELECT count(*) FROM content"), 1);
    let p = db.observe("ssd", &entry("north.flp", 3), &stat("song"))?;
    db.record_edge(&EdgeInput {
        src: &p.revision_id,
        verb: "references",
        target_loc: Some(&s.location_id),
        target_rev: None,
        raw_ref: Some("hat.wav"),
        origin: "reader",
        evidence: "channel 6",
        anchor: "ch6",
        status: "recorded",
    })?;
    let incoming = || db.incoming_edges(&s.location_id, true, &roots);
    assert_eq!(incoming()?[0].src, p.revision_id);
    assert!(db.incoming_edges(&c.location_id, true, &roots)?.is_empty());
    assert!(db
        .incoming_edges(&s.location_id, true, &roots[1..])?
        .is_empty());
    assert!(db.outgoing_edges(&p.revision_id, &roots[..1])?.is_empty());
    let moved = db.observe("usb", &entry("moved/hat.wav", 1), &stat("same"))?;
    assert_eq!(moved.action, ObserveAction::Moved);
    assert_eq!(moved.location_id, s.location_id);
    assert_eq!(moved.revision_id, s.revision_id);
    assert_eq!(db.get_location(&s.location_id)?.relpath, b"moved/hat.wav");
    assert_eq!(incoming()?[0].raw_ref.as_deref(), Some("hat.wav"));
    assert_eq!(
        db.conn().query_row(
            "SELECT old_relpath,new_relpath FROM path_history WHERE loc_id=?",
            [&s.location_id],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        )?,
        (b"hat.wav".to_vec(), b"moved/hat.wav".to_vec())
    );
    db.set_root_online("usb", false)?;
    assert!(!incoming()?[0].online);
    assert!(!db.exact_lookup("hat.wav", &roots)?[0].online);
    assert!(db.rebase_root("usb", b"/new", "wrong").is_err());
    assert_eq!(
        db.list_roots()?
            .iter()
            .find(|r| r.id == "usb")
            .unwrap()
            .mount_path,
        b"/samples"
    );
    db.rebase_root("usb", b"/new", "volume2")?;

    db.mark_location_deleted(&p.location_id)?;
    assert!(incoming()?.is_empty());
    assert_eq!(db.incoming_edges(&s.location_id, false, &roots)?.len(), 1);
    db.revive_location(&p.location_id)?;
    assert_eq!(incoming()?.len(), 1);
    let job = db.begin_export_job(ExportSource::Project(&p.revision_id), "ssd", b"out.wav")?;
    let o = db.observe("ssd", &entry("out.wav", 4), &stat("mix"))?;
    db.complete_export_job(&job, &o.revision_id, true)?;
    let p2 = db.observe("ssd", &entry("north.flp", 5), &stat("song2"))?;
    assert_eq!(p2.location_id, p.location_id);
    assert_eq!(p2.seq, 2);
    assert_eq!(p2.action, ObserveAction::Overwritten);
    assert_eq!(db.get_location(&p.location_id)?.fs_key, Some(vec![5]));
    assert!(incoming()?.is_empty());
    assert_eq!(
        db.get_revision(&p.revision_id)?.digest.as_deref(),
        Some("song")
    );
    let export = &db.outgoing_edges(&o.revision_id, &roots)?[0];
    assert_eq!(export.verb, "exported_from");
    assert_eq!(export.target_rev.as_ref(), Some(&p.revision_id));
    assert_eq!(db.incoming_edges(&p.revision_id, true, &roots)?.len(), 1);
    for _ in 0..2 {
        db.enqueue_job(&s.revision_id, "asr", "words")?;
    }
    assert_eq!(count(&db, "SELECT count(*) FROM job"), 1);
    let segment = db.add_segment(&s.revision_id, "asr", &line("leave before the morning"))?;
    let phrase = "\"before the morning\"";
    assert_eq!(
        db.fts_search(phrase, &roots, 10)?[0].revision_id,
        s.revision_id
    );
    assert!(db.fts_search(phrase, &roots[..1], 10)?.is_empty());
    db.delete_segment(segment)?;
    assert!(db.fts_search(phrase, &roots, 10)?.is_empty());
    assert_eq!(count(&db, "SELECT count(*) FROM words"), 0);
    assert!(!db.conn().prepare("PRAGMA foreign_key_check")?.exists([])?);
    exact_names_and_scope()
}

fn line(summary: &str) -> SegmentInput<'_> {
    SegmentInput {
        kind: "words",
        locator: "12s",
        summary,
        metadata_json: "{}",
    }
}

fn exact_names_and_scope() -> Result<()> {
    let db = setup();
    let roots = ["usb".into(), "ssd".into()];
    for (i, path) in ["pack/kick_017.wav", "café.wav", "İ.wav", "ı.wav", "I.wav"]
        .iter()
        .enumerate()
    {
        db.observe("usb", &entry(path, i as u8), &stat(path))?;
    }
    db.observe("ssd", &entry("pack/kick_017.wav", 0), &stat("other"))?;
    for query in [
        "KICK_017",
        "pack/KICK_017.wav",
        "KICK_017.WAV",
        "CAFE\u{301}.wav",
        "i",
        "i\u{307}",
        "ı",
    ] {
        assert_eq!(db.exact_lookup(query, &roots)?.len(), 1, "{query}");
    }
    assert_eq!(db.exact_lookup("i", &roots)?[0].relpath, b"I.wav");
    assert_eq!(db.exact_lookup("kick_017.wav", &roots)?.len(), 2);
    assert_eq!(db.exact_lookup("kick_017.wav", &roots[1..])?.len(), 1);
    assert!(db.exact_lookup("kick_017.wav", &[])?.is_empty());
    assert!(db.exact_lookup("kick-017", &roots)?.is_empty());
    assert!(db.exact_lookup("kick", &roots)?.is_empty());
    Ok(())
}

#[test]
fn atomic_observation_and_recovery() -> Result<()> {
    let db = setup();
    let first = db.observe("usb", &entry("a", 1), &stat("a"))?;
    let id = &first.location_id;
    assert_eq!(first.action, ObserveAction::Created);
    db.mark_location_missing(id)?;
    assert!(db.get_location(id)?.missing);
    db.mark_location_permission_denied(id)?;
    assert!(db.get_location(id)?.permission_denied);
    let again = db.observe("usb", &entry("a", 2), &stat("a"))?;
    assert_eq!(again.action, ObserveAction::Reappeared);
    assert_eq!(again.revision_id, first.revision_id);
    assert_eq!(
        db.observe("usb", &entry("a", 2), &stat("a"))?.action,
        ObserveAction::Unchanged
    );
    let bad = FileStat {
        bytes: 6,
        ..stat("a")
    };
    assert!(db.observe("usb", &entry("b", 2), &bad).is_err());
    assert_eq!(db.get_location(id)?.relpath, b"a");
    assert_eq!(count(&db, "SELECT count(*) FROM path_history"), 0);
    let b = db.observe("usb", &entry("b", 3), &stat("b"))?;
    let moved = db.observe_move("usb", b"a", &entry("b", 2), &stat("a"))?;
    assert_eq!(&moved.location_id, id);
    assert!(!db.get_location(&b.location_id)?.live);
    assert_eq!(db.list_live_locations("usb")?.len(), 1);
    assert!(db
        .observe_move("usb", b"b", &entry("x", 9), &stat("a"))
        .is_err());
    db.mark_location_deleted(id)?;
    assert_eq!(
        db.observe("usb", &entry("b", 2), &stat("a"))?.action,
        ObserveAction::Reappeared
    );
    Ok(())
}

#[test]
fn receipts_and_segments_are_atomic() -> Result<()> {
    let db = setup();
    let roots = ["ssd".into()];
    let start = || db.begin_export_job(ExportSource::Snapshot("session-42"), "ssd", b"mix");
    let canceled = start()?;
    db.cancel_export_job(&canceled)?;
    let job = start()?;
    let out = db.observe("ssd", &entry("mix", 1), &stat("mix"))?;
    let rev = &out.revision_id;
    assert!(db.complete_export_job(&canceled, rev, true).is_err());
    assert!(db.complete_export_job(&job, rev, false).is_err());
    assert!(db.outgoing_edges(rev, &roots)?.is_empty());
    db.complete_export_job(&job, rev, true)?;
    db.complete_export_job(&job, rev, true)?;
    let edges = db.outgoing_edges(rev, &roots)?;
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].target_rev, None);
    assert_eq!(edges[0].raw_ref.as_deref(), Some("snapshot:session-42"));
    assert!(db.complete_export_job(&start()?, rev, true).is_err());
    db.add_segment(rev, "asr", &line("old text"))?;
    assert!(db
        .replace_segments_for_recipe(rev, "asr", &[line("new"), line("duplicate")])
        .is_err());
    assert_eq!(db.fts_search("old", &roots, 10)?.len(), 1);
    db.replace_segments_for_recipe(rev, "asr", &[line("new text")])?;
    assert!(db.fts_search("old", &roots, 10)?.is_empty());
    assert!(db.fts_search("new\" OR *", &roots, 10)?.is_empty());
    assert_eq!(db.fts_search("new", &roots, 10)?.len(), 1);
    Ok(())
}

#[test]
fn file_and_backup() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let db = Catalog::open(dir.path().join("live"))?;
    assert_eq!(
        db.conn()
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?,
        "wal"
    );
    assert_eq!(count(&db, "PRAGMA foreign_keys"), 1);
    assert_eq!(count(&db, "PRAGMA synchronous"), 1);
    assert_eq!(count(&db, "PRAGMA busy_timeout"), 5000);
    db.enroll_root("a", "", b"/", "token", true)?;
    let path = dir.path().join("snapshot");
    db.backup_to(&path)?;
    assert_eq!(Catalog::open(path)?.list_roots()?.len(), 1);
    Ok(())
}

#[test]
fn unavailable_is_distinct_from_deleted() -> Result<()> {
    let db = setup();
    let a = db.observe("usb", &entry("a", 1), &stat("a"))?;
    db.mark_location_deleted(&a.location_id)?;
    db.mark_location_missing(&a.location_id)?;
    assert!(!db.get_location(&a.location_id)?.live);
    db.mark_location_permission_denied(&a.location_id)?;
    assert!(!db.get_location(&a.location_id)?.live);
    Ok(())
}

#[test]
fn hashless_replacement_and_raw_paths() -> Result<()> {
    let db = setup();
    let mut input = entry("track", 1);
    input.relpath.push(0xff);
    let stat = FileStat {
        digest: None,
        ..stat("unused")
    };
    let a = db.observe("ssd", &input, &stat)?;
    assert_eq!(db.get_location(&a.location_id)?.relpath, input.relpath);
    assert_eq!(db.observe("ssd", &input, &stat)?.seq, 1);
    input.fs_key = Some(vec![9]);
    let b = db.observe("ssd", &input, &stat)?;
    assert_eq!(b.location_id, a.location_id);
    assert_eq!(b.seq, 2);
    Ok(())
}

#[test]
fn manual_resolution_and_shared_audio() -> Result<()> {
    let db = setup();
    let p = db.observe("ssd", &entry("project", 1), &stat("project"))?;
    let s = db.observe("usb", &entry("sample", 1), &stat("sample"))?;
    let edge = db.record_edge(&EdgeInput {
        src: &p.revision_id,
        verb: "references",
        target_loc: None,
        target_rev: None,
        raw_ref: Some("../sample"),
        origin: "reader",
        evidence: "channel",
        anchor: "ch6",
        status: "recorded",
    })?;
    db.resolve_raw_ref(&edge, &s.location_id)?;
    assert!(db.resolve_raw_ref(&edge, &p.location_id).is_err());
    db.record_manual_decision(&ManualDecision {
        src_rev: &p.revision_id,
        target_id: &s.location_id,
        relation: "references",
        decision: "pinned",
        author: "user",
        rationale: "confirmed",
        created_ns: 12,
    })?;
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM manual_decision WHERE decision='pinned'"
        ),
        1
    );
    assert_eq!(
        db.incoming_edges(&s.location_id, true, &["usb".into(), "ssd".into()])?[0]
            .raw_ref
            .as_deref(),
        Some("../sample")
    );
    let mut f = AudioFeatures {
        digest: "sample".into(),
        sample_rate: 44100,
        channels: 2,
        bit_depth: 16,
        duration_ms: 1000,
        peaks_json: "[]".into(),
        ..Default::default()
    };
    assert!(db.get_audio_features("sample")?.is_none());
    db.upsert_audio_features(&f)?;
    f.bpm = Some(123.5);
    f.timbre_vec = Some(vec![0, 255]);
    db.upsert_audio_features(&f)?;
    assert_eq!(db.get_audio_features("sample")?, Some(f));
    Ok(())
}

#[test]
fn ambiguous_exports_do_not_publish() -> Result<()> {
    let db = setup();
    let one = db.begin_export_job(ExportSource::Snapshot("one"), "ssd", b"out")?;
    let two = db.begin_export_job(ExportSource::Snapshot("two"), "ssd", b"out")?;
    let rev = db
        .observe("ssd", &entry("out", 1), &stat("out"))?
        .revision_id;
    assert!(db.complete_export_job(&one, &rev, true).is_err());
    assert!(db.complete_export_job(&two, &rev, true).is_err());
    assert_eq!(count(&db, "SELECT count(*) FROM edge"), 0);
    Ok(())
}

#[test]
fn streaming_digest_matches_blake3() {
    assert_eq!(
        digest_reader(&b"abc"[..]).unwrap(),
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
}

#[test]
fn wal_reader_keeps_consistent_snapshot() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("catalog");
    let writer = Catalog::open(&file)?;
    writer.enroll_root("ssd", "", b"/", "volume", true)?;
    let mut reader = Catalog::open(&file)?;
    let snapshot = reader.conn_mut().transaction()?;
    let total = || snapshot.query_row("SELECT count(*) FROM revision", [], |r| r.get::<_, i64>(0));
    assert_eq!(total()?, 0);
    writer.observe("ssd", &entry("a", 1), &stat("a"))?;
    assert_eq!(total()?, 0);
    snapshot.commit()?;
    assert_eq!(count(&reader, "SELECT count(*) FROM revision"), 1);
    Ok(())
}

#[test]
fn observe_batch_matches_single_and_updates_head_rev() -> Result<()> {
    let db = setup();
    let items = vec![
        (entry("batch/a.wav", 10), stat("da")),
        (entry("batch/b.wav", 11), stat("db")),
        (entry("batch/a.wav", 10), stat("da")),
        (entry("batch/a.wav", 10), stat("da2")),
    ];
    let res = db.observe_batch("ssd", &items)?;
    assert_eq!(res.len(), 4);
    assert_eq!(res[0].action, ObserveAction::Created);
    assert_eq!(res[1].action, ObserveAction::Created);
    assert_eq!(res[2].action, ObserveAction::Unchanged);
    assert_eq!(res[2].revision_id, res[0].revision_id);
    assert_eq!(res[3].action, ObserveAction::Overwritten);
    assert_eq!(res[3].seq, 2);
    assert_eq!(res[3].location_id, res[0].location_id);

    let hits = db.exact_lookup("a.wav", &["ssd".into()])?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].revision_id, res[3].revision_id);
    assert_eq!(hits[0].digest.as_deref(), Some("da2"));
    assert!(!db.conn().prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}

#[test]
fn remove_root_cascades_cleanly() -> Result<()> {
    let db = setup();
    let flp = db.observe("ssd", &entry("mix.flp", 1), &stat("flp1"))?;
    let wav = db.observe("usb", &entry("kick.wav", 2), &stat("wav1"))?;
    db.add_segment(&wav.revision_id, "asr", &line("unique kick phrase"))?;
    db.record_edge(&EdgeInput {
        src: &flp.revision_id,
        verb: "references",
        target_loc: Some(&wav.location_id),
        target_rev: None,
        raw_ref: Some("kick.wav"),
        origin: "reader.flp",
        evidence: "sample",
        anchor: "ch1",
        status: "recorded",
    })?;
    db.remove_root("usb")?;
    assert_eq!(db.list_roots()?.len(), 1);
    assert!(db.fts_search("unique", &["ssd".into(), "usb".into()], 10)?.is_empty());
    let out = db.outgoing_edges(&flp.revision_id, &["ssd".into()])?;
    assert_eq!(out.len(), 1);
    assert!(out[0].target_loc.is_none());
    assert_eq!(out[0].raw_ref.as_deref(), Some("kick.wav"));
    assert!(!db.conn().prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}
