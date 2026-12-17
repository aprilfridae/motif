use lineage::*;
use TrackKind::{Audio, Video};

fn clip(id: &str, kind: TrackKind, start: f64, end: f64) -> TimelineClip {
    TimelineClip {
        asset_id: id.into(),
        track_kind: kind,
        timeline_start_s: start,
        timeline_end_s: end,
        source_start_s: 0.,
        source_end_s: end - start,
        is_common_slate_or_stock: id == "slate",
        muted: false,
    }
}

fn observe(c: &TimelineClip) -> DeliveryObservation {
    DeliveryObservation {
        asset_id: c.asset_id.clone(),
        track_kind: c.track_kind,
        output_start_s: c.timeline_start_s,
        output_end_s: c.timeline_end_s,
        source_start_s: c.source_start_s,
        source_end_s: c.source_end_s,
    }
}

fn project(id: &str, clips: Vec<TimelineClip>) -> ProjectTimelineCandidate {
    ProjectTimelineCandidate {
        project_id: id.into(),
        revision_id: format!("{id}-r1"),
        authorized: true,
        clips,
        ..Default::default()
    }
}

fn align(obs: &[DeliveryObservation], projects: &[ProjectTimelineCandidate]) -> AlignmentVerdict {
    align_delivery(60., obs, projects, &AlignConfig::default())
}

fn preferred(v: AlignmentVerdict) -> CandidateExplanation {
    match v {
        AlignmentVerdict::Preferred { winner, .. } => winner,
        other => panic!("expected a preferred edit, got {other:?}"),
    }
}

#[test]
fn ambiguous_cut() {
    let shared = vec![clip("slate", Video, 0., 10.), clip("score", Audio, 0., 60.)];
    let mut a = project("A", shared.clone());
    a.hints.project_name = "North_Final_Export.prproj".into();
    let mut b = project("B", shared.clone());
    b.hints.project_name = "untitled_edit_02.prproj".into();
    b.clips
        .extend([clip("X", Video, 12., 20.), clip("Y", Video, 34., 46.)]);
    let mut obs: Vec<_> = shared.iter().map(observe).collect();
    let hints = NameHints {
        project_name: "north-final-export.mp4".into(),
        ..Default::default()
    };
    let projects = shortlist_candidates(&obs, &[b.clone(), a], &hints);
    let AlignmentVerdict::Ambiguous { candidates, .. } = align(&obs, &projects) else {
        panic!("a matching name cannot identify an edit");
    };
    assert_eq!(candidates.len(), 2);
    assert!(candidates[0].name_hint_score > candidates[1].name_hint_score);
    for c in candidates {
        assert_eq!(c.distinguishing_picture_s, 0.);
        assert_eq!(c.downweighted_common_s, 10.);
        assert_eq!(c.unique_audio_s, 60.);
        assert_eq!(c.evidence_status, "inferred");
    }
    obs.extend(b.clips[2..].iter().map(observe));
    let AlignmentVerdict::Preferred { winner, runners_up } = align(&obs, &projects) else {
        panic!("verified shots must distinguish B");
    };
    assert_eq!(winner.project_id, "B");
    assert_eq!(winner.distinguishing_picture_s, 20.);
    assert_eq!(winner.evidence_status, "inferred");
    assert_eq!(runners_up.len(), 1);
    assert_eq!(runners_up[0].distinguishing_picture_s, 0.);
    let preview: Vec<_> = winner
        .matched_spans
        .iter()
        .filter(|s| s.track_kind == Video && !s.downweighted_common)
        .map(|s| (s.asset_id.as_str(), s.output_start_s, s.output_end_s))
        .collect();
    assert_eq!(preview, [("X", 12., 20.), ("Y", 34., 46.)]);
}

#[test]
fn swapped_order_and_muted_audio() {
    let clips = vec![
        clip("x", Video, 0., 5.),
        clip("y", Video, 5., 10.),
        clip("score", Audio, 0., 60.),
    ];
    let obs: Vec<_> = clips.iter().map(observe).collect();
    let mut bad = project("bad", clips.clone());
    bad.clips[0].asset_id = "y".into();
    bad.clips[1].asset_id = "x".into();
    bad.clips[2].muted = true;
    let AlignmentVerdict::Preferred { winner, runners_up } =
        align(&obs, &[bad, project("right", clips)])
    else {
        panic!()
    };
    assert_eq!(winner.project_id, "right");
    let wrong = &runners_up[0];
    assert_eq!(wrong.unique_audio_s, 0.);
    assert_eq!(wrong.unique_picture_s, 0.);
    assert_eq!(wrong.conflicts.len(), 2);
}

#[test]
fn retimed_overlapping_windows_and_outlier() {
    let mut shot = clip("x", Video, 10., 20.);
    shot.source_start_s = 30.;
    shot.source_end_s = 35.;
    let mut first = observe(&shot);
    first.output_end_s = 16.;
    first.source_end_s = 33.;
    let mut last = observe(&shot);
    last.output_start_s = 14.;
    last.source_start_s = 32.;
    let mut false_hit = observe(&shot);
    false_hit.source_start_s += 1.;
    let w = preferred(align(
        &[last, false_hit, first.clone(), first],
        &[project("p", vec![shot])],
    ));
    assert_eq!(w.unique_picture_s, 10.);
    assert_eq!(w.missing_coverage_s, 50.);
    assert_eq!(w.matched_spans.len(), 1);
    assert_eq!(w.matched_spans[0].scale, 0.5);
    assert_eq!(w.matched_spans[0].offset_s, 25.);
    assert_eq!(w.conflicts.len(), 1);
}

#[test]
fn scope_and_common_only() {
    let mut jingle = clip("jingle", Audio, 0., 5.);
    jingle.is_common_slate_or_stock = true;
    let obs = [observe(&jingle)];
    let common = project("stock", vec![jingle.clone()]);
    jingle.is_common_slate_or_stock = false;
    let mut denied = project("private", vec![jingle.clone()]);
    denied.authorized = false;
    jingle.muted = true;
    let muted = project("muted", vec![jingle]);
    let projects = [denied, muted, common];
    let list = shortlist_candidates(&obs, &projects, &NameHints::default());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].project_id, "stock");
    assert!(matches!(
        align(&obs, &projects),
        AlignmentVerdict::Abstained { .. }
    ));
    assert!(matches!(
        align(&obs, &[]),
        AlignmentVerdict::Abstained { .. }
    ));
}

#[test]
fn shared_picture_with_separate_cuts_and_audio_agreement() {
    let first = clip("rush", Video, 0., 10.);
    let mut next = clip("rush", Video, 10., 20.);
    next.source_start_s = 40.;
    next.source_end_s = 60.;
    let audio = clip("vox", Audio, 2., 12.);
    let obs = [observe(&first), observe(&next), observe(&audio)];
    let mut a = project("a", vec![first.clone(), next.clone()]);
    a.name_hint_score = 1.;
    let b = project("b", vec![first, next, audio]);
    let w = preferred(align(&obs, &[a, b]));
    assert_eq!(w.project_id, "b");
    assert_eq!(w.distinguishing_picture_s, 0.);
    assert_eq!(w.unique_picture_s, 20.);
    assert_eq!(w.missing_coverage_s, 40.);
    assert_eq!(w.matched_spans.len(), 3);
    assert_eq!(w.matched_spans[2].scale, 2.);
    assert_eq!(w.matched_spans[2].offset_s, 20.);
    assert_eq!(
        serde_json::to_value(w).unwrap()["evidence_status"],
        "inferred"
    );
}

#[test]
fn partially_shared_picture_beats_long_audio_and_a_name() {
    let x = clip("x", Video, 2., 22.);
    let audio = clip("voice", Audio, 0., 60.);
    let obs = [observe(&x), observe(&audio)];
    let mut a = project("a", vec![clip("x", Video, 2., 19.), audio]);
    a.name_hint_score = 1.;
    let b = project("b", vec![x.clone(), x]);
    let w = preferred(align(&obs, &[a, b]));
    assert_eq!(w.project_id, "b");
    assert_eq!(w.distinguishing_picture_s, 3.);
    assert_eq!(w.unique_picture_s, 20.);
}

#[test]
fn invalid_inputs_and_missing_authorization_fail_closed() {
    let x = clip("x", Video, 0., 15.);
    let p = project("p", vec![x.clone()]);
    let mut json = serde_json::to_value(&p).unwrap();
    json.as_object_mut().unwrap().remove("authorized");
    let denied = serde_json::from_value(json).unwrap();
    assert!(matches!(
        align(&[observe(&x)], &[denied]),
        AlignmentVerdict::Abstained { .. }
    ));
    let mut invalid = observe(&x);
    invalid.source_end_s = f64::NAN;
    assert!(matches!(
        align(&[invalid], &[p]),
        AlignmentVerdict::Abstained { .. }
    ));
    let config = AlignConfig {
        tolerance_s: -1.,
        ..Default::default()
    };
    assert!(config.validate().is_err());
    assert!(matches!(
        align_delivery(60., &[], &[], &config),
        AlignmentVerdict::Abstained { .. }
    ));
}

#[test]
fn streamed_verdict_preserves_ambiguity() {
    let x = clip("x", Video, 0., 15.);
    let projects = [project("a", vec![x.clone()]), project("b", vec![x.clone()])];
    let mut bytes = Vec::new();
    align(&[observe(&x)], &projects)
        .write_json(&mut bytes)
        .unwrap();
    let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let edits = result["Ambiguous"]["candidates"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert!(edits
        .iter()
        .all(|e| e["evidence_status"] == "inferred" && e["distinguishing_picture_s"] == 0.));
}
