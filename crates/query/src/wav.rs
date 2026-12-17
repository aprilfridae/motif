//! Read-only WAV analysis. The original media remains the audition source.
use hound::{SampleFormat, WavReader};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
};
use thiserror::Error;

/// Limit decoded sample storage to 128 MiB and also bound metadata skips.
pub const MAX_WAV_SAMPLES: u32 = 32 * 1024 * 1024;
pub const MAX_WAV_BYTES: u64 = MAX_WAV_SAMPLES as u64 * 4 + 1024 * 1024;

#[derive(Debug, Error)]
pub enum WavError {
    #[error("cannot open WAV: {0}")]
    Io(#[from] std::io::Error),
    #[error("WAV decode failed: {0}")]
    Decode(#[from] hound::Error),
    #[error("WAV exceeds analysis budget")]
    TooLarge,
    #[error("unsupported WAV format or invalid sample rate")]
    Format,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub bit_depth: u16,
    pub total_frames: u64,
    pub duration_ms: u64,
    /// Ungated mean-square estimate with a finite silence floor, without K weighting.
    pub loudness_lufs_approx: f32,
    pub channel_substituted: bool,
}
#[derive(Debug)]
pub struct DecodedWav {
    pub info: AudioInfo,
    pub mono: Vec<f32>,
}

pub fn decode_wav(path: impl AsRef<Path>) -> Result<DecodedWav, WavError> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_WAV_BYTES {
        return Err(WavError::TooLarge);
    }
    decode_wav_reader(BufReader::new(file))
}

pub fn decode_wav_reader(reader: impl Read) -> Result<DecodedWav, WavError> {
    let mut wav = WavReader::new(reader.take(MAX_WAV_BYTES))?;
    let spec = wav.spec();
    if wav.len() > MAX_WAV_SAMPLES {
        return Err(WavError::TooLarge);
    }
    if spec.sample_rate == 0
        || !matches!(
            (spec.sample_format, spec.bits_per_sample),
            (SampleFormat::Float, 32) | (SampleFormat::Int, 8 | 16 | 24 | 32)
        )
    {
        return Err(WavError::Format);
    }
    let frames = wav.duration() as u64;
    let frames_usize = frames as usize;
    let scale = 2f32.powi(1 - spec.bits_per_sample as i32);
    let (mono, channel_substituted) = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, 16)
            if (spec.channels == 1 || spec.channels == 2)
                && wav.len() as u64 == frames * spec.channels as u64 =>
        {
            let mut inner = wav.into_inner();
            read_pcm16_fast(&mut inner, spec.channels, frames_usize, scale)?
        }
        (SampleFormat::Float, _) => mix::<true>(wav.samples::<f32>(), spec.channels, frames_usize)?,
        (SampleFormat::Int, 16) => mix::<false>(
            wav.samples::<i16>().map(|v| v.map(|x| x as f32 * scale)),
            spec.channels,
            frames_usize,
        )?,
        (SampleFormat::Int, _) => mix::<false>(
            wav.samples::<i32>().map(|v| v.map(|x| x as f32 * scale)),
            spec.channels,
            frames_usize,
        )?,
    };
    let energy = mono
        .iter()
        .map(|&x| {
            let d = f64::from(x);
            d * d
        })
        .sum::<f64>()
        / frames.max(1) as f64;
    let info = AudioInfo {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        bit_depth: spec.bits_per_sample,
        total_frames: frames,
        duration_ms: frames * 1000 / spec.sample_rate as u64,
        loudness_lufs_approx: (-0.691 + 10. * energy.max(1e-12).log10()) as f32,
        channel_substituted,
    };
    Ok(DecodedWav { mono, info })
}

fn read_pcm16_fast(
    reader: &mut impl Read,
    channels: u16,
    frames: usize,
    scale: f32,
) -> Result<(Vec<f32>, bool), WavError> {
    const CHUNK_BYTES: usize = 16384; // multiple of 4 (stereo frame size)
    let mut buf = [0u8; CHUNK_BYTES];

    if channels == 1 {
        let mut mono = Vec::with_capacity(frames);
        let mut rem_frames = frames;
        while rem_frames > 0 {
            let take = rem_frames.min(CHUNK_BYTES / 2);
            let slice = &mut buf[..take * 2];
            reader.read_exact(slice)?;
            for pair in slice.chunks_exact(2) {
                let s = i16::from_le_bytes([pair[0], pair[1]]);
                mono.push(s as f32 * scale);
            }
            rem_frames -= take;
        }
        return Ok((mono, false));
    }

    // channels == 2
    let mut mono = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    let (mut left_power, mut right_power, mut mixed_power) = (0.0f64, 0.0f64, 0.0f64);
    let mut rem_frames = frames;
    while rem_frames > 0 {
        let take = rem_frames.min(CHUNK_BYTES / 4);
        let slice = &mut buf[..take * 4];
        reader.read_exact(slice)?;
        for quad in slice.chunks_exact(4) {
            let l = i16::from_le_bytes([quad[0], quad[1]]) as f32 * scale;
            let r = i16::from_le_bytes([quad[2], quad[3]]) as f32 * scale;
            mono.push(l);
            right.push(r);
            let lf = f64::from(l);
            let rf = f64::from(r);
            left_power += lf * lf;
            right_power += rf * rf;
            let m = (lf + rf) * 0.5;
            mixed_power += m * m;
        }
        rem_frames -= take;
    }
    if mixed_power < (0.15_f64 * 0.15_f64) * left_power.max(right_power) {
        return Ok((
            if right_power > left_power {
                right
            } else {
                mono
            },
            true,
        ));
    }
    for (l, r) in mono.iter_mut().zip(right) {
        *l = *l * 0.5 + r * 0.5;
    }
    Ok((mono, false))
}

#[inline(always)]
fn sanitize<const CHECK_FINITE: bool>(sample: f32) -> f32 {
    if CHECK_FINITE && !sample.is_finite() {
        0.0
    } else {
        sample
    }
}

fn mix<const CHECK_FINITE: bool>(
    mut samples: impl Iterator<Item = hound::Result<f32>>,
    channels: u16,
    frames: usize,
) -> hound::Result<(Vec<f32>, bool)> {
    if channels == 1 {
        let mut mono = Vec::with_capacity(frames);
        for sample in samples {
            mono.push(sanitize::<CHECK_FINITE>(sample?));
        }
        return Ok((mono, false));
    }
    if channels == 2 {
        let mut mono = Vec::with_capacity(frames);
        let mut right = Vec::with_capacity(frames);
        let (mut left_power, mut right_power, mut mixed_power) = (0.0f64, 0.0f64, 0.0f64);
        // Hound validates complete frames. Retain both sides only for stereo,
        // where the global RMS decision must precede the final mix.
        while let Some(l_res) = samples.next() {
            let l = sanitize::<CHECK_FINITE>(l_res?);
            mono.push(l);
            let lf = f64::from(l);
            left_power += lf * lf;
            if let Some(r_res) = samples.next() {
                let r = sanitize::<CHECK_FINITE>(r_res?);
                right.push(r);
                let rf = f64::from(r);
                right_power += rf * rf;
                let m = (lf + rf) * 0.5;
                mixed_power += m * m;
            }
        }
        // The common frame count cancels when comparing squared RMS.
        if mixed_power < (0.15_f64 * 0.15_f64) * left_power.max(right_power) {
            return Ok((
                if right_power > left_power {
                    right
                } else {
                    mono
                },
                true,
            ));
        }
        for (l, r) in mono.iter_mut().zip(right) {
            *l = *l * 0.5 + r * 0.5;
        }
        return Ok((mono, false));
    }

    let ch_count = channels as usize;
    let ch_f64 = channels as f64;
    let mut mono = Vec::with_capacity(frames);
    let mut sum = 0.0f64;
    let mut ch = 0usize;
    for sample in samples {
        let x = sanitize::<CHECK_FINITE>(sample?);
        sum += f64::from(x);
        ch += 1;
        if ch == ch_count {
            mono.push((sum / ch_f64) as f32);
            sum = 0.0;
            ch = 0;
        }
    }
    Ok((mono, false))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeakPyramid {
    pub bars_64: Vec<f32>,
    pub bars_200: Vec<f32>,
    pub bars_600: Vec<f32>,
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
fn fill_peak_bars(mono: &[f32], bars: &mut [f32]) -> f32 {
    let n = mono.len() as u64;
    let b = bars.len() as u64;
    let mut peak = 0.0f32;
    let mut start = 0usize;
    for (k, slot) in bars.iter_mut().enumerate() {
        let end = (((k as u64 + 1) * n + b - 1) / b) as usize;
        if start < end {
            let m = max_finite_abs(&mono[start..end]);
            *slot = m;
            if m > peak {
                peak = m;
            }
            start = end;
        }
    }
    peak
}

/// Independent grids: frame i belongs to floor(i * bars / frames).
/// Empty bins stay at zero. All levels share the same absolute peak.
pub fn peak_pyramid(mono: &[f32]) -> PeakPyramid {
    let mut a = vec![0f32; 64];
    let mut b = vec![0f32; 200];
    let mut c = vec![0f32; 600];
    if mono.is_empty() {
        return PeakPyramid {
            bars_64: a,
            bars_200: b,
            bars_600: c,
        };
    }
    let peak = fill_peak_bars(mono, &mut c);
    // Exact identity: floor(floor(i * 600 / N) / 3) == floor(i * 200 / N).
    for (dst, chunk) in b.iter_mut().zip(c.chunks_exact(3)) {
        *dst = chunk[0].max(chunk[1]).max(chunk[2]);
    }
    fill_peak_bars(mono, &mut a);
    if peak > 0. {
        for x in a.iter_mut().chain(&mut b).chain(&mut c) {
            *x /= peak;
        }
    }
    PeakPyramid {
        bars_64: a,
        bars_200: b,
        bars_600: c,
    }
}
