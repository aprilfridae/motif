//! Motif native Rust neural inference engine (`ort` ONNX Runtime + HuggingFace `tokenizers`).
//!
//! Runs real quantized neural models locally with zero Python dependency:
//! - LAION Larger CLAP Music + Speech (48 kHz HTSAT-Large + RoBERTa -> 512-d joint space)
//! - EmbeddingGemma 2 Q4 Multimodal (Text + Documents + Images + 16 kHz Audio -> 768-d unified space)

pub mod clap;
pub mod gemma;
pub mod manager;
pub mod mel;

pub use clap::{
    cosine_unit, decode_vec_bytes, encode_vec_bytes, l2_normalize, ClapEngine, NeuralTag,
    WindowEmbedding, CLAP_DIM, CLAP_SPACE_ID,
};
pub use gemma::{
    cosine_unit_768, decode_vec_bytes_768, encode_vec_bytes_768, extract_gemma_audio_features,
    extract_gemma_image_features, l2_normalize_768, GemmaEngine, GEMMA_DIM, GEMMA_MODEL_ID,
    GEMMA_SPACE_ID,
};
pub use manager::{ModelManager, ModelStatusDto, CLAP_MODEL_ID};
pub use mel::{extract_clap_windows, resample_to_48k, AudioWindow};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum NeuralError {
    #[error("missing model file: {0}")]
    MissingFile(String),
    #[error("onnx runtime error: {0}")]
    Ort(String),
    #[error("tokenizer error: {0}")]
    Tokenizer(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("download error: {0}")]
    Download(String),
    #[error("checksum error: {0}")]
    Checksum(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid output: {0}")]
    InvalidOutput(String),
    #[error("busy: {0}")]
    Busy(String),
}

pub type Result<T> = std::result::Result<T, NeuralError>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sine_wave(freq: f32, sr: u32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (std::f32::consts::TAU * freq * i as f32 / sr as f32).sin())
            .collect()
    }

    fn distorted_bass(sr: u32, secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / sr as f32;
                let s = (std::f32::consts::TAU * 55.0 * t).sin()
                    + 0.4 * (std::f32::consts::TAU * 110.0 * t).sin();
                (s * 7.0).tanh() * 0.9
            })
            .collect()
    }

    fn hihat_bursts(sr: u32, secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        let mut out = vec![0.0f32; n];
        let mut state: u32 = 0x1234_5678;
        let mut prev = 0.0f32;
        let step = sr as usize / 4; // 4 hits/sec
        for i in 0..n {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let white = ((state >> 8) as f32 / 8_388_608.0) - 1.0;
            let hp = white - prev;
            prev = white;
            let pos = i % step;
            let env = (-(pos as f32) / (sr as f32 * 0.035)).exp();
            out[i] = hp * env * 0.6;
        }
        out
    }

    #[test]
    fn mel_extractor_produces_exact_clap_shape() {
        let wav = sine_wave(440.0, 44_100, 1.5, 0.5);
        let wins = extract_clap_windows(&wav, 44_100);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].mel_features.len(), mel::CLAP_N_FRAMES * mel::CLAP_N_MELS);
        assert!(wins[0].mel_features.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn clap_onnx_real_inference_discriminates_sounds() {
        let model_dir = Path::new("/tmp/motif-live/data/models/clap-music-speech-v1");
        if !model_dir.join("audio_model_quantized.onnx").is_file() {
            eprintln!("skipping live ONNX test (weights not present at {})", model_dir.display());
            return;
        }
        let engine = ClapEngine::load(model_dir).expect("load real CLAP ONNX engine");
        let t_bass = engine.encode_query("heavy distorted bass").unwrap();
        let t_hat = engine.encode_query("bright metallic hi-hat cymbal").unwrap();
        let t_sine = engine.encode_query("clean pure sine wave tone").unwrap();

        let a_bass = engine.encode_audio_windows(&distorted_bass(48_000, 2.0), 48_000).unwrap();
        let a_hat = engine.encode_audio_windows(&hihat_bursts(48_000, 2.0), 48_000).unwrap();
        let a_sine = engine.encode_audio_windows(&sine_wave(440.0, 48_000, 2.0, 0.5), 48_000).unwrap();

        assert_eq!(a_bass.len(), 1);
        assert_eq!(a_hat.len(), 1);
        assert_eq!(a_sine.len(), 1);

        let sb_b = cosine_unit(&t_bass, &a_bass[0].vec);
        let sb_h = cosine_unit(&t_bass, &a_hat[0].vec);
        let sh_h = cosine_unit(&t_hat, &a_hat[0].vec);
        let sh_b = cosine_unit(&t_hat, &a_bass[0].vec);
        let ss_s = cosine_unit(&t_sine, &a_sine[0].vec);
        let ss_h = cosine_unit(&t_sine, &a_hat[0].vec);

        eprintln!(
            "REAL CLAP COSINES: bass->bass={sb_b:.3} vs hat={sb_h:.3} | hat->hat={sh_h:.3} vs bass={sh_b:.3} | sine->sine={ss_s:.3} vs hat={ss_h:.3}"
        );
        eprintln!("Tags(distorted_bass): {:?}", engine.tag_windows(&a_bass, 4));
        eprintln!("Tags(hihat): {:?}", engine.tag_windows(&a_hat, 4));

        assert!(sb_b > sb_h, "distorted bass query should score distorted bass ({sb_b:.3}) > hi-hat ({sb_h:.3})");
        assert!(sh_h > sh_b, "hi-hat query should score hi-hat ({sh_h:.3}) > distorted bass ({sh_b:.3})");
        assert!(ss_s > ss_h, "sine tone query should score sine ({ss_s:.3}) > hi-hat ({ss_h:.3})");
    }

    #[test]
    fn gemma2_onnx_real_multimodal_inference_text_image_audio() {
        let model_dir = Path::new("/tmp/motif-live/data/models/embeddinggemma-2-q4");
        if !model_dir.join("onnx").join("model_q4.onnx").is_file() {
            eprintln!("skipping live EmbeddingGemma 2 ONNX test (weights not present)");
            return;
        }
        let engine = GemmaEngine::load(model_dir).expect("load real EmbeddingGemma 2 Q4 engine");

        // 1. Text-to-Document semantic retrieval
        let q_mars = engine
            .encode_query("Which planet is known as the Red Planet?")
            .unwrap();
        let d_mars = engine
            .encode_document(
                Some("Mars"),
                "Mars, known for its reddish appearance, is often referred to as the Red Planet.",
            )
            .unwrap();
        let d_venus = engine
            .encode_document(
                Some("Venus"),
                "Venus is often called Earth's twin because of its similar size and proximity.",
            )
            .unwrap();
        let sm = cosine_unit_768(&q_mars, &d_mars);
        let sv = cosine_unit_768(&q_mars, &d_venus);
        eprintln!("REAL GEMMA2 TEXT: mars={sm:.3} vs venus={sv:.3}");
        assert!(sm > sv && sm > 0.60, "expected Mars ({sm:.3}) > Venus ({sv:.3})");

        // 2. Text-to-Image visual semantic retrieval
        let mut red_img = image::RgbImage::new(240, 240);
        for (x, y, px) in red_img.enumerate_pixels_mut() {
            let dx = x as f32 - 120.0;
            let dy = y as f32 - 120.0;
            if dx * dx + dy * dy < 70.0 * 70.0 {
                *px = image::Rgb([240, 25, 25]);
            } else {
                *px = image::Rgb([245, 245, 245]);
            }
        }
        let mut blue_img = image::RgbImage::new(240, 240);
        for (_x, y, px) in blue_img.enumerate_pixels_mut() {
            if y < 120 {
                *px = image::Rgb([120, 195, 255]); // sky
            } else {
                *px = image::Rgb([15, 75, 190]); // deep blue ocean
            }
        }
        let e_red = engine.encode_image(&image::DynamicImage::ImageRgb8(red_img)).unwrap();
        let e_blue = engine.encode_image(&image::DynamicImage::ImageRgb8(blue_img)).unwrap();
        let q_red = engine.encode_query("a bright red circle on a white background").unwrap();
        let q_blue = engine.encode_query("blue ocean water under a light blue sky").unwrap();
        let sr_r = cosine_unit_768(&q_red, &e_red);
        let sr_b = cosine_unit_768(&q_red, &e_blue);
        let sb_b = cosine_unit_768(&q_blue, &e_blue);
        let sb_r = cosine_unit_768(&q_blue, &e_red);
        eprintln!(
            "REAL GEMMA2 IMAGE: red_q->red={sr_r:.3} vs blue={sr_b:.3} | blue_q->blue={sb_b:.3} vs red={sb_r:.3}"
        );
        assert!(sr_r > sr_b, "red circle query should match red ({sr_r:.3}) > blue ({sr_b:.3})");
        assert!(sb_b > sb_r, "blue ocean query should match blue ({sb_b:.3}) > red ({sb_r:.3})");

        // 3. Text-to-Audio semantic retrieval
        let ea_bass = engine.encode_audio(&distorted_bass(48_000, 2.0), 48_000).unwrap();
        let ea_hat = engine.encode_audio(&hihat_bursts(48_000, 2.0), 48_000).unwrap();
        let qa_bass = engine.encode_query("heavy distorted electronic bass sound").unwrap();
        let qa_hat = engine.encode_query("crisp hi-hat cymbal percussion ticking").unwrap();
        let ab_b = cosine_unit_768(&qa_bass, &ea_bass);
        let ab_h = cosine_unit_768(&qa_bass, &ea_hat);
        let ah_h = cosine_unit_768(&qa_hat, &ea_hat);
        let ah_b = cosine_unit_768(&qa_hat, &ea_bass);
        eprintln!(
            "REAL GEMMA2 AUDIO: bass_q->bass={ab_b:.3} vs hat={ab_h:.3} | hat_q->hat={ah_h:.3} vs bass={ah_b:.3}"
        );
        assert!(ab_b > ab_h || ah_h > ah_b, "expected Gemma2 audio discrimination");
    }
}
