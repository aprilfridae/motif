use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use broker::media_readers::{extract_design, extract_pdf};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use tempfile::TempDir;

fn write_file(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, bytes).expect("write temp fixture");
    path
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn raster_png_extracts_dimensions_and_dominant_blue_orange() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("swatch.png");
    let img = image::RgbImage::from_fn(120, 80, |x, _| {
        if x < 60 {
            image::Rgb([33, 102, 243])
        } else {
            image::Rgb([244, 132, 38])
        }
    });
    img.save(&path).unwrap();

    let found = extract_design(&path, "png").expect("png should parse");
    assert_eq!(found.width, 120);
    assert_eq!(found.height, 80);
    assert!(!found.palette_hex.is_empty());
    assert!(found.palette_hex.len() <= 5);
    for swatch in &found.palette_hex {
        assert_eq!(swatch.len(), 7);
        assert!(swatch.starts_with('#'));
    }
    assert!(found.palette_hex.iter().any(|s| s == "#2166F3"));
    assert!(found.palette_hex.iter().any(|s| s == "#F48426"));
    assert!(found.color_names.iter().any(|n| n == "blue"));
    assert!(found.color_names.iter().any(|n| n == "orange"));
    assert!(found.warnings.is_empty());
    let _ = path_str(&path);
}

#[test]
fn svg_extracts_title_text_dimensions_and_blue_swatch() {
    let dir = TempDir::new().unwrap();
    let svg = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360">
  <title>Midnight Poster</title>
  <desc>Evening study</desc>
  <rect width="640" height="360" fill="#8cb9ff"/>
  <text x="20" y="40" font-size="24">Good evening</text>
</svg>
"##;
    let path = write_file(&dir, "poster.svg", svg.as_bytes());

    let found = extract_design(&path, "svg").expect("svg should parse");
    assert_eq!(found.width, 640);
    assert_eq!(found.height, 360);
    assert!(found
        .text_snippets
        .iter()
        .any(|s| s == "Midnight Poster"));
    assert!(found.text_snippets.iter().any(|s| s == "Evening study"));
    assert!(found.text_snippets.iter().any(|s| s == "Good evening"));
    assert!(found.palette_hex.iter().any(|s| s == "#8CB9FF"));
    assert!(found.color_names.iter().any(|n| n == "blue"));
}

fn psd_layer_record(
    pascal_name: &str,
    unicode_name: &str,
    visible: bool,
    rect_top_left_bottom_right: [i32; 4],
) -> Vec<u8> {
    let mut rec = Vec::new();
    for v in rect_top_left_bottom_right {
        rec.extend_from_slice(&v.to_be_bytes());
    }
    // Three channels.
    rec.extend_from_slice(&3u16.to_be_bytes());
    for channel_id in 0..3i16 {
        rec.extend_from_slice(&channel_id.to_be_bytes());
        rec.extend_from_slice(&0u32.to_be_bytes());
    }
    rec.extend_from_slice(b"8BIM");
    rec.extend_from_slice(b"norm");
    rec.push(255); // opacity
    rec.push(0); // clipping
    rec.push(if visible { 0x00 } else { 0x02 });
    rec.push(0); // filler

    let mut extra = Vec::new();
    // Layer mask data + blending ranges (both empty).
    extra.extend_from_slice(&0u32.to_be_bytes());
    extra.extend_from_slice(&0u32.to_be_bytes());

    // Pascal layer name padded to a multiple of 4 bytes.
    let pbytes = pascal_name.as_bytes();
    let plen = pbytes.len().min(255);
    extra.push(plen as u8);
    extra.extend_from_slice(&pbytes[..plen]);
    let total = 1 + plen;
    let pad = (4 - (total % 4)) % 4;
    extra.extend(std::iter::repeat_n(0u8, pad));

    // Additional layer info block with Unicode name ("luni").
    let units: Vec<u16> = unicode_name.encode_utf16().collect();
    let mut luni = Vec::new();
    luni.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for unit in &units {
        luni.extend_from_slice(&unit.to_be_bytes());
    }
    if luni.len() % 2 == 1 {
        luni.push(0);
    }
    extra.extend_from_slice(b"8BIM");
    extra.extend_from_slice(b"luni");
    extra.extend_from_slice(&(luni.len() as u32).to_be_bytes());
    extra.extend_from_slice(&luni);

    rec.extend_from_slice(&(extra.len() as u32).to_be_bytes());
    rec.extend_from_slice(&extra);
    rec
}

fn build_psd(include_layers: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes()); // version
    out.extend_from_slice(&[0u8; 6]); // reserved
    out.extend_from_slice(&3u16.to_be_bytes()); // channels
    out.extend_from_slice(&1080u32.to_be_bytes()); // height
    out.extend_from_slice(&1920u32.to_be_bytes()); // width
    out.extend_from_slice(&8u16.to_be_bytes()); // bit depth
    out.extend_from_slice(&3u16.to_be_bytes()); // RGB color mode
    out.extend_from_slice(&0u32.to_be_bytes()); // color mode data length
    out.extend_from_slice(&0u32.to_be_bytes()); // image resources length

    if !include_layers {
        out.extend_from_slice(&0u32.to_be_bytes()); // flattened: no layer section
        return out;
    }

    let mut layers = Vec::new();
    layers.extend_from_slice(&2i16.to_be_bytes());
    layers.extend_from_slice(&psd_layer_record(
        "Hero",
        "Hero Title",
        true,
        [10, 20, 550, 1940],
    ));
    layers.extend_from_slice(&psd_layer_record(
        "Hidden",
        "Hidden Draft",
        false,
        [550, 0, 1080, 1920],
    ));

    let mut section = Vec::new();
    section.extend_from_slice(&(layers.len() as u32).to_be_bytes());
    section.extend_from_slice(&layers);
    section.extend_from_slice(&0u32.to_be_bytes()); // global layer mask info length

    out.extend_from_slice(&(section.len() as u32).to_be_bytes());
    out.extend_from_slice(&section);
    out.extend_from_slice(&0u16.to_be_bytes()); // raw image data compression
    out
}

#[test]
fn psd_extracts_header_and_both_layers_with_visibility() {
    let dir = TempDir::new().unwrap();
    let path = write_file(&dir, "hero.psd", &build_psd(true));

    let found = extract_design(&path, "psd").expect("psd should parse");
    assert_eq!(found.width, 1920);
    assert_eq!(found.height, 1080);
    assert_eq!(found.color_mode, "RGB");
    assert_eq!(found.bit_depth, Some(8));
    assert!(found.warnings.is_empty(), "warnings: {:?}", found.warnings);
    assert_eq!(found.layers.len(), 2);

    assert_eq!(found.layers[0].name, "Hero Title");
    assert!(found.layers[0].visible);
    assert_eq!(found.layers[0].bounds, Some([20, 10, 1940, 550]));

    assert_eq!(found.layers[1].name, "Hidden Draft");
    assert!(!found.layers[1].visible);
    assert_eq!(found.layers[1].bounds, Some([0, 550, 1920, 1080]));
}

#[test]
fn psd_flattened_and_truncated_are_safe() {
    let dir = TempDir::new().unwrap();

    let flat_path = write_file(&dir, "flat.psd", &build_psd(false));
    let flat = extract_design(&flat_path, "psd").expect("flattened psd should parse");
    assert_eq!(flat.width, 1920);
    assert_eq!(flat.height, 1080);
    assert!(flat.layers.is_empty());
    assert!(flat.warnings.is_empty());

    let full = build_psd(true);
    let truncated_path = write_file(&dir, "truncated.psd", &full[..80]);
    let truncated = extract_design(&truncated_path, "psd").expect("header is intact");
    assert_eq!(truncated.width, 1920);
    assert!(!truncated.warnings.is_empty());

    let short_path = write_file(&dir, "short.psd", b"8BPS\x00\x01");
    assert!(extract_design(&short_path, "psd").is_none());
}

fn build_pdf_with_stream(
    title: &str,
    author: &str,
    stream: &[u8],
    compressed: bool,
    encrypted: bool,
) -> Vec<u8> {
    let payload = if compressed {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(stream).unwrap();
        encoder.finish().unwrap()
    } else {
        stream.to_vec()
    };

    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n",
    );
    let dict = if compressed {
        format!(
            "<< /Length {} /Filter /FlateDecode >>",
            payload.len()
        )
    } else {
        format!("<< /Length {} >>", payload.len())
    };
    pdf.extend_from_slice(format!("4 0 obj\n{}\nstream\n", dict).as_bytes());
    pdf.extend_from_slice(&payload);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");
    pdf.extend_from_slice(
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );
    let info = format!(
        "6 0 obj\n<< /Title ({}) /Author ({}) >>\nendobj\n",
        title, author
    );
    pdf.extend_from_slice(info.as_bytes());
    if encrypted {
        pdf.extend_from_slice(
            b"7 0 obj\n<< /Filter /Standard /V 1 /R 2 /O (xx) /U (yy) /P -4 >>\nendobj\n",
        );
        pdf.extend_from_slice(
            b"trailer\n<< /Size 8 /Root 1 0 R /Info 6 0 R /Encrypt 7 0 R >>\n%%EOF\n",
        );
    } else {
        pdf.extend_from_slice(
            b"trailer\n<< /Size 7 /Root 1 0 R /Info 6 0 R >>\n%%EOF\n",
        );
    }
    pdf
}

#[test]
fn pdf_flate_stream_extracts_text_and_metadata() {
    let dir = TempDir::new().unwrap();
    let content = b"BT /F1 12 Tf 72 720 Td (North production brief midnight scene) Tj ET";
    let pdf = build_pdf_with_stream("North Brief", "Motif Team", content, true, false);
    let path = write_file(&dir, "brief.pdf", &pdf);

    let found = extract_pdf(&path).expect("pdf should parse");
    assert_eq!(found.page_count, 1);
    assert!(!found.encrypted);
    assert_eq!(found.title.as_deref(), Some("North Brief"));
    assert_eq!(found.author.as_deref(), Some("Motif Team"));
    assert!(!found.pages.is_empty());
    assert_eq!(
        found.pages[0].text,
        "North production brief midnight scene"
    );
    assert_eq!(found.pages[0].page_number, 1);
    assert!(found.warnings.is_empty(), "warnings: {:?}", found.warnings);
}

#[test]
fn pdf_tj_array_and_uncompressed_fallback() {
    let dir = TempDir::new().unwrap();
    let content = b"BT /F1 12 Tf 72 720 Td [(Alpha) -20 (Beta) -200 (Gamma)] TJ ET";
    let pdf = build_pdf_with_stream("", "", content, false, false);
    let path = write_file(&dir, "array.pdf", &pdf);

    let found = extract_pdf(&path).expect("pdf should parse");
    assert_eq!(found.page_count, 1);
    assert_eq!(found.pages[0].text, "AlphaBeta Gamma");
}

#[test]
fn pdf_encrypted_is_detected_without_panic() {
    let dir = TempDir::new().unwrap();
    let content = b"BT /F1 12 Tf 72 720 Td (Secret text) Tj ET";
    let pdf = build_pdf_with_stream("Secret Brief", "Author", content, true, true);
    let path = write_file(&dir, "encrypted.pdf", &pdf);

    let found = extract_pdf(&path).expect("encrypted pdf should still be summarized");
    assert!(found.encrypted);
    assert_eq!(found.page_count, 1);
    assert!(!found.warnings.is_empty());
    assert!(found.pages.is_empty());
}

#[test]
fn corrupt_and_truncated_inputs_return_clean_results() {
    let dir = TempDir::new().unwrap();

    // Empty files.
    let empty = write_file(&dir, "empty.bin", b"");
    assert!(extract_design(&empty, "png").is_none());
    assert!(extract_design(&empty, "jpg").is_none());
    assert!(extract_design(&empty, "svg").is_none());
    assert!(extract_design(&empty, "psd").is_none());
    assert!(extract_pdf(&empty).is_none());

    // Garbage with wrong magic.
    let garbage = write_file(&dir, "garbage.bin", b"this is not a design or document");
    for ext in ["png", "jpeg", "webp", "gif", "bmp", "svg", "psd", "unknown"] {
        assert!(extract_design(&garbage, ext).is_none(), "ext {ext}");
    }
    assert!(extract_pdf(&garbage).is_none());

    // Truncated PNG.
    let png_dir = TempDir::new().unwrap();
    let png_path = png_dir.path().join("cut.png");
    let img = image::RgbImage::from_pixel(16, 16, image::Rgb([10, 20, 30]));
    img.save(&png_path).unwrap();
    let png_bytes = fs::read(&png_path).unwrap();
    let cut_png = write_file(&dir, "cut.png", &png_bytes[..20.min(png_bytes.len())]);
    assert!(extract_design(&cut_png, "png").is_none());

    // Truncated SVG should not panic; either None or a warning-bearing result.
    let cut_svg = write_file(&dir, "cut.svg", b"<svg width=\"100\"");
    if let Some(found) = extract_design(&cut_svg, "svg") {
        assert_eq!(found.width, 100);
    }

    // Truncated/corrupt PSD with valid header but bogus lengths.
    let mut corrupt_psd = build_psd(false);
    corrupt_psd.extend_from_slice(&[0xFF; 12]);
    let corrupt_psd_path = write_file(&dir, "corrupt.psd", &corrupt_psd);
    let found = extract_design(&corrupt_psd_path, "psd").expect("valid header remains parseable");
    assert_eq!(found.width, 1920);
    assert!(found.layers.is_empty());

    // Flattened PSD with huge layer section length.
    let mut huge = build_psd(false);
    huge[26 + 4 + 4..26 + 4 + 4 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    huge.extend_from_slice(&[0xAB; 16]);
    let huge_path = write_file(&dir, "huge.psd", &huge);
    let found = extract_design(&huge_path, "psd").expect("valid header remains parseable");
    assert!(!found.warnings.is_empty());

    // Truncated PDF header only.
    let cut_pdf = write_file(&dir, "cut.pdf", b"%PDF-1.4\n");
    let found = extract_pdf(&cut_pdf).expect("pdf magic is valid");
    assert_eq!(found.page_count, 0);
    assert!(!found.encrypted);
    assert!(!found.warnings.is_empty());

    // PDF with corrupt Flate stream payload.
    let mut corrupt_pdf = build_pdf_with_stream("Broken", "Author", b"garbage", true, false);
    let marker = b"stream\n";
    let pos = corrupt_pdf
        .windows(marker.len())
        .position(|w| w == marker)
        .expect("stream marker");
    let payload_start = pos + marker.len();
    for b in &mut corrupt_pdf[payload_start..payload_start + 5] {
        *b = 0xFF;
    }
    let corrupt_pdf_path = write_file(&dir, "corrupt.pdf", &corrupt_pdf);
    let found = extract_pdf(&corrupt_pdf_path).expect("pdf structure is valid");
    assert_eq!(found.page_count, 1);
    assert!(found.pages.is_empty());
    assert!(!found.warnings.is_empty());
}

#[test]
fn pdf_deeply_nested_array_parses_iteratively_without_stack_overflow() {
    let dir = TempDir::new().unwrap();
    let depth = 5000usize;
    let mut content = Vec::new();
    content.extend_from_slice(b"BT /F1 12 Tf 72 720 Td ");
    content.extend(std::iter::repeat_n(b'[', depth));
    content.extend_from_slice(b"(Deep) Tj");
    content.extend(std::iter::repeat_n(b']', depth));
    content.extend_from_slice(b" ET");
    let pdf = build_pdf_with_stream("Deep Array", "Motif Team", &content, false, false);
    let path = write_file(&dir, "deep-array.pdf", &pdf);

    let found = extract_pdf(&path).expect("deeply nested PDF array must still parse");
    assert_eq!(found.page_count, 1);
    assert_eq!(found.title.as_deref(), Some("Deep Array"));
}
