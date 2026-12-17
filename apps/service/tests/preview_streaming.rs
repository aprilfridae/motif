//! Router integration tests for video/PDF streaming previews (HTTP Range,
//! headers, MIME types) and symlink/grant security boundaries.

use motif_service::{bind_listener, build_router, serve_router, ServiceConfig};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "motif-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn header(resp: &reqwest::Response, name: &str) -> String {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

async fn start_service(data_dir: &Path) -> (String, tokio::task::JoinHandle<()>) {
    fs::create_dir_all(data_dir).unwrap();
    let cfg = ServiceConfig {
        bind_addr: [127, 0, 0, 1],
        port: 0,
        db_path: Some(data_dir.join("motif.db")),
        data_dir: Some(data_dir.to_path_buf()),
        seed_demo_if_empty: false,
        start_background_tasks: false,
        ..Default::default()
    };
    let app = build_router(&cfg).unwrap();
    let listener = bind_listener(&cfg).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = serve_router(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn router_streams_video_and_pdf_with_range_and_headers() {
    let tmp = TempDir::new("preview-router");
    let root = tmp.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let video_bytes: Vec<u8> = b"0123456789abcdefghijklmnopqrstuvwxyzABCD".to_vec();
    let pdf_bytes: Vec<u8> = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n".to_vec();
    fs::write(root.join("clip.mp4"), &video_bytes).unwrap();
    fs::write(root.join("clip.mov"), b"mov data").unwrap();
    fs::write(root.join("clip.webm"), b"webm data").unwrap();
    fs::write(root.join("doc.pdf"), &pdf_bytes).unwrap();
    fs::write(root.join("pic.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(root.join("note.txt"), b"plain note").unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.mp4"), b"secret video").unwrap();
    fs::write(outside.join("secret.pdf"), b"%PDF-1.4 secret").unwrap();

    let (base, server) = start_service(&tmp.path().join("data")).await;
    let client = reqwest::Client::new();

    let res = client
        .post(format!("{base}/api/v1/roots/enroll"))
        .json(&json!({
            "id": "r1",
            "label": "Test",
            "mount_path": root.to_string_lossy(),
        }))
        .send()
        .await
        .unwrap();
    assert!(
        res.status().is_success(),
        "enroll failed: {}",
        res.text().await.unwrap()
    );

    let search: Value = client
        .get(format!("{base}/api/v1/search?limit=100"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = search["items"].as_array().unwrap();
    let find = |name: &str| {
        items
            .iter()
            .find(|i| i["display_name"] == name)
            .unwrap_or_else(|| panic!("missing item {name} in {items:?}"))
    };
    let rev = |item: &Value| item["revision_id"].as_str().unwrap().to_string();

    let mp4 = find("clip.mp4");
    let mp4_rev = rev(mp4);
    assert_eq!(
        mp4["preview_url"],
        Value::String(format!("/api/v1/preview/video/{mp4_rev}"))
    );
    for name in ["clip.mov", "clip.webm"] {
        let item = find(name);
        assert_eq!(
            item["preview_url"],
            Value::String(format!("/api/v1/preview/video/{}", rev(item)))
        );
    }
    let pdf = find("doc.pdf");
    let pdf_rev = rev(pdf);
    assert_eq!(
        pdf["preview_url"],
        Value::String(format!("/api/v1/preview/file/{pdf_rev}"))
    );
    let png = find("pic.png");
    let png_rev = rev(png);
    assert_eq!(
        png["preview_url"],
        Value::String(format!("/api/v1/preview/file/{png_rev}"))
    );
    assert!(find("note.txt")["preview_url"].is_null());

    // Video full response.
    let resp = client
        .get(format!("{base}/api/v1/preview/video/{mp4_rev}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "video/mp4");
    assert_eq!(header(&resp, "accept-ranges"), "bytes");
    assert_eq!(header(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&resp, "content-length"),
        video_bytes.len().to_string()
    );
    assert_eq!(resp.bytes().await.unwrap().as_ref(), video_bytes.as_slice());

    // Video partial response (Range: bytes=0-15).
    let resp = client
        .get(format!("{base}/api/v1/preview/video/{mp4_rev}"))
        .header("Range", "bytes=0-15")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 206);
    assert_eq!(header(&resp, "content-type"), "video/mp4");
    assert_eq!(header(&resp, "accept-ranges"), "bytes");
    assert_eq!(header(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&resp, "content-range"),
        format!("bytes 0-15/{}", video_bytes.len())
    );
    assert_eq!(header(&resp, "content-length"), "16");
    assert_eq!(resp.bytes().await.unwrap().as_ref(), &video_bytes[0..16]);

    // Video unsatisfiable range -> 416.
    let resp = client
        .get(format!("{base}/api/v1/preview/video/{mp4_rev}"))
        .header("Range", "bytes=9999-10000")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 416);
    assert_eq!(
        header(&resp, "content-range"),
        format!("bytes */{}", video_bytes.len())
    );

    // PDF full response (inline, nosniff, range-capable).
    let resp = client
        .get(format!("{base}/api/v1/preview/file/{pdf_rev}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "application/pdf");
    assert_eq!(header(&resp, "content-disposition"), "inline");
    assert_eq!(header(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(header(&resp, "accept-ranges"), "bytes");
    assert_eq!(
        header(&resp, "content-length"),
        pdf_bytes.len().to_string()
    );
    assert_eq!(resp.bytes().await.unwrap().as_ref(), pdf_bytes.as_slice());

    // PDF partial response (PDF.js range requests).
    let resp = client
        .get(format!("{base}/api/v1/preview/file/{pdf_rev}"))
        .header("Range", "bytes=0-7")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 206);
    assert_eq!(header(&resp, "content-type"), "application/pdf");
    assert_eq!(header(&resp, "content-disposition"), "inline");
    assert_eq!(header(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&resp, "content-range"),
        format!("bytes 0-7/{}", pdf_bytes.len())
    );
    assert_eq!(header(&resp, "content-length"), "8");
    assert_eq!(resp.bytes().await.unwrap().as_ref(), b"%PDF-1.4");

    // PDF unsatisfiable range -> 416.
    let resp = client
        .get(format!("{base}/api/v1/preview/file/{pdf_rev}"))
        .header("Range", "bytes=9999-")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 416);
    assert_eq!(
        header(&resp, "content-range"),
        format!("bytes */{}", pdf_bytes.len())
    );

    // Image still served with its existing headers.
    let resp = client
        .get(format!("{base}/api/v1/preview/file/{png_rev}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "image/png");
    assert_eq!(header(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(header(&resp, "cache-control"), "private, max-age=60");

    // Unsupported document extension is not previewable.
    let txt_rev = rev(find("note.txt"));
    let resp = client
        .get(format!("{base}/api/v1/preview/file/{txt_rev}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);

    // Symlinked video/PDF leaves are rejected with 404.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let video_path = root.join("clip.mp4");
        fs::remove_file(&video_path).unwrap();
        symlink(outside.join("secret.mp4"), &video_path).unwrap();
        let resp = client
            .get(format!("{base}/api/v1/preview/video/{mp4_rev}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 404);

        let pdf_path = root.join("doc.pdf");
        fs::remove_file(&pdf_path).unwrap();
        symlink(outside.join("secret.pdf"), &pdf_path).unwrap();
        let resp = client
            .get(format!("{base}/api/v1/preview/file/{pdf_rev}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 404);
    }

    // Give background tasks a moment to unwind, then stop the test server.
    tokio::time::sleep(Duration::from_millis(10)).await;
    server.abort();
}
