//! Bridges `watch::reconcile` into `catalog::Catalog` and runs format readers
//! (`reader-flp`, `reader-gltf`, `query::wav`/`dsp`, text docs) with content-digest
//! caching for audio derivatives and conservative reference resolution.

use crate::media_readers::{extract_design, extract_pdf};
use crate::Result;
use catalog::{AudioFeatures, Catalog, EdgeInput, EntryInput, FileStat, ObserveAction, SegmentInput};
use query::{
    analyze_audio, decode_audio_any, encode_semantic_bytes, is_decodable_audio_ext,
    is_supported_audio_ext, parse_midi_file, peak_pyramid, timbre_vector, AcousticProfile,
    EmbeddedAudioMeta, DIMENSIONS,
};
use rayon::prelude::*;
use reader_api::{BoundedReader, FileBoundedReader, ProbeResult, Reader, ReaderSettings};
use reader_flp::FlpReader;
use reader_gltf::GltfReader;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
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
        e if is_supported_audio_ext(e) => "audio",
        "flp" | "prproj" | "als" | "rpp" => "project",
        "gltf" | "glb" | "blend" | "usd" | "usda" | "usdc" | "obj" | "fbx" => "3d",
        "mp4" | "mov" | "mkv" | "webm" | "avi" => "video",
        "psd" | "png" | "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "svg" | "exr" | "gif" | "bmp" => {
            "design"
        }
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

/// Embedded audio metadata cached inside `audio_features.descriptors_json`
/// under `_embedded_meta` so digest-cache hits can still publish tags/lyrics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct EmbeddedMetaCache {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    genre: Option<String>,
    #[serde(default)]
    year: Option<String>,
    #[serde(default)]
    comment: Option<String>,
    #[serde(default)]
    lyrics: Vec<String>,
}

impl EmbeddedMetaCache {
    fn from_decoded(meta: &EmbeddedAudioMeta) -> Self {
        Self {
            title: meta.title.clone(),
            artist: meta.artist.clone(),
            album: meta.album.clone(),
            genre: meta.genre.clone(),
            year: meta.year.clone(),
            comment: meta.comment.clone(),
            lyrics: meta.lyrics.clone(),
        }
    }

    fn tag_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        if let Some(ref v) = self.title {
            if !v.is_empty() {
                pairs.push(("title".into(), v.clone()));
            }
        }
        if let Some(ref v) = self.artist {
            if !v.is_empty() {
                pairs.push(("artist".into(), v.clone()));
            }
        }
        if let Some(ref v) = self.album {
            if !v.is_empty() {
                pairs.push(("album".into(), v.clone()));
            }
        }
        if let Some(ref v) = self.genre {
            if !v.is_empty() {
                pairs.push(("genre".into(), v.clone()));
            }
        }
        if let Some(ref v) = self.year {
            if !v.is_empty() {
                pairs.push(("year".into(), v.clone()));
            }
        }
        if let Some(ref v) = self.comment {
            if !v.is_empty() {
                pairs.push(("comment".into(), v.clone()));
            }
        }
        pairs
    }

    fn lyric_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for raw in &self.lyrics {
            for line in raw.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_string());
                }
            }
        }
        lines
    }
}

#[derive(Deserialize)]
struct DescriptorsEnvelope {
    #[serde(default, rename = "_embedded_meta")]
    embedded_meta: Option<EmbeddedMetaCache>,
}

fn parse_embedded_meta(descriptors_json: &str) -> Option<EmbeddedMetaCache> {
    serde_json::from_str::<DescriptorsEnvelope>(descriptors_json)
        .ok()
        .and_then(|env| env.embedded_meta)
}

struct TxGuard<'a> {
    conn: &'a Connection,
    committed: bool,
}

impl<'a> TxGuard<'a> {
    fn begin(conn: &'a Connection) -> rusqlite::Result<Self> {
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        Ok(Self {
            conn,
            committed: false,
        })
    }

    fn commit(mut self) -> rusqlite::Result<()> {
        self.conn.execute_batch("COMMIT;")?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for TxGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
    }
}

fn replace_segments_in_tx(
    conn: &Connection,
    rev: &str,
    recipe: &str,
    segments: &[SegmentInput<'_>],
) -> Result<()> {
    conn.prepare_cached("DELETE FROM segment WHERE rev=?1 AND recipe=?2")?
        .execute([rev, recipe])?;
    if !segments.is_empty() {
        let mut ins = conn.prepare_cached(
            "INSERT INTO segment(rev,recipe,kind,locator,summary,metadata_json)
             VALUES(?1,?2,?3,?4,?5,?6)",
        )?;
        for s in segments {
            ins.execute(params![
                rev,
                recipe,
                s.kind,
                s.locator,
                s.summary,
                s.metadata_json
            ])?;
        }
    }
    Ok(())
}

struct ComputedAudio {
    features: AudioFeatures,
    profile: AcousticProfile,
    meta_cache: EmbeddedMetaCache,
    final_bpm: Option<f64>,
    final_key: Option<String>,
}

struct CachedAudioInfo {
    profile: Option<AcousticProfile>,
    embedded_meta: Option<EmbeddedMetaCache>,
    bpm: Option<f64>,
    key: Option<String>,
}

fn publish_embedded_audio_meta(
    catalog: &Catalog,
    rev_id: &str,
    meta: &EmbeddedMetaCache,
    bpm: Option<f64>,
    key: Option<&str>,
) -> Result<()> {
    let tag_pairs = meta.tag_pairs();
    let mut meta_updates = Map::new();
    for (k, v) in &tag_pairs {
        meta_updates.insert(k.clone(), Value::String(v.clone()));
    }
    if let Some(bpm) = bpm {
        meta_updates.insert("bpm".into(), json!(bpm));
    }
    if let Some(key) = key {
        if !key.is_empty() {
            meta_updates.insert("musical_key".into(), Value::String(key.to_string()));
        }
    }
    merge_revision_metadata(catalog, rev_id, &meta_updates)?;

    let mut tag_segs: Vec<(&'static str, String, String)> = Vec::new();
    if !tag_pairs.is_empty() {
        let summary = tag_pairs
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(" · ");
        tag_segs.push(("metadata", "tags".into(), summary));
    }
    for (idx, line) in meta.lyric_lines().into_iter().take(200).enumerate() {
        tag_segs.push(("lyrics", format!("line:{}", idx + 1), line));
    }
    let inputs: Vec<SegmentInput<'_>> = tag_segs
        .iter()
        .map(|(k, l, s)| SegmentInput {
            kind: k,
            locator: l.as_str(),
            summary: s.as_str(),
            metadata_json: "{}",
        })
        .collect();
    replace_segments_in_tx(catalog.conn(), rev_id, "reader.tags.v1", &inputs)?;
    Ok(())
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

    // Phase A: Identify live decodable audio files needing analysis (deduplicated by digest)
    // and preload existing audio.v2 digest-cache hits so we never re-decode or re-query them.
    let mut cached_audio: HashMap<String, CachedAudioInfo> = HashMap::new();
    let mut seen_to_analyze: HashSet<String> = HashSet::new();
    let mut to_analyze: Vec<(String, PathBuf)> = Vec::new();
    for (_loc_id, _rev_id, relpath, ext, digest) in &live_items {
        let ext_lower = ext.to_ascii_lowercase();
        if matches!(ext_lower.as_str(), "mid" | "midi") || !is_decodable_audio_ext(&ext_lower) {
            continue;
        }
        let Some(dig) = digest else {
            continue;
        };
        if cached_audio.contains_key(dig) || seen_to_analyze.contains(dig) {
            continue;
        }
        let rel_str = String::from_utf8_lossy(relpath);
        let full_path = root.mount_path.join(rel_str.as_ref());
        if !full_path.is_file() {
            continue;
        }
        let existing = catalog.get_audio_features(dig)?;
        let needs_analyze = existing
            .as_ref()
            .map(|af| af.recipe_version != "audio.v2" || af.semantic_vec.is_none())
            .unwrap_or(true);
        if let Some(af) = existing {
            let profile = serde_json::from_str::<AcousticProfile>(&af.descriptors_json).ok();
            let embedded_meta = parse_embedded_meta(&af.descriptors_json);
            cached_audio.insert(
                dig.clone(),
                CachedAudioInfo {
                    profile,
                    embedded_meta,
                    bpm: af.bpm,
                    key: af.musical_key,
                },
            );
        }
        if needs_analyze {
            seen_to_analyze.insert(dig.clone());
            to_analyze.push((dig.clone(), full_path));
        }
    }

    // Phase B: Run audio decode + peak pyramid + 90-d timbre + acoustic intel + JSON
    // serialization in parallel across all CPU cores BEFORE opening the SQLite write tx.
    let computed_audio: Vec<ComputedAudio> = if to_analyze.is_empty() {
        Vec::new()
    } else {
        to_analyze
            .into_par_iter()
            .filter_map(|(dig, full_path)| {
                let decoded = decode_audio_any(&full_path).ok()?;
                let peaks = peak_pyramid(&decoded.mono);
                let timbre = timbre_vector(&decoded.mono, decoded.info.sample_rate);
                let intel = analyze_audio(
                    &decoded.mono,
                    decoded.info.sample_rate,
                    decoded.stereo_width,
                    decoded.info.duration_ms,
                );
                let final_bpm = decoded.meta.bpm.or(intel.bpm);
                let final_key = decoded
                    .meta
                    .musical_key
                    .clone()
                    .or_else(|| intel.musical_key.clone());
                let meta_cache = EmbeddedMetaCache::from_decoded(&decoded.meta);
                let peaks_json = serde_json::to_string(&json!({
                    "bars_64": peaks.bars_64,
                    "bars_200": peaks.bars_200,
                }))
                .ok()?;
                let mut descriptors_value = serde_json::to_value(&intel).ok()?;
                if let Some(obj) = descriptors_value.as_object_mut() {
                    obj.insert(
                        "_embedded_meta".into(),
                        serde_json::to_value(&meta_cache).ok()?,
                    );
                }
                let descriptors_json = serde_json::to_string(&descriptors_value).ok()?;
                let features = AudioFeatures {
                    digest: dig,
                    sample_rate: decoded.info.sample_rate,
                    channels: decoded.info.channels,
                    bit_depth: decoded.info.bit_depth,
                    duration_ms: decoded.info.duration_ms,
                    bpm: final_bpm,
                    musical_key: final_key.clone(),
                    loudness_lufs: Some(decoded.info.loudness_lufs_approx as f64),
                    peaks_json,
                    timbre_vec: Some(encode_timbre_bytes(&timbre.values)),
                    semantic_vec: Some(encode_semantic_bytes(&intel.semantic_vec)),
                    descriptors_json,
                    recipe_version: "audio.v2".into(),
                };
                Some(ComputedAudio {
                    features,
                    profile: intel,
                    meta_cache,
                    final_bpm,
                    final_key,
                })
            })
            .collect()
    };

    // Phase C: Batch all per-root catalog metadata, features, segments, and edges
    // inside a single SQLite transaction (rolls back automatically on error).
    let tx = TxGuard::begin(catalog.conn())?;

    for ca in computed_audio {
        let dig = ca.features.digest.clone();
        catalog.upsert_audio_features(&ca.features)?;
        cached_audio.insert(
            dig,
            CachedAudioInfo {
                profile: Some(ca.profile),
                embedded_meta: Some(ca.meta_cache),
                bpm: ca.final_bpm,
                key: ca.final_key,
            },
        );
        audio_analyzed += 1;
    }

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
        let _ = replace_segments_in_tx(
            catalog.conn(),
            rev_id,
            "filename.v1",
            &[SegmentInput {
                kind: "name",
                locator: "path",
                summary: &format!("{display_name} {split_name} {kind_aliases}"),
                metadata_json: "{}",
            }],
        );

        // 1. Universal audio decoding (all 18 extensions) + peaks + 90-d timbre +
        //    real BPM/Key + physical acoustic intelligence + 32-d semantic vector + embedded tags/lyrics
        if matches!(ext_lower.as_str(), "mid" | "midi") {
            if let Ok(midi) = parse_midi_file(&full_path) {
                let mut meta_updates = Map::new();
                if let Some(bpm) = midi.bpm {
                    meta_updates.insert("bpm".into(), json!(bpm));
                }
                if let Some(ref key) = midi.musical_key {
                    meta_updates.insert("musical_key".into(), Value::String(key.clone()));
                }
                meta_updates.insert("midi_tracks".into(), json!(midi.track_count));
                meta_updates.insert("midi_notes".into(), json!(midi.note_count));
                if !midi.track_names.is_empty() {
                    meta_updates.insert("track_names".into(), json!(midi.track_names));
                }
                if !midi.instruments.is_empty() {
                    meta_updates.insert("instruments".into(), json!(midi.instruments));
                }
                let _ = merge_revision_metadata(catalog, rev_id, &meta_updates);

                let mut segs: Vec<(&'static str, String, String)> = Vec::new();
                let mut summary_parts: Vec<String> = vec!["midi".into()];
                if let Some(bpm) = midi.bpm {
                    summary_parts.push(format!("{} bpm", bpm.round() as i64));
                }
                if let Some(ref key) = midi.musical_key {
                    summary_parts.push(key.clone());
                }
                summary_parts.extend(midi.track_names.iter().cloned());
                summary_parts.extend(midi.instruments.iter().cloned());
                segs.push(("metadata", "midi".into(), summary_parts.join(" · ")));
                for (idx, line) in midi.lyrics.iter().take(200).enumerate() {
                    segs.push(("lyrics", format!("midi:line:{}", idx + 1), line.clone()));
                }
                let inputs: Vec<SegmentInput<'_>> = segs
                    .iter()
                    .map(|(k, l, s)| SegmentInput {
                        kind: k,
                        locator: l.as_str(),
                        summary: s.as_str(),
                        metadata_json: "{}",
                    })
                    .collect();
                let _ = replace_segments_in_tx(catalog.conn(), rev_id, "reader.midi.v1", &inputs);
                audio_analyzed += 1;
            }
        } else if is_decodable_audio_ext(&ext_lower) {
            if let Some(dig) = digest {
                if let Some(info) = cached_audio.get(dig) {
                    // Publish embedded tags & lyrics for EVERY live revision, including
                    // digest-cache hits (e.g. byte-identical `.ogg` / `.oga` copies).
                    if let Some(ref meta_cache) = info.embedded_meta {
                        let _ = publish_embedded_audio_meta(
                            catalog,
                            rev_id,
                            meta_cache,
                            info.bpm,
                            info.key.as_deref(),
                        );
                    }

                    // Persist calibrated acoustic descriptor tags into FTS5 so lexical + semantic routes agree
                    if let Some(ref prof) = info.profile {
                        let mut desc_words: Vec<String> = prof
                            .tags
                            .iter()
                            .filter(|t| t.score >= 0.40)
                            .map(|t| t.label.clone())
                            .collect();
                        if let Some(bpm) = prof.bpm {
                            desc_words.push(format!("{} bpm", bpm.round() as i64));
                        }
                        if let Some(ref key) = prof.musical_key {
                            desc_words.push(key.clone());
                        }
                        if !desc_words.is_empty() {
                            let summary = desc_words.join(" ");
                            let _ = replace_segments_in_tx(
                                catalog.conn(),
                                rev_id,
                                "audio.intel.v2",
                                &[SegmentInput {
                                    kind: "acoustic",
                                    locator: "descriptors",
                                    summary: &summary,
                                    metadata_json: "{}",
                                }],
                            );
                        }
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

        // 4. Design & Image reader (PNG, JPEG, WebP, GIF, BMP, SVG, PSD layers & dominant palette)
        if matches!(
            ext_lower.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "psd"
        ) {
            if let Some(design) = extract_design(&full_path, &ext_lower) {
                let mut meta_updates = Map::new();
                if design.width > 0 && design.height > 0 {
                    meta_updates.insert("width".into(), json!(design.width));
                    meta_updates.insert("height".into(), json!(design.height));
                    meta_updates.insert(
                        "dimensions".into(),
                        Value::String(format!("{} × {}", design.width, design.height)),
                    );
                }
                if !design.color_mode.is_empty() {
                    meta_updates.insert("color_mode".into(), Value::String(design.color_mode.clone()));
                }
                if !design.palette_hex.is_empty() {
                    meta_updates.insert("palette".into(), json!(design.palette_hex));
                }
                if !design.color_names.is_empty() {
                    meta_updates.insert("color_names".into(), json!(design.color_names));
                }
                if !design.layers.is_empty() {
                    meta_updates.insert("layers".into(), json!(design.layers));
                }
                let _ = merge_revision_metadata(catalog, rev_id, &meta_updates);

                let mut segs: Vec<(&'static str, String, String)> = Vec::new();
                if !design.color_names.is_empty() {
                    segs.push((
                        "palette",
                        "colors".into(),
                        design.color_names.join(" "),
                    ));
                }
                for (i, layer) in design.layers.iter().take(128).enumerate() {
                    segs.push((
                        "layer",
                        format!("layer:{}", i + 1),
                        layer.name.clone(),
                    ));
                }
                for (i, txt) in design.text_snippets.iter().take(128).enumerate() {
                    segs.push((
                        "text",
                        format!("svg:{}", i + 1),
                        txt.clone(),
                    ));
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
                    let _ = replace_segments_in_tx(
                        catalog.conn(),
                        rev_id,
                        "reader.design.v1",
                        &inputs,
                    );
                }
            }
        }

        // 6. PDF document reader (pages, title/author, FlateDecode text, encryption detection)
        if ext_lower == "pdf" {
            if let Some(pdf) = extract_pdf(&full_path) {
                let mut meta_updates = Map::new();
                meta_updates.insert("page_count".into(), json!(pdf.page_count));
                meta_updates.insert("encrypted".into(), json!(pdf.encrypted));
                if let Some(ref t) = pdf.title {
                    meta_updates.insert("title".into(), Value::String(t.clone()));
                }
                if let Some(ref a) = pdf.author {
                    meta_updates.insert("author".into(), Value::String(a.clone()));
                }
                if !pdf.warnings.is_empty() {
                    meta_updates.insert("warnings".into(), json!(pdf.warnings));
                }
                let _ = merge_revision_metadata(catalog, rev_id, &meta_updates);

                let mut segs: Vec<(String, String)> = Vec::new();
                if let Some(ref t) = pdf.title {
                    segs.push(("meta:title".into(), t.clone()));
                }
                for p in &pdf.pages {
                    let trimmed = p.text.trim();
                    if !trimmed.is_empty() {
                        segs.push((format!("page:{}", p.page_number), trimmed.to_string()));
                    }
                }
                if !segs.is_empty() {
                    let inputs: Vec<SegmentInput<'_>> = segs
                        .iter()
                        .map(|(loc, txt)| SegmentInput {
                            kind: "text",
                            locator: loc.as_str(),
                            summary: txt.as_str(),
                            metadata_json: "{}",
                        })
                        .collect();
                    replace_segments_in_tx(catalog.conn(), rev_id, "reader.pdf.v1", &inputs)?;
                    docs_indexed += 1;
                }
            }
        }

        // 7. Plain text / Markdown / Lyrics (.lrc, .srt, .vtt) documents (bounded read <= 256 KiB)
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
                    replace_segments_in_tx(catalog.conn(), rev_id, "reader.text.v1", &inputs)?;
                    docs_indexed += 1;
                }
            }
        }
    }

    tx.commit()?;

    Ok(IndexSummary {
        scan: report,
        audio_analyzed,
        flp_parsed,
        gltf_parsed,
        docs_indexed,
        edges_recorded,
    })
}

fn merge_revision_metadata(
    catalog: &Catalog,
    rev_id: &str,
    updates: &Map<String, Value>,
) -> Result<()> {
    if updates.is_empty() {
        return Ok(());
    }
    let current_meta: String = catalog
        .conn()
        .prepare_cached("SELECT metadata_json FROM revision WHERE id = ?1")?
        .query_row([rev_id], |r| r.get(0))?;
    let mut map: Map<String, Value> = serde_json::from_str(&current_meta).unwrap_or_default();
    for (k, v) in updates {
        map.insert(k.clone(), v.clone());
    }
    catalog
        .conn()
        .prepare_cached("UPDATE revision SET metadata_json = ?1 WHERE id = ?2")?
        .execute(params![serde_json::to_string(&map)?, rev_id])?;
    Ok(())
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
    replace_segments_in_tx(catalog.conn(), rev_id, &recipe, &borrowed)?;

    // Replace reader-owned edges for this revision (preserve manual/exported_from edges!)
    catalog
        .conn()
        .prepare_cached(
            "DELETE FROM edge WHERE src = ?1 AND origin = ?2 AND status = 'recorded' AND verb = 'references'",
        )?
        .execute(params![rev_id, origin])?;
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
