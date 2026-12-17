use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

const SCHEMA: &str = include_str!("../../../sdk/schema/manifest.json");

#[derive(Deserialize, Serialize, Debug)]
pub struct Limits {
    pub max_memory_mib: usize,
    pub max_read_mib: usize,
    pub max_output_mib: usize,
    pub max_records: u32,
    pub timeout_ms: u64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub api: String,
    pub entry: String,
    pub extensions: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub limits: Limits,
}

pub fn validate_manifest(bytes: &[u8]) -> Result<Manifest> {
    let schema: Value = serde_json::from_str(SCHEMA)?;
    let mut doc: Value = serde_json::from_slice(bytes)?;
    let validator = jsonschema::validator_for(&schema)?;
    if let Err(error) = validator.validate(&doc) {
        anyhow::bail!("manifest {}: {}", error.instance_path(), error);
    }
    semver::Version::parse(doc["version"].as_str().context("manifest version")?)?;
    for (key, spec) in schema["properties"]["limits"]["properties"]
        .as_object()
        .unwrap()
    {
        if doc["limits"][key].is_null() {
            doc["limits"][key] = spec["default"].clone();
        }
    }
    Ok(serde_json::from_value(doc)?)
}

pub fn scaffold(name: &str) -> Result<()> {
    let root = Path::new(name);
    let extension = name.rsplit('.').next().unwrap_or(name);
    let manifest = serde_json::to_vec_pretty(&json!({
        "id":name, "api":"motif:reader@1.0.0", "version":"0.1.0",
        "extensions":[extension], "entry":"reader.wasm",
        "inputs":["file.read-range"], "outputs":["fact"]
    }))?;
    validate_manifest(&manifest)?;
    fs::create_dir(root)?;
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("wit"))?;
    fs::write(root.join("manifest.json"), manifest)?;
    for (path, bytes) in [
        (
            "fixture.json",
            include_bytes!("../template/fixture.json").as_slice(),
        ),
        ("reader.wasm", include_bytes!("../template/reader.wasm")),
        ("Cargo.toml", include_bytes!("../template/Cargo.toml")),
        ("Cargo.lock", include_bytes!("../template/Cargo.lock")),
        ("src/lib.rs", include_bytes!("../template/src/lib.rs")),
        (
            "wit/reader.wit",
            include_bytes!("../../../sdk/wit/reader.wit"),
        ),
    ] {
        fs::write(root.join(path), bytes)?;
    }
    Ok(())
}

pub(crate) struct Package {
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

fn read(root: &Path, name: &str) -> Result<Vec<u8>> {
    let path = root.join(name);
    ensure!(
        path.symlink_metadata()
            .with_context(|| path.display().to_string())?
            .is_file(),
        "expected a regular file: {name}"
    );
    Ok(fs::read(path)?)
}

impl Package {
    pub fn load(root: &Path) -> Result<Self> {
        let bytes = read(root, "manifest.json")?;
        let manifest = validate_manifest(&bytes).context("invalid manifest.json")?;
        let files = BTreeMap::from([
            ("manifest.json".into(), bytes),
            ("fixture.json".into(), read(root, "fixture.json")?),
            (manifest.entry.clone(), read(root, &manifest.entry)?),
        ]);
        Ok(Self { manifest, files })
    }

    fn digests(&self) -> BTreeMap<&str, String> {
        self.files
            .iter()
            .map(|(name, bytes)| (name.as_str(), hex::encode(Sha256::digest(bytes))))
            .collect()
    }

    fn digest(&self) -> Result<String> {
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(
            &self.digests(),
        )?)))
    }
}

pub fn inspect(root: &Path) -> Result<Value> {
    let package = Package::load(root)?;
    Ok(json!({"manifest":package.manifest,"sha256":package.digest()?}))
}

/// The package identity covers the sorted path-to-digest map, without timestamps.
pub fn pack(root: &Path, out: &Path) -> Result<String> {
    let package = Package::load(root)?;
    let digest = package.digest()?;
    let files: BTreeMap<_, _> = package
        .files
        .iter()
        .map(|(name, bytes)| (name, STANDARD.encode(bytes)))
        .collect();
    let archive = json!({"sha256":digest,"digests":package.digests(),"files":files});
    let bytes = serde_json::to_vec(&archive)?;
    fs::File::create_new(out)?.write_all(&bytes)?;
    Ok(digest)
}
