//! Timeline-constrained affine matching. All ranges are half-open seconds.

use crate::candidates::{DeliveryObservation, ProjectTimelineCandidate, TimelineClip, TrackKind};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct AlignConfig {
    /// Maximum source-time residual at either end of an observed window.
    pub tolerance_s: f64,
    /// Smallest union of non-common evidence that can support a verdict.
    pub min_coverage_s: f64,
}

impl Default for AlignConfig {
    fn default() -> Self {
        Self {
            tolerance_s: 0.05,
            min_coverage_s: 0.25,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Source time tolerance must be finite and nonnegative")]
    Tolerance,
    #[error("Minimum coverage must be finite and nonnegative")]
    Coverage,
}

impl AlignConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.tolerance_s.is_finite() || self.tolerance_s < 0. {
            return Err(ConfigError::Tolerance);
        }
        if !self.min_coverage_s.is_finite() || self.min_coverage_s < 0. {
            return Err(ConfigError::Coverage);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AlignedSpan {
    pub asset_id: String,
    pub track_kind: TrackKind,
    pub output_start_s: f64,
    pub output_end_s: f64,
    pub source_start_s: f64,
    pub source_end_s: f64,
    pub scale: f64,
    pub offset_s: f64,
    pub downweighted_common: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidateExplanation {
    pub project_id: String,
    pub revision_id: String,
    /// Per-modality coverage includes common passages for inspection.
    pub unique_picture_s: f64,
    pub unique_audio_s: f64,
    pub distinguishing_picture_s: f64,
    pub downweighted_common_s: f64,
    pub matched_spans: Vec<AlignedSpan>,
    pub conflicts: Vec<String>,
    /// Seconds unexplained by either modality.
    pub missing_coverage_s: f64,
    pub name_hint_score: f64,
    /// Non-common seconds, with an extra second per second of cross-modal
    /// agreement and exclusive picture. Ranking compares these separately.
    pub score: f64,
    pub evidence_status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub enum AlignmentVerdict {
    Preferred {
        winner: CandidateExplanation,
        runners_up: Vec<CandidateExplanation>,
    },
    Ambiguous {
        candidates: Vec<CandidateExplanation>,
        reason: String,
    },
    Abstained {
        reason: String,
    },
}

impl AlignmentVerdict {
    /// Stream the full verdict including rival evidence and preview spans.
    pub fn write_json(&self, writer: impl std::io::Write) -> serde_json::Result<()> {
        serde_json::to_writer(writer, self)
    }
}

type Range = (f64, f64);

fn union(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut result: Vec<Range> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = result.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        result.push((start, end));
    }
    result
}

fn seconds(ranges: Vec<Range>) -> f64 {
    union(ranges).iter().map(|(a, b)| b - a).sum()
}

#[derive(Clone, Copy)]
struct Fit {
    scale: f64,
    offset: f64,
}

impl Fit {
    fn through((x, y): Range, (u, v): Range) -> Self {
        let scale = (v - y) / (u - x);
        Self {
            scale,
            offset: y - scale * x,
        }
    }

    fn at(self, t: f64) -> f64 {
        self.scale.mul_add(t, self.offset)
    }

    fn valid(self) -> bool {
        self.scale.is_finite() && self.scale > 0. && self.offset.is_finite()
    }
}

struct Window {
    start: f64,
    end: f64,
    observed: Fit,
}

// The timeline gives an independent affine hypothesis per occurrence.
// Reject outliers before fitting, including same-digest hits in the wrong
// position. Linear residuals attain their extrema at the endpoints.
fn inlier(
    clip: &TimelineClip,
    obs: &DeliveryObservation,
    expected: Fit,
    duration: f64,
    tolerance: f64,
) -> Option<Window> {
    let start = obs.output_start_s.max(clip.timeline_start_s).max(0.);
    let end = obs.output_end_s.min(clip.timeline_end_s).min(duration);
    if end <= start {
        return None;
    }
    let observed = Fit::through(
        (obs.output_start_s, obs.source_start_s),
        (obs.output_end_s, obs.source_end_s),
    );
    (observed.valid()
        && [start, end]
            .iter()
            .all(|&t| (observed.at(t) - expected.at(t)).abs() <= tolerance))
    .then_some(Window {
        start,
        end,
        observed,
    })
}

// Use the widest baseline in each connected group. Duplicate interior
// detections cannot bias the slope. Fall back to the timeline fit if noisy
// endpoints would lose consensus or extrapolate outside the source range.
fn fit_group(
    clip: &TimelineClip,
    windows: &[Window],
    expected: Fit,
    tolerance: f64,
) -> AlignedSpan {
    let first = &windows[0];
    let last = windows
        .iter()
        .max_by(|a, b| a.end.total_cmp(&b.end))
        .unwrap();
    let (start, end) = (first.start, last.end);
    let fit = Fit::through(
        (start, first.observed.at(start)),
        (end, last.observed.at(end)),
    );
    let supported = fit.valid()
        && fit.at(start) >= clip.source_start_s
        && fit.at(end) <= clip.source_end_s
        && windows.iter().all(|w| {
            [w.start, w.end]
                .iter()
                .all(|&t| (fit.at(t) - w.observed.at(t)).abs() <= tolerance)
        });
    let model = if supported { fit } else { expected };
    AlignedSpan {
        asset_id: clip.asset_id.clone(),
        track_kind: clip.track_kind,
        output_start_s: start,
        output_end_s: end,
        source_start_s: model.at(start),
        source_end_s: model.at(end),
        scale: model.scale,
        offset_s: model.offset,
        downweighted_common: clip.is_common_slate_or_stock,
    }
}

fn match_project(
    p: &ProjectTimelineCandidate,
    observations: &[DeliveryObservation],
    duration: f64,
    tolerance: f64,
) -> CandidateExplanation {
    let mut clips = HashMap::new();
    for (i, c) in p.clips.iter().enumerate().filter(|(_, c)| c.active()) {
        clips
            .entry((c.asset_id.as_str(), c.track_kind))
            .or_insert_with(Vec::new)
            .push(i);
    }
    let mut groups: BTreeMap<usize, (Fit, Vec<Window>)> = BTreeMap::new();
    let mut conflicts = Vec::new();
    for o in observations
        .iter()
        .filter(|o| o.valid() && o.output_start_s < duration && o.output_end_s > 0.)
    {
        let Some(indices) = clips.get(&(o.asset_id.as_str(), o.track_kind)) else {
            continue;
        };
        let mut matched = false;
        for &i in indices {
            let c = &p.clips[i];
            let expected = Fit::through(
                (c.timeline_start_s, c.source_start_s),
                (c.timeline_end_s, c.source_end_s),
            );
            if !expected.valid() {
                continue;
            }
            if let Some(w) = inlier(c, o, expected, duration, tolerance) {
                groups
                    .entry(i)
                    .or_insert_with(|| (expected, Vec::new()))
                    .1
                    .push(w);
                matched = true;
            }
        }
        if !matched {
            conflicts.push(format!(
                "{} at {}–{}s conflicts with timeline order, speed or source offset",
                o.asset_id, o.output_start_s, o.output_end_s
            ));
        }
    }
    let mut spans = Vec::new();
    for (i, (expected, mut windows)) in groups {
        windows.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
        let mut start = 0;
        let mut end = windows[0].end;
        for (j, w) in windows.iter().enumerate().skip(1) {
            if w.start > end {
                spans.push(fit_group(
                    &p.clips[i],
                    &windows[start..j],
                    expected,
                    tolerance,
                ));
                start = j;
            }
            end = end.max(w.end);
        }
        spans.push(fit_group(
            &p.clips[i],
            &windows[start..],
            expected,
            tolerance,
        ));
    }
    spans.sort_by(|a, b| {
        a.output_start_s
            .total_cmp(&b.output_start_s)
            .then(a.asset_id.cmp(&b.asset_id))
            .then(a.output_end_s.total_cmp(&b.output_end_s))
    });
    let coverage = |include: fn(&AlignedSpan) -> bool| {
        seconds(
            spans
                .iter()
                .filter(|s| include(s))
                .map(|s| (s.output_start_s, s.output_end_s))
                .collect(),
        )
    };
    CandidateExplanation {
        project_id: p.project_id.clone(),
        revision_id: p.revision_id.clone(),
        unique_picture_s: coverage(|s| s.track_kind == TrackKind::Video),
        unique_audio_s: coverage(|s| s.track_kind == TrackKind::Audio),
        distinguishing_picture_s: 0.,
        downweighted_common_s: coverage(|s| s.downweighted_common),
        missing_coverage_s: (duration - coverage(|_| true)).max(0.),
        matched_spans: spans,
        conflicts,
        name_hint_score: if p.name_hint_score.is_finite() {
            p.name_hint_score.clamp(0., 1.)
        } else {
            0.
        },
        score: 0.,
        evidence_status: "inferred",
    }
}

// Sweep each asset separately. Union within an edit first so duplicate
// windows or layers never compete with themselves. Union across assets
// afterwards so simultaneous exclusive layers earn one second per second.
fn exclusive_picture(edits: &[CandidateExplanation]) -> Vec<f64> {
    let mut events = HashMap::new();
    let mut exclusive = vec![Vec::new(); edits.len()];
    for (i, edit) in edits.iter().enumerate() {
        let mut assets = HashMap::new();
        for s in &edit.matched_spans {
            if s.track_kind == TrackKind::Video && !s.downweighted_common {
                assets
                    .entry(&s.asset_id)
                    .or_insert_with(Vec::new)
                    .push((s.output_start_s, s.output_end_s));
            }
        }
        for (asset, ranges) in assets {
            let edges = events.entry(asset).or_insert_with(Vec::new);
            for (start, end) in union(ranges) {
                edges.push((start, i, true));
                edges.push((end, i, false));
            }
        }
    }
    for mut edges in events.into_values() {
        edges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut active = HashSet::<usize>::new();
        let mut prev = 0.;
        for (time, i, enter) in edges {
            if time > prev && active.len() == 1 {
                let owner = *active.iter().next().unwrap();
                exclusive[owner].push((prev, time));
            }
            if enter {
                active.insert(i);
            } else {
                active.remove(&i);
            }
            prev = time;
        }
    }
    exclusive.into_iter().map(seconds).collect()
}

fn evidence(edit: &CandidateExplanation) -> [f64; 3] {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for s in edit.matched_spans.iter().filter(|s| !s.downweighted_common) {
        let ranges = match s.track_kind {
            TrackKind::Video => &mut video,
            TrackKind::Audio => &mut audio,
        };
        ranges.push((s.output_start_s, s.output_end_s));
    }
    let both = seconds(video.iter().chain(&audio).copied().collect());
    let agreement = (seconds(video) + seconds(audio) - both).max(0.);
    [edit.distinguishing_picture_s, agreement, both]
}

/// Compare only authorized revisions. Sub-frame differences within the
/// configured tolerance do not resolve a tie. Names only affect display.
pub fn align_delivery(
    delivery_duration_s: f64,
    observations: &[DeliveryObservation],
    candidates: &[ProjectTimelineCandidate],
    config: &AlignConfig,
) -> AlignmentVerdict {
    let abstain = |reason: &str| AlignmentVerdict::Abstained {
        reason: reason.into(),
    };
    if !delivery_duration_s.is_finite() || delivery_duration_s <= 0. {
        return abstain("Invalid delivery duration");
    }
    if let Err(error) = config.validate() {
        return abstain(&error.to_string());
    }
    let edits: Vec<_> = candidates
        .iter()
        .filter(|p| p.authorized)
        .map(|p| match_project(p, observations, delivery_duration_s, config.tolerance_s))
        .collect();
    let exclusive = exclusive_picture(&edits);
    let mut ranked: Vec<_> = edits
        .into_iter()
        .zip(exclusive)
        .map(|(mut edit, rare)| {
            edit.distinguishing_picture_s = rare;
            let key = evidence(&edit);
            edit.score = key.iter().sum();
            (key, edit)
        })
        .collect();
    let mut eligible: Vec<_> = ranked
        .iter()
        .enumerate()
        .filter(|(_, (key, _))| key[2] > 0. && key[2] >= config.min_coverage_s)
        .map(|(i, _)| i)
        .collect();
    if eligible.is_empty() {
        return abstain("No authorized edit has meaningful non-common coverage");
    }
    // Compare against each tier's maximum to avoid a non-transitive
    // approximate-equality sort. Never consult a name in this decision.
    for tier in 0..3 {
        let best = eligible
            .iter()
            .map(|&i| ranked[i].0[tier])
            .fold(0., f64::max);
        eligible.retain(|&i| best - ranked[i].0[tier] <= config.tolerance_s);
    }
    let winner = (eligible.len() == 1).then(|| ranked.remove(eligible[0]).1);
    ranked.sort_by(|(a, x), (b, y)| {
        b.partial_cmp(a)
            .unwrap()
            .then(y.name_hint_score.total_cmp(&x.name_hint_score))
    });
    let others = ranked.into_iter().map(|(_, e)| e).collect();
    match winner {
        Some(winner) => AlignmentVerdict::Preferred {
            winner,
            runners_up: others,
        },
        None => AlignmentVerdict::Ambiguous {
            candidates: others,
            reason: "The leading edits have indistinguishable media coverage".into(),
        },
    }
}
