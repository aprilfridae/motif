//! Universal pure-Rust audio decoding, metadata/lyric extraction, and WAV fallback encoding.
use crate::wav::{decode_wav, AudioInfo};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::probe::Hint;
use symphonia::core::meta::{MetadataOptions, StandardTagKey, Tag, Value};
use thiserror::Error;

/// Analysis sample budget (128 MiB of f32 mono audio).
pub const MAX_ANALYSIS_SAMPLES: usize = 32 * 1024 * 1024;
/// Refuse files larger than 512 MiB before decoding.
pub const MAX_AUDIO_BYTES: u64 = 512 * 1024 * 1024;

/// Audio and MIDI file extensions accepted by the catalog and decoders.
/// Video containers (`mp4`, `webm`) are intentionally excluded so callers
/// classify them as video rather than audio.
pub const SUPPORTED_AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "flac", "mp3", "m4a", "aac", "ogg", "oga", "opus", "aif", "aiff", "aifc", "caf",
    "alac", "wma", "mid", "midi",
];

/// Case-insensitive check against [`SUPPORTED_AUDIO_EXTENSIONS`].
pub fn is_supported_audio_ext(ext: &str) -> bool {
    let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    SUPPORTED_AUDIO_EXTENSIONS.contains(&cleaned.as_str())
}

/// Formats Symphonia or hound actually decode to PCM samples. Container and
/// non-PCM formats (e.g. `opus`, `wma`, `midi`, `mp4`, `webm`) return false.
pub fn is_decodable_audio_ext(ext: &str) -> bool {
    let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    matches!(
        cleaned.as_str(),
        "wav" | "flac" | "mp3" | "m4a" | "aac" | "ogg" | "oga" | "aif" | "aiff" | "aifc"
            | "caf" | "alac"
    )
}

#[derive(Debug, Error)]
pub enum AudioDecodeError {
    #[error("cannot open audio: {0}")]
    Io(#[from] std::io::Error),
    #[error("audio exceeds analysis budget")]
    TooLarge,
    #[error("unsupported or unreadable audio format: {0}")]
    Format(String),
    #[error("audio decode failed: {0}")]
    Decode(String),
    #[error("no decodable audio track")]
    NoTrack,
    #[error("invalid audio parameters")]
    InvalidParams,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EmbeddedAudioMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub comment: Option<String>,
    pub lyrics: Vec<String>,
    pub bpm: Option<f64>,
    pub musical_key: Option<String>,
    pub year: Option<String>,
    pub extra_tags: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct DecodedAudio {
    pub info: AudioInfo,
    pub mono: Vec<f32>,
    pub stereo_width: Option<f32>,
    pub meta: EmbeddedAudioMeta,
}

/// Decode any supported audio file into bounded mono analysis samples plus metadata.
pub fn decode_audio_any(path: impl AsRef<Path>) -> Result<DecodedAudio, AudioDecodeError> {
    let path = path.as_ref();
    let file_len = std::fs::metadata(path)?.len();
    if file_len > MAX_AUDIO_BYTES {
        return Err(AudioDecodeError::TooLarge);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut meta = EmbeddedAudioMeta::default();

    if ext == "wav" {
        match decode_wav(path) {
            Ok(decoded) => {
                let info = decoded.info;
                let mono = decoded.mono;
                let stereo_width = if info.channels >= 2 {
                    Some(wav_stereo_width(path, info.channels).unwrap_or(0.0))
                } else {
                    None
                };
                scan_container_metadata(path, &ext, &mut meta);
                return Ok(DecodedAudio {
                    info,
                    mono,
                    stereo_width,
                    meta,
                });
            }
            Err(_) => {
                // Non-standard / extensible / ADPCM WAV: fall through to Symphonia.
            }
        }
    }

    let inner = catch_unwind(AssertUnwindSafe(|| {
        decode_with_symphonia(path, &ext, &mut meta)
    }));
    let (info, mono, stereo_width) = match inner {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(AudioDecodeError::Decode("decoder panicked".into())),
    };
    scan_container_metadata(path, &ext, &mut meta);
    Ok(DecodedAudio {
        info,
        mono,
        stereo_width,
        meta,
    })
}

/// Encode mono f32 samples as a 16-bit PCM RIFF/WAVE byte buffer.
pub fn encode_mono_to_wav_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let sr = sample_rate.max(1);
    let data_len = (samples.len() as u64).saturating_mul(2).min(u32::MAX as u64) as u32;
    let cap = 44usize + data_len as usize;
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sr.to_le_bytes());
    out.extend_from_slice(&(sr.saturating_mul(2)).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = if s.is_finite() {
            (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn decode_with_symphonia(
    path: &Path,
    ext: &str,
    meta: &mut EmbeddedAudioMeta,
) -> Result<(AudioInfo, Vec<f32>, Option<f32>), AudioDecodeError> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if !ext.is_empty() {
        hint.with_extension(ext);
    }
    let fmt_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let meta_opts = MetadataOptions::default();

    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &fmt_opts, &meta_opts)
        .map_err(|e| AudioDecodeError::Format(e.to_string()))?;

    if let Some(md) = probed.metadata.get() {
        if let Some(rev) = md.current() {
            extract_symphonia_tags(rev.tags(), meta);
        }
    }

    let mut format = probed.format;
    if format.tracks().is_empty() {
        return Err(AudioDecodeError::NoTrack);
    }
    {
        let mut md = format.metadata();
        if let Some(rev) = md.skip_to_latest() {
            extract_symphonia_tags(rev.tags(), meta);
        }
    }

    let track = format
        .tracks()
        .iter()
        .find(|t| {
            t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some()
        })
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .or_else(|| format.default_track())
        .cloned()
        .ok_or(AudioDecodeError::NoTrack)?;

    let track_id = track.id;
    let container_total_frames = track.codec_params.n_frames;
    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(0);
    let bit_depth = track
        .codec_params
        .bits_per_sample
        .or(track.codec_params.bits_per_coded_sample)
        .unwrap_or(16)
        .min(u16::MAX as u32) as u16;
    let bit_depth = if bit_depth == 0 { 16 } else { bit_depth };

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| AudioDecodeError::Format(e.to_string()))?;

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    // For stereo, `left` keeps L until the global cancellation decision; `right` holds R.
    let mut left: Vec<f32> = Vec::new();
    let mut right: Vec<f32> = Vec::new();
    let (mut left_power, mut right_power, mut mixed_power) = (0.0f64, 0.0f64, 0.0f64);
    let (mut sum_sq, mut diff_sq) = (0.0f64, 0.0f64);
    let mut had_frames = false;
    let mut decode_errors = 0usize;

    loop {
        if left.len() >= MAX_ANALYSIS_SAMPLES {
            break;
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(SymphoniaError::DecodeError(_)) => {
                decode_errors += 1;
                if decode_errors > 4096 {
                    break;
                }
                continue;
            }
            Err(e) => return Err(AudioDecodeError::Decode(e.to_string())),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => {
                decode_errors += 1;
                if decode_errors > 100_000 {
                    break;
                }
                continue;
            }
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(e) => return Err(AudioDecodeError::Decode(e.to_string())),
        };

        let spec = *decoded.spec();
        let nch = spec.channels.count().max(1);
        if sample_rate == 0 {
            sample_rate = spec.rate;
        }
        if channels == 0 {
            channels = nch;
        }
        let capacity = decoded.capacity().max(decoded.frames());
        let need = capacity.saturating_mul(nch);
        if sample_buf.as_ref().map_or(true, |b| b.capacity() < need) {
            sample_buf = Some(SampleBuffer::<f32>::new(capacity as u64, spec));
        }
        let sb = sample_buf.as_mut().expect("sample buffer initialized");
        sb.copy_interleaved_ref(decoded);
        let samples = sb.samples();
        let pkt_frames = samples.len() / nch;
        let remaining = MAX_ANALYSIS_SAMPLES.saturating_sub(left.len());
        let take = pkt_frames.min(remaining);
        if take == 0 {
            continue;
        }
        had_frames = true;

        if nch == 1 {
            for &v in &samples[..take] {
                left.push(if v.is_finite() { v } else { 0.0 });
            }
        } else if nch == 2 {
            left.reserve(take);
            right.reserve(take);
            for frame in samples[..take * 2].chunks_exact(2) {
                let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
                let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
                left.push(l);
                right.push(r);
                let lf = f64::from(l);
                let rf = f64::from(r);
                let m = (lf + rf) * 0.5;
                left_power += lf * lf;
                right_power += rf * rf;
                mixed_power += m * m;
                let s = lf + rf;
                let d = lf - rf;
                sum_sq += s * s;
                diff_sq += d * d;
            }
        } else {
            left.reserve(take);
            for frame in samples[..take * nch].chunks_exact(nch) {
                let mut s = 0.0f64;
                for &v in frame {
                    let x = if v.is_finite() { v } else { 0.0 };
                    s += f64::from(x);
                }
                left.push((s / nch as f64) as f32);
                let lf = f64::from(if frame[0].is_finite() { frame[0] } else { 0.0 });
                let rf = f64::from(if frame[1].is_finite() { frame[1] } else { 0.0 });
                let sm = lf + rf;
                let d = lf - rf;
                sum_sq += sm * sm;
                diff_sq += d * d;
            }
        }
    }

    if channels == 0 {
        channels = 1;
    }
    if !had_frames {
        return Err(AudioDecodeError::Decode(
            "no audio frames decoded".into(),
        ));
    }
    if sample_rate == 0 {
        return Err(AudioDecodeError::InvalidParams);
    }

    let stereo_width = if channels >= 2 {
        Some(width_from_sums(sum_sq, diff_sq))
    } else {
        None
    };

    let mut mono = left;
    let mut channel_substituted = false;
    if channels == 2 && !mono.is_empty() {
        let peak_side = left_power.max(right_power);
        if mixed_power < (0.15_f64 * 0.15_f64) * peak_side {
            channel_substituted = true;
            if right_power > left_power {
                mono = right;
            }
        } else {
            for (l, r) in mono.iter_mut().zip(right.into_iter()) {
                *l = *l * 0.5 + r * 0.5;
            }
        }
    }

    if mono.len() > MAX_ANALYSIS_SAMPLES {
        mono.truncate(MAX_ANALYSIS_SAMPLES);
    }
    for x in &mut mono {
        if !x.is_finite() {
            *x = 0.0;
        }
    }

    let decoded_frames = mono.len() as u64;
    let total_frames = if decoded_frames >= MAX_ANALYSIS_SAMPLES as u64 {
        container_total_frames
            .filter(|&n| n > decoded_frames)
            .unwrap_or(decoded_frames)
    } else {
        decoded_frames
    };
    let energy = mono
        .iter()
        .map(|&x| {
            let d = f64::from(x);
            d * d
        })
        .sum::<f64>()
        / decoded_frames.max(1) as f64;
    let info = AudioInfo {
        sample_rate,
        channels: channels.min(u16::MAX as usize) as u16,
        bit_depth,
        total_frames,
        duration_ms: total_frames.saturating_mul(1000) / sample_rate as u64,
        loudness_lufs_approx: (-0.691 + 10.0 * energy.max(1e-12).log10()) as f32,
        channel_substituted,
    };
    Ok((info, mono, stereo_width))
}

fn width_from_sums(sum_sq: f64, diff_sq: f64) -> f32 {
    if sum_sq > 0.0 {
        let ratio = (diff_sq / sum_sq).max(0.0).sqrt();
        ratio.min(1.0) as f32
    } else if diff_sq > 0.0 {
        1.0
    } else {
        0.0
    }
}

fn wav_stereo_width(path: &Path, channels: u16) -> Option<f32> {
    use hound::{SampleFormat, WavReader};
    let mut reader = WavReader::open(path).ok()?;
    let spec = reader.spec();
    if spec.channels < 2 || spec.channels != channels {
        return None;
    }
    let nch = spec.channels as usize;
    let mut sum_sq = 0.0f64;
    let mut diff_sq = 0.0f64;
    let mut idx = 0usize;
    let mut l = 0.0f64;
    if spec.sample_format == SampleFormat::Float {
        for s in reader.samples::<f32>() {
            let Ok(v) = s else { break };
            let x = if v.is_finite() { f64::from(v) } else { 0.0 };
            match idx % nch {
                0 => l = x,
                1 => {
                    let s = l + x;
                    let d = l - x;
                    sum_sq += s * s;
                    diff_sq += d * d;
                }
                _ => {}
            }
            idx += 1;
        }
    } else {
        let mut reader = WavReader::open(path).ok()?;
        for s in reader.samples::<i32>() {
            let Ok(v) = s else { break };
            let x = f64::from(v);
            match idx % nch {
                0 => l = x,
                1 => {
                    let s = l + x;
                    let d = l - x;
                    sum_sq += s * s;
                    diff_sq += d * d;
                }
                _ => {}
            }
            idx += 1;
        }
    }
    if idx == 0 {
        return None;
    }
    Some(width_from_sums(sum_sq, diff_sq))
}

// ---------------------------------------------------------------------------
// Metadata extraction
// ---------------------------------------------------------------------------

fn clean_value(s: &str) -> String {
    let cleaned = s
        .trim_start_matches('\u{feff}')
        .trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if cleaned.contains('\0') {
        cleaned
            .split('\0')
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" / ")
    } else {
        cleaned.to_string()
    }
}

fn parse_bpm_value(s: &str) -> Option<f64> {
    let t = s.trim();
    if let Ok(v) = t.parse::<f64>() {
        return (v.is_finite() && v > 0.0).then_some(v);
    }
    let bytes = t.as_bytes();
    let start = bytes
        .iter()
        .position(|b| b.is_ascii_digit() || *b == b'.')?;
    let mut end = start;
    let mut seen_dot = false;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_digit() {
            end += 1;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
            end += 1;
        } else {
            break;
        }
    }
    let v = t[start..end].parse::<f64>().ok()?;
    (v.is_finite() && v > 0.0).then_some(v)
}

fn apply_tag(meta: &mut EmbeddedAudioMeta, key: &str, value: &str) {
    let value = clean_value(value);
    if value.is_empty() {
        return;
    }
    let key_trim = key.trim().trim_matches('\0');
    let up = key_trim.to_ascii_uppercase();
    let k = up.as_str();
    match k {
        "TITLE" | "TIT2" | "TT2" | "©NAM" | "INAM" | "TRACKTITLE" => {
            if meta.title.as_deref().map_or(true, str::is_empty) {
                meta.title = Some(value);
            }
        }
        "ARTIST" | "TPE1" | "TP1" | "©ART" | "IART" | "TRACKARTIST" => {
            if meta.artist.as_deref().map_or(true, str::is_empty) {
                meta.artist = Some(value);
            }
        }
        "ALBUM" | "TALB" | "TAL" | "©ALB" | "IPRD" => {
            if meta.album.as_deref().map_or(true, str::is_empty) {
                meta.album = Some(value);
            }
        }
        "GENRE" | "TCON" | "TCO" | "©GEN" | "IGNR" => {
            if meta.genre.as_deref().map_or(true, str::is_empty) {
                meta.genre = Some(value);
            }
        }
        "COMMENT" | "COMMENTS" | "COMM" | "ICMT" | "©CMT" => {
            if meta.comment.as_deref().map_or(true, str::is_empty) {
                meta.comment = Some(value);
            }
        }
        "LYRICS"
        | "LYRIC"
        | "UNSYNCEDLYRICS"
        | "UNSYNCED_LYRICS"
        | "USLT"
        | "ULT"
        | "©LYR"
        | "ILYR"
        | "LYR"
        | "SYLT" => {
            if !meta.lyrics.iter().any(|l| l == &value) {
                meta.lyrics.push(value);
            }
        }
        "BPM"
        | "TBPM"
        | "TBP"
        | "TMPO"
        | "TEMPO"
        | "BEATS_PER_MINUTE"
        | "IBPM" => {
            if meta.bpm.is_none() {
                meta.bpm = parse_bpm_value(&value);
            }
        }
        "KEY"
        | "TKEY"
        | "TKE"
        | "INITIALKEY"
        | "INITIAL_KEY"
        | "MUSICALKEY"
        | "MUSICAL_KEY"
        | "IKEY"
        | "ID3:INITIALKEY" => {
            if meta.musical_key.as_deref().map_or(true, str::is_empty) {
                meta.musical_key = Some(value);
            }
        }
        "YEAR" | "DATE" | "TYER" | "TYE" | "TDRC" | "TDAT" | "©DAY" | "ICRD" | "RECORDINGDATE" => {
            if meta.year.as_deref().map_or(true, str::is_empty) {
                meta.year = Some(value);
            }
        }
        "METADATA_BLOCK_PICTURE" | "COVERART" | "COVER_ART" | "APIC" | "PIC" => {}
        _ => {
            if !key_trim.is_empty()
                && !meta
                    .extra_tags
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case(key_trim) && v == &value)
            {
                meta.extra_tags.push((key_trim.to_string(), value));
            }
        }
    }
}

fn extract_symphonia_tags(tags: &[Tag], meta: &mut EmbeddedAudioMeta) {
    for tag in tags {
        let value = match &tag.value {
            Value::Binary(_) => continue,
            Value::Flag => continue,
            v => v.to_string(),
        };
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) => apply_tag(meta, "TITLE", &value),
            Some(StandardTagKey::Artist) => apply_tag(meta, "ARTIST", &value),
            Some(StandardTagKey::Album) => apply_tag(meta, "ALBUM", &value),
            Some(StandardTagKey::Genre) => apply_tag(meta, "GENRE", &value),
            Some(StandardTagKey::Comment) => apply_tag(meta, "COMMENT", &value),
            Some(StandardTagKey::Lyrics) => apply_tag(meta, "LYRICS", &value),
            Some(StandardTagKey::Bpm) => apply_tag(meta, "BPM", &value),
            Some(StandardTagKey::Date) => apply_tag(meta, "YEAR", &value),
            _ => {
                let key = if tag.key.trim().is_empty() {
                    tag.std_key
                        .map(|k| format!("{k:?}"))
                        .unwrap_or_default()
                } else {
                    tag.key.clone()
                };
                apply_tag(meta, &key, &value);
            }
        }
    }
}

fn scan_container_metadata(path: &Path, ext: &str, meta: &mut EmbeddedAudioMeta) {
    // An ID3v2 tag may be prepended to almost any format.
    scan_prefixed_id3(path, meta);
    match ext {
        "wav" | "wave" => scan_wav_metadata(path, meta),
        "aif" | "aiff" | "aifc" => scan_aiff_metadata(path, meta),
        "flac" => scan_flac_metadata(path, meta),
        "m4a" | "mp4" | "m4b" | "mov" | "alac" | "aac" => scan_mp4_metadata(path, meta),
        _ => {}
    }
}

fn read_file_bounded(path: &Path, offset: u64, len: u64, cap: usize) -> Option<Vec<u8>> {
    let mut f = File::open(path).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let take = len.min(cap as u64) as usize;
    let mut buf = vec![0u8; take];
    let mut filled = 0usize;
    while filled < take {
        match f.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => break,
        }
    }
    buf.truncate(filled);
    Some(buf)
}

fn scan_prefixed_id3(path: &Path, meta: &mut EmbeddedAudioMeta) {
    let Some(mut f) = File::open(path).ok() else {
        return;
    };
    let mut header = [0u8; 10];
    if f.read_exact(&mut header).is_err() || &header[0..3] != b"ID3" {
        return;
    }
    let size = syncsafe(&[header[6], header[7], header[8], header[9]]);
    let total = 10usize.saturating_add(size).min(32 * 1024 * 1024);
    let mut bytes = vec![0u8; total];
    bytes[..10].copy_from_slice(&header);
    if total > 10 {
        let _ = f.read_exact(&mut bytes[10..]);
    }
    parse_id3v2(&bytes, meta);
}

fn scan_wav_metadata(path: &Path, meta: &mut EmbeddedAudioMeta) {
    let Ok(file_len) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let Some(mut f) = File::open(path).ok() else {
        return;
    };
    let mut head = [0u8; 12];
    if f.read_exact(&mut head).is_err() || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return;
    }
    let mut pos = 12u64;
    let mut guard = 0usize;
    while pos.saturating_add(8) <= file_len && guard < 10_000 {
        guard += 1;
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut ch = [0u8; 8];
        if f.read_exact(&mut ch).is_err() {
            break;
        }
        let id = &ch[0..4];
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        let payload_pos = pos + 8;
        if payload_pos > file_len {
            break;
        }
        match id {
            b"LIST" => {
                if let Some(buf) = read_file_bounded(path, payload_pos, size, 16 * 1024 * 1024) {
                    parse_riff_list_info(&buf, meta);
                }
            }
            b"id3 " | b"ID3 " => {
                if let Some(buf) = read_file_bounded(path, payload_pos, size, 32 * 1024 * 1024) {
                    parse_id3v2(&buf, meta);
                }
            }
            b"acid" => {
                if let Some(buf) = read_file_bounded(path, payload_pos, size, 128) {
                    if buf.len() >= 24 {
                        let tempo = f32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
                        if tempo.is_finite() && tempo > 0.0 && tempo < 1000.0 {
                            apply_tag(meta, "BPM", &format!("{tempo:.4}"));
                        }
                    }
                }
            }
            b"bext" => {
                if let Some(buf) = read_file_bounded(path, payload_pos, size, 1024) {
                    if buf.len() >= 256 {
                        let desc = latin1_trimmed(&buf[0..256]);
                        if !desc.is_empty() {
                            apply_tag(meta, "COMMENT", &desc);
                        }
                    }
                    if buf.len() >= 288 {
                        let originator = latin1_trimmed(&buf[256..288]);
                        if !originator.is_empty() {
                            apply_tag(meta, "BEXT_ORIGINATOR", &originator);
                        }
                    }
                    if buf.len() >= 330 {
                        let date = latin1_trimmed(&buf[320..330]);
                        if !date.is_empty() {
                            apply_tag(meta, "YEAR", &date);
                        }
                    }
                }
            }
            _ => {}
        }
        let advance = size.saturating_add(size & 1);
        match payload_pos.checked_add(advance) {
            Some(next) if next > pos => pos = next,
            _ => break,
        }
    }
}

fn parse_riff_list_info(buf: &[u8], meta: &mut EmbeddedAudioMeta) {
    if buf.len() < 4 || &buf[0..4] != b"INFO" {
        return;
    }
    let mut p = 4usize;
    while p + 8 <= buf.len() {
        let id = &buf[p..p + 4];
        let size = u32::from_le_bytes([buf[p + 4], buf[p + 5], buf[p + 6], buf[p + 7]]) as usize;
        let start = p + 8;
        if start > buf.len() {
            break;
        }
        let end = start.saturating_add(size).min(buf.len());
        let raw = &buf[start..end];
        let text = clean_value(&latin1_or_utf8(raw));
        match id {
            b"INAM" => apply_tag(meta, "TITLE", &text),
            b"IART" => apply_tag(meta, "ARTIST", &text),
            b"IPRD" => apply_tag(meta, "ALBUM", &text),
            b"IGNR" => apply_tag(meta, "GENRE", &text),
            b"ICMT" => apply_tag(meta, "COMMENT", &text),
            b"ICRD" => apply_tag(meta, "YEAR", &text),
            b"IBPM" => apply_tag(meta, "BPM", &text),
            b"IKEY" => apply_tag(meta, "KEY", &text),
            b"ILYR" => apply_tag(meta, "LYRICS", &text),
            b"ISFT" => apply_tag(meta, "ISFT", &text),
            b"ITCH" => apply_tag(meta, "ITCH", &text),
            b"ICOP" => apply_tag(meta, "COPYRIGHT", &text),
            b"IENG" => apply_tag(meta, "ENGINEER", &text),
            b"ISRC" => apply_tag(meta, "ISRC", &text),
            b"ISBJ" => apply_tag(meta, "DESCRIPTION", &text),
            _ => {
                let key = String::from_utf8_lossy(id).trim().to_string();
                apply_tag(meta, &key, &text);
            }
        }
        let advance = size.saturating_add(size & 1);
        match p.checked_add(8).and_then(|v| v.checked_add(advance)) {
            Some(next) if next > p => p = next,
            _ => break,
        }
    }
}

fn scan_aiff_metadata(path: &Path, meta: &mut EmbeddedAudioMeta) {
    let Ok(file_len) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let Some(mut f) = File::open(path).ok() else {
        return;
    };
    let mut head = [0u8; 12];
    if f.read_exact(&mut head).is_err() || &head[0..4] != b"FORM" {
        return;
    }
    let mut pos = 12u64;
    let mut guard = 0usize;
    while pos.saturating_add(8) <= file_len && guard < 10_000 {
        guard += 1;
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut ch = [0u8; 8];
        if f.read_exact(&mut ch).is_err() {
            break;
        }
        let id = &ch[0..4];
        let size = u32::from_be_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        let payload_pos = pos + 8;
        if payload_pos > file_len {
            break;
        }
        match id {
            b"ID3 " | b"id3 " => {
                if let Some(buf) = read_file_bounded(path, payload_pos, size, 32 * 1024 * 1024) {
                    parse_id3v2(&buf, meta);
                }
            }
            b"NAME" | b"AUTH" | b"ANNO" | b"(c) " => {
                if size <= 1024 * 1024 {
                    if let Some(buf) = read_file_bounded(path, payload_pos, size, 1024 * 1024) {
                        let text = clean_value(&latin1_or_utf8(&buf));
                        match id {
                            b"NAME" => apply_tag(meta, "TITLE", &text),
                            b"AUTH" => apply_tag(meta, "ARTIST", &text),
                            b"ANNO" => apply_tag(meta, "COMMENT", &text),
                            b"(c) " => apply_tag(meta, "COPYRIGHT", &text),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        let advance = size.saturating_add(size & 1);
        match payload_pos.checked_add(advance) {
            Some(next) if next > pos => pos = next,
            _ => break,
        }
    }
}

fn scan_flac_metadata(path: &Path, meta: &mut EmbeddedAudioMeta) {
    let Ok(file_len) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let Some(mut f) = File::open(path).ok() else {
        return;
    };
    let mut head = [0u8; 4];
    if f.read_exact(&mut head).is_err() || &head != b"fLaC" {
        return;
    }
    let mut pos = 4u64;
    let mut guard = 0usize;
    while pos + 4 <= file_len && guard < 256 {
        guard += 1;
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut bh = [0u8; 4];
        if f.read_exact(&mut bh).is_err() {
            break;
        }
        let last = (bh[0] & 0x80) != 0;
        let block_type = bh[0] & 0x7f;
        let size = ((bh[1] as u64) << 16) | ((bh[2] as u64) << 8) | bh[3] as u64;
        let payload_pos = pos + 4;
        if block_type == 4 {
            if let Some(buf) = read_file_bounded(path, payload_pos, size, 8 * 1024 * 1024) {
                parse_vorbis_comment(&buf, meta);
            }
        }
        pos = payload_pos.saturating_add(size);
        if last || pos >= file_len {
            break;
        }
    }
}

fn parse_vorbis_comment(buf: &[u8], meta: &mut EmbeddedAudioMeta) {
    let mut p = 0usize;
    if buf.len() < 4 {
        return;
    }
    let vendor_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    p = p.saturating_add(4).saturating_add(vendor_len);
    if p + 4 > buf.len() {
        return;
    }
    let count = u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]) as usize;
    p += 4;
    let count = count.min(4096);
    for _ in 0..count {
        if p + 4 > buf.len() {
            break;
        }
        let len = u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]) as usize;
        p += 4;
        if len > buf.len().saturating_sub(p) {
            break;
        }
        let entry = String::from_utf8_lossy(&buf[p..p + len]);
        p += len;
        if let Some((key, value)) = entry.split_once('=') {
            apply_tag(meta, key.trim(), value.trim());
        }
    }
}

fn scan_mp4_metadata(path: &Path, meta: &mut EmbeddedAudioMeta) {
    let Ok(file_len) = std::fs::metadata(path).map(|m| m.len()) else {
        return;
    };
    let Some(mut f) = File::open(path).ok() else {
        return;
    };
    let mut pos = 0u64;
    let mut guard = 0usize;
    let mut moov: Option<Vec<u8>> = None;
    while pos.saturating_add(8) <= file_len && guard < 1024 {
        guard += 1;
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 8];
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        let mut size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let mut header_len = 8u64;
        if size == 1 {
            let mut ext = [0u8; 8];
            if f.read_exact(&mut ext).is_err() {
                break;
            }
            size = u64::from_be_bytes(ext);
            header_len = 16;
        } else if size == 0 {
            size = file_len.saturating_sub(pos);
        }
        if size < header_len {
            break;
        }
        let payload_len = size - header_len;
        if &kind == b"moov" && payload_len <= 64 * 1024 * 1024 {
            moov = read_file_bounded(path, pos + header_len, payload_len, 64 * 1024 * 1024);
            if moov.is_some() {
                break;
            }
        }
        let next = match pos.checked_add(size) {
            Some(n) if n > pos => n,
            _ => break,
        };
        if next > file_len {
            break;
        }
        pos = next;
    }
    if let Some(moov) = moov {
        find_and_parse_ilst(&moov, meta, 0);
    }
}

fn find_and_parse_ilst(data: &[u8], meta: &mut EmbeddedAudioMeta, depth: usize) {
    if depth > 8 {
        return;
    }
    let mut p = 0usize;
    while p + 8 <= data.len() {
        let size = u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]) as usize;
        let kind = &data[p + 4..p + 8];
        if size < 8 {
            break;
        }
        let end = p.saturating_add(size).min(data.len());
        if &kind[..] == b"ilst" {
            parse_ilst_items(&data[p + 8..end], meta);
        } else if matches!(
            kind,
            b"moov" | b"udta" | b"meta" | b"trak" | b"mdia" | b"minf" | b"stbl"
        ) {
            let payload = if kind == b"meta" && end > p + 12 {
                &data[p + 12..end]
            } else {
                &data[p + 8..end]
            };
            find_and_parse_ilst(payload, meta, depth + 1);
        }
        let next = p.saturating_add(size);
        if next <= p {
            break;
        }
        p = next;
    }
}

fn parse_ilst_items(data: &[u8], meta: &mut EmbeddedAudioMeta) {
    let mut p = 0usize;
    while p + 8 <= data.len() {
        let size = u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]) as usize;
        let kind = &data[p + 4..p + 8];
        if size < 8 {
            break;
        }
        let end = p.saturating_add(size).min(data.len());
        let payload = &data[p + 8..end];
        let key = mp4_key_name(kind);
        if key == "----" {
            // Freeform atom: mean + name + data
            let mut q = 0usize;
            let mut name = String::new();
            let mut value: Option<String> = None;
            while q + 8 <= payload.len() {
                let bsize = u32::from_be_bytes([
                    payload[q],
                    payload[q + 1],
                    payload[q + 2],
                    payload[q + 3],
                ]) as usize;
                let btype = &payload[q + 4..q + 8];
                if bsize < 8 {
                    break;
                }
                let bend = q.saturating_add(bsize).min(payload.len());
                let bp = &payload[q + 8..bend];
                if btype == b"name" {
                    if bp.len() >= 4 {
                        name = String::from_utf8_lossy(&bp[4..]).to_string();
                    } else {
                        name = String::from_utf8_lossy(bp).to_string();
                    }
                } else if btype == b"data" {
                    value = Some(parse_mp4_data(bp));
                }
                let next = q.saturating_add(bsize);
                if next <= q {
                    break;
                }
                q = next;
            }
            if let Some(v) = value {
                if !name.trim().is_empty() {
                    apply_tag(meta, name.trim(), &v);
                }
            }
        } else {
            let mut q = 0usize;
            while q + 8 <= payload.len() {
                let bsize = u32::from_be_bytes([
                    payload[q],
                    payload[q + 1],
                    payload[q + 2],
                    payload[q + 3],
                ]) as usize;
                let btype = &payload[q + 4..q + 8];
                if bsize < 8 {
                    break;
                }
                let bend = q.saturating_add(bsize).min(payload.len());
                let bp = &payload[q + 8..bend];
                if btype == b"data" {
                    let val = parse_mp4_data(bp);
                    apply_tag(meta, &key, &val);
                }
                let next = q.saturating_add(bsize);
                if next <= q {
                    break;
                }
                q = next;
            }
        }
        let next = p.saturating_add(size);
        if next <= p {
            break;
        }
        p = next;
    }
}

fn mp4_key_name(kind: &[u8]) -> String {
    if kind.len() == 4 && kind[0] == 0xA9 {
        format!("©{}", String::from_utf8_lossy(&kind[1..]))
            .to_ascii_uppercase()
    } else if kind.len() == 4 {
        String::from_utf8_lossy(kind).to_string()
    } else {
        String::new()
    }
}

/// Parse embedded MP4 metadata from an in-memory atom buffer (for example a
/// `moov` box or an `ilst` atom) without needing a decodable audio track.
pub fn parse_mp4_metadata_atoms(data: &[u8]) -> EmbeddedAudioMeta {
    let mut meta = EmbeddedAudioMeta::default();
    find_and_parse_ilst(data, &mut meta, 0);
    meta
}

fn parse_mp4_data(bp: &[u8]) -> String {
    if bp.len() < 8 {
        return String::new();
    }
    let type_indicator = u32::from_be_bytes([bp[0], bp[1], bp[2], bp[3]]) & 0x00ff_ffff;
    let raw = &bp[8..];
    match type_indicator {
        1 => String::from_utf8_lossy(raw).to_string(),
        2 => {
            let mut units = Vec::with_capacity(raw.len() / 2);
            for c in raw.chunks_exact(2) {
                units.push(u16::from_be_bytes([c[0], c[1]]));
            }
            String::from_utf16_lossy(&units)
        }
        21 | 22 => {
            // signed/unsigned integer, commonly tmpo (16-bit big-endian)
            if raw.len() == 2 {
                u16::from_be_bytes([raw[0], raw[1]]).to_string()
            } else if raw.len() == 4 {
                u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]).to_string()
            } else if raw.len() == 1 {
                raw[0].to_string()
            } else if raw.len() == 8 {
                u64::from_be_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ])
                .to_string()
            } else {
                String::new()
            }
        }
        _ => {
            if !raw.is_empty() && raw.iter().all(|b| *b >= 0x20 || *b == b'\n' || *b == b'\r') {
                String::from_utf8_lossy(raw).to_string()
            } else {
                // Unknown binary (e.g. trkn/disk); expose as hex-free value if numeric.
                String::new()
            }
        }
    }
}

fn latin1_or_utf8(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

fn latin1_trimmed(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn syncsafe(b: &[u8; 4]) -> usize {
    (((b[0] & 0x7f) as usize) << 21)
        | (((b[1] & 0x7f) as usize) << 14)
        | (((b[2] & 0x7f) as usize) << 7)
        | (b[3] & 0x7f) as usize
}

fn deunsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0usize;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xFF && i + 1 < data.len() && data[i + 1] == 0x00 {
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn parse_id3v2(bytes: &[u8], meta: &mut EmbeddedAudioMeta) {
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return;
    }
    let major = bytes[3];
    if !(2..=4).contains(&major) {
        return;
    }
    let flags = bytes[5];
    let size = syncsafe(&[bytes[6], bytes[7], bytes[8], bytes[9]]);
    let tag_end = 10usize.saturating_add(size).min(bytes.len());
    let owned = if flags & 0x80 != 0 {
        Some(deunsync(&bytes[10..tag_end]))
    } else {
        None
    };
    let payload: &[u8] = owned.as_deref().unwrap_or(&bytes[10..tag_end]);
    let mut p = 0usize;
    if flags & 0x40 != 0 {
        if major == 3 {
            if payload.len() >= 4 {
                let ext = u32::from_be_bytes([
                    payload[0],
                    payload[1],
                    payload[2],
                    payload[3],
                ]) as usize;
                p = 4usize.saturating_add(ext);
            }
        } else if major == 4 {
            if payload.len() >= 4 {
                let ext = syncsafe(&[payload[0], payload[1], payload[2], payload[3]]);
                p = ext.max(4);
            }
        }
    }
    let mut guard = 0usize;
    while p < payload.len() && guard < 4096 {
        guard += 1;
        let (id, frame_size, header_len, flags2) = if major == 2 {
            if p + 6 > payload.len() {
                break;
            }
            if payload[p] == 0 {
                break;
            }
            let id = &payload[p..p + 3];
            let sz = ((payload[p + 3] as usize) << 16)
                | ((payload[p + 4] as usize) << 8)
                | payload[p + 5] as usize;
            (String::from_utf8_lossy(id).to_string(), sz, 6usize, 0u16)
        } else {
            if p + 10 > payload.len() {
                break;
            }
            if payload[p] == 0 {
                break;
            }
            let id = &payload[p..p + 4];
            if !id.iter().all(|b| b.is_ascii_graphic() || *b == 0) {
                break;
            }
            let sz = if major == 4 {
                syncsafe(&[payload[p + 4], payload[p + 5], payload[p + 6], payload[p + 7]])
            } else {
                u32::from_be_bytes([
                    payload[p + 4],
                    payload[p + 5],
                    payload[p + 6],
                    payload[p + 7],
                ]) as usize
            };
            let fl = u16::from_be_bytes([payload[p + 8], payload[p + 9]]);
            (String::from_utf8_lossy(id).to_string(), sz, 10usize, fl)
        };
        let start = p + header_len;
        if start > payload.len() {
            break;
        }
        let end = start.saturating_add(frame_size).min(payload.len());
        let frame = &payload[start..end];
        p = if frame_size == 0 {
            start
        } else {
            end
        };
        if frame.is_empty() {
            continue;
        }
        let compressed_or_encrypted = if major == 2 {
            flags2 & 0x40 != 0 || flags2 & 0x80 != 0
        } else if major == 3 {
            flags2 & 0x00C0 != 0
        } else {
            flags2 & 0x000C != 0
        };
        if compressed_or_encrypted {
            continue;
        }
        let id = id.to_ascii_uppercase();
        match id.as_str() {
            "TIT2" | "TT2" => apply_tag(meta, "TITLE", &decode_id3_text(frame)),
            "TPE1" | "TP1" => apply_tag(meta, "ARTIST", &decode_id3_text(frame)),
            "TALB" | "TAL" => apply_tag(meta, "ALBUM", &decode_id3_text(frame)),
            "TCON" | "TCO" => apply_tag(meta, "GENRE", &decode_id3_text(frame)),
            "TBPM" | "TBP" => apply_tag(meta, "BPM", &decode_id3_text(frame)),
            "TKEY" | "TKE" => apply_tag(meta, "KEY", &decode_id3_text(frame)),
            "TYER" | "TYE" | "TDRC" | "TDAT" | "TDA" => {
                apply_tag(meta, "YEAR", &decode_id3_text(frame))
            }
            "USLT" | "ULT" => {
                if frame.len() >= 4 {
                    let enc = frame[0];
                    let (_, text) = split_terminated(enc, &frame[4..]);
                    let lyric = clean_value(&decode_encoded_text(enc, text));
                    apply_tag(meta, "LYRICS", &lyric);
                }
            }
            "COMM" | "COM" => {
                if frame.len() >= 4 {
                    let enc = frame[0];
                    let (_, text) = split_terminated(enc, &frame[4..]);
                    let comment = clean_value(&decode_encoded_text(enc, text));
                    apply_tag(meta, "COMMENT", &comment);
                }
            }
            "TXXX" | "TXX" => {
                if frame.len() >= 1 {
                    let enc = frame[0];
                    let (desc, value) = split_terminated(enc, &frame[1..]);
                    let key = clean_value(&decode_encoded_text(enc, desc));
                    let value = clean_value(&decode_encoded_text(enc, value));
                    if !key.is_empty() {
                        apply_tag(meta, &key, &value);
                    }
                }
            }
            _ if id.starts_with('T') => {
                let text = decode_id3_text(frame);
                apply_tag(meta, &id, &text);
            }
            "WXXX" | "WXX" | "APIC" | "PIC" | "PRIV" | "MCDI" | "GEOB" | "UFID" => {}
            _ => {
                let text = decode_id3_text(frame);
                if !text.is_empty() {
                    apply_tag(meta, &id, &text);
                }
            }
        }
    }
}

fn decode_id3_text(frame: &[u8]) -> String {
    if frame.is_empty() {
        return String::new();
    }
    decode_encoded_text(frame[0], &frame[1..])
}

fn split_terminated<'a>(enc: u8, data: &'a [u8]) -> (&'a [u8], &'a [u8]) {
    if enc == 1 || enc == 2 {
        let mut i = 0usize;
        while i + 1 < data.len() {
            if data[i] == 0 && data[i + 1] == 0 {
                return (&data[..i], &data[i + 2..]);
            }
            i += 2;
        }
        (data, &[])
    } else {
        match data.iter().position(|b| *b == 0) {
            Some(i) => (&data[..i], &data[i + 1..]),
            None => (data, &[]),
        }
    }
}

fn decode_encoded_text(enc: u8, bytes: &[u8]) -> String {
    match enc {
        0 => bytes.iter().map(|&b| b as char).collect(),
        1 => {
            let (be, body) = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
                (false, &bytes[2..])
            } else if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                (true, &bytes[2..])
            } else {
                (false, bytes)
            };
            decode_utf16(body, be)
        }
        2 => decode_utf16(bytes, true),
        _ => String::from_utf8_lossy(bytes).to_string(),
    }
}

fn decode_utf16(bytes: &[u8], big_endian: bool) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for c in bytes.chunks_exact(2) {
        let u = if big_endian {
            u16::from_be_bytes([c[0], c[1]])
        } else {
            u16::from_le_bytes([c[0], c[1]])
        };
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}
