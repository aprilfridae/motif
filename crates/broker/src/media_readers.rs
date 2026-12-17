//! Pure-Rust design and document readers: raster (PNG/JPEG/WebP/GIF/BMP),
//! SVG, Photoshop PSD, and PDF metadata/text extraction.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

const MAX_PDF_BYTES: u64 = 16 * 1024 * 1024;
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
pub struct PdfExtract {
    pub page_count: usize,
    pub encrypted: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    pub pages: Vec<PdfPageText>,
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
    parse_pdf(&data)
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
