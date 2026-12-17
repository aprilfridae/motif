//! Motif local service library (`motif_service`): serves the scoped local
//! HTTP/REST API, HTTP Range WAV audition streaming, and optional static assets.
//! Used both by the standalone `motifd` CLI daemon and embedded in-process inside
//! the Tauri 2 desktop application for macOS, Windows, and Linux.

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use broker::{seed_north_fixture, Broker, BrokerError, LinkDecisionRequest, SearchParams};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

pub struct ServiceConfig {
    pub port: u16,
    pub db_path: Option<PathBuf>,
    pub demo_dir: Option<PathBuf>,
    pub static_dir: Option<PathBuf>,
    /// When true, only seeds `demo_dir` if the catalog has zero enrolled roots.
    pub seed_demo_if_empty: bool,
    /// When set, removes any legacy auto-seeded roots located under this directory.
    pub prune_sample_dir: Option<PathBuf>,
    /// When true, falls back to an OS-assigned localhost port if `port` is busy.
    pub fallback_ephemeral_port: bool,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            port: 47291,
            db_path: None,
            demo_dir: None,
            static_dir: None,
            seed_demo_if_empty: false,
            prune_sample_dir: None,
            fallback_ephemeral_port: false,
        }
    }
}

struct AppState {
    broker: Mutex<Broker>,
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    kind: Option<String>,
    root: Option<String>,
    bpm_min: Option<String>,
    bpm_max: Option<String>,
    key: Option<String>,
    limit: Option<String>,
    cursor: Option<String>,
}

fn parse_opt_f32(v: Option<String>) -> Option<f32> {
    v.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            t.parse::<f32>().ok()
        }
    })
}

fn parse_opt_usize(v: Option<String>, default: usize) -> usize {
    v.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            t.parse::<usize>().ok()
        }
    })
    .unwrap_or(default)
}

#[derive(Debug, Deserialize)]
struct LinksQuery {
    #[serde(default = "default_hops")]
    hops: usize,
}
fn default_hops() -> usize {
    2
}

#[derive(Debug, Deserialize)]
struct SimilarQuery {
    #[serde(default = "default_sim_limit")]
    limit: usize,
}
fn default_sim_limit() -> usize {
    20
}

#[derive(Debug, Deserialize)]
struct ScanBody {
    root_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OnlineBody {
    online: bool,
}

#[derive(Debug, Deserialize)]
struct PauseBody {
    paused: bool,
}

#[derive(Debug, Deserialize)]
struct EnrollRootBody {
    id: String,
    label: String,
    mount_path: String,
}

fn map_err(err: BrokerError) -> (StatusCode, Json<Value>) {
    match err {
        BrokerError::Unavailable => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "unavailable" })),
        ),
        BrokerError::Offline => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "drive offline" })),
        ),
        BrokerError::InvalidCursor => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid cursor" })),
        ),
        other => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": other.to_string() })),
        ),
    }
}

async fn get_status(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    match broker.status(&grant) {
        Ok(res) => Json(res).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn get_search(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    let params = SearchParams {
        q: q.q,
        kind: q.kind.filter(|s| !s.trim().is_empty()),
        root: q.root.filter(|s| !s.trim().is_empty()),
        bpm_min: parse_opt_f32(q.bpm_min),
        bpm_max: parse_opt_f32(q.bpm_max),
        key: q.key.filter(|s| !s.trim().is_empty()),
        limit: parse_opt_usize(q.limit, 100),
        cursor: q.cursor.filter(|s| !s.trim().is_empty()),
    };
    match broker.search(&grant, &params) {
        Ok(res) => Json(res).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn get_item(
    State(state): State<Arc<AppState>>,
    AxumPath(revision_id): AxumPath<String>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    match broker.inspect(&grant, &revision_id) {
        Ok(res) => Json(res).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn get_links(
    State(state): State<Arc<AppState>>,
    AxumPath(revision_id): AxumPath<String>,
    Query(q): Query<LinksQuery>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    match broker.links(&grant, &revision_id, q.hops) {
        Ok(res) => Json(res).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn post_link_decision(
    State(state): State<Arc<AppState>>,
    Json(body): Json<LinkDecisionRequest>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    match broker.apply_link_decision(&grant, &body) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn get_audio_similar(
    State(state): State<Arc<AppState>>,
    AxumPath(revision_id): AxumPath<String>,
    Query(q): Query<SimilarQuery>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    let grant = match broker.desktop_grant() {
        Ok(g) => g,
        Err(e) => return map_err(e).into_response(),
    };
    match broker.audio_similar(&grant, &revision_id, q.limit) {
        Ok(res) => Json(res).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

fn audio_mime(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("ogg") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("aif") | Some("aiff") => "audio/aiff",
        _ => "audio/wav",
    }
}

fn image_mime(path: &std::path::Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        Some("svg") => Some("image/svg+xml"),
        _ => None,
    }
}

async fn get_preview_file(
    State(state): State<Arc<AppState>>,
    AxumPath(revision_id): AxumPath<String>,
) -> Response {
    let preview = {
        let broker = state.broker.lock().unwrap();
        let grant = match broker.desktop_grant() {
            Ok(g) => g,
            Err(e) => return map_err(e).into_response(),
        };
        match broker.preview_audio(&grant, &revision_id) {
            Ok(p) => p,
            Err(e) => return map_err(e).into_response(),
        }
    };
    let Some(mime) = image_mime(&preview.file_path) else {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported preview").into_response();
    };
    let Ok(meta) = std::fs::metadata(&preview.file_path) else {
        return (StatusCode::SERVICE_UNAVAILABLE, "file unavailable").into_response();
    };
    if meta.len() > 32 * 1024 * 1024 {
        return (StatusCode::PAYLOAD_TOO_LARGE, "preview too large").into_response();
    }
    let Ok(buf) = std::fs::read(&preview.file_path) else {
        return (StatusCode::SERVICE_UNAVAILABLE, "read failed").into_response();
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "private, max-age=60")
        .header(header::CONTENT_LENGTH, buf.len().to_string())
        .body(axum::body::Body::from(buf))
        .unwrap()
}

async fn get_local_suggestions(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let existing: Vec<PathBuf> = {
        let broker = state.broker.lock().unwrap();
        broker
            .catalog()
            .list_roots()
            .unwrap_or_default()
            .into_iter()
            .map(|r| PathBuf::from(String::from_utf8_lossy(&r.mount_path).into_owned()))
            .collect()
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(home) = home {
        let candidates = [
            ("FL Studio", home.join("Documents").join("Image-Line")),
            ("Music", home.join("Music")),
            ("Downloads", home.join("Downloads")),
            ("Desktop", home.join("Desktop")),
            ("Documents", home.join("Documents")),
            ("Pictures", home.join("Pictures")),
            ("Movies", home.join("Movies")),
            ("Videos", home.join("Videos")),
        ];
        for (label, path) in candidates {
            if path.is_dir() && !existing.iter().any(|e| e == &path) {
                out.push(json!({
                    "label": label,
                    "mount_path": path.to_string_lossy(),
                }));
            }
        }
    }
    Json(json!({ "suggestions": out }))
}

async fn get_preview_audio(
    State(state): State<Arc<AppState>>,
    AxumPath(revision_id): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let preview = {
        let broker = state.broker.lock().unwrap();
        let grant = match broker.desktop_grant() {
            Ok(g) => g,
            Err(e) => return map_err(e).into_response(),
        };
        match broker.preview_audio(&grant, &revision_id) {
            Ok(p) => p,
            Err(e) => return map_err(e).into_response(),
        }
    };

    let Ok(mut file) = File::open(&preview.file_path) else {
        return (StatusCode::SERVICE_UNAVAILABLE, "file unavailable").into_response();
    };
    let mime = audio_mime(&preview.file_path);
    let total = file.metadata().map(|m| m.len()).unwrap_or(preview.size_bytes);
    if total == 0 {
        return (StatusCode::NO_CONTENT, "").into_response();
    }

    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("bytes="));

    if let Some(spec) = range_hdr {
        let (start_s, end_s) = spec.split_once('-').unwrap_or((spec, ""));
        let start = start_s.parse::<u64>().unwrap_or(0).min(total - 1);
        let end = end_s
            .parse::<u64>()
            .ok()
            .map(|e| e.min(total - 1))
            .unwrap_or(total - 1)
            .max(start);
        let len = (end - start + 1).min(16 * 1024 * 1024);
        let mut buf = vec![0u8; len as usize];
        if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok() {
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{}", start, start + len - 1, total),
                )
                .header(header::CONTENT_LENGTH, len.to_string())
                .body(axum::body::Body::from(buf))
                .unwrap();
        }
    }

    let capped = total.min(64 * 1024 * 1024) as usize;
    let mut buf = vec![0u8; capped];
    if file.read_exact(&mut buf).is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "read failed").into_response();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, buf.len().to_string())
        .body(axum::body::Body::from(buf))
        .unwrap()
}

async fn post_roots_scan(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ScanBody>,
) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let broker = state.broker.lock().unwrap();
        let targets = match body.root_id {
            Some(id) if !id.is_empty() => vec![id],
            _ => broker.all_root_ids()?,
        };
        let mut reports = Vec::new();
        for id in targets {
            reports.push(broker.scan_root(&id)?);
        }
        Ok::<_, BrokerError>(reports)
    })
    .await;
    match res {
        Ok(Ok(reports)) => Json(json!({ "ok": true, "reports": reports })).into_response(),
        Ok(Err(e)) => map_err(e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn post_root_online(
    State(state): State<Arc<AppState>>,
    AxumPath(root_id): AxumPath<String>,
    Json(body): Json<OnlineBody>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    match broker.set_root_online(&root_id, body.online) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn post_root_remove(
    State(state): State<Arc<AppState>>,
    AxumPath(root_id): AxumPath<String>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    match broker.remove_root(&root_id) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => map_err(e).into_response(),
    }
}

async fn post_root_enroll(
    State(state): State<Arc<AppState>>,
    Json(body): Json<EnrollRootBody>,
) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let broker = state.broker.lock().unwrap();
        let path = PathBuf::from(&body.mount_path);
        let probe = watch::OsVolumeProbe;
        let token = match watch::VolumeProbe::probe_volume(&probe, &path) {
            watch::VolumeState::Online { volume_token } => volume_token,
            watch::VolumeState::PermissionDenied(reason) => {
                return Err(BrokerError::Invalid(format!(
                    "Permission denied for folder: {reason}"
                )));
            }
            watch::VolumeState::Offline => {
                return Err(BrokerError::Invalid(
                    "Folder not found or not readable on this computer".into(),
                ));
            }
        };
        let case_sensitive = !cfg!(any(target_os = "windows", target_os = "macos"));
        broker.catalog().enroll_root(
            &body.id,
            &body.label,
            body.mount_path.as_bytes(),
            &token,
            case_sensitive,
        )?;
        let report = broker.scan_root(&body.id)?;
        Ok::<_, BrokerError>(report)
    })
    .await;
    match res {
        Ok(Ok(report)) => Json(json!({ "ok": true, "report": report })).into_response(),
        Ok(Err(e)) => map_err(e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn post_indexing_pause(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PauseBody>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    broker.set_paused(body.paused);
    Json(json!({ "ok": true, "paused": body.paused })).into_response()
}

pub fn build_router(cfg: &ServiceConfig) -> Result<Router, BrokerError> {
    let broker = match cfg.db_path {
        Some(ref p) => {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            Broker::open(p)?
        }
        None => Broker::open_in_memory()?,
    };

    if let Some(ref sample_dir) = cfg.prune_sample_dir {
        let sample_prefix = sample_dir.to_string_lossy().to_string();
        if let Ok(roots) = broker.catalog().list_roots() {
            for r in roots {
                let mp = String::from_utf8_lossy(&r.mount_path);
                if mp.starts_with(&sample_prefix) {
                    let _ = broker.remove_root(&r.id);
                }
            }
        }
        if sample_dir.exists() {
            let _ = std::fs::remove_dir_all(sample_dir);
        }
    }

    if let Some(ref dir) = cfg.demo_dir {
        let should_seed = if cfg.seed_demo_if_empty {
            broker.all_root_ids().map(|r| r.is_empty()).unwrap_or(true)
        } else {
            true
        };
        if should_seed {
            let studio = dir.join("studio_ssd");
            let archive = dir.join("archive_usb");
            seed_north_fixture(&broker, &studio, &archive)?;
        }
    }

    let state = Arc::new(AppState {
        broker: Mutex::new(broker),
    });

    let api = Router::new()
        .route("/api/v1/status", get(get_status))
        .route("/api/v1/local/suggestions", get(get_local_suggestions))
        .route("/api/v1/search", get(get_search))
        .route("/api/v1/item/{revision_id}", get(get_item))
        .route("/api/v1/links/{revision_id}", get(get_links))
        .route("/api/v1/links/decision", post(post_link_decision))
        .route("/api/v1/audio/similar/{revision_id}", get(get_audio_similar))
        .route("/api/v1/preview/audio/{revision_id}", get(get_preview_audio))
        .route("/api/v1/preview/file/{revision_id}", get(get_preview_file))
        .route("/api/v1/roots/scan", post(post_roots_scan))
        .route("/api/v1/roots/enroll", post(post_root_enroll))
        .route("/api/v1/roots/{root_id}/online", post(post_root_online))
        .route("/api/v1/roots/{root_id}/remove", post(post_root_remove))
        .route("/api/v1/indexing/pause", post(post_indexing_pause))
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );

    let app = if let Some(ref dir) = cfg.static_dir {
        let index = dir.join("index.html");
        api.fallback_service(ServeDir::new(dir).not_found_service(ServeFile::new(index)))
    } else {
        api
    };
    Ok(app)
}

pub async fn bind_listener(cfg: &ServiceConfig) -> std::io::Result<tokio::net::TcpListener> {
    let preferred = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    match tokio::net::TcpListener::bind(preferred).await {
        Ok(l) => Ok(l),
        Err(e) if cfg.fallback_ephemeral_port => {
            eprintln!("motifd port {} busy ({e}), binding ephemeral localhost port", cfg.port);
            tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await
        }
        Err(e) => Err(e),
    }
}

pub async fn serve_router(listener: tokio::net::TcpListener, app: Router) -> std::io::Result<()> {
    axum::serve(listener, app).await
}

pub async fn run_server(cfg: ServiceConfig) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let app = build_router(&cfg)?;
    let listener = bind_listener(&cfg).await?;
    let addr = listener.local_addr()?;
    eprintln!("motifd listening on http://{addr}");
    serve_router(listener, app).await?;
    Ok(())
}
