//! Bridges `watch::reconcile` into `catalog::Catalog` and runs format readers
//! (`reader-flp`, `reader-gltf`, `query::wav`/`dsp`, text docs) with content-digest
//! caching for audio derivatives and conservative reference resolution.

use crate::Result;
use catalog::{AudioFeatures, Catalog, EdgeInput, EntryInput, FileStat, ObserveAction, SegmentInput};
use query::{decode_wav, peak_pyramid, timbre_vector, DIMENSIONS};
use reader_api::{BoundedReader, FileBoundedReader, ProbeResult, Reader, ReaderSettings};
use reader_flp::FlpReader;
use reader_gltf::GltfReader;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use watch::{
    reconcile, CatalogSink, KnownLocation, ObserveOutcome, ObservedFile, RootRecord, ScanCursor,
    ScanPolicy, ScanReport, VolumeProbe, WatchError,
};

pub fn classify_kind_from_path(relpath: &[u8]) -> &'static str {
    let s = String::from_utf8_lossy(relpath);
    let ext = s
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "wav" | "flac" | "mp3" | "ogg" | "aif" | "aiff" | "m4a" | "mid" | "midi" => "audio",
        "flp" | "prproj" | "als" | "rpp" => "project",
        "gltf" | "glb" | "blend" | "usd" | "usda" | "usdc" | "obj" | "fbx" => "3d",
        "mp4" | "mov" | "mkv" | "webm" | "avi" => "video",
        "psd" | "png" | "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "svg" | "exr" => "design",
        "pdf" | "md" | "txt" | "docx" | "pptx" | "xlsx" | "json" => "document",
        _ => "other",
    }
}

pub struct CatalogWatchSink<'a> {
    catalog: &'a Catalog,
}

impl<'a> CatalogWatchSink<'a> {
    pub fn new(catalog: &'a Catalog) -> Self {
        Self { catalog }
    }
}

impl CatalogSink for CatalogWatchSink<'_> {
    fn get_root(&self, root_id: &str) -> std::result::Result<RootRecord, WatchError> {
        let mut stmt = self
            .catalog
            .conn()
            .prepare_cached(
                "SELECT id, mount_path, volume_token, online, epoch FROM root WHERE id = ?1",
            )
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        stmt.query_row([root_id], |r| {
            let mount_path: Vec<u8> = r.get(1)?;
            let epoch: i64 = r.get(4)?;
            Ok(RootRecord {
                id: r.get(0)?,
                mount_path: PathBuf::from(String::from_utf8_lossy(&mount_path).into_owned()),
                volume_token: r.get(2)?,
                online: r.get(3)?,
                epoch: epoch as u64,
            })
        })
        .map_err(|e| WatchError::Catalog(e.to_string()))
    }

    fn set_root_online(&self, root_id: &str, online: bool) -> std::result::Result<(), WatchError> {
        self.catalog
            .set_root_online(root_id, online)
            .map_err(|e| WatchError::Catalog(e.to_string()))
    }

    fn list_live_locations(
        &self,
        root_id: &str,
    ) -> std::result::Result<Vec<KnownLocation>, WatchError> {
        let mut stmt = self
            .catalog
            .conn()
            .prepare_cached(
                "SELECT l.id, l.root_id, l.relpath, l.fs_key, l.live,
                        coalesce(h.size_bytes, 0), coalesce(h.mtime_ns, 0), h.digest
                 FROM location l
                 LEFT JOIN revision h ON h.id = l.head_rev
                 WHERE l.root_id = ?1 AND l.live = 1",
            )
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        let rows = stmt
            .query_map([root_id], |r| {
                Ok(KnownLocation {
                    id: r.get(0)?,
                    root_id: r.get(1)?,
                    relpath: r.get(2)?,
                    fs_key: r.get(3)?,
                    live: r.get(4)?,
                    size_bytes: r.get(5)?,
                    mtime_ns: r.get(6)?,
                    digest: r.get(7)?,
                })
            })
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| WatchError::Catalog(e.to_string()))
    }

    fn observe_file(
        &self,
        root_id: &str,
        file: &ObservedFile,
    ) -> std::result::Result<ObserveOutcome, WatchError> {
        let entry = EntryInput {
            relpath: file.relpath.clone(),
            fs_key: file.fs_key.clone(),
            kind: Some(classify_kind_from_path(&file.relpath).to_string()),
        };
        let stat = FileStat {
            bytes: file.bytes,
            mtime_ns: file.mtime_ns,
            digest: file.digest.clone(),
            observed_ns: file.observed_ns,
            metadata_json: None,
        };
        let res = self
            .catalog
            .observe(root_id, &entry, &stat)
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        Ok(match res.action {
            ObserveAction::Created | ObserveAction::Reappeared => ObserveOutcome::Created,
            ObserveAction::Unchanged => ObserveOutcome::Unchanged,
            ObserveAction::Moved => ObserveOutcome::Moved,
            ObserveAction::Overwritten => ObserveOutcome::Overwritten,
        })
    }

    fn observe_move(
        &self,
        root_id: &str,
        source_id: &str,
        file: &ObservedFile,
    ) -> std::result::Result<ObserveOutcome, WatchError> {
        let old = self
            .catalog
            .get_location(source_id)
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        let entry = EntryInput {
            relpath: file.relpath.clone(),
            fs_key: file.fs_key.clone(),
            kind: Some(classify_kind_from_path(&file.relpath).to_string()),
        };
        let stat = FileStat {
            bytes: file.bytes,
            mtime_ns: file.mtime_ns,
            digest: file.digest.clone(),
            observed_ns: file.observed_ns,
            metadata_json: None,
        };
        let res = self
            .catalog
            .observe_move(root_id, &old.relpath, &entry, &stat)
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        Ok(match res.action {
            ObserveAction::Moved => ObserveOutcome::Moved,
            ObserveAction::Overwritten => ObserveOutcome::Overwritten,
            ObserveAction::Unchanged => ObserveOutcome::Unchanged,
            ObserveAction::Created | ObserveAction::Reappeared => ObserveOutcome::Created,
        })
    }

    fn observe_batch(
        &self,
        root_id: &str,
        files: &[ObservedFile],
    ) -> std::result::Result<Vec<ObserveOutcome>, WatchError> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let mut items = Vec::with_capacity(files.len());
        for file in files {
            items.push((
                EntryInput {
                    relpath: file.relpath.clone(),
                    fs_key: file.fs_key.clone(),
                    kind: Some(classify_kind_from_path(&file.relpath).to_string()),
                },
                FileStat {
                    bytes: file.bytes,
                    mtime_ns: file.mtime_ns,
                    digest: file.digest.clone(),
                    observed_ns: file.observed_ns,
                    metadata_json: None,
                },
            ));
        }
        let results = self
            .catalog
            .observe_batch(root_id, &items)
            .map_err(|e| WatchError::Catalog(e.to_string()))?;
        Ok(results
            .into_iter()
            .map(|res| match res.action {
                ObserveAction::Created | ObserveAction::Reappeared => ObserveOutcome::Created,
                ObserveAction::Unchanged => ObserveOutcome::Unchanged,
                ObserveAction::Moved => ObserveOutcome::Moved,
                ObserveAction::Overwritten => ObserveOutcome::Overwritten,
            })
            .collect())
    }

    fn mark_location_deleted(&self, loc_id: &str) -> std::result::Result<(), WatchError> {
        self.catalog
            .mark_location_deleted(loc_id)
            .map_err(|e| WatchError::Catalog(e.to_string()))
    }

    fn mark_location_permission_denied(&self, loc_id: &str) -> std::result::Result<(), WatchError> {
        self.catalog
            .mark_location_permission_denied(loc_id)
            .map_err(|e| WatchError::Catalog(e.to_string()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexSummary {
    pub scan: ScanReport,
    pub audio_analyzed: usize,
    pub flp_parsed: usize,
    pub gltf_parsed: usize,
    pub docs_indexed: usize,
    pub edges_recorded: usize,
}

fn normalize_rel(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let replaced = path.replace('\\', "/");
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn resolve_candidate_location(
    source_relpath: &str,
    raw_ref: &str,
    by_rel_lower: &HashMap<String, String>,
    by_name_lower: &HashMap<String, Vec<String>>,
) -> Option<String> {
    let cleaned = raw_ref.trim().replace('\\', "/");
    if cleaned.is_empty() || cleaned.starts_with("data:") {
        return None;
    }
    // 1. Project-relative resolution
    let parent = Path::new(source_relpath)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let joined = if parent.is_empty() {
        normalize_rel(&cleaned)
    } else {
        normalize_rel(&format!("{parent}/{cleaned}"))
    };
    if let Some(id) = by_rel_lower.get(&joined.to_ascii_lowercase()) {
        return Some(id.clone());
    }
    // 2. Root-relative resolution
    let stripped = normalize_rel(cleaned.trim_start_matches('/'));
    if let Some(id) = by_rel_lower.get(&stripped.to_ascii_lowercase()) {
        return Some(id.clone());
    }
    // 3. Unique basename match within the same root (only if unambiguous!)
    let basename = Path::new(&cleaned)
        .components()
        .next_back()
        .and_then(|c| match c {
            Component::Normal(os) => os.to_str(),
            _ => None,
        })
        .map(|s| s.to_ascii_lowercase())?;
    if let Some(matches) = by_name_lower.get(&basename) {
        if matches.len() == 1 {
            return Some(matches[0].clone());
        }
    }
    None
}

pub fn encode_timbre_bytes(values: &[f32; DIMENSIONS]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DIMENSIONS * 4);
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn decode_timbre_bytes(bytes: &[u8]) -> Option<[f32; DIMENSIONS]> {
    if bytes.len() != DIMENSIONS * 4 {
        return None;
    }
    let mut out = [0f32; DIMENSIONS];
    for (i, chunk) in bytes.chunks_exact(4).enumerate() {
        out[i] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    Some(out)
}

/// Reconcile a root on disk and run Milestone A readers (WAV/DSP, FLP, glTF, text).
pub fn index_root_full(
    catalog: &Catalog,
    root_id: &str,
    probe: &dyn VolumeProbe,
    policy: &ScanPolicy,
) -> Result<IndexSummary> {
    let sink = CatalogWatchSink::new(catalog);
    let root = sink.get_root(root_id)?;
    let cursor = ScanCursor {
        root_id: root.id.clone(),
        epoch: root.epoch,
        dirty_subtrees: vec![],
        overflowed: true,
        last_scan_ns: None,
    };
    let report = reconcile(&root, &cursor, &sink, probe, policy)?;
    if report.root_offline || report.volume_mismatch {
        return Ok(IndexSummary {
            scan: report,
            audio_analyzed: 0,
            flp_parsed: 0,
            gltf_parsed: 0,
            docs_indexed: 0,
            edges_recorded: 0,
        });
    }

    // Build lookup maps for conservative reference resolution inside this root.
    let mut live_items: Vec<(String, String, Vec<u8>, String, Option<String>)> = Vec::new();
    {
        let mut stmt = catalog.conn().prepare_cached(
            "SELECT l.id, h.id, l.relpath, l.ext, h.digest
             FROM location l
             JOIN revision h ON h.id = l.head_rev
             WHERE l.root_id = ?1 AND l.live = 1",
        )?;
        let rows = stmt.query_map([root_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            live_items.push(row?);
        }
    }

    let mut by_rel_lower: HashMap<String, String> = HashMap::new();
    let mut by_name_lower: HashMap<String, Vec<String>> = HashMap::new();
    for (loc_id, _, relpath, _, _) in &live_items {
        let rel_str = normalize_rel(&String::from_utf8_lossy(relpath));
        by_rel_lower.insert(rel_str.to_ascii_lowercase(), loc_id.clone());
        if let Some(name) = rel_str.rsplit('/').next() {
            by_name_lower
                .entry(name.to_ascii_lowercase())
                .or_default()
                .push(loc_id.clone());
        }
    }

    let flp_reader = FlpReader;
    let gltf_reader = GltfReader;
    let settings = ReaderSettings::default();

    let mut audio_analyzed = 0usize;
    let mut flp_parsed = 0usize;
    let mut gltf_parsed = 0usize;
    let mut docs_indexed = 0usize;
    let mut edges_recorded = 0usize;

    for (_loc_id, rev_id, relpath, ext, digest) in &live_items {
        let rel_str = String::from_utf8_lossy(relpath).into_owned();
        let full_path = root.mount_path.join(&rel_str);
        if !full_path.is_file() {
            continue;
        }
        let ext_lower = ext.to_ascii_lowercase();

        // Always index filename + stem as a searchable segment (idempotent per rev/recipe)
        let display_name = Path::new(&rel_str)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_str.clone());
        let _ = catalog.replace_segments_for_recipe(
            rev_id,
            "filename.v1",
            &[SegmentInput {
                kind: "name",
                locator: "path",
                summary: &format!("{} {}", display_name, rel_str.replace(['/', '\\', '_', '-'], " ")),
                metadata_json: "{}",
            }],
        );

        // 1. WAV decoding + peak pyramid + 90-d DSP timbre (deduplicated by content digest!)
        if ext_lower == "wav" {
            if let Some(dig) = digest {
                let already = catalog.get_audio_features(dig)?.is_some();
                if !already {
                    if let Ok(decoded) = decode_wav(&full_path) {
                        let peaks = peak_pyramid(&decoded.mono);
                        let timbre = timbre_vector(&decoded.mono, decoded.info.sample_rate);
                        let peaks_json = serde_json::to_string(&json!({
                            "bars_64": peaks.bars_64,
                            "bars_200": peaks.bars_200,
                        }))?;
                        catalog.upsert_audio_features(&AudioFeatures {
                            digest: dig.clone(),
                            sample_rate: decoded.info.sample_rate,
                            channels: decoded.info.channels,
                            bit_depth: decoded.info.bit_depth,
                            duration_ms: decoded.info.duration_ms,
                            bpm: None,
                            musical_key: None,
                            loudness_lufs: Some(decoded.info.loudness_lufs_approx as f64),
                            peaks_json,
                            timbre_vec: Some(encode_timbre_bytes(&timbre.values)),
                        })?;
                        audio_analyzed += 1;
                    }
                }
            }
        }

        // 2. FL Studio project (.flp / zipped .zip)
        if ext_lower == "flp" || ext_lower == "zip" {
            if let Ok(mut reader) = FileBoundedReader::open(&full_path) {
                let prefix_len = (reader.len().min(64)) as usize;
                if let Ok(prefix) = reader.read_at(0, prefix_len) {
                    if !matches!(flp_reader.probe(&prefix, reader.len()), ProbeResult::Unsupported) {
                        if let Ok(mut fresh) = FileBoundedReader::open(&full_path) {
                            let batch = flp_reader.extract(&mut fresh, &settings);
                            if !batch.facts.is_empty() || !batch.references.is_empty() {
                                persist_reader_batch(
                                    catalog,
                                    rev_id,
                                    &rel_str,
                                    "reader.flp",
                                    &batch,
                                    &by_rel_lower,
                                    &by_name_lower,
                                    &mut edges_recorded,
                                )?;
                                flp_parsed += 1;
                            }
                        }
                    }
                }
            }
        }

        // 3. glTF / GLB 3D scene
        if ext_lower == "gltf" || ext_lower == "glb" {
            if let Ok(mut reader) = FileBoundedReader::open(&full_path) {
                let prefix_len = (reader.len().min(512)) as usize;
                if let Ok(prefix) = reader.read_at(0, prefix_len) {
                    if matches!(gltf_reader.probe(&prefix, reader.len()), ProbeResult::Recognized) {
                        if let Ok(mut fresh) = FileBoundedReader::open(&full_path) {
                            let batch = gltf_reader.extract(&mut fresh, &settings);
                            persist_reader_batch(
                                catalog,
                                rev_id,
                                &rel_str,
                                "reader.gltf",
                                &batch,
                                &by_rel_lower,
                                &by_name_lower,
                                &mut edges_recorded,
                            )?;
                            gltf_parsed += 1;
                        }
                    }
                }
            }
        }

        // 4. Plain text / Markdown documents (bounded read <= 256 KiB)
        if ext_lower == "md" || ext_lower == "txt" {
            if let Ok(bytes) = fs::read(&full_path) {
                let slice = &bytes[..bytes.len().min(256 * 1024)];
                let text = String::from_utf8_lossy(slice);
                let mut segs: Vec<(String, String)> = Vec::new();
                for (idx, para) in text.split("\n\n").enumerate() {
                    let trimmed = para.trim();
                    if !trimmed.is_empty() {
                        segs.push((format!("para:{}", idx + 1), trimmed.to_string()));
                    }
                }
                let inputs: Vec<SegmentInput<'_>> = segs
                    .iter()
                    .map(|(loc, txt)| SegmentInput {
                        kind: "text",
                        locator: loc.as_str(),
                        summary: txt.as_str(),
                        metadata_json: "{}",
                    })
                    .collect();
                if !inputs.is_empty() {
                    catalog.replace_segments_for_recipe(rev_id, "reader.text.v1", &inputs)?;
                    docs_indexed += 1;
                }
            }
        }
    }

    Ok(IndexSummary {
        scan: report,
        audio_analyzed,
        flp_parsed,
        gltf_parsed,
        docs_indexed,
        edges_recorded,
    })
}

#[allow(clippy::too_many_arguments)]
fn persist_reader_batch(
    catalog: &Catalog,
    rev_id: &str,
    rel_str: &str,
    origin: &str,
    batch: &reader_api::ExtractionBatch,
    by_rel_lower: &HashMap<String, String>,
    by_name_lower: &HashMap<String, Vec<String>>,
    edges_recorded: &mut usize,
) -> Result<()> {
    // Merge extracted facts into revision.metadata_json
    let current_meta: String = catalog.conn().query_row(
        "SELECT metadata_json FROM revision WHERE id = ?1",
        [rev_id],
        |r| r.get(0),
    )?;
    let mut map: Map<String, Value> = serde_json::from_str(&current_meta).unwrap_or_default();
    for fact in &batch.facts {
        map.insert(fact.key.clone(), fact.value.clone());
    }
    // Expose friendly display aliases for the 3D & FLP panels while preserving canonical keys.
    if let Some(v) = map.get("gltf.node_names").cloned() {
        map.insert("nodes".into(), v);
    }
    if let Some(v) = map.get("gltf.material_names").cloned() {
        map.insert("materials".into(), v);
    }
    if let Some(v) = map.get("gltf.triangle_count").cloned() {
        map.insert("triangle_count".into(), v);
    }
    if let (Some(Value::Array(lo)), Some(Value::Array(hi))) = (
        map.get("gltf.bounds_min"),
        map.get("gltf.bounds_max"),
    ) {
        if lo.len() == 3 && hi.len() == 3 {
            let dx = hi[0].as_f64().unwrap_or(0.0) - lo[0].as_f64().unwrap_or(0.0);
            let dy = hi[1].as_f64().unwrap_or(0.0) - lo[1].as_f64().unwrap_or(0.0);
            let dz = hi[2].as_f64().unwrap_or(0.0) - lo[2].as_f64().unwrap_or(0.0);
            map.insert(
                "bounds".into(),
                Value::String(format!("{dx:.1} × {dy:.1} × {dz:.1} m")),
            );
        }
    }
    map.insert(
        "reader_status".into(),
        serde_json::to_value(&batch.status).unwrap_or(Value::Null),
    );
    catalog.conn().execute(
        "UPDATE revision SET metadata_json = ?1 WHERE id = ?2",
        params![serde_json::to_string(&map)?, rev_id],
    )?;

    // Persist segments idempotently
    let seg_inputs: Vec<(String, String, String, String)> = batch
        .segments
        .iter()
        .map(|s| {
            (
                s.kind.clone(),
                s.locator.clone(),
                s.summary.clone(),
                s.metadata.to_string(),
            )
        })
        .collect();
    let borrowed: Vec<SegmentInput<'_>> = seg_inputs
        .iter()
        .map(|(k, l, s, m)| SegmentInput {
            kind: k.as_str(),
            locator: l.as_str(),
            summary: s.as_str(),
            metadata_json: m.as_str(),
        })
        .collect();
    let recipe = format!("{origin}@{}", batch.reader_version);
    catalog.replace_segments_for_recipe(rev_id, &recipe, &borrowed)?;

    // Replace reader-owned edges for this revision (preserve manual/exported_from edges!)
    catalog.conn().execute(
        "DELETE FROM edge WHERE src = ?1 AND origin = ?2 AND status = 'recorded' AND verb = 'references'",
        params![rev_id, origin],
    )?;
    for r in &batch.references {
        let resolved = resolve_candidate_location(rel_str, &r.raw, by_rel_lower, by_name_lower);
        let status = if r.uncertain { "inferred" } else { "recorded" };
        let evidence = format!("{}:{}", r.role, r.anchor);
        catalog.record_edge(&EdgeInput {
            src: rev_id,
            verb: "references",
            target_loc: resolved.as_deref(),
            target_rev: None,
            raw_ref: Some(&r.raw),
            origin,
            evidence: &evidence,
            anchor: &r.anchor,
            status,
        })?;
        *edges_recorded += 1;
    }
    Ok(())
}
