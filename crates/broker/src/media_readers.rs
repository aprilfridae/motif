//! Pure-Rust design and document readers: raster (PNG/JPEG/WebP/GIF/BMP),
//! SVG, Photoshop PSD, and PDF metadata/text extraction.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::{Deserialize, Serialize};

const MAX_PDF_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PDF_PAGES: usize = 500;
const MAX_PDF_PAGE_TEXT_BYTES: usize = 64 * 1024;
const MAX_PDF_TOTAL_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_PDF_OUTLINE_DEPTH: usize = 6;
const MAX_PDF_OUTLINE_ENTRIES: usize = 500;
const MAX_SVG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PSD_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RASTER_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PSD_LAYERS: usize = 2048;
const MAX_PSD_NAME_BYTES: usize = 1024;
const MAX_PDF_ARRAY_DEPTH: usize = 32;
const MAX_PDF_PARSE_TOKENS: usize = 1_000_000;

/// Bounded file read: check metadata size first, then never read more than
/// `limit` bytes even if the file grows between metadata and open.
fn read_file_capped(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > limit {
        return None;
    }
    Some(buf)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PsdLayerInfo {
    pub name: String,
    pub visible: bool,
    pub bounds: Option<[i32; 4]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DesignExtract {
    pub width: u32,
    pub height: u32,
    pub color_mode: String,
    pub bit_depth: Option<u16>,
    pub palette_hex: Vec<String>,
    pub color_names: Vec<String>,
    pub layers: Vec<PsdLayerInfo>,
    pub text_snippets: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfPageText {
    pub page_number: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfOutlineItem {
    pub title: String,
    pub page: Option<usize>,
    pub level: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PdfExtract {
    pub page_count: usize,
    pub encrypted: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    pub pages: Vec<PdfPageText>,
    #[serde(default)]
    pub outline: Vec<PdfOutlineItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VideoExtract {
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub container: String,
    pub title: Option<String>,
    pub playable_in_browser: bool,
    pub warnings: Vec<String>,
}

pub fn extract_design(path: &Path, ext_lower: &str) -> Option<DesignExtract> {
    let ext = ext_lower.trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => extract_raster(path),
        "svg" => extract_svg(path),
        "psd" => extract_psd(path),
        _ => None,
    }
}

pub fn extract_pdf(path: &Path) -> Option<PdfExtract> {
    let data = read_file_capped(path, MAX_PDF_BYTES)?;
    let first_non_ws = data
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(data.len());
    if !data
        .get(first_non_ws..)
        .map(|rest| rest.starts_with(b"%PDF-"))
        .unwrap_or(false)
    {
        return None;
    }
    match extract_pdf_deep(&data) {
        Some(out) => Some(out),
        None => parse_pdf(&data),
    }
}

// ---------------------------------------------------------------------------
// Color helpers
// ---------------------------------------------------------------------------

fn classify_color(r: u8, g: u8, b: u8) -> &'static str {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let light = (max + min) / 2.0;

    // Near-neutral colors: distinguish dark / light / monochrome.
    if delta < 0.10 {
        if max < 0.22 {
            return "dark";
        }
        if min > 0.82 {
            return "light";
        }
        return "monochrome";
    }

    if max < 0.10 {
        return "dark";
    }

    let hue = if max == rf {
        60.0 * (((gf - bf) / delta) % 6.0)
    } else if max == gf {
        60.0 * ((bf - rf) / delta + 2.0)
    } else {
        60.0 * ((rf - gf) / delta + 4.0)
    };
    let hue = if hue < 0.0 { hue + 360.0 } else { hue };

    match hue {
        h if h < 15.0 => "red",
        h if h < 45.0 => {
            // Very dark/desaturated browns read as warm rather than orange.
            if light < 0.20 && delta < 0.25 {
                "warm"
            } else {
                "orange"
            }
        }
        h if h < 70.0 => "yellow",
        h if h < 165.0 => "green",
        h if h < 200.0 => "cool",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        h if h < 340.0 => "pink",
        _ => "red",
    }
}

fn hex_swatch(r: u8, g: u8, b: u8) -> String {
    format!("#{:02X}{:02X}{:02X}", r, g, b)
}

fn push_color(out: &mut DesignExtract, r: u8, g: u8, b: u8) {
    out.palette_hex.push(hex_swatch(r, g, b));
    let name = classify_color(r, g, b);
    if !out.color_names.iter().any(|n| n == name) {
        out.color_names.push(name.to_string());
    }
}

// ---------------------------------------------------------------------------
// Raster images
// ---------------------------------------------------------------------------

fn color_type_name(color: image::ColorType) -> String {
    use image::ColorType::*;
    match color {
        L8 => "Grayscale",
        La8 => "GrayscaleAlpha",
        Rgb8 => "RGB",
        Rgba8 => "RGBA",
        L16 => "Grayscale16",
        La16 => "GrayscaleAlpha16",
        Rgb16 => "RGB 16-bit",
        Rgba16 => "RGBA 16-bit",
        Rgb32F => "RGB 32-bit float",
        Rgba32F => "RGBA 32-bit float",
        _ => "Unknown",
    }
    .to_string()
}

fn extract_raster(path: &Path) -> Option<DesignExtract> {
    let bytes = read_file_capped(path, MAX_RASTER_BYTES)?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let width = img.width();
    let height = img.height();
    if width == 0 || height == 0 {
        return None;
    }
    let color_mode = color_type_name(img.color());
    let rgba = img.to_rgba8();

    const MAX_SAMPLES: u32 = 160;
    let step_x = (width / MAX_SAMPLES).max(1);
    let step_y = (height / MAX_SAMPLES).max(1);

    // Quantize to 4 bits per channel, accumulate summed channel values so each
    // bucket's centroid preserves the true dominant color.
    let mut buckets: HashMap<(u8, u8, u8), (u64, u64, u64, u64)> = HashMap::new();
    let mut y = 0u32;
    while y < height {
        let mut x = 0u32;
        while x < width {
            let px = rgba.get_pixel(x, y);
            if px[3] >= 16 {
                let key = (px[0] / 16, px[1] / 16, px[2] / 16);
                let entry = buckets.entry(key).or_insert((0, 0, 0, 0));
                entry.0 += 1;
                entry.1 += px[0] as u64;
                entry.2 += px[1] as u64;
                entry.3 += px[2] as u64;
            }
            x += step_x;
        }
        y += step_y;
    }

    let mut ranked: Vec<(u64, u8, u8, u8)> = buckets
        .into_values()
        .map(|(count, sr, sg, sb)| {
            let c = count.max(1);
            (
                count,
                (sr / c) as u8,
                (sg / c) as u8,
                (sb / c) as u8,
            )
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| (a.1, a.2, a.3).cmp(&(b.1, b.2, b.3)))
    });
    ranked.truncate(5);

    let mut out = DesignExtract {
        width,
        height,
        color_mode,
        ..Default::default()
    };
    for (_, r, g, b) in ranked {
        push_color(&mut out, r, g, b);
    }
    if out.palette_hex.is_empty() {
        out.warnings
            .push("image contains no opaque pixels".to_string());
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// SVG
// ---------------------------------------------------------------------------

fn extract_svg(path: &Path) -> Option<DesignExtract> {
    let bytes = read_file_capped(path, MAX_SVG_BYTES)?;
    let src = String::from_utf8_lossy(&bytes).into_owned();
    let lower = src.to_ascii_lowercase();
    let svg_pos = lower.find("<svg")?;
    let tag_rest = &src[svg_pos..];
    let tag = match tag_rest.find('>') {
        Some(end) => &tag_rest[..end],
        None => tag_rest,
    };

    let mut out = DesignExtract::default();

    let attr_width = find_attr(tag, "width").and_then(|v| parse_dimension(&v));
    let attr_height = find_attr(tag, "height").and_then(|v| parse_dimension(&v));
    let view_box = find_attr(tag, "viewbox").and_then(|v| parse_view_box(&v));

    let dims = match (attr_width, attr_height, view_box) {
        (Some(w), Some(h), _) => Some((w, h)),
        (None, None, Some((vw, vh))) => Some((vw, vh)),
        (Some(w), None, Some((_, vh))) => Some((w, vh)),
        (None, Some(h), Some((vw, _))) => Some((vw, h)),
        (Some(w), None, None) => Some((w, 0)),
        (None, Some(h), None) => Some((0, h)),
        _ => None,
    };
    if let Some((w, h)) = dims {
        out.width = w;
        out.height = h;
    } else {
        out.warnings
            .push("SVG dimensions could not be determined".to_string());
    }
    out.color_mode = "SVG".to_string();

    let mut snippets: Vec<String> = Vec::new();
    for tag_name in ["title", "desc", "text", "tspan"] {
        collect_tag_texts(&src, &lower, tag_name, &mut snippets);
    }
    out.text_snippets = snippets;

    let mut palette: Vec<String> = Vec::new();
    collect_svg_swatches(&src, &mut palette);
    for hex in palette {
        if let Some((r, g, b)) = parse_hex_color(&hex) {
            out.palette_hex.push(hex);
            let name = classify_color(r, g, b);
            if !out.color_names.iter().any(|n| n == name) {
                out.color_names.push(name.to_string());
            }
        }
    }

    Some(out)
}

fn find_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let nlen = name.len();
    let mut start = 0usize;
    while let Some(rel) = lower[start..].find(name) {
        let idx = start + rel;
        let before_ok = idx == 0
            || bytes
                .get(idx - 1)
                .map(|b| b.is_ascii_whitespace() || *b == b'<')
                .unwrap_or(false);
        let mut j = idx + nlen;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if before_ok && bytes.get(j) == Some(&b'=') {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            let quote = bytes[j];
            if quote == b'"' || quote == b'\'' {
                let vstart = j + 1;
                if let Some(rel_end) = tag[vstart..].find(quote as char) {
                    return Some(tag[vstart..vstart + rel_end].to_string());
                }
                return Some(tag[vstart..].to_string());
            }
            let vstart = j;
            let vend = tag[vstart..]
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .map(|o| vstart + o)
                .unwrap_or(tag.len());
            return Some(tag[vstart..vend].to_string());
        }
        start = idx + nlen;
        if start >= lower.len() {
            break;
        }
    }
    None
}

fn parse_dimension(raw: &str) -> Option<u32> {
    let s = raw.trim();
    if s.is_empty() || s.contains('%') {
        return None;
    }
    let mut end = 0usize;
    for (i, ch) in s.char_indices() {
        if ch.is_ascii_digit() || ch == '.' || ch == '+' || ch == '-' {
            end = i + ch.len_utf8();
        } else {
            break;
        }
    }
    let v: f64 = s[..end].parse().ok()?;
    if v.is_finite() && v > 0.0 && v < u32::MAX as f64 {
        Some(v.round() as u32)
    } else {
        None
    }
}

fn parse_view_box(raw: &str) -> Option<(u32, u32)> {
    let nums: Vec<f64> = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse::<f64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let w = nums[2];
    let h = nums[3];
    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        Some((w.round() as u32, h.round() as u32))
    } else {
        None
    }
}

fn strip_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            let decoded: Option<char> = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    if let Some(num) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(num, 16).ok().and_then(char::from_u32)
                    } else if let Some(num) = entity.strip_prefix('#') {
                        num.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(ch) = decoded {
                out.push(ch);
            } else {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_tag_texts(src: &str, lower: &str, tag: &str, out: &mut Vec<String>) {
    let open_pat = format!("<{}", tag);
    let close_pat = format!("</{}", tag);
    let mut idx = 0usize;
    while let Some(rel) = lower[idx..].find(&open_pat) {
        let open_pos = idx + rel;
        let after = open_pos + open_pat.len();
        let next_ok = lower
            .as_bytes()
            .get(after)
            .map(|b| b.is_ascii_whitespace() || *b == b'>')
            .unwrap_or(false);
        if !next_ok {
            idx = after;
            continue;
        }
        let Some(gt_rel) = lower[after..].find('>') else {
            break;
        };
        let content_start = after + gt_rel + 1;
        // Self-closing tag: <text ... />
        if content_start >= 2 && lower.as_bytes()[content_start - 2] == b'/' {
            idx = content_start;
            continue;
        }
        let Some(close_rel) = lower[content_start..].find(&close_pat) else {
            break;
        };
        let content_end = content_start + close_rel;
        let raw = &src[content_start..content_end];
        let cleaned = collapse_whitespace(&decode_xml_entities(&strip_tags(raw)));
        if !cleaned.is_empty() && !out.iter().any(|s| s == &cleaned) {
            out.push(cleaned);
        }
        idx = content_end + close_pat.len();
    }
}

fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

fn collect_svg_swatches(src: &str, palette: &mut Vec<String>) {
    const MAX_SWATCHES: usize = 64;
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let prev = if i > 0 { Some(bytes[i - 1]) } else { None };
            let blocked = prev
                .map(|p| p.is_ascii_alphanumeric() || p == b'(')
                .unwrap_or(false);
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            let n = j - (i + 1);
            if !blocked {
                let hex = if n == 6 || n == 8 {
                    Some(format!("#{}", src[i + 1..i + 7].to_ascii_uppercase()))
                } else if n == 3 || n == 4 {
                    let mut expanded = String::from("#");
                    for ch in src[i + 1..i + 4].chars() {
                        let up = ch.to_ascii_uppercase();
                        expanded.push(up);
                        expanded.push(up);
                    }
                    Some(expanded)
                } else {
                    None
                };
                if let Some(hex) = hex {
                    if !palette.contains(&hex) && palette.len() < MAX_SWATCHES {
                        palette.push(hex);
                    }
                }
            }
            i = if n > 0 { j } else { i + 1 };
        } else {
            i += 1;
        }
    }

    // Also pick up rgb(r, g, b) / rgb(r g b) values.
    let lower = src.to_ascii_lowercase();
    let mut start = 0usize;
    while palette.len() < MAX_SWATCHES {
        let Some(rel) = lower[start..].find("rgb(") else {
            break;
        };
        let pos = start + rel;
        let body_start = pos + 4;
        let Some(end_rel) = src[body_start..].find(')') else {
            break;
        };
        let body = &src[body_start..body_start + end_rel];
        let nums: Vec<u32> = body
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.trim().parse::<f64>().ok())
            .map(|v| v.round().clamp(0.0, 255.0) as u32)
            .collect();
        if nums.len() >= 3 {
            let hex = format!("#{:02X}{:02X}{:02X}", nums[0], nums[1], nums[2]);
            if !palette.contains(&hex) {
                palette.push(hex);
            }
        }
        start = body_start + end_rel + 1;
        if start >= lower.len() {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// PSD
// ---------------------------------------------------------------------------

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn skip(&mut self, n: usize) -> bool {
        let Some(end) = self.pos.checked_add(n) else {
            return false;
        };
        if end > self.data.len() {
            return false;
        }
        self.pos = end;
        true
    }

    fn read_u8(&mut self) -> Option<u8> {
        self.read_bytes(1).map(|b| b[0])
    }

    fn read_u16(&mut self) -> Option<u16> {
        let b = self.read_bytes(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_i16(&mut self) -> Option<i16> {
        let b = self.read_bytes(2)?;
        Some(i16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Option<u32> {
        let b = self.read_bytes(4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self) -> Option<i32> {
        let b = self.read_bytes(4)?;
        Some(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

fn extract_psd(path: &Path) -> Option<DesignExtract> {
    let data = read_file_capped(path, MAX_PSD_BYTES)?;
    parse_psd(&data)
}

fn parse_psd(data: &[u8]) -> Option<DesignExtract> {
    if data.len() < 26 || &data[0..4] != b"8BPS" {
        return None;
    }
    let version = u16::from_be_bytes([data[4], data[5]]);
    if version != 1 && version != 2 {
        return None;
    }
    let channels = u16::from_be_bytes([data[12], data[13]]);
    let height = u32::from_be_bytes([data[14], data[15], data[16], data[17]]);
    let width = u32::from_be_bytes([data[18], data[19], data[20], data[21]]);
    let bit_depth = u16::from_be_bytes([data[22], data[23]]);
    let mode_code = u16::from_be_bytes([data[24], data[25]]);
    if channels == 0 || width == 0 || height == 0 {
        return None;
    }
    let color_mode = match mode_code {
        0 => "Bitmap",
        1 => "Grayscale",
        2 => "Indexed",
        3 => "RGB",
        4 => "CMYK",
        5 => "Multichannel",
        6 => "Duotone",
        7 => "Lab",
        8 => "Grayscale",
        9 => "RGB",
        _ => "Unknown",
    };

    let mut out = DesignExtract {
        width,
        height,
        color_mode: color_mode.to_string(),
        bit_depth: Some(bit_depth),
        ..Default::default()
    };

    let mut c = Cursor::new(&data[26..]);

    // Color Mode Data section.
    let Some(cm_len) = c.read_u32() else {
        out.warnings
            .push("truncated PSD before color mode data".to_string());
        return Some(out);
    };
    if !c.skip(cm_len as usize) {
        out.warnings
            .push("truncated PSD color mode data section".to_string());
        return Some(out);
    }

    // Image Resources section.
    let Some(res_len) = c.read_u32() else {
        out.warnings
            .push("truncated PSD before image resources section".to_string());
        return Some(out);
    };
    if !c.skip(res_len as usize) {
        out.warnings
            .push("truncated PSD image resources section".to_string());
        return Some(out);
    }

    // Layer and Mask Information section.
    let Some(section_len) = c.read_u32() else {
        out.warnings
            .push("truncated PSD before layer section".to_string());
        return Some(out);
    };
    if section_len == 0 {
        // Flattened PSD with no layer metadata.
        return Some(out);
    }
    let declared = section_len as usize;
    let avail = declared.min(c.remaining());
    if declared > c.remaining() {
        out.warnings
            .push("truncated PSD layer and mask information section".to_string());
    }
    let Some(section) = c.read_bytes(avail) else {
        return Some(out);
    };

    let mut sc = Cursor::new(section);
    let Some(layer_info_len) = sc.read_u32() else {
        out.warnings
            .push("truncated PSD layer info length".to_string());
        return Some(out);
    };
    if layer_info_len == 0 {
        return Some(out);
    }
    let layer_declared = layer_info_len as usize;
    let layer_avail = layer_declared.min(sc.remaining());
    if layer_declared > sc.remaining() {
        out.warnings
            .push("truncated PSD layer info section".to_string());
    }
    let Some(layer_body) = sc.read_bytes(layer_avail) else {
        return Some(out);
    };
    parse_psd_layers(layer_body, &mut out);
    Some(out)
}

fn parse_psd_layers(body: &[u8], out: &mut DesignExtract) {
    let mut c = Cursor::new(body);
    let Some(raw_count) = c.read_i16() else {
        out.warnings
            .push("truncated PSD layer count".to_string());
        return;
    };
    let declared_count = raw_count.unsigned_abs() as usize;
    let count = declared_count.min(MAX_PSD_LAYERS);
    if declared_count > MAX_PSD_LAYERS {
        out.warnings.push(format!(
            "PSD declares {declared_count} layers; capped at {MAX_PSD_LAYERS}"
        ));
    }
    for index in 0..count {
        match parse_psd_layer_record(&mut c) {
            Some(layer) => out.layers.push(layer),
            None => {
                out.warnings.push(format!(
                    "truncated PSD layer record after {} layer(s)",
                    index
                ));
                break;
            }
        }
    }
}

fn parse_psd_layer_record(c: &mut Cursor<'_>) -> Option<PsdLayerInfo> {
    let top = c.read_i32()?;
    let left = c.read_i32()?;
    let bottom = c.read_i32()?;
    let right = c.read_i32()?;

    let channel_count = c.read_u16()?;
    if channel_count > 1024 {
        return None;
    }
    for _ in 0..channel_count {
        let _channel_id = c.read_i16()?;
        let _channel_len = c.read_u32()?;
    }

    let blend_sig = c.read_bytes(4)?;
    if blend_sig != b"8BIM" && blend_sig != b"8B64" {
        return None;
    }
    let _blend_key = c.read_bytes(4)?;
    let _opacity = c.read_u8()?;
    let _clipping = c.read_u8()?;
    let flags = c.read_u8()?;
    let _filler = c.read_u8()?;

    let extra_len = c.read_u32()? as usize;
    let extra_avail = extra_len.min(c.remaining());
    let extra = c.read_bytes(extra_avail)?;

    // Bit 1 set means the layer is hidden.
    let visible = (flags & 0x02) == 0;
    let bounds = Some([left, top, right, bottom]);

    let mut ec = Cursor::new(extra);
    let mut name = String::new();

    // Layer mask data.
    if let Some(mask_len) = ec.read_u32() {
        let mask_avail = (mask_len as usize).min(ec.remaining());
        let _ = ec.read_bytes(mask_avail);
    }
    // Blending ranges.
    if let Some(blend_len) = ec.read_u32() {
        let blend_avail = (blend_len as usize).min(ec.remaining());
        let _ = ec.read_bytes(blend_avail);
    }
    // Pascal layer name, padded to a multiple of 4 bytes including length byte.
    if let Some(name_len) = ec.read_u8() {
        let n = (name_len as usize).min(ec.remaining());
        if let Some(bytes) = ec.read_bytes(n) {
            let take = bytes.len().min(MAX_PSD_NAME_BYTES);
            name = String::from_utf8_lossy(&bytes[..take])
                .trim_end_matches('\0')
                .to_string();
        }
        let total = 1 + name_len as usize;
        let pad = (4 - (total % 4)) % 4;
        let pad_avail = pad.min(ec.remaining());
        let _ = ec.read_bytes(pad_avail);
    }
    // Additional layer information blocks (8BIM / 8B64 keys).
    while ec.remaining() >= 12 {
        let Some(sig) = ec.read_bytes(4) else {
            break;
        };
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        let Some(key) = ec.read_bytes(4) else {
            break;
        };
        let Some(block_len) = ec.read_u32() else {
            break;
        };
        let block_declared = block_len as usize;
        let block_avail = block_declared.min(ec.remaining());
        let Some(block) = ec.read_bytes(block_avail) else {
            break;
        };
        if key == b"luni" {
            if let Some(unicode_name) = parse_psd_luni(block) {
                if !unicode_name.is_empty() {
                    name = unicode_name;
                }
            }
        }
        if block_avail < block_declared {
            break;
        }
    }

    Some(PsdLayerInfo {
        name,
        visible,
        bounds,
    })
}

fn parse_psd_luni(block: &[u8]) -> Option<String> {
    if block.len() < 4 {
        return None;
    }
    let char_count = u32::from_be_bytes([block[0], block[1], block[2], block[3]]) as usize;
    let data = &block[4..];
    let available_units = data.len() / 2;
    let max_units = MAX_PSD_NAME_BYTES / 2;
    let units_to_read = if char_count == 0 {
        available_units
    } else {
        char_count.min(available_units)
    }
    .min(max_units);
    let mut units = Vec::with_capacity(units_to_read);
    for i in 0..units_to_read {
        let unit = u16::from_be_bytes([data[2 * i], data[2 * i + 1]]);
        units.push(unit);
    }
    let decoded = String::from_utf16_lossy(&units);
    let trimmed = decoded.trim_end_matches('\0').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

const MAX_DECOMPRESSED_STREAM: usize = 4 * 1024 * 1024;
const MAX_AGGREGATE_DECOMPRESSED: usize = 8 * 1024 * 1024;

fn push_pdf_warning(warnings: &mut Vec<String>, msg: impl Into<String>) {
    let msg = msg.into();
    if warnings.len() < 64 && !warnings.iter().any(|w| w == &msg) {
        warnings.push(msg);
    }
}

fn extract_pdf_deep(data: &[u8]) -> Option<PdfExtract> {
    let loaded = catch_unwind(AssertUnwindSafe(|| Document::load_mem(data)));
    let doc = match loaded {
        Ok(Ok(doc)) => doc,
        _ => return None,
    };

    let mut out = PdfExtract::default();
    out.encrypted = doc.is_encrypted() || contains_name_token(data, b"/Encrypt");

    let pages_map = catch_unwind(AssertUnwindSafe(|| doc.get_pages())).unwrap_or_default();
    let total_pages = pages_map.len();
    out.page_count = total_pages.min(MAX_PDF_PAGES);
    if total_pages > MAX_PDF_PAGES {
        push_pdf_warning(
            &mut out.warnings,
            format!("PDF has {total_pages} pages; only the first {MAX_PDF_PAGES} were processed"),
        );
    }

    if let Ok(info_obj) = doc.trailer.get(b"Info") {
        if let Some(info) = pdf_resolve_dict(&doc, info_obj) {
            out.title = pdf_info_string(&doc, info, b"Title");
            out.author = pdf_info_string(&doc, info, b"Author");
            out.subject = pdf_info_string(&doc, info, b"Subject");
        }
    }

    if out.encrypted {
        out.warnings
            .push("PDF is encrypted; text extraction skipped".to_string());
        if out.page_count == 0 {
            out.warnings
                .push("no pages detected in encrypted PDF".to_string());
        }
        return Some(out);
    }

    let mut pages_by_id: HashMap<ObjectId, usize> = HashMap::new();
    for (page_num, page_id) in &pages_map {
        pages_by_id.insert(*page_id, *page_num as usize);
    }
    out.outline = extract_pdf_outline(&doc, &pages_by_id, &mut out.warnings);

    let mut total_text_bytes = 0usize;
    let mut total_cap_warned = false;
    for (page_num, page_id) in pages_map.iter().take(MAX_PDF_PAGES) {
        if total_text_bytes >= MAX_PDF_TOTAL_TEXT_BYTES {
            if !total_cap_warned {
                push_pdf_warning(
                    &mut out.warnings,
                    "PDF extracted text exceeded 4 MiB total cap; remaining pages skipped",
                );
            }
            break;
        }
        let page_numbers = [*page_num];
        let mut extracted = match catch_unwind(AssertUnwindSafe(|| {
            doc.extract_text(&page_numbers)
        })) {
            Ok(Ok(text)) => normalize_pdf_text(&text),
            Ok(Err(_)) => {
                push_pdf_warning(&mut out.warnings, "PDF page text extraction failed");
                String::new()
            }
            Err(_) => {
                push_pdf_warning(&mut out.warnings, "PDF page text extraction panicked");
                String::new()
            }
        };

        if extracted.is_empty() {
            let content = catch_unwind(AssertUnwindSafe(|| doc.get_page_content(*page_id)))
                .ok()
                .and_then(|res| res.ok())
                .unwrap_or_default();
            let blocks = extract_pdf_bt_blocks(&content);
            if !blocks.is_empty() {
                extracted = normalize_pdf_text(&blocks.join("\n"));
            }
        }

        if extracted.is_empty() && pdf_page_has_decompress_error(&doc, *page_id) {
            push_pdf_warning(
                &mut out.warnings,
                "failed to decompress PDF page content stream",
            );
        }

        if extracted.is_empty() {
            continue;
        }

        if truncate_utf8(&mut extracted, MAX_PDF_PAGE_TEXT_BYTES) {
            push_pdf_warning(
                &mut out.warnings,
                "PDF page text exceeded 64 KiB cap; truncated",
            );
        }
        let remaining = MAX_PDF_TOTAL_TEXT_BYTES.saturating_sub(total_text_bytes);
        if extracted.len() > remaining {
            truncate_utf8(&mut extracted, remaining);
            if !total_cap_warned {
                push_pdf_warning(
                    &mut out.warnings,
                    "PDF extracted text exceeded 4 MiB total cap; truncated",
                );
                total_cap_warned = true;
            }
        }
        if !extracted.is_empty() {
            total_text_bytes += extracted.len();
            out.pages.push(PdfPageText {
                page_number: *page_num as usize,
                text: extracted,
            });
        }
    }

    if out.page_count == 0 && out.pages.is_empty() {
        push_pdf_warning(&mut out.warnings, "no pages detected in PDF");
    }
    Some(out)
}

fn pdf_resolve_object<'a>(
    doc: &'a Document,
    mut obj: &'a Object,
    max_hops: usize,
) -> Option<&'a Object> {
    for _ in 0..max_hops {
        match obj {
            Object::Reference(id) => obj = doc.get_object(*id).ok()?,
            _ => return Some(obj),
        }
    }
    match obj {
        Object::Reference(_) => None,
        _ => Some(obj),
    }
}

fn pdf_resolve_dict<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    pdf_resolve_object(doc, obj, 8).and_then(|resolved| resolved.as_dict().ok())
}

fn pdf_info_string(doc: &Document, info: &Dictionary, key: &[u8]) -> Option<String> {
    let obj = pdf_resolve_object(doc, info.get(key).ok()?, 8)?;
    let raw = match obj {
        Object::String(bytes, _) => bytes,
        _ => return None,
    };
    let decoded = decode_pdf_text_string(raw);
    let trimmed = decoded
        .trim_matches(|c: char| c.is_control() || c.is_whitespace())
        .to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(2048).collect())
    }
}

fn pdf_doc_encoding_char(b: u8) -> char {
    match b {
        0x18 => '\u{02D8}',
        0x19 => '\u{02C7}',
        0x1A => '\u{02C6}',
        0x1B => '\u{02D9}',
        0x1C => '\u{02DD}',
        0x1D => '\u{02DB}',
        0x1E => '\u{02DA}',
        0x1F => '\u{02DC}',
        0x80 => '\u{2022}',
        0x81 => '\u{2020}',
        0x82 => '\u{2021}',
        0x83 => '\u{2026}',
        0x84 => '\u{2014}',
        0x85 => '\u{2013}',
        0x86 => '\u{0192}',
        0x87 => '\u{2044}',
        0x88 => '\u{2039}',
        0x89 => '\u{203A}',
        0x8A => '\u{2212}',
        0x8B => '\u{2030}',
        0x8C => '\u{201E}',
        0x8D => '\u{201C}',
        0x8E => '\u{201D}',
        0x8F => '\u{2018}',
        0x90 => '\u{2019}',
        0x91 => '\u{201A}',
        0x92 => '\u{2122}',
        0x93 => '\u{FB01}',
        0x94 => '\u{FB02}',
        0x95 => '\u{0141}',
        0x96 => '\u{0152}',
        0x97 => '\u{0160}',
        0x98 => '\u{0178}',
        0x99 => '\u{017D}',
        0x9A => '\u{0131}',
        0x9B => '\u{0142}',
        0x9C => '\u{0153}',
        0x9D => '\u{0161}',
        0x9E => '\u{017E}',
        0x9F => '\u{FFFD}',
        0xA0 => '\u{20AC}',
        _ => char::from_u32(b as u32).unwrap_or('\u{FFFD}'),
    }
}

fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let slice = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    if let Ok(s) = std::str::from_utf8(slice) {
        return s.to_string();
    }
    slice
        .iter()
        .map(|&b| {
            if b == 0 {
                '\0'
            } else if b < 0x80 {
                b as char
            } else {
                pdf_doc_encoding_char(b)
            }
        })
        .filter(|&c| c != '\0')
        .collect()
}

fn normalize_pdf_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch.is_control() {
            if ch == '\t' {
                out.push(' ');
            }
            continue;
        }
        if ch.is_whitespace() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_pdf_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for raw_line in normalized.split('\n') {
        let cleaned = normalize_pdf_line(raw_line);
        if cleaned.is_empty() {
            if lines.last().map(|l| !l.is_empty()).unwrap_or(false) {
                lines.push(String::new());
            }
        } else {
            lines.push(cleaned);
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n")
}

fn truncate_utf8(s: &mut String, max_bytes: usize) -> bool {
    if s.len() <= max_bytes {
        return false;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s.truncate(idx);
    true
}

fn pdf_page_has_decompress_error(doc: &Document, page_id: ObjectId) -> bool {
    for stream_id in doc.get_page_contents(page_id) {
        if let Ok(stream) = doc.get_object(stream_id).and_then(Object::as_stream) {
            if stream.dict.get(b"Filter").is_ok() && stream.decompressed_content().is_err() {
                return true;
            }
        }
    }
    false
}

fn extract_pdf_outline(
    doc: &Document,
    pages_by_id: &HashMap<ObjectId, usize>,
    warnings: &mut Vec<String>,
) -> Vec<PdfOutlineItem> {
    let mut items: Vec<PdfOutlineItem> = Vec::new();
    let catalog = match catch_unwind(AssertUnwindSafe(|| doc.catalog())) {
        Ok(Ok(cat)) => cat,
        _ => return items,
    };
    let root_dict = match catalog
        .get(b"Outlines")
        .ok()
        .and_then(|obj| pdf_resolve_dict(doc, obj))
    {
        Some(d) => d,
        None => return items,
    };
    let first = match root_dict.get(b"First") {
        Ok(obj) => obj,
        Err(_) => return items,
    };

    let mut stack: Vec<(&Object, usize)> = vec![(first, 1)];
    let mut visited: HashSet<ObjectId> = HashSet::new();
    let mut iterations = 0usize;
    while let Some((raw, level)) = stack.pop() {
        if items.len() >= MAX_PDF_OUTLINE_ENTRIES || iterations >= 4096 {
            if !items.is_empty() {
                push_pdf_warning(warnings, "PDF outline capped at 500 entries");
            }
            break;
        }
        iterations += 1;
        if level > MAX_PDF_OUTLINE_DEPTH {
            continue;
        }
        let (id_opt, resolved) = match raw {
            Object::Reference(id) => match doc.get_object(*id) {
                Ok(obj) => (Some(*id), obj),
                Err(_) => continue,
            },
            other => (None, other),
        };
        if let Some(id) = id_opt {
            if !visited.insert(id) {
                continue;
            }
        }
        let dict = match resolved.as_dict() {
            Ok(d) => d,
            Err(_) => continue,
        };
        let title = dict
            .get(b"Title")
            .ok()
            .and_then(|obj| pdf_resolve_object(doc, obj, 8))
            .and_then(|obj| match obj {
                Object::String(bytes, _) => Some(decode_pdf_text_string(bytes)),
                _ => None,
            })
            .map(|s| {
                normalize_pdf_line(&s)
                    .trim_matches(|c: char| c.is_control())
                    .chars()
                    .take(512)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());
        if let Some(title) = title {
            let page = resolve_outline_page(doc, dict, pages_by_id);
            items.push(PdfOutlineItem { title, page, level });
        }
        if let Ok(next) = dict.get(b"Next") {
            stack.push((next, level));
        }
        if level < MAX_PDF_OUTLINE_DEPTH {
            if let Ok(child) = dict.get(b"First") {
                stack.push((child, level + 1));
            }
        }
    }
    items
}

fn resolve_outline_page(
    doc: &Document,
    dict: &Dictionary,
    pages_by_id: &HashMap<ObjectId, usize>,
) -> Option<usize> {
    if let Ok(dest) = dict.get(b"Dest") {
        if let Some(page) = resolve_pdf_destination(doc, dest, pages_by_id, 0) {
            return Some(page);
        }
    }
    if let Ok(action_obj) = dict.get(b"A") {
        if let Some(action) = pdf_resolve_dict(doc, action_obj) {
            let is_goto = action
                .get(b"S")
                .ok()
                .and_then(|obj| pdf_resolve_object(doc, obj, 8))
                .and_then(|obj| match obj {
                    Object::Name(name) => std::str::from_utf8(name).ok(),
                    _ => None,
                })
                .map(|name| name == "GoTo")
                .unwrap_or(false);
            if is_goto {
                if let Ok(dest) = action.get(b"D") {
                    if let Some(page) = resolve_pdf_destination(doc, dest, pages_by_id, 0) {
                        return Some(page);
                    }
                }
            }
        }
    }
    None
}

fn resolve_pdf_destination(
    doc: &Document,
    raw: &Object,
    pages_by_id: &HashMap<ObjectId, usize>,
    depth: usize,
) -> Option<usize> {
    if depth > 4 {
        return None;
    }
    match raw {
        Object::Array(items) => {
            let first = items.first()?;
            match first {
                Object::Reference(id) => pages_by_id.get(id).copied(),
                Object::Integer(idx) if *idx >= 0 => Some(*idx as usize + 1),
                other => match pdf_resolve_object(doc, other, 8)? {
                    Object::Reference(id) => pages_by_id.get(id).copied(),
                    Object::Integer(idx) if *idx >= 0 => Some(*idx as usize + 1),
                    _ => None,
                },
            }
        }
        Object::Integer(idx) if *idx >= 0 => Some(*idx as usize + 1),
        Object::Name(name) => lookup_named_destination(doc, name, pages_by_id, depth + 1),
        Object::String(bytes, _) => {
            lookup_named_destination(doc, bytes, pages_by_id, depth + 1)
        }
        Object::Reference(_) => {
            let resolved = pdf_resolve_object(doc, raw, 8)?;
            resolve_pdf_destination(doc, resolved, pages_by_id, depth + 1)
        }
        Object::Dictionary(dict) => {
            if let Ok(inner) = dict.get(b"D") {
                resolve_pdf_destination(doc, inner, pages_by_id, depth + 1)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn lookup_named_destination(
    doc: &Document,
    key: &[u8],
    pages_by_id: &HashMap<ObjectId, usize>,
    depth: usize,
) -> Option<usize> {
    if depth > 6 {
        return None;
    }
    let catalog = doc.catalog().ok()?;
    if let Ok(dests_obj) = catalog.get(b"Dests") {
        if let Some(dests) = pdf_resolve_dict(doc, dests_obj) {
            if let Ok(value) = dests.get(key) {
                if let Some(page) = resolve_pdf_destination(doc, value, pages_by_id, depth + 1) {
                    return Some(page);
                }
            }
        }
    }
    let names_obj = catalog.get(b"Names").ok()?;
    let names = pdf_resolve_dict(doc, names_obj)?;
    let dests_obj = names.get(b"Dests").ok()?;
    let mut stack: Vec<(&Object, usize)> = vec![(dests_obj, 0)];
    let mut visited: HashSet<ObjectId> = HashSet::new();
    let mut iterations = 0usize;
    while let Some((raw_node, node_depth)) = stack.pop() {
        if iterations >= 512 || node_depth > 8 {
            break;
        }
        iterations += 1;
        let (id_opt, node) = match raw_node {
            Object::Reference(id) => match doc.get_object(*id) {
                Ok(obj) => (Some(*id), obj),
                Err(_) => continue,
            },
            other => (None, other),
        };
        if let Some(id) = id_opt {
            if !visited.insert(id) {
                continue;
            }
        }
        let dict = match node.as_dict() {
            Ok(d) => d,
            Err(_) => continue,
        };
        if let Ok(names_arr) = dict.get(b"Names").and_then(Object::as_array) {
            let mut i = 0usize;
            while i + 1 < names_arr.len() {
                let matches_key = match &names_arr[i] {
                    Object::String(bytes, _) => bytes.as_slice() == key,
                    Object::Name(bytes) => bytes.as_slice() == key,
                    _ => false,
                };
                if matches_key {
                    if let Some(page) = resolve_pdf_destination(
                        doc,
                        &names_arr[i + 1],
                        pages_by_id,
                        depth + 1,
                    ) {
                        return Some(page);
                    }
                }
                i += 2;
            }
        }
        if let Ok(kids) = dict.get(b"Kids").and_then(Object::as_array) {
            for kid in kids {
                stack.push((kid, node_depth + 1));
            }
        }
    }
    None
}

fn parse_pdf(data: &[u8]) -> Option<PdfExtract> {
    let first_non_ws = data
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(data.len());
    if !data[first_non_ws..].starts_with(b"%PDF-") {
        return None;
    }

    let mut out = PdfExtract::default();
    let encrypted = contains_name_token(data, b"/Encrypt");
    out.encrypted = encrypted;
    if encrypted {
        out.warnings
            .push("PDF is encrypted; text extraction skipped".to_string());
    }

    // Raw page object count is still readable even for encrypted PDFs.
    let mut page_count = count_pdf_page_objects(data);
    if page_count == 0 {
        if let Some(count) = count_from_pages_tree(data) {
            page_count = count;
        }
    }

    out.title = find_pdf_info_string(data, b"/Title");
    out.author = find_pdf_info_string(data, b"/Author");

    // When encrypted, do not attempt to decode streams or extract page text;
    // just return the structural summary with a warning.
    if encrypted {
        if page_count == 0 {
            out.warnings
                .push("no pages detected in encrypted PDF".to_string());
        }
        out.page_count = page_count;
        return Some(out);
    }

    // Streams are processed incrementally under a document-wide 8 MiB
    // decompressed budget; each decoded buffer is dropped right after parsing.
    let mut pages: Vec<PdfPageText> = Vec::new();
    let mut stream_title = out.title.clone();
    let mut stream_author = out.author.clone();
    {
        let mut stream_warnings = Vec::new();
        process_pdf_streams(data, &mut stream_warnings, |stream| {
            let blocks = extract_pdf_bt_blocks(stream);
            let text = blocks.join("\n");
            let text = text.trim().to_string();
            if !text.is_empty() {
                let page_number = pages.len() + 1;
                pages.push(PdfPageText { page_number, text });
            }
            if stream_title.is_none() {
                stream_title = find_pdf_info_string(stream, b"/Title");
            }
            if stream_author.is_none() {
                stream_author = find_pdf_info_string(stream, b"/Author");
            }
        });
        out.warnings.extend(stream_warnings);
    }
    out.pages = pages;
    if out.title.is_none() {
        out.title = stream_title;
    }
    if out.author.is_none() {
        out.author = stream_author;
    }

    // Uncompressed PDFs (or content outside streams) fall back to raw scanning.
    if out.pages.is_empty() {
        let blocks = extract_pdf_bt_blocks(data);
        let text = blocks.join("\n").trim().to_string();
        if !text.is_empty() {
            out.pages.push(PdfPageText {
                page_number: 1,
                text,
            });
        }
    }

    if page_count == 0 && !out.pages.is_empty() {
        page_count = out.pages.len();
    }
    out.page_count = page_count;
    if page_count == 0 && out.pages.is_empty() {
        out.warnings.push("no pages detected in PDF".to_string());
    }
    Some(out)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

fn is_pdf_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn contains_name_token(data: &[u8], name: &[u8]) -> bool {
    let mut start = 0usize;
    while let Some(rel) = find_subslice(&data[start..], name) {
        let end = start + rel + name.len();
        let next_ok = data
            .get(end)
            .map(|b| is_pdf_delimiter(*b))
            .unwrap_or(true);
        if next_ok {
            return true;
        }
        start = start + rel + 1;
    }
    false
}

fn skip_pdf_ws(data: &[u8], i: &mut usize) {
    while *i < data.len() {
        let b = data[*i];
        if b.is_ascii_whitespace() || matches!(b, 0x00 | 0x0c) {
            *i += 1;
        } else if b == b'%' {
            while *i < data.len() && data[*i] != b'\n' && data[*i] != b'\r' {
                *i += 1;
            }
        } else {
            break;
        }
    }
}

fn count_pdf_page_objects(data: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    while i < data.len() {
        let Some(rel) = find_subslice(&data[i..], b"/Type") else {
            break;
        };
        let pos = i + rel;
        let mut j = pos + 5;
        if j < data.len() && !is_pdf_delimiter(data[j]) {
            i = j;
            continue;
        }
        skip_pdf_ws(data, &mut j);
        if data.get(j) == Some(&b'/') {
            let name_start = j + 1;
            let mut k = name_start;
            while k < data.len() && !is_pdf_delimiter(data[k]) {
                k += 1;
            }
            if &data[name_start..k] == b"Page" {
                count += 1;
            }
            i = k.max(pos + 5);
        } else {
            i = j.max(pos + 5);
        }
    }
    count
}

fn count_from_pages_tree(data: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    while i < data.len() {
        let rel = find_subslice(&data[i..], b"/Type")?;
        let pos = i + rel;
        let mut j = pos + 5;
        skip_pdf_ws(data, &mut j);
        if data.get(j) == Some(&b'/') {
            let name_start = j + 1;
            let mut k = name_start;
            while k < data.len() && !is_pdf_delimiter(data[k]) {
                k += 1;
            }
            if &data[name_start..k] == b"Pages" {
                let window_end = (k + 512).min(data.len());
                if let Some(crel) = find_subslice(&data[k..window_end], b"/Count") {
                    let mut n = k + crel + 6;
                    skip_pdf_ws(data, &mut n);
                    let num_start = n;
                    while n < data.len() && data[n].is_ascii_digit() {
                        n += 1;
                    }
                    if n > num_start {
                        if let Ok(v) = std::str::from_utf8(&data[num_start..n])
                            .unwrap_or("")
                            .parse::<usize>()
                        {
                            if v > 0 {
                                return Some(v);
                            }
                        }
                    }
                }
            }
            i = k.max(pos + 5);
        } else {
            i = j.max(pos + 5);
        }
    }
    None
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_pdf_literal(data: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut depth = 1usize;
    let mut i = start;
    while i < data.len() {
        let b = data[i];
        if b == b'\\' {
            i += 1;
            if i >= data.len() {
                break;
            }
            let esc = data[i];
            match esc {
                b'n' => {
                    out.push(b'\n');
                    i += 1;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 1;
                }
                b't' => {
                    out.push(b'\t');
                    i += 1;
                }
                b'b' => {
                    out.push(0x08);
                    i += 1;
                }
                b'f' => {
                    out.push(0x0c);
                    i += 1;
                }
                b'(' | b')' | b'\\' => {
                    out.push(esc);
                    i += 1;
                }
                b'\r' => {
                    i += 1;
                    if i < data.len() && data[i] == b'\n' {
                        i += 1;
                    }
                }
                b'\n' => {
                    i += 1;
                }
                b'0'..=b'7' => {
                    let mut val = 0u32;
                    for _ in 0..3 {
                        if i < data.len() && (b'0'..=b'7').contains(&data[i]) {
                            val = val * 8 + (data[i] - b'0') as u32;
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                }
                other => {
                    out.push(other);
                    i += 1;
                }
            }
        } else if b == b'(' {
            depth += 1;
            out.push(b);
            i += 1;
        } else if b == b')' {
            depth -= 1;
            i += 1;
            if depth == 0 {
                break;
            }
            out.push(b);
        } else {
            out.push(b);
            i += 1;
        }
    }
    (out, i)
}

fn parse_pdf_hex(data: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut hi: Option<u8> = None;
    let mut i = start;
    while i < data.len() {
        let b = data[i];
        i += 1;
        if b == b'>' {
            break;
        }
        if let Some(v) = hex_val(b) {
            if let Some(h) = hi.take() {
                out.push((h << 4) | v);
            } else {
                hi = Some(v);
            }
        } else if b.is_ascii_whitespace() {
            continue;
        } else {
            break;
        }
    }
    if let Some(h) = hi {
        out.push(h << 4);
    }
    (out, i)
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let utf8_slice = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    if let Ok(s) = std::str::from_utf8(utf8_slice) {
        return s.to_string();
    }
    // Latin-1 fallback (close enough for PDFDocEncoding legacy metadata).
    utf8_slice
        .iter()
        .map(|&b| {
            if b == 0 {
                '\0'
            } else if b < 0x80 {
                b as char
            } else {
                char::from_u32(b as u32).unwrap_or('?')
            }
        })
        .collect::<String>()
        .replace('\0', "")
}

fn parse_pdf_string_at(data: &[u8], mut pos: usize) -> Option<(String, usize)> {
    skip_pdf_ws(data, &mut pos);
    match data.get(pos)? {
        b'(' => {
            let (bytes, next) = parse_pdf_literal(data, pos + 1);
            let s = decode_pdf_bytes(&bytes);
            let s = s.trim().to_string();
            if s.is_empty() {
                None
            } else {
                Some((s, next))
            }
        }
        b'<' => {
            if data.get(pos + 1) == Some(&b'<') {
                return None;
            }
            let (bytes, next) = parse_pdf_hex(data, pos + 1);
            let s = decode_pdf_bytes(&bytes);
            let s = s.trim().to_string();
            if s.is_empty() {
                None
            } else {
                Some((s, next))
            }
        }
        _ => None,
    }
}

fn find_pdf_info_string(data: &[u8], key: &[u8]) -> Option<String> {
    let mut start = 0usize;
    while let Some(rel) = find_subslice(&data[start..], key) {
        let pos = start + rel;
        let after = pos + key.len();
        if let Some(next) = data.get(after) {
            if !is_pdf_delimiter(*next) {
                start = after;
                continue;
            }
        }
        if let Some((value, _)) = parse_pdf_string_at(data, after) {
            if value.chars().count() <= 1024
                && value
                    .chars()
                    .all(|c| !c.is_control() || c == '\n' || c == '\t' || c == '\r')
            {
                return Some(value);
            }
        }
        start = after;
    }
    None
}

fn process_pdf_streams<F: FnMut(&[u8])>(
    data: &[u8],
    warnings: &mut Vec<String>,
    mut on_stream: F,
) {
    let mut remaining_budget = MAX_AGGREGATE_DECOMPRESSED;
    let mut aggregate_warned = false;
    let mut search_from = 0usize;

    while let Some(rel) = find_subslice(&data[search_from..], b"stream") {
        let kw_pos = search_from + rel;
        // Skip the "stream" inside "endstream".
        if kw_pos >= 3 && &data[kw_pos - 3..kw_pos] == b"end" {
            search_from = kw_pos + 6;
            continue;
        }
        let mut data_start = kw_pos + 6;
        if data.get(data_start) == Some(&b'\r') {
            data_start += 1;
            if data.get(data_start) == Some(&b'\n') {
                data_start += 1;
            }
        } else if data.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            search_from = kw_pos + 6;
            continue;
        }

        let Some(end_rel) = find_subslice(&data[data_start..], b"endstream") else {
            warnings.push("truncated PDF: stream missing endstream".to_string());
            break;
        };
        let end_pos = data_start + end_rel;
        let mut data_end = end_pos;
        if data_end > data_start && data[data_end - 1] == b'\n' {
            data_end -= 1;
            if data_end > data_start && data[data_end - 1] == b'\r' {
                data_end -= 1;
            }
        } else if data_end > data_start && data[data_end - 1] == b'\r' {
            data_end -= 1;
        }
        let raw = &data[data_start..data_end];

        let dict_start = kw_pos.saturating_sub(2048).max(search_from);
        let dict = &data[dict_start..kw_pos];
        let is_flate = contains_bytes(dict, b"/FlateDecode");
        let has_filter = contains_bytes(dict, b"/Filter");

        if is_flate {
            if remaining_budget == 0 {
                if !aggregate_warned {
                    warnings.push(
                        "PDF aggregate decompressed stream budget (8 MiB) exceeded; skipped remaining streams"
                            .to_string(),
                    );
                    aggregate_warned = true;
                }
            } else {
                let cap = MAX_DECOMPRESSED_STREAM.min(remaining_budget);
                if let Some(decoded) = decompress_flate(raw, cap, warnings) {
                    remaining_budget = remaining_budget.saturating_sub(decoded.len());
                    on_stream(&decoded);
                }
            }
        } else if !has_filter {
            if raw.len() > MAX_DECOMPRESSED_STREAM {
                warnings.push("PDF stream exceeded 4 MiB cap; skipped".to_string());
            } else if remaining_budget == 0 {
                if !aggregate_warned {
                    warnings.push(
                        "PDF aggregate decompressed stream budget (8 MiB) exceeded; skipped remaining streams"
                            .to_string(),
                    );
                    aggregate_warned = true;
                }
            } else {
                let take = raw.len().min(remaining_budget);
                if take < raw.len() {
                    warnings.push(
                        "PDF aggregate decompressed stream budget (8 MiB) exceeded; truncated"
                            .to_string(),
                    );
                }
                remaining_budget -= take;
                on_stream(&raw[..take]);
            }
        }

        search_from = end_pos + 9;
        if search_from >= data.len() {
            break;
        }
    }
}

fn read_capped<R: Read>(reader: R, cap: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut limited = reader.take(cap as u64 + 1);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    let truncated = buf.len() > cap;
    if truncated {
        buf.truncate(cap);
    }
    Ok((buf, truncated))
}

fn decompress_flate(raw: &[u8], cap: usize, warnings: &mut Vec<String>) -> Option<Vec<u8>> {
    use flate2::read::{DeflateDecoder, ZlibDecoder};

    if cap == 0 {
        return None;
    }
    match read_capped(ZlibDecoder::new(raw), cap) {
        Ok((buf, truncated)) => {
            if truncated {
                warnings.push(
                    "FlateDecode stream exceeded decompressed size cap; truncated".to_string(),
                );
            }
            return Some(buf);
        }
        Err(_) => {}
    }
    match read_capped(DeflateDecoder::new(raw), cap) {
        Ok((buf, truncated)) => {
            if truncated {
                warnings.push(
                    "FlateDecode stream exceeded decompressed size cap; truncated".to_string(),
                );
            }
            Some(buf)
        }
        Err(_) => {
            warnings.push("failed to decompress FlateDecode stream".to_string());
            None
        }
    }
}

// --- PDF content-stream text extraction ---

#[derive(Debug)]
enum ArrayItem {
    Str(Vec<u8>),
    Num(f64),
}

#[derive(Debug)]
enum Operand {
    Str(Vec<u8>),
    Array(Vec<ArrayItem>),
}

fn is_pdf_token_boundary(data: &[u8], pos: usize, len: usize) -> bool {
    let before_ok = pos == 0
        || data
            .get(pos - 1)
            .map(|b| is_pdf_delimiter(*b))
            .unwrap_or(true);
    let after_ok = pos + len >= data.len()
        || is_pdf_delimiter(data[pos + len]);
    before_ok && after_ok
}

fn extract_pdf_bt_blocks(data: &[u8]) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i + 1 < data.len() {
        if data[i] == b'B' && data[i + 1] == b'T' && is_pdf_token_boundary(data, i, 2) {
            let body_start = i + 2;
            let mut body_end = data.len();
            let mut j = body_start;
            while j + 1 < data.len() {
                if data[j] == b'E' && data[j + 1] == b'T' && is_pdf_token_boundary(data, j, 2)
                {
                    body_end = j;
                    break;
                }
                j += 1;
            }
            let text = extract_text_ops(&data[body_start..body_end]);
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                blocks.push(trimmed);
            }
            i = if body_end < data.len() {
                body_end + 2
            } else {
                data.len()
            };
        } else {
            i += 1;
        }
    }
    blocks
}

fn parse_pdf_array(data: &[u8], i: &mut usize, token_budget: &mut usize) -> Vec<ArrayItem> {
    let mut items = Vec::new();
    // Caller consumed '['. Parse iteratively with a hard nesting cap so
    // adversarial `[[[[...]]]]` input cannot overflow the call stack.
    let mut depth = 1usize;
    while *i < data.len() && depth > 0 {
        if *token_budget == 0 {
            break;
        }
        *token_budget = token_budget.saturating_sub(1);
        let start_pos = *i;
        skip_pdf_ws(data, i);
        if *i >= data.len() {
            break;
        }
        let b = data[*i];
        match b {
            b']' => {
                *i += 1;
                depth -= 1;
            }
            b'[' => {
                *i += 1;
                depth += 1;
                if depth > MAX_PDF_ARRAY_DEPTH {
                    break;
                }
            }
            b'(' => {
                *i += 1;
                let (bytes, next) = parse_pdf_literal(data, *i);
                *i = next;
                if depth == 1 {
                    items.push(ArrayItem::Str(bytes));
                }
            }
            b'<' => {
                if data.get(*i + 1) == Some(&b'<') {
                    *i += 2;
                } else {
                    *i += 1;
                    let (bytes, next) = parse_pdf_hex(data, *i);
                    *i = next;
                    if depth == 1 {
                        items.push(ArrayItem::Str(bytes));
                    }
                }
            }
            b'/' => {
                *i += 1;
                while *i < data.len() && !is_pdf_delimiter(data[*i]) {
                    *i += 1;
                }
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let start = *i;
                *i += 1;
                while *i < data.len()
                    && (data[*i].is_ascii_digit()
                        || matches!(data[*i], b'.' | b'+' | b'-' | b'e' | b'E'))
                {
                    *i += 1;
                }
                if depth == 1 {
                    if let Ok(s) = std::str::from_utf8(&data[start..*i]) {
                        if let Ok(num) = s.parse::<f64>() {
                            items.push(ArrayItem::Num(num));
                        }
                    }
                }
            }
            _ => {
                *i += 1;
                while *i < data.len() && !is_pdf_delimiter(data[*i]) {
                    *i += 1;
                }
            }
        }
        if *i == start_pos {
            *i += 1;
        }
    }
    items
}

fn append_text_chunk(
    out: &mut String,
    chunk: &str,
    pending_newline: &mut bool,
    hard_newline: bool,
) {
    if chunk.is_empty() {
        return;
    }
    if !out.is_empty() {
        if hard_newline || *pending_newline {
            if !out.ends_with('\n') {
                out.push('\n');
            }
        } else if !out.ends_with(char::is_whitespace)
            && !chunk.starts_with(char::is_whitespace)
        {
            out.push(' ');
        }
    }
    out.push_str(chunk);
    *pending_newline = false;
}

fn extract_text_ops(block: &[u8]) -> String {
    let mut out = String::new();
    let mut pending_newline = false;
    let mut operands: Vec<Operand> = Vec::new();
    let mut token_budget = MAX_PDF_PARSE_TOKENS;
    let mut i = 0usize;

    while i < block.len() {
        if token_budget == 0 {
            break;
        }
        token_budget = token_budget.saturating_sub(1);
        let start_pos = i;
        skip_pdf_ws(block, &mut i);
        if i >= block.len() {
            break;
        }
        let b = block[i];
        match b {
            b'(' => {
                i += 1;
                let (bytes, next) = parse_pdf_literal(block, i);
                i = next;
                operands.push(Operand::Str(bytes));
            }
            b'<' => {
                if block.get(i + 1) == Some(&b'<') {
                    i += 2;
                } else {
                    i += 1;
                    let (bytes, next) = parse_pdf_hex(block, i);
                    i = next;
                    operands.push(Operand::Str(bytes));
                }
            }
            b'[' => {
                i += 1;
                let items = parse_pdf_array(block, &mut i, &mut token_budget);
                operands.push(Operand::Array(items));
            }
            b']' => {
                i += 1;
            }
            b'/' => {
                i += 1;
                while i < block.len() && !is_pdf_delimiter(block[i]) {
                    i += 1;
                }
                // Names are operands; clear the stack as an unknown operation.
                operands.clear();
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                i += 1;
                while i < block.len()
                    && (block[i].is_ascii_digit()
                        || matches!(block[i], b'.' | b'+' | b'-' | b'e' | b'E'))
                {
                    i += 1;
                }
            }
            _ => {
                // Keyword / operator token.
                let tok_start = i;
                i += 1;
                while i < block.len() && !is_pdf_delimiter(block[i]) {
                    i += 1;
                }
                let token = &block[tok_start..i];
                match token {
                    b"Tj" => {
                        if let Some(Operand::Str(bytes)) = operands.last() {
                            let text = decode_pdf_bytes(bytes);
                            append_text_chunk(&mut out, &text, &mut pending_newline, false);
                        }
                    }
                    b"TJ" => {
                        if let Some(Operand::Array(items)) = operands.last() {
                            let mut chunk = String::new();
                            for item in items {
                                match item {
                                    ArrayItem::Str(bytes) => {
                                        chunk.push_str(&decode_pdf_bytes(bytes));
                                    }
                                    ArrayItem::Num(n) => {
                                        if *n < -100.0
                                            && !chunk.ends_with(char::is_whitespace)
                                        {
                                            chunk.push(' ');
                                        }
                                    }
                                }
                            }
                            append_text_chunk(
                                &mut out,
                                &chunk,
                                &mut pending_newline,
                                false,
                            );
                        }
                    }
                    b"'" => {
                        if let Some(Operand::Str(bytes)) = operands.last() {
                            let text = decode_pdf_bytes(bytes);
                            append_text_chunk(&mut out, &text, &mut pending_newline, true);
                        }
                    }
                    b"\"" => {
                        if let Some(Operand::Str(bytes)) = operands.last() {
                            let text = decode_pdf_bytes(bytes);
                            append_text_chunk(&mut out, &text, &mut pending_newline, true);
                        }
                    }
                    b"Td" | b"TD" | b"T*" | b"Tm" => {
                        if !out.is_empty() {
                            pending_newline = true;
                        }
                    }
                    _ => {}
                }
                // Every keyword/operator completes the current operand list.
                operands.clear();
            }
        }
        if i == start_pos {
            i += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Video container metadata (pure Rust, bounded seeks)
// ---------------------------------------------------------------------------

const MAX_VIDEO_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_VIDEO_ITERATIONS: usize = 4096;
const MAX_VIDEO_DEPTH: usize = 16;
const MAX_EBML_SCAN_BYTES: u64 = 2 * 1024 * 1024;

struct BoundedFile {
    file: fs::File,
    len: u64,
    bytes_read: u64,
    operations: usize,
    budget_exceeded: bool,
}

impl BoundedFile {
    fn open(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let file = fs::File::open(path).ok()?;
        Some(Self {
            file,
            len: meta.len(),
            bytes_read: 0,
            operations: 0,
            budget_exceeded: false,
        })
    }

    fn tick(&mut self) -> bool {
        if self.operations >= MAX_VIDEO_ITERATIONS || self.budget_exceeded {
            return false;
        }
        self.operations += 1;
        true
    }

    fn read_at(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        if len == 0 {
            return Some(Vec::new());
        }
        let end = offset.checked_add(len as u64)?;
        if end > self.len {
            return None;
        }
        let new_total = self.bytes_read.checked_add(len as u64)?;
        if new_total > MAX_VIDEO_READ_BYTES {
            self.budget_exceeded = true;
            return None;
        }
        self.file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; len];
        self.file.read_exact(&mut buf).ok()?;
        self.bytes_read = new_total;
        Some(buf)
    }

    fn read_up_to(&mut self, start: u64, end: u64, max_len: usize) -> Option<Vec<u8>> {
        if start >= end {
            return None;
        }
        let len = (end.saturating_sub(start)).min(max_len as u64) as usize;
        if len == 0 {
            return None;
        }
        self.read_at(start, len)
    }
}

pub fn extract_video(path: &Path, ext_lower: &str) -> Option<VideoExtract> {
    let ext = ext_lower.trim_start_matches('.').to_ascii_lowercase();
    let mut reader = BoundedFile::open(path)?;
    match ext.as_str() {
        "mp4" | "m4v" | "mov" => Some(extract_iso_bmff(&mut reader, &ext)),
        "webm" | "mkv" => Some(extract_ebml(&mut reader, &ext)),
        "avi" => Some(VideoExtract {
            container: "AVI".to_string(),
            playable_in_browser: false,
            ..Default::default()
        }),
        "ogv" => Some(VideoExtract {
            container: "Ogg".to_string(),
            playable_in_browser: false,
            ..Default::default()
        }),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct IsoBox {
    start: u64,
    header_size: u64,
    size: u64,
    kind: [u8; 4],
}

impl IsoBox {
    fn content_start(&self) -> u64 {
        self.start + self.header_size
    }

    fn end(&self) -> u64 {
        self.start + self.size
    }
}

fn read_iso_box(reader: &mut BoundedFile, pos: u64, limit: u64) -> Option<IsoBox> {
    if pos.checked_add(8)? > limit {
        return None;
    }
    let header = reader.read_at(pos, 8)?;
    let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as u64;
    let mut kind = [0u8; 4];
    kind.copy_from_slice(&header[4..8]);
    let mut header_size = 8u64;
    let declared_size = if size32 == 1 {
        header_size = 16;
        let ext = reader.read_at(pos.checked_add(8)?, 8)?;
        u64::from_be_bytes([
            ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
        ])
    } else if size32 == 0 {
        limit.checked_sub(pos)?
    } else {
        size32
    };
    if declared_size < header_size {
        return None;
    }
    let clamped_end = pos.saturating_add(declared_size).min(limit);
    let min_end = pos.checked_add(header_size)?;
    if clamped_end < min_end {
        return None;
    }
    Some(IsoBox {
        start: pos,
        header_size,
        size: clamped_end - pos,
        kind,
    })
}

fn extract_iso_bmff(reader: &mut BoundedFile, ext: &str) -> VideoExtract {
    let mut out = VideoExtract {
        container: match ext {
            "mov" => "MOV".to_string(),
            _ => "MP4".to_string(),
        },
        ..Default::default()
    };
    let file_len = reader.len;
    let mut pos = 0u64;
    let mut saw_moov = false;
    let mut iterations = 0usize;
    while pos.checked_add(8).map(|e| e <= file_len).unwrap_or(false)
        && iterations < MAX_VIDEO_ITERATIONS
        && reader.tick()
    {
        iterations += 1;
        let Some(box_info) = read_iso_box(reader, pos, file_len) else {
            break;
        };
        let next = box_info.end();
        match &box_info.kind {
            b"moov" => {
                saw_moov = true;
                parse_iso_moov(reader, box_info.content_start(), next, 1, &mut out);
            }
            b"mdat" => {
                // Skip media payload entirely via offset arithmetic.
            }
            _ => {}
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
    if !saw_moov {
        out.warnings
            .push("MP4/MOV moov atom not found".to_string());
    }
    out.playable_in_browser =
        iso_bmff_playable(out.video_codec.as_deref(), out.audio_codec.as_deref());
    out
}

fn parse_iso_moov(
    reader: &mut BoundedFile,
    start: u64,
    end: u64,
    depth: usize,
    out: &mut VideoExtract,
) {
    if depth > MAX_VIDEO_DEPTH {
        return;
    }
    let mut pos = start;
    let mut iterations = 0usize;
    while pos < end && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
        iterations += 1;
        let Some(box_info) = read_iso_box(reader, pos, end) else {
            break;
        };
        let next = box_info.end();
        let content_start = box_info.content_start();
        match &box_info.kind {
            b"mvhd" => parse_iso_mvhd(reader, content_start, next, out),
            b"trak" => parse_iso_trak(reader, content_start, next, depth + 1, out),
            _ => {}
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
}

fn parse_iso_mvhd(reader: &mut BoundedFile, start: u64, end: u64, out: &mut VideoExtract) {
    let Some(bytes) = reader.read_up_to(start, end, 32) else {
        return;
    };
    if bytes.len() < 4 {
        return;
    }
    let version = bytes[0];
    let (timescale, duration) = if version == 1 {
        if bytes.len() < 32 {
            return;
        }
        let timescale = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as u64;
        let duration = u64::from_be_bytes([
            bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31],
        ]);
        if duration == u64::MAX {
            return;
        }
        (timescale, duration)
    } else {
        if bytes.len() < 20 {
            return;
        }
        let timescale = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as u64;
        let duration = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
        if duration == u32::MAX as u64 {
            return;
        }
        (timescale, duration)
    };
    if timescale > 0 && duration > 0 {
        let ms = ((duration as u128) * 1000 / (timescale as u128)).min(u64::MAX as u128) as u64;
        out.duration_ms = Some(ms);
    }
}

#[derive(Default)]
struct IsoTrackInfo {
    handler: Option<[u8; 4]>,
    codec: Option<[u8; 4]>,
    width: Option<u32>,
    height: Option<u32>,
}

fn parse_iso_trak(
    reader: &mut BoundedFile,
    start: u64,
    end: u64,
    depth: usize,
    out: &mut VideoExtract,
) {
    if depth > MAX_VIDEO_DEPTH {
        return;
    }
    let mut info = IsoTrackInfo::default();
    walk_iso_trak(reader, start, end, depth, &mut info);

    let handler_video = info.handler.as_ref() == Some(b"vide");
    let handler_audio = info.handler.as_ref() == Some(b"soun");
    let mapped = info.codec.as_ref().and_then(map_iso_codec);
    let codec_is_video = mapped.map(|(_, is_video)| is_video);
    let is_video = handler_video || (!handler_audio && codec_is_video == Some(true));
    let is_audio = handler_audio || (!handler_video && codec_is_video == Some(false));

    let codec_name = match info.codec.as_ref() {
        Some(fourcc) => match mapped {
            Some((name, _)) => Some(name.to_string()),
            None => Some(fourcc_to_string(fourcc)),
        },
        None => None,
    };

    if is_video {
        if out.video_codec.is_none() {
            out.video_codec = codec_name;
        }
        if out.width.is_none() && info.width.is_some() {
            out.width = info.width;
            out.height = info.height;
        }
    } else if is_audio {
        if out.audio_codec.is_none() {
            out.audio_codec = codec_name;
        }
    }
}

fn walk_iso_trak(
    reader: &mut BoundedFile,
    start: u64,
    end: u64,
    depth: usize,
    info: &mut IsoTrackInfo,
) {
    if depth > MAX_VIDEO_DEPTH {
        return;
    }
    let mut pos = start;
    let mut iterations = 0usize;
    while pos < end && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
        iterations += 1;
        let Some(box_info) = read_iso_box(reader, pos, end) else {
            break;
        };
        let next = box_info.end();
        let content_start = box_info.content_start();
        match &box_info.kind {
            b"tkhd" => parse_iso_tkhd(reader, content_start, next, info),
            b"hdlr" => parse_iso_hdlr(reader, content_start, next, info),
            b"stsd" => parse_iso_stsd(reader, content_start, next, info),
            b"mdia" | b"minf" | b"stbl" => {
                walk_iso_trak(reader, content_start, next, depth + 1, info)
            }
            _ => {}
        }
        if next <= pos {
            break;
        }
        pos = next;
    }
}

fn parse_iso_tkhd(reader: &mut BoundedFile, start: u64, end: u64, info: &mut IsoTrackInfo) {
    let Some(bytes) = reader.read_up_to(start, end, 96) else {
        return;
    };
    if bytes.len() < 4 {
        return;
    }
    let version = bytes[0];
    let dims_offset = if version == 1 { 88 } else { 76 };
    if bytes.len() < dims_offset + 8 {
        return;
    }
    let width_fixed = u32::from_be_bytes([
        bytes[dims_offset],
        bytes[dims_offset + 1],
        bytes[dims_offset + 2],
        bytes[dims_offset + 3],
    ]);
    let height_fixed = u32::from_be_bytes([
        bytes[dims_offset + 4],
        bytes[dims_offset + 5],
        bytes[dims_offset + 6],
        bytes[dims_offset + 7],
    ]);
    let width = width_fixed / 65536;
    let height = height_fixed / 65536;
    if width > 0 && height > 0 {
        info.width = Some(width);
        info.height = Some(height);
    }
}

fn parse_iso_hdlr(reader: &mut BoundedFile, start: u64, end: u64, info: &mut IsoTrackInfo) {
    let Some(bytes) = reader.read_up_to(start, end, 12) else {
        return;
    };
    if bytes.len() < 12 {
        return;
    }
    info.handler = Some([bytes[8], bytes[9], bytes[10], bytes[11]]);
}

fn parse_iso_stsd(reader: &mut BoundedFile, start: u64, end: u64, info: &mut IsoTrackInfo) {
    let Some(bytes) = reader.read_up_to(start, end, 20) else {
        return;
    };
    if bytes.len() < 16 {
        return;
    }
    let entry_count = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if entry_count == 0 {
        return;
    }
    info.codec = Some([bytes[12], bytes[13], bytes[14], bytes[15]]);
}

fn map_iso_codec(fourcc: &[u8; 4]) -> Option<(&'static str, bool)> {
    match fourcc {
        b"avc1" | b"avc3" => Some(("H.264", true)),
        b"hvc1" | b"hev1" => Some(("H.265 / HEVC", true)),
        b"vp09" => Some(("VP9", true)),
        b"vp08" => Some(("VP8", true)),
        b"av01" => Some(("AV1", true)),
        b"apcn" | b"apch" | b"apcs" | b"ap4h" => Some(("ProRes", true)),
        b"mp4a" => Some(("AAC", false)),
        b"Opus" => Some(("Opus", false)),
        b"ac-3" | b"ec-3" => Some(("AC-3", false)),
        b"lpcm" | b"sowt" | b"twos" => Some(("PCM", false)),
        b"alac" => Some(("ALAC", false)),
        b".mp3" => Some(("MP3", false)),
        _ => None,
    }
}

fn fourcc_to_string(fourcc: &[u8; 4]) -> String {
    if fourcc.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(fourcc).trim().to_string()
    } else {
        format!(
            "0x{:02X}{:02X}{:02X}{:02X}",
            fourcc[0], fourcc[1], fourcc[2], fourcc[3]
        )
    }
}

fn iso_bmff_playable(video: Option<&str>, audio: Option<&str>) -> bool {
    let video_ok = match video {
        None => true,
        Some("H.264" | "VP9" | "AV1" | "VP8") => true,
        _ => false,
    };
    let audio_ok = match audio {
        None => true,
        Some("AAC" | "Opus" | "MP3" | "Vorbis" | "PCM") => true,
        _ => false,
    };
    video_ok && audio_ok
}

// --- EBML / Matroska ---

const EBML_ID_SEGMENT: u64 = 0x1853_8067;
const EBML_ID_INFO: u64 = 0x1549_A966;
const EBML_ID_TRACKS: u64 = 0x1654_AE6B;
const EBML_ID_CLUSTER: u64 = 0x1F43_B675;
const EBML_ID_TIMECODE_SCALE: u64 = 0x2AD7_B1;
const EBML_ID_DURATION: u64 = 0x4489;
const EBML_ID_TITLE: u64 = 0x7BA9;
const EBML_ID_TRACK_ENTRY: u64 = 0xAE;
const EBML_ID_TRACK_TYPE: u64 = 0x83;
const EBML_ID_CODEC_ID: u64 = 0x86;
const EBML_ID_VIDEO: u64 = 0xE0;
const EBML_ID_PIXEL_WIDTH: u64 = 0xB0;
const EBML_ID_PIXEL_HEIGHT: u64 = 0xBA;

fn ebml_read_vint(
    reader: &mut BoundedFile,
    pos: &mut u64,
    limit: u64,
    keep_marker: bool,
) -> Option<u64> {
    if *pos >= limit {
        return None;
    }
    let first = reader.read_at(*pos, 1)?[0];
    if first == 0 {
        return None;
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let end = pos.checked_add(len as u64)?;
    if end > limit {
        return None;
    }
    let mut value: u64 = if keep_marker {
        first as u64
    } else {
        (first as u64) & ((0xFFu64) >> len)
    };
    if len > 1 {
        let rest = reader.read_at(*pos + 1, len - 1)?;
        for b in rest {
            value = (value << 8) | b as u64;
        }
    }
    *pos = end;
    if !keep_marker {
        let all_ones = if len >= 8 {
            u64::MAX >> 8
        } else {
            (1u64 << (7 * len)) - 1
        };
        if value == all_ones {
            return Some(u64::MAX);
        }
    }
    Some(value)
}

fn ebml_read_uint(reader: &mut BoundedFile, start: u64, end: u64, max_len: usize) -> Option<u64> {
    let len = end.saturating_sub(start) as usize;
    if len == 0 || len > max_len || len > 8 {
        return None;
    }
    let bytes = reader.read_at(start, len)?;
    let mut value = 0u64;
    for b in bytes {
        value = (value << 8) | b as u64;
    }
    Some(value)
}

fn ebml_read_string(reader: &mut BoundedFile, start: u64, end: u64, max_len: usize) -> Option<String> {
    let len = end.saturating_sub(start) as usize;
    if len == 0 {
        return None;
    }
    let bytes = reader.read_at(start, len.min(max_len))?;
    let s = String::from_utf8_lossy(&bytes)
        .trim_matches('\0')
        .trim()
        .to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn extract_ebml(reader: &mut BoundedFile, ext: &str) -> VideoExtract {
    let mut out = VideoExtract {
        container: if ext == "webm" {
            "WebM".to_string()
        } else {
            "Matroska".to_string()
        },
        ..Default::default()
    };
    let file_len = reader.len;
    let mut pos = 0u64;
    let mut segment_payload_start: Option<u64> = None;
    let mut segment_end = file_len;
    let mut found_segment = false;
    let mut header_iterations = 0usize;
    while pos < file_len && header_iterations < 64 && reader.tick() {
        header_iterations += 1;
        let Some(id) = ebml_read_vint(reader, &mut pos, file_len, true) else {
            break;
        };
        let Some(size) = ebml_read_vint(reader, &mut pos, file_len, false) else {
            break;
        };
        if id == EBML_ID_SEGMENT {
            found_segment = true;
            segment_payload_start = Some(pos);
            segment_end = if size == u64::MAX {
                file_len
            } else {
                pos.saturating_add(size).min(file_len)
            };
            break;
        }
        if size == u64::MAX {
            break;
        }
        let Some(next) = pos.checked_add(size) else {
            break;
        };
        if next > file_len || next <= pos {
            break;
        }
        pos = next;
    }

    if !found_segment {
        out.warnings
            .push("EBML Segment element not found".to_string());
        out.playable_in_browser = ebml_playable(
            ext == "webm",
            out.video_codec.as_deref(),
            out.audio_codec.as_deref(),
        );
        return out;
    }

    if let Some(seg_start) = segment_payload_start {
        let scan_limit = seg_start
            .saturating_add(MAX_EBML_SCAN_BYTES)
            .min(segment_end)
            .min(file_len);
        let mut p = seg_start;
        let mut iterations = 0usize;
        while p < scan_limit && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
            iterations += 1;
            let elem_start = p;
            let Some(id) = ebml_read_vint(reader, &mut p, scan_limit, true) else {
                break;
            };
            let Some(size) = ebml_read_vint(reader, &mut p, scan_limit, false) else {
                break;
            };
            let data_start = p;
            if id == EBML_ID_CLUSTER {
                if size == u64::MAX {
                    break;
                }
                let Some(next) = data_start.checked_add(size) else {
                    break;
                };
                if next <= elem_start || next > file_len {
                    break;
                }
                p = next;
                continue;
            }
            let elem_end = if size == u64::MAX {
                scan_limit
            } else {
                match data_start.checked_add(size) {
                    Some(e) if e <= file_len => e.min(scan_limit),
                    _ => break,
                }
            };
            match id {
                EBML_ID_INFO => parse_ebml_info(reader, data_start, elem_end, &mut out),
                EBML_ID_TRACKS => parse_ebml_tracks(reader, data_start, elem_end, &mut out),
                _ => {}
            }
            if elem_end <= elem_start {
                break;
            }
            p = elem_end;
        }
    }

    out.playable_in_browser = ebml_playable(
        ext == "webm",
        out.video_codec.as_deref(),
        out.audio_codec.as_deref(),
    );
    out
}

fn parse_ebml_info(reader: &mut BoundedFile, start: u64, end: u64, out: &mut VideoExtract) {
    let mut p = start;
    let mut iterations = 0usize;
    let mut timecode_scale: u64 = 1_000_000;
    let mut raw_duration: Option<f64> = None;
    while p < end && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
        iterations += 1;
        let elem_start = p;
        let Some(id) = ebml_read_vint(reader, &mut p, end, true) else {
            break;
        };
        let Some(size) = ebml_read_vint(reader, &mut p, end, false) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let data_start = p;
        let Some(elem_end) = data_start.checked_add(size) else {
            break;
        };
        if elem_end > end {
            break;
        }
        match id {
            EBML_ID_TIMECODE_SCALE => {
                if let Some(value) = ebml_read_uint(reader, data_start, elem_end, 8) {
                    if value > 0 {
                        timecode_scale = value;
                    }
                }
            }
            EBML_ID_DURATION => {
                let len = elem_end.saturating_sub(data_start) as usize;
                if len == 4 {
                    if let Some(bytes) = reader.read_at(data_start, 4) {
                        let value = f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                        if value.is_finite() && value >= 0.0 {
                            raw_duration = Some(value as f64);
                        }
                    }
                } else if len == 8 {
                    if let Some(bytes) = reader.read_at(data_start, 8) {
                        let value = f64::from_be_bytes([
                            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                            bytes[7],
                        ]);
                        if value.is_finite() && value >= 0.0 {
                            raw_duration = Some(value);
                        }
                    }
                }
            }
            EBML_ID_TITLE => {
                if out.title.is_none() {
                    out.title = ebml_read_string(reader, data_start, elem_end, 512);
                }
            }
            _ => {}
        }
        if elem_end <= elem_start {
            break;
        }
        p = elem_end;
    }
    if let Some(duration) = raw_duration {
        let ms = duration * (timecode_scale as f64) / 1_000_000.0;
        if ms.is_finite() && ms >= 0.0 && ms <= u64::MAX as f64 {
            out.duration_ms = Some(ms.round() as u64);
        }
    }
}

fn parse_ebml_tracks(reader: &mut BoundedFile, start: u64, end: u64, out: &mut VideoExtract) {
    let mut p = start;
    let mut iterations = 0usize;
    while p < end && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
        iterations += 1;
        let elem_start = p;
        let Some(id) = ebml_read_vint(reader, &mut p, end, true) else {
            break;
        };
        let Some(size) = ebml_read_vint(reader, &mut p, end, false) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let data_start = p;
        let Some(elem_end) = data_start.checked_add(size) else {
            break;
        };
        if elem_end > end {
            break;
        }
        if id == EBML_ID_TRACK_ENTRY {
            parse_ebml_track_entry(reader, data_start, elem_end, out);
        }
        if elem_end <= elem_start {
            break;
        }
        p = elem_end;
    }
}

fn parse_ebml_track_entry(
    reader: &mut BoundedFile,
    start: u64,
    end: u64,
    out: &mut VideoExtract,
) {
    let mut p = start;
    let mut iterations = 0usize;
    let mut track_type: Option<u64> = None;
    let mut codec_id: Option<String> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    while p < end && iterations < MAX_VIDEO_ITERATIONS && reader.tick() {
        iterations += 1;
        let elem_start = p;
        let Some(id) = ebml_read_vint(reader, &mut p, end, true) else {
            break;
        };
        let Some(size) = ebml_read_vint(reader, &mut p, end, false) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let data_start = p;
        let Some(elem_end) = data_start.checked_add(size) else {
            break;
        };
        if elem_end > end {
            break;
        }
        match id {
            EBML_ID_TRACK_TYPE => {
                track_type = ebml_read_uint(reader, data_start, elem_end, 8);
            }
            EBML_ID_CODEC_ID => {
                codec_id = ebml_read_string(reader, data_start, elem_end, 128);
            }
            EBML_ID_VIDEO => {
                parse_ebml_video(reader, data_start, elem_end, &mut width, &mut height);
            }
            _ => {}
        }
        if elem_end <= elem_start {
            break;
        }
        p = elem_end;
    }

    let is_video = track_type == Some(1)
        || codec_id
            .as_deref()
            .map(|c| c.starts_with("V_"))
            .unwrap_or(false);
    let is_audio = track_type == Some(2)
        || codec_id
            .as_deref()
            .map(|c| c.starts_with("A_"))
            .unwrap_or(false);
    if is_video {
        if out.video_codec.is_none() {
            if let Some(ref codec) = codec_id {
                out.video_codec = Some(map_ebml_codec(codec, true));
            }
        }
        if out.width.is_none() && width.is_some() {
            out.width = width;
            out.height = height;
        }
    } else if is_audio {
        if out.audio_codec.is_none() {
            if let Some(ref codec) = codec_id {
                out.audio_codec = Some(map_ebml_codec(codec, false));
            }
        }
    }
}

fn parse_ebml_video(
    reader: &mut BoundedFile,
    start: u64,
    end: u64,
    width: &mut Option<u32>,
    height: &mut Option<u32>,
) {
    let mut p = start;
    let mut iterations = 0usize;
    while p < end && iterations < 64 && reader.tick() {
        iterations += 1;
        let elem_start = p;
        let Some(id) = ebml_read_vint(reader, &mut p, end, true) else {
            break;
        };
        let Some(size) = ebml_read_vint(reader, &mut p, end, false) else {
            break;
        };
        if size == u64::MAX {
            break;
        }
        let data_start = p;
        let Some(elem_end) = data_start.checked_add(size) else {
            break;
        };
        if elem_end > end {
            break;
        }
        match id {
            EBML_ID_PIXEL_WIDTH => {
                if let Some(v) = ebml_read_uint(reader, data_start, elem_end, 4) {
                    if v > 0 && v <= u32::MAX as u64 {
                        *width = Some(v as u32);
                    }
                }
            }
            EBML_ID_PIXEL_HEIGHT => {
                if let Some(v) = ebml_read_uint(reader, data_start, elem_end, 4) {
                    if v > 0 && v <= u32::MAX as u64 {
                        *height = Some(v as u32);
                    }
                }
            }
            _ => {}
        }
        if elem_end <= elem_start {
            break;
        }
        p = elem_end;
    }
}

fn map_ebml_codec(codec_id: &str, is_video: bool) -> String {
    match codec_id {
        "V_VP8" => "VP8".to_string(),
        "V_VP9" => "VP9".to_string(),
        "V_AV1" => "AV1".to_string(),
        "V_MPEG4/ISO/AVC" => "H.264".to_string(),
        "V_MPEGH/ISO/HEVC" => "H.265 / HEVC".to_string(),
        "V_THEORA" => "Theora".to_string(),
        "V_MJPEG" => "MJPEG".to_string(),
        "V_PRORES" => "ProRes".to_string(),
        "A_OPUS" => "Opus".to_string(),
        "A_VORBIS" => "Vorbis".to_string(),
        "A_FLAC" => "FLAC".to_string(),
        "A_MPEG/L3" => "MP3".to_string(),
        "A_AC3" => "AC-3".to_string(),
        c if c.starts_with("A_AAC") => "AAC".to_string(),
        c if c.starts_with("A_PCM") => "PCM".to_string(),
        c if c.starts_with("A_ALAC") => "ALAC".to_string(),
        c if is_video && c.contains("HEVC") => "H.265 / HEVC".to_string(),
        c if is_video && c.contains("AVC") => "H.264".to_string(),
        other => other.to_string(),
    }
}

fn ebml_playable(is_webm: bool, video: Option<&str>, audio: Option<&str>) -> bool {
    if !is_webm {
        return false;
    }
    let video_ok = match video {
        None => true,
        Some("VP8" | "VP9" | "AV1") => true,
        _ => false,
    };
    let audio_ok = match audio {
        None => true,
        Some("Opus" | "Vorbis") => true,
        _ => false,
    };
    video_ok && audio_ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;
    use std::time::Instant;
    use tempfile::TempDir;

    fn temp_file(name: &str, bytes: &[u8]) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    fn build_simple_pdf(objects: &[String], trailer_extra: &str) -> Vec<u8> {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        for (i, obj) in objects.iter().enumerate() {
            pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, obj).as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R {} >>\n%%EOF\n",
                objects.len() + 1,
                objects.len(),
                trailer_extra
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn real_motif_pdf_extracts_readable_text_and_outline() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/engineering/Motif-Implementation.pdf");
        assert!(path.exists(), "fixture missing: {}", path.display());
        let started = Instant::now();
        let found = extract_pdf(&path).expect("real PDF should parse");
        let elapsed = started.elapsed();
        assert!(found.page_count > 5, "pages: {}", found.page_count);
        assert!(!found.encrypted);
        assert!(found.title.as_deref().unwrap_or("").contains("Motif"));
        assert!(
            found.outline.len() > 10,
            "expected a populated bookmark outline, got {}",
            found.outline.len()
        );
        assert!(found.outline.iter().any(|item| item.page.is_some()));
        let pages_with_motif = found
            .pages
            .iter()
            .filter(|p| p.text.contains("Motif"))
            .count();
        assert!(
            pages_with_motif >= 2,
            "expected Motif across multiple pages, got {pages_with_motif}, pages extracted: {}",
            found.pages.len()
        );
        assert!(found.pages.len() > 5);
        let total_chars: usize = found.pages.iter().map(|p| p.text.len()).sum();
        assert!(total_chars > 50_000, "too little text: {total_chars}");
        assert!(
            elapsed.as_secs() < 30,
            "real PDF extraction took too long: {elapsed:?}"
        );
    }

    #[test]
    fn deep_pdf_extracts_metadata_outline_and_flate_text() {
        let content = b"BT /F1 12 Tf 72 720 Td (Deep PDF body text) Tj ET";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(content).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut stream_body = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            compressed.len()
        )
        .into_bytes();
        stream_body.extend_from_slice(&compressed);
        stream_body.extend_from_slice(b"\nendstream");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
            stream_body,
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
            b"<< /Title <FEFF004D006F007400690066002000500044004600> /Author (Jane Doe) /Subject (Fixture subject) >>".to_vec(),
            b"<< /Type /Outlines /First 8 0 R /Last 8 0 R /Count 1 >>".to_vec(),
            b"<< /Title (Chapter One) /Parent 7 0 R /Dest [3 0 R /XYZ 0 792 0] >>".to_vec(),
        ];
        let mut pdf = Vec::new();
        let mut offsets = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.7\n");
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(obj);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_pos = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in offsets {
            pdf.extend_from_slice(format!("{:010} 00000 n \n", off).as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_pos
            )
            .as_bytes(),
        );

        let (_dir, path) = temp_file("deep.pdf", &pdf);
        let found = extract_pdf(&path).expect("deep PDF should parse");
        assert_eq!(found.page_count, 1);
        assert!(!found.encrypted);
        assert_eq!(found.title.as_deref(), Some("Motif PDF"));
        assert_eq!(found.author.as_deref(), Some("Jane Doe"));
        assert_eq!(found.subject.as_deref(), Some("Fixture subject"));
        assert_eq!(found.pages.len(), 1);
        assert!(found.pages[0].text.contains("Deep PDF body text"));
        assert_eq!(found.outline.len(), 1);
        assert_eq!(found.outline[0].title, "Chapter One");
        assert_eq!(found.outline[0].page, Some(1));
        assert_eq!(found.outline[0].level, 1);
    }

    #[test]
    fn deep_pdf_encrypted_returns_summary_without_text() {
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".to_string(),
            "<< /Length 5 >>\nstream\nhello\nendstream".to_string(),
            "<< /Title (Locked) /Author (Author) >>".to_string(),
            "<< /Filter /Standard /V 1 /R 2 /O (xx) /U (yy) /P -4 >>".to_string(),
        ];
        let pdf = build_simple_pdf(&objects, "/Encrypt 6 0 R");
        let (_dir, path) = temp_file("locked.pdf", &pdf);
        let found = extract_pdf(&path).expect("encrypted PDF should summarize");
        assert!(found.encrypted);
        assert_eq!(found.page_count, 1);
        assert!(found.pages.is_empty());
        assert!(!found.warnings.is_empty());
    }

    #[test]
    fn deep_pdf_handles_malformed_and_nested_inputs_without_panicking() {
        let nested = "[".repeat(20_000) + &"]".repeat(20_000);
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\nBT {} Tj ET\nendstream", nested.len(), nested),
            "<< /Title (Nested) >>".to_string(),
        ];
        let pdf = build_simple_pdf(&objects, "");
        let (_dir, path) = temp_file("nested.pdf", &pdf);
        let found = extract_pdf(&path).expect("malformed nested PDF must not panic");
        assert_eq!(found.title.as_deref(), Some("Nested"));

        let (_dir2, garbage_path) = temp_file("garbage.pdf", b"%PDF-1.7\nnot really a pdf");
        let found = extract_pdf(&garbage_path).expect("header-only fallback");
        assert_eq!(found.page_count, 0);
        assert!(!found.warnings.is_empty());
    }

    fn push_box(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
        let size = (payload.len() + 8) as u32;
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
    }

    fn full_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut payload = vec![0u8; 4];
        payload.extend_from_slice(body);
        let mut out = Vec::new();
        push_box(&mut out, kind, &payload);
        out
    }

    fn build_mp4() -> Vec<u8> {
        let mut ftyp = Vec::new();
        push_box(&mut ftyp, b"ftyp", b"isom\0\0\x02\0isommp41");

        let mut mvhd_body = Vec::new();
        mvhd_body.extend_from_slice(&[0u8; 8]);
        mvhd_body.extend_from_slice(&1000u32.to_be_bytes());
        mvhd_body.extend_from_slice(&5000u32.to_be_bytes());
        mvhd_body.extend_from_slice(&[0u8; 80]);
        let mvhd = full_box(b"mvhd", &mvhd_body);

        let mut tkhd_body = vec![0u8; 72];
        tkhd_body.extend_from_slice(&(1280u32 << 16).to_be_bytes());
        tkhd_body.extend_from_slice(&(720u32 << 16).to_be_bytes());
        let tkhd = full_box(b"tkhd", &tkhd_body);

        let mut hdlr_body = vec![0u8; 4];
        hdlr_body.extend_from_slice(b"vide");
        hdlr_body.extend_from_slice(&[0u8; 12]);
        hdlr_body.extend_from_slice(b"VideoHandler\0");
        let hdlr = full_box(b"hdlr", &hdlr_body);

        let mut stsd_payload = Vec::new();
        stsd_payload.extend_from_slice(&1u32.to_be_bytes());
        stsd_payload.extend_from_slice(&16u32.to_be_bytes());
        stsd_payload.extend_from_slice(b"avc1");
        stsd_payload.extend_from_slice(&[0u8; 4]);
        let stsd = full_box(b"stsd", &stsd_payload);

        let mut stbl = Vec::new();
        stbl.extend_from_slice(&stsd);
        let mut minf = Vec::new();
        push_box(&mut minf, b"stbl", &stbl);
        let mut mdia = Vec::new();
        mdia.extend_from_slice(&hdlr);
        push_box(&mut mdia, b"minf", &minf);
        let mut trak = Vec::new();
        trak.extend_from_slice(&tkhd);
        push_box(&mut trak, b"mdia", &mdia);

        let mut audio_hdlr_body = vec![0u8; 4];
        audio_hdlr_body.extend_from_slice(b"soun");
        audio_hdlr_body.extend_from_slice(&[0u8; 12]);
        audio_hdlr_body.extend_from_slice(b"SoundHandler\0");
        let audio_hdlr = full_box(b"hdlr", &audio_hdlr_body);
        let mut audio_stsd_payload = Vec::new();
        audio_stsd_payload.extend_from_slice(&1u32.to_be_bytes());
        audio_stsd_payload.extend_from_slice(&16u32.to_be_bytes());
        audio_stsd_payload.extend_from_slice(b"mp4a");
        audio_stsd_payload.extend_from_slice(&[0u8; 4]);
        let audio_stsd = full_box(b"stsd", &audio_stsd_payload);
        let mut audio_stbl = Vec::new();
        audio_stbl.extend_from_slice(&audio_stsd);
        let mut audio_minf = Vec::new();
        push_box(&mut audio_minf, b"stbl", &audio_stbl);
        let mut audio_mdia = Vec::new();
        audio_mdia.extend_from_slice(&audio_hdlr);
        push_box(&mut audio_mdia, b"minf", &audio_minf);
        let mut audio_trak = Vec::new();
        push_box(&mut audio_trak, b"mdia", &audio_mdia);

        let mut moov = Vec::new();
        moov.extend_from_slice(&mvhd);
        push_box(&mut moov, b"trak", &trak);
        push_box(&mut moov, b"trak", &audio_trak);

        let mut out = Vec::new();
        out.extend_from_slice(&ftyp);
        push_box(&mut out, b"moov", &moov);
        // Large mdat payload should be skipped without reading into memory.
        let mdat_size = 8u32 + 200_000;
        out.extend_from_slice(&mdat_size.to_be_bytes());
        out.extend_from_slice(b"mdat");
        out.extend(std::iter::repeat_n(0u8, 200_000));
        out
    }

    #[test]
    fn iso_bmff_video_extracts_metadata_and_skips_mdat() {
        let (_dir, path) = temp_file("clip.mp4", &build_mp4());
        let found = extract_video(&path, "mp4").expect("mp4 should parse");
        assert_eq!(found.container, "MP4");
        assert_eq!(found.duration_ms, Some(5000));
        assert_eq!(found.width, Some(1280));
        assert_eq!(found.height, Some(720));
        assert_eq!(found.video_codec.as_deref(), Some("H.264"));
        assert_eq!(found.audio_codec.as_deref(), Some("AAC"));
        assert!(found.playable_in_browser);
        assert!(found.warnings.is_empty());
    }

    fn ebml_id(id: u64) -> Vec<u8> {
        if id <= 0xFF {
            vec![id as u8]
        } else if id <= 0xFFFF {
            vec![(id >> 8) as u8, id as u8]
        } else if id <= 0xFF_FFFF {
            vec![(id >> 16) as u8, (id >> 8) as u8, id as u8]
        } else {
            vec![
                (id >> 24) as u8,
                (id >> 16) as u8,
                (id >> 8) as u8,
                id as u8,
            ]
        }
    }

    fn ebml_element(id: u64, payload: &[u8]) -> Vec<u8> {
        let mut out = ebml_id(id);
        let len = payload.len();
        if len < 0x7F {
            out.push(0x80 | len as u8);
        } else if len < 0x3FFF {
            out.push(0x40 | (len >> 8) as u8);
            out.push(len as u8);
        } else {
            out.push(0x20 | (len >> 16) as u8);
            out.push((len >> 8) as u8);
            out.push(len as u8);
        }
        out.extend_from_slice(payload);
        out
    }

    fn ebml_uint(id: u64, value: u64) -> Vec<u8> {
        let bytes = value.to_be_bytes();
        let start = bytes.iter().position(|b| *b != 0).unwrap_or(7);
        ebml_element(id, &bytes[start..])
    }

    fn build_webm() -> Vec<u8> {
        let mut ebml_header = Vec::new();
        ebml_header.extend_from_slice(&ebml_uint(0x4286, 1));
        ebml_header.extend_from_slice(&ebml_uint(0x42F7, 1));
        ebml_header.extend_from_slice(&ebml_element(0x4282, b"webm"));

        let mut info = Vec::new();
        info.extend_from_slice(&ebml_uint(0x2AD7B1, 1_000_000));
        info.extend_from_slice(&ebml_element(0x4489, &2500.0f64.to_be_bytes()));
        info.extend_from_slice(&ebml_element(0x7BA9, b"WebM Fixture"));

        let mut video = Vec::new();
        video.extend_from_slice(&ebml_uint(0xB0, 1920));
        video.extend_from_slice(&ebml_uint(0xBA, 1080));
        let mut track = Vec::new();
        track.extend_from_slice(&ebml_uint(0x83, 1));
        track.extend_from_slice(&ebml_element(0x86, b"V_VP9"));
        track.extend_from_slice(&ebml_element(0xE0, &video));
        let mut audio_track = Vec::new();
        audio_track.extend_from_slice(&ebml_uint(0x83, 2));
        audio_track.extend_from_slice(&ebml_element(0x86, b"A_OPUS"));
        let mut tracks = Vec::new();
        tracks.extend_from_slice(&ebml_element(0xAE, &track));
        tracks.extend_from_slice(&ebml_element(0xAE, &audio_track));

        let mut segment = Vec::new();
        segment.extend_from_slice(&ebml_element(0x1549A966, &info));
        segment.extend_from_slice(&ebml_element(0x1654AE6B, &tracks));
        let cluster = ebml_element(0x1F43B675, &[0u8; 64]);
        segment.extend_from_slice(&cluster);

        let mut out = Vec::new();
        out.extend_from_slice(&ebml_element(0x1A45DFA3, &ebml_header));
        out.extend_from_slice(&ebml_element(0x18538067, &segment));
        out
    }

    #[test]
    fn ebml_webm_extracts_metadata() {
        let (_dir, path) = temp_file("clip.webm", &build_webm());
        let found = extract_video(&path, "webm").expect("webm should parse");
        assert_eq!(found.container, "WebM");
        assert_eq!(found.duration_ms, Some(2500));
        assert_eq!(found.width, Some(1920));
        assert_eq!(found.height, Some(1080));
        assert_eq!(found.video_codec.as_deref(), Some("VP9"));
        assert_eq!(found.audio_codec.as_deref(), Some("Opus"));
        assert_eq!(found.title.as_deref(), Some("WebM Fixture"));
        assert!(found.playable_in_browser);
        assert!(found.warnings.is_empty());
    }

    #[test]
    fn mkv_and_prores_are_not_marked_browser_playable() {
        let (_dir, path) = temp_file("clip.mkv", &build_webm());
        let mkv = extract_video(&path, "mkv").unwrap();
        assert!(!mkv.playable_in_browser);

        let mut mov = build_mp4();
        // Replace avc1 with apcn (ProRes) in the synthetic fixture.
        let pos = mov.windows(4).position(|w| w == b"avc1").unwrap();
        mov[pos..pos + 4].copy_from_slice(b"apcn");
        let (_dir2, mov_path) = temp_file("prores.mov", &mov);
        let prores = extract_video(&mov_path, "mov").unwrap();
        assert_eq!(prores.container, "MOV");
        assert_eq!(prores.video_codec.as_deref(), Some("ProRes"));
        assert!(!prores.playable_in_browser);
    }

    #[test]
    fn video_corrupt_and_truncated_inputs_are_safe() {
        let (_dir, empty_path) = temp_file("empty.mp4", b"");
        let found = extract_video(&empty_path, "mp4").unwrap();
        assert_eq!(found.container, "MP4");
        assert!(!found.warnings.is_empty());

        let (_dir2, garbage_path) = temp_file("garbage.webm", b"not ebml at all");
        let found = extract_video(&garbage_path, "webm").unwrap();
        assert_eq!(found.container, "WebM");
        assert!(!found.warnings.is_empty());

        let (_dir3, avi_path) = temp_file("clip.avi", b"RIFF");
        let avi = extract_video(&avi_path, "avi").unwrap();
        assert_eq!(avi.container, "AVI");
        assert!(!avi.playable_in_browser);
    }
}
