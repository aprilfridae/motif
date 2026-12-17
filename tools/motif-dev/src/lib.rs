mod package;
use anyhow::{Context, Result, ensure};
use package::Package;
pub use package::{Limits, Manifest, inspect, pack, scaffold, validate_manifest};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, Instant},
};
use wasmtime::{
    Config, Engine, Store, StoreLimits, StoreLimitsBuilder,
    component::{Component, HasSelf, Linker},
};

wasmtime::component::bindgen!({
    path: "../../sdk/wit",
    world: "reader",
    additional_derives: [serde::Serialize,serde::Deserialize],
});
use motif::reader::{
    host_io::{Host, ReadError},
    types::*,
};
const MIB: usize = 1024 * 1024;

struct HostState {
    input: Vec<u8>,
    remaining: usize,
    denied: Option<&'static str>,
    limits: StoreLimits,
}

impl HostState {
    fn new(input: &[u8], limits: &Limits) -> Self {
        Self {
            input: input.to_vec(),
            remaining: limits.max_read_mib * MIB,
            denied: None,
            limits: StoreLimitsBuilder::new()
                .memory_size(limits.max_memory_mib * MIB)
                .memories(1)
                .build(),
        }
    }
}

impl motif::reader::types::Host for HostState {}

impl Host for HostState {
    fn file_length(&mut self) -> u64 {
        self.input.len() as u64
    }

    fn read_at(&mut self, offset: u64, length: u32) -> Result<Vec<u8>, ReadError> {
        if offset
            .checked_add(u64::from(length))
            .is_none_or(|end| end > self.file_length())
        {
            self.denied = Some("out-of-bounds read");
            return Err(ReadError::OutOfBounds);
        }
        let Some(left) = self.remaining.checked_sub(length as usize) else {
            self.denied = Some("aggregate read limit");
            return Err(ReadError::Limit);
        };
        self.remaining = left;
        let start = offset as usize;
        Ok(self.input[start..start + length as usize].to_vec())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Text(String),
    Bytes(Vec<u8>),
}

impl Input {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    input: Input,
    expected: Value,
    malformed: Input,
    truncated: Input,
    checks: Vec<String>,
}

// Keep key ordering stable even when a parent workspace enables preserve_order.
fn canonical(mut value: Value) -> Result<Vec<u8>> {
    value.sort_all_objects();
    Ok(serde_json::to_vec(&value)?)
}

fn validate_batch(batch: &ExtractionBatch, manifest: &Manifest, len: u64) -> Result<Vec<u8>> {
    let mut ids = HashSet::new();
    let mut record = |kind: &str, id: &str| -> Result<()> {
        ensure!(
            manifest.outputs.iter().any(|out| out == kind),
            "undeclared output {kind}"
        );
        ensure!(
            !id.trim().is_empty() && ids.insert(id.to_string()),
            "empty or duplicate record ID: {id}"
        );
        ensure!(
            ids.len() <= manifest.limits.max_records as usize,
            "record limit exceeded"
        );
        Ok(())
    };
    for fact in &batch.facts {
        record("fact", &fact.id)?;
        check_tag(&fact.key)?;
        ensure!(
            fact.confidence.is_finite() && (0.0..=1.0).contains(&fact.confidence),
            "confidence must be finite in [0,1]"
        );
    }
    for reference in &batch.references {
        record("reference", &reference.id)?;
        check_tag(&reference.role)?;
    }
    for segment in &batch.segments {
        record("segment", &segment.id)?;
        ensure!(
            segment.start.is_finite() && segment.end.is_finite() && segment.start <= segment.end,
            "invalid or nonfinite segment"
        );
    }
    for preview in &batch.previews {
        record("preview-request", &preview.id)?;
        ensure!(
            preview
                .offset
                .checked_add(preview.length.into())
                .is_some_and(|end| end <= len),
            "preview out-of-bounds"
        );
    }
    let canonical = canonical(serde_json::to_value(batch)?)?;
    ensure!(
        canonical.len() <= manifest.limits.max_output_mib * MIB,
        "output limit exceeded"
    );
    Ok(canonical)
}

fn check_tag(tag: &str) -> Result<()> {
    ensure!(
        !tag.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|s| matches!(s, "proof" | "receipt" | "receipts" | "proofs")),
        "reserved proof or receipt type"
    );
    Ok(())
}

fn check_bounds(limits: &Limits) -> Result<()> {
    let mut host = HostState::new(b"xy", limits);
    ensure!(
        matches!(host.read_at(2, 1), Err(ReadError::OutOfBounds)),
        "accepted out-of-bounds read"
    );
    ensure!(
        matches!(host.read_at(u64::MAX, 1), Err(ReadError::OutOfBounds)),
        "accepted overflowing read"
    );
    host.remaining = 2;
    ensure!(
        host.read_at(0, 1).is_ok() && matches!(host.read_at(0, 2), Err(ReadError::Limit)),
        "aggregate read limit not enforced"
    );
    Ok(())
}

struct Runner {
    engine: Engine,
    component: Component,
    linker: Linker<HostState>,
}

impl Runner {
    fn new(bytes: &[u8]) -> Result<Self> {
        let mut config = Config::new();
        config
            .consume_fuel(true)
            .epoch_interruption(true)
            .cranelift_opt_level(wasmtime::OptLevel::None);
        let engine = Engine::new(&config)?;
        let component = Component::from_binary(&engine, bytes)?;
        for (name, _) in component.component_type().imports(&engine) {
            ensure!(
                matches!(
                    name,
                    "motif:reader/host-io@1.0.0" | "motif:reader/types@1.0.0"
                ),
                "undeclared import: {name}"
            );
        }
        let mut linker = Linker::new(&engine);
        Reader::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)?;
        Ok(Self {
            engine,
            component,
            linker,
        })
    }

    fn run(&self, manifest: &Manifest, input: &[u8], valid: bool) -> Result<Vec<u8>> {
        let limits = &manifest.limits;
        let mut store = Store::new(&self.engine, HostState::new(input, limits));
        store.limiter(|state| &mut state.limits);
        store.set_fuel(20_000_000)?;
        store.set_epoch_deadline(1);
        let timeout = Duration::from_millis(limits.timeout_ms);
        let start = Instant::now();
        let (cancel, rx) = std::sync::mpsc::channel::<()>();
        let engine = self.engine.clone();
        let timer = std::thread::spawn(move || {
            if matches!(
                rx.recv_timeout(timeout),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                engine.increment_epoch();
            }
        });
        let reader = Reader::instantiate(&mut store, &self.component, &self.linker)
            .map_err(anyhow::Error::from)
            .context("component imports or exports")?;
        let prefix = &input[..input.len().min(64 * 1024)];
        let probe = reader.call_probe(&mut store, prefix, input.len() as u64)?;
        ensure!(
            !valid || !matches!(probe, ProbeResult::Unsupported),
            "probe rejected valid input"
        );
        let settings = ReaderSettings {
            max_read_bytes: (limits.max_read_mib * MIB) as u64,
            max_output_bytes: (limits.max_output_mib * MIB) as u64,
            max_records: limits.max_records,
        };
        let extract = |store: &mut Store<HostState>| -> Result<Vec<u8>> {
            let batch = reader.call_extract(&mut *store, settings)?;
            if let Some(reason) = store.data().denied {
                anyhow::bail!("{reason}");
            }
            ensure!(
                valid
                    || matches!(
                        batch.status,
                        CompletionStatus::Partial | CompletionStatus::Quarantined
                    ),
                "malformed or truncated input must be Partial or Quarantined"
            );
            validate_batch(&batch, manifest, input.len() as u64)
        };
        let output = extract(&mut store)?;
        if valid {
            // Keep guest globals alive to catch counters and other stateful results.
            store.data_mut().remaining = limits.max_read_mib * MIB;
            store.set_fuel(20_000_000)?;
            ensure!(output == extract(&mut store)?, "nondeterministic output");
        }
        drop(cancel);
        timer.join().map_err(|_| anyhow::anyhow!("timer failed"))?;
        ensure!(start.elapsed() <= timeout, "reader timed out");
        Ok(output)
    }
}

pub fn conformance(root: &Path) -> Result<()> {
    let package = Package::load(root)?;
    let manifest = &package.manifest;
    let fixture: Fixture =
        serde_json::from_slice(&package.files["fixture.json"]).context("fixture.json")?;
    for check in [
        "out-of-bounds",
        "aggregate-limit",
        "determinism",
        "malformed",
        "truncated",
    ] {
        ensure!(
            fixture.checks.iter().any(|s| s == check),
            "missing check {check}"
        );
    }
    ensure!(
        fixture
            .input
            .as_bytes()
            .starts_with(fixture.truncated.as_bytes())
            && fixture.truncated.as_bytes().len() < fixture.input.as_bytes().len(),
        "invalid truncated sample"
    );
    check_bounds(&manifest.limits)?;
    let runner = Runner::new(&package.files[&manifest.entry])?;
    let output = runner.run(manifest, fixture.input.as_bytes(), true)?;
    ensure!(
        output == canonical(fixture.expected)?,
        "expected batch mismatch, got {}",
        String::from_utf8_lossy(&output)
    );
    runner
        .run(manifest, fixture.malformed.as_bytes(), false)
        .context("malformed")?;
    runner
        .run(manifest, fixture.truncated.as_bytes(), false)
        .context("truncated")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Manifest {
        validate_manifest(include_bytes!("../../../sdk/fixtures/gltf/manifest.json")).unwrap()
    }

    fn batch() -> ExtractionBatch {
        let fixture: Fixture =
            serde_json::from_str(include_str!("../../../sdk/fixtures/gltf/fixture.json")).unwrap();
        serde_json::from_value(fixture.expected).unwrap()
    }

    #[test]
    fn template_matches_contract() {
        assert_eq!(
            include_str!("../template/wit/reader.wit"),
            include_str!("../../../sdk/wit/reader.wit")
        );
    }

    #[test]
    fn schema_defaults_and_partial_overrides() {
        let mut doc = serde_json::to_value(manifest()).unwrap();
        assert_eq!(
            doc["limits"],
            json!({"max_memory_mib":64,"max_read_mib":16,"max_output_mib":8,"max_records":10000,"timeout_ms":2000})
        );
        doc["limits"] = json!({"max_read_mib":1});
        doc["version"] = json!("1.0.0-beta.1+build.42");
        let limits = validate_manifest(&serde_json::to_vec(&doc).unwrap())
            .unwrap()
            .limits;
        assert_eq!(limits.max_read_mib, 1);
        assert_eq!(limits.timeout_ms, 2000);
        doc.as_object_mut().unwrap().remove("inputs");
        assert!(validate_manifest(&serde_json::to_vec(&doc).unwrap()).is_err());
    }

    #[test]
    fn bounds_and_aggregate_reads_are_independent() {
        let mut limits = manifest().limits;
        limits.max_read_mib = 1;
        let mut host = HostState::new(&vec![3; MIB + 1], &limits);
        assert!(matches!(
            host.read_at(u64::MAX, 1),
            Err(ReadError::OutOfBounds)
        ));
        assert!(matches!(
            host.read_at(0, MIB as u32 + 1),
            Err(ReadError::Limit)
        ));
        assert_eq!(host.read_at(0, 1).unwrap(), [3]);
        assert!(matches!(host.read_at(0, MIB as u32), Err(ReadError::Limit)));
        assert!(host.read_at(0, MIB as u32 - 1).is_ok());
        assert!(host.read_at((MIB + 1) as u64, 0).is_ok());
        assert!(matches!(host.read_at(0, 1), Err(ReadError::Limit)));
    }

    #[test]
    fn reject_cross_kind_duplicates_and_reserved_roles() {
        let mut batch = batch();
        batch.references[0].id = batch.facts[0].id.clone();
        assert!(validate_batch(&batch, &manifest(), 10).is_err());
        batch.references[0].id = "link".into();
        batch.references[0].role = "Host-Proof".into();
        assert!(validate_batch(&batch, &manifest(), 10).is_err());
    }

    #[test]
    fn record_and_serialized_output_limits() {
        let mut manifest = manifest();
        let mut batch = batch();
        manifest.limits.max_records = 2;
        assert!(validate_batch(&batch, &manifest, 10).is_err());
        manifest.limits.max_records = 3;
        manifest.limits.max_output_mib = 1;
        assert!(validate_batch(&batch, &manifest, 10).is_ok());
        batch.facts[0].value = "a".repeat(MIB);
        assert!(validate_batch(&batch, &manifest, 10).is_err());
    }

    #[test]
    fn finite_segments_and_preview_ranges() {
        let mut manifest = manifest();
        manifest
            .outputs
            .extend(["segment".into(), "preview-request".into()]);
        let mut batch = batch();
        batch.segments.push(SegmentDraft {
            id: "clip".into(),
            anchor: "/".into(),
            label: "clip".into(),
            start: 0.0,
            end: f64::INFINITY,
            unit: "seconds".into(),
        });
        assert!(validate_batch(&batch, &manifest, 10).is_err());
        batch.segments[0].end = 1.0;
        batch.previews.push(PreviewRequest {
            id: "image".into(),
            anchor: "/".into(),
            media_type: "image/png".into(),
            offset: u64::MAX,
            length: 2,
        });
        assert!(validate_batch(&batch, &manifest, 10).is_err());
        batch.previews[0].offset = 8;
        assert!(validate_batch(&batch, &manifest, 10).is_ok());
    }
}
