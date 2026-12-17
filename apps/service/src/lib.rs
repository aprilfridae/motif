//! Motif local service library (`motif_service`): serves the scoped local
//! HTTP/REST API, HTTP Range WAV audition streaming, and optional static assets.
//! Used both by the standalone `motifd` CLI daemon and embedded in-process inside
//! the Tauri 2 desktop application for macOS, Windows, and Linux.

pub mod audio_stream;
pub mod config;
pub mod events;
pub mod live_watch;
pub mod ui_sync;
pub mod updater;

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use broker::{seed_north_fixture, Broker, BrokerError, LinkDecisionRequest, SearchParams};
use config::ConfigStore;
use events::EventBus;
use futures_util::stream::unfold;
use live_watch::LiveWatchManager;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use ui_sync::{UiSyncManager, APP_VERSION};
use updater::{ShutdownFn, UpdateManager};

pub struct ServiceConfig {
    pub bind_addr: [u8; 4],
    pub port: u16,
    pub db_path: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub demo_dir: Option<PathBuf>,
    pub static_dir: Option<PathBuf>,
    /// When true, only seeds `demo_dir` if the catalog has zero enrolled roots.
    pub seed_demo_if_empty: bool,
    /// When set, removes any legacy auto-seeded roots located under this directory.
    pub prune_sample_dir: Option<PathBuf>,
    /// When true, falls back to an OS-assigned localhost port if `port` is busy.
    pub fallback_ephemeral_port: bool,
    /// When true, this instance hosts UI sync bundles and release proxy endpoints for LAN/Tailscale peers.
    pub is_sync_host: bool,
    /// When true, spawns background UI sync and auto-update watcher threads.
    pub start_background_tasks: bool,
    /// Optional graceful shutdown hook invoked when applying a desktop auto-update.
    pub shutdown_hook: Option<ShutdownFn>,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            bind_addr: [127, 0, 0, 1],
            port: 47291,
            db_path: None,
            data_dir: None,
            demo_dir: None,
            static_dir: None,
            seed_demo_if_empty: false,
            prune_sample_dir: None,
            fallback_ephemeral_port: false,
            is_sync_host: false,
            start_background_tasks: true,
            shutdown_hook: None,
        }
    }
}

struct AppState {
    broker: Arc<Mutex<Broker>>,
    events: Arc<EventBus>,
    ui_sync: Arc<UiSyncManager>,
    updater: Arc<UpdateManager>,
    models: Arc<neural::ModelManager>,
    live_watch: Option<Arc<LiveWatchManager>>,
    transcode_cache: Arc<audio_stream::TranscodeCache>,
}

fn sync_live_watch_roots(state: &AppState) {
    let Some(ref lw) = state.live_watch else {
        return;
    };
    let roots = {
        let broker = state.broker.lock().unwrap();
        broker
            .catalog()
            .list_roots()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.online)
            .map(|r| {
                (
                    r.id,
                    PathBuf::from(String::from_utf8_lossy(&r.mount_path).into_owned()),
                )
            })
            .collect::<Vec<_>>()
    };
    lw.sync_roots(roots);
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
        Ok(res) => {
            let mut val = serde_json::to_value(&res).unwrap_or_else(|_| json!({}));
            if let Some(obj) = val.as_object_mut() {
                obj.insert("version".into(), json!(APP_VERSION));
                obj.insert("update".into(), state.updater.state());
                obj.insert("ui_sync".into(), state.ui_sync.state());
                obj.insert("models".into(), json!(state.models.statuses()));
            }
            Json(val).into_response()
        }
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

async fn get_preview_file(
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
        match broker.preview_file(&grant, &revision_id) {
            Ok(p) => p,
            Err(e) => return map_err(e).into_response(),
        }
    };
    let Some(mime) = audio_stream::preview_file_mime_for_path(&preview.file_path) else {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported preview").into_response();
    };
    if mime == "application/pdf" {
        let range_str = headers
            .get(header::RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        return audio_stream::stream_media_file(
            &preview.file_path,
            mime,
            range_str.as_deref(),
            true,
        )
        .await;
    }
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

async fn get_preview_video(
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
        match broker.preview_video(&grant, &revision_id) {
            Ok(p) => p,
            Err(e) => return map_err(e).into_response(),
        }
    };
    let Some(mime) = audio_stream::video_mime_for_path(&preview.file_path) else {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported video").into_response();
    };
    let range_str = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    audio_stream::stream_audio_file(&preview.file_path, mime, range_str.as_deref()).await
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

    let range_str = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // Non-browser-native audio (AIFF, CAF, etc.): decode via pure-Rust symphonia
    // and serve a cached 16-bit WAV. Concurrent Range/seek requests reuse the
    // single-flight cache entry instead of re-decoding. If transcoding fails we
    // reject with 415 rather than serving raw unplayable bytes.
    if !audio_stream::browser_native_audio(&preview.file_path) {
        let mtime_ns = std::fs::metadata(&preview.file_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let len = std::fs::metadata(&preview.file_path)
            .ok()
            .map(|m| m.len())
            .unwrap_or(preview.size_bytes);
        let mut hasher = Sha256::new();
        hasher.update(preview.file_path.to_string_lossy().as_bytes());
        hasher.update(b"|");
        hasher.update(revision_id.as_bytes());
        hasher.update(b"|");
        hasher.update(mtime_ns.to_le_bytes());
        hasher.update(b"|");
        hasher.update(len.to_le_bytes());
        let cache_key = hex::encode(hasher.finalize());

        let cache = Arc::clone(&state.transcode_cache);
        let path = preview.file_path.clone();
        let transcoded = cache
            .get_or_transcode(&cache_key, || async move {
                match tokio::task::spawn_blocking(move || {
                    let d = query::decode_audio_any(&path).map_err(|e| e.to_string())?;
                    Ok::<Vec<u8>, String>(query::encode_mono_to_wav_bytes(
                        &d.mono,
                        d.info.sample_rate,
                    ))
                })
                .await
                {
                    Ok(res) => res,
                    Err(e) => Err(e.to_string()),
                }
            })
            .await;
        return match transcoded {
            Ok(wav_bytes) => audio_stream::stream_audio_bytes(
                wav_bytes.as_slice(),
                "audio/wav",
                range_str.as_deref(),
            ),
            Err(_) => {
                (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported audio format").into_response()
            }
        };
    }

    let mime = audio_stream::audio_mime_for_path(&preview.file_path);
    audio_stream::stream_audio_file(&preview.file_path, mime, range_str.as_deref()).await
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
    let res = {
        let broker = state.broker.lock().unwrap();
        broker.set_root_online(&root_id, body.online)
    };
    match res {
        Ok(()) => {
            sync_live_watch_roots(&state);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => map_err(e).into_response(),
    }
}

async fn post_root_remove(
    State(state): State<Arc<AppState>>,
    AxumPath(root_id): AxumPath<String>,
) -> impl IntoResponse {
    let res = {
        let broker = state.broker.lock().unwrap();
        broker.remove_root(&root_id)
    };
    match res {
        Ok(()) => {
            sync_live_watch_roots(&state);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => map_err(e).into_response(),
    }
}

async fn post_root_enroll(
    State(state): State<Arc<AppState>>,
    Json(body): Json<EnrollRootBody>,
) -> Response {
    let state_for_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || {
        {
            let broker = state_for_bg.broker.lock().unwrap();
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
        }
        // Attach the live watcher BEFORE the initial scan so files created
        // during the crawl are buffered by FolderWatcher and replayed as
        // settled dirty events right after enrollment.
        sync_live_watch_roots(&state_for_bg);
        let broker = state_for_bg.broker.lock().unwrap();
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

#[derive(Debug, Deserialize)]
struct ModelInstallBody {
    #[serde(default)]
    model_id: String,
}

async fn get_models(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(json!({ "models": state.models.statuses() }))
}

async fn post_models_install(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ModelInstallBody>,
) -> impl IntoResponse {
    let target = if body.model_id.is_empty() {
        neural::CLAP_MODEL_ID.to_string()
    } else {
        body.model_id
    };
    if target != neural::CLAP_MODEL_ID && target != neural::GEMMA_MODEL_ID {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "unsupported model pack" })),
        )
            .into_response();
    }
    let models = Arc::clone(&state.models);
    let broker_arc = Arc::clone(&state.broker);
    let events = Arc::clone(&state.events);
    tokio::task::spawn_blocking(move || {
        let _ = models.install_model_blocking(&target);
        events.emit("model_status", json!({ "models": models.statuses() }));
        if let Ok(broker) = broker_arc.lock() {
            let embedded = if target == neural::GEMMA_MODEL_ID {
                broker.index_missing_gemma_multimodal().unwrap_or(0)
            } else {
                broker.index_missing_neural_audio().unwrap_or(0)
            };
            if embedded > 0 {
                events.emit("catalog_changed", json!({ "neural_embedded": embedded }));
            }
        }
    });
    Json(json!({ "ok": true, "models": state.models.statuses() })).into_response()
}

async fn post_models_reindex(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let broker_arc = Arc::clone(&state.broker);
    let events = Arc::clone(&state.events);
    tokio::task::spawn_blocking(move || {
        if let Ok(broker) = broker_arc.lock() {
            if let Ok(n) = broker.index_missing_all_neural() {
                if n > 0 {
                    events.emit("catalog_changed", json!({ "neural_embedded": n }));
                }
            }
        }
    });
    Json(json!({ "ok": true, "models": state.models.statuses() }))
}

async fn post_indexing_pause(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PauseBody>,
) -> impl IntoResponse {
    let broker = state.broker.lock().unwrap();
    broker.set_paused(body.paused);
    Json(json!({ "ok": true, "paused": body.paused })).into_response()
}

#[derive(Debug, Deserialize)]
struct UiSyncFileQuery {
    path: String,
}

#[derive(Debug, Deserialize)]
struct UiSyncActionBody {
    action: String,
    value: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct UpdateActionBody {
    action: String,
    value: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAssetQuery {
    id: Option<u64>,
    name: String,
    dev: Option<u8>,
}

fn static_mime_type(rel: &str) -> &'static str {
    let low = rel.to_ascii_lowercase();
    if low.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if low.ends_with(".js") || low.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if low.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if low.ends_with(".svg") {
        "image/svg+xml"
    } else if low.ends_with(".png") {
        "image/png"
    } else if low.ends_with(".jpg") || low.ends_with(".jpeg") {
        "image/jpeg"
    } else if low.ends_with(".webp") {
        "image/webp"
    } else if low.ends_with(".woff2") {
        "font/woff2"
    } else if low.ends_with(".woff") {
        "font/woff"
    } else if low.ends_with(".ttf") {
        "font/ttf"
    } else if low.ends_with(".ico") {
        "image/x-icon"
    } else if low.ends_with(".wasm") {
        "application/wasm"
    } else {
        "application/octet-stream"
    }
}

async fn get_events(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let rx = state.events.subscribe();
    let stream = unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    return Some((Ok::<SseEvent, Infallible>(SseEvent::default().data(msg)), rx));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn get_ui_sync_state(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.ui_sync.state())
}

async fn get_ui_sync_manifest(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    (headers, Json(state.ui_sync.manifest_api()))
}

async fn get_ui_sync_file(
    State(state): State<Arc<AppState>>,
    Query(q): Query<UiSyncFileQuery>,
) -> Response {
    let Some(path) = state.ui_sync.resolve_file(&q.path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return (StatusCode::NOT_FOUND, "unreadable").into_response();
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        static_mime_type(&q.path).parse().unwrap(),
    );
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    (StatusCode::OK, headers, bytes).into_response()
}

async fn post_ui_sync(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UiSyncActionBody>,
) -> impl IntoResponse {
    match body.action.as_str() {
        "sync" => {
            let mgr = Arc::clone(&state.ui_sync);
            tokio::task::spawn_blocking(move || {
                let _ = mgr.sync_now();
            });
        }
        "toggle" => {
            let on = body.value.as_ref().and_then(Value::as_bool).unwrap_or(true);
            state.ui_sync.set_enabled(on);
            if on {
                let mgr = Arc::clone(&state.ui_sync);
                tokio::task::spawn_blocking(move || {
                    let _ = mgr.sync_now();
                });
            }
        }
        "set_url" => {
            let url = body.value.as_ref().and_then(Value::as_str).unwrap_or("");
            state.ui_sync.set_server_url(url);
            let mgr = Arc::clone(&state.ui_sync);
            tokio::task::spawn_blocking(move || {
                let _ = mgr.sync_now();
            });
        }
        "clear" => {
            state.ui_sync.clear_live();
        }
        _ => {}
    }
    Json(json!({ "ok": true, "ui_sync": state.ui_sync.state() }))
}

async fn get_update_state(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.updater.state())
}

async fn post_update(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateActionBody>,
) -> Response {
    match body.action.as_str() {
        "check" => {
            let upd = Arc::clone(&state.updater);
            tokio::task::spawn_blocking(move || {
                let _ = upd.check_now(Some(true));
            });
        }
        "auto" => {
            let on = body.value.as_ref().and_then(Value::as_bool).unwrap_or(true);
            state.updater.set_auto(on);
        }
        "channel" => {
            let ch = body
                .value
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or("stable");
            state.updater.set_channel(ch);
            let upd = Arc::clone(&state.updater);
            tokio::task::spawn_blocking(move || {
                let _ = upd.check_now(None);
            });
        }
        "install" => {
            if let Err(err) = state.updater.apply_and_restart() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": err, "update": state.updater.state() })),
                )
                    .into_response();
            }
        }
        _ => {}
    }
    Json(json!({ "ok": true, "update": state.updater.state() })).into_response()
}

async fn get_releases_latest(State(state): State<Arc<AppState>>) -> Response {
    let upd = Arc::clone(&state.updater);
    match tokio::task::spawn_blocking(move || upd.host_release_manifest("stable")).await {
        Ok(val) => Json(val).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn get_releases_dev(State(state): State<Arc<AppState>>) -> Response {
    let upd = Arc::clone(&state.updater);
    match tokio::task::spawn_blocking(move || upd.host_release_manifest("dev")).await {
        Ok(val) => Json(val).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn get_releases_asset(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ReleaseAssetQuery>,
) -> Response {
    let upd = Arc::clone(&state.updater);
    let dev = q.dev.unwrap_or(0) != 0;
    let name = q.name.clone();
    let path_res =
        tokio::task::spawn_blocking(move || upd.host_release_asset(dev, q.id, &name)).await;
    let path = match path_res {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => return (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return (StatusCode::NOT_FOUND, "asset unreadable").into_response();
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        "application/octet-stream".parse().unwrap(),
    );
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    (StatusCode::OK, headers, bytes).into_response()
}

async fn serve_ui_fallback(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let rel = if raw.is_empty() { "index.html" } else { raw };
    let resolved = state
        .ui_sync
        .resolve_file(rel)
        .or_else(|| {
            if !rel.contains('.') {
                state.ui_sync.resolve_file("index.html")
            } else {
                None
            }
        });
    let Some(path) = resolved else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return (StatusCode::NOT_FOUND, "unreadable").into_response();
    };
    let effective_rel = if path.file_name().and_then(|n| n.to_str()) == Some("index.html") {
        "index.html"
    } else {
        rel
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        static_mime_type(effective_rel).parse().unwrap(),
    );
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    (StatusCode::OK, headers, bytes).into_response()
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

    let effective_data_dir = cfg
        .data_dir
        .clone()
        .or_else(|| cfg.db_path.as_ref().and_then(|p| p.parent().map(PathBuf::from)));
    let models_dir = std::env::var_os("MOTIF_MODELS_DIR")
        .map(PathBuf::from)
        .or_else(|| effective_data_dir.as_ref().map(|d| d.join("models")))
        .unwrap_or_else(|| std::env::temp_dir().join("motif-models"));
    let models = neural::ModelManager::new(models_dir);
    let mut broker = broker;
    broker.set_models(Arc::clone(&models));
    let config = Arc::new(ConfigStore::open(effective_data_dir.as_deref()));
    let events = Arc::new(EventBus::new());
    let ui_sync = UiSyncManager::new(
        effective_data_dir.clone(),
        cfg.static_dir.clone(),
        cfg.is_sync_host,
        Arc::clone(&config),
        (*events).clone(),
    );
    let updater = UpdateManager::new(
        effective_data_dir,
        cfg.is_sync_host,
        Arc::clone(&config),
        (*events).clone(),
    );
    if let Some(ref hook) = cfg.shutdown_hook {
        updater.set_shutdown_hook(Arc::clone(hook));
    }
    let broker_arc = Arc::new(Mutex::new(broker));
    let live_watch = if cfg.start_background_tasks {
        ui_sync.spawn_watcher();
        updater.spawn_background_checker();
        // When neural model weights are already on disk, backfill un-embedded items once loaded.
        let m_bg = Arc::clone(&models);
        let b_bg = Arc::clone(&broker_arc);
        let e_bg = Arc::clone(&events);
        std::thread::spawn(move || {
            let mut clap_done = false;
            let mut gemma_done = false;
            for _ in 0..120 {
                if !clap_done && m_bg.clap().is_some() {
                    clap_done = true;
                    e_bg.emit("model_status", json!({ "models": m_bg.statuses() }));
                    if let Ok(b) = b_bg.lock() {
                        if let Ok(n) = b.index_missing_neural_audio() {
                            if n > 0 {
                                e_bg.emit("catalog_changed", json!({ "neural_embedded": n }));
                            }
                        }
                    }
                }
                if !gemma_done && m_bg.gemma().is_some() {
                    gemma_done = true;
                    e_bg.emit("model_status", json!({ "models": m_bg.statuses() }));
                    if let Ok(b) = b_bg.lock() {
                        if let Ok(n) = b.index_missing_gemma_multimodal() {
                            if n > 0 {
                                e_bg.emit("catalog_changed", json!({ "neural_embedded": n }));
                            }
                        }
                    }
                }
                let statuses = m_bg.statuses();
                let any_loading = statuses.iter().any(|s| s.status == "loading");
                if (clap_done && gemma_done) || (!any_loading && (clap_done || gemma_done)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        let lw = LiveWatchManager::start(Arc::clone(&broker_arc), Arc::clone(&events));
        Some(lw)
    } else {
        None
    };

    let state = Arc::new(AppState {
        broker: broker_arc,
        events,
        ui_sync,
        updater,
        models,
        live_watch,
        transcode_cache: Arc::new(audio_stream::TranscodeCache::new(8)),
    });
    sync_live_watch_roots(&state);

    let api = Router::new()
        .route("/api/v1/status", get(get_status))
        .route("/api/v1/events", get(get_events))
        .route("/api/v1/models", get(get_models))
        .route("/api/v1/models/install", post(post_models_install))
        .route("/api/v1/models/reindex", post(post_models_reindex))
        .route("/api/v1/ui-sync", get(get_ui_sync_state).post(post_ui_sync))
        .route("/api/v1/ui-sync/manifest", get(get_ui_sync_manifest))
        .route("/api/v1/ui-sync/file", get(get_ui_sync_file))
        .route("/api/v1/update", get(get_update_state).post(post_update))
        .route("/api/v1/releases/latest", get(get_releases_latest))
        .route("/api/v1/releases/dev", get(get_releases_dev))
        .route("/api/v1/releases/asset", get(get_releases_asset))
        .route("/api/v1/local/suggestions", get(get_local_suggestions))
        .route("/api/v1/search", get(get_search))
        .route("/api/v1/item/{revision_id}", get(get_item))
        .route("/api/v1/links/{revision_id}", get(get_links))
        .route("/api/v1/links/decision", post(post_link_decision))
        .route("/api/v1/audio/similar/{revision_id}", get(get_audio_similar))
        .route("/api/v1/preview/audio/{revision_id}", get(get_preview_audio))
        .route("/api/v1/preview/video/{revision_id}", get(get_preview_video))
        .route("/api/v1/preview/file/{revision_id}", get(get_preview_file))
        .route("/api/v1/roots/scan", post(post_roots_scan))
        .route("/api/v1/roots/enroll", post(post_root_enroll))
        .route("/api/v1/roots/{root_id}/online", post(post_root_online))
        .route("/api/v1/roots/{root_id}/remove", post(post_root_remove))
        .route("/api/v1/indexing/pause", post(post_indexing_pause));

    let allow_lan_origins = cfg.bind_addr != [127, 0, 0, 1];
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin, _req| {
            let Ok(s) = origin.to_str() else {
                return false;
            };
            is_allowed_cors_origin(s, allow_lan_origins)
        }))
        .allow_methods(Any)
        .allow_headers(Any);

    let app = if cfg.static_dir.is_some() {
        api.fallback(get(serve_ui_fallback))
    } else {
        api
    }
    .with_state(state)
    .layer(cors);
    Ok(app)
}

fn is_allowed_cors_origin(origin: &str, allow_lan: bool) -> bool {
    if matches!(
        origin,
        "tauri://localhost" | "https://tauri.localhost" | "http://tauri.localhost"
    ) {
        return true;
    }
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let host = if let Some(bracketed) = rest.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        rest.split(':').next().unwrap_or("")
    };
    if matches!(host, "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    if allow_lan {
        if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
            let octets = ip.octets();
            let is_rfc1918 = octets[0] == 10
                || (octets[0] == 172 && (16..=31).contains(&octets[1]))
                || (octets[0] == 192 && octets[1] == 168);
            let is_cgnat_tailscale = octets[0] == 100 && (64..=127).contains(&octets[1]);
            return is_rfc1918 || is_cgnat_tailscale || ip.is_loopback();
        }
    }
    false
}

pub async fn bind_listener(cfg: &ServiceConfig) -> std::io::Result<tokio::net::TcpListener> {
    let preferred = SocketAddr::from((cfg.bind_addr, cfg.port));
    match tokio::net::TcpListener::bind(preferred).await {
        Ok(l) => Ok(l),
        Err(e) if cfg.fallback_ephemeral_port => {
            eprintln!(
                "motifd port {} busy ({e}), binding ephemeral localhost port",
                cfg.port
            );
            tokio::net::TcpListener::bind(SocketAddr::from((cfg.bind_addr, 0))).await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_mime_type_serves_mjs_workers_as_javascript() {
        assert_eq!(
            static_mime_type("assets/pdf.worker.min.mjs"),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            static_mime_type("assets/app.js"),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(static_mime_type("assets/app.css"), "text/css; charset=utf-8");
        assert_eq!(
            static_mime_type("assets/pdf.worker.min.mjs".to_ascii_uppercase().as_str()),
            "application/javascript; charset=utf-8"
        );
    }
}
