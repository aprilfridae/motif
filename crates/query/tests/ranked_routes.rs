use query::*;
use std::io::Cursor;

#[test]
fn structured_query() {
    let raw = r#""kick_017" soft piano bpm:85..95 key:Dm -loop ext:wav kind:audio"#;
    let q = parse_query(raw);
    assert_eq!(q.raw, raw);
    assert_eq!(q.exact_phrases, ["kick_017"]);
    assert_eq!(q.terms, ["soft", "piano"]);
    assert_eq!(q.negated_terms, ["loop"]);
    assert_eq!(q.bpm, Some(BpmRange { min: 85., max: 95. }));
    assert_eq!(q.key.as_deref(), Some("D:min"));
    assert_eq!(q.extensions, ["wav"]);
    assert_eq!(q.kinds, ["audio"]);
    assert!(q.is_literal_id);
    assert_eq!(q.chips.len(), 8);
    assert_eq!(q.without_chip(4).key, None);
    for key in ["Dm", "D:min", "d minor", "D min"] {
        let parsed = parse_query(&format!("key:{key} piano"));
        assert_eq!(parsed.key.as_deref(), Some("D:min"));
        assert_eq!(parsed.terms, ["piano"]);
    }
    for key in ["F#maj", "F# major", "F#:maj"] {
        assert_eq!(
            parse_query(&format!("key:{key}")).key.as_deref(),
            Some("F#:maj")
        );
    }
    assert_eq!(parse_query("bpm:85-95").bpm, q.bpm);
    assert_eq!(
        parse_query("bpm:90").bpm,
        Some(BpmRange { min: 90., max: 90. })
    );
    assert_eq!(
        parse_query("bpm:95..85 key:no").terms,
        ["bpm:95..85", "key:no"]
    );
    assert!(!parse_query("soft piano kind:3d").is_literal_id);
    for id in ["take_01", "音.wav", "kick12", r#""soft piano""#] {
        assert!(parse_query(id).is_literal_id);
    }
}

fn hit(id: &str, seg: &str) -> RankedHit {
    RankedHit {
        revision_id: id.into(),
        segment_id: Some(seg.into()),
        locator: Some(serde_json::json!({"at":seg})),
        score: 1.,
        reason: "text".into(),
    }
}
fn route(name: &str, hits: Vec<RankedHit>) -> RouteInput {
    RouteInput {
        name: name.into(),
        weight: 1.,
        hits,
    }
}
#[test]
fn lexical() {
    let q = parse_query(r#""Kíck_017" OR -loop"#);
    assert_eq!(q.fts5_match().unwrap(), r#""Kíck_017" AND "OR" NOT "loop""#);
    assert!(parse_query("bpm:85 -kick").fts5_match().is_none());
    let rows = vec![
        LexicalCandidate {
            hit: hit("c", "3"),
            filename: "other.wav".into(),
            bm25: -1.0,
        },
        LexicalCandidate {
            hit: hit("b", "2"),
            filename: "other.wav".into(),
            bm25: -2.0,
        },
        LexicalCandidate {
            hit: hit("a", "1"),
            filename: "ki\u{301}ck_017.wav".into(),
            bm25: 0.0,
        },
    ];
    let hits = rank_lexical(&q, rows);
    assert_eq!(hits[0].reason, "exact");
    assert_eq!(hits[1].revision_id, "b");
}
#[test]
fn ranked_routes() {
    let text = route("lexical", vec![hit("b", "1"), hit("b", "2"), hit("a", "3")]);
    let fallback = fuse_routes(&[text.clone(), route("missing", vec![])], 60., false, 10);
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].score, 1. / 61.);
    assert_eq!(fallback[1].score, 1. / 62.);
    assert_eq!(fallback[0].alternate_occurrences, [hit("b", "2")]);
    let model = route("audio", vec![hit("a", "3"), hit("b", "1")]);
    let merged = fuse_routes(&[text, model], 60., false, 10);
    assert_eq!(merged[0].revision_id, "a");
    assert_eq!(merged[0].score, 1. / 61. + 1. / 62.);
    assert!(merged[0].alternate_occurrences.is_empty());
    assert_eq!(merged[1].alternate_occurrences.len(), 1);
}

#[test]
fn literal_and_cursor() {
    let mut exact = route("exact", vec![hit("z", "1")]);
    exact.weight = 0.25;
    let routes = [exact, route("audio", vec![hit("a", "2")])];
    assert_eq!(fuse_routes(&routes, 60., false, 1)[0].revision_id, "a");
    let results = fuse_routes(&routes, 60., true, 2);
    assert_eq!(results[0].revision_id, "z");
    let cursor = SearchCursor::new("q", "s", 42, &results[0]);
    let token = cursor.encode();
    let decoded = SearchCursor::decode(&token, "q", "s", 42).unwrap();
    assert_eq!(decoded, cursor);
    assert_eq!(decoded.encode(), token);
    assert_eq!(decoded.resume_index(&results).unwrap(), 1);
    for (q, s, e) in [("Q", "s", 42), ("q", "S", 42), ("q", "s", 43)] {
        assert!(SearchCursor::decode(&token, q, s, e).is_err());
    }
    assert!(SearchCursor::decode("{}", "q", "s", 42).is_err());
}

fn wav(rate: u32, bits: u16, float: bool, channels: u16, data: &[f32]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: bits,
        sample_format: if float {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let mut w = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for &x in data {
        if float {
            w.write_sample(x).unwrap()
        } else {
            w.write_sample((x * 2f32.powi(bits as i32 - 1)) as i32)
                .unwrap()
        }
    }
    w.finalize().unwrap();
    bytes.into_inner()
}
#[test]
fn short_wav_formats() {
    for rate in [44100, 48000] {
        for (bits, float) in [
            (8, false),
            (16, false),
            (24, false),
            (32, false),
            (32, true),
        ] {
            let n = rate as usize * 120 / 1000;
            let mut data = vec![0.; n];
            data[n - 1] = -0.5;
            let bytes = wav(rate, bits, float, 1, &data);
            let decoded = decode_wav_reader(&bytes[..]).unwrap();
            assert_eq!(decoded.info.duration_ms, 120);
            assert_eq!(decoded.info.total_frames, n as u64);
            assert_eq!(decoded.mono, data);
            let p = peak_pyramid(&decoded.mono);
            for (bars, len) in [(p.bars_64, 64), (p.bars_200, 200), (p.bars_600, 600)] {
                assert_eq!(bars.len(), len);
                assert_eq!(bars[len - 1], 1.);
                assert_eq!(bars.iter().sum::<f32>(), 1.);
            }
        }
    }
}
#[test]
fn cancellation_and_silence() {
    let stereo = wav(48000, 16, false, 2, &[0.5, -0.5, -0.25, 0.25]);
    let decoded = decode_wav_reader(&stereo[..]).unwrap();
    assert!(decoded.info.channel_substituted);
    assert_eq!(decoded.mono, [0.5, -0.25]);
    assert!(decode_wav_reader(&stereo[..stereo.len() - 1]).is_err());
    let quiet = wav(44100, 32, true, 2, &[0.; 1024]);
    let decoded = decode_wav_reader(&quiet[..]).unwrap();
    assert!(!decoded.info.channel_substituted);
    assert!(decoded.info.loudness_lufs_approx.is_finite());
    assert_eq!(peak_pyramid(&decoded.mono).bars_64, vec![0.; 64]);
    assert_eq!(timbre_vector(&decoded.mono, 44100).values, [0.; 90]);
    assert_eq!(cosine_similarity(&[0.; 90], &[0.; 90]), 0.);
}

fn drum(kind: &str, rate: u32, pitch: f32, gain: f32, mut seed: u32) -> [f32; 90] {
    let mut samples = vec![0.; 37];
    for i in 0..rate / 4 {
        let t = i as f32 / rate as f32;
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = seed as f32 / u32::MAX as f32 * 2. - 1.;
        let tone = |hz: f32| (std::f32::consts::TAU * hz * pitch * t).cos();
        let x = match kind {
            "kick" => tone(60. + 75. * (-40. * t).exp()) * (-18. * t).exp(),
            "snare" => (tone(200.) * 0.6 + noise) * (-14. * t).exp(),
            _ => (tone(7500.) + tone(9900.) + noise * 0.5) * (-55. * t).exp(),
        };
        samples.push(x * gain);
    }
    let v = timbre_vector(&samples, rate);
    assert_eq!(v.trim_offset_samples, 37);
    assert!((v.values.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 1e-5);
    v.values
}
#[test]
fn drum_family_rank_one() {
    let families = ["kick", "snare", "hat"];
    let candidates = families.map(|s| (s, drum(s, 44100, 1., 0.5, 42)));
    for s in families {
        for pitch in [0.96, 1.04] {
            let v = drum(s, 48000, pitch, 0.08, 17);
            assert_eq!(top_k_similar(&v, &candidates, 1)[0].0, s);
            let ids: Vec<&str> = candidates.iter().map(|(id, _)| *id).collect();
            let vecs: Vec<[f32; DIMENSIONS]> = candidates.iter().map(|(_, vec)| *vec).collect();
            let unit = top_k_similar_unit(&v, &ids, &vecs, 2);
            let std = top_k_similar(&v, &candidates, 2);
            assert_eq!(unit.len(), std.len());
            assert_eq!(unit[0].0, s);
            assert_eq!(unit[0].0, std[0].0);
            assert!((unit[0].1 - std[0].1).abs() < 1e-5);
        }
    }
}

#[test]
fn cursor_rejects_invalid_scores_and_missing_anchors() {
    let results = fuse_routes(&[route("audio", vec![hit("a", "1")])], DEFAULT_K, false, 1);
    let mut cursor = SearchCursor::new("q", "s", 7, &results[0]);
    assert_eq!(cursor.resume_index(&[]), Err(CursorError::Stale));
    cursor.last_score_bits += 1;
    assert_eq!(cursor.resume_index(&results), Err(CursorError::Stale));
    for invalid in [f64::NAN, f64::INFINITY, -1.] {
        cursor.last_score_bits = invalid.to_bits();
        assert_eq!(
            SearchCursor::decode(&cursor.encode(), "q", "s", 7),
            Err(CursorError::Invalid)
        );
    }
}

#[test]
fn lexical_literal_overrides_stronger_route_and_retains_its_locator() {
    let q = parse_query("kick_017 ext:wav");
    let lexical = rank_lexical(
        &q,
        [LexicalCandidate {
            hit: hit("b", "exact"),
            filename: "Kick_017.wav".into(),
            bm25: -1.,
        }],
    );
    let mut audio = route("audio", vec![hit("a", "1"), hit("b", "2")]);
    audio.weight = 100.;
    let results = fuse_routes(&[audio, route("lexical", lexical)], 0., q.is_literal_id, 1);
    assert_eq!(results[0].revision_id, "b");
    assert_eq!(results[0].score, 100. / 62. + 1. / 61.);
    assert_eq!(
        results[0].best_hit.locator,
        Some(serde_json::json!({"at":"exact"}))
    );
    assert_eq!(results[0].alternate_occurrences, [hit("b", "2")]);
}

#[test]
fn bounded_decode_and_stereo_threshold() {
    let mut bytes = wav(44100, 16, false, 1, &[0.5]);
    let offset = bytes.windows(4).position(|x| x == b"data").unwrap() + 4;
    bytes[offset..offset + 4].copy_from_slice(&((MAX_WAV_SAMPLES + 1) * 2).to_le_bytes());
    assert!(matches!(
        decode_wav_reader(&bytes[..]),
        Err(WavError::TooLarge)
    ));
    for (l, r, expected, substituted) in [(0.75, -1., -1., true), (0.5, -1., -0.25, false)] {
        let stereo = wav(48000, 32, true, 2, &[l, r]);
        let decoded = decode_wav_reader(&stereo[..]).unwrap();
        assert_eq!(decoded.info.channel_substituted, substituted);
        assert_eq!(decoded.mono, [expected]);
    }
    let bad = wav(44100, 32, true, 1, &[f32::NAN, f32::INFINITY]);
    assert_eq!(decode_wav_reader(&bad[..]).unwrap().mono, [0., 0.]);
}

#[test]
fn uneven_peak_bins() {
    let mut mono = vec![0.; 601];
    mono[1] = -0.125;
    mono[300] = 0.25;
    mono[301] = -0.5;
    let p = peak_pyramid(&mono);
    for bars in [p.bars_64, p.bars_200, p.bars_600] {
        assert_eq!(bars[0], 0.25);
        assert_eq!(bars[bars.len() / 2 - 1], 0.5);
        assert_eq!(bars[bars.len() / 2], 1.);
        assert_eq!(bars.iter().sum::<f32>(), 1.75);
    }
}

#[test]
fn trim_threshold_attack_and_two_second_cutoff() {
    let mut source = vec![0.01, 0.009];
    source.extend((0..64000).map(|i| {
        if !(3200..62400).contains(&i) {
            (std::f32::consts::TAU * 500. * i as f32 / 32000.).cos()
        } else {
            0.
        }
    }));
    let first = timbre_vector(&source, 32000);
    assert_eq!(first.trim_offset_samples, 2);
    assert!(first.values[..25].iter().any(|&x| x > 0.));
    assert!(first.values[25..50].iter().any(|&x| x > 0.));
    assert!(first.values[50] > 0. && first.values[51] > 0. && first.values[89] > 0.);
    assert!(first.values[52..89].iter().all(|&x| x == 0.));
    source.extend([1.; 1600]);
    assert_eq!(first.values, timbre_vector(&source, 32000).values);
    assert_eq!(timbre_vector(&[], 48000).values, [0.; 90]);
}
