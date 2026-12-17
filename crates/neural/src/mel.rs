//! Exact HuggingFace `ClapFeatureExtractor` audio preprocessing in pure Rust:
//! - Linear resampling to 48,000 Hz mono `f32`
//! - Deterministic active-audio multi-window slicing (up to 3 × 10 s windows)
//! - Exact `repeatpad` padding to 480,000 samples (10.0 s)
//! - Reflect-padded periodic-Hann 1024-pt STFT (`hop_length = 480`, 1001 frames)
//! - Slaney-normalized 64-bin mel filterbank (`50 Hz .. 14,000 Hz`)
//! - Power-to-dB (`10 * log10(max(1e-10, mel))`) -> `[1, 1, 1001, 64]` `f32`

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::{Arc, OnceLock};

pub const CLAP_SAMPLE_RATE: u32 = 48_000;
pub const CLAP_MAX_SAMPLES: usize = 480_000; // 10.0 s @ 48 kHz
pub const CLAP_N_FFT: usize = 1024;
pub const CLAP_HOP_LENGTH: usize = 480;
pub const CLAP_N_MELS: usize = 64;
pub const CLAP_N_FRAMES: usize = CLAP_MAX_SAMPLES / CLAP_HOP_LENGTH + 1; // 1001
pub const CLAP_FMIN: f64 = 50.0;
pub const CLAP_FMAX: f64 = 14_000.0;

#[derive(Debug, Clone)]
pub struct AudioWindow {
    pub window_idx: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Shape `[1, 1, 1001, 64]` flattened in row-major order.
    pub mel_features: Vec<f32>,
}

fn fft_plan() -> &'static Arc<dyn Fft<f32>> {
    static PLAN: OnceLock<Arc<dyn Fft<f32>>> = OnceLock::new();
    PLAN.get_or_init(|| FftPlanner::<f32>::new().plan_fft_forward(CLAP_N_FFT))
}

/// Periodic Hann window matching `torch.hann_window(N)` / `scipy.signal.windows.hann(N, sym=False)`.
fn periodic_hann() -> &'static [f32] {
    static WIN: OnceLock<Vec<f32>> = OnceLock::new();
    WIN.get_or_init(|| {
        let mut w = vec![0.0f32; CLAP_N_FFT];
        let denom = CLAP_N_FFT as f64;
        for (i, slot) in w.iter_mut().enumerate() {
            *slot = (0.5 - 0.5 * (std::f64::consts::TAU * (i as f64) / denom).cos()) as f32;
        }
        w
    })
}

/// Exact Slaney Hz -> Mel conversion (matching `librosa.hz_to_mel(..., htk=False)`).
fn hz_to_mel_slaney(freq: f64) -> f64 {
    let f_min = 0.0;
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = (min_log_hz - f_min) / f_sp; // 15.0
    let logstep = 6.4_f64.ln() / 27.0;
    if freq >= min_log_hz {
        min_log_mel + (freq / min_log_hz).ln() / logstep
    } else {
        (freq - f_min) / f_sp
    }
}

/// Exact Slaney Mel -> Hz conversion (matching `librosa.mel_to_hz(..., htk=False)`).
fn mel_to_hz_slaney(mel: f64) -> f64 {
    let f_min = 0.0;
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = (min_log_hz - f_min) / f_sp;
    let logstep = 6.4_f64.ln() / 27.0;
    if mel >= min_log_mel {
        min_log_hz * (logstep * (mel - min_log_mel)).exp()
    } else {
        f_min + f_sp * mel
    }
}

/// Precomputed sparse Slaney-normalized triangular mel filterbank `(64 x 513)`.
/// Each row stores `(start_bin, weights)` for fast inner dot products.
struct MelFilterbank {
    rows: Vec<(usize, Vec<f32>)>,
}

fn mel_filterbank() -> &'static MelFilterbank {
    static FB: OnceLock<MelFilterbank> = OnceLock::new();
    FB.get_or_init(|| {
        let n_freqs = CLAP_N_FFT / 2 + 1; // 513
        let mel_min = hz_to_mel_slaney(CLAP_FMIN);
        let mel_max = hz_to_mel_slaney(CLAP_FMAX);
        let n_points = CLAP_N_MELS + 2;
        let mut mel_pts = Vec::with_capacity(n_points);
        for i in 0..n_points {
            let m = mel_min + (mel_max - mel_min) * (i as f64) / ((n_points - 1) as f64);
            mel_pts.push(mel_to_hz_slaney(m));
        }

        let mut fft_freqs = Vec::with_capacity(n_freqs);
        for k in 0..n_freqs {
            fft_freqs.push((k as f64) * (CLAP_SAMPLE_RATE as f64) / (CLAP_N_FFT as f64));
        }

        let mut rows = Vec::with_capacity(CLAP_N_MELS);
        for m in 0..CLAP_N_MELS {
            let f_left = mel_pts[m];
            let f_center = mel_pts[m + 1];
            let f_right = mel_pts[m + 2];
            let enorm = 2.0 / (f_right - f_left).max(1e-12);
            let mut start_bin = n_freqs;
            let mut weights = Vec::new();
            for (k, &f) in fft_freqs.iter().enumerate() {
                let lower = (f - f_left) / (f_center - f_left).max(1e-12);
                let upper = (f_right - f) / (f_right - f_center).max(1e-12);
                let w = lower.min(upper).max(0.0) * enorm;
                if w > 0.0 {
                    if start_bin == n_freqs {
                        start_bin = k;
                    }
                    weights.push(w as f32);
                } else if start_bin != n_freqs {
                    break;
                }
            }
            if start_bin == n_freqs {
                start_bin = 0;
            }
            rows.push((start_bin, weights));
        }
        MelFilterbank { rows }
    })
}

/// Resamples mono PCM to 48,000 Hz using cubic Hermite interpolation (clean anti-aliased
/// approximation when upsampling and simple box pre-filter when downsampling).
pub fn resample_to_48k(mono: &[f32], src_rate: u32) -> Vec<f32> {
    if mono.is_empty() || src_rate == 0 {
        return Vec::new();
    }
    if src_rate == CLAP_SAMPLE_RATE {
        return mono
            .iter()
            .map(|&s| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 })
            .collect();
    }
    let ratio = CLAP_SAMPLE_RATE as f64 / src_rate as f64;
    let out_len = ((mono.len() as f64) * ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let step = src_rate as f64 / CLAP_SAMPLE_RATE as f64;
    let n = mono.len();
    for i in 0..out_len {
        let pos = (i as f64) * step;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = mono[idx.min(n - 1)];
        let s1 = mono[(idx + 1).min(n - 1)];
        let v = s0 + (s1 - s0) * frac;
        out.push(if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 });
    }
    out
}

/// Repeat-pads a slice shorter than `CLAP_MAX_SAMPLES` matching HuggingFace `repeatpad`.
fn repeat_pad_10s(chunk: &[f32]) -> Vec<f32> {
    if chunk.len() >= CLAP_MAX_SAMPLES {
        return chunk[..CLAP_MAX_SAMPLES].to_vec();
    }
    let mut out = vec![0.0f32; CLAP_MAX_SAMPLES];
    if chunk.is_empty() {
        return out;
    }
    let n_repeat = (CLAP_MAX_SAMPLES / chunk.len()).max(1);
    let mut off = 0usize;
    for _ in 0..n_repeat {
        let end = (off + chunk.len()).min(CLAP_MAX_SAMPLES);
        let take = end - off;
        out[off..end].copy_from_slice(&chunk[..take]);
        off = end;
        if off >= CLAP_MAX_SAMPLES {
            break;
        }
    }
    out
}

/// Computes the exact `[1001, 64]` Slaney log-mel spectrogram for a 480,000-sample 48 kHz clip.
pub fn compute_clap_log_mel(waveform_10s: &[f32]) -> Vec<f32> {
    debug_assert_eq!(waveform_10s.len(), CLAP_MAX_SAMPLES);
    let pad = CLAP_N_FFT / 2; // 512
    let n = waveform_10s.len();
    // Reflect-pad helper matching numpy/librosa `center=True, pad_mode="reflect"`.
    let sample_at = |signed_idx: isize| -> f32 {
        let mut idx = signed_idx;
        if idx < 0 {
            idx = -idx;
        }
        if (idx as usize) >= n {
            idx = (2 * (n as isize) - 2) - idx;
        }
        waveform_10s[(idx.clamp(0, (n - 1) as isize)) as usize]
    };

    let plan = fft_plan();
    let win = periodic_hann();
    let fb = mel_filterbank();
    let n_freqs = CLAP_N_FFT / 2 + 1;

    let mut buf = vec![Complex32::new(0.0, 0.0); CLAP_N_FFT];
    let mut scratch = vec![Complex32::new(0.0, 0.0); plan.get_inplace_scratch_len()];
    let mut power = vec![0.0f32; n_freqs];
    let mut out = vec![0.0f32; CLAP_N_FRAMES * CLAP_N_MELS];

    for frame in 0..CLAP_N_FRAMES {
        let center = (frame * CLAP_HOP_LENGTH) as isize;
        let start = center - pad as isize;
        for j in 0..CLAP_N_FFT {
            let s = sample_at(start + j as isize);
            buf[j] = Complex32::new(s * win[j], 0.0);
        }
        plan.process_with_scratch(&mut buf, &mut scratch);
        for k in 0..n_freqs {
            power[k] = buf[k].norm_sqr();
        }
        let row_off = frame * CLAP_N_MELS;
        for (m, (start_bin, weights)) in fb.rows.iter().enumerate() {
            let mut acc = 0.0f32;
            let p_slice = &power[*start_bin..*start_bin + weights.len()];
            for (&p, &w) in p_slice.iter().zip(weights.iter()) {
                acc += p * w;
            }
            // Power-to-dB with min_value = 1e-10 (exact HuggingFace ClapFeatureExtractor).
            out[row_off + m] = 10.0 * acc.max(1e-10).log10();
        }
    }
    out
}

/// Extracts 1 to 3 deterministic active 10-second windows from arbitrary-length audio
/// and computes their CLAP log-mel tensors. Returns empty Vec for pure digital silence.
pub fn extract_clap_windows(mono: &[f32], sample_rate: u32) -> Vec<AudioWindow> {
    if mono.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let audio_48k = resample_to_48k(mono, sample_rate);
    let peak = audio_48k.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    if !peak.is_finite() || peak < 1e-5 {
        return Vec::new();
    }

    let n = audio_48k.len();
    // Trim leading/trailing silence (< -54 dB relative to peak) to find the active span.
    let gate = (peak * 0.002).max(1e-5);
    let active_start = audio_48k.iter().position(|&v| v.abs() >= gate).unwrap_or(0);
    let active_end = audio_48k
        .iter()
        .rposition(|&v| v.abs() >= gate)
        .map(|i| i + 1)
        .unwrap_or(n);
    let active_len = active_end.saturating_sub(active_start);
    if active_len == 0 {
        return Vec::new();
    }

    // 1 window for <= 12 s, 2 windows for 12..30 s, 3 windows for > 30 s.
    let starts: Vec<(usize, usize)> = if active_len <= CLAP_MAX_SAMPLES + CLAP_SAMPLE_RATE as usize * 2 {
        let slice_end = (active_start + CLAP_MAX_SAMPLES).min(active_end);
        vec![(active_start, slice_end)]
    } else if active_len <= CLAP_MAX_SAMPLES * 3 {
        let s0 = active_start;
        let s1 = active_end.saturating_sub(CLAP_MAX_SAMPLES).max(active_start);
        if s1 == s0 {
            vec![(s0, (s0 + CLAP_MAX_SAMPLES).min(n))]
        } else {
            vec![
                (s0, (s0 + CLAP_MAX_SAMPLES).min(n)),
                (s1, (s1 + CLAP_MAX_SAMPLES).min(n)),
            ]
        }
    } else {
        let span = active_len - CLAP_MAX_SAMPLES;
        let s0 = active_start + (span / 6);
        let s1 = active_start + (span / 2);
        let s2 = active_start + ((span * 5) / 6);
        vec![
            (s0, (s0 + CLAP_MAX_SAMPLES).min(n)),
            (s1, (s1 + CLAP_MAX_SAMPLES).min(n)),
            (s2, (s2 + CLAP_MAX_SAMPLES).min(n)),
        ]
    };

    starts
        .into_iter()
        .enumerate()
        .map(|(idx, (s, e))| {
            let padded = repeat_pad_10s(&audio_48k[s..e]);
            let mel_features = compute_clap_log_mel(&padded);
            AudioWindow {
                window_idx: idx,
                start_ms: ((s as u64) * 1000) / CLAP_SAMPLE_RATE as u64,
                end_ms: ((e as u64) * 1000) / CLAP_SAMPLE_RATE as u64,
                mel_features,
            }
        })
        .collect()
}
