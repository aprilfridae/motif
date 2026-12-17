use query::audio_intel::{
    analyze_audio, decode_semantic_bytes, encode_semantic_bytes, AcousticProfile, AudioAnalysis,
    SEMANTIC_DIM,
};
use query::semantic::{parse_semantic_audio_query, score_audio_semantic, SemanticAudioQuery};
use query::{canonicalize_musical_key, parse_query};
use std::f64::consts::TAU;

const SR: u32 = 44_100;
const SR_F: f64 = 44_100.0;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }
    fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        let u = ((x >> 11) as f64) / ((1u64 << 53) as f64);
        u * 2.0 - 1.0
    }
}

fn zeros(seconds: f64) -> Vec<f32> {
    vec![0.0f32; (seconds * SR_F).round() as usize]
}

fn add_at(buf: &mut [f32], start_sec: f64, src: &[f32]) {
    let start = (start_sec * SR_F).round() as usize;
    for (i, &v) in src.iter().enumerate() {
        if start + i < buf.len() {
            buf[start + i] += v;
        }
    }
}

fn ms_of(samples: usize) -> u64 {
    (samples as u64 * 1000) / SR as u64
}

// --- 1. Distorted 808 bass: 55 Hz through tanh(8x) + octave fuzz ---
fn distorted_808_signal(dur: f64) -> Vec<f32> {
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f64 / SR_F;
        let env = {
            let atk = (t / 0.005).min(1.0);
            let rel = ((dur - t) / 0.02).clamp(0.0, 1.0);
            atk * rel
        };
        let fund = (TAU * 55.0 * t).sin();
        let oct = (TAU * 110.0 * t).sin();
        let y = (8.0 * fund).tanh() + 0.35 * (8.0 * oct).tanh();
        out[i] = ((y / 1.35) * 0.85 * env) as f32;
    }
    out
}

fn f01_distorted_808() -> Vec<f32> {
    distorted_808_signal(1.6)
}

// --- 2. Distorted Reese bass: detuned 55 Hz + 56.2 Hz saws through overdrive ---
fn saw_additive(freq: f64, t: f64, max_freq: f64) -> f64 {
    let mut s = 0.0;
    let max_h = ((max_freq / freq).floor() as usize).max(1);
    for h in 1..=max_h {
        let a = 1.0 / h as f64;
        s += a * (TAU * freq * h as f64 * t).sin();
    }
    s * 0.6
}

fn f02_distorted_reese() -> Vec<f32> {
    let dur = 4.0;
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f64 / SR_F;
        let env = ((t / 0.005).min(1.0) * ((dur - t) / 0.02).clamp(0.0, 1.0)) as f64;
        let a = saw_additive(55.0, t, 2800.0);
        let b = saw_additive(56.2, t, 2800.0);
        let x = 0.5 * (a + b);
        let y = (2.4 * x).tanh();
        out[i] = (y * 0.8 * env) as f32;
    }
    out
}

// --- 3. Clean pure sub bass: pure 50 Hz sine, zero clipping ---
fn f03_clean_sub() -> Vec<f32> {
    let dur = 2.0;
    let n = (dur * SR_F) as usize;
    (0..n)
        .map(|i| (0.8 * (TAU * 50.0 * i as f64 / SR_F).sin()) as f32)
        .collect()
}

// --- 4. Punchy trap kick: 180->46 Hz sweep in 45 ms, 3 ms attack, 260 ms decay ---
fn f04_punchy_kick() -> Vec<f32> {
    let dur = 0.34f64;
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let mut phase = 0.0f64;
    let tau = 0.260 / 2.302_585;
    for i in 0..n {
        let t = i as f64 / SR_F;
        let freq = 46.0 + 134.0 * (-t / 0.012).exp();
        phase += TAU * freq / SR_F;
        let body = phase.sin();
        let atk = (t / 0.003).min(1.0);
        let dec = (-(t.max(0.003) - 0.003) / tau).exp();
        let env = atk * dec;
        out[i] = (body * env * 0.9) as f32;
    }
    let fade = (0.01 * SR_F) as usize;
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        out[n - 1 - i] *= g;
    }
    out
}

fn one_pole_lp(x: f32, fc: f64, state: &mut f64) -> f32 {
    let a = (-TAU * fc / SR_F).exp();
    *state = (1.0 - a) * x as f64 + a * *state;
    *state as f32
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn new(kind: u8, fc: f64, q: f64) -> Self {
        let w0 = TAU * fc / SR_F;
        let alpha = w0.sin() / (2.0 * q);
        let cw = w0.cos();
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = if kind == 0 {
            // low-pass
            ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0)
        } else {
            // high-pass
            ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0)
        };
        Biquad {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (-2.0 * cw / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

// --- 5. Snappy snare: 190 Hz body + band-limited noise burst, 2 ms attack, 180 ms decay ---
fn f05_snappy_snare() -> Vec<f32> {
    let dur = 0.24f64;
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let tau_body = 0.180 / 2.302_585;
    let tau_noise = 0.055;
    let mut rng = Rng::new(0x5a4e_0011);
    let mut hp = Biquad::new(1, 800.0, 0.707);
    let mut lp = Biquad::new(0, 7500.0, 0.707);
    for i in 0..n {
        let t = i as f64 / SR_F;
        let atk = (t / 0.002).min(1.0);
        let body = (TAU * 190.0 * t).sin() * 0.32 * (-(t / tau_body)).exp();
        let white = rng.next() as f32;
        let noise = lp.process(hp.process(white)) as f64 * 1.45 * (-(t / tau_noise)).exp();
        out[i] = ((body + noise * 0.8) * atk * 0.9) as f32;
    }
    let fade = (0.008 * SR_F) as usize;
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        out[n - 1 - i] *= g;
    }
    out
}

// --- 6. Bright crisp hi-hat: high-pass >6 kHz metallic noise, 2 ms attack, 75 ms decay ---
fn f06_crisp_hihat() -> Vec<f32> {
    let dur = 0.12f64;
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let tau = 0.075 / 2.302_585;
    let mut rng = Rng::new(0x4a1f_0022);
    let mut hp = Biquad::new(1, 6500.0, 0.8);
    for i in 0..n {
        let t = i as f64 / SR_F;
        let atk = (t / 0.002).min(1.0);
        let noise = rng.next() as f32;
        let metal = (t * 11_000.0).sin().signum() as f32;
        let src = noise * (0.65 + 0.35 * metal);
        let hp2 = hp.process(src);
        let env = atk * (-(t / tau)).exp();
        out[i] = (hp2 as f64 * 1.4 * env * 0.85) as f32;
    }
    let fade = (0.005 * SR_F) as usize;
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        out[n - 1 - i] *= g;
    }
    out
}

// --- 7. Warm dark F minor pad: F3+Ab3+C4+F4, 350 ms attack, 3.0 s sustain, LP ~900 Hz ---
fn f07_warm_dark_pad() -> Vec<f32> {
    let dur = 3.65f64;
    let n = (dur * SR_F) as usize;
    let notes = [174.61, 207.65, 261.63, 349.23];
    let mut out = vec![0.0f32; n];
    let mut lp1 = 0.0f64;
    let mut lp2 = 0.0f64;
    for i in 0..n {
        let t = i as f64 / SR_F;
        let env = if t < 0.35 {
            t / 0.35
        } else if t < 3.35 {
            1.0
        } else {
            (1.0 - (t - 3.35) / 0.30).clamp(0.0, 1.0)
        };
        let mut s = 0.0;
        for &f in &notes {
            s += (TAU * f * t).sin() + 0.14 * (TAU * 2.0 * f * t).sin() + 0.06 * (TAU * 3.0 * f * t).sin();
        }
        s /= notes.len() as f64 * 1.2;
        let raw = (s * env * 0.75) as f32;
        let y1 = one_pole_lp(raw, 900.0, &mut lp1);
        let y2 = one_pole_lp(y1, 900.0, &mut lp2);
        out[i] = y2;
    }
    out
}

// --- 8. Bright C major synth lead: C4+E4+G4+C5+E5 bright harmonics, 2.5 s ---
fn f08_bright_c_lead() -> Vec<f32> {
    let dur = 2.5f64;
    let n = (dur * SR_F) as usize;
    let notes: [f64; 5] = [261.63, 329.63, 392.00, 523.25, 659.25];
    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f64 / SR_F;
        let env = (t / 0.004).min(1.0) * ((dur - t) / 0.025).clamp(0.0, 1.0);
        let mut s = 0.0;
        for &f in &notes {
            let max_h = ((9800.0 / f).floor() as usize).max(1);
            for h in 1..=max_h {
                let amp = 1.0 / (h as f64).powf(0.68);
                s += amp * (TAU * f * h as f64 * t).sin();
            }
        }
        out[i] = (s * env) as f32;
    }
    let peak = out.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    if peak > 0.0 {
        for v in &mut out {
            *v = *v / peak * 0.85;
        }
    }
    out
}

fn kick_pulse(dur_sec: f64, f_start: f64, f_end: f64, amp: f64, tau: f64) -> Vec<f32> {
    let n = (dur_sec * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let mut phase = 0.0f64;
    for i in 0..n {
        let t = i as f64 / SR_F;
        let freq = f_end + (f_start - f_end) * (-t / 0.015).exp();
        phase += TAU * freq / SR_F;
        let atk = (t / 0.002).min(1.0);
        let env = atk * (-t / tau).exp();
        out[i] = (phase.sin() * env * amp) as f32;
    }
    out
}

fn hat_pulse(dur_sec: f64, amp: f64, seed: u64) -> Vec<f32> {
    let n = (dur_sec * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let mut rng = Rng::new(seed);
    let mut lp1 = 0.0f64;
    let mut lp2 = 0.0f64;
    for i in 0..n {
        let t = i as f64 / SR_F;
        let src = rng.next() as f32;
        let h1 = one_pole_lp(src, 5000.0, &mut lp1);
        let hp1 = src - h1;
        let h2 = one_pole_lp(hp1, 5000.0, &mut lp2);
        let hp2 = hp1 - h2;
        let env = (t / 0.001).min(1.0) * (-t / 0.018).exp();
        out[i] = (hp2 as f64 * env * amp) as f32;
    }
    out
}

// --- 9. 140 BPM beat loop (4.0 s periodic kick/hat pulse) ---
fn f09_140_loop() -> Vec<f32> {
    let dur = 4.0f64;
    let mut out = zeros(dur);
    let beat = 60.0 / 140.0;
    let kick = kick_pulse(0.19, 150.0, 48.0, 0.7, 0.055);
    let hat = hat_pulse(0.07, 0.28, 0x140_0001);
    let mut k = 0usize;
    loop {
        let t0 = k as f64 * beat;
        if t0 >= dur - 0.02 {
            break;
        }
        add_at(&mut out, t0, &kick);
        let th = t0 + beat * 0.5;
        if th < dur - 0.02 {
            add_at(&mut out, th, &hat);
        }
        k += 1;
    }
    out
}

// --- 10. 90 BPM chill loop (4.0 s periodic pulse) ---
fn f10_90_loop() -> Vec<f32> {
    let dur = 4.0f64;
    let mut out = zeros(dur);
    let beat = 60.0 / 90.0;
    let pulse = kick_pulse(0.32, 110.0, 52.0, 0.5, 0.085);
    let mut k = 0usize;
    loop {
        let t0 = k as f64 * beat;
        if t0 >= dur - 0.05 {
            break;
        }
        add_at(&mut out, t0, &pulse);
        k += 1;
    }
    out
}

// --- 11. Clean soft keys (D minor chord, smooth decay, high tonalness, low distortion) ---
fn f11_clean_soft_keys() -> Vec<f32> {
    let dur = 1.8f64;
    let n = (dur * SR_F) as usize;
    let notes = [146.83, 220.00, 293.66, 349.23];
    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f64 / SR_F;
        let atk = (t / 0.015).min(1.0);
        let dec = (-t / 0.42).exp();
        let env = atk * dec;
        let mut s = 0.0;
        for &f in &notes {
            s += (TAU * f * t).sin() + 0.07 * (TAU * 2.0 * f * t).sin();
        }
        s /= notes.len() as f64 * 1.1;
        out[i] = (s * env * 0.72) as f32;
    }
    let fade = (0.01 * SR_F) as usize;
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        out[n - 1 - i] *= g;
    }
    out
}

// --- 12. Noisy atmospheric riser / FX: broadband swept noise with slow swell ---
fn f12_noisy_riser() -> Vec<f32> {
    let dur = 3.2f64;
    let n = (dur * SR_F) as usize;
    let mut out = vec![0.0f32; n];
    let mut rng = Rng::new(0x0f12_7777);
    let mut lp_state = 0.0f64;
    for i in 0..n {
        let t = i as f64 / SR_F;
        let x = rng.next() as f32;
        // Sweep cutoff 250 Hz -> 12 kHz.
        let fc: f64 = 250.0 * (12_000.0_f64 / 250.0).powf(t / dur);
        let a = (-TAU * fc / SR_F).exp();
        lp_state = (1.0 - a) * x as f64 + a * lp_state;
        let swept = lp_state as f32;
        // Broadband mix: raw noise + swept component.
        let src = 0.55 * x + 0.45 * swept;
        let swell = (0.5 - 0.5 * (TAU * t / dur).cos()).powf(1.6) as f32;
        out[i] = src * swell * 0.62;
    }
    let fade = (0.02 * SR_F) as usize;
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        out[n - 1 - i] *= g;
    }
    out
}

fn analyze(buf: &[f32], width: Option<f32>) -> AudioAnalysis {
    analyze_audio(buf, SR, width, ms_of(buf.len()))
}

fn build_library() -> Vec<(String, AcousticProfile, Vec<f32>)> {
    let signals: Vec<(&str, Vec<f32>)> = vec![
        ("f01", f01_distorted_808()),
        ("f02", f02_distorted_reese()),
        ("f03", f03_clean_sub()),
        ("f04", f04_punchy_kick()),
        ("f05", f05_snappy_snare()),
        ("f06", f06_crisp_hihat()),
        ("f07", f07_warm_dark_pad()),
        ("f08", f08_bright_c_lead()),
        ("f09", f09_140_loop()),
        ("f10", f10_90_loop()),
        ("f11", f11_clean_soft_keys()),
        ("f12", f12_noisy_riser()),
    ];
    signals
        .into_iter()
        .map(|(id, buf)| {
            let profile = analyze(&buf, Some(0.0));
            (id.to_string(), profile, buf)
        })
        .collect()
}

fn rank_query(lib: &[(String, AcousticProfile, Vec<f32>)], raw: &str) -> Vec<(String, f32)> {
    let q: SemanticAudioQuery = parse_semantic_audio_query(raw);
    assert!(q.has_signal(), "query should parse: {raw}");
    let mut scored: Vec<(String, f32)> = lib
        .iter()
        .filter_map(|(id, p, _buf)| {
            score_audio_semantic(
                &q,
                p,
                &p.semantic_vec,
                &p.tags,
                p.bpm,
                p.musical_key.as_deref(),
            )
            .map(|m| (id.clone(), m.score))
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored
}

fn top_ids(ranked: &[(String, f32)], n: usize) -> Vec<String> {
    ranked.iter().take(n).map(|(id, _)| id.clone()).collect()
}

#[test]
fn blind_audio_semantic_queries() {
    let lib = build_library();

    // Distortion separation contract.
    let get = |id: &str| -> &AcousticProfile {
        &lib.iter().find(|(i, _, _)| i == id).unwrap().1
    };
    assert!(
        get("f01").saturation_index > 0.55,
        "f01 sat {}",
        get("f01").saturation_index
    );
    assert!(get("f02").saturation_index > 0.55);
    assert!(get("f03").saturation_index < 0.20);

    // "distorted bass" -> top 2 exactly {f01, f02}, beating f03 and f06.
    let ranked = rank_query(&lib, "distorted bass");
    let mut top2 = top_ids(&ranked, 2);
    top2.sort();
    assert_eq!(top2, vec!["f01".to_string(), "f02".to_string()], "ranked={ranked:?}");
    let pos = |id: &str| ranked.iter().position(|(i, _)| i == id).unwrap_or(usize::MAX);
    assert!(pos("f01") < pos("f03"));
    assert!(pos("f01") < pos("f06"));
    assert!(pos("f02") < pos("f03"));
    assert!(pos("f02") < pos("f06"));

    // "blown out 808" -> top 2 include f01.
    let ranked = rank_query(&lib, "blown out 808");
    let top2 = top_ids(&ranked, 2);
    assert!(top2.contains(&"f01".to_string()), "ranked={ranked:?}");

    // "reese bass" -> #1 is f02.
    assert_eq!(rank_query(&lib, "reese bass")[0].0, "f02");

    // "clean sub bass" -> #1 is f03.
    assert_eq!(rank_query(&lib, "clean sub bass")[0].0, "f03");
    // "punchy kick" -> #1 is f04.
    assert_eq!(rank_query(&lib, "punchy kick")[0].0, "f04");
    // "snappy snare" -> #1 is f05.
    assert_eq!(rank_query(&lib, "snappy snare")[0].0, "f05");
    // "bright crisp hi hat" -> #1 is f06.
    assert_eq!(rank_query(&lib, "bright crisp hi hat")[0].0, "f06");
    // "warm dark pad" -> #1 is f07.
    assert_eq!(rank_query(&lib, "warm dark pad")[0].0, "f07");
    // "bright major synth" -> #1 is f08.
    assert_eq!(rank_query(&lib, "bright major synth")[0].0, "f08");

    // BPM checks.
    let f09 = get("f09");
    let f09_bpm = f09.bpm.expect("f09 bpm");
    let f09_half = f09.half_time_bpm.expect("f09 half");
    assert!(
        (f09_bpm - 140.0).abs() <= 4.0 || (f09_half - 70.0).abs() <= 4.0,
        "f09 bpm={f09_bpm} half={f09_half}"
    );
    let f10 = get("f10");
    let f10_bpm = f10.bpm.expect("f10 bpm");
    assert!((f10_bpm - 90.0).abs() <= 4.0, "f10 bpm={f10_bpm}");

    // Key checks.
    assert_eq!(get("f07").musical_key.as_deref(), Some("F minor"));
    assert_eq!(get("f08").musical_key.as_deref(), Some("C major"));
}

#[test]
fn parser_semantic_concepts_and_roundtrip() {
    let q = parse_semantic_audio_query("distorted bass");
    assert!(q.descriptors.contains(&"distorted".to_string()));
    assert!(q.descriptors.contains(&"bass".to_string()));
    let q = parse_semantic_audio_query("blown out 808");
    assert!(q.descriptors.contains(&"808".to_string()));
    let q = parse_semantic_audio_query("reese bass");
    assert!(q.descriptors.contains(&"reese".to_string()));
    let q = parse_semantic_audio_query("clean sub bass");
    assert!(q.descriptors.contains(&"clean".to_string()));
    assert!(q.descriptors.contains(&"sub-bass".to_string()));
    let q = parse_semantic_audio_query("warm dark pad");
    assert!(q.descriptors.contains(&"warm".to_string()));
    assert!(q.descriptors.contains(&"dark".to_string()));
    assert!(q.descriptors.contains(&"pad".to_string()));
    let q = parse_semantic_audio_query("around 90 bpm");
    assert_eq!(q.bpm, Some(90.0));
    let q = parse_semantic_audio_query("140 bpm");
    assert_eq!(q.bpm, Some(140.0));
    let q = parse_semantic_audio_query("dark pad in f minor");
    assert_eq!(q.key.as_deref(), Some("F minor"));
    assert_eq!(q.bpm, None);
    let q = parse_semantic_audio_query("c#m bright lead");
    assert_eq!(q.key.as_deref(), Some("C# minor"));
    assert!(q.descriptors.contains(&"bright".to_string()));
    assert!(q.descriptors.contains(&"lead".to_string()));
    let q = parse_semantic_audio_query("c major");
    assert_eq!(q.key.as_deref(), Some("C major"));
    let q = parse_semantic_audio_query("d minor keys");
    assert_eq!(q.key.as_deref(), Some("D minor"));
    assert!(q.descriptors.contains(&"keys".to_string()));
    let q = parse_semantic_audio_query("drum loop");
    assert!(q.descriptors.contains(&"loop".to_string()));
    let q = parse_semantic_audio_query("one shot snare");
    assert!(q.descriptors.contains(&"one-shot".to_string()));
    assert!(q.descriptors.contains(&"snare".to_string()));

    let mut v = [0.0f32; SEMANTIC_DIM];
    for (i, slot) in v.iter_mut().enumerate() {
        *slot = (i as f32 + 1.0) / 10.0;
    }
    let bytes = encode_semantic_bytes(&v);
    assert_eq!(bytes.len(), SEMANTIC_DIM * 4);
    let decoded = decode_semantic_bytes(&bytes);
    assert_eq!(decoded, v);
}

#[test]
fn silence_nan_and_inf_never_panic() {
    for (buf, sr) in [
        (vec![], 44_100u32),
        (vec![0.0f32; 4096], 44_100),
        (vec![f32::NAN; 2048], 44_100),
        (vec![f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1.0], 44_100),
        (vec![0.25f32; 512], 0),
    ] {
        let p = analyze_audio(&buf, sr, Some(0.5), 500);
        assert!(p.semantic_vec.iter().all(|v| v.is_finite()));
        let norm: f32 = p.semantic_vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        if p.is_silent {
            assert!(p.semantic_vec.iter().all(|&v| v == 0.0));
            assert!(p.tags.is_empty());
            assert!(p.bpm.is_none());
            assert!(p.musical_key.is_none());
        } else {
            assert!((norm - 1.0).abs() < 1e-4, "norm={norm}");
        }
        assert!(p.saturation_index.is_finite());
        assert!(p.crest_factor_db.is_finite());
        let q = parse_semantic_audio_query("distorted bass");
        let m = score_audio_semantic(
            &q,
            &p,
            &p.semantic_vec,
            &p.tags,
            p.bpm,
            p.musical_key.as_deref(),
        );
        if p.is_silent {
            assert!(m.is_none());
        }
    }
    let q = parse_semantic_audio_query("hello world");
    let p = analyze_audio(&[0.1f32; 1000], SR, None, 23);
    assert!(score_audio_semantic(&q, &p, &p.semantic_vec, &p.tags, None, None).is_none());
}

#[test]
fn digital_silence_matches_nothing() {
    let buf = zeros(2.0);
    let p = analyze(&buf, Some(0.0));
    assert!(p.is_silent);
    assert!(p.tags.is_empty());
    assert!(p.bpm.is_none());
    assert!(p.musical_key.is_none());
    assert!(p.semantic_vec.iter().all(|&v| v == 0.0));
    for raw in ["distorted bass", "clean", "saturated", "warm dark pad"] {
        let q = parse_semantic_audio_query(raw);
        assert!(q.has_signal(), "query should parse: {raw}");
        let m = score_audio_semantic(
            &q,
            &p,
            &p.semantic_vec,
            &p.tags,
            p.bpm,
            p.musical_key.as_deref(),
        );
        assert!(m.is_none(), "silence matched query: {raw}");
    }
}

#[test]
fn clean_55hz_sine_has_no_false_clipping_or_distortion() {
    let dur = 2.0;
    let n = (dur * SR_F) as usize;
    let buf: Vec<f32> = (0..n)
        .map(|i| (0.8 * (TAU * 55.0 * i as f64 / SR_F).sin()) as f32)
        .collect();
    let p = analyze(&buf, Some(0.0));
    assert!(!p.is_silent);
    assert!(p.clip_ratio < 0.02, "clip_ratio={}", p.clip_ratio);
    assert!(
        p.saturation_index < 0.15,
        "saturation_index={}",
        p.saturation_index
    );
    let q = parse_semantic_audio_query("distorted bass");
    let m = score_audio_semantic(
        &q,
        &p,
        &p.semantic_vec,
        &p.tags,
        p.bpm,
        p.musical_key.as_deref(),
    );
    assert!(m.is_none());
}

#[test]
fn short_treble_blip_has_no_key_or_contradictory_matches() {
    let dur = 0.05f64;
    let n = (dur * SR_F) as usize;
    let buf: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / SR_F;
            let atk = (t / 0.002).min(1.0);
            let rel = ((n - 1 - i) as f64 / n as f64).clamp(0.0, 1.0);
            (0.8 * (TAU * 9000.0 * t).sin() * atk * rel) as f32
        })
        .collect();
    let p = analyze(&buf, Some(0.0));
    assert_eq!(p.musical_key, None);
    for raw in ["punchy kick", "140 bpm trap beat", "soft 90 bpm piano"] {
        let q = parse_semantic_audio_query(raw);
        assert!(q.has_signal(), "query should parse: {raw}");
        let m = score_audio_semantic(
            &q,
            &p,
            &p.semantic_vec,
            &p.tags,
            p.bpm,
            p.musical_key.as_deref(),
        );
        assert!(m.is_none(), "treble blip matched query: {raw}");
    }
}

#[test]
fn negative_query_excludes_distorted_bass() {
    let lib = build_library();
    let q = parse_semantic_audio_query("bass -distorted");
    assert!(q.descriptors.contains(&"bass".to_string()));
    assert!(!q.descriptors.contains(&"distorted".to_string()));
    assert!(q.excluded_descriptors.contains(&"distorted".to_string()));

    let ranked = rank_query(&lib, "bass -distorted");
    assert_eq!(ranked[0].0, "f03", "ranked={ranked:?}");
    assert!(
        ranked.iter().all(|(id, _)| id != "f01" && id != "f02"),
        "excluded distorted files remained: {ranked:?}"
    );
}

#[test]
fn long_leading_silence_still_finds_active_distorted_bass() {
    let mut buf = zeros(40.0);
    let bass = distorted_808_signal(9.0);
    add_at(&mut buf, 31.0, &bass);
    let p = analyze(&buf, Some(0.0));
    assert!(!p.is_silent);
    let q = parse_semantic_audio_query("distorted bass");
    let m = score_audio_semantic(
        &q,
        &p,
        &p.semantic_vec,
        &p.tags,
        p.bpm,
        p.musical_key.as_deref(),
    );
    assert!(m.is_some(), "distorted bass after long silence did not match");
}

#[test]
fn canonicalize_musical_key_spellings() {
    for raw in ["Fm", "F:min", "f minor", "F min"] {
        assert_eq!(
            canonicalize_musical_key(raw),
            Some("F minor".to_string()),
            "{raw}"
        );
    }
    for raw in ["C#m", "Db minor"] {
        assert_eq!(
            canonicalize_musical_key(raw),
            Some("C# minor".to_string()),
            "{raw}"
        );
    }
    for raw in ["Cmaj", "C"] {
        assert_eq!(
            canonicalize_musical_key(raw),
            Some("C major".to_string()),
            "{raw}"
        );
    }
    // Scoring uses the canonical key forms on both sides.
    let lib = build_library();
    let (_, p07, _) = lib.iter().find(|(id, _, _)| id == "f07").unwrap();
    let mut q = parse_semantic_audio_query("warm dark pad");
    q.key = Some("Fm".to_string());
    let m = score_audio_semantic(
        &q,
        p07,
        &p07.semantic_vec,
        &p07.tags,
        p07.bpm,
        Some("F:min"),
    );
    assert!(m.is_some(), "canonical key query should match f07");
    assert!(
        score_audio_semantic(
            &q,
            p07,
            &p07.semantic_vec,
            &p07.tags,
            p07.bpm,
            Some("C# minor"),
        )
        .is_none(),
        "wrong key must be rejected"
    );
}

#[test]
fn musical_numeric_tokens_are_not_literal_ids() {
    for tok in ["808", "909", "303", "140bpm", "128bpm", "90bpm"] {
        assert!(
            !parse_query(tok).is_literal_id,
            "{tok} should be a musical concept, not an ID"
        );
    }
    for id in ["kick_017", "Hat_crisp_02_copy.wav", "DSC_0042"] {
        assert!(parse_query(id).is_literal_id, "{id} should stay a literal ID");
    }
}
