//! Native Rust EmbeddingGemma 2 (Q4 ONNX) multimodal engine.
//!
//! Runs `onnx-community/embeddinggemma-2-ONNX` (Q4) natively via `ort` + HuggingFace `tokenizers`
//! with zero Python/PyTorch dependency:
//! - Text queries & documents/PDFs (`onnx/model_q4.onnx`)
//! - Images / Design artwork (`onnx/vision_encoder_q4.onnx` -> `onnx/model_q4.onnx`)
//! - 16 kHz Audio (`onnx/audio_encoder_q4.onnx` -> `onnx/model_q4.onnx`)
//!
//! All modalities project into a single shared 768-d unit-normalized embedding space.

use crate::clap::ort_env;
use crate::{NeuralError, Result};
use image::imageops::FilterType;
use image::DynamicImage;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use rustfft::{num_complex::Complex32, FftPlanner};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::PI;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tokenizers::Tokenizer;

pub const GEMMA_DIM: usize = 768;
pub const GEMMA_SPACE_ID: &str = "embeddinggemma-2@768";
pub const GEMMA_MODEL_ID: &str = "embeddinggemma-2-q4";

// Verified directly from onnx-community/embeddinggemma-2-ONNX/tokenizer.json & config.json
const BOS_TOKEN_ID: i64 = 2;
const EOS_TOKEN_ID: i64 = 1;
const BOI_TOKEN_ID: i64 = 255_999;
const IMAGE_TOKEN_ID: i64 = 258_880;
const EOI_TOKEN_ID: i64 = 258_882;
const BOA_TOKEN_ID: i64 = 256_000;
const AUDIO_TOKEN_ID: i64 = 258_881;
const EOA_TOKEN_ID: i64 = 258_883;

// Vision processor constants (Gemma4ImageProcessor)
const PATCH_SIZE: usize = 16;
const POOLING_KERNEL_SIZE: usize = 3;
const MAX_SOFT_TOKENS: usize = 280;
const MAX_PATCHES: usize = MAX_SOFT_TOKENS * POOLING_KERNEL_SIZE * POOLING_KERNEL_SIZE; // 2520
const PATCH_DIM: usize = PATCH_SIZE * PATCH_SIZE * 3; // 768

// Audio feature extractor constants (Gemma4AudioFeatureExtractor)
const GEMMA_AUDIO_SR: u32 = 16_000;
const GEMMA_FRAME_LEN: usize = 320;
const GEMMA_HOP_LEN: usize = 160;
const GEMMA_FFT_LEN: usize = 512;
const GEMMA_N_BINS: usize = GEMMA_FFT_LEN / 2 + 1; // 257
const GEMMA_N_MELS: usize = 128;
const GEMMA_MEL_FLOOR: f64 = 0.001;
const GEMMA_PAD_MULT: usize = 128;
// Cap audio window to 20 seconds on CPU (320k samples -> ~500 audio soft tokens) for responsive indexing.
const GEMMA_MAX_AUDIO_SAMPLES: usize = 16_000 * 20;
const GEMMA_MAX_TEXT_TOKENS: usize = 1024;

struct GemmaAudioBank {
    hann: [f32; GEMMA_FRAME_LEN],
    mel_filters: Vec<f32>, // [GEMMA_N_MELS * GEMMA_N_BINS]
}

fn hz_to_mel_htk(f: f64) -> f64 {
    2595.0 * (1.0 + f / 700.0).log10()
}

fn mel_to_hz_htk(m: f64) -> f64 {
    700.0 * (10.0f64.powf(m / 2595.0) - 1.0)
}

fn gemma_audio_bank() -> &'static GemmaAudioBank {
    static BANK: OnceLock<GemmaAudioBank> = OnceLock::new();
    BANK.get_or_init(|| {
        // Periodic Hann window matching transformers.audio_utils.window_function(320)
        let mut hann = [0.0f32; GEMMA_FRAME_LEN];
        for (i, slot) in hann.iter_mut().enumerate() {
            let phase = 2.0 * PI * (i as f64) / (GEMMA_FRAME_LEN as f64);
            *slot = (0.5 - 0.5 * phase.cos()) as f32;
        }

        // HTK mel filterbank (norm=None, 0..8000 Hz, 128 filters, 257 bins)
        let min_mel = hz_to_mel_htk(0.0);
        let max_mel = hz_to_mel_htk(8000.0);
        let n_pts = GEMMA_N_MELS + 2;
        let mut mel_hz = Vec::with_capacity(n_pts);
        for i in 0..n_pts {
            let m = min_mel + (max_mel - min_mel) * (i as f64) / ((n_pts - 1) as f64);
            mel_hz.push(mel_to_hz_htk(m));
        }

        let nyq = (GEMMA_AUDIO_SR as f64) * 0.5;
        let mut fft_freqs = Vec::with_capacity(GEMMA_N_BINS);
        for k in 0..GEMMA_N_BINS {
            fft_freqs.push(nyq * (k as f64) / ((GEMMA_N_BINS - 1) as f64));
        }

        let mut mel_filters = vec![0.0f32; GEMMA_N_MELS * GEMMA_N_BINS];
        for m in 0..GEMMA_N_MELS {
            let f_left = mel_hz[m];
            let f_center = mel_hz[m + 1];
            let f_right = mel_hz[m + 2];
            let denom_l = (f_center - f_left).max(1e-12);
            let denom_r = (f_right - f_center).max(1e-12);
            let row = &mut mel_filters[m * GEMMA_N_BINS..(m + 1) * GEMMA_N_BINS];
            for (k, &fk) in fft_freqs.iter().enumerate() {
                let up = (fk - f_left) / denom_l;
                let down = (f_right - fk) / denom_r;
                let w = up.min(down).max(0.0);
                row[k] = w as f32;
            }
        }

        GemmaAudioBank { hann, mel_filters }
    })
}

/// Resample mono audio to 16 kHz using linear interpolation with basic low-pass anti-aliasing
/// when downsampling by >= 2x.
pub fn resample_to_16k(samples: &[f32], src_sr: u32) -> Vec<f32> {
    if samples.is_empty() || src_sr == 0 {
        return Vec::new();
    }
    if src_sr == GEMMA_AUDIO_SR {
        return samples.to_vec();
    }
    let ratio = src_sr as f64 / GEMMA_AUDIO_SR as f64;
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    if ratio >= 1.5 {
        // Simple box/triangle anti-aliasing kernel over source neighborhood
        let radius = ratio.ceil() as isize;
        for i in 0..out_len {
            let center = (i as f64) * ratio;
            let c_idx = center.round() as isize;
            let mut acc = 0.0f64;
            let mut wsum = 0.0f64;
            for d in -radius..=radius {
                let idx = c_idx + d;
                if idx >= 0 && (idx as usize) < samples.len() {
                    let dist = ((idx as f64) - center).abs() / ratio;
                    if dist < 1.0 {
                        let w = 1.0 - dist;
                        acc += (samples[idx as usize] as f64) * w;
                        wsum += w;
                    }
                }
            }
            out.push(if wsum > 0.0 { (acc / wsum) as f32 } else { 0.0 });
        }
    } else {
        let last = samples.len() - 1;
        for i in 0..out_len {
            let pos = (i as f64) * ratio;
            let idx = (pos.floor() as usize).min(last);
            let frac = (pos - idx as f64) as f32;
            let s0 = samples[idx];
            let s1 = samples[(idx + 1).min(last)];
            out.push(s0 + (s1 - s0) * frac);
        }
    }
    out
}

/// Select the loudest contiguous window up to `max_len` samples so long tracks focus on active audio.
fn select_active_audio_16k(samples_16k: &[f32], max_len: usize) -> &[f32] {
    if samples_16k.len() <= max_len {
        return samples_16k;
    }
    let step = (GEMMA_AUDIO_SR as usize) * 2;
    let mut best_start = 0usize;
    let mut best_energy = -1.0f64;
    let mut pos = 0usize;
    while pos + max_len <= samples_16k.len() {
        let mut e = 0.0f64;
        for &s in samples_16k[pos..pos + max_len].iter().step_by(8) {
            e += (s as f64) * (s as f64);
        }
        if e > best_energy {
            best_energy = e;
            best_start = pos;
        }
        pos += step;
    }
    &samples_16k[best_start..best_start + max_len]
}

pub struct GemmaAudioFeatures {
    pub num_frames: usize,
    pub input_features: Vec<f32>,      // [1, num_frames, 128]
    pub input_features_mask: Vec<bool>, // [1, num_frames]
}

/// Exact HuggingFace `Gemma4AudioFeatureExtractor` preprocessing in pure Rust.
pub fn extract_gemma_audio_features(mono: &[f32], sample_rate: u32) -> Result<GemmaAudioFeatures> {
    if mono.is_empty() || sample_rate == 0 {
        return Err(NeuralError::InvalidInput("empty audio for EmbeddingGemma 2".into()));
    }
    let resampled = resample_to_16k(mono, sample_rate);
    let active = select_active_audio_16k(&resampled, GEMMA_MAX_AUDIO_SAMPLES);
    if active.len() < GEMMA_FRAME_LEN {
        // Pad very short one-shots up to at least 1 frame + pad multiple
    }

    // Pad right to multiple of 128 (minimum 384 samples so at least 2 valid frames exist)
    let min_len = active.len().max(GEMMA_FRAME_LEN + GEMMA_HOP_LEN);
    let padded_audio_len = ((min_len + GEMMA_PAD_MULT - 1) / GEMMA_PAD_MULT) * GEMMA_PAD_MULT;
    let pad_left = GEMMA_FRAME_LEN / 2; // 160 semicausal left zeros
    let total_len = pad_left + padded_audio_len;

    let mut wave = vec![0.0f32; total_len];
    let mut att_mask = vec![0u8; total_len];
    wave[pad_left..pad_left + active.len()].copy_from_slice(active);
    for m in &mut att_mask[pad_left..pad_left + active.len()] {
        *m = 1;
    }
    // If the clip was shorter than 1 frame, treat the minimum padded region as valid silence
    if active.len() < GEMMA_FRAME_LEN + 1 {
        let valid_end = (pad_left + GEMMA_FRAME_LEN + 1).min(total_len);
        for m in &mut att_mask[pad_left..valid_end] {
            *m = 1;
        }
    }

    let frame_size_unfold = GEMMA_FRAME_LEN + 1;
    if total_len < frame_size_unfold {
        return Err(NeuralError::InvalidInput("audio too short for Gemma4 STFT".into()));
    }
    let num_frames = (total_len - frame_size_unfold) / GEMMA_HOP_LEN + 1;
    let bank = gemma_audio_bank();

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(GEMMA_FFT_LEN);
    let mut buf = vec![Complex32::new(0.0, 0.0); GEMMA_FFT_LEN];
    let mut mag = [0.0f32; GEMMA_N_BINS];

    let mut features = vec![0.0f32; num_frames * GEMMA_N_MELS];
    let mut mask = vec![false; num_frames];

    for f in 0..num_frames {
        let start = f * GEMMA_HOP_LEN;
        let end_idx = start + frame_size_unfold - 1;
        let valid = att_mask[end_idx] != 0;
        mask[f] = valid;
        if !valid {
            // Masked frames are zeroed out matching `speech * mask[..., None]`
            continue;
        }
        for i in 0..GEMMA_FRAME_LEN {
            buf[i] = Complex32::new(wave[start + i] * bank.hann[i], 0.0);
        }
        for slot in &mut buf[GEMMA_FRAME_LEN..GEMMA_FFT_LEN] {
            *slot = Complex32::new(0.0, 0.0);
        }
        fft.process(&mut buf);
        for k in 0..GEMMA_N_BINS {
            mag[k] = buf[k].norm();
        }
        let dst = &mut features[f * GEMMA_N_MELS..(f + 1) * GEMMA_N_MELS];
        for m in 0..GEMMA_N_MELS {
            let row = &bank.mel_filters[m * GEMMA_N_BINS..(m + 1) * GEMMA_N_BINS];
            let mut acc = 0.0f64;
            for k in 0..GEMMA_N_BINS {
                acc += (mag[k] as f64) * (row[k] as f64);
            }
            dst[m] = (acc + GEMMA_MEL_FLOOR).ln() as f32;
        }
    }

    if !mask.iter().any(|&v| v) {
        mask[0] = true;
    }

    Ok(GemmaAudioFeatures {
        num_frames,
        input_features: features,
        input_features_mask: mask,
    })
}

pub struct GemmaImageFeatures {
    pub num_patches_padded: usize,
    pub num_soft_tokens: usize,
    pub pixel_values: Vec<f32>,      // [1, num_patches_padded, 768]
    pub pixel_position_ids: Vec<i64>, // [1, num_patches_padded, 2]
}

fn aspect_ratio_preserving_size(height: u32, width: u32) -> Result<(u32, u32)> {
    if height == 0 || width == 0 {
        return Err(NeuralError::InvalidInput("zero-dimension image".into()));
    }
    let total_px = (height as f64) * (width as f64);
    let target_px = (MAX_PATCHES as f64) * ((PATCH_SIZE * PATCH_SIZE) as f64);
    let factor = (target_px / total_px).sqrt();
    let ideal_h = factor * (height as f64);
    let ideal_w = factor * (width as f64);
    let side_mult = (POOLING_KERNEL_SIZE * PATCH_SIZE) as u32; // 48

    let mut target_h = (ideal_h / side_mult as f64).floor() as u32 * side_mult;
    let mut target_w = (ideal_w / side_mult as f64).floor() as u32 * side_mult;

    let max_side_len = ((MAX_PATCHES / (POOLING_KERNEL_SIZE * POOLING_KERNEL_SIZE)) as u32) * side_mult;
    if target_h == 0 && target_w == 0 {
        target_h = side_mult;
        target_w = side_mult;
    } else if target_h == 0 {
        target_h = side_mult;
        target_w = (((width as f64 / height as f64).floor() as u32).max(1) * side_mult).min(max_side_len);
    } else if target_w == 0 {
        target_w = side_mult;
        target_h = (((height as f64 / width as f64).floor() as u32).max(1) * side_mult).min(max_side_len);
    }

    // Safety guard if extreme rounding ever exceeded MAX_PATCHES
    while (target_h as usize / PATCH_SIZE) * (target_w as usize / PATCH_SIZE) > MAX_PATCHES {
        if target_h >= target_w && target_h > side_mult {
            target_h -= side_mult;
        } else if target_w > side_mult {
            target_w -= side_mult;
        } else {
            break;
        }
    }

    Ok((target_h, target_w))
}

/// Exact HuggingFace `Gemma4ImageProcessor` preprocessing in pure Rust.
pub fn extract_gemma_image_features(img: &DynamicImage) -> Result<GemmaImageFeatures> {
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let (target_h, target_w) = aspect_ratio_preserving_size(h, w)?;

    let resized = if target_w == w && target_h == h {
        rgb
    } else {
        image::imageops::resize(&rgb, target_w, target_h, FilterType::CatmullRom)
    };

    let patch_h = (target_h as usize) / PATCH_SIZE;
    let patch_w = (target_w as usize) / PATCH_SIZE;
    let real_patches = patch_h * patch_w;
    let num_soft_tokens = real_patches / (POOLING_KERNEL_SIZE * POOLING_KERNEL_SIZE);

    // Pad along patch dimension to MAX_PATCHES (2520) with 0.0 pixels and (-1, -1) positions
    let mut pixel_values = vec![0.0f32; MAX_PATCHES * PATCH_DIM];
    let mut pixel_position_ids = vec![-1i64; MAX_PATCHES * 2];

    let raw = resized.as_raw();
    let stride_w = target_w as usize;
    const INV_255: f32 = 1.0 / 255.0;

    for py in 0..patch_h {
        for px in 0..patch_w {
            let patch_idx = py * patch_w + px;
            // Position IDs use meshgrid(arange(patch_w), arange(patch_h), indexing="xy") -> [x, y]
            pixel_position_ids[patch_idx * 2] = px as i64;
            pixel_position_ids[patch_idx * 2 + 1] = py as i64;

            let dst_base = patch_idx * PATCH_DIM;
            let mut off = 0usize;
            for dy in 0..PATCH_SIZE {
                let row_y = py * PATCH_SIZE + dy;
                let row_start = (row_y * stride_w + px * PATCH_SIZE) * 3;
                for dx in 0..PATCH_SIZE {
                    let src = row_start + dx * 3;
                    pixel_values[dst_base + off] = (raw[src] as f32) * INV_255;
                    pixel_values[dst_base + off + 1] = (raw[src + 1] as f32) * INV_255;
                    pixel_values[dst_base + off + 2] = (raw[src + 2] as f32) * INV_255;
                    off += 3;
                }
            }
        }
    }

    Ok(GemmaImageFeatures {
        num_patches_padded: MAX_PATCHES,
        num_soft_tokens,
        pixel_values,
        pixel_position_ids,
    })
}

struct QueryCache768 {
    map: HashMap<String, [f32; GEMMA_DIM]>,
    order: VecDeque<String>,
    cap: usize,
}

impl QueryCache768 {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::with_capacity(cap),
            order: VecDeque::with_capacity(cap),
            cap,
        }
    }

    fn get(&self, key: &str) -> Option<[f32; GEMMA_DIM]> {
        self.map.get(key).copied()
    }

    fn insert(&mut self, key: String, val: [f32; GEMMA_DIM]) {
        if self.map.contains_key(&key) {
            self.map.insert(key, val);
            return;
        }
        if self.order.len() >= self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }
}

pub struct GemmaEngine {
    backbone: Mutex<Session>,
    vision: Mutex<Session>,
    audio: Mutex<Session>,
    tokenizer: Tokenizer,
    query_cache: Mutex<QueryCache768>,
}

impl GemmaEngine {
    /// Load EmbeddingGemma 2 Q4 ONNX sessions and tokenizer from `dir`.
    /// Expected layout:
    /// - `tokenizer.json`
    /// - `onnx/model_q4.onnx` (+ `onnx/model_q4.onnx_data`)
    /// - `onnx/vision_encoder_q4.onnx` (+ `onnx/vision_encoder_q4.onnx_data`)
    /// - `onnx/audio_encoder_q4.onnx` (+ `onnx/audio_encoder_q4.onnx_data`)
    pub fn load(dir: &Path) -> Result<Self> {
        let tok_path = dir.join("tokenizer.json");
        let model_path = dir.join("onnx").join("model_q4.onnx");
        let vision_path = dir.join("onnx").join("vision_encoder_q4.onnx");
        let audio_path = dir.join("onnx").join("audio_encoder_q4.onnx");

        for p in [&tok_path, &model_path, &vision_path, &audio_path] {
            if !p.is_file() {
                return Err(NeuralError::MissingFile(p.display().to_string()));
            }
        }

        let tokenizer = Tokenizer::from_file(&tok_path)
            .map_err(|e| NeuralError::Tokenizer(e.to_string()))?;

        let env = ort_env()?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);

        let load_session = |path: &Path| -> Result<Session> {
            Session::builder(env)
                .map_err(|e| NeuralError::Ort(e.to_string()))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| NeuralError::Ort(e.to_string()))?
                .with_intra_threads(threads)
                .map_err(|e| NeuralError::Ort(e.to_string()))?
                .with_inter_threads(1)
                .map_err(|e| NeuralError::Ort(e.to_string()))?
                .commit_from_file(path)
                .map_err(|e| NeuralError::Ort(e.to_string()))
        };

        let backbone = load_session(&model_path)?;
        let vision = load_session(&vision_path)?;
        let audio = load_session(&audio_path)?;

        Ok(Self {
            backbone: Mutex::new(backbone),
            vision: Mutex::new(vision),
            audio: Mutex::new(audio),
            tokenizer,
            query_cache: Mutex::new(QueryCache768::new(256)),
        })
    }

    fn run_backbone(
        &self,
        input_ids: Vec<i64>,
        image_features: (usize, Vec<f32>),
        video_features: (usize, Vec<f32>),
        audio_features: (usize, Vec<f32>),
    ) -> Result<[f32; GEMMA_DIM]> {
        let seq_len = input_ids.len();
        if seq_len == 0 {
            return Err(NeuralError::InvalidInput("empty token sequence".into()));
        }
        let attention_mask = vec![1i64; seq_len];

        let t_ids = Tensor::from_array(([1usize, seq_len], input_ids))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_mask = Tensor::from_array(([1usize, seq_len], attention_mask))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_img = Tensor::from_array(([image_features.0, 512usize], image_features.1))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_vid = Tensor::from_array(([video_features.0, 512usize], video_features.1))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_aud = Tensor::from_array(([audio_features.0, 512usize], audio_features.1))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let mut sess = self
            .backbone
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let outputs = sess
            .run(ort::inputs![
                "input_ids" => t_ids,
                "attention_mask" => t_mask,
                "image_features" => t_img,
                "video_features" => t_vid,
                "audio_features" => t_aud,
            ])
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let emb_val = outputs
            .get("sentence_embedding")
            .ok_or_else(|| NeuralError::InvalidOutput("missing sentence_embedding output".into()))?;
        let (_shape, data) = emb_val
            .try_extract_tensor::<f32>()
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        if data.len() < GEMMA_DIM {
            return Err(NeuralError::InvalidOutput(format!(
                "expected {GEMMA_DIM} floats in sentence_embedding, got {}",
                data.len()
            )));
        }
        let mut out = [0.0f32; GEMMA_DIM];
        out.copy_from_slice(&data[..GEMMA_DIM]);
        l2_normalize_768(&mut out)?;
        Ok(out)
    }

    fn encode_text_raw(&self, formatted: &str) -> Result<[f32; GEMMA_DIM]> {
        let enc = self
            .tokenizer
            .encode(formatted, true)
            .map_err(|e| NeuralError::Tokenizer(e.to_string()))?;
        let mut ids: Vec<i64> = enc.get_ids().iter().map(|&id| id as i64).collect();
        if ids.is_empty() {
            return Err(NeuralError::InvalidInput("tokenizer produced 0 tokens".into()));
        }
        if ids.len() > GEMMA_MAX_TEXT_TOKENS {
            ids.truncate(GEMMA_MAX_TEXT_TOKENS - 1);
            ids.push(EOS_TOKEN_ID);
        }
        self.run_backbone(ids, (0, Vec::new()), (0, Vec::new()), (0, Vec::new()))
    }

    /// Encode a search query into the 768-d unified space using EmbeddingGemma 2's
    /// official retrieval query prefix (`task: search result | query: {q}`), with LRU caching.
    pub fn encode_query(&self, query: &str) -> Result<[f32; GEMMA_DIM]> {
        let clean = query.trim();
        if clean.is_empty() {
            return Err(NeuralError::InvalidInput("empty query".into()));
        }
        let cache_key = clean.to_ascii_lowercase();
        if let Some(hit) = self
            .query_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&cache_key)
        {
            return Ok(hit);
        }
        let formatted = format!("task: search result | query: {clean}");
        let v = self.encode_text_raw(&formatted)?;
        self.query_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(cache_key, v);
        Ok(v)
    }

    /// Encode a document/PDF/note into the 768-d unified space using EmbeddingGemma 2's
    /// official document prefix (`title: {title} | text: {content}`).
    pub fn encode_document(&self, title: Option<&str>, text: &str) -> Result<[f32; GEMMA_DIM]> {
        let clean_text = text.trim();
        let clean_title = title
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("none");
        if clean_text.is_empty() && clean_title == "none" {
            return Err(NeuralError::InvalidInput("empty document".into()));
        }
        // Cap input character budget before tokenization so huge PDFs stay fast on CPU
        let snippet: String = clean_text.chars().take(4000).collect();
        let formatted = format!("title: {clean_title} | text: {snippet}");
        self.encode_text_raw(&formatted)
    }

    /// Encode an image into the 768-d unified multimodal space (no text prefix, per spec).
    pub fn encode_image(&self, img: &DynamicImage) -> Result<[f32; GEMMA_DIM]> {
        let feats = extract_gemma_image_features(img)?;
        let t_px = Tensor::from_array((
            [1usize, feats.num_patches_padded, PATCH_DIM],
            feats.pixel_values,
        ))
        .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_pos = Tensor::from_array((
            [1usize, feats.num_patches_padded, 2usize],
            feats.pixel_position_ids,
        ))
        .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let (num_tokens, img_emb_flat) = {
            let mut vsess = self.vision.lock().unwrap_or_else(|p| p.into_inner());
            let vout = vsess
                .run(ort::inputs![
                    "pixel_values" => t_px,
                    "pixel_position_ids" => t_pos,
                ])
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let val = vout
                .get("image_features")
                .ok_or_else(|| NeuralError::InvalidOutput("missing image_features output".into()))?;
            let (shape, data) = val
                .try_extract_tensor::<f32>()
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let n_tok = if shape.len() >= 2 {
                shape[0] as usize
            } else {
                feats.num_soft_tokens
            };
            if n_tok == 0 || data.len() < n_tok * 512 {
                return Err(NeuralError::InvalidOutput(format!(
                    "unexpected image_features shape {:?} (len={})",
                    shape,
                    data.len()
                )));
            }
            (n_tok, data[..n_tok * 512].to_vec())
        };

        // Sequence: <bos> <|image> <|image|> * num_tokens <image|> <eos>
        let mut ids = Vec::with_capacity(num_tokens + 4);
        ids.push(BOS_TOKEN_ID);
        ids.push(BOI_TOKEN_ID);
        for _ in 0..num_tokens {
            ids.push(IMAGE_TOKEN_ID);
        }
        ids.push(EOI_TOKEN_ID);
        ids.push(EOS_TOKEN_ID);

        self.run_backbone(ids, (num_tokens, img_emb_flat), (0, Vec::new()), (0, Vec::new()))
    }

    /// Convenience helper to open and embed an image file from disk.
    pub fn encode_image_path(&self, path: &Path) -> Result<[f32; GEMMA_DIM]> {
        let img = image::open(path)
            .map_err(|e| NeuralError::InvalidInput(format!("image decode failed: {e}")))?;
        self.encode_image(&img)
    }

    /// Encode mono audio at any sample rate into the 768-d unified multimodal space.
    pub fn encode_audio(&self, mono: &[f32], sample_rate: u32) -> Result<[f32; GEMMA_DIM]> {
        let feats = extract_gemma_audio_features(mono, sample_rate)?;
        let t_feat = Tensor::from_array((
            [1usize, feats.num_frames, GEMMA_N_MELS],
            feats.input_features,
        ))
        .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let t_mask = Tensor::from_array(([1usize, feats.num_frames], feats.input_features_mask))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let (num_tokens, aud_emb_flat) = {
            let mut asess = self.audio.lock().unwrap_or_else(|p| p.into_inner());
            let aout = asess
                .run(ort::inputs![
                    "input_features" => t_feat,
                    "input_features_mask" => t_mask,
                ])
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let val = aout
                .get("audio_features")
                .ok_or_else(|| NeuralError::InvalidOutput("missing audio_features output".into()))?;
            let (shape, data) = val
                .try_extract_tensor::<f32>()
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let n_tok = if shape.len() >= 2 {
                shape[0] as usize
            } else {
                data.len() / 512
            };
            if n_tok == 0 || data.len() < n_tok * 512 {
                return Err(NeuralError::InvalidOutput(format!(
                    "unexpected audio_features shape {:?} (len={})",
                    shape,
                    data.len()
                )));
            }
            (n_tok, data[..n_tok * 512].to_vec())
        };

        // Sequence: <bos> <|audio> <|audio|> * num_tokens <audio|> <eos>
        let mut ids = Vec::with_capacity(num_tokens + 4);
        ids.push(BOS_TOKEN_ID);
        ids.push(BOA_TOKEN_ID);
        for _ in 0..num_tokens {
            ids.push(AUDIO_TOKEN_ID);
        }
        ids.push(EOA_TOKEN_ID);
        ids.push(EOS_TOKEN_ID);

        self.run_backbone(ids, (0, Vec::new()), (0, Vec::new()), (num_tokens, aud_emb_flat))
    }
}

#[inline]
pub fn cosine_unit_768(a: &[f32; GEMMA_DIM], b: &[f32; GEMMA_DIM]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..GEMMA_DIM {
        sum += a[i] * b[i];
    }
    if sum.is_finite() {
        sum.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

pub fn l2_normalize_768(v: &mut [f32; GEMMA_DIM]) -> Result<()> {
    let mut sum = 0.0f64;
    for &x in v.iter() {
        if !x.is_finite() {
            return Err(NeuralError::InvalidOutput("non-finite 768-d embedding value".into()));
        }
        sum += (x as f64) * (x as f64);
    }
    let norm = sum.sqrt();
    if norm <= 1e-12 {
        return Err(NeuralError::InvalidOutput("zero-norm 768-d embedding".into()));
    }
    let inv = (1.0 / norm) as f32;
    for x in v.iter_mut() {
        *x *= inv;
    }
    Ok(())
}

pub fn encode_vec_bytes_768(v: &[f32; GEMMA_DIM]) -> Vec<u8> {
    let mut out = Vec::with_capacity(GEMMA_DIM * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn decode_vec_bytes_768(bytes: &[u8]) -> Option<[f32; GEMMA_DIM]> {
    if bytes.len() != GEMMA_DIM * 4 {
        return None;
    }
    let mut out = [0.0f32; GEMMA_DIM];
    for (i, chunk) in bytes.chunks_exact(4).enumerate() {
        let val = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !val.is_finite() {
            return None;
        }
        out[i] = val;
    }
    Some(out)
}
