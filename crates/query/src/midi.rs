//! Pure-Rust Standard MIDI File parser with bounded, panic-free reads.
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Maximum MIDI file size accepted (4 MiB).
pub const MAX_MIDI_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MidiInfo {
    pub format: u16,
    pub track_count: usize,
    pub ticks_per_quarter: u16,
    pub bpm: Option<f64>,
    pub musical_key: Option<String>,
    pub duration_ms: u64,
    pub note_count: usize,
    pub pitch_min: Option<u8>,
    pub pitch_max: Option<u8>,
    pub track_names: Vec<String>,
    pub instruments: Vec<String>,
    pub lyrics: Vec<String>,
}

pub fn parse_midi_file(path: impl AsRef<Path>) -> Result<MidiInfo, String> {
    let path = path.as_ref();
    let len = std::fs::metadata(path)
        .map_err(|e| format!("cannot stat MIDI file: {e}"))?
        .len();
    if len > MAX_MIDI_BYTES {
        return Err("MIDI file exceeds 4 MiB limit".into());
    }
    let file = File::open(path).map_err(|e| format!("cannot open MIDI file: {e}"))?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_MIDI_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read MIDI file: {e}"))?;
    if bytes.len() as u64 > MAX_MIDI_BYTES {
        return Err("MIDI file exceeds 4 MiB limit".into());
    }
    parse_midi_bytes(&bytes)
}

pub fn parse_midi_bytes(bytes: &[u8]) -> Result<MidiInfo, String> {
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return Err("missing MThd header".into());
    }
    let header_len = be_u32(&bytes[4..8]) as usize;
    if header_len < 6 || 8usize.saturating_add(header_len) > bytes.len() {
        return Err("truncated MIDI header".into());
    }
    let format = be_u16(&bytes[8..10]);
    let declared_tracks = be_u16(&bytes[10..12]) as usize;
    let division = be_u16(&bytes[12..14]);
    let smpte = division & 0x8000 != 0;
    let ticks_per_quarter = if smpte { 0 } else { division };

    let mut info = MidiInfo {
        format,
        track_count: 0,
        ticks_per_quarter,
        ..Default::default()
    };
    let mut tempo_events: Vec<(u64, u32)> = Vec::new();
    let mut max_tick = 0u64;

    let mut pos = 8usize.saturating_add(header_len);
    let mut guard = 0usize;
    while pos + 8 <= bytes.len() && guard < 65536 {
        guard += 1;
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_len = be_u32(&bytes[pos + 4..pos + 8]) as usize;
        let data_start = pos + 8;
        if chunk_id != b"MTrk" {
            // Tolerate unknown chunks by skipping them safely.
            let next = data_start.saturating_add(chunk_len);
            if next <= pos || next > bytes.len() {
                break;
            }
            pos = next;
            continue;
        }
        let data_end = data_start.saturating_add(chunk_len).min(bytes.len());
        let track = &bytes[data_start..data_end];
        let track_max = parse_track(track, &mut info, &mut tempo_events);
        if track_max > max_tick {
            max_tick = track_max;
        }
        info.track_count += 1;
        pos = data_end;
        if info.track_count >= declared_tracks && declared_tracks > 0 {
            break;
        }
    }

    tempo_events.sort_by_key(|(tick, _)| *tick);
    if let Some(&(_, us)) = tempo_events.first() {
        if us > 0 {
            info.bpm = Some(60_000_000.0 / f64::from(us));
        }
    }
    if smpte {
        let neg_fps = (division >> 8) as u8 as i8;
        let raw_fps = -(neg_fps as i32);
        let fps = if raw_fps == 29 {
            29.97f64
        } else {
            raw_fps.max(1) as f64
        };
        let ticks_per_frame = (division & 0x00FF).max(1) as f64;
        let ticks_per_second = fps * ticks_per_frame;
        info.duration_ms = ((max_tick as f64 / ticks_per_second) * 1000.0).round() as u64;
    } else if ticks_per_quarter > 0 && max_tick > 0 {
        let tpq = f64::from(ticks_per_quarter);
        let mut ms = 0.0f64;
        let mut prev_tick = 0u64;
        let mut us_per_quarter = 500_000u32;
        for &(tick, us) in &tempo_events {
            if tick > max_tick {
                break;
            }
            if tick > prev_tick {
                ms += (tick - prev_tick) as f64 * f64::from(us_per_quarter) / tpq / 1000.0;
                prev_tick = tick;
            }
            us_per_quarter = us;
        }
        if max_tick > prev_tick {
            ms += (max_tick - prev_tick) as f64 * f64::from(us_per_quarter) / tpq / 1000.0;
        }
        info.duration_ms = ms.round() as u64;
    }
    Ok(info)
}

fn parse_track(
    data: &[u8],
    info: &mut MidiInfo,
    tempo_events: &mut Vec<(u64, u32)>,
) -> u64 {
    let mut p = 0usize;
    let mut tick = 0u64;
    let mut local_max = 0u64;
    let mut running: Option<u8> = None;
    let mut guard = 0usize;
    while p < data.len() && guard < 10_000_000 {
        guard += 1;
        let Some(delta) = read_vlq(data, &mut p) else {
            break;
        };
        tick = tick.saturating_add(u64::from(delta));
        if tick > local_max {
            local_max = tick;
        }
        if p >= data.len() {
            break;
        }
        let byte = data[p];
        let status = if byte & 0x80 != 0 {
            p += 1;
            if byte < 0xF0 {
                running = Some(byte);
            } else {
                running = None;
            }
            byte
        } else {
            match running {
                Some(s) => s,
                None => break,
            }
        };

        match status {
            0xFF => {
                // Meta event
                if p >= data.len() {
                    break;
                }
                let meta_type = data[p];
                p += 1;
                let Some(len) = read_vlq(data, &mut p) else {
                    break;
                };
                let len = len as usize;
                if len > data.len().saturating_sub(p) {
                    break;
                }
                let payload = &data[p..p + len];
                p += len;
                match meta_type {
                    0x03 => {
                        let text = midi_text(payload);
                        if !text.is_empty() {
                            info.track_names.push(text);
                        }
                    }
                    0x04 => {
                        let text = midi_text(payload);
                        if !text.is_empty() {
                            info.instruments.push(text);
                        }
                    }
                    0x05 => {
                        let text = midi_text(payload);
                        if !text.is_empty() {
                            info.lyrics.push(text);
                        }
                    }
                    0x51 => {
                        if payload.len() >= 3 {
                            let us = (u32::from(payload[0]) << 16)
                                | (u32::from(payload[1]) << 8)
                                | u32::from(payload[2]);
                            if us > 0 {
                                tempo_events.push((tick, us));
                            }
                        }
                    }
                    0x59 => {
                        if payload.len() >= 2 && info.musical_key.is_none() {
                            let sf = payload[0] as i8;
                            let mi = payload[1];
                            if let Some(key) = key_signature_name(sf, mi) {
                                info.musical_key = Some(key.to_string());
                            }
                        }
                    }
                    0x2F => break,
                    _ => {}
                }
            }
            0xF0 | 0xF7 => {
                // SysEx / escape
                let Some(len) = read_vlq(data, &mut p) else {
                    break;
                };
                let len = len as usize;
                if len > data.len().saturating_sub(p) {
                    break;
                }
                p += len;
            }
            _ if status >= 0xF0 => {
                // Unsupported system common/realtime status inside SMF: skip safely.
                let skip = match status & 0xF0 {
                    0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 2,
                    _ => 0,
                };
                if skip > data.len().saturating_sub(p) {
                    break;
                }
                p += skip;
            }
            _ => {
                let kind = status & 0xF0;
                match kind {
                    0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => {
                        if 2 > data.len().saturating_sub(p) {
                            break;
                        }
                        let d1 = data[p];
                        let d2 = data[p + 1];
                        p += 2;
                        if kind == 0x90 && d2 > 0 {
                            info.note_count += 1;
                            let pitch = d1 & 0x7f;
                            info.pitch_min = Some(info.pitch_min.map_or(pitch, |m| m.min(pitch)));
                            info.pitch_max = Some(info.pitch_max.map_or(pitch, |m| m.max(pitch)));
                        }
                    }
                    0xC0 | 0xD0 => {
                        if 1 > data.len().saturating_sub(p) {
                            break;
                        }
                        p += 1;
                    }
                    _ => break,
                }
            }
        }
    }
    local_max
}

fn read_vlq(data: &[u8], p: &mut usize) -> Option<u32> {
    let mut value = 0u32;
    for i in 0..4 {
        let &b = data.get(*p)?;
        *p += 1;
        value = (value << 7) | u32::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some(value);
        }
        if i == 3 {
            return None;
        }
    }
    None
}

fn be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn midi_text(bytes: &[u8]) -> String {
    let s = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    };
    s.trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string()
}

fn key_signature_name(sf: i8, mi: u8) -> Option<&'static str> {
    if !(-7..=7).contains(&sf) {
        return None;
    }
    const MAJOR: [&str; 15] = [
        "Cb:maj", "Gb:maj", "Db:maj", "Ab:maj", "Eb:maj", "Bb:maj", "F:maj", "C:maj",
        "G:maj", "D:maj", "A:maj", "E:maj", "B:maj", "F#:maj", "C#:maj",
    ];
    const MINOR: [&str; 15] = [
        "Ab:min", "Eb:min", "Bb:min", "F:min", "C:min", "G:min", "D:min", "A:min",
        "E:min", "B:min", "F#:min", "C#:min", "G#:min", "D#:min", "A#:min",
    ];
    let idx = (sf + 7) as usize;
    match mi {
        0 => Some(MAJOR[idx]),
        1 => Some(MINOR[idx]),
        _ => None,
    }
}
