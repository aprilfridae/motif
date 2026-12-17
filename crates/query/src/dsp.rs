//! Two spectral summaries and a 40-window energy envelope.
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::{Arc, OnceLock};

const RATE: usize = 32000;
const WINDOW: usize = 1600;
const WINDOWS: usize = 40;
const FFT: usize = 2048;
const BANDS: usize = 25;
pub const DIMENSIONS: usize = BANDS * 2 + WINDOWS;

#[derive(Clone, Debug)]
pub struct TimbreVector {
    pub values: [f32; DIMENSIONS],
    /// Relative to the native input, before resampling.
    pub trim_offset_samples: usize,
}

struct AnalysisPlan {
    fft: Arc<dyn Fft<f32>>,
    hann: [f32; WINDOW],
    band_ranges: [(usize, usize); BANDS],
}

fn plan() -> &'static AnalysisPlan {
    static PLAN: OnceLock<AnalysisPlan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let hann = std::array::from_fn(|n| {
            0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / (WINDOW - 1) as f32).cos()
        });
        let mut band_ranges = [(usize::MAX, 0usize); BANDS];
        let log_span = (15000_f64 / 40.).ln();
        for bin in 1..=FFT / 2 {
            let hz = (bin * RATE) as f64 / FFT as f64;
            if (40.0..=15000.0).contains(&hz) {
                let band = (((hz / 40.).ln() / log_span * BANDS as f64) as usize).min(BANDS - 1);
                let range = &mut band_ranges[band];
                if bin < range.0 {
                    range.0 = bin;
                }
                if bin + 1 > range.1 {
                    range.1 = bin + 1;
                }
            }
        }
        for range in &mut band_ranges {
            if range.0 == usize::MAX {
                *range = (0, 0);
            }
        }
        AnalysisPlan {
            fft: FftPlanner::new().plan_fft_forward(FFT),
            hann,
            band_ranges,
        }
    })
}

thread_local! {
    static FFT_WORK: RefCell<(Vec<Complex32>, Vec<Complex32>)> =
        const { RefCell::new((Vec::new(), Vec::new())) };
}

#[inline]
fn max_finite_abs(slice: &[f32]) -> f32 {
    let mut m = [0.0f32; 8];
    let chunks = slice.chunks_exact(8);
    let rem = chunks.remainder();
    for c in chunks {
        for k in 0..8 {
            let a = c[k].abs();
            let v = if a < f32::INFINITY { a } else { 0.0 };
            if v > m[k] {
                m[k] = v;
            }
        }
    }
    let mut peak = m[0]
        .max(m[1])
        .max(m[2])
        .max(m[3])
        .max(m[4].max(m[5]).max(m[6]).max(m[7]));
    for &x in rem {
        let a = x.abs();
        if a < f32::INFINITY && a > peak {
            peak = a;
        }
    }
    peak
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn fill_window<const IMAG: bool>(
    buf: &mut [Complex32],
    src: &[f32],
    hann: &[f32; WINDOW],
    w: usize,
    sample_rate: u32,
    inv_peak: f32,
    step_idx: usize,
    step_rem: u64,
) -> f64 {
    let sr = sample_rate as u64;
    let rate = RATE as u64;
    let inv_rate = 1.0f32 / RATE as f32;
    let start_pos = (w * WINDOW) as u64 * sr;
    let end_pos = (w * WINDOW + WINDOW - 1) as u64 * sr;
    let end_idx = (end_pos / rate) as usize;
    let mut energy = 0.0f64;

    if sample_rate == RATE as u32 && w * WINDOW + WINDOW <= src.len() {
        let slice = &src[w * WINDOW..w * WINDOW + WINDOW];
        for j in 0..WINDOW {
            let s = slice[j];
            let x = if s.is_finite() { s * inv_peak } else { 0.0 };
            let windowed = x * hann[j];
            if IMAG {
                buf[j].im = windowed;
            } else {
                buf[j].re = windowed;
            }
            let xd = f64::from(x);
            energy += xd * xd;
        }
    } else if end_idx + 1 < src.len() {
        let mut index = (start_pos / rate) as usize;
        let mut rem = start_pos % rate;
        for j in 0..WINDOW {
            let left = src[index];
            let right = src[index + 1];
            let l = if left.is_finite() {
                left * inv_peak
            } else {
                0.0
            };
            let r = if right.is_finite() {
                right * inv_peak
            } else {
                0.0
            };
            let fraction = rem as f32 * inv_rate;
            let x = l * (1.0 - fraction) + r * fraction;
            let windowed = x * hann[j];
            if IMAG {
                buf[j].im = windowed;
            } else {
                buf[j].re = windowed;
            }
            let xd = f64::from(x);
            energy += xd * xd;
            index += step_idx;
            rem += step_rem;
            if rem >= rate {
                rem -= rate;
                index += 1;
            }
        }
    } else {
        let mut index = (start_pos / rate) as usize;
        let mut rem = start_pos % rate;
        let mut filled = 0usize;
        for j in 0..WINDOW {
            let Some(&left) = src.get(index) else { break };
            let right = src.get(index + 1).copied().unwrap_or(left);
            let l = if left.is_finite() {
                left * inv_peak
            } else {
                0.0
            };
            let r = if right.is_finite() {
                right * inv_peak
            } else {
                0.0
            };
            let fraction = rem as f32 * inv_rate;
            let x = l * (1.0 - fraction) + r * fraction;
            let windowed = x * hann[j];
            if IMAG {
                buf[j].im = windowed;
            } else {
                buf[j].re = windowed;
            }
            let xd = f64::from(x);
            energy += xd * xd;
            index += step_idx;
            rem += step_rem;
            if rem >= rate {
                rem -= rate;
                index += 1;
            }
            filled = j + 1;
        }
        for c in &mut buf[filled..WINDOW] {
            if IMAG {
                c.im = 0.0;
            } else {
                c.re = 0.0;
            }
        }
    }
    energy
}

/// Analyze at most two seconds after trimming. A zero sample rate or
/// silent input yields a zero vector and a zero offset.
pub fn timbre_vector(samples: &[f32], sample_rate: u32) -> TimbreVector {
    let mut out = TimbreVector {
        values: [0.; DIMENSIONS],
        trim_offset_samples: 0,
    };
    let peak = max_finite_abs(samples);
    if peak == 0. || sample_rate == 0 {
        return out;
    }
    let thresh = peak * 0.01;
    let offset = samples
        .iter()
        .position(|&x| {
            let a = x.abs();
            a < f32::INFINITY && a > thresh
        })
        .unwrap_or(0);
    out.trim_offset_samples = offset;
    let src = &samples[offset..];
    let inv_peak = 1.0f32 / peak;
    let plan = plan();
    let scratch_len = plan.fft.get_inplace_scratch_len();
    let mut features = [0f64; DIMENSIONS];
    // Convert one-sided FFT power to time-domain energy (Parseval),
    // compensating for the symmetric Hann window's mean-square gain.
    let scale = 2. * WINDOW as f64 / (FFT as f64 * 0.375 * (WINDOW - 1) as f64);
    let half_scale = 0.5 * scale;
    let sr = sample_rate as u64;
    let rate = RATE as u64;
    let step_idx = (sr / rate) as usize;
    let step_rem = sr % rate;
    let src_limit = src.len() as u64 * rate;

    FFT_WORK.with(|cell| {
        let mut work = cell.borrow_mut();
        let (buf, scratch) = &mut *work;
        if buf.len() != FFT {
            buf.resize(FFT, Complex32::default());
        }
        if scratch.len() < scratch_len {
            scratch.resize(scratch_len, Complex32::default());
        }

        let hann = &plan.hann;
        // Pack pairs of real windows (w_even, w_odd) into real + imaginary lanes
        // of one complex FFT: |X1[k]|^2 + |X2[k]|^2 = 0.5 * (|Z[k]|^2 + |Z[N-k]|^2).
        let mut w_even = 0usize;
        while w_even < WINDOWS {
            let start_even = (w_even * WINDOW) as u64 * sr;
            if start_even >= src_limit {
                break;
            }
            features[2 * BANDS + w_even] = fill_window::<false>(
                buf,
                src,
                hann,
                w_even,
                sample_rate,
                inv_peak,
                step_idx,
                step_rem,
            );

            let w_odd = w_even + 1;
            if w_odd < WINDOWS && ((w_odd * WINDOW) as u64 * sr) < src_limit {
                features[2 * BANDS + w_odd] = fill_window::<true>(
                    buf,
                    src,
                    hann,
                    w_odd,
                    sample_rate,
                    inv_peak,
                    step_idx,
                    step_rem,
                );
            } else {
                for c in &mut buf[..WINDOW] {
                    c.im = 0.0;
                }
            }
            buf[WINDOW..FFT].fill(Complex32::default());

            plan.fft.process_with_scratch(buf, scratch);

            if w_even == 0 {
                for (band, &(lo, hi)) in plan.band_ranges.iter().enumerate() {
                    let mut band_sum = 0.0f64;
                    for bin in lo..hi {
                        let a = buf[bin];
                        let b = buf[FFT - bin];
                        band_sum +=
                            f64::from(a.re * a.re + a.im * a.im + b.re * b.re + b.im * b.im);
                    }
                    let power = band_sum * half_scale;
                    features[band] += power;
                    features[BANDS + band] += power;
                }
            } else {
                for (band, &(lo, hi)) in plan.band_ranges.iter().enumerate() {
                    let mut band_sum = 0.0f64;
                    for bin in lo..hi {
                        let a = buf[bin];
                        let b = buf[FFT - bin];
                        band_sum +=
                            f64::from(a.re * a.re + a.im * a.im + b.re * b.re + b.im * b.im);
                    }
                    features[band] += band_sum * half_scale;
                }
            }

            w_even += 2;
        }
    });

    let total = features.iter().sum::<f64>();
    if total > 0. {
        let compressed = features.map(|x| (x / total).ln_1p());
        let norm = compressed.iter().map(|x| x * x).sum::<f64>().sqrt();
        out.values = compressed.map(|x| (x / norm) as f32);
    }
    out
}

#[inline(always)]
fn dot_90_scalar(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> f32 {
    let mut acc = [0.0f32; 8];
    let mut i = 0;
    while i < 88 {
        acc[0] += a[i] * b[i];
        acc[1] += a[i + 1] * b[i + 1];
        acc[2] += a[i + 2] * b[i + 2];
        acc[3] += a[i + 3] * b[i + 3];
        acc[4] += a[i + 4] * b[i + 4];
        acc[5] += a[i + 5] * b[i + 5];
        acc[6] += a[i + 6] * b[i + 6];
        acc[7] += a[i + 7] * b[i + 7];
        i += 8;
    }
    ((acc[0] + acc[4]) + (acc[1] + acc[5]))
        + ((acc[2] + acc[6]) + (acc[3] + acc[7]))
        + a[88] * b[88]
        + a[89] * b[89]
}

#[inline(always)]
fn dot_and_norm_sq_90_scalar(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> (f32, f32) {
    let mut d = [0.0f32; 8];
    let mut bb = [0.0f32; 8];
    let mut i = 0;
    while i < 88 {
        let y0 = b[i];
        let y1 = b[i + 1];
        let y2 = b[i + 2];
        let y3 = b[i + 3];
        let y4 = b[i + 4];
        let y5 = b[i + 5];
        let y6 = b[i + 6];
        let y7 = b[i + 7];
        d[0] += a[i] * y0;
        d[1] += a[i + 1] * y1;
        d[2] += a[i + 2] * y2;
        d[3] += a[i + 3] * y3;
        d[4] += a[i + 4] * y4;
        d[5] += a[i + 5] * y5;
        d[6] += a[i + 6] * y6;
        d[7] += a[i + 7] * y7;
        bb[0] += y0 * y0;
        bb[1] += y1 * y1;
        bb[2] += y2 * y2;
        bb[3] += y3 * y3;
        bb[4] += y4 * y4;
        bb[5] += y5 * y5;
        bb[6] += y6 * y6;
        bb[7] += y7 * y7;
        i += 8;
    }
    let dot = ((d[0] + d[4]) + (d[1] + d[5]))
        + ((d[2] + d[6]) + (d[3] + d[7]))
        + a[88] * b[88]
        + a[89] * b[89];
    let norm_b = ((bb[0] + bb[4]) + (bb[1] + bb[5]))
        + ((bb[2] + bb[6]) + (bb[3] + bb[7]))
        + b[88] * b[88]
        + b[89] * b[89];
    (dot, norm_b)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_90_avx2(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> f32 {
    use std::arch::x86_64::*;
    let pa = a.as_ptr();
    let pb = b.as_ptr();
    let mut acc0 = _mm256_mul_ps(_mm256_loadu_ps(pa), _mm256_loadu_ps(pb));
    let mut acc1 = _mm256_mul_ps(_mm256_loadu_ps(pa.add(8)), _mm256_loadu_ps(pb.add(8)));
    let mut acc2 = _mm256_mul_ps(_mm256_loadu_ps(pa.add(16)), _mm256_loadu_ps(pb.add(16)));
    let mut acc3 = _mm256_mul_ps(_mm256_loadu_ps(pa.add(24)), _mm256_loadu_ps(pb.add(24)));

    acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(32)), _mm256_loadu_ps(pb.add(32)), acc0);
    acc1 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(40)), _mm256_loadu_ps(pb.add(40)), acc1);
    acc2 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(48)), _mm256_loadu_ps(pb.add(48)), acc2);
    acc3 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(56)), _mm256_loadu_ps(pb.add(56)), acc3);

    acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(64)), _mm256_loadu_ps(pb.add(64)), acc0);
    acc1 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(72)), _mm256_loadu_ps(pb.add(72)), acc1);
    acc2 = _mm256_fmadd_ps(_mm256_loadu_ps(pa.add(80)), _mm256_loadu_ps(pb.add(80)), acc2);

    let sum = _mm256_add_ps(_mm256_add_ps(acc0, acc1), _mm256_add_ps(acc2, acc3));
    let hi = _mm256_extractf128_ps(sum, 1);
    let lo = _mm256_castps256_ps128(sum);
    let v4 = _mm_add_ps(lo, hi);
    let shuf = _mm_movehdup_ps(v4);
    let sums = _mm_add_ps(v4, shuf);
    let shuf2 = _mm_movehl_ps(shuf, sums);
    let total = _mm_cvtss_f32(_mm_add_ss(sums, shuf2));
    total + a[88] * b[88] + a[89] * b[89]
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_and_norm_sq_90_avx2(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> (f32, f32) {
    use std::arch::x86_64::*;
    let pa = a.as_ptr();
    let pb = b.as_ptr();

    let mut d0 = _mm256_setzero_ps();
    let mut d1 = _mm256_setzero_ps();
    let mut b0 = _mm256_setzero_ps();
    let mut b1 = _mm256_setzero_ps();

    let mut i = 0usize;
    while i < 80 {
        let va0 = _mm256_loadu_ps(pa.add(i));
        let vb0 = _mm256_loadu_ps(pb.add(i));
        let va1 = _mm256_loadu_ps(pa.add(i + 8));
        let vb1 = _mm256_loadu_ps(pb.add(i + 8));
        d0 = _mm256_fmadd_ps(va0, vb0, d0);
        b0 = _mm256_fmadd_ps(vb0, vb0, b0);
        d1 = _mm256_fmadd_ps(va1, vb1, d1);
        b1 = _mm256_fmadd_ps(vb1, vb1, b1);
        i += 16;
    }
    let va_last = _mm256_loadu_ps(pa.add(80));
    let vb_last = _mm256_loadu_ps(pb.add(80));
    d0 = _mm256_fmadd_ps(va_last, vb_last, d0);
    b0 = _mm256_fmadd_ps(vb_last, vb_last, b0);

    let dsum = _mm256_add_ps(d0, d1);
    let bsum = _mm256_add_ps(b0, b1);

    let hsum = |v: __m256| -> f32 {
        let hi = _mm256_extractf128_ps(v, 1);
        let lo = _mm256_castps256_ps128(v);
        let v4 = _mm_add_ps(lo, hi);
        let shuf = _mm_movehdup_ps(v4);
        let sums = _mm_add_ps(v4, shuf);
        let shuf2 = _mm_movehl_ps(shuf, sums);
        _mm_cvtss_f32(_mm_add_ss(sums, shuf2))
    };

    let dot = hsum(dsum) + a[88] * b[88] + a[89] * b[89];
    let norm_b = hsum(bsum) + b[88] * b[88] + b[89] * b[89];
    (dot, norm_b)
}

pub fn cosine_similarity(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> f32 {
    let mut d = [0.0f32; 8];
    let mut aa = [0.0f32; 8];
    let mut bb = [0.0f32; 8];
    let mut i = 0;
    while i < 88 {
        for lane in 0..8 {
            let x = a[i + lane];
            let y = b[i + lane];
            d[lane] += x * y;
            aa[lane] += x * x;
            bb[lane] += y * y;
        }
        i += 8;
    }
    let dot = f64::from(
        ((d[0] + d[4]) + (d[1] + d[5]))
            + ((d[2] + d[6]) + (d[3] + d[7]))
            + a[88] * b[88]
            + a[89] * b[89],
    );
    let na = f64::from(
        ((aa[0] + aa[4]) + (aa[1] + aa[5]))
            + ((aa[2] + aa[6]) + (aa[3] + aa[7]))
            + a[88] * a[88]
            + a[89] * a[89],
    );
    let nb = f64::from(
        ((bb[0] + bb[4]) + (bb[1] + bb[5]))
            + ((bb[2] + bb[6]) + (bb[3] + bb[7]))
            + b[88] * b[88]
            + b[89] * b[89],
    );
    let score = dot / (na * nb).sqrt();
    if score.is_finite() {
        score.clamp(-1., 1.) as f32
    } else {
        0.
    }
}

/// Min-heap wrapper: the worst element among the top-k sits at the root
/// (lowest score, or on ties lexicographically largest id).
#[derive(Clone, Copy)]
struct HeapEntry<'a> {
    score: f32,
    id: &'a str,
}

impl PartialEq for HeapEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.score.total_cmp(&other.score) == Ordering::Equal && self.id == other.id
    }
}
impl Eq for HeapEntry<'_> {}

impl Ord for HeapEntry<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.id.cmp(other.id))
    }
}

impl PartialOrd for HeapEntry<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline(always)]
fn push_top_k<'a>(
    heap: &mut BinaryHeap<HeapEntry<'a>>,
    cap: usize,
    threshold: &mut f32,
    score: f32,
    id: &'a str,
) {
    if heap.len() < cap {
        heap.push(HeapEntry { score, id });
        if heap.len() == cap {
            *threshold = heap.peek().unwrap().score;
        }
    } else if score >= *threshold {
        let candidate = HeapEntry { score, id };
        let mut worst = heap.peek_mut().unwrap();
        if candidate < *worst {
            *worst = candidate;
            drop(worst);
            *threshold = heap.peek().unwrap().score;
        }
    }
}

fn finish_heap(heap: BinaryHeap<HeapEntry<'_>>) -> Vec<(String, f32)> {
    let mut top = heap.into_vec();
    top.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(b.id)));
    top.into_iter().map(|e| (e.id.to_owned(), e.score)).collect()
}

#[inline(always)]
fn top_k_similar_impl(
    query: &[f32; DIMENSIONS],
    candidates: &[(&str, [f32; DIMENSIONS])],
    k: usize,
    kernel: impl Fn(&[f32; DIMENSIONS], &[f32; DIMENSIONS]) -> (f32, f32),
) -> Vec<(String, f32)> {
    let qa = f64::from(dot_90_scalar(query, query));
    let query_valid = qa > 0.0 && qa.is_finite();
    let inv_q = if query_valid { 1.0 / qa.sqrt() } else { 0.0 };

    let cap = k.min(candidates.len());
    let mut heap: BinaryHeap<HeapEntry<'_>> = BinaryHeap::with_capacity(cap);
    let mut threshold = f32::NEG_INFINITY;
    let mut thresh_sq_qa = 0.0f64;

    if !query_valid {
        for &(id, _) in candidates {
            push_top_k(&mut heap, cap, &mut threshold, 0.0, id);
        }
        return finish_heap(heap);
    }

    for (id, v) in candidates {
        let (dot, bb) = kernel(query, v);
        // Fast reject once heap is full with a positive threshold:
        // avoids f64::sqrt() and division for >99.9% of candidates.
        if heap.len() == cap && threshold > 0.0 {
            if dot <= 0.0 {
                continue;
            }
            let dot_f64 = f64::from(dot);
            let bb_f64 = f64::from(bb);
            if dot_f64 * dot_f64 < thresh_sq_qa * bb_f64 {
                continue;
            }
        }
        let denom = f64::from(bb).sqrt();
        let s = f64::from(dot) * inv_q / denom;
        let score = if s.is_finite() {
            s.clamp(-1.0, 1.0) as f32
        } else {
            0.0
        };
        let prev_thresh = threshold;
        push_top_k(&mut heap, cap, &mut threshold, score, id);
        if threshold != prev_thresh && threshold > 0.0 {
            let t = f64::from(threshold);
            thresh_sq_qa = t * t * qa * (1.0 - 1e-5);
        }
    }

    finish_heap(heap)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn top_k_similar_avx2(
    query: &[f32; DIMENSIONS],
    candidates: &[(&str, [f32; DIMENSIONS])],
    k: usize,
) -> Vec<(String, f32)> {
    top_k_similar_impl(query, candidates, k, |a, b| dot_and_norm_sq_90_avx2(a, b))
}

pub fn top_k_similar(
    query: &[f32; DIMENSIONS],
    candidates: &[(&str, [f32; DIMENSIONS])],
    k: usize,
) -> Vec<(String, f32)> {
    if k == 0 || candidates.is_empty() {
        return Vec::new();
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: AVX2 and FMA availability verified at runtime.
        return unsafe { top_k_similar_avx2(query, candidates, k) };
    }
    top_k_similar_impl(query, candidates, k, dot_and_norm_sq_90_scalar)
}

#[inline(always)]
fn top_k_similar_unit_impl(
    query: &[f32; DIMENSIONS],
    ids: &[&str],
    vectors: &[[f32; DIMENSIONS]],
    k: usize,
    kernel: impl Fn(&[f32; DIMENSIONS], &[f32; DIMENSIONS]) -> f32,
) -> Vec<(String, f32)> {
    let n = ids.len().min(vectors.len());
    let cap = k.min(n);
    let mut heap: BinaryHeap<HeapEntry<'_>> = BinaryHeap::with_capacity(cap);
    let mut threshold = f32::NEG_INFINITY;

    for idx in 0..n {
        let raw = kernel(query, &vectors[idx]);
        if heap.len() == cap && raw < threshold {
            continue;
        }
        let score = if raw.is_finite() {
            raw.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        push_top_k(&mut heap, cap, &mut threshold, score, ids[idx]);
    }

    finish_heap(heap)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn top_k_similar_unit_avx2(
    query: &[f32; DIMENSIONS],
    ids: &[&str],
    vectors: &[[f32; DIMENSIONS]],
    k: usize,
) -> Vec<(String, f32)> {
    top_k_similar_unit_impl(query, ids, vectors, k, |a, b| dot_90_avx2(a, b))
}

/// Fast top-k scan for pre-normalized unit-length 90-d timbre vectors stored in a
/// contiguous matrix slice. Avoids per-vector norm computation and sqrt/division.
pub fn top_k_similar_unit(
    query: &[f32; DIMENSIONS],
    ids: &[&str],
    vectors: &[[f32; DIMENSIONS]],
    k: usize,
) -> Vec<(String, f32)> {
    let n = ids.len().min(vectors.len());
    if k == 0 || n == 0 {
        return Vec::new();
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: AVX2 and FMA availability verified at runtime.
        return unsafe { top_k_similar_unit_avx2(query, ids, vectors, k) };
    }
    top_k_similar_unit_impl(query, ids, vectors, k, dot_90_scalar)
}
