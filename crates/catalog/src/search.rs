//! Literal path lookup and FTS5 search over live, authorized revision heads.
use crate::{normalize, require_row, split_name, Catalog, Result, RootId};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct SegmentInput<'a> {
    pub kind: &'a str,
    pub locator: &'a str,
    pub summary: &'a str,
    pub metadata_json: &'a str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub root_id: String,
    pub location_id: String,
    pub revision_id: String,
    pub relpath: Vec<u8>,
    pub kind: String,
    pub online: bool,
    pub missing: bool,
    pub permission_denied: bool,
    pub digest: Option<String>,
    pub segment_id: Option<i64>,
    pub summary: Option<String>,
    pub locator: Option<String>,
    /// Lower BM25 values rank first. Exact hits carry no score.
    pub score: Option<f64>,
}

impl SearchHit {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            root_id: r.get(0)?,
            location_id: r.get(1)?,
            revision_id: r.get(2)?,
            relpath: r.get(3)?,
            kind: r.get(4)?,
            online: r.get(5)?,
            missing: r.get(6)?,
            permission_denied: r.get(7)?,
            digest: r.get(8)?,
            segment_id: r.get(9)?,
            summary: r.get(10)?,
            locator: r.get(11)?,
            score: r.get(12)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeuralEmbedding {
    pub digest: String,
    pub space_id: String,
    pub window_idx: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub dim: usize,
    pub vec: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioFeatures {
    pub digest: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub duration_ms: u64,
    pub bpm: Option<f64>,
    pub musical_key: Option<String>,
    pub loudness_lufs: Option<f64>,
    pub peaks_json: String,
    pub timbre_vec: Option<Vec<u8>>,
    #[serde(default)]
    pub semantic_vec: Option<Vec<u8>>,
    #[serde(default)]
    pub descriptors_json: String,
    #[serde(default)]
    pub recipe_version: String,
}

fn insert_segment(db: &Connection, rev: &str, recipe: &str, s: &SegmentInput<'_>) -> Result<i64> {
    db.prepare_cached(
        "INSERT INTO segment(rev,recipe,kind,locator,summary,metadata_json) VALUES(?1,?2,?3,?4,?5,?6)",
    )?
    .execute(params![rev, recipe, s.kind, s.locator, s.summary, s.metadata_json])?;
    Ok(db.last_insert_rowid())
}

macro_rules! exact_lookup_sql {
    ($root_pred:literal) => {
        concat!(
            "SELECT root_id,loc_id,rev_id,relpath,kind,online,missing,permission_denied,digest,NULL,NULL,NULL,NULL FROM (
                SELECT l.root_id AS root_id,l.id AS loc_id,h.id AS rev_id,l.relpath AS relpath,
                       l.kind AS kind,r.online AS online,l.missing AS missing,
                       l.permission_denied AS permission_denied,h.digest AS digest
                FROM location l
                JOIN root r ON r.id=l.root_id
                JOIN revision h ON h.id=l.head_rev
                WHERE l.live=1 AND l.search_key IN (?1,?2) AND ",
            $root_pred,
            " AND (CASE WHEN r.case_sensitive THEN ?1 ELSE ?2 END)
                    IN (l.search_key,l.stem,l.stem || CASE WHEN l.ext='' THEN '' ELSE '.' || l.ext END)
                UNION
                SELECT l.root_id AS root_id,l.id AS loc_id,h.id AS rev_id,l.relpath AS relpath,
                       l.kind AS kind,r.online AS online,l.missing AS missing,
                       l.permission_denied AS permission_denied,h.digest AS digest
                FROM location l
                JOIN root r ON r.id=l.root_id
                JOIN revision h ON h.id=l.head_rev
                WHERE l.live=1 AND l.stem IN (?1,?2,?3,?4) AND ",
            $root_pred,
            " AND (CASE WHEN r.case_sensitive THEN ?1 ELSE ?2 END)
                    IN (l.search_key,l.stem,l.stem || CASE WHEN l.ext='' THEN '' ELSE '.' || l.ext END)
            ) ORDER BY root_id,relpath"
        )
    };
}

macro_rules! fts_search_sql {
    ($root_pred:literal) => {
        concat!(
            "SELECT l.root_id,l.id,h.id,l.relpath,l.kind,r.online,l.missing,l.permission_denied,
             h.digest,s.id,s.summary,s.locator,bm25(words) AS score
             FROM words
             JOIN segment s ON s.id=words.rowid
             JOIN location l ON l.head_rev=s.rev AND l.live=1
             JOIN revision h ON h.id=l.head_rev
             JOIN root r ON r.id=l.root_id
             WHERE words MATCH ?1 AND ",
            $root_pred,
            " ORDER BY score,s.id LIMIT ?2"
        )
    };
}

impl Catalog {
    pub fn add_segment(&self, rev: &str, recipe: &str, segment: &SegmentInput<'_>) -> Result<i64> {
        insert_segment(self.conn(), rev, recipe, segment)
    }

    /// Publish the recipe and its trigger-maintained word index atomically.
    pub fn replace_segments_for_recipe(
        &self,
        rev: &str,
        recipe: &str,
        segments: &[SegmentInput<'_>],
    ) -> Result<()> {
        let tx = self.write()?;
        tx.prepare_cached("DELETE FROM segment WHERE rev=?1 AND recipe=?2")?
            .execute([rev, recipe])?;
        for segment in segments {
            insert_segment(&tx, rev, recipe, segment)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_segment(&self, id: i64) -> Result<()> {
        require_row(
            self.conn()
                .prepare_cached("DELETE FROM segment WHERE id=?1")?
                .execute([id])?,
        )
    }

    /// Compare complete paths, stems and filenames without tokenization.
    /// Preselect indexed candidates for both case policies, then verify the root policy.
    pub fn exact_lookup(&self, query: &str, allowed_roots: &[RootId]) -> Result<Vec<SearchHit>> {
        if query.is_empty() || allowed_roots.is_empty() {
            return Ok(vec![]);
        }
        let exact = normalize(query, true);
        let folded = normalize(query, false);
        let stem_exact = split_name(&exact).0;
        let stem_folded = split_name(&folded).0;
        let conn = self.conn();
        match allowed_roots {
            [r0] => {
                let mut q = conn.prepare_cached(exact_lookup_sql!("l.root_id=?5"))?;
                let rows = q.query_map(
                    params![exact, folded, stem_exact, stem_folded, r0],
                    SearchHit::read,
                )?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1] => {
                let mut q = conn.prepare_cached(exact_lookup_sql!("l.root_id IN (?5,?6)"))?;
                let rows = q.query_map(
                    params![exact, folded, stem_exact, stem_folded, r0, r1],
                    SearchHit::read,
                )?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1, r2] => {
                let mut q = conn.prepare_cached(exact_lookup_sql!("l.root_id IN (?5,?6,?7)"))?;
                let rows = q.query_map(
                    params![exact, folded, stem_exact, stem_folded, r0, r1, r2],
                    SearchHit::read,
                )?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1, r2, r3] => {
                let mut q =
                    conn.prepare_cached(exact_lookup_sql!("l.root_id IN (?5,?6,?7,?8)"))?;
                let rows = q.query_map(
                    params![exact, folded, stem_exact, stem_folded, r0, r1, r2, r3],
                    SearchHit::read,
                )?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            _ => {
                let mut q = conn.prepare_cached(exact_lookup_sql!(
                    "l.root_id IN (SELECT value FROM json_each(?5))"
                ))?;
                let roots_json = serde_json::to_string(allowed_roots)?;
                let rows = q.query_map(
                    params![exact, folded, stem_exact, stem_folded, roots_json],
                    SearchHit::read,
                )?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
        }
    }

    /// Treat the entire input as a literal phrase, with optional outer quotes.
    pub fn fts_search(
        &self,
        query: &str,
        allowed_roots: &[RootId],
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if allowed_roots.is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let trimmed = query.trim();
        let phrase = trimmed
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(trimmed);
        if phrase.is_empty() || phrase.contains('\0') {
            return Ok(vec![]);
        }
        let escaped = format!("\"{}\"", phrase.replace('"', "\"\""));
        let conn = self.conn();
        match allowed_roots {
            [r0] => {
                let mut q = conn.prepare_cached(fts_search_sql!("l.root_id=?3"))?;
                let rows = q.query_map(params![escaped, limit, r0], SearchHit::read)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1] => {
                let mut q = conn.prepare_cached(fts_search_sql!("l.root_id IN (?3,?4)"))?;
                let rows = q.query_map(params![escaped, limit, r0, r1], SearchHit::read)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1, r2] => {
                let mut q = conn.prepare_cached(fts_search_sql!("l.root_id IN (?3,?4,?5)"))?;
                let rows = q.query_map(params![escaped, limit, r0, r1, r2], SearchHit::read)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            [r0, r1, r2, r3] => {
                let mut q = conn.prepare_cached(fts_search_sql!("l.root_id IN (?3,?4,?5,?6)"))?;
                let rows =
                    q.query_map(params![escaped, limit, r0, r1, r2, r3], SearchHit::read)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            _ => {
                let mut q = conn.prepare_cached(fts_search_sql!(
                    "l.root_id IN (SELECT value FROM json_each(?3))"
                ))?;
                let roots_json = serde_json::to_string(allowed_roots)?;
                let rows = q.query_map(params![escaped, limit, roots_json], SearchHit::read)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
        }
    }

    /// Returns true only on the first enqueue for this revision, recipe and stage.
    pub fn enqueue_job(&self, rev: &str, recipe: &str, stage: &str) -> Result<bool> {
        Ok(self
            .conn()
            .prepare_cached(
                "INSERT OR IGNORE INTO job(rev,recipe,stage,state) VALUES(?1,?2,?3,'queued')",
            )?
            .execute([rev, recipe, stage])?
            == 1)
    }

    pub fn upsert_audio_features(&self, f: &AudioFeatures) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO audio_features(digest,sample_rate,channels,bit_depth,
                duration_ms,bpm,musical_key,loudness_lufs,peaks_json,timbre_vec,
                semantic_vec,descriptors_json,recipe_version)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) ON CONFLICT(digest) DO UPDATE SET
                sample_rate=excluded.sample_rate, channels=excluded.channels, bit_depth=excluded.bit_depth,
                duration_ms=excluded.duration_ms,bpm=excluded.bpm,musical_key=excluded.musical_key,
                loudness_lufs=excluded.loudness_lufs,peaks_json=excluded.peaks_json,
                timbre_vec=excluded.timbre_vec,semantic_vec=excluded.semantic_vec,
                descriptors_json=excluded.descriptors_json,recipe_version=excluded.recipe_version",
            )?
            .execute(params![
                f.digest,
                f.sample_rate,
                f.channels,
                f.bit_depth,
                f.duration_ms,
                f.bpm,
                f.musical_key,
                f.loudness_lufs,
                f.peaks_json,
                f.timbre_vec,
                f.semantic_vec,
                f.descriptors_json,
                f.recipe_version
            ])?;
        Ok(())
    }

    pub fn get_audio_features(&self, digest: &str) -> Result<Option<AudioFeatures>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT digest,sample_rate,channels,bit_depth,duration_ms,bpm,musical_key,
             loudness_lufs,peaks_json,timbre_vec,semantic_vec,descriptors_json,recipe_version
             FROM audio_features WHERE digest=?1",
        )?;
        Ok(stmt
            .query_row([digest], |r| {
                Ok(AudioFeatures {
                    digest: r.get(0)?,
                    sample_rate: r.get(1)?,
                    channels: r.get(2)?,
                    bit_depth: r.get(3)?,
                    duration_ms: r.get(4)?,
                    bpm: r.get(5)?,
                    musical_key: r.get(6)?,
                    loudness_lufs: r.get(7)?,
                    peaks_json: r.get(8)?,
                    timbre_vec: r.get(9)?,
                    semantic_vec: r.get(10)?,
                    descriptors_json: r.get(11)?,
                    recipe_version: r.get(12)?,
                })
            })
            .optional()?)
    }

    pub fn upsert_neural_embeddings(
        &self,
        digest: &str,
        space_id: &str,
        windows: &[NeuralEmbedding],
    ) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM neural_embedding WHERE digest=?1 AND space_id=?2")?
            .execute(params![digest, space_id])?;
        if !windows.is_empty() {
            let mut ins = self.conn().prepare_cached(
                "INSERT INTO neural_embedding(digest,space_id,window_idx,start_ms,end_ms,dim,vec)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
            )?;
            for w in windows {
                ins.execute(params![
                    digest,
                    space_id,
                    w.window_idx as i64,
                    w.start_ms as i64,
                    w.end_ms as i64,
                    w.dim as i64,
                    w.vec
                ])?;
            }
        }
        Ok(())
    }

    pub fn has_neural_embedding(&self, digest: &str, space_id: &str) -> Result<bool> {
        Ok(self
            .conn()
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM neural_embedding WHERE digest=?1 AND space_id=?2 LIMIT 1)",
            )?
            .query_row(params![digest, space_id], |r| r.get(0))?)
    }

    pub fn get_neural_embeddings(
        &self,
        digest: &str,
        space_id: &str,
    ) -> Result<Vec<NeuralEmbedding>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT digest,space_id,window_idx,start_ms,end_ms,dim,vec
             FROM neural_embedding
             WHERE digest=?1 AND space_id=?2
             ORDER BY window_idx",
        )?;
        let rows = stmt.query_map(params![digest, space_id], |r| {
            Ok(NeuralEmbedding {
                digest: r.get(0)?,
                space_id: r.get(1)?,
                window_idx: r.get::<_, i64>(2)? as usize,
                start_ms: r.get::<_, i64>(3)? as u64,
                end_ms: r.get::<_, i64>(4)? as u64,
                dim: r.get::<_, i64>(5)? as usize,
                vec: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
