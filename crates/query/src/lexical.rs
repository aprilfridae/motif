use crate::{ParsedQuery, RankedHit};
use unicode_normalization::UnicodeNormalization;

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

impl ParsedQuery {
    /// Bind this value to MATCH as a parameter. Without positive text,
    /// apply filters and exclusions directly to the scoped catalog.
    pub fn fts5_match(&self) -> Option<String> {
        let mut terms = self
            .exact_phrases
            .iter()
            .chain(&self.terms)
            .map(|s| quote(s));
        let mut out = terms.next()?;
        for term in terms {
            out.push_str(" AND ");
            out.push_str(&term);
        }
        for term in &self.negated_terms {
            out.push_str(" NOT ");
            out.push_str(&quote(term));
        }
        Some(out)
    }
}

/// A scoped, filtered candidate from filename lookup or FTS5.
#[derive(Debug, Clone)]
pub struct LexicalCandidate {
    pub hit: RankedHit,
    pub filename: String,
    pub bm25: f64,
}

fn normalized(s: &str) -> String {
    s.to_lowercase().nfc().collect()
}

/// Exact filename/stem hits precede ascending SQLite BM25 costs.
/// Preserve punctuation here even when the FTS tokenizer drops it.
pub fn rank_lexical(
    query: &ParsedQuery,
    rows: impl IntoIterator<Item = LexicalCandidate>,
) -> Vec<RankedHit> {
    let mut needles: Vec<_> = query.exact_phrases.iter().map(|s| normalized(s)).collect();
    if !query.terms.is_empty() {
        needles.push(normalized(&query.terms.join(" ")))
    }
    let mut hits = Vec::new();
    for row in rows {
        if !row.bm25.is_finite() {
            continue;
        }
        let name = normalized(&row.filename);
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem);
        let mut hit = row.hit;
        hit.score = -row.bm25;
        if needles.iter().any(|s| s == &name || s == stem) {
            hit.reason = "exact".into();
        }
        hits.push(hit);
    }
    hits.sort_by(|a, b| {
        (b.reason == "exact")
            .cmp(&(a.reason == "exact"))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.revision_id.cmp(&b.revision_id))
            .then_with(|| a.segment_id.cmp(&b.segment_id))
    });
    hits
}
