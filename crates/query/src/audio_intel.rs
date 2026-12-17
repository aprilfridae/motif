//! Pure-Rust acoustic intelligence: physical measurements, BPM/key estimation,
//! calibrated acoustic tags, and a 32-d normalized semantic vector.
//!
//! Everything here works from raw mono PCM only. No filenames, IDs, or tags
//! from the catalog are ever consulted.

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

/// Dimensionality of the packed semantic audio vector.
pub const SEMANTIC_DIM: usize = 32;

const FFT_SIZE: usize = 4096;
const MAX_ANALYSIS_SECONDS: f64 = 30.0;
const MAX_SPECTRAL_FRAMES: usize = 32;
const TAG_THRESHOLD: f32 = 0.35;

/// Physically measured acoustic profile for one audio segment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcousticProfile {
    /// True when the analyzed buffer was empty, invalid, or silent.
    #[serde(default)]
    pub is_silent: bool,

    // --- 7 band energy fractions (sum ~= 1.0) ---
    /// 20..60 Hz
    pub sub_bass: f32,
    /// 60..200 Hz
    pub bass: f32,
    /// 200..600 Hz
    pub low_mid: f32,
    /// 600..2000 Hz
    pub mid: f32,
    /// 2000..6000 Hz
    pub high_mid: f32,
    /// 6000..12000 Hz
    pub presence: f32,
    /// 12000..20000 Hz
    pub air: f32,

    // --- Distortion / saturation / clipping ---
    pub crest_factor_db: f32,
    pub clip_ratio: f32,
    pub saturation_index: f32,
    pub spectral_roughness: f32,

    // --- Envelope & dynamics ---
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub transient_sharpness: f32,
    pub loudness_lufs: f32,
    pub dynamic_range_db: f32,
    pub duration_class: String,

    // --- Spectral ---
    pub spectral_centroid_hz: f32,
    pub spectral_rolloff_hz: f32,
    pub spectral_flatness: f32,
    pub zero_crossing_rate: f32,
    pub tonalness: f32,
    pub rhythm_strength: f32,
    pub vocal_presence: f32,
    pub stereo_width: f32,

    // --- Rhythm ---
    pub bpm: Option<f64>,
    pub bpm_confidence: f32,
    pub half_time_bpm: Option<f64>,
    pub double_time_bpm: Option<f64>,

    // --- Musical key ---
    pub musical_key: Option<String>,
    pub root_note: Option<String>,
    pub mode: Option<String>,
    pub key_confidence: f32,

    // --- Decoded tags + packed semantic vector ---
    pub tags: Vec<AcousticTag>,
    pub semantic_vec: [f32; SEMANTIC_DIM],
}

/// Public analysis result alias.
pub type AudioAnalysis = AcousticProfile;

/// One calibrated acoustic tag derived from physical measurements.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AcousticTag {
    pub label: String,
    pub score: f32,
    pub category: String,
}

fn fft_plan() -> &'static Arc<dyn Fft<f32>> {
    static PLAN: OnceLock<Arc<dyn Fft<f32>>> = OnceLock::new();
    PLAN.get_or_init(|| FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE))
}

fn hann_window() -> &'static [f32] {
    static HANN: OnceLock<Vec<f32>> = OnceLock::new();
    HANN.get_or_init(|| {
        let mut h = vec![0.0f32; FFT_SIZE];
        let denom = (FFT_SIZE - 1) as f32;
        for (j, slot) in h.iter_mut().enumerate() {
            *slot = 0.5 - 0.5 * (std::f32::consts::TAU * j as f32 / denom).cos();
        }
        h
    })
}

thread_local! {
    static INTEL_FFT_WORK: RefCell<(Vec<Complex32>, Vec<Complex32>)> =
        const { RefCell::new((Vec::new(), Vec::new())) };
}

struct SpectralTable {
    bin_hz: f32,
    bin_freqs: Vec<f64>,
    active_lo: usize,
    active_hi_excl: usize,
    band_ranges: [(usize, usize); 7],
    low_lo: usize,
    low_hi_excl: usize,
    pitched_lo: usize,
    pitched_hi_excl: usize,
    chroma_pc: Vec<u8>,
    onset_band_bins: [(usize, usize); 5],
}

impl SpectralTable {
    fn build(sr: u32) -> Self {
        let half = FFT_SIZE / 2;
        let bin_hz = sr as f32 / FFT_SIZE as f32;
        let bin_hz_f64 = bin_hz as f64;
        let nyq = sr as f32 / 2.0;
        let nyq_f64 = nyq as f64;
        let bin_freqs: Vec<f64> = (0..=half).map(|k| k as f64 * bin_hz_f64).collect();
        let range_hi = half.min(((20000.0 / bin_hz_f64).ceil() as usize).max(1));

        let mut active_lo = usize::MAX;
        let mut active_hi_excl = 0usize;
        for (k, &f) in bin_freqs[..=range_hi].iter().enumerate() {
            if f >= 20.0 && f <= nyq_f64 {
                if active_lo == usize::MAX {
                    active_lo = k;
                }
                active_hi_excl = k + 1;
            }
        }
        if active_lo == usize::MAX {
            active_lo = 0;
        }

        const BAND_BOUNDS: [(f64, f64); 7] = [
            (20.0, 60.0),
            (60.0, 200.0),
            (200.0, 600.0),
            (600.0, 2000.0),
            (2000.0, 6000.0),
            (6000.0, 12000.0),
            (12000.0, 20000.0),
        ];
        let mut band_ranges = [(usize::MAX, 0usize); 7];
        for (k, &f) in bin_freqs[active_lo..active_hi_excl].iter().enumerate() {
            let bin = active_lo + k;
            for (bi, &(lo, hi)) in BAND_BOUNDS.iter().enumerate() {
                if f >= lo && f < hi {
                    if band_ranges[bi].0 == usize::MAX {
                        band_ranges[bi].0 = bin;
                    }
                    band_ranges[bi].1 = bin + 1;
                    break;
                }
            }
        }
        for r in &mut band_ranges {
            if r.0 == usize::MAX {
                *r = (0, 0);
            }
        }

        let low_bin_hi = ((350.0 / bin_hz_f64).floor() as usize).min(half);
        let mut low_lo = usize::MAX;
        let mut low_hi_excl = 0usize;
        for k in 1..=low_bin_hi {
            let f = bin_freqs[k];
            if (20.0..=350.0).contains(&f) {
                if low_lo == usize::MAX {
                    low_lo = k;
                }
                low_hi_excl = k + 1;
            }
        }
        if low_lo == usize::MAX {
            low_lo = 0;
        }

        let mut pitched_lo = usize::MAX;
        let mut pitched_hi_excl = 0usize;
        let mut chroma_pc = Vec::new();
        for (k, &f) in bin_freqs.iter().enumerate().skip(1) {
            if (55.0..=4200.0).contains(&f) {
                if pitched_lo == usize::MAX {
                    pitched_lo = k;
                }
                pitched_hi_excl = k + 1;
                let midi = 69.0 + 12.0 * (f / 440.0).log2();
                let pc = ((midi.round() as i32 % 12) + 12) % 12;
                chroma_pc.push(pc as u8);
            }
        }
        if pitched_lo == usize::MAX {
            pitched_lo = 0;
        }

        const ONSET_BAND_EDGES: [(f32, f32); 5] = [
            (20.0, 150.0),
            (150.0, 500.0),
            (500.0, 2000.0),
            (2000.0, 6000.0),
            (6000.0, 22000.0),
        ];
        let mut onset_band_bins = [(1usize, 1usize); 5];
        for (i, &(lo, hi)) in ONSET_BAND_EDGES.iter().enumerate() {
            let k0 = ((lo / bin_hz).ceil() as usize).max(1);
            let k1 = ((hi / bin_hz).floor() as usize).min(half);
            onset_band_bins[i] = if k1 >= k0 { (k0, k1) } else { (1, 1) };
        }

        Self {
            bin_hz,
            bin_freqs,
            active_lo,
            active_hi_excl,
            band_ranges,
            low_lo,
            low_hi_excl,
            pitched_lo,
            pitched_hi_excl,
            chroma_pc,
            onset_band_bins,
        }
    }
}

enum TableRef {
    Static(&'static SpectralTable),
    Owned(SpectralTable),
}

impl Deref for TableRef {
    type Target = SpectralTable;
    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            TableRef::Static(t) => t,
            TableRef::Owned(t) => t,
        }
    }
}

fn spectral_table(sr: u32) -> TableRef {
    static SR_44100: OnceLock<SpectralTable> = OnceLock::new();
    static SR_48000: OnceLock<SpectralTable> = OnceLock::new();
    static SR_22050: OnceLock<SpectralTable> = OnceLock::new();
    match sr {
        44_100 => TableRef::Static(SR_44100.get_or_init(|| SpectralTable::build(44_100))),
        48_000 => TableRef::Static(SR_48000.get_or_init(|| SpectralTable::build(48_000))),
        22_050 => TableRef::Static(SR_22050.get_or_init(|| SpectralTable::build(22_050))),
        _ => TableRef::Owned(SpectralTable::build(sr)),
    }
}

struct KeyTemplate {
    root: usize,
    minor: bool,
    centered: [f64; 12],
    inv_sqrt_var: f64,
}

fn key_templates() -> &'static [KeyTemplate] {
    static TEMPLATES: OnceLock<Vec<KeyTemplate>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        const MAJOR: [f64; 12] = [
            6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
        ];
        const MINOR: [f64; 12] = [
            6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
        ];
        let mut out = Vec::with_capacity(24);
        for root in 0..12 {
            for (minor, profile) in [(false, &MAJOR), (true, &MINOR)] {
                let mut expected = [0.0f64; 12];
                for pc in 0..12 {
                    expected[pc] = profile[(pc + 12 - root) % 12];
                }
                let mb = expected.iter().sum::<f64>() / 12.0;
                let mut centered = [0.0f64; 12];
                let mut vb = 0.0f64;
                for i in 0..12 {
                    let db = expected[i] - mb;
                    centered[i] = db;
                    vb += db * db;
                }
                let inv_sqrt_var = if vb <= 1e-18 { 0.0 } else { 1.0 / vb.sqrt() };
                out.push(KeyTemplate {
                    root,
                    minor,
                    centered,
                    inv_sqrt_var,
                });
            }
        }
        out
    })
}

fn bpm_priors() -> &'static [(f64, f64)] {
    static PRIORS: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    PRIORS.get_or_init(|| {
        let mut out = Vec::with_capacity(261);
        let mut bpm = 60.0f64;
        while bpm <= 190.0001 {
            let prior = (-0.5 * ((bpm - 118.0) / 55.0).powi(2)).exp();
            out.push((bpm, prior));
            bpm += 0.5;
        }
        out
    })
}

fn duration_class_for(duration_ms: u64) -> String {
    if duration_ms < 2200 {
        "one-shot".to_string()
    } else if duration_ms < 25_000 {
        "loop".to_string()
    } else {
        "track".to_string()
    }
}

fn fallback_semantic_vec() -> [f32; SEMANTIC_DIM] {
    let mut v = [0.0f32; SEMANTIC_DIM];
    // Uniform unit vector keeps the normalization contract for silence.
    let c = 1.0 / (SEMANTIC_DIM as f32).sqrt();
    for x in &mut v {
        *x = c;
    }
    v
}

fn normalize_semantic_vec_in_place(v: &mut [f32; SEMANTIC_DIM]) {
    let mut sum = 0.0f32;
    for x in v.iter_mut() {
        if !x.is_finite() {
            *x = 0.0;
        }
        *x = x.clamp(-4.0, 4.0);
        sum += *x * *x;
    }
    let norm = sum.sqrt();
    if norm > 1e-8 && norm.is_finite() {
        let inv = 1.0 / norm;
        for x in v.iter_mut() {
            *x *= inv;
        }
    } else {
        *v = fallback_semantic_vec();
    }
}

/// L2-normalizes a semantic vector, replacing non-finite values safely.
pub fn normalize_semantic_vec(v: &mut [f32; SEMANTIC_DIM]) {
    normalize_semantic_vec_in_place(v);
}

/// Packs a 32-d semantic vector into 128 little-endian bytes.
pub fn encode_semantic_bytes(v: &[f32; SEMANTIC_DIM]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SEMANTIC_DIM * 4);
    for x in v {
        let val = if x.is_finite() { *x } else { 0.0 };
        out.extend_from_slice(&val.to_le_bytes());
    }
    out
}

/// Unpacks 128 little-endian bytes into a 32-d semantic vector.
pub fn decode_semantic_bytes(bytes: &[u8]) -> [f32; SEMANTIC_DIM] {
    let mut out = [0.0f32; SEMANTIC_DIM];
    for (i, slot) in out.iter_mut().enumerate() {
        let off = i * 4;
        if off + 4 <= bytes.len() {
            let arr = [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]];
            let val = f32::from_le_bytes(arr);
            *slot = if val.is_finite() { val } else { 0.0 };
        }
    }
    out
}

fn silent_profile(duration_ms: u64, stereo_width: Option<f32>) -> AudioAnalysis {
    AcousticProfile {
        is_silent: true,
        sub_bass: 0.0,
        bass: 0.0,
        low_mid: 0.0,
        mid: 0.0,
        high_mid: 0.0,
        presence: 0.0,
        air: 0.0,
        crest_factor_db: 0.0,
        clip_ratio: 0.0,
        saturation_index: 0.0,
        spectral_roughness: 0.0,
        attack_ms: 0.0,
        decay_ms: 0.0,
        transient_sharpness: 0.0,
        loudness_lufs: -96.0,
        dynamic_range_db: 0.0,
        duration_class: duration_class_for(duration_ms),
        spectral_centroid_hz: 0.0,
        spectral_rolloff_hz: 0.0,
        spectral_flatness: 0.0,
        zero_crossing_rate: 0.0,
        tonalness: 0.0,
        rhythm_strength: 0.0,
        vocal_presence: 0.0,
        stereo_width: stereo_width.unwrap_or(0.0).clamp(0.0, 1.0),
        bpm: None,
        bpm_confidence: 0.0,
        half_time_bpm: None,
        double_time_bpm: None,
        musical_key: None,
        root_note: None,
        mode: None,
        key_confidence: 0.0,
        tags: Vec::new(),
        semantic_vec: [0.0; SEMANTIC_DIM],
    }
}

/// Scans the entire recording in 0.5 s blocks, discards silent regions, and
/// returns up to `budget_samples` of active audio drawn from distributed
/// windows across the full track.
fn select_active_audio(samples: &[f32], sr: u32, budget_samples: usize) -> Vec<f32> {
    if samples.is_empty() || budget_samples == 0 {
        return Vec::new();
    }
    let block = ((sr as usize) / 2).max(1);
    let n_blocks = (samples.len() + block - 1) / block;
    let mut block_peak = vec![0.0f32; n_blocks];
    let mut global_peak = 0.0f32;
    for (bi, bp) in block_peak.iter_mut().enumerate() {
        let start = bi * block;
        let end = (start + block).min(samples.len());
        let mut p = 0.0f32;
        for &v in &samples[start..end] {
            let a = v.abs();
            if a > p {
                p = a;
            }
        }
        *bp = p;
        if p > global_peak {
            global_peak = p;
        }
    }
    if !global_peak.is_finite() || global_peak <= 1e-9 {
        return Vec::new();
    }
    let threshold = (global_peak * 1e-3).max(1e-6);
    let mut intervals: Vec<(usize, usize)> = Vec::new();
    let mut bi = 0usize;
    while bi < n_blocks {
        if block_peak[bi] >= threshold {
            let start = bi * block;
            let mut bj = bi + 1;
            while bj < n_blocks && block_peak[bj] >= threshold {
                bj += 1;
            }
            let end = (bj * block).min(samples.len());
            intervals.push((start, end));
            bi = bj;
        } else {
            bi += 1;
        }
    }
    let total_active: usize = intervals.iter().map(|&(a, b)| b - a).sum();
    if total_active == 0 {
        return Vec::new();
    }
    if total_active <= budget_samples {
        let mut out = Vec::with_capacity(total_active);
        for (a, b) in intervals {
            out.extend_from_slice(&samples[a..b]);
        }
        return out;
    }

    let mut out = Vec::with_capacity(budget_samples);
    let mut remaining_budget = budget_samples;
    let n_intervals = intervals.len();
    for (idx, &(a, b)) in intervals.iter().enumerate() {
        let len = b - a;
        let alloc = if idx + 1 == n_intervals {
            remaining_budget.min(len)
        } else {
            (((budget_samples as u128) * (len as u128)) / (total_active as u128)) as usize
        };
        let alloc = alloc.min(len).min(remaining_budget);
        if alloc == 0 {
            continue;
        }
        if alloc >= len {
            out.extend_from_slice(&samples[a..b]);
        } else {
            // Distribute up to 2 s windows evenly through this active region.
            let target_window = ((sr as usize) * 2).max(1).min(alloc);
            let chunks = ((alloc + target_window - 1) / target_window).max(1);
            let chunk_len = (alloc / chunks).max(1);
            let span = len.saturating_sub(chunk_len);
            for c in 0..chunks {
                let pos = if chunks == 1 {
                    0
                } else {
                    (span as f64 * c as f64 / (chunks - 1) as f64).round() as usize
                };
                let start = a + pos;
                let end = (start + chunk_len).min(b);
                out.extend_from_slice(&samples[start..end]);
            }
        }
        remaining_budget = remaining_budget.saturating_sub(alloc);
    }
    out
}

/// Picks the single highest-energy contiguous `budget_samples` slice from a long
/// recording so rhythm/BPM autocorrelation never crosses artificial splice boundaries.
fn select_contiguous_rhythm_window<'a>(samples: &'a [f32], sr: u32, budget_samples: usize) -> &'a [f32] {
    if samples.len() <= budget_samples || budget_samples == 0 {
        return samples;
    }
    let block = (sr as usize).max(1); // 1 s stride
    let n_blocks = (samples.len() + block - 1) / block;
    let win_blocks = (budget_samples / block).max(1).min(n_blocks);
    let mut energies = vec![0.0f64; n_blocks];
    for (bi, slot) in energies.iter_mut().enumerate() {
        let s = bi * block;
        let e = (s + block).min(samples.len());
        let mut acc = 0.0f64;
        for &v in &samples[s..e] {
            acc += (v as f64) * (v as f64);
        }
        *slot = acc / (e - s).max(1) as f64;
    }
    let mut best_start = 0usize;
    let mut cur: f64 = energies[..win_blocks].iter().sum();
    let mut best = cur;
    for bi in win_blocks..n_blocks {
        cur += energies[bi] - energies[bi - win_blocks];
        if cur > best {
            best = cur;
            best_start = bi + 1 - win_blocks;
        }
    }
    let start = (best_start * block).min(samples.len().saturating_sub(budget_samples));
    let end = (start + budget_samples).min(samples.len());
    &samples[start..end]
}

/// Analyzes mono PCM audio into a rich physical/fmusical profile.
///
/// `stereo_width` is an optional pre-measured width in `[0, 1]`; `duration_ms`
/// is the segment duration used for duration classification.
pub fn analyze_audio(
    mono: &[f32],
    sample_rate: u32,
    stereo_width: Option<f32>,
    duration_ms: u64,
) -> AudioAnalysis {
    let sr = sample_rate;
    let dur_ms = if duration_ms > 0 {
        duration_ms
    } else if sample_rate > 0 {
        ((mono.len() as u64) * 1000) / (sample_rate as u64)
    } else {
        0
    };
    if mono.is_empty() || sample_rate == 0 {
        return silent_profile(dur_ms, stereo_width);
    }

    // Sanitize non-finite samples and remove DC offset in fused passes.
    let mut x = Vec::with_capacity(mono.len());
    let mut raw_peak = 0.0f32;
    let mut sum = 0.0f64;
    for &s in mono {
        let v = if s.is_finite() { s } else { 0.0 };
        let a = v.abs();
        if a > raw_peak {
            raw_peak = a;
        }
        sum += v as f64;
        x.push(v);
    }
    if !raw_peak.is_finite() || raw_peak < 1e-5 {
        return silent_profile(dur_ms, stereo_width);
    }
    let mean = sum / x.len() as f64;
    let global_peak = if mean.is_finite() && mean.abs() < 2.0 {
        let m = mean as f32;
        let mut gp = 0.0f32;
        for v in &mut x {
            *v -= m;
            let a = v.abs();
            if a > gp {
                gp = a;
            }
        }
        gp
    } else {
        raw_peak
    };
    if !global_peak.is_finite() || global_peak < 1e-5 {
        return silent_profile(dur_ms, stereo_width);
    }

    // Long recordings: scan the full track in coarse blocks and assemble up to
    // 30 s of active, distributed audio for spectral/timbre stats, while keeping
    // the single loudest contiguous 30 s region intact for phase-accurate BPM!
    let max_focus = ((sr as f64 * MAX_ANALYSIS_SECONDS) as usize).max(1);
    let rhythm_slice_owned: Option<Vec<f32>> = if x.len() > max_focus {
        Some(select_contiguous_rhythm_window(&x, sr, max_focus).to_vec())
    } else {
        None
    };
    let (focus, peak): (Vec<f32>, f32) = if x.len() > max_focus {
        let selected = select_active_audio(&x, sr, max_focus);
        let f = if selected.is_empty() {
            x[..max_focus].to_vec()
        } else {
            selected
        };
        let p = f.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
        (f, p)
    } else {
        (x, global_peak)
    };
    let n = focus.len();
    if n == 0 || !peak.is_finite() || peak < 1e-5 {
        return silent_profile(dur_ms, stereo_width);
    }

    // --- Fused time-domain metrics: RMS, ZCR, and clipping/plateau scan ---
    let active_gate = 0.05 * peak;
    let steep_gate = 0.96 * peak;
    let slope_eps = 0.002 * peak;
    let curvature_eps = 1e-5 * peak;
    let mut sumsq = 0.0f64;
    let mut zc = 0u64;
    let mut active = 0u64;
    let mut flat_top = 0u64;
    let mut run = 0u64;
    {
        let v0 = focus[0];
        sumsq += (v0 as f64) * (v0 as f64);
        if v0.abs() >= active_gate {
            active += 1;
        }
        let mut prev_pos = v0 >= 0.0;
        let mut prev = v0;
        if n >= 2 {
            let last = n - 1;
            for i in 1..last {
                let v = focus[i];
                let vd = v as f64;
                sumsq += vd * vd;
                let pos = v >= 0.0;
                if pos != prev_pos {
                    zc += 1;
                }
                prev_pos = pos;
                let va = v.abs();
                if va >= active_gate {
                    active += 1;
                    if va >= steep_gate
                        && prev.abs() >= steep_gate
                        && (v - prev).abs() < slope_eps
                        && (focus[i + 1] - 2.0 * v + prev).abs() < curvature_eps
                    {
                        run += 1;
                    } else if run != 0 {
                        if run >= 3 {
                            flat_top += run;
                        }
                        run = 0;
                    }
                } else if run != 0 {
                    if run >= 3 {
                        flat_top += run;
                    }
                    run = 0;
                }
                prev = v;
            }
            if run >= 3 {
                flat_top += run;
            }
            let vn = focus[last];
            let vnd = vn as f64;
            sumsq += vnd * vnd;
            let pos = vn >= 0.0;
            if pos != prev_pos {
                zc += 1;
            }
            if vn.abs() >= active_gate {
                active += 1;
            }
        }
    }
    let rms = (sumsq / n as f64).sqrt();
    let crest_factor_db = if rms > 1e-12 {
        (20.0 * (peak as f64 / rms).log10()).clamp(0.0, 60.0) as f32
    } else {
        0.0
    };
    let loudness_lufs = if rms > 1e-9 {
        (-0.691 + 10.0 * (rms * rms).log10()).clamp(-96.0, 6.0) as f32
    } else {
        -96.0
    };
    let zero_crossing_rate = zc as f32 / n.saturating_sub(1).max(1) as f32;
    let clip_ratio = if active > 0 {
        (flat_top as f32 / active as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // --- 1 ms RMS envelope: attack / decay / dynamics / sustain ---
    let env_hop = ((sr as usize) / 1000).max(1);
    let env_len = (n + env_hop - 1) / env_hop;
    let mut env = Vec::with_capacity(env_len);
    for chunk in focus.chunks(env_hop) {
        let mut acc = 0.0f32;
        for &v in chunk {
            acc += v * v;
        }
        env.push((acc / chunk.len() as f32).sqrt());
    }
    // Light 3-point smoothing for stable onset/decay timing.
    let mut env_s = Vec::with_capacity(env.len());
    if env.len() >= 3 {
        let last = env.len() - 1;
        env_s.push((env[0] + env[0] + env[1]) / 3.0);
        for i in 1..last {
            env_s.push((env[i - 1] + env[i] + env[i + 1]) / 3.0);
        }
        env_s.push((env[last - 1] + env[last] + env[last]) / 3.0);
    } else {
        env_s.extend_from_slice(&env);
    }
    let mut max_env = 0.0f32;
    let mut peak_env_idx = 0usize;
    for (i, &v) in env_s.iter().enumerate() {
        if v > max_env {
            max_env = v;
            peak_env_idx = i;
        } else if v == max_env && max_env == 0.0 {
            peak_env_idx = i;
        }
    }
    let ms_per_env_frame = env_hop as f32 * 1000.0 / sr as f32;
    let mut onset_idx = 0usize;
    if max_env > 0.0 {
        if let Some(i) = env_s.iter().position(|&v| v >= 0.05 * max_env) {
            onset_idx = i;
        }
    }
    let mut attack_ms = 0.0f32;
    if max_env > 0.0 {
        if let Some(i) = env_s[onset_idx..]
            .iter()
            .position(|&v| v >= 0.9 * max_env)
        {
            attack_ms = (i as f32 * ms_per_env_frame).max(0.0);
        }
    }
    let mut decay_ms = 0.0f32;
    if max_env > 0.0 && peak_env_idx + 1 < env_s.len() {
        if let Some(off) = env_s[peak_env_idx + 1..]
            .iter()
            .position(|&v| v <= 0.1 * max_env)
        {
            decay_ms = ((off + 1) as f32 * ms_per_env_frame).max(0.0);
        }
    }
    let mut sustain_ratio = 0.0f32;
    if max_env > 0.0 && onset_idx < env_s.len() {
        let window = &env_s[onset_idx..];
        let thresh = 0.25 * max_env;
        let above = window.iter().filter(|&&v| v >= thresh).count();
        sustain_ratio = above as f32 / window.len().max(1) as f32;
    }
    // Dynamic range from envelope percentiles (dB relative to peak envelope).
    // Since log10 is monotonic, select percentiles on raw amplitudes and take log10 twice.
    let dynamic_range_db = if max_env > 0.0 {
        let floor = 0.01 * max_env;
        let mut pos_env: Vec<f32> = env_s.iter().copied().filter(|&v| v > floor).collect();
        if pos_env.len() >= 2 {
            let idx10 = ((pos_env.len() as f32 - 1.0) * 0.10).round() as usize;
            let idx95 = ((pos_env.len() as f32 - 1.0) * 0.95).round() as usize;
            let (_, v95, _) = pos_env.select_nth_unstable_by(idx95, |a, b| a.total_cmp(b));
            let v95 = *v95;
            let v10 = if idx10 == idx95 {
                v95
            } else {
                let (_, v10, _) = pos_env[..idx95].select_nth_unstable_by(idx10, |a, b| a.total_cmp(b));
                *v10
            };
            let p10 = 20.0 * (v10 / max_env).log10();
            let p95 = 20.0 * (v95 / max_env).log10();
            (p95 - p10).clamp(0.0, 60.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    // --- Spectral frames (Hann, 4096-pt FFT with paired real transforms & scratch reuse) ---
    let fft = fft_plan();
    let table = spectral_table(sr);
    let hann = hann_window();
    let nyq = sr as f32 / 2.0;
    let max_frame_start = n.saturating_sub(FFT_SIZE);
    let frame_count = if n <= FFT_SIZE || max_frame_start == 0 {
        1
    } else {
        (((max_frame_start as f64) / ((FFT_SIZE / 2) as f64)).floor() as usize + 1)
            .clamp(1, MAX_SPECTRAL_FRAMES)
    };
    let inv_peak = 1.0 / peak;
    let half = FFT_SIZE / 2;
    let mut avg_power = [0.0f64; FFT_SIZE / 2 + 1];
    let scratch_len = fft.get_inplace_scratch_len();
    INTEL_FFT_WORK.with(|cell| {
        let mut work = cell.borrow_mut();
        let (buf, scratch) = &mut *work;
        if buf.len() != FFT_SIZE {
            buf.resize(FFT_SIZE, Complex32::new(0.0, 0.0));
        }
        if scratch.len() < scratch_len {
            scratch.resize(scratch_len, Complex32::new(0.0, 0.0));
        }
        let frame_start = |fi: usize| -> usize {
            if frame_count == 1 {
                0
            } else {
                ((max_frame_start as f64) * fi as f64 / (frame_count - 1) as f64).round() as usize
            }
        };
        let mut fi = 0usize;
        while fi + 1 < frame_count {
            let s0 = frame_start(fi);
            let s1 = frame_start(fi + 1);
            if s0 + FFT_SIZE <= n && s1 + FFT_SIZE <= n {
                let sl0 = &focus[s0..s0 + FFT_SIZE];
                let sl1 = &focus[s1..s1 + FFT_SIZE];
                for j in 0..FFT_SIZE {
                    let w = inv_peak * hann[j];
                    buf[j] = Complex32::new(sl0[j] * w, sl1[j] * w);
                }
            } else {
                for j in 0..FFT_SIZE {
                    let w = inv_peak * hann[j];
                    let v0 = if s0 + j < n { focus[s0 + j] * w } else { 0.0 };
                    let v1 = if s1 + j < n { focus[s1 + j] * w } else { 0.0 };
                    buf[j] = Complex32::new(v0, v1);
                }
            }
            fft.process_with_scratch(buf, scratch);
            avg_power[0] += buf[0].norm_sqr() as f64;
            avg_power[half] += buf[half].norm_sqr() as f64;
            for k in 1..half {
                avg_power[k] += 0.5 * (buf[k].norm_sqr() as f64 + buf[FFT_SIZE - k].norm_sqr() as f64);
            }
            fi += 2;
        }
        if fi < frame_count {
            let s0 = frame_start(fi);
            if s0 + FFT_SIZE <= n {
                let sl0 = &focus[s0..s0 + FFT_SIZE];
                for j in 0..FFT_SIZE {
                    buf[j] = Complex32::new(sl0[j] * inv_peak * hann[j], 0.0);
                }
            } else {
                for j in 0..FFT_SIZE {
                    let v = if s0 + j < n {
                        focus[s0 + j] * inv_peak * hann[j]
                    } else {
                        0.0
                    };
                    buf[j] = Complex32::new(v, 0.0);
                }
            }
            fft.process_with_scratch(buf, scratch);
            for (k, slot) in avg_power.iter_mut().enumerate() {
                *slot += buf[k].norm_sqr() as f64;
            }
        }
    });
    let inv_frames = 1.0 / frame_count as f64;
    for p in &mut avg_power {
        *p *= inv_frames;
    }

    // Fused active-band pass: total_power, weighted_freq, max_power.
    let active_lo = table.active_lo;
    let active_hi_excl = table.active_hi_excl;
    let mut total_power = 0.0f64;
    let mut weighted_freq = 0.0f64;
    let mut max_power = 0.0f64;
    for k in active_lo..active_hi_excl {
        let p = avg_power[k];
        total_power += p;
        weighted_freq += table.bin_freqs[k] * p;
        if p > max_power {
            max_power = p;
        }
    }
    if !(total_power > 1e-20) || !total_power.is_finite() {
        return silent_profile(dur_ms, stereo_width);
    }

    // 7 band energy fractions via precomputed contiguous bin ranges (zero inner branches).
    let mut band_power = [0.0f64; 7];
    for (bi, &(lo, hi)) in table.band_ranges.iter().enumerate() {
        let mut s = 0.0f64;
        for &p in &avg_power[lo..hi] {
            s += p;
        }
        band_power[bi] = s;
    }
    let band_total: f64 = band_power.iter().sum();
    let mut bands = [0.0f32; 7];
    if band_total > 1e-20 {
        for (b, p) in bands.iter_mut().zip(band_power.iter()) {
            *b = (*p / band_total).clamp(0.0, 1.0) as f32;
        }
    }
    let sub_bass = bands[0];
    let bass = bands[1];
    let low_mid = bands[2];
    let mid = bands[3];
    let high_mid = bands[4];
    let presence = bands[5];
    let air = bands[6];

    // Centroid & rolloff.
    let spectral_centroid_hz = (weighted_freq / total_power) as f32;
    let rolloff_target = 0.85 * total_power;
    let mut cumulative = 0.0f64;
    let mut rolloff_hz = 0.0f64;
    for k in active_lo..active_hi_excl {
        cumulative += avg_power[k];
        if cumulative >= rolloff_target {
            rolloff_hz = table.bin_freqs[k];
            break;
        }
    }
    let spectral_rolloff_hz = rolloff_hz as f32;

    // Spectral flatness over the occupied band (20 Hz .. max(500, 1.5*rolloff)).
    let flat_hi_hz = (rolloff_hz.max(333.0) * 1.5).clamp(500.0, nyq.max(500.0) as f64);
    let mut flat_hi_excl = active_lo;
    while flat_hi_excl < active_hi_excl && table.bin_freqs[flat_hi_excl] <= flat_hi_hz {
        flat_hi_excl += 1;
    }
    let flat_slice = &avg_power[active_lo..flat_hi_excl];
    let n_flat = flat_slice.len().max(1);
    let flat_mean = flat_slice.iter().sum::<f64>() / n_flat as f64;
    let eps = (flat_mean * 1e-9).max(1e-30);
    let mut ln_sum = 0.0f64;
    for &p in flat_slice {
        ln_sum += (p + eps).ln();
    }
    let geo_mean = (ln_sum / n_flat as f64).exp();
    let spectral_flatness = if flat_mean > 0.0 {
        (geo_mean / flat_mean).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let peak_share = (max_power / total_power).clamp(0.0, 1.0);
    let tonalness = (((1.0 - spectral_flatness as f64)
        * (0.5 + 0.5 * (peak_share * 10.0).clamp(0.0, 1.0)))
    .clamp(0.0, 1.0)) as f32;

    // --- Saturation / distortion metrics ---
    let low_total = (sub_bass + bass).clamp(0.0, 1.2);
    // Dominant low peak in 20..350 Hz + higher-harmonic fraction.
    let mut low_power = 0.0f64;
    let mut low_peak = 0.0f64;
    let mut low_peak_bin = 1usize;
    for k in table.low_lo..table.low_hi_excl {
        let p = avg_power[k];
        low_power += p;
        if p > low_peak {
            low_peak = p;
            low_peak_bin = k;
        }
    }
    let low_share = low_power / total_power;
    let f0 = table.bin_freqs[low_peak_bin] as f32;
    let harmonic_term = if low_share > 0.20 && f0 > 20.0 && low_total > 0.25 {
        let f_lo = (f0 as f64 * 0.50).max(20.0);
        let f_hi = f0 as f64 * 1.50;
        let k_lo = ((f_lo / table.bin_hz as f64).ceil() as usize).max(active_lo);
        let k_hi = (((f_hi / table.bin_hz as f64).floor() as usize) + 1).min(active_hi_excl);
        let mut fund_power = 0.0f64;
        if k_lo < k_hi {
            for &p in &avg_power[k_lo..k_hi] {
                fund_power += p;
            }
        }
        let harm_ratio = ((total_power - fund_power) / total_power).clamp(0.0, 1.0);
        let base_harm = ((harm_ratio - 0.03) / 0.16).clamp(0.0, 1.0);
        let low_factor = (((low_total - 0.25) / 0.35) as f64).clamp(0.0, 1.0);
        (base_harm * low_factor) as f32
    } else {
        0.0
    };
    let crest_term = ((2.6 - crest_factor_db) / 1.8).clamp(0.0, 1.0);
    let clip_term = (clip_ratio * 3.0).clamp(0.0, 1.0);
    let spectral_roughness = (0.55 * spectral_flatness.sqrt()
        + 0.30 * (1.0 - tonalness)
        + 0.25 * harmonic_term)
        .clamp(0.0, 1.0);
    let rough_term = (spectral_roughness * 1.4).clamp(0.0, 1.0);
    // Upper-harmonic saturation only reads as distortion on non-transient
    // material; percussive sweeps have high crest factors and are excluded.
    let harmonic_gate = 1.0 - ((crest_factor_db - 6.0) / 6.0).clamp(0.0, 1.0);
    let harmonic_eff = (harmonic_term * harmonic_gate).clamp(0.0, 1.0);
    let saturation_index = (0.30 * crest_term
        + 0.48 * harmonic_eff
        + 0.08 * clip_term
        + 0.14 * rough_term)
        .clamp(0.0, 1.0);

    // Transient sharpness combines envelope attack speed with crest impact.
    let attack_sharp = (1.0 / (1.0 + attack_ms / 18.0)).clamp(0.0, 1.0);
    let crest_impact = ((crest_factor_db - 2.5) / 9.0).clamp(0.15, 1.0);
    let transient_sharpness = (attack_sharp * crest_impact).clamp(0.0, 1.0);

    // Mid-vocal heuristic presence, intentionally conservative.
    let mid_ratio = (low_mid * 0.5 + mid + high_mid * 0.35).clamp(0.0, 1.0);
    let vocal_presence =
        (mid_ratio * (0.15 + 0.35 * (1.0 - tonalness))).clamp(0.0, 0.5);

    // --- Rhythm: time-domain multi-band onset envelope + autocorrelation ---
    let rhythm_input: &[f32] = rhythm_slice_owned.as_deref().unwrap_or(&focus);
    let (rhythm_strength, bpm, bpm_confidence, half_time_bpm, double_time_bpm) =
        estimate_rhythm(rhythm_input, sr, dur_ms, &table);

    // --- Key: 12-bin chroma + Krumhansl-Schmuckler profiles ---
    let (musical_key, root_note, mode, key_confidence) = estimate_key(
        &avg_power,
        &table,
        spectral_flatness,
        tonalness,
        dur_ms,
        total_power,
    );

    // --- Calibrated tags ---
    let tags = build_tags(
        dur_ms,
        &bands,
        crest_factor_db,
        clip_ratio,
        saturation_index,
        spectral_roughness,
        attack_ms,
        decay_ms,
        transient_sharpness,
        spectral_centroid_hz,
        spectral_flatness,
        tonalness,
        vocal_presence,
        sustain_ratio,
        harmonic_term,
        rhythm_strength,
        bpm,
        &musical_key,
        &mode,
        key_confidence,
        &focus,
        sr,
    );

    // --- 32-d semantic vector ---
    let sem = build_semantic_vec(
        &bands,
        crest_factor_db,
        clip_ratio,
        saturation_index,
        spectral_roughness,
        attack_ms,
        decay_ms,
        transient_sharpness,
        loudness_lufs,
        dynamic_range_db,
        spectral_centroid_hz,
        spectral_rolloff_hz,
        spectral_flatness,
        tonalness,
        zero_crossing_rate,
        rhythm_strength,
        bpm,
        &mode,
        key_confidence,
        harmonic_term,
        sustain_ratio,
        vocal_presence,
        stereo_width,
    );

    AcousticProfile {
        is_silent: false,
        sub_bass,
        bass,
        low_mid,
        mid,
        high_mid,
        presence,
        air,
        crest_factor_db,
        clip_ratio,
        saturation_index,
        spectral_roughness,
        attack_ms,
        decay_ms,
        transient_sharpness,
        loudness_lufs,
        dynamic_range_db,
        duration_class: duration_class_for(dur_ms),
        spectral_centroid_hz,
        spectral_rolloff_hz,
        spectral_flatness,
        zero_crossing_rate,
        tonalness,
        rhythm_strength,
        vocal_presence,
        stereo_width: stereo_width.unwrap_or(0.0).clamp(0.0, 1.0),
        bpm,
        bpm_confidence,
        half_time_bpm,
        double_time_bpm,
        musical_key,
        root_note,
        mode,
        key_confidence,
        tags,
        semantic_vec: sem,
    }
}

/// Spectral multi-band half-wave-rectified flux onset envelope at 20 ms hop.
fn spectral_onset_envelope(
    samples: &[f32],
    sr: u32,
    hop: usize,
    table: &SpectralTable,
) -> (Vec<f32>, usize) {
    let n = samples.len().min(((sr as f64 * MAX_ANALYSIS_SECONDS) as usize).max(1));
    if n <= FFT_SIZE {
        return (Vec::new(), 0);
    }
    let n_frames = (n - FFT_SIZE) / hop + 1;
    if n_frames < 8 {
        return (Vec::new(), 0);
    }
    let fft = fft_plan();
    let hann = hann_window();
    let band_bins = table.onset_band_bins;
    let half = FFT_SIZE / 2;
    let scratch_len = fft.get_inplace_scratch_len();
    let mut bands = vec![[0.0f32; 5]; n_frames];

    INTEL_FFT_WORK.with(|cell| {
        let mut work = cell.borrow_mut();
        let (buf, scratch) = &mut *work;
        if buf.len() != FFT_SIZE {
            buf.resize(FFT_SIZE, Complex32::new(0.0, 0.0));
        }
        if scratch.len() < scratch_len {
            scratch.resize(scratch_len, Complex32::new(0.0, 0.0));
        }

        // Pack pairs of real frames into real + imaginary lanes of one complex FFT.
        let mut fi = 0usize;
        while fi + 1 < n_frames {
            let s0 = fi * hop;
            let s1 = (fi + 1) * hop;
            let sl0 = &samples[s0..s0 + FFT_SIZE];
            let sl1 = &samples[s1..s1 + FFT_SIZE];
            for j in 0..FFT_SIZE {
                let h = hann[j];
                buf[j] = Complex32::new(sl0[j] * h, sl1[j] * h);
            }
            fft.process_with_scratch(buf, scratch);
            for (bi, &(k0, k1)) in band_bins.iter().enumerate() {
                let mut p0_4x = 0.0f64;
                let mut p1_4x = 0.0f64;
                let hi_excl = k1.min(half - 1);
                if k0 <= hi_excl {
                    let front = &buf[k0..=hi_excl];
                    let back = &buf[FFT_SIZE - hi_excl..=FFT_SIZE - k0];
                    for (&z1, &z2) in front.iter().zip(back.iter().rev()) {
                        let x_re = z1.re + z2.re;
                        let x_im = z1.im - z2.im;
                        let y_re = z1.im + z2.im;
                        let y_im = z2.re - z1.re;
                        p0_4x += (x_re * x_re + x_im * x_im) as f64;
                        p1_4x += (y_re * y_re + y_im * y_im) as f64;
                    }
                }
                let mut p0 = 0.25 * p0_4x;
                let mut p1 = 0.25 * p1_4x;
                if k1 == half && k0 <= half {
                    let z = buf[half];
                    p0 += (z.re * z.re) as f64;
                    p1 += (z.im * z.im) as f64;
                }
                bands[fi][bi] = p0.sqrt() as f32;
                bands[fi + 1][bi] = p1.sqrt() as f32;
            }
            fi += 2;
        }
        if fi < n_frames {
            let start = fi * hop;
            let sl = &samples[start..start + FFT_SIZE];
            for j in 0..FFT_SIZE {
                buf[j] = Complex32::new(sl[j] * hann[j], 0.0);
            }
            fft.process_with_scratch(buf, scratch);
            for (bi, &(k0, k1)) in band_bins.iter().enumerate() {
                let mut p = 0.0f64;
                for c in &buf[k0..=k1] {
                    p += c.norm_sqr() as f64;
                }
                bands[fi][bi] = p.sqrt() as f32;
            }
        }
    });

    // 3-frame smoothing + log-compressed half-wave-rectified flux in one pass
    // (no intermediate `smoothed` Vec and half as many `.ln()` calls).
    let smoothed_at = |fi: usize, b: usize| -> f32 {
        let lo = fi.saturating_sub(1);
        let hi = (fi + 1).min(n_frames - 1);
        let mut s = 0.0f32;
        for j in lo..=hi {
            s += bands[j][b];
        }
        s / (hi - lo + 1) as f32
    };
    let mut prev_log = [0.0f32; 5];
    for b in 0..5 {
        prev_log[b] = (1.0 + 120.0 * smoothed_at(0, b)).ln();
    }
    let mut flux = vec![0.0f32; n_frames];
    for t in 1..n_frames {
        let mut f = 0.0f32;
        for b in 0..5 {
            let cur = (1.0 + 120.0 * smoothed_at(t, b)).ln();
            let diff = cur - prev_log[b];
            if diff > 0.0 {
                f += diff;
            }
            prev_log[b] = cur;
        }
        flux[t] = f;
    }

    // Adaptive local-mean subtraction (+-0.5 s at 20 ms hop = +-25 frames)
    // using an O(N) sliding window sum without a separate prefix buffer.
    let half_win = 25usize;
    let init_hi = (half_win + 1).min(n_frames);
    let mut win_sum = 0.0f64;
    for &v in &flux[..init_hi] {
        win_sum += v as f64;
    }
    let mut onset = vec![0.0f32; n_frames];
    let mut max_onset = 0.0f32;
    for t in 0..n_frames {
        let lo = t.saturating_sub(half_win);
        let hi = (t + half_win + 1).min(n_frames);
        let local = (win_sum / (hi - lo).max(1) as f64) as f32;
        let val = (flux[t] - local).max(0.0);
        onset[t] = val;
        if val > max_onset {
            max_onset = val;
        }
        if t + 1 < n_frames {
            let next_hi = t + 1 + half_win;
            if next_hi < n_frames {
                win_sum += flux[next_hi] as f64;
            }
            if t >= half_win {
                win_sum -= flux[t - half_win] as f64;
            }
        }
    }
    let inv_max = 1.0 / max_onset.max(1e-12);
    for v in &mut onset {
        *v *= inv_max;
    }
    (onset, n_frames)
}

fn estimate_rhythm(
    samples: &[f32],
    sr: u32,
    duration_ms: u64,
    table: &SpectralTable,
) -> (f32, Option<f64>, f32, Option<f64>, Option<f64>) {
    if samples.is_empty() {
        return (0.0, None, 0.0, None, None);
    }
    let sr_f = sr as f64;
    let hop = ((sr as usize) / 50).max(1); // 20 ms
    let (onset, n_frames) = spectral_onset_envelope(samples, sr, hop, table);
    if n_frames < 8 || onset.is_empty() {
        return (0.0, None, 0.0, None, None);
    }
    let max_onset = onset.iter().fold(0.0f32, |m, &v| m.max(v));
    if max_onset <= 1e-9 {
        return (0.0, None, 0.0, None, None);
    }

    // Count clear onset events with hysteresis (0.35 high / 12 low) and
    // a minimum 80 ms spacing.
    let min_dist = 4usize;
    let mut peak_count = 0usize;
    let mut armed = true;
    let mut last_peak: Option<usize> = None;
    for t in 1..n_frames.saturating_sub(1) {
        if onset[t] <= 0.12 {
            armed = true;
        }
        let v = onset[t];
        if armed
            && v >= 0.35
            && v >= onset[t - 1]
            && v > onset[t + 1]
            && last_peak.map_or(true, |p| t.saturating_sub(p) >= min_dist)
        {
            peak_count += 1;
            last_peak = Some(t);
            armed = false;
        }
    }

    // Normalized autocorrelation over 60..190 BPM with fractional lag.
    // Prefix sum of onset[t]^2 gives sum_x2 in O(1) for every lag.
    let hop_sec = hop as f64 / sr_f;
    let mut best_corr = 0.0f64;
    let mut best_weighted = 0.0f64;
    let mut best_bpm = 120.0f64;
    let mut prefix_sq = Vec::with_capacity(n_frames + 1);
    prefix_sq.push(0.0f64);
    let mut sum_x2_all = 0.0f64;
    for &v in &onset {
        let d = v as f64;
        sum_x2_all += d * d;
        prefix_sq.push(sum_x2_all);
    }
    if sum_x2_all > 1e-12 {
        let len = n_frames;
        let scale = 60.0 / hop_sec;
        for &(bpm, prior) in bpm_priors() {
            let lag = scale / bpm;
            if lag >= 2.0 && lag as usize + 2 < len {
                let lag_i = lag.floor() as usize;
                let frac = (lag - lag_i as f64) as f32;
                let one_minus = 1.0 - frac;
                let limit = len - lag_i - 1;
                let sum_x2 = prefix_sq[limit];
                let xs = &onset[..limit];
                let y0 = &onset[lag_i..lag_i + limit];
                let y1 = &onset[lag_i + 1..lag_i + 1 + limit];
                let mut sum_xy = 0.0f64;
                let mut sum_y2 = 0.0f64;
                for t in 0..limit {
                    let xv = xs[t] as f64;
                    let yv = (y0[t] * one_minus + y1[t] * frac) as f64;
                    sum_xy += xv * yv;
                    sum_y2 += yv * yv;
                }
                let denom = (sum_x2 * sum_y2).sqrt();
                if denom > 1e-12 {
                    let corr = (sum_xy / denom).clamp(0.0, 1.0);
                    if corr > best_corr {
                        best_corr = corr;
                    }
                    let weighted = corr * prior;
                    if weighted > best_weighted {
                        best_weighted = weighted;
                        best_bpm = bpm;
                    }
                }
            }
        }
    }
    let peak_gate = (peak_count as f32 / 4.0).clamp(0.0, 1.0);
    let confidence_gate = ((best_weighted - 0.35) / 0.35).clamp(0.0, 1.0) as f32;
    let rhythm_strength = ((best_corr as f32) * peak_gate * confidence_gate).clamp(1e-4, 1.0);
    let rhythm_strength = if best_corr <= 1e-4 {
        0.0
    } else {
        rhythm_strength
    };
    let suppress = duration_ms < 1300
        || peak_count < 3
        || rhythm_strength < 0.18
        || best_weighted <= 0.0;
    if suppress {
        (rhythm_strength, None, 0.0, None, None)
    } else {
        let confidence = (best_weighted as f32).clamp(0.0, 1.0);
        let bpm_out = (best_bpm * 2.0).round() / 2.0;
        (
            rhythm_strength,
            Some(bpm_out),
            confidence,
            Some(bpm_out / 2.0),
            Some(bpm_out * 2.0),
        )
    }
}

fn estimate_key(
    avg_power: &[f64],
    table: &SpectralTable,
    spectral_flatness: f32,
    tonalness: f32,
    duration_ms: u64,
    total_power: f64,
) -> (Option<String>, Option<String>, Option<String>, f32) {
    if duration_ms < 250 || spectral_flatness > 0.45 || tonalness < 0.25 {
        return (None, None, None, 0.0);
    }
    // Require meaningful pitched-band energy (55..4200 Hz) relative to the
    // full spectrum so short treble blips never receive a musical key.
    if !(total_power > 1e-20) || !total_power.is_finite() {
        return (None, None, None, 0.0);
    }
    // Single pass over precomputed pitched bins + chroma lookup (zero log2 calls).
    let mut pitched_power = 0.0f64;
    let mut chroma = [0.0f64; 12];
    for (&p, &pc) in avg_power[table.pitched_lo..table.pitched_hi_excl]
        .iter()
        .zip(table.chroma_pc.iter())
    {
        if p.is_finite() && p > 0.0 {
            pitched_power += p;
            chroma[pc as usize] += p;
        }
    }
    if pitched_power / total_power < 0.25 || !(pitched_power > 1e-20) {
        return (None, None, None, 0.0);
    }
    let inv_chroma = 1.0 / pitched_power;
    for c in &mut chroma {
        *c *= inv_chroma;
    }
    let ma = chroma.iter().sum::<f64>() / 12.0;
    let mut da = [0.0f64; 12];
    let mut va = 0.0f64;
    for i in 0..12 {
        let d = chroma[i] - ma;
        da[i] = d;
        va += d * d;
    }
    let inv_sqrt_va = if va <= 1e-18 { 0.0 } else { 1.0 / va.sqrt() };

    let mut best_corr = f64::NEG_INFINITY;
    let mut best_root = 0usize;
    let mut best_minor = false;
    for tpl in key_templates() {
        let corr = if inv_sqrt_va == 0.0 || tpl.inv_sqrt_var == 0.0 {
            0.0
        } else {
            let mut cov = 0.0f64;
            for i in 0..12 {
                cov += da[i] * tpl.centered[i];
            }
            cov * inv_sqrt_va * tpl.inv_sqrt_var
        };
        if corr > best_corr {
            best_corr = corr;
            best_root = tpl.root;
            best_minor = tpl.minor;
        }
    }
    let confidence = (best_corr.clamp(0.0, 1.0)) as f32;
    if best_corr < 0.45 {
        return (None, None, None, confidence);
    }
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let root = NAMES[best_root].to_string();
    let mode = if best_minor { "minor" } else { "major" }.to_string();
    let key = format!("{root} {mode}");
    (Some(key), Some(root), Some(mode), confidence)
}

#[allow(clippy::too_many_arguments)]
fn build_tags(
    duration_ms: u64,
    bands: &[f32; 7],
    crest_factor_db: f32,
    clip_ratio: f32,
    saturation_index: f32,
    spectral_roughness: f32,
    attack_ms: f32,
    decay_ms: f32,
    transient_sharpness: f32,
    spectral_centroid_hz: f32,
    spectral_flatness: f32,
    tonalness: f32,
    vocal_presence: f32,
    sustain_ratio: f32,
    harmonic_term: f32,
    rhythm_strength: f32,
    bpm: Option<f64>,
    musical_key: &Option<String>,
    mode: &Option<String>,
    key_confidence: f32,
    samples: &[f32],
    sr: u32,
) -> Vec<AcousticTag> {
    let sub_bass = bands[0];
    let bass = bands[1];
    let low_mid = bands[2];
    let mid = bands[3];
    let high_mid = bands[4];
    let presence = bands[5];
    let air = bands[6];
    let low_total = (sub_bass + bass).clamp(0.0, 1.0);
    let sat = saturation_index;
    let rough = spectral_roughness;
    let trans = transient_sharpness;
    let centroid = spectral_centroid_hz.max(1.0);
    let dur_class = duration_class_for(duration_ms);
    let short_gate = if duration_ms < 550 {
        1.0
    } else if duration_ms < 900 {
        0.55
    } else {
        0.25
    };

    // Low-band beating with continuous energy (Reese detune heuristic).
    let reese_evidence = if low_total > 0.35 {
        low_band_reese_index(samples, sr)
    } else {
        0.0
    };
    let darkness = (1.0 - (centroid / 800.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let bright_hz = (spectral_centroid_hz / 6000.0).clamp(0.0, 1.0);
    let bright_log = ((centroid.max(100.0) / 100.0).log10() / 2.0).clamp(0.0, 1.0);
    let hi_energy = ((presence * 0.85 + air + high_mid * 0.35) * 0.8).clamp(0.0, 1.0);
    let clean_score = ((1.0 - sat * 1.15).clamp(0.0, 1.0)
        * (1.0 - spectral_flatness * 0.55).clamp(0.0, 1.0)
        * (1.0 - rough * 0.35).clamp(0.0, 1.0))
    .clamp(0.0, 1.0);
    let bass_score = (low_total
        * (0.28
            + 0.62 * (1.0 - (centroid / 700.0).clamp(0.0, 1.0))
            + 0.10 * sub_bass))
    .clamp(0.0, 1.0);
    let attack_slow = (attack_ms / 160.0).clamp(0.0, 1.0);

    let mut tags: Vec<AcousticTag> = Vec::new();
    let mut push = |label: &str, score: f32, category: &str| {
        let s = score.clamp(0.0, 1.0);
        if s.is_finite() && s >= TAG_THRESHOLD {
            tags.push(AcousticTag {
                label: label.to_string(),
                score: s,
                category: category.to_string(),
            });
        }
    };

    // ---- character / distortion family ----
    push("distorted", sat * 0.88 + rough * 0.12, "character");
    push(
        "overdriven",
        sat * 0.82 + clip_ratio.min(0.4) * 0.18 + harmonic_term * 0.1,
        "character",
    );
    push(
        "saturated",
        sat * 0.78 + ((2.6 - crest_factor_db) / 1.8).clamp(0.0, 1.0) * 0.22,
        "character",
    );
    push("gritty", sat * 0.62 + rough * 0.38 + harmonic_term * 0.1, "character");
    push("fuzzy", sat * 0.48 + rough * 0.52, "character");
    push(
        "heavy",
        (low_total * 1.15).clamp(0.0, 1.0) * (0.58 + 0.42 * sat),
        "character",
    );
    push(
        "aggressive",
        sat * 0.55 + trans * 0.25 + rough * 0.12 + hi_energy * 0.10,
        "character",
    );
    push("clean", clean_score, "character");
    push(
        "soft",
        clean_score * (0.45 + 0.55 * sustain_ratio) * (1.0 - trans * 0.35),
        "character",
    );
    push(
        "lo-fi",
        (rough * 0.55 + (1.0 - tonalness) * 0.25 + spectral_flatness * 0.2).clamp(0.0, 1.0),
        "character",
    );
    push(
        "noisy",
        (rough * 0.50 + spectral_flatness * 0.55).clamp(0.0, 1.0),
        "character",
    );

    // ---- families ----
    push("bass", bass_score, "family");
    push(
        "sub-bass",
        (sub_bass * 1.25).clamp(0.0, 1.0)
            * (0.75 + 0.25 * tonalness)
            * (1.0 - transient_sharpness * 0.25),
        "family",
    );
    push(
        "808",
        (low_total * (0.55 + 0.45 * sat) * (0.72 + 0.28 * tonalness)
            * (1.0 - reese_evidence * 0.45))
            .clamp(0.0, 1.0),
        "family",
    );
    push(
        "reese",
        (reese_evidence * 0.80 + bass_score * 0.15 + harmonic_term * 0.05)
            * (0.55 + 0.45 * low_total),
        "family",
    );
    push(
        "kick",
        (low_total * (0.35 + 0.65 * transient_sharpness) * short_gate)
            .clamp(0.0, 1.0),
        "family",
    );
    // Snare body sits in 700..8000 Hz with a noisy burst + lower thump.
    let snare_body =
        (low_mid * 0.50 + mid + high_mid * 0.85 + presence * 0.35 + bass * 0.25).clamp(0.0, 1.0);
    let snare_short = if duration_ms < 500 {
        1.0
    } else if duration_ms < 900 {
        0.45
    } else {
        0.15
    };
    let snare_energy = (snare_body * 0.75 + rough * 0.45).clamp(0.0, 1.0);
    push(
        "snare",
        (snare_energy
            * (0.45 + 0.55 * transient_sharpness)
            * (0.50 + 0.50 * rough)
            * snare_short)
            .clamp(0.0, 1.0),
        "family",
    );
    let hat_short = if duration_ms < 420 {
        1.0
    } else if duration_ms < 900 {
        0.4
    } else {
        0.12
    };
    push(
        "hi-hat",
        (hi_energy * (0.35 + 0.65 * transient_sharpness) * (0.55 + 0.45 * rough)
            * hat_short)
            .clamp(0.0, 1.0),
        "family",
    );
    push(
        "cymbal",
        (hi_energy * rough * (0.25 + 0.75 * transient_sharpness) * (1.0 - hat_short * 0.5))
            .clamp(0.0, 1.0),
        "family",
    );
    push(
        "percussion",
        (transient_sharpness * (0.55 + 0.45 * (1.0 - tonalness * 0.5)) * (1.0 - sustain_ratio * 0.6))
            .clamp(0.0, 1.0),
        "family",
    );
    push(
        "pad",
        (attack_slow * (0.45 + 0.55 * tonalness) * (0.4 + 0.6 * sustain_ratio)
            * (1.0 - spectral_flatness * 0.6))
            .clamp(0.0, 1.0),
        "family",
    );
    let synth_sustain = if sustain_ratio > 0.55 && tonalness > 0.35 {
        1.0
    } else {
        sustain_ratio * 0.8
    };
    push(
        "synth",
        (tonalness * (0.45 + 0.55 * synth_sustain) * (1.0 - spectral_flatness * 0.5))
            .clamp(0.0, 1.0),
        "family",
    );
    let lead_band = (mid * 0.8 + high_mid * 0.75 + presence * 0.35).clamp(0.0, 1.0);
    push(
        "lead",
        (lead_band * tonalness * (0.45 + 0.55 * sustain_ratio)).clamp(0.0, 1.0),
        "family",
    );
    let smooth_decay = if sustain_ratio < 0.75 && decay_ms > 80.0 {
        1.0
    } else if sustain_ratio < 0.85 {
        0.7
    } else {
        0.45
    };
    let key_band = (low_mid * 0.75 + mid + high_mid * 0.25).clamp(0.0, 1.0);
    push(
        "keys",
        (tonalness
            * clean_score
            * (1.0 - attack_slow * 0.75)
            * (0.55 + 0.45 * (1.0 - bright_hz))
            * smooth_decay
            * (0.25 + 0.75 * key_band))
            .clamp(0.0, 1.0),
        "family",
    );
    push("vocal", vocal_presence, "family");
    let fx_sustain = if duration_ms >= 500 { 1.0 } else { 0.45 };
    push(
        "fx",
        ((1.0 - tonalness) * (0.42 + 0.35 * spectral_flatness) * fx_sustain).clamp(0.0, 1.0),
        "family",
    );

    // ---- tone ----
    push("dark", (darkness * 0.85 + low_total * 0.15).clamp(0.0, 1.0), "tone");
    let warm_band = (low_mid + mid * 0.6 + bass * 0.35 + sub_bass * 0.15).clamp(0.0, 1.0);
    push(
        "warm",
        (warm_band * (1.0 - sat * 0.35) * (1.0 - (spectral_centroid_hz / 2500.0).clamp(0.0, 1.0) * 0.55))
            .clamp(0.0, 1.0),
        "tone",
    );
    push(
        "bright",
        (hi_energy * 0.55 + bright_log * 0.55 - sat * 0.1).clamp(0.0, 1.0),
        "tone",
    );
    push(
        "crisp",
        (hi_energy * (0.45 + 0.55 * transient_sharpness) * (0.5 + 0.5 * tonalness))
            .clamp(0.0, 1.0),
        "tone",
    );
    push("airy", (air * 0.85 + presence * 0.35).clamp(0.0, 1.0), "tone");
    push("deep", (low_total * (1.0 - (centroid / 500.0).clamp(0.0, 1.0) * 0.45)).clamp(0.0, 1.0), "tone");
    push(
        "boomy",
        (low_total * (0.4 + 0.6 * darkness) * (0.6 + 0.4 * (sub_bass * 1.5).clamp(0.0, 1.0)))
            .clamp(0.0, 1.0),
        "tone",
    );

    // ---- dynamics ----
    push(
        "punchy",
        (transient_sharpness * (0.55 + 0.45 * low_total) * (if duration_ms < 1600 { 1.0 } else { 0.65 }))
            .clamp(0.0, 1.0),
        "dynamics",
    );
    push(
        "snappy",
        (transient_sharpness * (0.35 + 0.65 * snare_body) * (0.55 + 0.45 * rough))
            .clamp(0.0, 1.0),
        "dynamics",
    );
    push(
        "tight",
        (transient_sharpness * (0.55 + 0.45 * short_gate) * (1.0 - sustain_ratio * 0.4))
            .clamp(0.0, 1.0),
        "dynamics",
    );

    // ---- tempo ----
    if let Some(b) = bpm {
        push("fast", ((b - 110.0) / 40.0).clamp(0.0, 1.0) as f32, "tempo");
        push("slow", ((105.0 - b) / 35.0).clamp(0.0, 1.0) as f32, "tempo");
    }
    let _ = rhythm_strength;

    // ---- mood ----
    push(
        "ambient",
        (attack_slow * tonalness * (0.35 + 0.65 * sustain_ratio) * (1.0 - trans * 0.5))
            .clamp(0.0, 1.0),
        "mood",
    );
    push(
        "atmospheric",
        ((1.0 - tonalness) * (0.35 + 0.65 * sustain_ratio) * (1.0 - trans * 0.45)
            + attack_slow * 0.25)
            .clamp(0.0, 1.0),
        "mood",
    );

    // ---- mode / form ----
    if musical_key.is_some() {
        if mode.as_deref() == Some("major") {
            push("major", key_confidence, "form");
        } else if mode.as_deref() == Some("minor") {
            push("minor", key_confidence, "form");
        }
    }
    match dur_class.as_str() {
        "one-shot" => {
            push("one-shot", 0.95, "form");
            push("loop", 0.05, "form");
            push("song", 0.0, "form");
        }
        "loop" => {
            push("one-shot", 0.05, "form");
            push("loop", 0.9, "form");
            push("song", 0.0, "form");
        }
        _ => {
            push("one-shot", 0.0, "form");
            push("loop", 0.05, "form");
            push("song", 0.95, "form");
        }
    }

    // Deterministic ordering: score desc, then label asc.
    tags.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.label.cmp(&b.label))
    });
    tags
}

/// Detects continuous low-band beating (detuned oscillator pair) while
/// rejecting gapped rhythmic pulses and monotonic decays.
fn low_band_reese_index(samples: &[f32], sr: u32) -> f32 {
    if samples.is_empty() || sr == 0 {
        return 0.0;
    }
    // 50 ms RMS windows cover a few cycles of a 55 Hz bass.
    let win = ((sr as usize) / 20).max(1);
    let n_win = samples.len() / win;
    if n_win < 12 {
        return 0.0;
    }
    let a_low = (-std::f64::consts::TAU * 140.0 / sr as f64).exp();
    let mut y1 = 0.0f64;
    let mut amps = Vec::with_capacity(n_win);
    for w in 0..n_win {
        let start = w * win;
        let end = start + win;
        let mut sq = 0.0f64;
        for &s in &samples[start..end] {
            let xv = s as f64;
            y1 = (1.0 - a_low) * xv + a_low * y1;
            sq += y1 * y1;
        }
        amps.push((sq / win as f64).sqrt());
    }
    let mean = amps.iter().sum::<f64>() / amps.len() as f64;
    if mean <= 1e-12 {
        return 0.0;
    }
    let max_amp = amps.iter().fold(0.0f64, |m, &a| m.max(a));
    if max_amp <= 1e-12 {
        return 0.0;
    }
    let var = amps.iter().map(|&a| (a - mean) * (a - mean)).sum::<f64>() / amps.len() as f64;
    let cv = var.sqrt() / mean;
    let near_zero_frac =
        amps.iter().filter(|&&a| a < 0.03 * max_amp).count() as f64 / amps.len() as f64;
    // Rhythmic one-shots leave long silent gaps; beating only dips briefly.
    let continuity = (1.0 - near_zero_frac / 0.30).clamp(0.0, 1.0);
    if continuity <= 0.0 {
        return 0.0;
    }
    // Count significant valley->peak rises with 35% of max hysteresis.
    let swing = 0.35 * max_amp;
    let mut rises = 0usize;
    let mut in_rise = false;
    let mut ext_min = amps[0];
    let mut ext_max = amps[0];
    for &a in amps.iter().skip(1) {
        if !in_rise {
            if a < ext_min {
                ext_min = a;
            }
            if a >= ext_min + swing {
                in_rise = true;
                ext_max = a;
                rises += 1;
            }
        } else {
            if a > ext_max {
                ext_max = a;
            }
            if a <= ext_max - swing {
                in_rise = false;
                ext_min = a;
            }
        }
    }
    let cycles = (rises as f64 / 2.0).clamp(0.0, 1.0);
    let cv_score = (cv * 2.2).clamp(0.0, 1.0);
    (cv_score * continuity * cycles) as f32
}

#[allow(clippy::too_many_arguments)]
fn build_semantic_vec(
    bands: &[f32; 7],
    crest_factor_db: f32,
    clip_ratio: f32,
    saturation_index: f32,
    spectral_roughness: f32,
    attack_ms: f32,
    decay_ms: f32,
    transient_sharpness: f32,
    loudness_lufs: f32,
    dynamic_range_db: f32,
    spectral_centroid_hz: f32,
    spectral_rolloff_hz: f32,
    spectral_flatness: f32,
    tonalness: f32,
    zero_crossing_rate: f32,
    rhythm_strength: f32,
    bpm: Option<f64>,
    mode: &Option<String>,
    key_confidence: f32,
    harmonic_term: f32,
    sustain_ratio: f32,
    vocal_presence: f32,
    stereo_width: Option<f32>,
) -> [f32; SEMANTIC_DIM] {
    let mut v = [0.0f32; SEMANTIC_DIM];
    // 0..7: spectral balance
    v[0] = bands[0];
    v[1] = bands[1];
    v[2] = bands[2];
    v[3] = bands[3];
    v[4] = bands[4];
    v[5] = bands[5];
    v[6] = bands[6];
    // 7..10: distortion / grit
    v[7] = saturation_index;
    v[8] = spectral_roughness;
    v[9] = (clip_ratio * 2.0).clamp(0.0, 1.0);
    // 10..15: dynamics / envelope
    v[10] = (1.0 - crest_factor_db / 24.0).clamp(0.0, 1.0);
    v[11] = (attack_ms / 500.0).clamp(0.0, 1.0);
    v[12] = (decay_ms / 3000.0).clamp(0.0, 1.0);
    v[13] = transient_sharpness;
    v[14] = ((loudness_lufs + 48.0) / 48.0).clamp(0.0, 1.0);
    v[15] = (dynamic_range_db / 24.0).clamp(0.0, 1.0);
    // 16..19: brightness / noise / tonality
    v[16] = ((spectral_centroid_hz.max(20.0) / 20.0).log10() / 3.0).clamp(0.0, 1.0);
    v[17] = ((spectral_rolloff_hz.max(20.0) / 20.0).log10() / 3.0).clamp(0.0, 1.0);
    v[18] = spectral_flatness;
    v[19] = tonalness;
    // 20..25: motion / tempo / harmony
    v[20] = (zero_crossing_rate * 12.0).clamp(0.0, 1.0);
    v[21] = rhythm_strength;
    v[22] = bpm
        .map(|b| ((b - 60.0) / 130.0).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);
    v[23] = match mode.as_deref() {
        Some("major") => 1.0,
        Some("minor") => 0.0,
        _ => 0.5,
    };
    v[24] = key_confidence;
    // 25..31: derived semantic axes
    v[25] = (bands[0] + bands[1]).clamp(0.0, 1.0);
    v[26] = (bands[5] + bands[6]).clamp(0.0, 1.0);
    v[27] = harmonic_term;
    v[28] = (sustain_ratio).clamp(0.0, 1.0);
    v[29] = (transient_sharpness * (1.0 - tonalness * 0.5)).clamp(0.0, 1.0);
    v[30] = vocal_presence;
    v[31] = stereo_width.unwrap_or(0.0).clamp(0.0, 1.0);
    normalize_semantic_vec_in_place(&mut v);
    v
}
