//! FL Studio project reader. Format reference: [FLIndexRenders](https://github.com/1ajh/FLIndexRenders/blob/main/flp_parser.py)
//! (MIT), including the FL 25.2.4 change to event 172. Independent Rust implementation.
//! Sample offsets point to the first payload byte in the uncompressed FLP.
pub mod builder;
use reader_api::*;
use serde_json::json;
use std::io::{Cursor, Read};
use zip::ZipArchive;

const ZIP: &[u8] = b"PK\x03\x04";
const MAX_EXPANDED: u64 = 64 * 1024 * 1024;
const MAX_PAYLOAD: usize = 64 * 1024 * 1024;

#[derive(Default, Debug)]
pub struct FlpReader;
impl Reader for FlpReader {
    fn id(&self) -> &'static str {
        "flp"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["flp", "zip"]
    }
    fn probe(&self, prefix: &[u8], _: u64) -> ProbeResult {
        if prefix.starts_with(b"FLhd") {
            ProbeResult::Recognized
        } else if prefix.starts_with(ZIP) {
            ProbeResult::Possible
        } else {
            ProbeResult::Unsupported
        }
    }
    fn extract(&self, input: &mut dyn BoundedReader, settings: &ReaderSettings) -> ExtractionBatch {
        let mut batch = ExtractionBatch::new(self);
        if let Err(reason) = extract_project(input, settings, &mut batch) {
            batch.status = CompletionStatus::Quarantined { reason };
        }
        batch
    }
}

fn extract_project(
    input: &mut dyn BoundedReader,
    settings: &ReaderSettings,
    out: &mut ExtractionBatch,
) -> Result<(), String> {
    let size = input.len().min(settings.max_read_bytes);
    let mut bytes = input
        .read_at(0, usize::try_from(size).map_err(|_| "input too large")?)
        .map_err(|e| format!("{e:?}"))?;
    let limited = size < input.len();
    if bytes.starts_with(ZIP) {
        if limited {
            return Err("ZIP exceeds read budget".into());
        }
        bytes = archive_project(&bytes, out)?;
    }
    if bytes.len() < 22 || &bytes[..8] != b"FLhd\x06\0\0\0" || &bytes[14..18] != b"FLdt" {
        return Err("invalid FLhd or FLdt header".into());
    }
    for (i, key) in ["flp.format", "flp.channel_count", "flp.ppq"]
        .iter()
        .enumerate()
    {
        let offset = 8 + 2 * i;
        out.fact(
            *key,
            u16::from_le_bytes([bytes[offset], bytes[offset + 1]]),
            "FLhd",
        );
    }
    let declared = u32::from_le_bytes(bytes[18..22].try_into().unwrap()) as usize;
    let data = &bytes[22..];
    let events = &data[..declared.min(data.len())];
    let issue = parse_events(events, out, settings.max_events)
        .err()
        .or_else(|| {
            if limited {
                Some("input exceeds read budget".into())
            } else if declared != data.len() {
                Some("FLdt length mismatch".into())
            } else {
                None
            }
        });
    if let Some(reason) = issue {
        out.status = CompletionStatus::Partial { reason }
    }
    Ok(())
}

fn archive_project(bytes: &[u8], out: &mut ExtractionBatch) -> Result<Vec<u8>, String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut remaining = MAX_EXPANDED;
    let mut project = None;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = entry.name();
        if name.starts_with(['/', '\\'])
            || name.contains([':', '\0'])
            || name.split(['/', '\\']).any(|s| s == "..")
        {
            return Err("unsafe archive path".into());
        }
        remaining = remaining
            .checked_sub(entry.size())
            .ok_or("expanded ZIP exceeds 64 MiB")?;
        out.fact("flp.archive_member", name, format!("archive:{i}"));
        if !entry.is_dir()
            && name
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("flp"))
            && project.is_none()
        {
            project = Some(i);
        }
    }
    let entry = zip
        .by_index(project.ok_or("ZIP contains no FLP")?)
        .map_err(|e| e.to_string())?;
    let size = entry.size();
    let mut data = Vec::new();
    entry
        .take(size + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 != size {
        return Err("invalid expanded FLP size".into());
    }
    Ok(data)
}

#[derive(Default, Clone, Copy, PartialEq, PartialOrd)]
struct Version(u32, u32, u32);
impl Version {
    fn parse(s: &str) -> Self {
        let mut numbers = s.split('.').map(|p| {
            p.split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or("")
                .parse()
                .unwrap_or(0)
        });
        Self(
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
        )
    }
}

fn payload_size(id: u8, data: &mut &[u8], version: Version) -> Result<usize, &'static str> {
    match id {
        0..=63 => Ok(1),
        64..=127 => Ok(2),
        172 if version >= Version(25, 2, 4) => Ok(3),
        128..=191 => Ok(4),
        _ => {
            let mut size = 0;
            for shift in [0, 7, 14, 21] {
                let (&byte, tail) = data.split_first().ok_or("truncated length")?;
                *data = tail;
                size |= usize::from(byte & 127) << shift;
                if byte < 128 && size <= MAX_PAYLOAD {
                    return Ok(size);
                }
            }
            Err("invalid or excessive payload length")
        }
    }
}

fn decode(bytes: &[u8], modern: bool) -> (String, &'static str) {
    // A single terminator after an odd-length narrow string also falls
    // on a high-byte boundary. Only inspect pairs before that terminator.
    let body = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let interleaved = body
        .as_chunks::<2>()
        .0
        .iter()
        .any(|pair| pair[0] != 0 && pair[1] == 0);
    let narrow_terminated = body.len() < bytes.len() && !body.contains(&0);
    if bytes.len().is_multiple_of(2) && (interleaved || (modern && !narrow_terminated)) {
        let words = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes(*p));
        let text: String = char::decode_utf16(words)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        return (text.trim_end_matches('\0').into(), "utf-16le");
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.trim_end_matches('\0').into(), "utf-8"),
        Err(_) => (
            bytes
                .iter()
                .map(|&b| char::from(b))
                .collect::<String>()
                .trim_end_matches('\0')
                .into(),
            "latin-1",
        ),
    }
}

#[derive(serde::Serialize)]
struct TextMetadata {
    channel: Option<u16>,
    encoding: &'static str,
}

fn parse_events(data: &[u8], out: &mut ExtractionBatch, limit: usize) -> Result<(), String> {
    let mut remaining = data;
    let mut channel = None;
    let mut version = Version::default();
    let mut count = 0;
    while let Some((&id, tail)) = remaining.split_first() {
        let event = 22 + data.len() - remaining.len();
        if count >= limit {
            return Err(format!("event limit at {event}"));
        }
        count += 1;
        remaining = tail;
        let len =
            payload_size(id, &mut remaining, version).map_err(|e| format!("{e} at {event}"))?;
        let offset = 22 + data.len() - remaining.len();
        let (payload, tail) = remaining
            .split_at_checked(len)
            .ok_or_else(|| format!("truncated event {id} at {event}"))?;
        remaining = tail;
        let anchor = || format!("event:{event}");
        match id {
            64 => channel = Some(u16::from_le_bytes([payload[0], payload[1]])),
            66 => out.fact(
                "flp.bpm",
                u16::from_le_bytes([payload[0], payload[1]]),
                anchor(),
            ),
            156 => out.fact(
                "flp.bpm",
                u32::from_le_bytes(payload.try_into().unwrap()) as f64 / 1000.,
                anchor(),
            ),
            199 => {
                let s = String::from_utf8_lossy(payload);
                let s = s.trim_end_matches('\0');
                version = Version::parse(s);
                out.fact("flp.version", s, anchor());
            }
            194 | 196 | 203 | 206 | 212 => {
                let (text, encoding) = decode(payload, version >= Version(11, 5, 0));
                if text.is_empty() {
                    continue;
                }
                if id == 196 {
                    out.references.push(Reference {
                        raw: text,
                        role: "sample".into(),
                        anchor: channel
                            .map(|id| format!("channel:{id}"))
                            .unwrap_or_else(anchor),
                        encoding: Some(encoding.into()),
                        byte_offset: Some(offset as u64),
                        uncertain: false,
                    });
                    continue;
                }
                let kind = match id {
                    194 => "title",
                    203 => "channel_name",
                    206 => "comment",
                    _ => "plugin_name",
                };
                out.fact(format!("flp.{kind}"), text.as_str(), anchor());
                out.segments.push(SegmentDraft {
                    kind: kind.into(),
                    locator: anchor(),
                    summary: text,
                    metadata: json!(TextMetadata { channel, encoding }),
                });
            }
            _ => {}
        }
    }
    Ok(())
}
