use reader_api::*;
use reader_gltf::GltfReader;
use serde_json::json;

fn glb(mut bytes: Vec<u8>) -> Vec<u8> {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(b' ');
    }
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend((bytes.len() as u32 + 20).to_le_bytes());
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(bytes);
    out
}

fn read(bytes: &[u8]) -> ExtractionBatch {
    GltfReader.extract(
        &mut MemoryBoundedReader::new(bytes),
        &ReaderSettings::default(),
    )
}

#[test]
fn reference_fixture() {
    let path = "../tex/A%20B.png";
    let bytes=serde_json::to_vec(&json!({
        "asset":{"version":"2.0","generator":"test"},
        "scenes":[{}],"nodes":[{"name":"node"}],"materials":[{"name":"gold"}],"animations":[{"name":"run"}],
        "images":[{"uri":path},{"uri":path},{"uri":"data:image/png;base64,AAAA"}],
        "buffers":[{"uri":"file.bin"},{"uri":"data:,data"}],
        "accessors":[{"count":12,"min":[0,-1,2],"max":[5,6,7]},{"count":6},{"count":5,"min":[1,-2,3],"max":[4,8,6]}],
        "meshes":[{"name":"box","primitives":[
            {"attributes":{"POSITION":0},"indices":1},
            {"attributes":{"POSITION":0},"mode":5,"indices":1},
            {"attributes":{"POSITION":2},"mode":6},
            {"attributes":{"POSITION":0},"mode":4},
            {"attributes":{"POSITION":0},"mode":1}
        ]}]
    })).unwrap();
    let binary = glb(bytes.clone());
    let batch = read(&bytes);
    assert_eq!(batch, read(&bytes));
    assert_eq!(batch, read(&binary));
    assert_eq!(batch.status, CompletionStatus::Complete);
    let fact = |key: &str| {
        batch
            .facts
            .iter()
            .find(|f| f.key == key)
            .unwrap()
            .value
            .clone()
    };
    assert_eq!(fact("gltf.triangle_count"), 13);
    assert_eq!(fact("gltf.primitive_count"), 5);
    assert_eq!(fact("gltf.bounds_min"), json!([0, -2, 2]));
    assert_eq!(fact("gltf.bounds_max"), json!([5, 8, 7]));
    assert_eq!(batch.references.len(), 3);
    for (i, r) in batch.references.iter().take(2).enumerate() {
        assert_eq!(r.raw, path);
        assert_eq!(r.anchor, format!("/images/{i}/uri"));
        assert_eq!(r.role, "texture");
    }
    assert_eq!(batch.references[2].raw, "file.bin");
    assert_eq!(batch.references[2].role, "buffer");
    assert!(batch.facts.iter().any(|f| f.anchor == "/images/2/uri"));
    assert_eq!(batch.segments.len(), 4);
    assert_ne!(
        read(&bytes[..bytes.len() - 1]).status,
        CompletionStatus::Complete
    );
    for n in 0..binary.len() {
        assert_ne!(read(&binary[..n]).status, CompletionStatus::Complete);
    }
    for offset in [0, 4, 8, 12, 16] {
        let mut bad = binary.clone();
        bad[offset] ^= 1;
        assert_ne!(read(&bad).status, CompletionStatus::Complete);
    }
}

#[test]
fn skip_bin_and_obey_budget() {
    let json = br#" {"asset":{"version":"2.0"}}"#;
    let mut data = glb(json.to_vec());
    assert_eq!(GltfReader.probe(json, 100), ProbeResult::Recognized);
    assert_eq!(GltfReader.probe(&data, 100), ProbeResult::Recognized);
    data.extend(1024u32.to_le_bytes());
    data.extend(b"BIN\0");
    let budget = data.len() as u64;
    data.extend([0; 1024]);
    let size = data.len() as u32;
    data[8..12].copy_from_slice(&size.to_le_bytes());
    let extract = |max_read_bytes| {
        GltfReader.extract(
            &mut MemoryBoundedReader::with_limit(&data, budget),
            &ReaderSettings {
                max_read_bytes,
                ..Default::default()
            },
        )
    };
    assert_eq!(extract(budget).status, CompletionStatus::Complete);
    assert_ne!(extract(budget - 1).status, CompletionStatus::Complete);
}

#[test]
fn metadata_and_invalid_accessor() {
    let data = json!({
        "asset":{"generator":"Example","version":"2.0"},
        "nodes":[{},{"name":"chair"}],"materials":[{"name":"oak"}],
        "animations":[{"name":"slide"}],"textures":[{}],"scenes":[{}],
        "extensionsUsed":["foo","bar"],"extensionsRequired":["foo"],
        "buffers":[{"uri":"./raw.bin"}],
        "meshes":[{"primitives":[{"indices":400}]}]
    });
    let b = read(&serde_json::to_vec(&data).unwrap());
    assert!(matches!(b.status, CompletionStatus::Partial { .. }));
    assert_eq!(b.references[0].raw, "./raw.bin");
    for (name, value) in [
        ("generator", json!("Example")),
        ("version", json!("2.0")),
        ("scene_count", json!(1)),
        ("node_count", json!(2)),
        ("mesh_count", json!(1)),
        ("material_count", json!(1)),
        ("texture_count", json!(1)),
        ("animation_count", json!(1)),
        ("node_names", json!(["chair"])),
        ("material_names", json!(["oak"])),
        ("animation_names", json!(["slide"])),
        ("extensions_used", json!(["foo", "bar"])),
        ("extensions_required", json!(["foo"])),
    ] {
        assert!(
            b.facts
                .iter()
                .any(|f| f.key == format!("gltf.{name}") && f.value == value),
            "{name}"
        );
    }
    assert_eq!(
        b,
        serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap()
    );
}
