//! Native Rust LAION CLAP (larger_clap_music_and_speech) ONNX Runtime engine.
//!
//! Runs both `audio_model_quantized.onnx` (HTSAT-Large -> 512-d) and
//! `text_model_quantized.onnx` (RoBERTa -> 512-d) natively via `ort`,
//! with zero Python/PyTorch dependency, LRU query embedding caching,
//! and precomputed zero-shot neural music/sound tag prototypes.

use crate::mel::{extract_clap_windows, CLAP_N_FRAMES, CLAP_N_MELS};
use crate::{NeuralError, Result};
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tokenizers::Tokenizer;

pub(crate) fn ort_env() -> Result<&'static Environment> {
    static ENV: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
    let res = ENV.get_or_init(|| {
        ort::init()
            .with_name("motif")
            .build()
            .map_err(|e| e.to_string())
    });
    res.as_ref().map_err(|e| NeuralError::Ort(e.clone()))
}

pub const CLAP_DIM: usize = 512;
pub const CLAP_SPACE_ID: &str = "clap-music-speech-v1@512";

#[derive(Debug, Clone)]
pub struct WindowEmbedding {
    pub window_idx: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub vec: [f32; CLAP_DIM],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuralTag {
    pub label: String,
    pub score: f32,
}

/// Curated bank of producer / music / audio concepts for zero-shot neural auto-tagging.
/// Each entry is `(display_tag, prompt_text_for_clap)`.
const ZERO_SHOT_TAGS: &[(&str, &str)] = &[
    ("distorted bass", "heavy distorted 808 bass guitar overdrive"),
    ("clean sub bass", "clean deep smooth sub bass sine wave"),
    ("808 bass", "hip hop 808 sub bass boom"),
    ("kick drum", "punchy bass kick drum hit"),
    ("snare drum", "crisp snare drum hit"),
    ("hi-hat", "bright metallic hi-hat cymbal tick"),
    ("drum loop", "rhythmic drum kit beat percussion loop"),
    ("acoustic guitar", "acoustic guitar strumming chords"),
    ("electric guitar", "electric guitar riff playing"),
    ("distorted guitar", "heavy distorted rock metal electric guitar"),
    ("piano", "acoustic grand piano playing melody chords"),
    ("electric piano", "warm rhodes electric piano keys"),
    ("synth pad", "warm atmospheric synthesizer pad drone"),
    ("synth lead", "bright electronic synthesizer lead melody"),
    ("strings", "orchestral violin cello strings section"),
    ("brass", "trumpet saxophone brass horn section"),
    ("flute", "flute woodwind melody playing"),
    ("male vocals", "male singer singing vocals"),
    ("female vocals", "female singer singing vocals"),
    ("rap vocals", "hip hop rap vocal rapping"),
    ("choir", "choir vocal harmony singing"),
    ("spoken voice", "human speech talking voice dialogue"),
    ("ambient", "ambient atmospheric soundscape drone"),
    ("lo-fi", "lo-fi dusty vintage warm tape music"),
    ("trap beat", "trap hip hop beat with 808 and hi-hats"),
    ("electronic", "electronic dance house techno music"),
    ("rock", "rock band drums bass electric guitar"),
    ("jazz", "jazz music swing piano bass saxophone"),
    ("classical", "classical orchestral symphony music"),
    ("cinematic", "epic cinematic movie soundtrack trailer"),
    ("sound effect", "sound effect foley riser impact transition"),
    ("nature ambience", "rain wind water nature ambient sound"),
    ("dark moody", "dark moody eerie ominous minor atmosphere"),
    ("bright uplifting", "bright happy uplifting major melody"),
    ("aggressive heavy", "aggressive heavy intense loud music"),
    ("chill mellow", "calm chill relaxing mellow soft music"),
];

struct QueryCache {
    map: HashMap<String, [f32; CLAP_DIM]>,
    order: VecDeque<String>,
    cap: usize,
}

impl QueryCache {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::with_capacity(cap),
            order: VecDeque::with_capacity(cap),
            cap,
        }
    }

    fn get(&self, key: &str) -> Option<[f32; CLAP_DIM]> {
        self.map.get(key).copied()
    }

    fn insert(&mut self, key: String, val: [f32; CLAP_DIM]) {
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

pub struct ClapEngine {
    audio_session: Mutex<Session>,
    text_session: Mutex<Session>,
    tokenizer: Tokenizer,
    query_cache: Mutex<QueryCache>,
    tag_prototypes: Vec<(String, [f32; CLAP_DIM])>,
}

impl ClapEngine {
    pub fn load(model_dir: &Path) -> Result<Self> {
        let audio_path = model_dir.join("audio_model_quantized.onnx");
        let text_path = model_dir.join("text_model_quantized.onnx");
        let tok_path = model_dir.join("tokenizer.json");

        for p in [&audio_path, &text_path, &tok_path] {
            if !p.is_file() {
                return Err(NeuralError::MissingFile(p.display().to_string()));
            }
        }

        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);

        let env = ort_env()?;
        let audio_session = Session::builder(env)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .with_intra_threads(threads)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .commit_from_file(&audio_path)
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let text_session = Session::builder(env)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .with_intra_threads(threads)
            .map_err(|e| NeuralError::Ort(e.to_string()))?
            .commit_from_file(&text_path)
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let tokenizer = Tokenizer::from_file(&tok_path)
            .map_err(|e| NeuralError::Tokenizer(e.to_string()))?;

        let mut engine = Self {
            audio_session: Mutex::new(audio_session),
            text_session: Mutex::new(text_session),
            tokenizer,
            query_cache: Mutex::new(QueryCache::new(256)),
            tag_prototypes: Vec::new(),
        };

        // Precompute zero-shot tag prototypes once at startup (~200 ms total).
        let mut protos = Vec::with_capacity(ZERO_SHOT_TAGS.len());
        for &(label, prompt) in ZERO_SHOT_TAGS {
            if let Ok(vec) = engine.encode_text_raw(prompt) {
                protos.push((label.to_string(), vec));
            }
        }
        engine.tag_prototypes = protos;
        Ok(engine)
    }

    fn encode_text_raw(&self, text: &str) -> Result<[f32; CLAP_DIM]> {
        let cleaned = text.trim();
        if cleaned.is_empty() {
            return Err(NeuralError::InvalidInput("empty text query".into()));
        }
        let encoding = self
            .tokenizer
            .encode(cleaned, true)
            .map_err(|e| NeuralError::Tokenizer(e.to_string()))?;
        let ids: Vec<i64> = encoding
            .get_ids()
            .iter()
            .take(77)
            .map(|&id| id as i64)
            .collect();
        if ids.is_empty() {
            return Err(NeuralError::InvalidInput("tokenizer produced 0 tokens".into()));
        }
        let seq_len = ids.len();
        let input_tensor = Tensor::<i64>::from_array(([1usize, seq_len], ids))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;

        let mut session = self
            .text_session
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let outputs = session
            .run(ort::inputs!["input_ids" => input_tensor])
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        let (_, slice) = outputs["text_embeds"]
            .try_extract_tensor::<f32>()
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
        if slice.len() < CLAP_DIM {
            return Err(NeuralError::InvalidOutput(format!(
                "expected {CLAP_DIM} floats, got {}",
                slice.len()
            )));
        }
        let mut vec = [0.0f32; CLAP_DIM];
        vec.copy_from_slice(&slice[..CLAP_DIM]);
        l2_normalize(&mut vec)?;
        Ok(vec)
    }

    /// Encodes a search query string into a unit-normalized 512-d CLAP embedding
    /// (with LRU caching). For short 1-3 word queries, averages raw + `"sound of <q>"`
    /// to reduce CLAP's caption-style domain gap.
    pub fn encode_query(&self, query: &str) -> Result<[f32; CLAP_DIM]> {
        let norm_key = query.trim().to_ascii_lowercase();
        if norm_key.is_empty() {
            return Err(NeuralError::InvalidInput("empty query".into()));
        }
        {
            let cache = self.query_cache.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(hit) = cache.get(&norm_key) {
                return Ok(hit);
            }
        }

        let words = norm_key.split_whitespace().count();
        let vec = if words <= 3 {
            let v1 = self.encode_text_raw(&norm_key)?;
            let prompted = format!("a sound of {norm_key}");
            if let Ok(v2) = self.encode_text_raw(&prompted) {
                let mut avg = [0.0f32; CLAP_DIM];
                for i in 0..CLAP_DIM {
                    avg[i] = 0.55 * v1[i] + 0.45 * v2[i];
                }
                l2_normalize(&mut avg)?;
                avg
            } else {
                v1
            }
        } else {
            self.encode_text_raw(&norm_key)?
        };

        let mut cache = self.query_cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.insert(norm_key, vec);
        Ok(vec)
    }

    /// Encodes mono PCM audio into 1..=3 unit-normalized 512-d CLAP window embeddings.
    pub fn encode_audio_windows(
        &self,
        mono: &[f32],
        sample_rate: u32,
    ) -> Result<Vec<WindowEmbedding>> {
        let windows = extract_clap_windows(mono, sample_rate);
        if windows.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(windows.len());
        let mut session = self
            .audio_session
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for w in windows {
            let tensor = Tensor::<f32>::from_array((
                [1usize, 1usize, CLAP_N_FRAMES, CLAP_N_MELS],
                w.mel_features,
            ))
            .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let outputs = session
                .run(ort::inputs!["input_features" => tensor])
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            let (_, slice) = outputs["audio_embeds"]
                .try_extract_tensor::<f32>()
                .map_err(|e| NeuralError::Ort(e.to_string()))?;
            if slice.len() < CLAP_DIM {
                return Err(NeuralError::InvalidOutput(format!(
                    "expected {CLAP_DIM} floats, got {}",
                    slice.len()
                )));
            }
            let mut vec = [0.0f32; CLAP_DIM];
            vec.copy_from_slice(&slice[..CLAP_DIM]);
            l2_normalize(&mut vec)?;
            out.push(WindowEmbedding {
                window_idx: w.window_idx,
                start_ms: w.start_ms,
                end_ms: w.end_ms,
                vec,
            });
        }
        Ok(out)
    }

    /// Computes zero-shot neural audio tags from window embeddings (max similarity across windows).
    pub fn tag_windows(&self, windows: &[WindowEmbedding], top_k: usize) -> Vec<NeuralTag> {
        if windows.is_empty() || self.tag_prototypes.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(String, f32)> = self
            .tag_prototypes
            .iter()
            .map(|(label, proto)| {
                let best = windows
                    .iter()
                    .map(|w| cosine_unit(&w.vec, proto))
                    .fold(f32::NEG_INFINITY, f32::max);
                (label.clone(), best)
            })
            .filter(|(_, s)| *s >= 0.20)
            .collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(top_k);
        scored
            .into_iter()
            .map(|(label, score)| NeuralTag { label, score })
            .collect()
    }
}

#[inline]
pub fn cosine_unit(a: &[f32; CLAP_DIM], b: &[f32; CLAP_DIM]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..CLAP_DIM {
        sum += a[i] * b[i];
    }
    if sum.is_finite() {
        sum.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

pub fn l2_normalize(v: &mut [f32; CLAP_DIM]) -> Result<()> {
    let mut sum = 0.0f64;
    for &x in v.iter() {
        if !x.is_finite() {
            return Err(NeuralError::InvalidOutput("non-finite embedding value".into()));
        }
        sum += (x as f64) * (x as f64);
    }
    let norm = sum.sqrt();
    if norm <= 1e-12 {
        return Err(NeuralError::InvalidOutput("zero-norm embedding".into()));
    }
    let inv = (1.0 / norm) as f32;
    for x in v.iter_mut() {
        *x *= inv;
    }
    Ok(())
}

pub fn encode_vec_bytes(v: &[f32; CLAP_DIM]) -> Vec<u8> {
    let mut out = Vec::with_capacity(CLAP_DIM * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn decode_vec_bytes(bytes: &[u8]) -> Option<[f32; CLAP_DIM]> {
    if bytes.len() != CLAP_DIM * 4 {
        return None;
    }
    let mut out = [0.0f32; CLAP_DIM];
    for (i, chunk) in bytes.chunks_exact(4).enumerate() {
        let val = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !val.is_finite() {
            return None;
        }
        out[i] = val;
    }
    Some(out)
}
