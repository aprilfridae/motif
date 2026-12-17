//! Scoped Motif Broker API shared across Desktop, Launcher, Hosts, and MCP.

use crate::indexer::{
    decode_timbre_bytes, index_missing_gemma_for_catalog, index_missing_neural_for_catalog,
    index_root_full_with_neural, IndexSummary,
};
use crate::{BrokerError, Result};
use catalog::{Catalog, EdgeInput, ManualDecision, RootId};
use neural::{
    cosine_unit as neural_cosine, cosine_unit_768 as gemma_cosine,
    decode_vec_bytes as decode_neural_bytes, decode_vec_bytes_768 as decode_gemma_bytes,
    l2_normalize as neural_l2_normalize, l2_normalize_768 as gemma_l2_normalize, ModelManager,
    NeuralTag, CLAP_DIM, CLAP_SPACE_ID, GEMMA_DIM, GEMMA_SPACE_ID,
};
use query::{
    decode_semantic_bytes, fuse_routes, is_supported_audio_ext, parse_query,
    parse_semantic_audio_query, score_audio_semantic, top_k_similar, AcousticProfile, AcousticTag,
    RankedHit, RouteInput, DIMENSIONS, SEMANTIC_DIM,
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use watch::{OsVolumeProbe, ScanPolicy, VolumeProbe};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub label: String,
    pub allowed_roots: Vec<RootId>,
    pub allow_excerpts: bool,
    pub allow_paths: bool,
    pub epoch: u64,
    pub revoked: bool,
}

impl Grant {
    pub fn full_desktop(roots: Vec<RootId>) -> Self {
        Self {
            id: "desktop-local".into(),
            label: "Desktop".into(),
            allowed_roots: roots,
            allow_excerpts: true,
            allow_paths: true,
            epoch: 1,
            revoked: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchParams {
    pub q: String,
    pub kind: Option<String>,
    pub root: Option<String>,
    pub bpm_min: Option<f32>,
    pub bpm_max: Option<f32>,
    pub key: Option<String>,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioMetaDto {
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub duration_ms: u64,
    pub bpm: Option<f64>,
    pub key: Option<String>,
    pub loudness_lufs: Option<f64>,
    pub peaks_64: Vec<f32>,
    pub peaks_200: Vec<f32>,
    #[serde(default)]
    pub acoustic_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchItemDto {
    pub revision_id: String,
    pub location_id: String,
    pub root_id: String,
    pub root_label: String,
    pub relpath: String,
    pub display_name: String,
    pub ext: String,
    pub kind: String,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub online: bool,
    pub availability: String,
    pub digest: Option<String>,
    pub why: Vec<String>,
    pub metadata: Value,
    pub audio: Option<AudioMetaDto>,
    pub preview_url: Option<String>,
    pub link_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub similarity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchChipDto {
    pub kind: String,
    pub label: String,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub items: Vec<SearchItemDto>,
    pub total: usize,
    pub chips: Vec<SearchChipDto>,
    pub next_cursor: Option<String>,
    pub query_ms: f64,
    pub excluded_unknown_bpm: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentDto {
    pub id: i64,
    pub kind: String,
    pub locator: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeInfoDto {
    pub id: String,
    pub direction: String,
    pub verb: String,
    pub status: String,
    pub evidence: String,
    pub anchor: String,
    pub raw_ref: Option<String>,
    pub peer_revision_id: Option<String>,
    pub peer_location_id: Option<String>,
    pub peer_display: String,
    pub peer_kind: String,
    pub peer_online: bool,
    pub peer_resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathHistoryDto {
    pub old_relpath: String,
    pub new_relpath: String,
    pub observed_ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemDetailResponse {
    pub item: SearchItemDto,
    pub segments: Vec<SegmentDto>,
    pub incoming: Vec<EdgeInfoDto>,
    pub outgoing: Vec<EdgeInfoDto>,
    pub path_history: Vec<PathHistoryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNodeDto {
    pub id: String,
    pub revision_id: Option<String>,
    pub location_id: Option<String>,
    pub label: String,
    pub subtitle: String,
    pub kind: String,
    pub online: bool,
    pub resolved: bool,
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphEdgeDto {
    pub id: String,
    pub source: String,
    pub target: String,
    pub verb: String,
    pub status: String,
    pub evidence: String,
    pub anchor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphResponse {
    pub center: String,
    pub nodes: Vec<GraphNodeDto>,
    pub edges: Vec<GraphEdgeDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarResponse {
    pub source_revision_id: String,
    pub items: Vec<SearchItemDto>,
    pub query_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootStatusDto {
    pub id: String,
    pub label: String,
    pub mount_path: String,
    pub volume_token: String,
    pub online: bool,
    pub file_count: usize,
    pub last_scan_ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageStatusDto {
    pub name: String,
    pub completed: usize,
    pub remaining: usize,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttentionItemDto {
    pub path: String,
    pub reason: String,
    pub root_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexingStatusDto {
    pub percent: u8,
    pub scanned: usize,
    pub total: usize,
    pub paused: bool,
    pub stages: Vec<StageStatusDto>,
    pub attention: Vec<AttentionItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionInfoDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub kind: String,
    pub access: String,
    pub provides: String,
    pub enabled: bool,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub roots: Vec<RootStatusDto>,
    pub indexing: IndexingStatusDto,
    pub extensions: Vec<ExtensionInfoDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkDecisionRequest {
    pub src_rev: String,
    pub target_id: String,
    pub relation: String,
    pub decision: String,
    pub rationale: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreviewAudio {
    pub file_path: PathBuf,
    pub display_name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheStamp {
    data_version: i64,
    write_epoch: u64,
    total_changes: i64,
    af_count: i64,
    af_max_rowid: i64,
    live_loc_count: i64,
}

struct CachedAudioRow {
    revision_id: String,
    root_id: String,
    kind: String,
    ext: String,
    neg_hay: String,
    af_bpm: Option<f64>,
    effective_bpm: Option<f64>,
    af_key: Option<String>,
    canonical_key: Option<String>,
    semantic_vec: [f32; SEMANTIC_DIM],
    profile: AcousticProfile,
    tags_lower: Vec<String>,
    top_acoustic_tags: Vec<String>,
}

struct SemanticAudioCache {
    stamp: CacheStamp,
    rows: Vec<CachedAudioRow>,
    by_rev: HashMap<String, usize>,
}

struct LocationSearchRow {
    head_rev: String,
    root_id: String,
    search_key_lower: String,
}

struct LocationIndexCache {
    stamp: (i64, u64, i64),
    rows: Vec<LocationSearchRow>,
    has_rich_segments: bool,
    has_edges: bool,
}

#[derive(Deserialize)]
struct PeaksJson {
    #[serde(default)]
    bars_64: Vec<f32>,
    #[serde(default)]
    bars_200: Vec<f32>,
}

#[derive(Deserialize)]
struct TagsOnlyJson {
    #[serde(default)]
    tags: Vec<AcousticTag>,
    #[serde(default, rename = "_neural_tags")]
    neural_tags: Vec<NeuralTag>,
}

struct NeuralWindowEntry {
    start_ms: u64,
    vec: [f32; CLAP_DIM],
}

struct CachedNeuralRow {
    revision_id: String,
    root_id: String,
    ext: String,
    neg_hay: String,
    effective_bpm: Option<f64>,
    canonical_key: Option<String>,
    windows: Vec<NeuralWindowEntry>,
}

struct NeuralAudioCache {
    stamp: (i64, u64, i64, i64),
    rows: Vec<CachedNeuralRow>,
    by_rev: HashMap<String, usize>,
}

struct CachedGemmaRow {
    revision_id: String,
    root_id: String,
    kind: String,
    ext: String,
    neg_hay: String,
    effective_bpm: Option<f64>,
    canonical_key: Option<String>,
    vec: [f32; GEMMA_DIM],
}

struct GemmaMultimodalCache {
    stamp: (i64, u64, i64, i64),
    rows: Vec<CachedGemmaRow>,
    by_rev: HashMap<String, usize>,
}

fn extract_top_acoustic_tags(tags: &[AcousticTag], neural_tags: &[NeuralTag]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(6);
    // Prefer real neural CLAP zero-shot tags first!
    for nt in neural_tags {
        if out.len() >= 6 {
            break;
        }
        if !out.iter().any(|s| s.eq_ignore_ascii_case(&nt.label)) {
            out.push(nt.label.clone());
        }
    }
    let mut filtered: Vec<(&str, f32)> = tags
        .iter()
        .filter(|t| t.score >= 0.45)
        .map(|t| (t.label.as_str(), t.score))
        .collect();
    filtered.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (l, _) in filtered {
        if out.len() >= 6 {
            break;
        }
        if !out.iter().any(|s| s.eq_ignore_ascii_case(l)) {
            out.push(l.to_string());
        }
    }
    out
}

pub struct Broker {
    catalog: Catalog,
    paused: AtomicBool,
    write_epoch: AtomicU64,
    semantic_cache: Mutex<Option<SemanticAudioCache>>,
    neural_cache: Mutex<Option<NeuralAudioCache>>,
    gemma_cache: Mutex<Option<GemmaMultimodalCache>>,
    location_cache: Mutex<Option<LocationIndexCache>>,
    models: Option<Arc<ModelManager>>,
}

impl Broker {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self {
            catalog: Catalog::open(db_path)?,
            paused: AtomicBool::new(false),
            write_epoch: AtomicU64::new(0),
            semantic_cache: Mutex::new(None),
            neural_cache: Mutex::new(None),
            gemma_cache: Mutex::new(None),
            location_cache: Mutex::new(None),
            models: None,
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        Ok(Self {
            catalog: Catalog::open_in_memory()?,
            paused: AtomicBool::new(false),
            write_epoch: AtomicU64::new(0),
            semantic_cache: Mutex::new(None),
            neural_cache: Mutex::new(None),
            gemma_cache: Mutex::new(None),
            location_cache: Mutex::new(None),
            models: None,
        })
    }

    pub fn set_models(&mut self, models: Arc<ModelManager>) {
        self.models = Some(models);
    }

    pub fn models(&self) -> Option<&Arc<ModelManager>> {
        self.models.as_ref()
    }

    pub fn index_missing_neural_audio(&self) -> Result<usize> {
        let Some(clap) = self.models.as_ref().and_then(|m| m.clap()) else {
            return Ok(0);
        };
        let n = index_missing_neural_for_catalog(&self.catalog, &clap)?;
        if n > 0 {
            self.bump_write_epoch();
        }
        Ok(n)
    }

    pub fn index_missing_gemma_multimodal(&self) -> Result<usize> {
        let Some(gemma) = self.models.as_ref().and_then(|m| m.gemma()) else {
            return Ok(0);
        };
        let n = index_missing_gemma_for_catalog(&self.catalog, &gemma)?;
        if n > 0 {
            self.bump_write_epoch();
        }
        Ok(n)
    }

    pub fn index_missing_all_neural(&self) -> Result<usize> {
        let a = self.index_missing_neural_audio()?;
        let b = self.index_missing_gemma_multimodal()?;
        Ok(a + b)
    }

    fn bump_write_epoch(&self) {
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
    }

    fn current_cache_stamp(&self) -> Result<CacheStamp> {
        let conn = self.catalog.conn();
        let data_version: i64 = conn
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?;
        let (total_changes, af_count, af_max_rowid, live_loc_count): (i64, i64, i64, i64) = conn
            .prepare_cached(
                "SELECT total_changes(),
                        (SELECT count(*) FROM audio_features),
                        COALESCE((SELECT max(rowid) FROM audio_features), 0),
                        (SELECT count(*) FROM location WHERE live = 1)",
            )?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(CacheStamp {
            data_version,
            write_epoch: self.write_epoch.load(Ordering::Acquire),
            total_changes,
            af_count,
            af_max_rowid,
            live_loc_count,
        })
    }

    fn load_semantic_cache(&self, stamp: CacheStamp) -> Result<SemanticAudioCache> {
        let mut stmt = self.catalog.conn().prepare_cached(
            "SELECT h.id, l.root_id, af.semantic_vec, af.descriptors_json, af.bpm, af.musical_key,
                    l.relpath, l.kind, l.ext, h.metadata_json
             FROM location l
             JOIN revision h ON h.id = l.head_rev
             JOIN audio_features af ON af.digest = h.digest
             WHERE l.live = 1
               AND af.semantic_vec IS NOT NULL",
        )?;
        let iter = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Vec<u8>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
            ))
        })?;

        let mut rows = Vec::new();
        let mut by_rev = HashMap::new();
        for item in iter.flatten() {
            let (
                rev,
                root_id,
                vec_bytes,
                desc_json,
                af_bpm,
                af_key,
                relpath_bytes,
                kind,
                ext,
                metadata_json,
            ) = item;
            let Ok(profile) = serde_json::from_str::<AcousticProfile>(&desc_json) else {
                continue;
            };
            let rel_str = String::from_utf8_lossy(&relpath_bytes);
            let display_name = Path::new(rel_str.as_ref())
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| rel_str.as_ref().to_string());
            let neg_hay = format!("{} {}", display_name, rel_str).to_ascii_lowercase();

            let (effective_bpm, canonical_key) = if af_bpm.is_some() && af_key.is_some() {
                (af_bpm, af_key.as_deref().map(normalize_musical_key))
            } else if metadata_json.len() > 2 {
                let meta: Value = serde_json::from_str(&metadata_json).unwrap_or(Value::Null);
                let eff_bpm = af_bpm.or_else(|| meta.get("bpm").and_then(|v| v.as_f64()));
                let canon_key = af_key
                    .as_deref()
                    .or_else(|| meta.get("musical_key").and_then(|v| v.as_str()))
                    .map(normalize_musical_key);
                (eff_bpm, canon_key)
            } else {
                (af_bpm, af_key.as_deref().map(normalize_musical_key))
            };

            let semantic_vec = decode_semantic_bytes(&vec_bytes);
            let neural_tags = serde_json::from_str::<TagsOnlyJson>(&desc_json)
                .ok()
                .map(|t| t.neural_tags)
                .unwrap_or_default();
            let tags_lower: Vec<String> = profile
                .tags
                .iter()
                .map(|t| t.label.to_ascii_lowercase())
                .chain(neural_tags.iter().map(|t| t.label.to_ascii_lowercase()))
                .collect();
            let top_acoustic_tags = extract_top_acoustic_tags(&profile.tags, &neural_tags);

            let idx = rows.len();
            by_rev.insert(rev.clone(), idx);
            rows.push(CachedAudioRow {
                revision_id: rev,
                root_id,
                kind,
                ext,
                neg_hay,
                af_bpm,
                effective_bpm,
                af_key,
                canonical_key,
                semantic_vec,
                profile,
                tags_lower,
                top_acoustic_tags,
            });
        }

        Ok(SemanticAudioCache {
            stamp,
            rows,
            by_rev,
        })
    }

    fn ensure_semantic_cache(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<SemanticAudioCache>>> {
        let stamp = self.current_cache_stamp()?;
        let mut guard = self
            .semantic_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let needs_refresh = guard.as_ref().map(|c| c.stamp != stamp).unwrap_or(true);
        if needs_refresh {
            *guard = Some(self.load_semantic_cache(stamp)?);
        }
        Ok(guard)
    }

    fn ensure_neural_cache(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<NeuralAudioCache>>> {
        let conn = self.catalog.conn();
        let data_version: i64 = conn
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?;
        let (total_changes, ne_count): (i64, i64) = conn
            .prepare_cached(
                "SELECT total_changes(), (SELECT count(*) FROM neural_embedding WHERE space_id = ?1)",
            )?
            .query_row([CLAP_SPACE_ID], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let stamp = (
            data_version,
            self.write_epoch.load(Ordering::Acquire),
            total_changes,
            ne_count,
        );
        let mut guard = self
            .neural_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let needs_refresh = guard.as_ref().map(|c| c.stamp != stamp).unwrap_or(true);
        if needs_refresh {
            let mut stmt = conn.prepare_cached(
                "SELECT h.id, l.root_id, l.relpath, l.kind, l.ext, h.metadata_json,
                        af.bpm, af.musical_key, ne.start_ms, ne.vec
                 FROM location l
                 JOIN revision h ON h.id = l.head_rev
                 JOIN neural_embedding ne ON ne.digest = h.digest AND ne.space_id = ?1
                 LEFT JOIN audio_features af ON af.digest = h.digest
                 WHERE l.live = 1
                 ORDER BY h.id, ne.window_idx",
            )?;
            let iter = stmt.query_map([CLAP_SPACE_ID], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<f64>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, i64>(8)? as u64,
                    r.get::<_, Vec<u8>>(9)?,
                ))
            })?;

            let mut rows: Vec<CachedNeuralRow> = Vec::new();
            let mut by_rev: HashMap<String, usize> = HashMap::new();
            for item in iter.flatten() {
                let (
                    rev,
                    root_id,
                    relpath_bytes,
                    _kind,
                    ext,
                    metadata_json,
                    af_bpm,
                    af_key,
                    start_ms,
                    vec_bytes,
                ) = item;
                let Some(vec) = decode_neural_bytes(&vec_bytes) else {
                    continue;
                };
                if let Some(&idx) = by_rev.get(&rev) {
                    rows[idx].windows.push(NeuralWindowEntry { start_ms, vec });
                    continue;
                }
                let rel_str = String::from_utf8_lossy(&relpath_bytes);
                let display_name = Path::new(rel_str.as_ref())
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel_str.as_ref().to_string());
                let neg_hay = format!("{} {}", display_name, rel_str).to_ascii_lowercase();
                let (effective_bpm, canonical_key) = if af_bpm.is_some() && af_key.is_some() {
                    (af_bpm, af_key.as_deref().map(normalize_musical_key))
                } else if metadata_json.len() > 2 {
                    let meta: Value = serde_json::from_str(&metadata_json).unwrap_or(Value::Null);
                    let eff_bpm = af_bpm.or_else(|| meta.get("bpm").and_then(|v| v.as_f64()));
                    let canon_key = af_key
                        .as_deref()
                        .or_else(|| meta.get("musical_key").and_then(|v| v.as_str()))
                        .map(normalize_musical_key);
                    (eff_bpm, canon_key)
                } else {
                    (af_bpm, af_key.as_deref().map(normalize_musical_key))
                };
                let idx = rows.len();
                by_rev.insert(rev.clone(), idx);
                rows.push(CachedNeuralRow {
                    revision_id: rev,
                    root_id,
                    ext,
                    neg_hay,
                    effective_bpm,
                    canonical_key,
                    windows: vec![NeuralWindowEntry { start_ms, vec }],
                });
            }
            *guard = Some(NeuralAudioCache {
                stamp,
                rows,
                by_rev,
            });
        }
        Ok(guard)
    }

    fn ensure_gemma_cache(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<GemmaMultimodalCache>>> {
        let conn = self.catalog.conn();
        let data_version: i64 = conn
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?;
        let (total_changes, ne_count): (i64, i64) = conn
            .prepare_cached(
                "SELECT total_changes(), (SELECT count(*) FROM neural_embedding WHERE space_id = ?1)",
            )?
            .query_row([GEMMA_SPACE_ID], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let stamp = (
            data_version,
            self.write_epoch.load(Ordering::Acquire),
            total_changes,
            ne_count,
        );
        let mut guard = self
            .gemma_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let needs_refresh = guard.as_ref().map(|c| c.stamp != stamp).unwrap_or(true);
        if needs_refresh {
            let mut stmt = conn.prepare_cached(
                "SELECT h.id, l.root_id, l.relpath, l.kind, l.ext, h.metadata_json,
                        af.bpm, af.musical_key, ne.vec
                 FROM location l
                 JOIN revision h ON h.id = l.head_rev
                 JOIN neural_embedding ne ON ne.digest = h.digest AND ne.space_id = ?1 AND ne.window_idx = 0
                 LEFT JOIN audio_features af ON af.digest = h.digest
                 WHERE l.live = 1
                 ORDER BY h.id",
            )?;
            let iter = stmt.query_map([GEMMA_SPACE_ID], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<f64>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Vec<u8>>(8)?,
                ))
            })?;

            let mut rows: Vec<CachedGemmaRow> = Vec::new();
            let mut by_rev: HashMap<String, usize> = HashMap::new();
            for item in iter.flatten() {
                let (
                    rev,
                    root_id,
                    relpath_bytes,
                    kind,
                    ext,
                    metadata_json,
                    af_bpm,
                    af_key,
                    vec_bytes,
                ) = item;
                let Some(vec) = decode_gemma_bytes(&vec_bytes) else {
                    continue;
                };
                if by_rev.contains_key(&rev) {
                    continue;
                }
                let rel_str = String::from_utf8_lossy(&relpath_bytes);
                let display_name = Path::new(rel_str.as_ref())
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel_str.as_ref().to_string());
                let neg_hay = format!("{display_name} {rel_str}").to_ascii_lowercase();
                let (effective_bpm, canonical_key) = if af_bpm.is_some() && af_key.is_some() {
                    (af_bpm, af_key.as_deref().map(normalize_musical_key))
                } else if metadata_json.len() > 2 {
                    let meta: Value = serde_json::from_str(&metadata_json).unwrap_or(Value::Null);
                    let eff_bpm = af_bpm.or_else(|| meta.get("bpm").and_then(|v| v.as_f64()));
                    let canon_key = af_key
                        .as_deref()
                        .or_else(|| meta.get("musical_key").and_then(|v| v.as_str()))
                        .map(normalize_musical_key);
                    (eff_bpm, canon_key)
                } else {
                    (af_bpm, af_key.as_deref().map(normalize_musical_key))
                };
                let idx = rows.len();
                by_rev.insert(rev.clone(), idx);
                rows.push(CachedGemmaRow {
                    revision_id: rev,
                    root_id,
                    kind,
                    ext,
                    neg_hay,
                    effective_bpm,
                    canonical_key,
                    vec,
                });
            }
            *guard = Some(GemmaMultimodalCache {
                stamp,
                rows,
                by_rev,
            });
        }
        Ok(guard)
    }

    fn ensure_location_cache(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<LocationIndexCache>>> {
        let conn = self.catalog.conn();
        let data_version: i64 = conn
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |r| r.get(0))?;
        let total_changes: i64 = conn
            .prepare_cached("SELECT total_changes()")?
            .query_row([], |r| r.get(0))?;
        let stamp = (
            data_version,
            self.write_epoch.load(Ordering::Acquire),
            total_changes,
        );
        let mut guard = self
            .location_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let needs_refresh = guard.as_ref().map(|c| c.stamp != stamp).unwrap_or(true);
        if needs_refresh {
            let mut stmt = conn.prepare_cached(
                "SELECT l.head_rev, l.root_id, l.search_key
                 FROM location l
                 WHERE l.live = 1 AND l.head_rev IS NOT NULL
                 ORDER BY l.relpath",
            )?;
            let iter = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            let mut rows = Vec::new();
            for (head_rev, root_id, skey) in iter.flatten() {
                rows.push(LocationSearchRow {
                    head_rev,
                    root_id,
                    search_key_lower: skey.to_ascii_lowercase(),
                });
            }
            let has_rich_segments: bool = conn
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM segment WHERE kind NOT IN ('name', 'acoustic', 'neural') LIMIT 1)",
                )?
                .query_row([], |r| r.get(0))?;
            let has_edges: bool = conn
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM edge LIMIT 1)")?
                .query_row([], |r| r.get(0))?;
            *guard = Some(LocationIndexCache {
                stamp,
                rows,
                has_rich_segments,
                has_edges,
            });
        }
        Ok(guard)
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn all_root_ids(&self) -> Result<Vec<RootId>> {
        Ok(self
            .catalog
            .list_roots()?
            .into_iter()
            .map(|r| r.id)
            .collect())
    }

    pub fn desktop_grant(&self) -> Result<Grant> {
        Ok(Grant::full_desktop(self.all_root_ids()?))
    }

    pub fn scan_root(&self, root_id: &str) -> Result<IndexSummary> {
        let probe = OsVolumeProbe;
        let policy = ScanPolicy::default();
        let clap = self.models.as_ref().and_then(|m| m.clap());
        let gemma = self.models.as_ref().and_then(|m| m.gemma());
        let res = index_root_full_with_neural(
            &self.catalog,
            root_id,
            &probe,
            &policy,
            clap.as_deref(),
            gemma.as_deref(),
        );
        self.bump_write_epoch();
        res
    }

    pub fn scan_root_with_probe(
        &self,
        root_id: &str,
        probe: &dyn VolumeProbe,
    ) -> Result<IndexSummary> {
        let policy = ScanPolicy::default();
        let clap = self.models.as_ref().and_then(|m| m.clap());
        let gemma = self.models.as_ref().and_then(|m| m.gemma());
        let res = index_root_full_with_neural(
            &self.catalog,
            root_id,
            probe,
            &policy,
            clap.as_deref(),
            gemma.as_deref(),
        );
        self.bump_write_epoch();
        res
    }

    pub fn set_root_online(&self, root_id: &str, online: bool) -> Result<()> {
        self.catalog.set_root_online(root_id, online)?;
        self.bump_write_epoch();
        Ok(())
    }

    pub fn remove_root(&self, root_id: &str) -> Result<()> {
        self.catalog.remove_root(root_id)?;
        self.bump_write_epoch();
        Ok(())
    }

    fn effective_roots(&self, grant: &Grant, requested_root: Option<&str>) -> Result<Vec<RootId>> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        if let Some(req) = requested_root {
            if !req.is_empty() && req != "all" {
                if grant.allowed_roots.iter().any(|r| r == req) {
                    return Ok(vec![req.to_string()]);
                }
                // Never broaden scope or leak existence of unauthorized root
                return Ok(vec![]);
            }
        }
        Ok(grant.allowed_roots.clone())
    }

    pub fn status(&self, grant: &Grant) -> Result<StatusResponse> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        let allowed: HashSet<&str> = grant.allowed_roots.iter().map(|s| s.as_str()).collect();
        let all_roots = self.catalog.list_roots()?;
        let mut roots_out = Vec::new();
        let mut total_files = 0usize;
        let mut total_audio = 0usize;
        let mut analyzed_audio = 0usize;
        let mut neural_audio_done = 0usize;
        let mut total_gemma_eligible = 0usize;
        let mut gemma_done = 0usize;
        let mut attention = Vec::new();

        for r in all_roots {
            if !allowed.contains(r.id.as_str()) {
                continue;
            }
            let count: usize = self.catalog.conn().query_row(
                "SELECT count(*) FROM location WHERE root_id = ?1 AND live = 1",
                [&r.id],
                |row| row.get(0),
            )?;
            let last_ns: i64 = self.catalog.conn().query_row(
                "SELECT coalesce(max(h.observed_ns), 0)
                 FROM live_head h JOIN location l ON l.id = h.loc
                 WHERE l.root_id = ?1",
                [&r.id],
                |row| row.get(0),
            )?;
            let audio_cnt: usize = self.catalog.conn().query_row(
                "SELECT count(*) FROM location
                 WHERE root_id = ?1 AND live = 1 AND kind = 'audio'
                   AND lower(ext) NOT IN ('mid', 'midi')",
                [&r.id],
                |row| row.get(0),
            )?;
            let audio_done: usize = self.catalog.conn().query_row(
                "SELECT count(*) FROM live_head h
                 JOIN location l ON l.id = h.loc
                 JOIN audio_features af ON af.digest = h.digest
                 WHERE l.root_id = ?1 AND l.live = 1 AND l.kind = 'audio'
                   AND lower(l.ext) NOT IN ('mid', 'midi')",
                [&r.id],
                |row| row.get(0),
            )?;
            let neural_done: usize = self.catalog.conn().query_row(
                "SELECT count(DISTINCT h.id) FROM live_head h
                 JOIN location l ON l.id = h.loc
                 JOIN neural_embedding ne ON ne.digest = h.digest AND ne.space_id = ?2
                 WHERE l.root_id = ?1 AND l.live = 1 AND l.kind = 'audio'
                   AND lower(l.ext) NOT IN ('mid', 'midi')",
                params![&r.id, CLAP_SPACE_ID],
                |row| row.get(0),
            )?;
            let gemma_elig: usize = self.catalog.conn().query_row(
                "SELECT count(*) FROM location
                 WHERE root_id = ?1 AND live = 1
                   AND (
                     (kind = 'audio' AND lower(ext) NOT IN ('mid', 'midi'))
                     OR lower(ext) IN ('png','jpg','jpeg','webp','gif','bmp','pdf','md','txt','lrc','srt','vtt','svg')
                     OR kind = 'document'
                   )",
                [&r.id],
                |row| row.get(0),
            )?;
            let gemma_cnt: usize = self.catalog.conn().query_row(
                "SELECT count(DISTINCT h.id) FROM live_head h
                 JOIN location l ON l.id = h.loc
                 JOIN neural_embedding ne ON ne.digest = h.digest AND ne.space_id = ?2
                 WHERE l.root_id = ?1 AND l.live = 1",
                params![&r.id, GEMMA_SPACE_ID],
                |row| row.get(0),
            )?;
            total_files += count;
            total_audio += audio_cnt;
            analyzed_audio += audio_done;
            neural_audio_done += neural_done;
            total_gemma_eligible += gemma_elig;
            gemma_done += gemma_cnt;

            // Unresolved reader references show up in attention!
            let mut unresolved = self.catalog.conn().prepare(
                "SELECT e.raw_ref FROM edge e
                 JOIN live_head h ON h.id = e.src
                 JOIN location l ON l.id = h.loc
                 WHERE l.root_id = ?1 AND e.target_loc IS NULL AND e.target_rev IS NULL AND e.raw_ref IS NOT NULL",
            )?;
            let rows = unresolved.query_map([&r.id], |row| row.get::<_, String>(0))?;
            for raw in rows.flatten() {
                attention.push(AttentionItemDto {
                    path: raw,
                    reason: "Referenced asset missing on disk".into(),
                    root_id: r.id.clone(),
                });
            }

            roots_out.push(RootStatusDto {
                id: r.id,
                label: if r.label.is_empty() {
                    "Root".into()
                } else {
                    r.label
                },
                mount_path: if grant.allow_paths {
                    String::from_utf8_lossy(&r.mount_path).into_owned()
                } else {
                    "<redacted>".into()
                },
                volume_token: r.volume_token,
                online: r.online,
                file_count: count,
                last_scan_ns: last_ns,
            });
        }

        let stages = vec![
            StageStatusDto {
                name: "Names and metadata".into(),
                completed: total_files,
                remaining: 0,
                status: "Complete".into(),
            },
            StageStatusDto {
                name: "Audio peaks & timbre".into(),
                completed: analyzed_audio,
                remaining: total_audio.saturating_sub(analyzed_audio),
                status: if analyzed_audio >= total_audio {
                    "Complete".into()
                } else {
                    "Running".into()
                },
            },
            StageStatusDto {
                name: "Neural audio (LAION CLAP 512-d)".into(),
                completed: neural_audio_done,
                remaining: total_audio.saturating_sub(neural_audio_done),
                status: if self.models.as_ref().and_then(|m| m.clap()).is_none() {
                    "Model not installed".into()
                } else if neural_audio_done >= total_audio {
                    "Complete".into()
                } else {
                    "Indexing".into()
                },
            },
            StageStatusDto {
                name: "Multimodal neural (EmbeddingGemma 2 768-d)".into(),
                completed: gemma_done,
                remaining: total_gemma_eligible.saturating_sub(gemma_done),
                status: if self.models.as_ref().and_then(|m| m.gemma()).is_none() {
                    "Model not installed".into()
                } else if gemma_done >= total_gemma_eligible {
                    "Complete".into()
                } else {
                    "Indexing".into()
                },
            },
            StageStatusDto {
                name: "Project links (FLP & glTF)".into(),
                completed: total_files,
                remaining: 0,
                status: "Complete".into(),
            },
        ];

        let extensions = vec![
            ExtensionInfoDto {
                id: "motif.reader.flp".into(),
                name: "FL Studio projects".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "Reads sample references, BPM, and channel names from .flp and zipped projects.".into(),
                kind: "reader".into(),
                access: "Selected file bytes · No network".into(),
                provides: "References, channel names, project version".into(),
                enabled: true,
                status: "Installed".into(),
            },
            ExtensionInfoDto {
                id: "motif.reader.gltf".into(),
                name: "glTF scenes".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "Meshes, triangle counts, bounds, materials, and external texture/buffer URIs.".into(),
                kind: "reader".into(),
                access: "Selected file bytes · No network".into(),
                provides: "Geometry facts, scene hierarchy, texture links".into(),
                enabled: true,
                status: "Installed".into(),
            },
            ExtensionInfoDto {
                id: "motif.reader.wav".into(),
                name: "WAV audio & 90-d DSP".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "Native WAV peak pyramids, loudness, and 90-value spectral/envelope similarity.".into(),
                kind: "reader".into(),
                access: "Selected file bytes · No network".into(),
                provides: "Peak tiles, audio stats, timbre similarity".into(),
                enabled: true,
                status: "Installed".into(),
            },
            ExtensionInfoDto {
                id: "motif.host.blender".into(),
                name: "Blender".into(),
                version: "4.5 LTS".into(),
                description: "Record render export receipts and browse indexed 3D assets.".into(),
                kind: "host".into(),
                access: "Scoped local pipe · Export receipts".into(),
                provides: "Export receipts, scene snapshots".into(),
                enabled: true,
                status: "Ready".into(),
            },
            ExtensionInfoDto {
                id: "motif.mcp.server".into(),
                name: "MCP server".into(),
                version: "2026-07-28".into(),
                description: "Read-only scoped agent access over stdio with revocation enforcement.".into(),
                kind: "host".into(),
                access: "Granted collections · Metadata only by default".into(),
                provides: "motif_search, motif_inspect, motif_links, motif_status".into(),
                enabled: true,
                status: "Ready".into(),
            },
        ];

        Ok(StatusResponse {
            roots: roots_out,
            indexing: IndexingStatusDto {
                percent: if total_audio == 0 || analyzed_audio >= total_audio {
                    100
                } else {
                    ((analyzed_audio * 100) / total_audio.max(1)).min(99) as u8
                },
                scanned: total_files,
                total: total_files,
                paused: self.is_paused(),
                stages,
                attention,
            },
            extensions,
        })
    }

    pub fn search(&self, grant: &Grant, params: &SearchParams) -> Result<SearchResponse> {
        let start = Instant::now();
        let allowed = self.effective_roots(grant, params.root.as_deref())?;
        if allowed.is_empty() {
            return Ok(SearchResponse {
                items: vec![],
                total: 0,
                chips: vec![],
                next_cursor: None,
                query_ms: start.elapsed().as_secs_f64() * 1000.0,
                excluded_unknown_bpm: 0,
            });
        }

        let parsed = parse_query(&params.q);
        let chips: Vec<SearchChipDto> = parsed
            .chips
            .iter()
            .map(|c| SearchChipDto {
                kind: serde_json::to_string(&c.kind)
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_string(),
                label: c.label.clone(),
                raw: c.label.clone(),
            })
            .collect();

        let limit = if params.limit == 0 {
            50
        } else {
            params.limit.min(500)
        };

        // Determine candidate revision IDs + reasons + matched lyric/text snippets
        let mut reasons_by_rev: HashMap<String, Vec<String>> = HashMap::new();
        let mut excerpt_by_rev: HashMap<String, String> = HashMap::new();
        let mut ordered_revs: Vec<String> = Vec::new();

        // Natural-language & Semantic Acoustic query understanding:
        // Recognize both conversational phrases ("oh the song where I went midnight")
        // AND acoustic sound queries ("distorted bass", "punchy kick", "warm dark pad", "140 bpm").
        let sem_q = parse_semantic_audio_query(&params.q);
        let nl = analyze_natural_query(&parsed.terms);
        let effective_terms: Vec<String> = if nl.content_terms.is_empty() {
            parsed.terms.clone()
        } else {
            nl.content_terms.clone()
        };
        let pure_intent_query = parsed.exact_phrases.is_empty()
            && !sem_q.has_signal()
            && nl.intent_kind.is_some()
            && nl.content_terms.is_empty();

        // Structured filters are computed early so semantic candidates can be
        // pre-filtered before truncating to the top semantic hits.
        let bpm_min = params.bpm_min.or_else(|| parsed.bpm.map(|b| b.min));
        let bpm_max = params.bpm_max.or_else(|| parsed.bpm.map(|b| b.max));
        let key_filter = params
            .key
            .clone()
            .filter(|k| !k.is_empty())
            .or_else(|| parsed.key.clone());
        let kind_filter = params
            .kind
            .clone()
            .filter(|k| !k.is_empty() && k != "all" && k != "library")
            .or_else(|| {
                if pure_intent_query {
                    nl.intent_kind.clone()
                } else {
                    None
                }
            });

        let allowed_set: HashSet<&str> = allowed.iter().map(|s| s.as_str()).collect();
        let allowed_json = serde_json::to_string(&allowed)?;
        let negated_lower: Vec<String> = parsed
            .negated_terms
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let key_filter_norm = key_filter.as_deref().map(normalize_musical_key);

        let loc_cache_guard = self.ensure_location_cache()?;
        let loc_cache = loc_cache_guard.as_ref().expect("location cache initialized");
        let mut sem_cache_guard: Option<std::sync::MutexGuard<'_, Option<SemanticAudioCache>>> =
            None;

        let has_text = !parsed.exact_phrases.is_empty() || !parsed.terms.is_empty();
        if has_text && !pure_intent_query {
            let mut routes: Vec<RouteInput> = Vec::new();
            // Route 1: Exact path/stem/filename lookup
            let mut exact_hits = Vec::new();
            for q_lit in parsed
                .exact_phrases
                .iter()
                .chain(effective_terms.iter())
                .chain(std::iter::once(&params.q))
            {
                let trimmed = q_lit.trim().trim_matches('"');
                if trimmed.is_empty() {
                    continue;
                }
                for hit in self.catalog.exact_lookup(trimmed, &allowed)? {
                    exact_hits.push(RankedHit {
                        revision_id: hit.revision_id.clone(),
                        segment_id: None,
                        locator: None,
                        score: 1.0,
                        reason: format!("exact:{trimmed}"),
                    });
                    reasons_by_rev
                        .entry(hit.revision_id)
                        .or_default()
                        .push(format!("exact:{trimmed}"));
                }
            }
            if !exact_hits.is_empty() {
                routes.push(RouteInput {
                    name: "exact".into(),
                    weight: 2.0,
                    hits: exact_hits,
                });
            }

            // Route 2: FTS5 segment search (names + lyrics + audio tags + document paragraphs + glTF/FLP nodes)
            let mut fts_hits = Vec::new();
            let mut term_hit_counts: HashMap<String, usize> = HashMap::new();
            for phrase in &parsed.exact_phrases {
                for hit in self.catalog.fts_search(phrase, &allowed, 100)? {
                    if grant.allow_excerpts && hit.locator.as_deref() != Some("path") {
                        if let Some(ref snip) = hit.summary {
                            excerpt_by_rev
                                .entry(hit.revision_id.clone())
                                .or_insert_with(|| snip.chars().take(180).collect());
                        }
                    }
                    fts_hits.push(RankedHit {
                        revision_id: hit.revision_id.clone(),
                        segment_id: hit.segment_id.map(|id| id.to_string()),
                        locator: hit.locator.map(Value::String),
                        score: hit.score.map(|s| -s).unwrap_or(0.5) + 1.0,
                        reason: format!("phrase:{phrase}"),
                    });
                    reasons_by_rev
                        .entry(hit.revision_id)
                        .or_default()
                        .push(format!("phrase:{phrase}"));
                }
            }
            let has_rich_segments = loc_cache.has_rich_segments;
            let clap_ready = self
                .models
                .as_ref()
                .and_then(|m| m.clap())
                .is_some();
            for term in &effective_terms {
                let mut seen_for_term: HashSet<String> = HashSet::new();
                // Exact FTS5 token + prefix match (`term*`)
                for hit in self.catalog.fts_search(term, &allowed, 100)? {
                    // Avoid double-counting or word-splitting auto-generated acoustic/neural tags
                    // when real neural CLAP (Route 3A) or semantic audio (Route 3B) is active.
                    if (clap_ready || sem_q.has_signal())
                        && !parsed.is_literal_id
                        && matches!(hit.locator.as_deref(), Some("descriptors") | Some("clap"))
                    {
                        continue;
                    }
                    if seen_for_term.insert(hit.revision_id.clone()) {
                        *term_hit_counts.entry(hit.revision_id.clone()).or_default() += 1;
                    }
                    if grant.allow_excerpts && hit.locator.as_deref() != Some("path") {
                        if let Some(ref snip) = hit.summary {
                            excerpt_by_rev
                                .entry(hit.revision_id.clone())
                                .or_insert_with(|| snip.chars().take(180).collect());
                        }
                    }
                    fts_hits.push(RankedHit {
                        revision_id: hit.revision_id.clone(),
                        segment_id: hit.segment_id.map(|id| id.to_string()),
                        locator: hit.locator.map(Value::String),
                        score: hit.score.map(|s| -s).unwrap_or(0.5),
                        reason: format!("match:{term}"),
                    });
                    reasons_by_rev
                        .entry(hit.revision_id)
                        .or_default()
                        .push(format!("match:{term}"));
                }
                // Substring filename + path fallback (in-memory scan when no SQL LIKE wildcards)
                let term_lower = term.to_ascii_lowercase();
                if !term_lower.contains('_') && !term_lower.contains('%') {
                    let mut matched = 0usize;
                    for row in &loc_cache.rows {
                        if !allowed_set.contains(row.root_id.as_str()) {
                            continue;
                        }
                        if row.search_key_lower.contains(term_lower.as_str()) {
                            let rev = row.head_rev.clone();
                            if seen_for_term.insert(rev.clone()) {
                                *term_hit_counts.entry(rev.clone()).or_default() += 1;
                            }
                            fts_hits.push(RankedHit {
                                revision_id: rev.clone(),
                                segment_id: None,
                                locator: None,
                                score: 0.45,
                                reason: format!("name:{term}"),
                            });
                            reasons_by_rev
                                .entry(rev)
                                .or_default()
                                .push(format!("name:{term}"));
                            matched += 1;
                            if matched >= 100 {
                                break;
                            }
                        }
                    }
                } else {
                    let pattern = format!("%{term_lower}%");
                    let mut stmt = self.catalog.conn().prepare_cached(
                        "SELECT l.head_rev FROM location l
                         WHERE l.live = 1
                           AND l.head_rev IS NOT NULL
                           AND l.root_id IN (SELECT value FROM json_each(?1))
                           AND lower(l.search_key) LIKE ?2
                         ORDER BY l.relpath LIMIT 100",
                    )?;
                    let rows =
                        stmt.query_map(params![&allowed_json, &pattern], |r| r.get::<_, String>(0))?;
                    for rev in rows.flatten() {
                        if seen_for_term.insert(rev.clone()) {
                            *term_hit_counts.entry(rev.clone()).or_default() += 1;
                        }
                        fts_hits.push(RankedHit {
                            revision_id: rev.clone(),
                            segment_id: None,
                            locator: None,
                            score: 0.45,
                            reason: format!("name:{term}"),
                        });
                        reasons_by_rev
                            .entry(rev)
                            .or_default()
                            .push(format!("name:{term}"));
                    }
                }
                // Substring search inside segment text (lyrics, audio tags, document paragraphs)
                if has_rich_segments {
                    let pattern = format!("%{term_lower}%");
                    let mut seg_stmt = self.catalog.conn().prepare_cached(
                        "SELECT s.rev, s.kind, s.summary FROM segment s
                         JOIN location l ON l.head_rev = s.rev AND l.live = 1
                         WHERE l.root_id IN (SELECT value FROM json_each(?1))
                           AND s.kind NOT IN ('name', 'acoustic', 'neural')
                           AND lower(s.summary) LIKE ?2
                         LIMIT 60",
                    )?;
                    let seg_rows = seg_stmt.query_map(
                        params![&allowed_json, &pattern],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )?;
                    for (rev, seg_kind, summary) in seg_rows.flatten() {
                        if seen_for_term.insert(rev.clone()) {
                            *term_hit_counts.entry(rev.clone()).or_default() += 1;
                        }
                        if grant.allow_excerpts {
                            excerpt_by_rev
                                .entry(rev.clone())
                                .or_insert_with(|| summary.chars().take(180).collect());
                        }
                        fts_hits.push(RankedHit {
                            revision_id: rev.clone(),
                            segment_id: None,
                            locator: None,
                            score: 0.65,
                            reason: format!("{seg_kind}:{term}"),
                        });
                        reasons_by_rev
                            .entry(rev)
                            .or_default()
                            .push(format!("{seg_kind}:{term}"));
                    }
                }
            }

            // Boost multi-term coverage so items matching MORE words in a natural phrase rank first!
            if effective_terms.len() > 1 {
                for h in &mut fts_hits {
                    let count = term_hit_counts.get(&h.revision_id).copied().unwrap_or(1);
                    h.score += (count as f64) * 1.5;
                }
            }
            // Routes are fused by rank, so the boosted scores must actually be sorted.
            fts_hits.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.revision_id.cmp(&b.revision_id))
            });

            // Route 3A: Real Neural CLAP Audio-Text Search (512-d ONNX embeddings!)
            // Understands ANY natural-language audio query (instruments, genres, vocals,
            // moods, effects, production styles) even with opaque filenames & zero tags.
            let audio_eligible_kind = kind_filter
                .as_deref()
                .map(|k| k == "audio")
                .unwrap_or(true)
                && (parsed.kinds.is_empty() || parsed.kinds.iter().any(|k| k == "audio"));
            let mut neural_route_fired = false;
            if audio_eligible_kind && !parsed.is_literal_id {
                if let Some(clap) = self.models.as_ref().and_then(|m| m.clap()) {
                    let neural_query_text = if !parsed.exact_phrases.is_empty() {
                        parsed.exact_phrases.join(" ")
                    } else if !effective_terms.is_empty() {
                        effective_terms.join(" ")
                    } else {
                        parsed.terms.join(" ")
                    };
                    if !neural_query_text.trim().is_empty() {
                        if let Ok(mut q_vec) = clap.encode_query(&neural_query_text) {
                            let mut neg_vecs: Vec<[f32; CLAP_DIM]> = Vec::new();
                            for neg in &negated_lower {
                                if let Ok(nv) = clap.encode_query(neg) {
                                    neg_vecs.push(nv);
                                }
                            }
                            if !neg_vecs.is_empty() {
                                for nv in &neg_vecs {
                                    for i in 0..CLAP_DIM {
                                        q_vec[i] -= 0.42 * nv[i];
                                    }
                                }
                                let _ = neural_l2_normalize(&mut q_vec);
                            }
                            let nguard = self.ensure_neural_cache()?;
                            if let Some(ncache) = nguard.as_ref() {
                                let mut scored: Vec<(f32, u64, usize)> = Vec::new();
                                for (idx, row) in ncache.rows.iter().enumerate() {
                                    if !allowed_set.contains(row.root_id.as_str()) {
                                        continue;
                                    }
                                    if !parsed.extensions.is_empty()
                                        && !parsed
                                            .extensions
                                            .iter()
                                            .any(|e| e.eq_ignore_ascii_case(&row.ext))
                                    {
                                        continue;
                                    }
                                    if !negated_lower.is_empty()
                                        && negated_lower
                                            .iter()
                                            .any(|neg| row.neg_hay.contains(neg.as_str()))
                                    {
                                        continue;
                                    }
                                    if bpm_min.is_some() || bpm_max.is_some() {
                                        let Some(b) = row.effective_bpm else {
                                            continue;
                                        };
                                        if let Some(lo) = bpm_min {
                                            if (b as f32) < lo {
                                                continue;
                                            }
                                        }
                                        if let Some(hi) = bpm_max {
                                            if (b as f32) > hi {
                                                continue;
                                            }
                                        }
                                    }
                                    if let Some(ref kf_norm) = key_filter_norm {
                                        if row.canonical_key.as_deref() != Some(kf_norm.as_str()) {
                                            continue;
                                        }
                                    }
                                    if !neg_vecs.is_empty() {
                                        let violates_neg = neg_vecs.iter().any(|nv| {
                                            row.windows
                                                .iter()
                                                .any(|w| neural_cosine(&w.vec, nv) >= 0.28)
                                        });
                                        if violates_neg {
                                            continue;
                                        }
                                    }
                                    let mut best_s = f32::NEG_INFINITY;
                                    let mut best_ms = 0u64;
                                    for w in &row.windows {
                                        let s = neural_cosine(&q_vec, &w.vec);
                                        if s > best_s {
                                            best_s = s;
                                            best_ms = w.start_ms;
                                        }
                                    }
                                    if best_s >= 0.16 {
                                        scored.push((best_s, best_ms, idx));
                                    }
                                }
                                if !scored.is_empty() {
                                    scored.sort_by(|a, b| {
                                        b.0.partial_cmp(&a.0)
                                            .unwrap_or(std::cmp::Ordering::Equal)
                                            .then_with(|| {
                                                ncache.rows[a.2]
                                                    .revision_id
                                                    .cmp(&ncache.rows[b.2].revision_id)
                                            })
                                    });
                                    let top_score = scored[0].0;
                                    let cutoff = (top_score - 0.18).max(0.16);
                                    scored.retain(|(s, _, _)| *s >= cutoff);
                                    scored.truncate(100);

                                    let mut clap_hits = Vec::with_capacity(scored.len());
                                    for (s, start_ms, idx) in scored {
                                        let rev = ncache.rows[idx].revision_id.clone();
                                        let pct = (s * 100.0).round().clamp(0.0, 100.0) as i32;
                                        let reason = if start_ms >= 1000 {
                                            let sec = start_ms / 1000;
                                            format!(
                                                "neural:clap ({pct}% @ {}:{:02})",
                                                sec / 60,
                                                sec % 60
                                            )
                                        } else {
                                            format!("neural:clap ({pct}%)")
                                        };
                                        reasons_by_rev
                                            .entry(rev.clone())
                                            .or_default()
                                            .push(reason.clone());
                                        clap_hits.push(RankedHit {
                                            revision_id: rev,
                                            segment_id: None,
                                            locator: if start_ms >= 1000 {
                                                Some(json!({ "start_ms": start_ms }))
                                            } else {
                                                None
                                            },
                                            score: s as f64,
                                            reason,
                                        });
                                    }
                                    if !clap_hits.is_empty() {
                                        neural_route_fired = true;
                                        routes.push(RouteInput {
                                            name: "neural_clap".into(),
                                            weight: 2.6,
                                            hits: clap_hits,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Route 3B: Physical Acoustic DSP Search (in-memory zero-JSON cache!)
            // Acts as high-speed physical fallback when CLAP isn't installed and adds
            // physical BPM/key/envelope corroboration alongside CLAP.
            if sem_q.has_signal() && !parsed.is_literal_id {
                let guard = self.ensure_semantic_cache()?;
                if let Some(cache) = guard.as_ref() {
                    let mut scored: Vec<(f32, usize, Vec<String>)> = Vec::new();
                    for (idx, row) in cache.rows.iter().enumerate() {
                        if !allowed_set.contains(row.root_id.as_str()) {
                            continue;
                        }
                        // Apply kind/ext eligibility BEFORE scoring and truncating to top 100.
                        if let Some(ref kf) = kind_filter {
                            let matches_kind = row.kind == *kf
                                || (kf == "audio" && row.ext.eq_ignore_ascii_case("flp"));
                            if !matches_kind {
                                continue;
                            }
                        }
                        if !parsed.kinds.is_empty()
                            && !parsed.kinds.iter().any(|k| k == &row.kind)
                        {
                            continue;
                        }
                        if !parsed.extensions.is_empty()
                            && !parsed
                                .extensions
                                .iter()
                                .any(|e| e.eq_ignore_ascii_case(&row.ext))
                        {
                            continue;
                        }
                        if !negated_lower.is_empty()
                            && negated_lower.iter().any(|neg| row.neg_hay.contains(neg.as_str()))
                        {
                            continue;
                        }
                        // Apply BPM/key eligibility BEFORE scoring and truncating to top 100.
                        if bpm_min.is_some() || bpm_max.is_some() {
                            let Some(b) = row.effective_bpm else {
                                continue;
                            };
                            if let Some(lo) = bpm_min {
                                if (b as f32) < lo {
                                    continue;
                                }
                            }
                            if let Some(hi) = bpm_max {
                                if (b as f32) > hi {
                                    continue;
                                }
                            }
                        }
                        if let Some(ref kf_norm) = key_filter_norm {
                            if row.canonical_key.as_deref() != Some(kf_norm.as_str()) {
                                continue;
                            }
                        }
                        // Negated terms also exclude semantic candidates whose acoustic tags violate them.
                        if !negated_lower.is_empty()
                            && negated_lower.iter().any(|neg| {
                                row.tags_lower
                                    .iter()
                                    .any(|t| t.contains(neg.as_str()))
                            })
                        {
                            continue;
                        }
                        if let Some(m) = score_audio_semantic(
                            &sem_q,
                            &row.profile,
                            &row.semantic_vec,
                            &row.profile.tags,
                            row.af_bpm,
                            row.af_key.as_deref(),
                        ) {
                            scored.push((m.score, idx, m.reasons));
                        }
                    }

                    if !scored.is_empty() {
                        let cmp = |a: &(f32, usize, Vec<String>),
                                   b: &(f32, usize, Vec<String>)| {
                            b.0.partial_cmp(&a.0)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| {
                                    cache.rows[a.1]
                                        .revision_id
                                        .cmp(&cache.rows[b.1].revision_id)
                                })
                        };
                        if scored.len() > 100 {
                            scored.select_nth_unstable_by(100, cmp);
                            scored.truncate(100);
                        }
                        scored.sort_by(cmp);

                        let mut sem_hits: Vec<RankedHit> = Vec::with_capacity(scored.len());
                        for (score, idx, reasons) in scored {
                            let rev = cache.rows[idx].revision_id.clone();
                            let first_reason = reasons
                                .first()
                                .cloned()
                                .unwrap_or_else(|| "acoustic".into());
                            reasons_by_rev
                                .entry(rev.clone())
                                .or_default()
                                .extend(reasons);
                            sem_hits.push(RankedHit {
                                revision_id: rev,
                                segment_id: None,
                                locator: None,
                                score: score as f64,
                                reason: first_reason,
                            });
                        }
                        let sem_weight = if neural_route_fired {
                            0.65
                        } else if sem_q.residual_text.trim().is_empty() {
                            1.85
                        } else {
                            0.55
                        };
                        routes.push(RouteInput {
                            name: "semantic_audio".into(),
                            weight: sem_weight,
                            hits: sem_hits,
                        });
                    }
                }
                sem_cache_guard = Some(guard);
            }

            // Route 3C: Real EmbeddingGemma 2 Multimodal Search (768-d unified Text + Image + PDF + Audio!)
            if !parsed.is_literal_id {
                if let Some(gemma) = self.models.as_ref().and_then(|m| m.gemma()) {
                    let gemma_query_text = if !parsed.exact_phrases.is_empty() {
                        parsed.exact_phrases.join(" ")
                    } else if !effective_terms.is_empty() {
                        effective_terms.join(" ")
                    } else {
                        parsed.terms.join(" ")
                    };
                    if !gemma_query_text.trim().is_empty() {
                        if let Ok(mut q_vec) = gemma.encode_query(&gemma_query_text) {
                            let mut neg_vecs: Vec<[f32; GEMMA_DIM]> = Vec::new();
                            for neg in &negated_lower {
                                if let Ok(nv) = gemma.encode_query(neg) {
                                    neg_vecs.push(nv);
                                }
                            }
                            if !neg_vecs.is_empty() {
                                for nv in &neg_vecs {
                                    for i in 0..GEMMA_DIM {
                                        q_vec[i] -= 0.35 * nv[i];
                                    }
                                }
                                let _ = gemma_l2_normalize(&mut q_vec);
                            }
                            let gguard = self.ensure_gemma_cache()?;
                            if let Some(gcache) = gguard.as_ref() {
                                let mut scored: Vec<(f32, usize)> = Vec::new();
                                for (idx, row) in gcache.rows.iter().enumerate() {
                                    if !allowed_set.contains(row.root_id.as_str()) {
                                        continue;
                                    }
                                    if let Some(ref kf) = kind_filter {
                                        let matches_kind = row.kind == *kf
                                            || (kf == "audio" && row.ext.eq_ignore_ascii_case("flp"));
                                        if !matches_kind {
                                            continue;
                                        }
                                    }
                                    if !parsed.kinds.is_empty()
                                        && !parsed.kinds.iter().any(|k| k == &row.kind)
                                    {
                                        continue;
                                    }
                                    if !parsed.extensions.is_empty()
                                        && !parsed
                                            .extensions
                                            .iter()
                                            .any(|e| e.eq_ignore_ascii_case(&row.ext))
                                    {
                                        continue;
                                    }
                                    if !negated_lower.is_empty()
                                        && negated_lower
                                            .iter()
                                            .any(|neg| row.neg_hay.contains(neg.as_str()))
                                    {
                                        continue;
                                    }
                                    if bpm_min.is_some() || bpm_max.is_some() {
                                        let Some(b) = row.effective_bpm else {
                                            continue;
                                        };
                                        if let Some(lo) = bpm_min {
                                            if (b as f32) < lo {
                                                continue;
                                            }
                                        }
                                        if let Some(hi) = bpm_max {
                                            if (b as f32) > hi {
                                                continue;
                                            }
                                        }
                                    }
                                    if let Some(ref kf_norm) = key_filter_norm {
                                        if row.canonical_key.as_deref() != Some(kf_norm.as_str()) {
                                            continue;
                                        }
                                    }
                                    let s = gemma_cosine(&q_vec, &row.vec);
                                    if !neg_vecs.is_empty() {
                                        let violates_neg = neg_vecs
                                            .iter()
                                            .any(|nv| gemma_cosine(&row.vec, nv) > s + 0.04);
                                        if violates_neg {
                                            continue;
                                        }
                                    }
                                    if s >= 0.58 {
                                        scored.push((s, idx));
                                    }
                                }
                                if !scored.is_empty() {
                                    scored.sort_by(|a, b| {
                                        b.0.partial_cmp(&a.0)
                                            .unwrap_or(std::cmp::Ordering::Equal)
                                            .then_with(|| {
                                                gcache.rows[a.1]
                                                    .revision_id
                                                    .cmp(&gcache.rows[b.1].revision_id)
                                            })
                                    });
                                    let top_score = scored[0].0;
                                    let cutoff = (top_score - 0.14).max(0.58);
                                    scored.retain(|(s, _)| *s >= cutoff);
                                    scored.truncate(100);

                                    let mut gemma_hits = Vec::with_capacity(scored.len());
                                    for (s, idx) in scored {
                                        let rev = gcache.rows[idx].revision_id.clone();
                                        let pct = (s * 100.0).round().clamp(0.0, 100.0) as i32;
                                        let reason = format!("neural:gemma ({pct}%)");
                                        reasons_by_rev
                                            .entry(rev.clone())
                                            .or_default()
                                            .push(reason.clone());
                                        gemma_hits.push(RankedHit {
                                            revision_id: rev,
                                            segment_id: None,
                                            locator: None,
                                            score: s as f64,
                                            reason,
                                        });
                                    }
                                    if !gemma_hits.is_empty() {
                                        routes.push(RouteInput {
                                            name: "neural_gemma".into(),
                                            weight: if neural_route_fired { 1.85 } else { 2.45 },
                                            hits: gemma_hits,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Route 4: Typo-tolerant fuzzy fallback across live names & segments when lexical hits are sparse
            if fts_hits.len() < 8 && !effective_terms.is_empty() && !sem_q.has_signal() {
                let mut fuzzy_hits = Vec::new();
                let mut cand_stmt = self.catalog.conn().prepare_cached(
                    "SELECT h.id, l.search_key, l.kind, l.ext FROM location l
                     JOIN revision h ON h.id = l.head_rev
                     WHERE l.live = 1
                       AND l.root_id IN (SELECT value FROM json_each(?1))
                     ORDER BY h.mtime_ns DESC LIMIT 600",
                )?;
                let cands = cand_stmt.query_map([&allowed_json], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?;
                for (rev, skey, kind, ext) in cands.flatten() {
                    let s = fuzzy_match_score(&skey, &effective_terms);
                    if s >= 0.45 {
                        let intent_boost = if nl.intent_kind.as_deref() == Some(kind.as_str())
                            || (nl.intent_kind.as_deref() == Some("audio")
                                && ext.eq_ignore_ascii_case("flp"))
                        {
                            0.35
                        } else {
                            0.0
                        };
                        fuzzy_hits.push(RankedHit {
                            revision_id: rev.clone(),
                            segment_id: None,
                            locator: None,
                            score: s + intent_boost,
                            reason: "fuzzy".into(),
                        });
                        reasons_by_rev
                            .entry(rev)
                            .or_default()
                            .push("fuzzy".into());
                    }
                }
                if !fuzzy_hits.is_empty() {
                    routes.push(RouteInput {
                        name: "fuzzy".into(),
                        weight: 0.7,
                        hits: fuzzy_hits,
                    });
                }
            }

            if !fts_hits.is_empty() {
                routes.push(RouteInput {
                    name: "lexical".into(),
                    weight: 1.0,
                    hits: fts_hits,
                });
            }

            let fused = fuse_routes(&routes, 60.0, parsed.is_literal_id, 500);
            for f in fused {
                ordered_revs.push(f.revision_id);
            }
        } else {
            // Browse all live heads in authorized roots, most recently modified first
            // (also handles pure media-intent queries like "song", "my beats", "3d models"!)
            let mut stmt = self.catalog.conn().prepare_cached(
                "SELECT h.id FROM location l
                 JOIN revision h ON h.id = l.head_rev
                 WHERE l.live = 1
                   AND l.root_id IN (SELECT value FROM json_each(?1))
                 ORDER BY h.mtime_ns DESC, l.relpath ASC
                 LIMIT 500",
            )?;
            let rows = stmt.query_map([&allowed_json], |r| r.get::<_, String>(0))?;
            for rev in rows.flatten() {
                if let Some(ref label) = nl.intent_label {
                    reasons_by_rev
                        .entry(rev.clone())
                        .or_default()
                        .push(format!("intent:{label}"));
                }
                ordered_revs.push(rev);
            }
        }

        // Hydrate items and apply structured filters (kind, ext, negated terms, BPM, key)
        let has_edges = loc_cache.has_edges;
        let cache_ref = sem_cache_guard.as_ref().and_then(|g| g.as_ref());
        let mut excluded_unknown_bpm = 0usize;
        let mut filtered: Vec<SearchItemDto> = Vec::new();
        for rev_id in ordered_revs {
            let Some(mut item) = self.hydrate_item_inner(
                &rev_id,
                grant,
                &allowed,
                &allowed_set,
                has_edges,
                cache_ref,
            )?
            else {
                continue;
            };
            if let Some(reasons) = reasons_by_rev.get(&rev_id) {
                let mut uniq: Vec<String> = Vec::new();
                for r in reasons {
                    if !uniq.contains(r) {
                        uniq.push(r.clone());
                    }
                }
                item.why = uniq;
            }
            if grant.allow_excerpts {
                if let Some(excerpt) = excerpt_by_rev.get(&rev_id) {
                    item.matched_excerpt = Some(excerpt.clone());
                }
            } else {
                item.matched_excerpt = None;
            }

            // Kind filter
            if let Some(ref kf) = kind_filter {
                let matches_kind = item.kind == *kf
                    || (kf == "audio" && item.ext.eq_ignore_ascii_case("flp"));
                if !matches_kind {
                    continue;
                }
            }
            if !parsed.kinds.is_empty() && !parsed.kinds.iter().any(|k| k == &item.kind) {
                continue;
            }
            if !parsed.extensions.is_empty()
                && !parsed
                    .extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&item.ext))
            {
                continue;
            }
            // Negated terms
            if !negated_lower.is_empty() {
                let hay = format!("{} {}", item.display_name, item.relpath).to_ascii_lowercase();
                if negated_lower.iter().any(|neg| hay.contains(neg.as_str())) {
                    continue;
                }
            }
            // BPM range filter (strict: skips unknowns and tracks excluded count!)
            if bpm_min.is_some() || bpm_max.is_some() {
                let bpm_val = item
                    .audio
                    .as_ref()
                    .and_then(|a| a.bpm)
                    .or_else(|| item.metadata.get("bpm").and_then(|v| v.as_f64()));
                match bpm_val {
                    None => {
                        excluded_unknown_bpm += 1;
                        continue;
                    }
                    Some(b) => {
                        if let Some(lo) = bpm_min {
                            if (b as f32) < lo {
                                continue;
                            }
                        }
                        if let Some(hi) = bpm_max {
                            if (b as f32) > hi {
                                continue;
                            }
                        }
                    }
                }
            }
            // Musical key filter (handles Fm / F:min / "F minor" / C#m / Db minor / Cmaj / C)
            if let Some(ref kf_norm) = key_filter_norm {
                let k_val = item
                    .audio
                    .as_ref()
                    .and_then(|a| a.key.as_deref())
                    .or_else(|| item.metadata.get("musical_key").and_then(|v| v.as_str()));
                if k_val.map(normalize_musical_key).as_deref() != Some(kf_norm.as_str()) {
                    continue;
                }
            }
            filtered.push(item);
        }

        // Offset cursor pagination (cursor = offset string validated against grant)
        let offset: usize = match params.cursor.as_deref() {
            None | Some("") => 0,
            Some(c) => c.parse::<usize>().map_err(|_| BrokerError::InvalidCursor)?,
        };
        let total = filtered.len();
        let page: Vec<SearchItemDto> = filtered.into_iter().skip(offset).take(limit).collect();
        let next_cursor = if offset + page.len() < total {
            Some((offset + page.len()).to_string())
        } else {
            None
        };

        Ok(SearchResponse {
            items: page,
            total,
            chips,
            next_cursor,
            query_ms: start.elapsed().as_secs_f64() * 1000.0,
            excluded_unknown_bpm,
        })
    }

    pub fn inspect(&self, grant: &Grant, revision_id: &str) -> Result<ItemDetailResponse> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        let allowed = &grant.allowed_roots;
        let item = self
            .hydrate_item(revision_id, grant, allowed)?
            .ok_or(BrokerError::Unavailable)?;

        // Segments (respect allow_excerpts for content text!)
        let mut seg_stmt = self.catalog.conn().prepare(
            "SELECT id, kind, locator, summary FROM segment WHERE rev = ?1 ORDER BY id",
        )?;
        let segments: Vec<SegmentDto> = seg_stmt
            .query_map([revision_id], |r| {
                Ok(SegmentDto {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    locator: r.get(2)?,
                    summary: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|s| grant.allow_excerpts || s.kind == "name" || s.kind == "node")
            .collect();

        // Incoming edges (both pointing to this location AND pointing to this exact revision)
        let mut incoming = Vec::new();
        let mut seen_edge_ids = HashSet::new();
        for target in [item.location_id.as_str(), item.revision_id.as_str()] {
            for e in self.catalog.incoming_edges(target, true, allowed)? {
                if !seen_edge_ids.insert(e.id.clone()) {
                    continue;
                }
                let peer = self.peer_summary_by_rev(&e.src, allowed)?;
                incoming.push(EdgeInfoDto {
                    id: e.id,
                    direction: "incoming".into(),
                    verb: e.verb,
                    status: e.status,
                    evidence: e.evidence,
                    anchor: e.anchor,
                    raw_ref: e.raw_ref,
                    peer_revision_id: Some(e.src),
                    peer_location_id: peer.as_ref().map(|p| p.1.clone()),
                    peer_display: peer
                        .as_ref()
                        .map(|p| p.0.clone())
                        .unwrap_or_else(|| "Unknown".into()),
                    peer_kind: peer
                        .as_ref()
                        .map(|p| p.2.clone())
                        .unwrap_or_else(|| "other".into()),
                    peer_online: e.source_online,
                    peer_resolved: peer.is_some(),
                });
            }
        }

        // Outgoing edges
        let mut outgoing = Vec::new();
        for e in self.catalog.outgoing_edges(&item.revision_id, allowed)? {
            let (peer_rev, peer_loc, peer_display, peer_kind, peer_online, peer_resolved) =
                if let Some(ref tr) = e.target_rev {
                    if let Some((disp, loc, kind, online)) = self.peer_summary_by_rev(tr, allowed)? {
                        (Some(tr.clone()), Some(loc), disp, kind, online, true)
                    } else {
                        continue;
                    }
                } else if let Some(ref tl) = e.target_loc {
                    if let Some((disp, rev, kind, online)) = self.peer_summary_by_loc(tl, allowed)? {
                        (rev, Some(tl.clone()), disp, kind, online, true)
                    } else {
                        continue;
                    }
                } else {
                    (
                        None,
                        None,
                        e.raw_ref
                            .clone()
                            .unwrap_or_else(|| "Missing asset".into()),
                        "missing".into(),
                        false,
                        false,
                    )
                };

            outgoing.push(EdgeInfoDto {
                id: e.id,
                direction: "outgoing".into(),
                verb: e.verb,
                status: e.status,
                evidence: e.evidence,
                anchor: e.anchor,
                raw_ref: e.raw_ref,
                peer_revision_id: peer_rev,
                peer_location_id: peer_loc,
                peer_display,
                peer_kind,
                peer_online,
                peer_resolved,
            });
        }

        // Path history for this location
        let mut ph_stmt = self.catalog.conn().prepare(
            "SELECT old_relpath, new_relpath, observed_ns
             FROM path_history WHERE loc_id = ?1 ORDER BY observed_ns DESC",
        )?;
        let path_history: Vec<PathHistoryDto> = ph_stmt
            .query_map([&item.location_id], |r| {
                let old_b: Vec<u8> = r.get(0)?;
                let new_b: Vec<u8> = r.get(1)?;
                Ok(PathHistoryDto {
                    old_relpath: String::from_utf8_lossy(&old_b).into_owned(),
                    new_relpath: String::from_utf8_lossy(&new_b).into_owned(),
                    observed_ns: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(ItemDetailResponse {
            item,
            segments,
            incoming,
            outgoing,
            path_history,
        })
    }

    pub fn links(&self, grant: &Grant, revision_id: &str, max_hops: usize) -> Result<GraphResponse> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        let hops = max_hops.clamp(1, 4);
        let center_detail = self.inspect(grant, revision_id)?;
        let mut nodes: HashMap<String, GraphNodeDto> = HashMap::new();
        let mut edges: Vec<GraphEdgeDto> = Vec::new();
        let mut seen_edges: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();

        nodes.insert(
            center_detail.item.revision_id.clone(),
            GraphNodeDto {
                id: center_detail.item.revision_id.clone(),
                revision_id: Some(center_detail.item.revision_id.clone()),
                location_id: Some(center_detail.item.location_id.clone()),
                label: center_detail.item.display_name.clone(),
                subtitle: format!("{} · {}", center_detail.item.kind, center_detail.item.root_label),
                kind: center_detail.item.kind.clone(),
                online: center_detail.item.online,
                resolved: true,
                depth: 0,
            },
        );
        queue.push_back((center_detail.item.revision_id.clone(), 0));

        while let Some((curr_rev, depth)) = queue.pop_front() {
            if depth >= hops || nodes.len() >= 80 {
                break;
            }
            let Ok(detail) = self.inspect(grant, &curr_rev) else {
                continue;
            };
            for e in detail.incoming.into_iter().chain(detail.outgoing.into_iter()) {
                if !seen_edges.insert(e.id.clone()) {
                    continue;
                }
                let peer_node_id = e
                    .peer_revision_id
                    .clone()
                    .or_else(|| e.peer_location_id.clone())
                    .unwrap_or_else(|| format!("missing:{}", e.id));
                if !nodes.contains_key(&peer_node_id) && nodes.len() < 80 {
                    nodes.insert(
                        peer_node_id.clone(),
                        GraphNodeDto {
                            id: peer_node_id.clone(),
                            revision_id: e.peer_revision_id.clone(),
                            location_id: e.peer_location_id.clone(),
                            label: e.peer_display.clone(),
                            subtitle: if e.peer_resolved {
                                if e.peer_online {
                                    e.evidence.clone()
                                } else {
                                    "Offline".into()
                                }
                            } else {
                                "Missing file".into()
                            },
                            kind: e.peer_kind.clone(),
                            online: e.peer_online,
                            resolved: e.peer_resolved,
                            depth: depth + 1,
                        },
                    );
                    if let Some(ref next_rev) = e.peer_revision_id {
                        queue.push_back((next_rev.clone(), depth + 1));
                    }
                }
                let (from, to) = if e.direction == "outgoing" {
                    (curr_rev.clone(), peer_node_id)
                } else {
                    (peer_node_id, curr_rev.clone())
                };
                edges.push(GraphEdgeDto {
                    id: e.id,
                    source: from,
                    target: to,
                    verb: e.verb,
                    status: e.status,
                    evidence: e.evidence,
                    anchor: e.anchor,
                });
            }
        }

        let mut node_list: Vec<GraphNodeDto> = nodes.into_values().collect();
        node_list.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.label.cmp(&b.label)));
        Ok(GraphResponse {
            center: center_detail.item.revision_id,
            nodes: node_list,
            edges,
        })
    }

    pub fn audio_similar(
        &self,
        grant: &Grant,
        revision_id: &str,
        limit: usize,
    ) -> Result<SimilarResponse> {
        let start = Instant::now();
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        let allowed = &grant.allowed_roots;
        let source = self
            .hydrate_item(revision_id, grant, allowed)?
            .ok_or(BrokerError::Unavailable)?;
        let Some(ref src_digest) = source.digest else {
            return Ok(SimilarResponse {
                source_revision_id: revision_id.into(),
                items: vec![],
                query_ms: start.elapsed().as_secs_f64() * 1000.0,
            });
        };
        let top_k = limit.clamp(1, 50);
        let src_timbre = self
            .catalog
            .get_audio_features(src_digest)?
            .and_then(|af| af.timbre_vec)
            .and_then(|b| decode_timbre_bytes(&b));
        let Some(src_vec) = src_timbre else {
            // Multimodal similarity fallback via EmbeddingGemma 2 (images, PDFs, documents)
            let allowed_set: HashSet<&str> = allowed.iter().map(|s| s.as_str()).collect();
            let gguard = self.ensure_gemma_cache()?;
            let mut items = Vec::new();
            if let Some(gcache) = gguard.as_ref() {
                if let Some(&src_idx) = gcache.by_rev.get(revision_id) {
                    let src_g = gcache.rows[src_idx].vec;
                    let mut scored: Vec<(String, f32)> = gcache
                        .rows
                        .iter()
                        .filter(|r| {
                            r.revision_id != revision_id
                                && allowed_set.contains(r.root_id.as_str())
                        })
                        .map(|r| (r.revision_id.clone(), gemma_cosine(&src_g, &r.vec)))
                        .collect();
                    scored.sort_by(|a, b| {
                        b.1.partial_cmp(&a.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| a.0.cmp(&b.0))
                    });
                    scored.truncate(top_k);
                    drop(gguard);
                    for (rid, sim) in scored {
                        if let Some(mut dto) = self.hydrate_item(&rid, grant, allowed)? {
                            let s = sim.clamp(0.0, 1.0);
                            dto.similarity = Some(s);
                            dto.why = vec![format!("gemma:{:.0}%", s * 100.0)];
                            items.push(dto);
                        }
                    }
                }
            }
            return Ok(SimilarResponse {
                source_revision_id: revision_id.into(),
                items,
                query_ms: start.elapsed().as_secs_f64() * 1000.0,
            });
        };

        let mut stmt = self.catalog.conn().prepare_cached(
            "SELECT h.id, af.timbre_vec
             FROM location l
             JOIN revision h ON h.id = l.head_rev
             JOIN audio_features af ON af.digest = h.digest
             WHERE l.live = 1
               AND l.root_id IN (SELECT value FROM json_each(?1))
               AND h.id <> ?2
               AND af.timbre_vec IS NOT NULL",
        )?;
        let mut owned: Vec<(String, [f32; DIMENSIONS])> = Vec::new();
        let rows = stmt.query_map(params![serde_json::to_string(allowed)?, revision_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (rid, bytes) = row?;
            if let Some(vec) = decode_timbre_bytes(&bytes) {
                owned.push((rid, vec));
            }
        }
        let borrowed: Vec<(&str, [f32; DIMENSIONS])> =
            owned.iter().map(|(id, v)| (id.as_str(), *v)).collect();
        let mut ranked: Vec<(String, f32, bool)> = top_k_similar(&src_vec, &borrowed, (top_k * 2).min(100))
            .into_iter()
            .map(|(rid, s)| (rid, s, false))
            .collect();

        // Blend 512-d CLAP neural audio similarity (40%) with 90-d DSP timbre (60%)
        // when neural embeddings are present for both source and candidate.
        if let Ok(nguard) = self.ensure_neural_cache() {
            if let Some(ncache) = nguard.as_ref() {
                if let Some(&src_idx) = ncache.by_rev.get(revision_id) {
                    let src_wins = &ncache.rows[src_idx].windows;
                    for (rid, score, blended) in &mut ranked {
                        if let Some(&cand_idx) = ncache.by_rev.get(rid.as_str()) {
                            let mut best_neural = 0.0f32;
                            for sw in src_wins {
                                for cw in &ncache.rows[cand_idx].windows {
                                    best_neural = best_neural.max(neural_cosine(&sw.vec, &cw.vec));
                                }
                            }
                            *score = (0.60 * *score + 0.40 * best_neural.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                            *blended = true;
                        }
                    }
                    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                }
            }
        }
        ranked.truncate(top_k);

        let mut items = Vec::new();
        for (rid, score, blended) in ranked {
            if let Some(mut dto) = self.hydrate_item(&rid, grant, allowed)? {
                dto.similarity = Some(score);
                dto.why = vec![format!(
                    "{}:{:.0}%",
                    if blended { "neural+timbre" } else { "timbre" },
                    (score * 100.0).clamp(0.0, 100.0)
                )];
                items.push(dto);
            }
        }
        Ok(SimilarResponse {
            source_revision_id: revision_id.into(),
            items,
            query_ms: start.elapsed().as_secs_f64() * 1000.0,
        })
    }

    pub fn preview_audio(&self, grant: &Grant, revision_id: &str) -> Result<PreviewAudio> {
        // Audio previews (and the app's image-preview route, which shares this
        // resolver) accept playable audio plus previewable image formats.
        self.preview_checked(grant, revision_id, true, true, false, false)
    }

    pub fn preview_file(&self, grant: &Grant, revision_id: &str) -> Result<PreviewAudio> {
        // Image previews plus inline PDF documents.
        self.preview_checked(grant, revision_id, false, true, false, true)
    }

    pub fn preview_video(&self, grant: &Grant, revision_id: &str) -> Result<PreviewAudio> {
        // Browser-streamable video containers with HTTP Range seeking.
        self.preview_checked(grant, revision_id, false, false, true, false)
    }

    fn preview_checked(
        &self,
        grant: &Grant,
        revision_id: &str,
        allow_audio: bool,
        allow_images: bool,
        allow_video: bool,
        allow_documents: bool,
    ) -> Result<PreviewAudio> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        let allowed = &grant.allowed_roots;
        let row: Option<(Vec<u8>, Vec<u8>, bool, u64)> = self
            .catalog
            .conn()
            .query_row(
                "SELECT r.mount_path, l.relpath, r.online, rev.size_bytes
                 FROM revision rev
                 JOIN location l ON l.id = rev.loc
                 JOIN root r ON r.id = l.root_id
                 WHERE rev.id = ?1
                   AND l.root_id IN (SELECT value FROM json_each(?2))
                   AND l.live = 1
                   AND l.head_rev = rev.id",
                params![revision_id, serde_json::to_string(allowed)?],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (mount_path, relpath, online, size_bytes) = row.ok_or(BrokerError::Unavailable)?;
        if !online {
            return Err(BrokerError::Offline);
        }
        let rel_str = String::from_utf8_lossy(&relpath).into_owned();
        let ext = Path::new(&rel_str)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ext_permitted = (allow_audio && is_previewable_audio_ext(&ext))
            || (allow_images && is_previewable_image_ext(&ext))
            || (allow_video && is_previewable_video_ext(&ext))
            || (allow_documents && is_previewable_document_ext(&ext));
        if !ext_permitted {
            return Err(BrokerError::Unavailable);
        }

        let root_path = PathBuf::from(String::from_utf8_lossy(&mount_path).into_owned());
        let full = root_path.join(&rel_str);
        let sym_meta = match std::fs::symlink_metadata(&full) {
            Ok(meta) => meta,
            Err(_) => return Err(BrokerError::Offline),
        };
        // Reject symlink leaves outright and verify the canonical target stays
        // strictly inside the canonicalized enrolled root.
        if sym_meta.file_type().is_symlink() {
            return Err(BrokerError::Unavailable);
        }
        let canon_root =
            std::fs::canonicalize(&root_path).map_err(|_| BrokerError::Unavailable)?;
        let canon_file = std::fs::canonicalize(&full).map_err(|_| BrokerError::Unavailable)?;
        if !canon_file.starts_with(&canon_root) {
            return Err(BrokerError::Unavailable);
        }
        if !canon_file.is_file() {
            return Err(BrokerError::Offline);
        }
        let display_name = Path::new(&rel_str)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(rel_str);
        Ok(PreviewAudio {
            file_path: canon_file,
            display_name,
            size_bytes,
        })
    }

    pub fn apply_link_decision(&self, grant: &Grant, req: &LinkDecisionRequest) -> Result<()> {
        if grant.revoked {
            return Err(BrokerError::Unavailable);
        }
        // Verify source revision is inside grant
        self.hydrate_item(&req.src_rev, grant, &grant.allowed_roots)?
            .ok_or(BrokerError::Unavailable)?;
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        self.catalog.record_manual_decision(&ManualDecision {
            src_rev: &req.src_rev,
            target_id: &req.target_id,
            relation: &req.relation,
            decision: &req.decision,
            author: &grant.label,
            rationale: req.rationale.as_deref().unwrap_or(""),
            created_ns: now_ns,
        })?;
        if req.decision == "pinned" {
            let _ = self.catalog.record_edge(&EdgeInput {
                src: &req.src_rev,
                verb: &req.relation,
                target_loc: None,
                target_rev: Some(&req.target_id),
                raw_ref: None,
                origin: "manual",
                evidence: req.rationale.as_deref().unwrap_or("Pinned by user"),
                anchor: "manual",
                status: "manual",
            });
        } else if req.decision == "rejected" {
            self.catalog.conn().execute(
                "UPDATE edge SET status = 'rejected'
                 WHERE src = ?1 AND (target_rev = ?2 OR target_loc = ?2 OR id = ?2)",
                params![req.src_rev, req.target_id],
            )?;
        }
        self.bump_write_epoch();
        Ok(())
    }

    fn hydrate_item(
        &self,
        revision_id: &str,
        grant: &Grant,
        allowed: &[RootId],
    ) -> Result<Option<SearchItemDto>> {
        let allowed_set: HashSet<&str> = allowed.iter().map(|s| s.as_str()).collect();
        let has_edges: bool = self
            .catalog
            .conn()
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM edge LIMIT 1)")?
            .query_row([], |r| r.get(0))?;
        self.hydrate_item_inner(revision_id, grant, allowed, &allowed_set, has_edges, None)
    }

    fn hydrate_item_inner(
        &self,
        revision_id: &str,
        grant: &Grant,
        allowed: &[RootId],
        allowed_set: &HashSet<&str>,
        has_edges: bool,
        cache: Option<&SemanticAudioCache>,
    ) -> Result<Option<SearchItemDto>> {
        let mut stmt = self.catalog.conn().prepare_cached(
            "SELECT rev.id, l.id, l.root_id, r.label, l.relpath, l.ext, l.kind,
                    rev.size_bytes, rev.mtime_ns, r.online, l.missing,
                    rev.digest, rev.metadata_json,
                    af.sample_rate, af.channels, af.bit_depth, af.duration_ms,
                    af.bpm, af.musical_key, af.loudness_lufs, af.peaks_json,
                    af.descriptors_json
             FROM revision rev
             JOIN location l ON l.id = rev.loc
             JOIN root r ON r.id = l.root_id
             LEFT JOIN audio_features af ON af.digest = rev.digest
             WHERE rev.id = ?1",
        )?;
        let row = stmt
            .query_row([revision_id], |r| {
                let sample_rate: Option<u32> = r.get(13)?;
                let af_cols = match sample_rate {
                    Some(sr) => Some((
                        sr,
                        r.get::<_, u16>(14)?,
                        r.get::<_, u16>(15)?,
                        r.get::<_, u64>(16)?,
                        r.get::<_, Option<f64>>(17)?,
                        r.get::<_, Option<String>>(18)?,
                        r.get::<_, Option<f64>>(19)?,
                        r.get::<_, String>(20)?,
                        r.get::<_, String>(21)?,
                    )),
                    None => None,
                };
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, u64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, bool>(9)?,
                    r.get::<_, bool>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, String>(12)?,
                    af_cols,
                ))
            })
            .optional()?;

        let Some((
            rev_id,
            loc_id,
            root_id,
            root_label,
            relpath_bytes,
            ext,
            kind,
            size_bytes,
            mtime_ns,
            online,
            missing,
            digest,
            metadata_json,
            af_cols,
        )) = row
        else {
            return Ok(None);
        };

        if !allowed_set.contains(root_id.as_str()) {
            return Ok(None);
        }

        let rel_str = String::from_utf8_lossy(&relpath_bytes).into_owned();
        let display_name = Path::new(&rel_str)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_str.clone());
        let metadata: Value = if metadata_json == "{}" || metadata_json.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&metadata_json).unwrap_or_else(|_| json!({}))
        };

        let audio = af_cols.map(
            |(
                sample_rate,
                channels,
                bit_depth,
                duration_ms,
                af_bpm,
                af_key,
                loudness_lufs,
                peaks_json,
                descriptors_json,
            )| {
                let parsed_peaks: PeaksJson =
                    serde_json::from_str(&peaks_json).unwrap_or(PeaksJson {
                        bars_64: Vec::new(),
                        bars_200: Vec::new(),
                    });
                let acoustic_tags = cache
                    .and_then(|c| c.by_rev.get(&rev_id).map(|&idx| c.rows[idx].top_acoustic_tags.clone()))
                    .unwrap_or_else(|| {
                        if descriptors_json == "{}" || descriptors_json.is_empty() {
                            Vec::new()
                        } else {
                            serde_json::from_str::<TagsOnlyJson>(&descriptors_json)
                                .ok()
                                .map(|p| extract_top_acoustic_tags(&p.tags, &p.neural_tags))
                                .unwrap_or_default()
                        }
                    });
                AudioMetaDto {
                    sample_rate,
                    channels,
                    bit_depth,
                    duration_ms,
                    bpm: af_bpm.or_else(|| metadata.get("bpm").and_then(|v| v.as_f64())),
                    key: af_key.or_else(|| {
                        metadata
                            .get("musical_key")
                            .and_then(|v| v.as_str())
                            .map(String::from)
                    }),
                    loudness_lufs,
                    peaks_64: parsed_peaks.bars_64,
                    peaks_200: parsed_peaks.bars_200,
                    acoustic_tags,
                }
            },
        );

        // Authorized link count (never leak unauthorized neighbor counts!)
        let link_count = if has_edges {
            let incoming_cnt = self.catalog.incoming_edges(&loc_id, true, allowed)?.len()
                + self.catalog.incoming_edges(&rev_id, true, allowed)?.len();
            let outgoing_cnt = self.catalog.outgoing_edges(&rev_id, allowed)?.len();
            incoming_cnt + outgoing_cnt
        } else {
            0
        };

        let availability = if !online {
            "offline"
        } else if missing {
            "missing"
        } else {
            "online"
        };

        let ext_lc = ext.to_ascii_lowercase();
        let preview_url = if is_previewable_audio_ext(&ext_lc) {
            Some(format!("/api/v1/preview/audio/{rev_id}"))
        } else if is_previewable_video_ext(&ext_lc) {
            Some(format!("/api/v1/preview/video/{rev_id}"))
        } else if is_previewable_image_ext(&ext_lc) || is_previewable_document_ext(&ext_lc) {
            Some(format!("/api/v1/preview/file/{rev_id}"))
        } else {
            None
        };

        Ok(Some(SearchItemDto {
            revision_id: rev_id,
            location_id: loc_id,
            root_id,
            root_label,
            relpath: if grant.allow_paths {
                rel_str
            } else {
                display_name.clone()
            },
            display_name,
            ext,
            kind,
            size_bytes,
            mtime_ns,
            online,
            availability: availability.into(),
            digest,
            why: vec![],
            metadata,
            audio,
            preview_url,
            link_count,
            similarity: None,
            matched_excerpt: None,
        }))
    }

    fn peer_summary_by_rev(
        &self,
        rev_id: &str,
        allowed: &[RootId],
    ) -> Result<Option<(String, String, String, bool)>> {
        let row = self
            .catalog
            .conn()
            .query_row(
                "SELECT l.relpath, l.id, l.kind, r.online
                 FROM revision rev
                 JOIN location l ON l.id = rev.loc
                 JOIN root r ON r.id = l.root_id
                 WHERE rev.id = ?1
                   AND l.root_id IN (SELECT value FROM json_each(?2))",
                params![rev_id, serde_json::to_string(allowed)?],
                |r| {
                    let rp: Vec<u8> = r.get(0)?;
                    let s = String::from_utf8_lossy(&rp).into_owned();
                    let name = Path::new(&s)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(s);
                    Ok((
                        name,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        Ok(row)
    }

    fn peer_summary_by_loc(
        &self,
        loc_id: &str,
        allowed: &[RootId],
    ) -> Result<Option<(String, Option<String>, String, bool)>> {
        let row = self
            .catalog
            .conn()
            .query_row(
                "SELECT l.relpath, h.id, l.kind, r.online
                 FROM location l
                 JOIN root r ON r.id = l.root_id
                 LEFT JOIN head h ON h.loc = l.id
                 WHERE l.id = ?1
                   AND l.root_id IN (SELECT value FROM json_each(?2))",
                params![loc_id, serde_json::to_string(allowed)?],
                |r| {
                    let rp: Vec<u8> = r.get(0)?;
                    let s = String::from_utf8_lossy(&rp).into_owned();
                    let name = Path::new(&s)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or(s);
                    Ok((
                        name,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        Ok(row)
    }
}

fn is_previewable_audio_ext(ext: &str) -> bool {
    let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    is_supported_audio_ext(&cleaned)
        && !matches!(
            cleaned.as_str(),
            "mid" | "midi" | "mp4" | "webm" | "opus" | "wma"
        )
}

fn is_previewable_image_ext(ext: &str) -> bool {
    matches!(
        ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp"
    )
}

fn is_previewable_video_ext(ext: &str) -> bool {
    matches!(
        ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str(),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "ogv"
    )
}

fn is_previewable_document_ext(ext: &str) -> bool {
    matches!(
        ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str(),
        "pdf"
    )
}

/// Normalize musical key expressions to `<root>:<min|maj>`.
/// Accepts `Fm`, `F:min`, `F minor`, `C#m`, `Db minor`, `Cmaj`, `C`, etc.
fn normalize_musical_key(raw: &str) -> String {
    let s = raw.trim().trim_matches('"').trim().to_ascii_lowercase();
    if s.is_empty() {
        return String::new();
    }
    let mut chars = s.chars().peekable();
    let Some(root_ch) = chars.next() else {
        return s;
    };
    if !('a'..='g').contains(&root_ch) {
        return s;
    }
    let mut root = String::new();
    root.push(root_ch);
    if matches!(chars.peek(), Some('#') | Some('b')) {
        if let Some(acc) = chars.next() {
            root.push(acc);
        }
    }
    let rest: String = chars.collect();
    let rest = rest
        .trim()
        .trim_start_matches([':', ' ', '-', '_'])
        .trim();
    let quality = if rest.is_empty() {
        "maj"
    } else if matches!(rest, "m" | "min" | "minor") || rest.starts_with("min") {
        "min"
    } else if matches!(rest, "maj" | "major") || rest.starts_with("maj") {
        "maj"
    } else {
        return s;
    };
    format!("{root}:{quality}")
}

struct NaturalIntent {
    intent_kind: Option<String>,
    intent_label: Option<String>,
    content_terms: Vec<String>,
}

fn analyze_natural_query(terms: &[String]) -> NaturalIntent {
    const STOP: &[&str] = &[
        "oh", "uh", "um", "hey", "the", "a", "an", "where", "when", "what", "which", "who",
        "that", "this", "those", "these", "one", "with", "without", "about", "like", "went",
        "go", "goes", "going", "say", "says", "said", "sing", "sings", "sang", "sung", "have",
        "has", "had", "i", "im", "i'm", "you", "we", "they", "my", "me", "our", "your", "in",
        "on", "at", "of", "to", "for", "from", "by", "is", "was", "are", "were", "be", "been",
        "it", "its", "it's", "and", "or", "so", "some", "any", "all", "find", "show", "get",
        "search", "look", "looking", "called", "named", "titled", "file", "files", "thing",
        "stuff", "part", "line", "lyric", "lyrics",
    ];

    let mut intent_kind: Option<String> = None;
    let mut intent_label: Option<String> = None;
    let mut content_terms: Vec<String> = Vec::new();

    for raw in terms {
        let clean = raw
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '_' && c != '-')
            .to_ascii_lowercase();
        if clean.is_empty() {
            continue;
        }
        let detected = match clean.as_str() {
            "song" | "songs" | "track" | "tracks" | "beat" | "beats" | "music" | "audio"
            | "sound" | "sounds" | "sample" | "samples" | "loop" | "loops" | "vocal"
            | "vocals" | "melody" | "melodies" | "stem" | "stems" | "flp" => {
                Some(("audio", clean.as_str()))
            }
            "video" | "videos" | "clip" | "clips" | "movie" | "movies" | "footage" => {
                Some(("video", clean.as_str()))
            }
            "image" | "images" | "photo" | "photos" | "pic" | "pics" | "picture" | "artwork"
            | "cover" | "texture" | "textures" | "design" => Some(("design", clean.as_str())),
            "3d" | "model" | "models" | "mesh" | "meshes" | "scene" | "scenes" | "blender" => {
                Some(("3d", clean.as_str()))
            }
            "doc" | "docs" | "document" | "documents" | "note" | "notes" | "text" | "pdf" => {
                Some(("document", clean.as_str()))
            }
            _ => None,
        };
        if let Some((kind, lbl)) = detected {
            if intent_kind.is_none() {
                intent_kind = Some(kind.to_string());
                intent_label = Some(lbl.to_string());
            }
            continue;
        }
        if STOP.contains(&clean.as_str()) {
            continue;
        }
        content_terms.push(clean);
    }

    NaturalIntent {
        intent_kind,
        intent_label,
        content_terms,
    }
}

fn levenshtein_small(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len().abs_diff(bc.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}

fn fuzzy_match_score(haystack: &str, terms: &[String]) -> f64 {
    let low = haystack.to_ascii_lowercase();
    let words: Vec<&str> = low
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut matched = 0.0f64;
    for t in terms {
        if low.contains(t.as_str()) {
            matched += 1.0;
            continue;
        }
        if t.len() >= 3 && words.iter().any(|w| w.starts_with(t.as_str())) {
            matched += 0.85;
            continue;
        }
        if t.len() >= 4
            && words.iter().any(|w| {
                let common_prefix = w
                    .chars()
                    .zip(t.chars())
                    .take_while(|(a, b)| a == b)
                    .count();
                let max_len = w.len().max(t.len());
                levenshtein_small(w, t.as_str()) <= if t.len() >= 6 { 2 } else { 1 }
                    || (common_prefix >= 4 && common_prefix * 10 >= max_len * 6)
            })
        {
            matched += 0.65;
        }
    }
    if terms.is_empty() {
        0.0
    } else {
        matched / (terms.len() as f64)
    }
}

#[cfg(test)]
mod nl_search_tests {
    use super::*;

    #[test]
    fn natural_language_song_and_lyric_queries_work() {
        let nl1 = analyze_natural_query(&["song".into()]);
        assert_eq!(nl1.intent_kind.as_deref(), Some("audio"));
        assert!(nl1.content_terms.is_empty());

        let nl2 = analyze_natural_query(
            &["oh", "the", "song", "where", "i", "went", "midnight", "rain"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>(),
        );
        assert_eq!(nl2.intent_kind.as_deref(), Some("audio"));
        assert_eq!(nl2.content_terms, vec!["midnight", "rain"]);

        assert!(fuzzy_match_score("Blue_Hour_Midnite.wav", &["midnight".into()]) >= 0.6);
    }
}
