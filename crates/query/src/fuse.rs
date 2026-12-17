use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

pub const DEFAULT_K: f64 = 60.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RankedHit {
    pub revision_id: String,
    pub segment_id: Option<String>,
    pub locator: Option<serde_json::Value>,
    pub score: f64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteInput {
    pub name: String,
    pub weight: f64,
    /// Best first. Scores are route-specific and never compared across routes.
    pub hits: Vec<RankedHit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FusedResult {
    pub revision_id: String,
    pub score: f64,
    pub best_hit: RankedHit,
    pub alternate_occurrences: Vec<RankedHit>,
    pub exact: bool,
    pub routes: Vec<String>,
}

struct Group<'a> {
    score: f64,
    best: &'a RankedHit,
    best_weight: f64,
    exact: bool,
    occurrences: Vec<&'a RankedHit>,
    routes: Vec<String>,
}

fn same_occurrence(a: &RankedHit, b: &RankedHit) -> bool {
    a.segment_id == b.segment_id && a.locator == b.locator
}

/// Collapse each ordered route before assigning ranks. An "exact" route or
/// hit reason marks a literal match. Priority is a separate sort key so that
/// scores always report the actual RRF sum. Nonpositive/invalid k uses 60.
pub fn fuse_routes(
    routes: &[RouteInput],
    k: f64,
    literal_priority: bool,
    limit: usize,
) -> Vec<FusedResult> {
    if limit == 0 {
        return Vec::new();
    }
    let k = if k.is_finite() && k > 0. {
        k
    } else {
        DEFAULT_K
    };
    let mut groups = HashMap::new();
    for route in routes {
        if !route.weight.is_finite() || route.weight <= 0. {
            continue;
        }
        let mut seen = HashSet::new();
        for hit in &route.hits {
            let id = hit.revision_id.as_str();
            let first = seen.insert(id);
            let contribution = if first {
                route.weight / (k + seen.len() as f64)
            } else {
                0.
            };
            let group = groups.entry(id).or_insert_with(|| Group {
                score: 0.,
                best: hit,
                best_weight: 0.,
                exact: false,
                occurrences: Vec::new(),
                routes: Vec::new(),
            });
            if first {
                group.score = (group.score + contribution).min(f64::MAX);
                group.routes.push(route.name.clone());
            }
            let exact = route.name.eq_ignore_ascii_case("exact")
                || hit.reason.eq_ignore_ascii_case("exact");
            let promoted = literal_priority && exact;
            let current = literal_priority && group.exact;
            if (promoted && !current) || (promoted == current && contribution > group.best_weight) {
                group.best = hit;
                group.best_weight = contribution;
            }
            group.exact |= exact;
            if !group.occurrences.iter().any(|h| same_occurrence(h, hit)) {
                group.occurrences.push(hit);
            }
        }
    }
    let mut results: Vec<_> = groups
        .into_iter()
        .map(|(id, g)| FusedResult {
            revision_id: id.into(),
            score: g.score,
            best_hit: g.best.clone(),
            exact: g.exact,
            routes: g.routes,
            alternate_occurrences: g
                .occurrences
                .into_iter()
                .filter(|h| !same_occurrence(h, g.best))
                .cloned()
                .collect(),
        })
        .collect();
    results.sort_by(|a, b| {
        (literal_priority && b.exact)
            .cmp(&(literal_priority && a.exact))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.revision_id.cmp(&b.revision_id))
    });
    results.truncate(limit);
    results
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCursor {
    pub query_hash: String,
    pub scope_hash: String,
    pub snapshot_epoch: u64,
    pub last_score_bits: u64,
    pub last_revision_id: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CursorError {
    #[error("invalid search cursor")]
    Invalid,
    #[error("search query, scope, snapshot or ranking changed")]
    Stale,
}

impl SearchCursor {
    pub fn new(
        query_hash: &str,
        scope_hash: &str,
        snapshot_epoch: u64,
        last: &FusedResult,
    ) -> Self {
        Self {
            query_hash: query_hash.into(),
            scope_hash: scope_hash.into(),
            snapshot_epoch,
            last_score_bits: last.score.to_bits(),
            last_revision_id: last.revision_id.clone(),
        }
    }

    /// Treat the entire JSON token as an opaque string to preserve all 64 bits.
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("cursor contains only strings and integers")
    }

    /// The broker supplies current scope and epoch after checking authorization.
    pub fn decode(
        token: &str,
        query_hash: &str,
        scope_hash: &str,
        snapshot_epoch: u64,
    ) -> Result<Self, CursorError> {
        let cursor: Self = serde_json::from_str(token).map_err(|_| CursorError::Invalid)?;
        let score = f64::from_bits(cursor.last_score_bits);
        if !score.is_finite()
            || score < 0.
            || cursor.last_revision_id.is_empty()
            || cursor.query_hash.is_empty()
            || cursor.scope_hash.is_empty()
        {
            return Err(CursorError::Invalid);
        }
        if cursor.query_hash != query_hash
            || cursor.scope_hash != scope_hash
            || cursor.snapshot_epoch != snapshot_epoch
        {
            return Err(CursorError::Stale);
        }
        Ok(cursor)
    }

    /// Locate the anchor in the full fused snapshot, including literal priority.
    pub fn resume_index(&self, results: &[FusedResult]) -> Result<usize, CursorError> {
        results
            .iter()
            .position(|r| {
                r.revision_id == self.last_revision_id && r.score.to_bits() == self.last_score_bits
            })
            .map(|i| i + 1)
            .ok_or(CursorError::Stale)
    }
}
