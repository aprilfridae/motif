use reader_api::*;
use reader_flp::{builder::*, FlpReader};

fn read(bytes: &[u8]) -> ExtractionBatch {
    FlpReader.extract(
        &mut MemoryBoundedReader::new(bytes),
        &ReaderSettings::default(),
    )
}

#[test]
fn reference_fixture() {
    let path = r"%FLStudioFactoryData%\鼓\Kick.wav";
    for version in ["25.2.0", "25.2.4", "26.1"] {
        let bytes = build_flp(version, 123.75, "音楽", &[(4, path), (7, path)], true);
        let batch = read(&bytes);
        assert_eq!(batch, read(&bytes));
        assert_eq!(batch.status, CompletionStatus::Complete);
        assert_eq!(batch.references.len(), 2);
        for (r, id) in batch.references.iter().zip([4, 7]) {
            assert_eq!(r.anchor, format!("channel:{id}"));
            assert_eq!(r.raw, path);
            assert_eq!(r.encoding.as_deref(), Some("utf-16le"));
            assert_eq!(r.role, "sample");
            assert!(!r.uncertain);
            assert_eq!(bytes[r.byte_offset.unwrap() as usize], b'%');
        }
        assert!(batch
            .facts
            .iter()
            .any(|f| f.key == "flp.bpm" && f.value == 123.75));
        assert!(batch
            .facts
            .iter()
            .any(|f| f.key == "flp.title" && f.value == "音楽"));
        for damaged in [
            malformed_tail(&bytes),
            [&bytes[..], b"junk"].concat(),
            bytes[..bytes.len() - 1].to_vec(),
        ] {
            let partial = read(&damaged);
            assert!(matches!(partial.status, CompletionStatus::Partial { .. }));
            assert_eq!(partial.references[0], batch.references[0]);
        }
        let archive = zipped_flp("song/beat.FLP", &bytes).unwrap();
        let zipped = read(&archive);
        assert_eq!(zipped.status, CompletionStatus::Complete);
        assert_eq!(zipped.references, batch.references);
        assert!(zipped.facts.iter().any(|f| f.value == "song/beat.FLP"));
    }
    let legacy = build_flp(
        "10.0",
        95.0,
        "title",
        &[(1, r"Data\Patches\snare.wav")],
        false,
    );
    assert_eq!(read(&legacy).references[0].raw, r"Data\Patches\snare.wav");
    for name in [
        "../beat.flp",
        "C:\\beat.flp",
        "/beat.flp",
        "dir\\..\\beat.flp",
    ] {
        assert!(matches!(
            read(&zipped_flp(name, &legacy).unwrap()).status,
            CompletionStatus::Quarantined { .. }
        ));
    }
}

#[test]
fn explicit_event_widths_and_limits() {
    for (version, width) in [("25.2.3", 4), ("25.2.4", 3)] {
        let mut data = vec![199, 7];
        data.extend(version.as_bytes());
        data.extend([0, 172]);
        data.extend(vec![255; width]);
        data.extend([66, 95, 0, 196, 4, b'a', 0, 0, 0]);
        let mut bytes = b"FLhd\x06\0\0\0\0\0\x01\0\x60\0FLdt".to_vec();
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(data);
        let b = read(&bytes);
        assert_eq!(b.status, CompletionStatus::Complete);
        assert_eq!(b.references[0].raw, "a");
        assert!(b.facts.iter().any(|f| f.key == "flp.bpm" && f.value == 95));
        for settings in [
            ReaderSettings {
                max_events: 1,
                ..Default::default()
            },
            ReaderSettings {
                max_read_bytes: 30,
                ..Default::default()
            },
        ] {
            let b = FlpReader.extract(&mut MemoryBoundedReader::new(&bytes), &settings);
            assert!(matches!(b.status, CompletionStatus::Partial { .. }));
            assert!(b.references.is_empty());
        }
        for n in 0..bytes.len() {
            assert_ne!(read(&bytes[..n]).status, CompletionStatus::Complete);
        }
    }
}

#[test]
fn encodings_and_untrusted_plugin_state() {
    assert_eq!(FlpReader.probe(b"FLhd", 4), ProbeResult::Recognized);
    assert_eq!(FlpReader.probe(b"PK\x03\x04", 4), ProbeResult::Possible);
    for (version, wide, path) in [
        ("10", false, "abc.wav"),
        ("10", true, "abc.wav"),
        ("25.2.4", false, "abc.wav"),
        ("25.2.4", true, "鼓音.wav"),
    ] {
        let bytes = build_flp(version, 120.0, "abc", &[(1, path)], wide);
        let b = read(&bytes);
        assert_eq!(b.references[0].raw, path);
        assert_eq!(
            b.references[0].encoding.as_deref(),
            Some(if wide { "utf-16le" } else { "utf-8" })
        );
    }
    let mut bytes = build_flp("10", 90.0, "title", &[], false);
    for (id, text) in [
        (203, "snare"),
        (206, "test"),
        (212, "synth"),
        (213, "fake.wav"),
    ] {
        bytes.extend([id, text.len() as u8]);
        bytes.extend(text.as_bytes());
    }
    bytes.extend([196, 6, 0xe9, b'.', b'w', b'a', b'v', 0]);
    let size = bytes.len() as u32 - 22;
    bytes[18..22].copy_from_slice(&size.to_le_bytes());
    let b = read(&bytes);
    assert_eq!(b.segments.len(), 4);
    assert_eq!(b.references.len(), 1);
    assert_eq!(b.references[0].raw, "é.wav");
    assert_eq!(b.references[0].encoding.as_deref(), Some("latin-1"));
    assert!(b.references[0].anchor.starts_with("event:"));
}

#[test]
fn archive_limits_and_large_varint() {
    let path = format!("{}\\kick.wav", "a".repeat(200));
    let data = build_flp("25.2.4", 140.0, "test", &[(0, &path)], true);
    assert_eq!(read(&data).references[0].raw, path);
    let mut zip = zipped_flp("beat.flp", &data).unwrap();
    // Simulate a large declared expanded size without allocating the payload.
    let start = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap() + 24;
    zip[start..start + 4].copy_from_slice(&67_108_865u32.to_le_bytes());
    assert!(matches!(
        read(&zip).status,
        CompletionStatus::Quarantined { .. }
    ));
    let no_project = zipped_flp("audio.wav", &data).unwrap();
    assert!(matches!(
        read(&no_project).status,
        CompletionStatus::Quarantined { .. }
    ));
}
