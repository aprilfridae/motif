//! Universal audio audition streaming: MIME detection and HTTP byte-range
//! (206/416) serving for `/api/v1/preview/audio/:rev`, independent of the
//! underlying audio container so any browser-native or pass-through format
//! can be streamed and seeked.

use axum::body::Bytes;
use axum::http::{header, StatusCode};
use axum::response::Response;
use futures_util::stream::unfold;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};

/// Map a file path to a content type by extension (case-insensitive).
///
/// Covers the formats Motif can encounter for audio audition, defaulting to
/// `application/octet-stream` so an unknown extension never leaks a wrong type.
pub fn audio_mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("m4a") | Some("mp4") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("ogg") | Some("oga") | Some("opus") => "audio/ogg",
        Some("aif") | Some("aiff") | Some("aifc") => "audio/aiff",
        Some("webm") => "audio/webm",
        Some("caf") => "audio/x-caf",
        Some("mid") | Some("midi") => "audio/midi",
        _ => "application/octet-stream",
    }
}

/// Map a video file path to a content type by extension (case-insensitive).
/// Returns `None` for extensions Motif does not stream as video.
pub fn video_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mp4") | Some("m4v") => Some("video/mp4"),
        Some("mov") => Some("video/quicktime"),
        Some("webm") => Some("video/webm"),
        Some("mkv") => Some("video/x-matroska"),
        Some("ogv") => Some("video/ogg"),
        Some("avi") => Some("video/x-msvideo"),
        _ => None,
    }
}

/// Map an inline file-preview path (images and PDF documents) to a content
/// type by extension (case-insensitive). Returns `None` if unsupported.
pub fn preview_file_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        Some("svg") => Some("image/svg+xml"),
        Some("bmp") => Some("image/bmp"),
        Some("pdf") => Some("application/pdf"),
        _ => None,
    }
}

/// Whether the format plays natively in a browser `<audio>` element without
/// transcoding. `false` signals the caller to fall back to a pass-through
/// (download or player-side) delivery.
pub fn browser_native_audio(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("wav")
            | Some("mp3")
            | Some("flac")
            | Some("m4a")
            | Some("aac")
            | Some("ogg")
            | Some("opus")
            | Some("webm")
    )
}

/// Parse an HTTP `Range` header value into an inclusive `(start, end)` byte
/// range within `[0, total_len)`.
///
/// Accepts `bytes=start-end`, `bytes=start-` (to EOF) and `bytes=-suffix`
/// (last N bytes). Per RFC 9110 §14.1.2, an `end` past EOF is clamped to the
/// last byte as long as `start` is within the file; ranges whose `start` is at
/// or past EOF, malformed values, and empty/zero-length ranges return `None`.
pub fn parse_byte_range(range_header: Option<&str>, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = range_header?.trim().strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        // Suffix form: `bytes=-N` — the last N bytes.
        let suffix = end_s.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }

    let start = start_s.parse::<u64>().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<u64>().ok()?
    };
    if end < start {
        return None;
    }
    // RFC 9110 §14.1.2: a satisfiable range whose end is past EOF is clamped
    // to the last byte instead of being rejected with 416.
    Some((start, end.min(total_len - 1)))
}

/// Stream `data` with HTTP range support.
///
/// * `Range` present and satisfiable  -> `206 Partial Content` with
///   `Content-Range`, `Accept-Ranges: bytes`, `Content-Length` and
///   `Cache-Control: no-store`.
/// * `Range` absent                   -> `200 OK` with `Accept-Ranges: bytes`.
/// * `Range` present but invalid      -> `416 Range Not Satisfiable`.
pub fn stream_audio_bytes(
    data: &[u8],
    mime: &'static str,
    range_header: Option<&str>,
) -> Response {
    let total = data.len() as u64;
    match parse_byte_range(range_header, total) {
        Some((start, end)) => {
            let slice = &data[start as usize..=end as usize];
            Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .header(header::CONTENT_LENGTH, slice.len().to_string())
                .header(header::CACHE_CONTROL, "no-store")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(axum::body::Body::from(slice.to_vec()))
                .unwrap()
        }
        None if range_header.is_some() => Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(axum::body::Body::empty())
            .unwrap(),
        None => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total.to_string())
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(axum::body::Body::from(data.to_vec()))
            .unwrap(),
    }
}

type TranscodeSlot = Arc<tokio::sync::Mutex<Option<Result<Arc<Vec<u8>>, String>>>>;

/// Bounded, single-flight cache of transcoded WAV previews keyed by content
/// digest/mtime metadata.
///
/// Keeping the per-key slot lock held across the transcode means concurrent
/// Range/seek requests for the same file wait for the single in-flight decode
/// and then reuse the cached WAV instead of re-decoding on every seek. At most
/// `capacity` keys are retained (FIFO eviction).
pub struct TranscodeCache {
    slots: Mutex<VecDeque<(String, TranscodeSlot)>>,
    capacity: usize,
}

impl TranscodeCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: Mutex::new(VecDeque::new()),
            capacity: capacity.max(1),
        }
    }

    fn slot(&self, key: &str) -> TranscodeSlot {
        let mut slots = self.slots.lock().unwrap();
        if let Some(pos) = slots.iter().position(|(k, _)| k == key) {
            if let Some(item) = slots.remove(pos) {
                let slot = Arc::clone(&item.1);
                slots.push_back(item);
                return slot;
            }
        }
        if slots.len() >= self.capacity {
            slots.pop_front();
        }
        let slot: TranscodeSlot = Arc::new(tokio::sync::Mutex::new(None));
        slots.push_back((key.to_string(), Arc::clone(&slot)));
        slot
    }

    /// Return the cached transcoded WAV for `key`, or run `transcode` once
    /// while other concurrent callers for the same key wait on the slot.
    pub async fn get_or_transcode<F, Fut>(
        &self,
        key: &str,
        transcode: F,
    ) -> Result<Arc<Vec<u8>>, String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
    {
        let slot = self.slot(key);
        let mut guard = slot.lock().await;
        if let Some(cached) = guard.as_ref() {
            return cached.clone();
        }
        let result = transcode().await.map(Arc::new);
        *guard = Some(result.clone());
        result
    }
}

fn file_chunk_stream(
    file: tokio::fs::File,
    remaining: u64,
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send {
    unfold((file, remaining), |(mut file, remaining)| async move {
        if remaining == 0 {
            return None;
        }
        let limit = remaining.min(64 * 1024) as usize;
        let mut buf = vec![0u8; limit];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(Bytes::from(buf)), (file, remaining - n as u64)))
            }
            Err(err) => Some((Err(err), (file, 0))),
        }
    })
}

/// Asynchronously stream an audio file on disk with HTTP range support.
///
/// Thin compatibility wrapper around [`stream_media_file`].
pub async fn stream_audio_file(
    path: &Path,
    mime: &'static str,
    range_header: Option<&str>,
) -> Response {
    stream_media_file(path, mime, range_header, false).await
}

/// Asynchronously stream a file on disk with HTTP range support, without
/// reading the whole file into memory or silently truncating large files.
///
/// * `Range` present and satisfiable  -> `206 Partial Content` with
///   `Content-Range`, `Accept-Ranges: bytes`, `Content-Length`,
///   `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.
/// * `Range` absent                   -> `200 OK` streaming the full file.
/// * `Range` present but invalid      -> `416 Range Not Satisfiable`.
///
/// When `inline_disposition` is true, `Content-Disposition: inline` is added
/// (used for PDF.js inline document rendering).
pub async fn stream_media_file(
    path: &Path,
    mime: &'static str,
    range_header: Option<&str>,
    inline_disposition: bool,
) -> Response {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        Err(_) => {
            return Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(axum::body::Body::from("file unavailable"))
                .unwrap()
        }
    };
    let total = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => {
            return Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(axum::body::Body::from("file unavailable"))
                .unwrap()
        }
    };
    if total == 0 {
        let mut builder = Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
        if inline_disposition {
            builder = builder.header(header::CONTENT_DISPOSITION, "inline");
        }
        return builder.body(axum::body::Body::empty()).unwrap();
    }

    if let Some(rh) = range_header {
        let Some((start, end)) = parse_byte_range(Some(rh), total) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(axum::body::Body::empty())
                .unwrap();
        };
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(axum::body::Body::from("seek failed"))
                .unwrap();
        }
        let len = end - start + 1;
        let stream = file_chunk_stream(file, len);
        let mut builder = Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            )
            .header(header::CONTENT_LENGTH, len.to_string())
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
        if inline_disposition {
            builder = builder.header(header::CONTENT_DISPOSITION, "inline");
        }
        return builder
            .body(axum::body::Body::from_stream(stream))
            .unwrap();
    }

    let stream = file_chunk_stream(file, total);
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, total.to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if inline_disposition {
        builder = builder.header(header::CONTENT_DISPOSITION, "inline");
    }
    builder.body(axum::body::Body::from_stream(stream)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn audio_mime_covers_every_supported_format() {
        let cases: &[(&str, &str)] = &[
            ("a.wav", "audio/wav"),
            ("b.mp3", "audio/mpeg"),
            ("c.flac", "audio/flac"),
            ("d.m4a", "audio/mp4"),
            ("e.mp4", "audio/mp4"),
            ("f.aac", "audio/aac"),
            ("g.ogg", "audio/ogg"),
            ("h.oga", "audio/ogg"),
            ("i.opus", "audio/ogg"),
            ("j.aif", "audio/aiff"),
            ("k.aiff", "audio/aiff"),
            ("l.aifc", "audio/aiff"),
            ("m.webm", "audio/webm"),
            ("n.caf", "audio/x-caf"),
            ("o.mid", "audio/midi"),
            ("p.midi", "audio/midi"),
        ];
        for (name, mime) in cases {
            assert_eq!(
                audio_mime_for_path(Path::new(name)),
                *mime,
                "wrong MIME for {name}"
            );
        }
    }

    #[test]
    fn audio_mime_is_case_insensitive_and_defaults_safely() {
        assert_eq!(audio_mime_for_path(Path::new("SONG.WAV")), "audio/wav");
        assert_eq!(audio_mime_for_path(Path::new("Track.MP3")), "audio/mpeg");
        assert_eq!(
            audio_mime_for_path(Path::new("no-extension")),
            "application/octet-stream"
        );
    }

    #[test]
    fn browser_native_audio_classifies_correctly() {
        for native in ["a.wav", "b.mp3", "c.flac", "d.m4a", "e.aac", "f.ogg", "g.opus", "h.webm"] {
            assert!(browser_native_audio(Path::new(native)), "{native} should be native");
        }
        for passthrough in ["a.aif", "b.aiff", "c.aifc", "d.caf", "e.oga", "f.mid", "g.midi", "h.mp4"] {
            assert!(
                !browser_native_audio(Path::new(passthrough)),
                "{passthrough} should not be native"
            );
        }
    }

    #[test]
    fn parse_byte_range_handles_all_forms() {
        // Normal, open-ended, suffix.
        assert_eq!(parse_byte_range(Some("bytes=0-3"), 100), Some((0, 3)));
        assert_eq!(parse_byte_range(Some("bytes=10-"), 100), Some((10, 99)));
        assert_eq!(parse_byte_range(Some("bytes=-10"), 100), Some((90, 99)));
        assert_eq!(parse_byte_range(Some("bytes=0-0"), 5), Some((0, 0)));

        // Suffix larger than the file clamps to the whole file.
        assert_eq!(parse_byte_range(Some("bytes=-500"), 100), Some((0, 99)));

        // An end past EOF is clamped to the last byte (RFC 9110 §14.1.2) when
        // the start is still within the file.
        assert_eq!(parse_byte_range(Some("bytes=90-500"), 100), Some((90, 99)));
        assert_eq!(parse_byte_range(Some("bytes=99-200"), 100), Some((99, 99)));
        assert_eq!(parse_byte_range(Some("bytes=5-99"), 100), Some((5, 99)));

        // Out-of-bounds and malformed -> rejected.
        assert_eq!(parse_byte_range(Some("bytes=100-200"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=100-"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=5-3"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=-0"), 100), None);
        assert_eq!(parse_byte_range(Some("garbage"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes="), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=abc-def"), 100), None);

        // No header, or empty file.
        assert_eq!(parse_byte_range(None, 100), None);
        assert_eq!(parse_byte_range(Some("bytes=0-3"), 0), None);
    }

    #[test]
    fn stream_returns_200_without_range() {
        let data = b"hello world audio";
        let resp = stream_audio_bytes(data, "audio/wav", None);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        assert_eq!(
            resp.headers().get(header::CONTENT_LENGTH).unwrap(),
            &data.len().to_string()
        );
        assert_eq!(resp.headers().get(header::CONTENT_TYPE).unwrap(), "audio/wav");
        assert!(resp.headers().get(header::CONTENT_RANGE).is_none());
    }

    #[test]
    fn stream_returns_206_with_range() {
        let data = b"0123456789";
        let resp = stream_audio_bytes(data, "audio/mpeg", Some("bytes=2-4"));
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 2-4/10"
        );
        assert_eq!(resp.headers().get(header::CONTENT_LENGTH).unwrap(), "3");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            resp.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
    }

    #[test]
    fn stream_returns_206_with_suffix_range() {
        let data = b"0123456789";
        let resp = stream_audio_bytes(data, "audio/mpeg", Some("bytes=-3"));
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 7-9/10"
        );
        assert_eq!(resp.headers().get(header::CONTENT_LENGTH).unwrap(), "3");
    }

    #[test]
    fn stream_clamps_206_range_end_to_eof() {
        let data = b"0123456789";
        let resp = stream_audio_bytes(data, "audio/wav", Some("bytes=5-500"));
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 5-9/10"
        );
        assert_eq!(resp.headers().get(header::CONTENT_LENGTH).unwrap(), "5");
    }

    #[test]
    fn stream_returns_416_for_invalid_range() {
        let data = b"0123456789";
        let resp = stream_audio_bytes(data, "audio/wav", Some("bytes=50-100"));
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */10"
        );
        assert_eq!(
            resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
    }

    #[test]
    fn video_mime_covers_all_previewable_containers() {
        let cases: &[(&str, &str)] = &[
            ("a.mp4", "video/mp4"),
            ("b.m4v", "video/mp4"),
            ("c.mov", "video/quicktime"),
            ("d.webm", "video/webm"),
            ("e.mkv", "video/x-matroska"),
            ("f.ogv", "video/ogg"),
            ("g.avi", "video/x-msvideo"),
        ];
        for (name, mime) in cases {
            assert_eq!(
                video_mime_for_path(Path::new(name)),
                Some(*mime),
                "wrong video MIME for {name}"
            );
        }
        assert_eq!(video_mime_for_path(Path::new("CLIP.MP4")), Some("video/mp4"));
        assert_eq!(video_mime_for_path(Path::new("song.wav")), None);
        assert_eq!(video_mime_for_path(Path::new("no-extension")), None);
    }

    #[test]
    fn preview_file_mime_covers_images_and_pdf() {
        let cases: &[(&str, &str)] = &[
            ("a.png", "image/png"),
            ("b.jpg", "image/jpeg"),
            ("c.jpeg", "image/jpeg"),
            ("d.webp", "image/webp"),
            ("e.gif", "image/gif"),
            ("f.svg", "image/svg+xml"),
            ("g.bmp", "image/bmp"),
            ("h.pdf", "application/pdf"),
        ];
        for (name, mime) in cases {
            assert_eq!(
                preview_file_mime_for_path(Path::new(name)),
                Some(*mime),
                "wrong preview MIME for {name}"
            );
        }
        assert_eq!(
            preview_file_mime_for_path(Path::new("DOC.PDF")),
            Some("application/pdf")
        );
        assert_eq!(preview_file_mime_for_path(Path::new("clip.mp4")), None);
        assert_eq!(preview_file_mime_for_path(Path::new("no-extension")), None);
    }

    #[tokio::test]
    async fn stream_media_file_sets_nosniff_inline_disposition_and_ranges() {
        let name = format!(
            "motif-stream-test-{}-{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        let data = b"%PDF-1.4\n0123456789abcdef\n%%EOF\n";
        tokio::fs::write(&path, data).await.unwrap();

        let full = stream_media_file(&path, "application/pdf", None, true).await;
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(
            full.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/pdf"
        );
        assert_eq!(
            full.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "inline"
        );
        assert_eq!(
            full.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(
            full.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        let body = axum::body::to_bytes(full.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), data);

        let partial = stream_media_file(&path, "application/pdf", Some("bytes=0-7"), true).await;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial.headers().get(header::CONTENT_RANGE).unwrap(),
            &format!("bytes 0-7/{}", data.len())
        );
        assert_eq!(
            partial.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "inline"
        );
        assert_eq!(
            partial
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .unwrap(),
            "nosniff"
        );
        let body = axum::body::to_bytes(partial.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), b"%PDF-1.4");

        let invalid = stream_media_file(&path, "application/pdf", Some("bytes=999-"), true).await;
        assert_eq!(invalid.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            invalid.headers().get(header::CONTENT_RANGE).unwrap(),
            &format!("bytes */{}", data.len())
        );

        let audio = stream_audio_file(&path, "video/mp4", Some("bytes=0-1")).await;
        assert_eq!(audio.status(), StatusCode::PARTIAL_CONTENT);
        assert!(audio.headers().get(header::CONTENT_DISPOSITION).is_none());
        assert_eq!(
            audio.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );

        let _ = tokio::fs::remove_file(&path).await;
    }
}
