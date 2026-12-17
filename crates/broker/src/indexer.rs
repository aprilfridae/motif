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
        "pdf" | "md" | "txt" | "lrc" | "srt" | "vtt" | "docx" | "pptx" | "xlsx" | "json" => "document",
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

        // Always index filename + split words + media-kind synonyms as a searchable segment
        let display_name = Path::new(&rel_str)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_str.clone());
        let kind_str = classify_kind_from_path(relpath);
        let kind_aliases = match kind_str {
            "audio" => "song audio track music beat sound sample",
            "project" => "song project beat track daw session",
            "video" => "video clip movie footage",
            "3d" => "3d model mesh scene",
            "design" => "image photo design artwork cover texture",
            "document" => "document text notes lyrics",
            _ => "",
        };
        let split_name = split_identifier_words(&format!("{display_name} {rel_str}"));
        let _ = catalog.replace_segments_for_recipe(
            rev_id,
            "filename.v1",
            &[SegmentInput {
                kind: "name",
                locator: "path",
                summary: &format!("{display_name} {split_name} {kind_aliases}"),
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

        // 4. Embedded audio tags & lyrics (ID3v2 for MP3, Vorbis comments for FLAC, RIFF INFO for WAV)
        if matches!(ext_lower.as_str(), "mp3" | "flac" | "wav") {
            if let Some((tag_fields, lyric_lines)) = extract_audio_tags(&full_path, &ext_lower) {
                let mut segs: Vec<(&'static str, String, String)> = Vec::new();
                if !tag_fields.is_empty() {
                    let summary = tag_fields
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    segs.push(("metadata", "tags".into(), summary));
                    // Merge into revision metadata_json
                    if let Ok(current_meta) = catalog.conn().query_row::<String, _, _>(
                        "SELECT metadata_json FROM revision WHERE id = ?1",
                        [rev_id],
                        |r| r.get(0),
                    ) {
                        let mut map: Map<String, Value> =
                            serde_json::from_str(&current_meta).unwrap_or_default();
                        for (k, v) in &tag_fields {
                            map.insert(k.clone(), Value::String(v.clone()));
                        }
                        let _ = catalog.conn().execute(
                            "UPDATE revision SET metadata_json = ?1 WHERE id = ?2",
                            params![serde_json::to_string(&map)?, rev_id],
                        );
                    }
                }
                for (idx, line) in lyric_lines.into_iter().take(200).enumerate() {
                    segs.push(("lyrics", format!("line:{}", idx + 1), line));
                }
                if !segs.is_empty() {
                    let inputs: Vec<SegmentInput<'_>> = segs
                        .iter()
                        .map(|(k, l, s)| SegmentInput {
                            kind: k,
                            locator: l.as_str(),
                            summary: s.as_str(),
                            metadata_json: "{}",
                        })
                        .collect();
                    let _ = catalog.replace_segments_for_recipe(rev_id, "reader.tags.v1", &inputs);
                }
            }
        }

        // 5. Plain text / Markdown / Lyrics (.lrc, .srt, .vtt) documents (bounded read <= 256 KiB)
        if matches!(ext_lower.as_str(), "md" | "txt" | "lrc" | "srt" | "vtt") {
            if let Ok(bytes) = fs::read(&full_path) {
                let slice = &bytes[..bytes.len().min(256 * 1024)];
                let text = String::from_utf8_lossy(slice);
                let is_lyrics = matches!(ext_lower.as_str(), "lrc" | "srt" | "vtt");
                let mut segs: Vec<(String, String)> = Vec::new();
                if is_lyrics {
                    for (idx, line) in text.lines().enumerate() {
                        let cleaned = strip_lrc_timestamps(line);
                        if !cleaned.is_empty() && !cleaned.chars().all(|c| c.is_ascii_digit()) && !cleaned.contains("-->") {
                            segs.push((format!("line:{}", idx + 1), cleaned));
                        }
                    }
                } else {
                    for (idx, para) in text.split("\n\n").enumerate() {
                        let trimmed = para.trim();
                        if !trimmed.is_empty() {
                            segs.push((format!("para:{}", idx + 1), trimmed.to_string()));
                        }
                    }
                }
                let seg_kind = if is_lyrics { "lyrics" } else { "text" };
                let inputs: Vec<SegmentInput<'_>> = segs
                    .iter()
                    .map(|(loc, txt)| SegmentInput {
                        kind: seg_kind,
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

fn split_identifier_words(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut prev: Option<char> = None;
    for ch in s.chars() {
        if matches!(ch, '/' | '\\' | '_' | '-' | '.' | '(' | ')' | '[' | ']') {
            out.push(' ');
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev {
            if p.is_ascii_lowercase() && ch.is_ascii_uppercase() {
                out.push(' ');
            } else if p.is_ascii_alphabetic() && ch.is_ascii_digit() {
                out.push(' ');
            } else if p.is_ascii_digit() && ch.is_ascii_alphabetic() {
                out.push(' ');
            }
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}

fn strip_lrc_timestamps(line: &str) -> String {
    let mut rest = line.trim();
    while rest.starts_with('[') {
        if let Some(end) = rest.find(']') {
            rest = rest[end + 1..].trim();
        } else {
            break;
        }
    }
    rest.to_string()
}

fn read_prefix(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn decode_id3_text(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let enc = raw[0];
    let body = &raw[1..];
    match enc {
        0 => body
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| b as char)
            .collect::<String>(),
        1 | 2 => {
            let (le, data) = if body.len() >= 2 && body[0] == 0xFF && body[1] == 0xFE {
                (true, &body[2..])
            } else if body.len() >= 2 && body[0] == 0xFE && body[1] == 0xFF {
                (false, &body[2..])
            } else {
                (enc == 1, body)
            };
            let u16s: Vec<u16> = data
                .chunks_exact(2)
                .map(|c| {
                    if le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .take_while(|&u| u != 0)
                .collect();
            String::from_utf16_lossy(&u16s)
        }
        3 => String::from_utf8_lossy(body)
            .trim_end_matches('\0')
            .to_string(),
        _ => String::from_utf8_lossy(raw)
            .trim_end_matches('\0')
            .to_string(),
    }
}

fn extract_audio_tags(path: &Path, ext: &str) -> Option<(Vec<(String, String)>, Vec<String>)> {
    let bytes = read_prefix(path, 256 * 1024)?;
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut lyrics: Vec<String> = Vec::new();

    if ext == "mp3" && bytes.len() > 10 && &bytes[0..3] == b"ID3" {
        let ver = bytes[3];
        let tag_size = (((bytes[6] & 0x7F) as usize) << 21)
            | (((bytes[7] & 0x7F) as usize) << 14)
            | (((bytes[8] & 0x7F) as usize) << 7)
            | ((bytes[9] & 0x7F) as usize);
        let end = (10 + tag_size).min(bytes.len());
        let mut pos = 10;
        while pos + 10 <= end {
            let id = &bytes[pos..pos + 4];
            if id[0] == 0 {
                break;
            }
            let frame_size = if ver == 4 {
                (((bytes[pos + 4] & 0x7F) as usize) << 21)
                    | (((bytes[pos + 5] & 0x7F) as usize) << 14)
                    | (((bytes[pos + 6] & 0x7F) as usize) << 7)
                    | ((bytes[pos + 7] & 0x7F) as usize)
            } else {
                u32::from_be_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
                    as usize
            };
            pos += 10;
            if frame_size == 0 || pos + frame_size > end {
                break;
            }
            let body = &bytes[pos..pos + frame_size];
            pos += frame_size;
            match id {
                b"TIT2" => {
                    let v = decode_id3_text(body).trim().to_string();
                    if !v.is_empty() {
                        tags.push(("title".into(), v));
                    }
                }
                b"TPE1" => {
                    let v = decode_id3_text(body).trim().to_string();
                    if !v.is_empty() {
                        tags.push(("artist".into(), v));
                    }
                }
                b"TALB" => {
                    let v = decode_id3_text(body).trim().to_string();
                    if !v.is_empty() {
                        tags.push(("album".into(), v));
                    }
                }
                b"TCON" => {
                    let v = decode_id3_text(body).trim().to_string();
                    if !v.is_empty() {
                        tags.push(("genre".into(), v));
                    }
                }
                b"USLT" | b"COMM" if body.len() > 4 => {
                    // [encoding][3-byte lang][short desc\0][text]
                    let enc = body[0];
                    let rest = &body[4..];
                    let text_start = if enc == 1 || enc == 2 {
                        rest.chunks_exact(2)
                            .position(|c| c == [0, 0])
                            .map(|i| (i + 1) * 2)
                            .unwrap_or(0)
                    } else {
                        rest.iter().position(|&b| b == 0).map(|i| i + 1).unwrap_or(0)
                    };
                    if text_start < rest.len() {
                        let mut full = vec![enc];
                        full.extend_from_slice(&rest[text_start..]);
                        let txt = decode_id3_text(&full);
                        for line in txt.lines() {
                            let l = line.trim();
                            if !l.is_empty() {
                                lyrics.push(l.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    } else if ext == "flac" && bytes.len() > 8 && &bytes[0..4] == b"fLaC" {
        let mut pos = 4;
        while pos + 4 <= bytes.len() {
            let header = bytes[pos];
            let is_last = (header & 0x80) != 0;
            let block_type = header & 0x7F;
            let len = ((bytes[pos + 1] as usize) << 16)
                | ((bytes[pos + 2] as usize) << 8)
                | (bytes[pos + 3] as usize);
            pos += 4;
            if pos + len > bytes.len() {
                break;
            }
            if block_type == 4 && len >= 8 {
                // VORBIS_COMMENT
                let blk = &bytes[pos..pos + len];
                let vlen = u32::from_le_bytes([blk[0], blk[1], blk[2], blk[3]]) as usize;
                let mut cpos = 4 + vlen;
                if cpos + 4 <= blk.len() {
                    let count =
                        u32::from_le_bytes([blk[cpos], blk[cpos + 1], blk[cpos + 2], blk[cpos + 3]])
                            as usize;
                    cpos += 4;
                    for _ in 0..count.min(128) {
                        if cpos + 4 > blk.len() {
                            break;
                        }
                        let clen = u32::from_le_bytes([
                            blk[cpos],
                            blk[cpos + 1],
                            blk[cpos + 2],
                            blk[cpos + 3],
                        ]) as usize;
                        cpos += 4;
                        if cpos + clen > blk.len() {
                            break;
                        }
                        let entry = String::from_utf8_lossy(&blk[cpos..cpos + clen]);
                        cpos += clen;
                        if let Some((k, v)) = entry.split_once('=') {
                            let kl = k.trim().to_ascii_lowercase();
                            let vt = v.trim();
                            if vt.is_empty() {
                                continue;
                            }
                            if matches!(kl.as_str(), "lyrics" | "unsyncedlyrics" | "comment") {
                                for line in vt.lines() {
                                    let l = line.trim();
                                    if !l.is_empty() {
                                        lyrics.push(l.to_string());
                                    }
                                }
                            } else if matches!(kl.as_str(), "title" | "artist" | "album" | "genre") {
                                tags.push((kl, vt.to_string()));
                            }
                        }
                    }
                }
            }
            pos += len;
            if is_last {
                break;
            }
        }
    } else if ext == "wav" && bytes.len() > 16 && &bytes[0..4] == b"RIFF" {
        let mut pos = 12;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
                as usize;
            pos += 8;
            if pos + sz > bytes.len() {
                break;
            }
            if id == b"LIST" && sz >= 4 && &bytes[pos..pos + 4] == b"INFO" {
                let mut ipos = pos + 4;
                let iend = pos + sz;
                while ipos + 8 <= iend {
                    let tag = &bytes[ipos..ipos + 4];
                    let tsz = u32::from_le_bytes([
                        bytes[ipos + 4],
                        bytes[ipos + 5],
                        bytes[ipos + 6],
                        bytes[ipos + 7],
                    ]) as usize;
                    ipos += 8;
                    if ipos + tsz > iend {
                        break;
                    }
                    let val = String::from_utf8_lossy(&bytes[ipos..ipos + tsz])
                        .trim_end_matches('\0')
                        .trim()
                        .to_string();
                    if !val.is_empty() {
                        match tag {
                            b"INAM" => tags.push(("title".into(), val)),
                            b"IART" => tags.push(("artist".into(), val)),
                            b"ICMT" => lyrics.push(val),
                            _ => {}
                        }
                    }
                    ipos += tsz + (tsz & 1);
                }
            }
            pos += sz + (sz & 1);
        }
    }

    if tags.is_empty() && lyrics.is_empty() {
        None
    } else {
        Some((tags, lyrics))
    }
}
