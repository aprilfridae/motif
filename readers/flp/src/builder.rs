//! Small deterministic fixtures for reader integration tests.
use super::Version;
use std::io::{Cursor, Write};
use zip::{result::ZipResult, write::SimpleFileOptions, ZipWriter};

fn text(data: &mut Vec<u8>, id: u8, s: &str, wide: bool) {
    let mut payload = if wide {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    } else {
        s.as_bytes().to_vec()
    };
    payload.push(0);
    if wide {
        payload.push(0)
    }
    data.push(id);
    let mut len = payload.len();
    while len >= 128 {
        data.push((len as u8 & 127) | 128);
        len >>= 7;
    }
    data.push(len as u8);
    data.extend(payload);
}

/// Each channel is an index and a literal sample path.
pub fn build_flp(
    version: &str,
    bpm: f64,
    title: &str,
    channels: &[(u16, &str)],
    utf16: bool,
) -> Vec<u8> {
    let mut data = vec![];
    text(&mut data, 199, version, false);
    data.extend([172, 0, 0, 0]);
    if Version::parse(version) < Version(25, 2, 4) {
        data.push(0)
    }
    data.push(156);
    data.extend(((bpm * 1000.).round() as u32).to_le_bytes());
    text(&mut data, 194, title, utf16);
    for &(index, path) in channels {
        data.push(64);
        data.extend(index.to_le_bytes());
        text(&mut data, 196, path, utf16);
    }
    let mut bytes = b"FLhd\x06\0\0\0\0\0".to_vec();
    bytes.extend((channels.len() as u16).to_le_bytes());
    bytes.extend(b"\x60\0FLdt");
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}

pub fn malformed_tail(flp: &[u8]) -> Vec<u8> {
    let mut data = flp.to_vec();
    data.extend([196, 128, 128, 128, 128, 0]);
    if data.len() >= 22 {
        let len = (data.len() - 22) as u32;
        data[18..22].copy_from_slice(&len.to_le_bytes());
    }
    data
}

pub fn zipped_flp(name: &str, flp: &[u8]) -> ZipResult<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(name, SimpleFileOptions::default())?;
    zip.write_all(flp)?;
    Ok(zip.finish()?.into_inner())
}
