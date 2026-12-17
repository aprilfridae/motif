use std::{path::Path, process::Command};
fn cli(args: &[&str], dir: &Path, success: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_motif-dev"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.success(), success, "{args:?} {log}");
    log
}
#[test]
fn gltf_passes() {
    assert!(cli(&["test", "."], Path::new("../../sdk/fixtures/gltf"), true).contains("PASS"));
}

use serde_json::{Value, json};
use std::fs;

fn example() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in ["manifest.json", "fixture.json", "reader.wasm"] {
        fs::copy(
            Path::new("../../sdk/fixtures/gltf").join(name),
            dir.path().join(name),
        )
        .unwrap();
    }
    dir
}

fn change(dir: &Path, name: &str, edit: impl FnOnce(&mut Value)) {
    let path = dir.join(name);
    let mut doc = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut doc);
    fs::write(path, serde_json::to_vec(&doc).unwrap()).unwrap();
}

#[test]
fn scaffold_inspect_pack_and_test() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    cli(&["new", "frost"], p, true);
    cli(&["new", "frost"], p, false);
    cli(&["new", "../escape"], p, false);
    assert!(p.join("frost/src/lib.rs").is_file());
    cli(&["test", "frost"], p, true);
    let info = cli(&["inspect", "frost"], p, true);
    for field in [
        "file.read-range",
        "max_memory_mib",
        "max_records",
        "fact",
        "frost",
        "sha256",
    ] {
        assert!(info.contains(field), "{info}");
    }
    for out in ["a", "b"] {
        cli(&["pack", "frost", "--out", out], p, true);
    }
    let bytes = fs::read(p.join("a")).unwrap();
    assert_eq!(bytes, fs::read(p.join("b")).unwrap());
    let archive: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(info.contains(archive["sha256"].as_str().unwrap()));
    assert_eq!(
        archive["digests"]["reader.wasm"].as_str().unwrap().len(),
        64
    );
}

#[test]
fn reject_unreviewed_manifests() {
    for (field, value) in [
        ("inputs", json!([])),
        ("inputs", json!(["file.read-range", "network"])),
        ("imports", json!(["wasi:filesystem"])),
        ("outputs", json!(["receipt"])),
        ("api", json!("motif:reader@2.0.0")),
        ("version", json!("01.0.0")),
        ("id", json!("Bad/name")),
        ("entry", json!("../evil.wasm")),
        ("limits", json!({"timeout_ms":2001})),
        ("limits", json!({"max_read_mib":17})),
        ("permissions", json!(["exec"])),
    ] {
        let dir = example();
        change(dir.path(), "manifest.json", |doc| doc[field] = value);
        assert!(cli(&["test", "."], dir.path(), false).contains("manifest"));
    }
}

#[test]
fn reject_actual_undeclared_component_import() {
    let dir = example();
    let mut wasm = fs::read(dir.path().join("reader.wasm")).unwrap();
    let name = b"motif:reader/host-io";
    let pos = wasm.windows(name.len()).position(|x| x == name).unwrap();
    wasm[pos] = b'x';
    fs::write(dir.path().join("reader.wasm"), wasm).unwrap();
    let log = cli(&["test", "."], dir.path(), false);
    assert!(log.contains("import"), "{log}");
}

#[test]
fn reject_misbehaving_components() {
    let dir = example();
    fs::copy("tests/negative/reader.wasm", dir.path().join("reader.wasm")).unwrap();
    for (input, reason) in [
        ("bounds", "out-of-bounds"),
        ("unstable", "nondeterministic"),
        ("receipt", "reserved"),
        ("duplicate", "duplicate"),
        ("nan", "finite"),
        ("loop", "fuel"),
    ] {
        change(dir.path(), "fixture.json", |doc| {
            doc["input"] = json!(input);
            doc["truncated"] = json!("");
        });
        let log = cli(&["test", "."], dir.path(), false);
        assert!(log.contains(reason), "{log}");
    }
}

#[test]
fn reject_fake_expectations_and_unsafe_malformed_results() {
    for (pointer, value) in [
        ("/expected/facts/0/value", json!("3.0")),
        ("/expected/references/0/raw", json!("other.png")),
        ("/expected/facts/0/key", json!("proof")),
        ("/malformed", json!("{\"asset\":{\"version\":\"2.0\"}}")),
    ] {
        let dir = example();
        change(dir.path(), "fixture.json", |doc| {
            *doc.pointer_mut(pointer).unwrap() = value
        });
        cli(&["test", "."], dir.path(), false);
    }
    let dir = example();
    change(dir.path(), "manifest.json", |doc| {
        doc["outputs"] = json!(["fact"])
    });
    assert!(cli(&["test", "."], dir.path(), false).contains("undeclared"));
}

#[test]
fn binary_inputs_and_canonical_expected_objects() {
    let dir = example();
    change(dir.path(), "fixture.json", |doc| {
        for key in ["input", "malformed", "truncated"] {
            doc[key] = json!(doc[key].as_str().unwrap().as_bytes());
        }
        doc["malformed"] = json!([255, 254]);
    });
    cli(&["test", "."], dir.path(), true);
}

#[test]
fn archive_contains_exact_package_bytes_and_matching_digests() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    let dir = example();
    let root = dir.path();
    fs::write(root.join("private.txt"), "unrelated").unwrap();
    cli(&["pack", ".", "--out", "bundle"], root, true);
    let archive: Value = serde_json::from_slice(&fs::read(root.join("bundle")).unwrap()).unwrap();
    assert_eq!(archive["files"].as_object().unwrap().len(), 3);
    for name in ["manifest.json", "reader.wasm", "fixture.json"] {
        let bytes = STANDARD
            .decode(archive["files"][name].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, fs::read(root.join(name)).unwrap());
        assert_eq!(
            archive["digests"][name],
            hex::encode(Sha256::digest(&bytes))
        );
    }
    assert_eq!(
        archive["sha256"],
        hex::encode(Sha256::digest(
            serde_json::to_vec(&archive["digests"]).unwrap()
        ))
    );
    fs::write(root.join("fixture.json"), "{}").unwrap();
    assert!(!cli(&["inspect", "."], root, true).contains(archive["sha256"].as_str().unwrap()));
}
