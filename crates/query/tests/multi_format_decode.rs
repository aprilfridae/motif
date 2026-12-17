use query::*;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(ext: &str, bytes: &[u8]) -> Self {
        let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "motif_query_test_{}_{}.{}",
            std::process::id(),
            n,
            ext
        ));
        std::fs::write(&path, bytes).unwrap();
        Self { path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn riff_chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn info_subchunk(id: &[u8; 4], text: &str) -> Vec<u8> {
    let mut payload = text.as_bytes().to_vec();
    payload.push(0);
    riff_chunk(id, &payload)
}

fn make_wav(
    sample_rate: u32,
    channels: u16,
    bit_depth: u16,
    samples: &[i16],
    extra_before_data: &[u8],
) -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    let byte_rate = sample_rate * channels as u32 * (bit_depth / 8) as u32;
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&(channels * (bit_depth / 8)).to_le_bytes());
    fmt.extend_from_slice(&bit_depth.to_le_bytes());

    let mut data = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        data.extend_from_slice(&s.to_le_bytes());
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(&riff_chunk(b"fmt ", &fmt));
    body.extend_from_slice(extra_before_data);
    body.extend_from_slice(&riff_chunk(b"data", &data));

    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn sine_i16(frames: usize, sample_rate: u32, freq: f64, amp: f64) -> Vec<i16> {
    (0..frames)
        .map(|i| {
            let x = (2.0 * std::f64::consts::PI * freq * i as f64 / sample_rate as f64).sin();
            (x * amp * 32767.0) as i16
        })
        .collect()
}

fn extended80_44100() -> [u8; 10] {
    // 44100 = 0xAC44 = 1.0101100010001b * 2^15
    [0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]
}

fn make_aiff_mono(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let mut comm = Vec::new();
    comm.extend_from_slice(&1u16.to_be_bytes()); // channels
    comm.extend_from_slice(&(samples.len() as u32).to_be_bytes()); // frames
    comm.extend_from_slice(&16u16.to_be_bytes()); // sample size
    let rate = if sample_rate == 44100 {
        extended80_44100()
    } else {
        extended80_44100()
    };
    comm.extend_from_slice(&rate);
    let comm_chunk = {
        let mut c = Vec::new();
        c.extend_from_slice(b"COMM");
        c.extend_from_slice(&(comm.len() as u32).to_be_bytes());
        c.extend_from_slice(&comm);
        c
    };
    let mut ssnd_payload = Vec::new();
    ssnd_payload.extend_from_slice(&0u32.to_be_bytes()); // offset
    ssnd_payload.extend_from_slice(&0u32.to_be_bytes()); // block size
    for &s in samples {
        ssnd_payload.extend_from_slice(&s.to_be_bytes());
    }
    let mut ssnd_chunk = Vec::new();
    ssnd_chunk.extend_from_slice(b"SSND");
    ssnd_chunk.extend_from_slice(&(ssnd_payload.len() as u32).to_be_bytes());
    ssnd_chunk.extend_from_slice(&ssnd_payload);
    if ssnd_payload.len() % 2 == 1 {
        ssnd_chunk.push(0);
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"AIFF");
    body.extend_from_slice(&comm_chunk);
    body.extend_from_slice(&ssnd_chunk);
    let mut out = Vec::new();
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn vlq(mut value: u32) -> Vec<u8> {
    let mut buf = [0u8; 4];
    let mut len = 0usize;
    loop {
        buf[len] = (value & 0x7f) as u8;
        value >>= 7;
        len += 1;
        if value == 0 {
            break;
        }
    }
    let mut out = Vec::with_capacity(len);
    for i in (0..len).rev() {
        let mut b = buf[i];
        if i != 0 {
            b |= 0x80;
        }
        out.push(b);
    }
    out
}

fn meta_event(delta: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vlq(delta);
    out.push(0xFF);
    out.push(kind);
    out.extend_from_slice(&vlq(payload.len() as u32));
    out.extend_from_slice(payload);
    out
}

fn track_chunk(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn build_test_midi(sf: i8, minor: bool) -> Vec<u8> {
    let us: u32 = 428571; // 140 BPM
    let tempo = [(us >> 16) as u8, (us >> 8) as u8, us as u8];
    let mut t0 = Vec::new();
    let mut name = b"Distorted 808".to_vec();
    t0.extend_from_slice(&meta_event(0, 0x03, &name));
    name.clear();
    t0.extend_from_slice(&meta_event(0, 0x04, b"Sub Bass"));
    t0.extend_from_slice(&meta_event(0, 0x51, &tempo));
    t0.extend_from_slice(&meta_event(0, 0x59, &[sf as u8, u8::from(minor)]));
    t0.extend_from_slice(&meta_event(0, 0x05, b"midnight skyline"));

    // Channel 0 note on 36 (delay 0)
    t0.extend_from_slice(&vlq(0));
    t0.extend_from_slice(&[0x90, 36, 100]);
    // Running status: note on 48 after 240 ticks
    t0.extend_from_slice(&vlq(240));
    t0.extend_from_slice(&[48, 90]);
    // Running status: note on 60 after another 240 ticks (tick 480)
    t0.extend_from_slice(&vlq(240));
    t0.extend_from_slice(&[60, 80]);
    // Tick 960: note off 36 via note-on velocity 0
    t0.extend_from_slice(&vlq(480));
    t0.extend_from_slice(&[0x90, 36, 0]);
    // Tick 960: explicit note off 48, then running status note off 60
    t0.extend_from_slice(&vlq(0));
    t0.extend_from_slice(&[0x80, 48, 0]);
    t0.extend_from_slice(&vlq(0));
    t0.extend_from_slice(&[60, 0]);
    // End at tick 1920 (4 beats at 140 BPM)
    t0.extend_from_slice(&meta_event(960, 0x2F, &[]));

    let t1 = meta_event(0, 0x2F, &[]);
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&480u16.to_be_bytes());
    out.extend_from_slice(&track_chunk(&t0));
    out.extend_from_slice(&track_chunk(&t1));
    out
}

#[test]
fn wav_mono_decode_and_metadata() {
    let samples = sine_i16(2205, 44100, 440.0, 0.5);
    let samples = vec![samples.as_slice(), samples.as_slice()].concat();
    let mut info = Vec::new();
    info.extend_from_slice(b"INFO");
    info.extend_from_slice(&info_subchunk(b"INAM", "Midnight Skyline"));
    info.extend_from_slice(&info_subchunk(b"IART", "Neon Runner"));
    info.extend_from_slice(&info_subchunk(b"IPRD", "After Hours"));
    info.extend_from_slice(&info_subchunk(b"IGNR", "Synthwave"));
    info.extend_from_slice(&info_subchunk(b"ICMT", "test comment"));
    info.extend_from_slice(&info_subchunk(b"ICRD", "2024"));
    info.extend_from_slice(&info_subchunk(b"IBPM", "140"));
    info.extend_from_slice(&info_subchunk(b"IKEY", "Fm"));
    info.extend_from_slice(&info_subchunk(b"ILYR", "midnight skyline"));
    let list_chunk = riff_chunk(b"LIST", &info);
    let wav = make_wav(44100, 1, 16, &samples, &list_chunk);
    let tmp = TempFile::new("wav", &wav);
    let decoded = decode_audio_any(tmp.path()).unwrap();
    assert_eq!(decoded.info.sample_rate, 44100);
    assert_eq!(decoded.info.channels, 1);
    assert_eq!(decoded.info.bit_depth, 16);
    assert_eq!(decoded.info.total_frames, 4410);
    assert_eq!(decoded.info.duration_ms, 100);
    assert!(decoded.stereo_width.is_none());
    assert!(!decoded.info.channel_substituted);
    assert!(decoded.mono.len() == 4410);
    assert!(decoded.mono.iter().all(|v| v.is_finite()));
    assert_eq!(decoded.meta.title.as_deref(), Some("Midnight Skyline"));
    assert_eq!(decoded.meta.artist.as_deref(), Some("Neon Runner"));
    assert_eq!(decoded.meta.album.as_deref(), Some("After Hours"));
    assert_eq!(decoded.meta.genre.as_deref(), Some("Synthwave"));
    assert_eq!(decoded.meta.comment.as_deref(), Some("test comment"));
    assert_eq!(decoded.meta.year.as_deref(), Some("2024"));
    assert!((decoded.meta.bpm.unwrap() - 140.0).abs() < 1e-6);
    assert_eq!(decoded.meta.musical_key.as_deref(), Some("Fm"));
    assert_eq!(decoded.meta.lyrics, vec!["midnight skyline".to_string()]);
}

#[test]
fn wav_stereo_width_and_inverted_phase_substitution() {
    let left = sine_i16(4410, 44100, 440.0, 0.5);
    let mut identical = Vec::with_capacity(left.len() * 2);
    for &l in &left {
        identical.push(l);
        identical.push(l);
    }
    let wav = make_wav(44100, 2, 16, &identical, &[]);
    let tmp = TempFile::new("wav", &wav);
    let decoded = decode_audio_any(tmp.path()).unwrap();
    assert_eq!(decoded.info.channels, 2);
    assert!(!decoded.info.channel_substituted);
    let width = decoded.stereo_width.expect("stereo width");
    assert!(width >= 0.0 && width < 0.01, "identical width {width}");
    assert_eq!(decoded.mono.len(), 4410);

    let mut inverted = Vec::with_capacity(left.len() * 2);
    for &l in &left {
        inverted.push(l);
        inverted.push(-l);
    }
    let wav = make_wav(44100, 2, 16, &inverted, &[]);
    let tmp = TempFile::new("wav", &wav);
    let decoded = decode_audio_any(tmp.path()).unwrap();
    assert!(decoded.info.channel_substituted);
    let width = decoded.stereo_width.expect("stereo width");
    assert!(width > 0.99, "inverted width {width}");
    // Signed sum would cancel; substitution keeps one channel's energy.
    let energy: f32 = decoded
        .mono
        .iter()
        .map(|x| x * x)
        .sum::<f32>()
        / decoded.mono.len() as f32;
    assert!(energy > 0.01, "substituted mono should not be silent: {energy}");
}

#[test]
fn synthetic_aiff_decodes_via_symphonia() {
    let samples = sine_i16(800, 44100, 440.0, 0.5);
    let aiff = make_aiff_mono(44100, &samples);
    let tmp = TempFile::new("aiff", &aiff);
    let decoded = decode_audio_any(tmp.path()).unwrap();
    assert_eq!(decoded.info.sample_rate, 44100);
    assert_eq!(decoded.info.channels, 1);
    assert_eq!(decoded.info.bit_depth, 16);
    assert_eq!(decoded.info.total_frames, 800);
    assert!((decoded.info.duration_ms as i64 - 18).abs() <= 1);
    assert!(decoded.stereo_width.is_none());
    assert_eq!(decoded.mono.len(), 800);
    assert!(decoded.mono.iter().all(|v| v.is_finite()));
    let rms = (decoded.mono.iter().map(|x| x * x).sum::<f32>() / 800.0).sqrt();
    assert!((rms - 0.353).abs() < 0.05, "unexpected AIFF RMS {rms}");
}

#[test]
fn encode_mono_wav_bytes_roundtrip() {
    let samples = [0.0f32, 0.5, -0.5, 1.0, -1.0, f32::NAN];
    let bytes = encode_mono_to_wav_bytes(&samples, 48000);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let decoded = decode_wav_reader(Cursor::new(&bytes)).unwrap();
    assert_eq!(decoded.info.sample_rate, 48000);
    assert_eq!(decoded.info.channels, 1);
    assert_eq!(decoded.info.bit_depth, 16);
    assert_eq!(decoded.mono.len(), samples.len());
    for (got, want) in decoded.mono.iter().zip(samples.iter()) {
        let want = if want.is_finite() { *want } else { 0.0 };
        assert!((got - want).abs() < 1.0 / 16000.0);
    }
    let tmp = TempFile::new("wav", &bytes);
    let any = decode_audio_any(tmp.path()).unwrap();
    assert_eq!(any.info.sample_rate, 48000);
    assert_eq!(any.mono.len(), samples.len());
}

#[test]
fn midi_parse_tempo_key_names_lyrics_notes() {
    let midi = build_test_midi(-4, true);
    let info = parse_midi_bytes(&midi).unwrap();
    assert_eq!(info.format, 1);
    assert_eq!(info.track_count, 2);
    assert_eq!(info.ticks_per_quarter, 480);
    let bpm = info.bpm.unwrap();
    assert!((bpm - 140.0).abs() < 0.01, "bpm {bpm}");
    assert_eq!(info.musical_key.as_deref(), Some("F:min"));
    assert_eq!(info.duration_ms, 1714);
    assert_eq!(info.note_count, 3);
    assert_eq!(info.pitch_min, Some(36));
    assert_eq!(info.pitch_max, Some(60));
    assert!(info.track_names.iter().any(|n| n == "Distorted 808"));
    assert!(info.instruments.iter().any(|n| n == "Sub Bass"));
    assert!(info.lyrics.iter().any(|l| l == "midnight skyline"));
}

#[test]
fn midi_all_key_signatures() {
    let mut seen = std::collections::HashSet::new();
    for sf in -7i8..=7 {
        for minor in [false, true] {
            let info = parse_midi_bytes(&build_test_midi(sf, minor)).unwrap();
            let key = info.musical_key.expect("key signature");
            assert!(key.ends_with(if minor { ":min" } else { ":maj" }), "{key}");
            assert!(seen.insert(key), "duplicate key");
        }
    }
    assert_eq!(seen.len(), 30);
    assert!(seen.contains("Cb:maj"));
    assert!(seen.contains("C#:maj"));
    assert!(seen.contains("Ab:min"));
    assert!(seen.contains("A#:min"));
}

#[test]
fn corrupt_and_truncated_inputs_do_not_panic() {
    let mp3 = {
        let mut v = b"ID3\x03\x00\x00\x00\x00\x00\x20".to_vec();
        v.extend_from_slice(b"TIT2");
        v.extend_from_slice(&[0, 0, 0, 50, 0, 3, b'x']);
        v.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64, 0, 0]);
        v
    };
    let mut flac = b"fLaC".to_vec();
    flac.extend_from_slice(&[0x80, 0x00, 0x00, 0x20]);
    flac.extend_from_slice(&[0u8; 5]);
    let mut ogg = b"OggS".to_vec();
    ogg.extend_from_slice(&[0u8; 20]);
    let ogg_trunc = ogg[..9].to_vec();
    let wav_bad = make_wav(44100, 1, 16, &sine_i16(100, 44100, 440.0, 0.5), &[]);
    let wav_trunc = wav_bad[..wav_bad.len() / 2].to_vec();
    let aiff_trunc = make_aiff_mono(44100, &sine_i16(100, 44100, 440.0, 0.5))
        [..28]
        .to_vec();
    let m4a_trunc = {
        let mut v = b"\x00\x00\x00\x18ftypM4A ".to_vec();
        v.extend_from_slice(&[0u8; 12]);
        v
    };

    for (ext, bytes) in [
        ("mp3", mp3),
        ("mp3", vec![0xFF, 0xFB, 0x90, 0x64]),
        ("flac", flac),
        ("ogg", ogg_trunc),
        ("aif", aiff_trunc),
        ("wav", wav_trunc),
        ("m4a", m4a_trunc),
        ("garbage", b"not audio at all".to_vec()),
    ] {
        let tmp = TempFile::new(ext, &bytes);
        let _ = decode_audio_any(tmp.path());
    }

    // Deterministic pseudo-random fuzz of MIDI parser and decoder headers.
    let mut state = 0x12345678u32;
    for len in 0..64usize {
        let mut bytes = vec![0u8; len];
        for b in &mut bytes {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (state >> 16) as u8;
        }
        let _ = parse_midi_bytes(&bytes);
        let ext = match len % 4 {
            0 => "mp3",
            1 => "flac",
            2 => "ogg",
            _ => "mid",
        };
        if ext == "mid" {
            let _ = parse_midi_bytes(&bytes);
        } else {
            let tmp = TempFile::new(ext, &bytes);
            let _ = decode_audio_any(tmp.path());
        }
    }

    // Truncated / bogus MIDI files return errors (never panic).
    assert!(parse_midi_bytes(b"").is_err());
    assert!(parse_midi_bytes(b"MThd\x00\x00\x00\x06").is_err());
    let mut bad = build_test_midi(-4, true);
    bad.truncate(30);
    let _ = parse_midi_bytes(&bad);
    let mut bad_len = build_test_midi(-4, true);
    bad_len[18..22].copy_from_slice(&u32::MAX.to_be_bytes());
    let _ = parse_midi_bytes(&bad_len);
}

#[test]
fn midi_file_parser_matches_bytes() {
    let midi = build_test_midi(0, false);
    let tmp = TempFile::new("mid", &midi);
    let from_file = parse_midi_file(tmp.path()).unwrap();
    let from_bytes = parse_midi_bytes(&midi).unwrap();
    assert_eq!(from_file.musical_key.as_deref(), Some("C:maj"));
    assert_eq!(from_file.bpm, from_bytes.bpm);
    assert_eq!(from_file.duration_ms, from_bytes.duration_ms);
}

fn mp4_atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn mp4_data_atom(type_indicator: u32, raw: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&type_indicator.to_be_bytes());
    payload.extend_from_slice(&[0u8; 4]); // locale
    payload.extend_from_slice(raw);
    mp4_atom(b"data", &payload)
}

#[test]
fn midi_smpte_timing() {
    // division 0xE728 = -25 fps (0xE7) with 40 ticks/frame (0x28)
    let division = 0xE728u16;
    let t0 = meta_event(1000, 0x2F, &[]);
    let mut midi = Vec::new();
    midi.extend_from_slice(b"MThd");
    midi.extend_from_slice(&6u32.to_be_bytes());
    midi.extend_from_slice(&0u16.to_be_bytes());
    midi.extend_from_slice(&1u16.to_be_bytes());
    midi.extend_from_slice(&division.to_be_bytes());
    midi.extend_from_slice(&track_chunk(&t0));
    let info = parse_midi_bytes(&midi).unwrap();
    assert_eq!(info.ticks_per_quarter, 0);
    assert_eq!(info.duration_ms, 1000);
}

#[test]
fn mp4_ilst_data_type_indicator_parses_integer_and_utf8() {
    let tmpo_raw = 140u16.to_be_bytes();
    let tmpo_item = mp4_atom(b"tmpo", &mp4_data_atom(21, &tmpo_raw));

    let lyr_item = mp4_atom(
        &[0xA9, b'l', b'y', b'r'],
        &mp4_data_atom(1, b"midnight skyline"),
    );

    let mut ilst_payload = Vec::new();
    ilst_payload.extend_from_slice(&tmpo_item);
    ilst_payload.extend_from_slice(&lyr_item);
    let ilst = mp4_atom(b"ilst", &ilst_payload);

    let mut meta_payload = vec![0u8; 4]; // version + flags
    meta_payload.extend_from_slice(&ilst);
    let udta = mp4_atom(b"udta", &mp4_atom(b"meta", &meta_payload));
    let moov = mp4_atom(b"moov", &udta);

    let meta = parse_mp4_metadata_atoms(&moov);
    assert!((meta.bpm.unwrap() - 140.0).abs() < 1e-6);
    assert_eq!(meta.lyrics, vec!["midnight skyline".to_string()]);
}

#[test]
fn extension_support_and_size_limit() {
    for ext in [
        "wav", "WAV", ".flac", "mp3", "m4a", "aac", "ogg", "oga", "opus", "aif", "aiff",
        "aifc", "caf", "alac", "wma", "mid", "midi",
    ] {
        assert!(is_supported_audio_ext(ext), "{ext}");
    }
    assert!(!is_supported_audio_ext("mp4"));
    assert!(!is_supported_audio_ext("webm"));
    assert!(!is_supported_audio_ext(".MP4"));
    assert!(!is_supported_audio_ext("WEBM"));
    assert!(!is_supported_audio_ext("txt"));
    assert!(!is_supported_audio_ext(""));
    for ext in SUPPORTED_AUDIO_EXTENSIONS {
        assert!(is_supported_audio_ext(ext));
    }
    assert_eq!(SUPPORTED_AUDIO_EXTENSIONS.len(), 16);
    assert!(is_decodable_audio_ext("flac"));
    assert!(is_decodable_audio_ext(".WAV"));
    assert!(!is_decodable_audio_ext("opus"));
    assert!(!is_decodable_audio_ext("wma"));
    assert!(!is_decodable_audio_ext("mid"));
    assert!(!is_decodable_audio_ext("midi"));
    assert!(!is_decodable_audio_ext("mp4"));
    assert!(!is_decodable_audio_ext("webm"));

    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("motif_query_large_{}_{}.mp3", std::process::id(), n));
    {
        use std::fs::OpenOptions;
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        f.set_len(MAX_AUDIO_BYTES + 1).unwrap();
    }
    let err = decode_audio_any(&path).unwrap_err();
    assert!(matches!(err, AudioDecodeError::TooLarge));
    let _ = std::fs::remove_file(&path);
}
