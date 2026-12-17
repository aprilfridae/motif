//! Join delivery digests to authorized, audible or visible timeline references.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineClip {
    /// Digest or stable source revision ID in the observation's namespace.
    pub asset_id: String,
    pub source_start_s: f64,
    pub source_end_s: f64,
    pub timeline_start_s: f64,
    pub timeline_end_s: f64,
    pub track_kind: TrackKind,
    pub is_common_slate_or_stock: bool,
    pub muted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryObservation {
    pub asset_id: String,
    pub track_kind: TrackKind,
    pub output_start_s: f64,
    pub output_end_s: f64,
    pub source_start_s: f64,
    pub source_end_s: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NameHints {
    pub project_name: String,
    pub stem_folder: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectTimelineCandidate {
    pub project_id: String,
    pub revision_id: String,
    /// Set by the caller's scope check for this revision and its references.
    #[serde(default)]
    pub authorized: bool,
    pub clips: Vec<TimelineClip>,
    #[serde(default)]
    pub hints: NameHints,
    #[serde(skip)]
    pub name_hint_score: f64,
}

fn normalized(value: &str, file: bool) -> String {
    let leaf = value
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let stem = if file {
        leaf.rsplit_once('.').map_or(leaf, |(s, _)| s)
    } else {
        leaf
    };
    stem.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

impl NameHints {
    fn keys(&self) -> [String; 2] {
        [
            normalized(&self.project_name, true),
            normalized(&self.stem_folder, false),
        ]
    }

    fn similarity(&self, target: &[String; 2]) -> f64 {
        let keys = self.keys();
        if !keys[0].is_empty() && keys[0] == target[0] {
            1.
        } else if keys.iter().any(|k| !k.is_empty() && target.contains(k)) {
            0.5
        } else {
            0.
        }
    }
}

pub(crate) fn valid_range(start: f64, end: f64) -> bool {
    start < end && (end - start).is_finite()
}

impl DeliveryObservation {
    pub(crate) fn valid(&self) -> bool {
        !self.asset_id.trim().is_empty()
            && valid_range(self.output_start_s, self.output_end_s)
            && valid_range(self.source_start_s, self.source_end_s)
    }
}

impl TimelineClip {
    pub(crate) fn active(&self) -> bool {
        !self.muted
            && !self.asset_id.trim().is_empty()
            && valid_range(self.timeline_start_s, self.timeline_end_s)
            && valid_range(self.source_start_s, self.source_end_s)
    }
}

/// No name-only admissions or top-k truncation. Keep every supported edit
/// so a rename cannot hide a rival. Names order the shortlist for display.
pub fn shortlist_candidates(
    observations: &[DeliveryObservation],
    projects: &[ProjectTimelineCandidate],
    delivery_hints: &NameHints,
) -> Vec<ProjectTimelineCandidate> {
    let assets: HashSet<_> = observations
        .iter()
        .filter(|o| o.valid())
        .map(|o| (o.asset_id.as_str(), o.track_kind))
        .collect();
    let target = delivery_hints.keys();
    let mut result = Vec::new();
    for p in projects.iter().filter(|p| p.authorized) {
        if p.clips
            .iter()
            .any(|c| c.active() && assets.contains(&(c.asset_id.as_str(), c.track_kind)))
        {
            let mut candidate = p.clone();
            candidate.clips.retain(TimelineClip::active);
            candidate.name_hint_score = p.hints.similarity(&target);
            result.push(candidate);
        }
    }
    result.sort_by(|a, b| b.name_hint_score.total_cmp(&a.name_hint_score));
    result
}
