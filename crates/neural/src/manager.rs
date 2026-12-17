//! Model pack download, SHA-256 verification, status reporting, and lazy runtime loading
//! for both LAION Larger CLAP (512-d, 48 kHz audio) and EmbeddingGemma 2 (768-d, unified multimodal).

use crate::clap::{ClapEngine, CLAP_DIM, CLAP_SPACE_ID};
use crate::gemma::{GemmaEngine, GEMMA_DIM, GEMMA_MODEL_ID, GEMMA_SPACE_ID};
use crate::{NeuralError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

pub const CLAP_MODEL_ID: &str = "clap-music-speech-v1";

struct ModelFileSpec {
    filename: &'static str,
    url: &'static str,
    sha256: &'static str,
    size_bytes: u64,
}

const CLAP_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "tokenizer.json",
        url: "https://huggingface.co/Xenova/larger_clap_music_and_speech/resolve/main/tokenizer.json",
        sha256: "dc239041d98de27ffc3975473a1a23e3db4c937b23c138c38bbc66588bd247e5",
        size_bytes: 2_108_629,
    },
    ModelFileSpec {
        filename: "audio_model_quantized.onnx",
        url: "https://huggingface.co/Xenova/larger_clap_music_and_speech/resolve/main/onnx/audio_model_quantized.onnx",
        sha256: "021dd4fb962b4ed20cc3a6730b09e0ccf9f9c49931047032118a3b64828513a6",
        size_bytes: 78_103_498,
    },
    ModelFileSpec {
        filename: "text_model_quantized.onnx",
        url: "https://huggingface.co/Xenova/larger_clap_music_and_speech/resolve/main/onnx/text_model_quantized.onnx",
        sha256: "8f9f29c5f6adee917553d4b3a70729c731c0d18b88efca0ae67c1a1fc278f3b6",
        size_bytes: 126_570_417,
    },
];

const GEMMA_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "tokenizer.json",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/tokenizer.json",
        sha256: "4d777ef5bdc1aa36227abdfb77c3e49e7b9c892d16e1b6bda41c393504828be4",
        size_bytes: 32_170_510,
    },
    ModelFileSpec {
        filename: "onnx/model_q4.onnx",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/model_q4.onnx",
        sha256: "f9eeba97acddf139b8ee2ddf04bc30dceafa88de93fadf74d7644e0d61a477a9",
        size_bytes: 490_742,
    },
    ModelFileSpec {
        filename: "onnx/model_q4.onnx_data",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/model_q4.onnx_data",
        sha256: "c3975f2d1ab7a1878ae31a7d7a9b7804a827aff3800b60dfceafce21cac3df49",
        size_bytes: 174_028_800,
    },
    ModelFileSpec {
        filename: "onnx/vision_encoder_q4.onnx",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/vision_encoder_q4.onnx",
        sha256: "7ea284226d4938f0ad921ab091f1d80a9ca699aa802984ef5cd5eec4f4761d96",
        size_bytes: 159_400,
    },
    ModelFileSpec {
        filename: "onnx/vision_encoder_q4.onnx_data",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/vision_encoder_q4.onnx_data",
        sha256: "0a9d6c927334f152a33dd90874f65d6ea5228999abe6a450d3f7813677fa704c",
        size_bytes: 108_957_696,
    },
    ModelFileSpec {
        filename: "onnx/audio_encoder_q4.onnx",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/audio_encoder_q4.onnx",
        sha256: "c4cce3370e72262280d00293cac038896050a03a8e9a27e10b061ca97510296e",
        size_bytes: 245_543,
    },
    ModelFileSpec {
        filename: "onnx/audio_encoder_q4.onnx_data",
        url: "https://huggingface.co/onnx-community/embeddinggemma-2-ONNX/resolve/main/onnx/audio_encoder_q4.onnx_data",
        sha256: "ba9328e6341360974083085b44b2bba265003bda564740f7c4c23ed9928f17e2",
        size_bytes: 189_075_968,
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStatusDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub modality: String,
    pub space_id: String,
    pub dim: usize,
    pub status: String, // "not_installed" | "downloading" | "loading" | "ready" | "error"
    pub progress: f32,
    pub size_bytes: u64,
    pub downloaded_bytes: u64,
    pub error: Option<String>,
    pub installable: bool,
}

#[derive(Debug, Clone)]
struct InnerState {
    status: String,
    progress: f32,
    downloaded_bytes: u64,
    error: Option<String>,
}

pub struct ModelManager {
    models_root: PathBuf,
    clap_engine: RwLock<Option<Arc<ClapEngine>>>,
    clap_state: Mutex<InnerState>,
    clap_installing: Mutex<bool>,
    gemma_engine: RwLock<Option<Arc<GemmaEngine>>>,
    gemma_state: Mutex<InnerState>,
    gemma_installing: Mutex<bool>,
}

impl ModelManager {
    fn pack_total_bytes(files: &[ModelFileSpec]) -> u64 {
        files.iter().map(|f| f.size_bytes).sum()
    }

    fn files_present(dir: &Path, files: &[ModelFileSpec]) -> bool {
        files.iter().all(|f| {
            fs::metadata(dir.join(f.filename))
                .map(|m| m.is_file() && m.len() > 1024)
                .unwrap_or(false)
        })
    }

    fn init_state(present: bool, total: u64) -> InnerState {
        InnerState {
            status: if present { "loading" } else { "not_installed" }.into(),
            progress: if present { 1.0 } else { 0.0 },
            downloaded_bytes: if present { total } else { 0 },
            error: None,
        }
    }

    pub fn new(models_root: PathBuf) -> Arc<Self> {
        let clap_dir = models_root.join(CLAP_MODEL_ID);
        let gemma_dir = models_root.join(GEMMA_MODEL_ID);
        let clap_present = Self::files_present(&clap_dir, CLAP_FILES);
        let gemma_present = Self::files_present(&gemma_dir, GEMMA_FILES);

        let mgr = Arc::new(Self {
            models_root,
            clap_engine: RwLock::new(None),
            clap_state: Mutex::new(Self::init_state(
                clap_present,
                Self::pack_total_bytes(CLAP_FILES),
            )),
            clap_installing: Mutex::new(false),
            gemma_engine: RwLock::new(None),
            gemma_state: Mutex::new(Self::init_state(
                gemma_present,
                Self::pack_total_bytes(GEMMA_FILES),
            )),
            gemma_installing: Mutex::new(false),
        });

        if clap_present {
            let mgr_bg = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let _ = mgr_bg.load_clap_from_disk();
            });
        }
        if gemma_present {
            let mgr_bg = Arc::clone(&mgr);
            std::thread::spawn(move || {
                let _ = mgr_bg.load_gemma_from_disk();
            });
        }
        mgr
    }

    pub fn new_sync_load(models_root: PathBuf) -> Arc<Self> {
        let clap_dir = models_root.join(CLAP_MODEL_ID);
        let gemma_dir = models_root.join(GEMMA_MODEL_ID);
        let clap_present = Self::files_present(&clap_dir, CLAP_FILES);
        let gemma_present = Self::files_present(&gemma_dir, GEMMA_FILES);

        let mgr = Arc::new(Self {
            models_root,
            clap_engine: RwLock::new(None),
            clap_state: Mutex::new(Self::init_state(
                clap_present,
                Self::pack_total_bytes(CLAP_FILES),
            )),
            clap_installing: Mutex::new(false),
            gemma_engine: RwLock::new(None),
            gemma_state: Mutex::new(Self::init_state(
                gemma_present,
                Self::pack_total_bytes(GEMMA_FILES),
            )),
            gemma_installing: Mutex::new(false),
        });

        if clap_present {
            let _ = mgr.load_clap_from_disk();
        }
        if gemma_present {
            let _ = mgr.load_gemma_from_disk();
        }
        mgr
    }

    fn clap_dir(&self) -> PathBuf {
        self.models_root.join(CLAP_MODEL_ID)
    }

    fn gemma_dir(&self) -> PathBuf {
        self.models_root.join(GEMMA_MODEL_ID)
    }

    pub fn clap(&self) -> Option<Arc<ClapEngine>> {
        self.clap_engine
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn gemma(&self) -> Option<Arc<GemmaEngine>> {
        self.gemma_engine
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn load_clap_from_disk(&self) -> Result<Arc<ClapEngine>> {
        if let Some(existing) = self.clap() {
            return Ok(existing);
        }
        {
            let mut st = self.clap_state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "loading".into();
            st.error = None;
        }
        match ClapEngine::load(&self.clap_dir()) {
            Ok(engine) => {
                let arc = Arc::new(engine);
                *self.clap_engine.write().unwrap_or_else(|p| p.into_inner()) =
                    Some(Arc::clone(&arc));
                let mut st = self.clap_state.lock().unwrap_or_else(|p| p.into_inner());
                st.status = "ready".into();
                st.progress = 1.0;
                st.downloaded_bytes = Self::pack_total_bytes(CLAP_FILES);
                st.error = None;
                Ok(arc)
            }
            Err(err) => {
                let mut st = self.clap_state.lock().unwrap_or_else(|p| p.into_inner());
                st.status = "error".into();
                st.error = Some(err.to_string());
                Err(err)
            }
        }
    }

    pub fn load_gemma_from_disk(&self) -> Result<Arc<GemmaEngine>> {
        if let Some(existing) = self.gemma() {
            return Ok(existing);
        }
        {
            let mut st = self.gemma_state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "loading".into();
            st.error = None;
        }
        match GemmaEngine::load(&self.gemma_dir()) {
            Ok(engine) => {
                let arc = Arc::new(engine);
                *self.gemma_engine.write().unwrap_or_else(|p| p.into_inner()) =
                    Some(Arc::clone(&arc));
                let mut st = self.gemma_state.lock().unwrap_or_else(|p| p.into_inner());
                st.status = "ready".into();
                st.progress = 1.0;
                st.downloaded_bytes = Self::pack_total_bytes(GEMMA_FILES);
                st.error = None;
                Ok(arc)
            }
            Err(err) => {
                let mut st = self.gemma_state.lock().unwrap_or_else(|p| p.into_inner());
                st.status = "error".into();
                st.error = Some(err.to_string());
                Err(err)
            }
        }
    }

    pub fn install_clap_blocking(&self) -> Result<Arc<ClapEngine>> {
        {
            let mut flag = self.clap_installing.lock().unwrap_or_else(|p| p.into_inner());
            if *flag {
                return Err(NeuralError::Busy("CLAP download already in progress".into()));
            }
            *flag = true;
        }
        let res = download_pack(&self.clap_dir(), CLAP_FILES, &self.clap_state)
            .and_then(|_| self.load_clap_from_disk());
        {
            let mut flag = self.clap_installing.lock().unwrap_or_else(|p| p.into_inner());
            *flag = false;
        }
        res
    }

    pub fn install_gemma_blocking(&self) -> Result<Arc<GemmaEngine>> {
        {
            let mut flag = self.gemma_installing.lock().unwrap_or_else(|p| p.into_inner());
            if *flag {
                return Err(NeuralError::Busy(
                    "EmbeddingGemma 2 download already in progress".into(),
                ));
            }
            *flag = true;
        }
        let res = download_pack(&self.gemma_dir(), GEMMA_FILES, &self.gemma_state)
            .and_then(|_| self.load_gemma_from_disk());
        {
            let mut flag = self.gemma_installing.lock().unwrap_or_else(|p| p.into_inner());
            *flag = false;
        }
        res
    }

    pub fn install_model_blocking(&self, id: &str) -> Result<()> {
        match id {
            CLAP_MODEL_ID => self.install_clap_blocking().map(|_| ()),
            GEMMA_MODEL_ID => self.install_gemma_blocking().map(|_| ()),
            other => Err(NeuralError::InvalidInput(format!(
                "unsupported model pack: {other}"
            ))),
        }
    }

    pub fn statuses(&self) -> Vec<ModelStatusDto> {
        let cst = self.clap_state.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let gst = self.gemma_state.lock().unwrap_or_else(|p| p.into_inner()).clone();
        vec![
            ModelStatusDto {
                id: CLAP_MODEL_ID.into(),
                name: "LAION CLAP Music + Speech (ONNX INT8)".into(),
                description: "Real 48 kHz 512-d neural audio-text specialist for natural-language sound, instrument, timbre, genre, and mood search.".into(),
                modality: "audio".into(),
                space_id: CLAP_SPACE_ID.into(),
                dim: CLAP_DIM,
                status: cst.status,
                progress: cst.progress,
                size_bytes: Self::pack_total_bytes(CLAP_FILES),
                downloaded_bytes: cst.downloaded_bytes,
                error: cst.error,
                installable: true,
            },
            ModelStatusDto {
                id: GEMMA_MODEL_ID.into(),
                name: "EmbeddingGemma 2 (Q4 Multimodal)".into(),
                description: "Unified 768-d neural encoder for text, documents/PDFs, images, and 16 kHz audio in one shared semantic space (same family as DigUp).".into(),
                modality: "multimodal".into(),
                space_id: GEMMA_SPACE_ID.into(),
                dim: GEMMA_DIM,
                status: gst.status,
                progress: gst.progress,
                size_bytes: Self::pack_total_bytes(GEMMA_FILES),
                downloaded_bytes: gst.downloaded_bytes,
                error: gst.error,
                installable: true,
            },
        ]
    }
}

fn download_pack(dir: &Path, files: &[ModelFileSpec], state: &Mutex<InnerState>) -> Result<()> {
    fs::create_dir_all(dir)?;
    let total_bytes: u64 = files.iter().map(|f| f.size_bytes).sum();
    let mut completed_bytes = 0u64;

    let client = reqwest::blocking::Client::builder()
        .user_agent("motif-desktop/0.1")
        .timeout(std::time::Duration::from_secs(900))
        .build()
        .map_err(|e| NeuralError::Download(e.to_string()))?;

    for spec in files {
        let target = dir.join(spec.filename);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if verify_file_sha256(&target, spec.sha256).unwrap_or(false) {
            completed_bytes += spec.size_bytes;
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "downloading".into();
            st.downloaded_bytes = completed_bytes;
            st.progress = (completed_bytes as f32 / total_bytes as f32).clamp(0.0, 0.99);
            continue;
        }

        {
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "downloading".into();
            st.error = None;
        }

        let part = target.with_extension("part");
        let mut resp = client
            .get(spec.url)
            .send()
            .map_err(|e| NeuralError::Download(e.to_string()))?;
        if !resp.status().is_success() {
            let msg = format!("HTTP {} downloading {}", resp.status(), spec.filename);
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "error".into();
            st.error = Some(msg.clone());
            return Err(NeuralError::Download(msg));
        }
        let mut out = fs::File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut file_done = 0u64;
        loop {
            let n = resp
                .read(&mut buf)
                .map_err(|e| NeuralError::Download(e.to_string()))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            file_done += n as u64;
            let cur = completed_bytes + file_done;
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            st.downloaded_bytes = cur.min(total_bytes);
            st.progress = (cur as f32 / total_bytes as f32).clamp(0.0, 0.99);
        }
        out.sync_all()?;
        drop(out);

        let got_hash = hex::encode(hasher.finalize());
        if got_hash != spec.sha256 {
            let _ = fs::remove_file(&part);
            let msg = format!("SHA-256 mismatch for {}", spec.filename);
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            st.status = "error".into();
            st.error = Some(msg.clone());
            return Err(NeuralError::Checksum(msg));
        }
        fs::rename(&part, &target)?;
        completed_bytes += spec.size_bytes;
    }

    Ok(())
}

fn verify_file_sha256(path: &Path, expected: &str) -> Result<bool> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()) == expected)
}
