//! Instant LAN / Tailscale UI sync across Windows, macOS, and Linux.
//!
//! Adapted from Fridae's verified `ui_sync.rs`:
//! - The Motif host server serves its active UI manifest (`GET /api/v1/ui-sync/manifest`)
//!   and individual allowlisted files (`GET /api/v1/ui-sync/file?path=<rel>`).
//! - Desktop apps pull only changed files into `<data_dir>/ui-live`, verify every file's
//!   SHA-256 and exact byte size plus the combined manifest hash, and swap atomically.
//! - Upgrading the native desktop binary automatically invalidates `ui-live` via `kit_hash`.
//! - CSS-only changes report `css_only: true` so the UI hot-swaps stylesheets with zero reload.

use crate::config::{normalize_server_url, ConfigStore};
use crate::events::EventBus;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 512;

const TOP_FILES: &[&str] = &[
    "index.html",
    "motif-logo.svg",
    "favicon.ico",
    "favicon.svg",
    "logo.svg",
    "logo.png",
];
const REQUIRED_FILES: &[&str] = &["index.html", "assets/app.js", "assets/app.css"];

/// Strictly allowlisted UI relative paths: fixed top-level files plus `assets/<safe>` and
/// `assets/chunks/<safe>.js` and `fonts/<safe>`. Blocks traversal, backslashes, and dotfiles.
pub fn safe_ui_rel(rel: &str) -> bool {
    if rel.is_empty()
        || rel.len() > 160
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.starts_with('/')
    {
        return false;
    }
    if TOP_FILES.contains(&rel) {
        return true;
    }
    let valid_seg = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    let allowed_asset_ext = |s: &str| {
        let low = s.to_ascii_lowercase();
        [
            ".js", ".mjs", ".css", ".svg", ".png", ".jpg", ".jpeg", ".webp", ".woff", ".woff2",
            ".ttf", ".ico", ".wasm",
        ]
        .iter()
        .any(|ext| low.ends_with(ext))
    };
    if let Some(seg) = rel.strip_prefix("assets/chunks/") {
        return (seg.ends_with(".js") || seg.ends_with(".mjs")) && valid_seg(seg);
    }
    if let Some(seg) = rel.strip_prefix("assets/") {
        return !seg.contains('/') && valid_seg(seg) && allowed_asset_ext(seg);
    }
    if let Some(seg) = rel.strip_prefix("fonts/") {
        return !seg.contains('/') && valid_seg(seg);
    }
    false
}

fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn sha256_file(path: &Path) -> Option<(String, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    Some((hex::encode(h.finalize()), total))
}

fn mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_quick_sig(path: &Path) -> (u128, u64) {
    let Ok(m) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    let mt = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (mt, m.len())
}

fn hash_u64(acc: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *acc ^= b as u64;
        *acc = acc.wrapping_mul(0x100000001b3);
    }
}

/// Fast metadata-only fingerprint over all allowlisted UI files (zero file reads, zero SHA-256).
pub fn dir_quick_sig(dir: &Path) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for name in TOP_FILES {
        let (mt, len) = file_quick_sig(&dir.join(name));
        hash_u64(&mut h, name.as_bytes());
        hash_u64(&mut h, &mt.to_le_bytes());
        hash_u64(&mut h, &len.to_le_bytes());
    }
    for sub in ["assets", "assets/chunks", "fonts"] {
        let mut names: Vec<(String, u128, u64)> = Vec::new();
        if let Ok(entries) = fs::read_dir(dir.join(sub)) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    if let Some(name) = e.file_name().to_str() {
                        let (mt, len) = file_quick_sig(&p);
                        names.push((name.to_string(), mt, len));
                    }
                }
            }
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        hash_u64(&mut h, sub.as_bytes());
        hash_u64(&mut h, &(names.len() as u64).to_le_bytes());
        for (name, mt, len) in names {
            hash_u64(&mut h, name.as_bytes());
            hash_u64(&mut h, &mt.to_le_bytes());
            hash_u64(&mut h, &len.to_le_bytes());
        }
    }
    h
}

/// Compute a deterministic SHA-256 manifest for all allowlisted UI files in `dir`.
pub fn build_manifest(dir: &Path) -> Value {
    let mut files: BTreeMap<String, (String, u64)> = BTreeMap::new();
    let mut max_mtime = 0u64;

    let mut add = |rel: String, full: PathBuf| {
        if files.len() >= MAX_FILES || !safe_ui_rel(&rel) {
            return;
        }
        if let Some((sha, size)) = sha256_file(&full) {
            max_mtime = max_mtime.max(mtime_secs(&full));
            files.insert(rel, (sha, size));
        }
    };

    for name in TOP_FILES {
        let full = dir.join(name);
        if full.is_file() {
            add((*name).to_string(), full);
        }
    }
    for sub in ["assets", "assets/chunks", "fonts"] {
        let sub_dir = dir.join(sub);
        if let Ok(entries) = fs::read_dir(&sub_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    if let Some(name) = e.file_name().to_str() {
                        add(format!("{sub}/{name}"), p);
                    }
                }
            }
        }
    }

    let mut combined = Sha256::new();
    let mut files_json = Map::new();
    for (rel, (sha, size)) in &files {
        combined.update(rel.as_bytes());
        combined.update(b":");
        combined.update(sha.as_bytes());
        combined.update(b"\n");
        files_json.insert(rel.clone(), json!({ "sha256": sha, "size": size }));
    }
    let hash = hex::encode(combined.finalize());

    let disk_manifest = fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| v["hash"].as_str() == Some(hash.as_str()));

    let built_at = disk_manifest
        .as_ref()
        .and_then(|v| v["built_at"].as_u64())
        .unwrap_or(max_mtime);
    let version = disk_manifest
        .as_ref()
        .and_then(|v| v["version"].as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(APP_VERSION);

    json!({
        "ok": true,
        "version": version,
        "built_at": built_at,
        "hash": hash,
        "files": files_json,
    })
}

/// True iff two manifests differ ONLY in `assets/app.css`.
pub fn diff_is_css_only(prev: &Value, next: &Value) -> bool {
    let (Some(a), Some(b)) = (prev["files"].as_object(), next["files"].as_object()) else {
        return false;
    };
    if a.len() != b.len() {
        return false;
    }
    let mut css_changed = false;
    for (k, v) in b {
        let same = a.get(k).and_then(|x| x["sha256"].as_str()) == v["sha256"].as_str();
        if !same {
            if k == "assets/app.css" {
                css_changed = true;
            } else {
                return false;
            }
        }
    }
    css_changed
}

fn bundled_hash_and_time(bundled: &Path) -> (String, u64) {
    let m = build_manifest(bundled);
    (
        m["hash"].as_str().unwrap_or("").to_string(),
        m["built_at"].as_u64().unwrap_or(0),
    )
}

fn live_valid(live: &Path, bundled: Option<&Path>) -> Option<Value> {
    if !REQUIRED_FILES.iter().all(|f| live.join(f).is_file()) {
        return None;
    }
    let synced: Value =
        serde_json::from_str(&fs::read_to_string(live.join("synced.json")).ok()?).ok()?;
    if let Some(b) = bundled {
        let (kit_hash, _) = bundled_hash_and_time(b);
        if kit_hash.is_empty() || synced["kit_hash"].as_str() != Some(kit_hash.as_str()) {
            return None;
        }
    }
    Some(synced)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    UpToDate,
    SkippedOlder,
    Synced {
        hash: String,
        downloaded: usize,
        reused: usize,
        css_only: bool,
    },
}

/// Core verified UI sync: validates `remote` manifest, reuses unchanged files from `live`/`bundled`,
/// downloads only changed files via `fetch_file`, checks every SHA-256 & size, and swaps atomically.
pub fn apply_manifest<F>(
    live: &Path,
    bundled: Option<&Path>,
    source_name: &str,
    remote: &Value,
    mut fetch_file: F,
) -> Result<SyncOutcome, String>
where
    F: FnMut(&str) -> Result<Vec<u8>, String>,
{
    if remote["ok"].as_bool() != Some(true) {
        return Err("Remote UI manifest was not ok.".into());
    }
    let remote_hash = remote["hash"].as_str().unwrap_or("").trim();
    if remote_hash.len() != 64 || !remote_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Remote UI manifest hash is invalid.".into());
    }
    let remote_built = remote["built_at"].as_u64().unwrap_or(0);
    let Some(files_map) = remote["files"].as_object() else {
        return Err("Remote UI manifest has no files.".into());
    };
    if files_map.is_empty() || files_map.len() > MAX_FILES {
        return Err("Remote UI manifest file count out of bounds.".into());
    }
    for req in REQUIRED_FILES {
        if !files_map.contains_key(*req) {
            return Err(format!("Remote UI manifest is missing {req}."));
        }
    }

    let (kit_hash, kit_built) = bundled
        .map(bundled_hash_and_time)
        .unwrap_or_else(|| (String::new(), 0));
    let current_live = live_valid(live, bundled);
    let active_hash = current_live
        .as_ref()
        .and_then(|v| v["hash"].as_str())
        .unwrap_or(kit_hash.as_str());
    let active_built = current_live
        .as_ref()
        .and_then(|v| v["built_at"].as_u64())
        .unwrap_or(kit_built);

    if remote_hash.eq_ignore_ascii_case(active_hash) {
        return Ok(SyncOutcome::UpToDate);
    }
    if remote_built > 0 && active_built > 0 && remote_built < active_built {
        return Ok(SyncOutcome::SkippedOlder);
    }

    let mut entries: Vec<(String, String, u64)> = Vec::with_capacity(files_map.len());
    let mut total_bytes = 0u64;
    for (rel, info) in files_map {
        if !safe_ui_rel(rel) {
            return Err(format!("Disallowed UI path: {rel}"));
        }
        let sha = info["sha256"].as_str().unwrap_or("");
        let size = info["size"].as_u64().unwrap_or(0);
        if sha.len() != 64
            || !sha.bytes().all(|b| b.is_ascii_hexdigit())
            || (size == 0 && REQUIRED_FILES.contains(&rel.as_str()))
            || size > MAX_FILE_BYTES
        {
            return Err(format!("Invalid checksum or size for {rel}."));
        }
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_TOTAL_BYTES {
            return Err("Remote UI bundle exceeds size limit.".into());
        }
        entries.push((rel.clone(), sha.to_string(), size));
    }

    let parent = live.parent().ok_or("Invalid ui-live path.")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = parent.join("ui-live.staging");
    let prev = parent.join("ui-live.prev");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    let mut downloaded = 0usize;
    let mut reused = 0usize;
    let mut downloaded_rels: Vec<String> = Vec::new();

    let copy_local = |rel: &str, want_sha: &str, want_size: u64, dst: &Path| -> bool {
        let mut bases: Vec<&Path> = vec![live];
        if let Some(b) = bundled {
            bases.push(b);
        }
        for base in bases {
            let src = base.join(rel);
            if let Some((got_sha, got_size)) = sha256_file(&src) {
                if got_size == want_size && got_sha.eq_ignore_ascii_case(want_sha) {
                    if let Some(p) = dst.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    if fs::copy(&src, dst).is_ok() {
                        return true;
                    }
                }
            }
        }
        false
    };

    let build_res: Result<(), String> = (|| {
        for (rel, want_sha, want_size) in &entries {
            let dst = staging.join(rel);
            if copy_local(rel, want_sha, *want_size, &dst) {
                reused += 1;
                continue;
            }
            let raw = fetch_file(rel)?;
            if raw.len() as u64 != *want_size {
                return Err(format!("Size mismatch for {rel}."));
            }
            let got_sha = sha256_bytes(&raw);
            if !got_sha.eq_ignore_ascii_case(want_sha) {
                return Err(format!("Checksum mismatch for {rel}."));
            }
            if let Some(p) = dst.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            fs::write(&dst, &raw).map_err(|e| e.to_string())?;
            downloaded += 1;
            downloaded_rels.push(rel.clone());
        }
        let built = build_manifest(&staging);
        if built["hash"].as_str().unwrap_or("") != remote_hash {
            return Err("Staged UI bundle hash mismatch.".into());
        }
        let synced_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let manifest_out = json!({
            "version": remote["version"].as_str().unwrap_or(APP_VERSION),
            "built_at": remote_built,
            "hash": remote_hash,
            "files": remote["files"],
        });
        fs::write(staging.join("manifest.json"), manifest_out.to_string())
            .map_err(|e| e.to_string())?;
        let synced_meta = json!({
            "kit_hash": kit_hash,
            "hash": remote_hash,
            "built_at": remote_built,
            "source": source_name,
            "synced_at": synced_at,
        });
        fs::write(staging.join("synced.json"), synced_meta.to_string())
            .map_err(|e| e.to_string())?;
        Ok(())
    })();

    if let Err(e) = build_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    let _ = fs::remove_dir_all(&prev);
    let had_live = live.exists();
    if had_live {
        if let Err(e) = fs::rename(live, &prev) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("Could not swap existing ui-live: {e}"));
        }
    }
    if let Err(e) = fs::rename(&staging, live) {
        if had_live {
            let _ = fs::rename(&prev, live);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("Could not activate staged ui-live: {e}"));
    }
    let _ = fs::remove_dir_all(&prev);

    let css_only =
        !downloaded_rels.is_empty() && downloaded_rels.iter().all(|r| r == "assets/app.css");
    Ok(SyncOutcome::Synced {
        hash: remote_hash.to_string(),
        downloaded,
        reused,
        css_only,
    })
}

pub struct UiSyncManager {
    data_dir: Option<PathBuf>,
    bundled_dir: Option<PathBuf>,
    is_sync_host: bool,
    config: Arc<ConfigStore>,
    events: EventBus,
    busy: AtomicBool,
    state: Mutex<Value>,
    manifest_cache: Mutex<Option<(PathBuf, u64, Value)>>,
}

impl UiSyncManager {
    pub fn new(
        data_dir: Option<PathBuf>,
        bundled_dir: Option<PathBuf>,
        is_sync_host: bool,
        config: Arc<ConfigStore>,
        events: EventBus,
    ) -> Arc<Self> {
        let cfg = config.get();
        let synced = data_dir
            .as_deref()
            .filter(|_| cfg.ui_sync_enabled && !is_sync_host)
            .and_then(|d| live_valid(&d.join("ui-live"), bundled_dir.as_deref()));

        let initial = json!({
            "enabled": cfg.ui_sync_enabled,
            "is_host": is_sync_host,
            "active": synced.is_some(),
            "status": if is_sync_host { "hosting" } else if synced.is_some() { "synced" } else { "idle" },
            "hash": synced.as_ref().and_then(|v| v["hash"].as_str()).unwrap_or(""),
            "source": synced.as_ref().and_then(|v| v["source"].as_str()).unwrap_or(""),
            "server_url": cfg.sync_servers.first().cloned().unwrap_or_default(),
            "sync_servers": cfg.sync_servers,
            "synced_at": synced.as_ref().and_then(|v| v["synced_at"].as_u64()).unwrap_or(0),
            "built_at": synced.as_ref().and_then(|v| v["built_at"].as_u64()).unwrap_or(0),
            "downloaded": 0,
            "error": "",
        });

        Arc::new(Self {
            data_dir,
            bundled_dir,
            is_sync_host,
            config,
            events,
            busy: AtomicBool::new(false),
            state: Mutex::new(initial),
            manifest_cache: Mutex::new(None),
        })
    }

    pub fn live_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("ui-live"))
    }

    pub fn state(&self) -> Value {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn with_state(&self, f: impl FnOnce(&mut Value)) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g);
    }

    pub fn set_enabled(&self, on: bool) {
        self.config.update(|c| c.ui_sync_enabled = on);
        self.with_state(|s| s["enabled"] = json!(on));
        if !on {
            self.clear_live();
        }
    }

    pub fn set_server_url(&self, raw_url: &str) {
        let norm = normalize_server_url(raw_url);
        let updated = self.config.update(|c| {
            if norm.is_empty() {
                c.sync_servers = crate::config::default_sync_servers();
            } else {
                c.sync_servers.retain(|u| u != &norm);
                c.sync_servers.insert(0, norm.clone());
            }
        });
        self.with_state(|s| {
            s["server_url"] = json!(updated.sync_servers.first().cloned().unwrap_or_default());
            s["sync_servers"] = json!(updated.sync_servers);
            s["error"] = json!("");
        });
    }

    pub fn clear_live(&self) {
        if let Some(live) = self.live_dir() {
            let _ = fs::remove_dir_all(&live);
            if let Some(parent) = live.parent() {
                let _ = fs::remove_dir_all(parent.join("ui-live.staging"));
                let _ = fs::remove_dir_all(parent.join("ui-live.prev"));
            }
        }
        if let Ok(mut c) = self.manifest_cache.lock() {
            *c = None;
        }
        self.with_state(|s| {
            s["active"] = json!(false);
            s["hash"] = json!("");
            s["source"] = json!("");
            s["synced_at"] = json!(0);
            s["status"] = json!(if self.is_sync_host { "hosting" } else { "idle" });
            s["error"] = json!("");
        });
    }

    pub fn active_dir(&self) -> Option<PathBuf> {
        let enabled = self.config.get().ui_sync_enabled;
        if !self.is_sync_host && enabled {
            if let Some(live) = self.live_dir() {
                if live_valid(&live, self.bundled_dir.as_deref()).is_some() {
                    return Some(live);
                }
            }
        }
        self.bundled_dir.clone()
    }

    pub fn resolve_file(&self, rel: &str) -> Option<PathBuf> {
        if !safe_ui_rel(rel) {
            return None;
        }
        let enabled = self.config.get().ui_sync_enabled;
        if !self.is_sync_host && enabled {
            if let Some(live) = self.live_dir() {
                if live_valid(&live, self.bundled_dir.as_deref()).is_some() {
                    let cand = live.join(rel);
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
        self.bundled_dir
            .as_ref()
            .map(|b| b.join(rel))
            .filter(|p| p.is_file())
    }

    pub fn manifest_api(&self) -> Value {
        let Some(dir) = self.active_dir() else {
            return json!({ "ok": false, "error": "No UI directory configured." });
        };
        let sig = dir_quick_sig(&dir);
        let mut cache = self.manifest_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ref cached_dir, cached_sig, ref val)) = *cache {
            if *cached_dir == dir && cached_sig == sig {
                return val.clone();
            }
        }
        let val = build_manifest(&dir);
        *cache = Some((dir, sig, val.clone()));
        val
    }

    /// Pull the latest UI bundle from the first reachable sync server.
    pub fn sync_now(&self) -> Value {
        if self.is_sync_host || !self.config.get().ui_sync_enabled {
            return self.state();
        }
        let Some(live) = self.live_dir() else {
            return self.state();
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return self.state();
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _reset = Reset(&self.busy);

        let servers = self.config.get().sync_servers;
        if servers.is_empty() {
            return self.state();
        }

        let client = match reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(15))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                self.with_state(|s| {
                    s["status"] = json!("error");
                    s["error"] = json!(e.to_string());
                });
                return self.state();
            }
        };

        let mut errs: Vec<String> = Vec::new();
        for server in &servers {
            let base = server.trim_end_matches('/');
            let manifest_url = format!("{base}/api/v1/ui-sync/manifest");
            let resp = match client.get(&manifest_url).send() {
                Ok(r) if r.status().is_success() => r,
                Ok(r) => {
                    errs.push(format!("{base} HTTP {}", r.status().as_u16()));
                    continue;
                }
                Err(e) => {
                    let detail = std::error::Error::source(&e)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| e.to_string());
                    errs.push(format!("{base}: {detail}"));
                    continue;
                }
            };
            let manifest: Value = match resp.json() {
                Ok(v) => v,
                Err(e) => {
                    errs.push(format!("{base}: invalid manifest ({e})"));
                    continue;
                }
            };
            if manifest["ok"].as_bool() != Some(true) {
                errs.push(
                    manifest["error"]
                        .as_str()
                        .unwrap_or("Manifest not ready")
                        .to_string(),
                );
                continue;
            }

            let source_label = base
                .strip_prefix("http://")
                .or_else(|| base.strip_prefix("https://"))
                .unwrap_or(base)
                .to_string();

            let outcome = apply_manifest(
                &live,
                self.bundled_dir.as_deref(),
                &source_label,
                &manifest,
                |rel| {
                    let file_url = format!("{base}/api/v1/ui-sync/file?path={rel}");
                    let r = client
                        .get(&file_url)
                        .send()
                        .map_err(|e| format!("Could not fetch {rel}: {e}"))?;
                    if !r.status().is_success() {
                        return Err(format!(
                            "Could not fetch {rel} (HTTP {}).",
                            r.status().as_u16()
                        ));
                    }
                    r.bytes()
                        .map(|b| b.to_vec())
                        .map_err(|e| format!("Failed reading {rel}: {e}"))
                },
            );

            let now_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            match outcome {
                Ok(SyncOutcome::Synced {
                    hash,
                    downloaded,
                    css_only,
                    ..
                }) => {
                    if let Ok(mut c) = self.manifest_cache.lock() {
                        *c = None;
                    }
                    self.with_state(|s| {
                        s["active"] = json!(true);
                        s["status"] = json!("synced");
                        s["hash"] = json!(&hash);
                        s["source"] = json!(&source_label);
                        s["synced_at"] = json!(now_s);
                        s["built_at"] = json!(manifest["built_at"].as_u64().unwrap_or(0));
                        s["downloaded"] = json!(downloaded);
                        s["error"] = json!("");
                    });
                    self.events.emit(
                        "ui_updated",
                        json!({
                            "hash": hash,
                            "source": source_label,
                            "css_only": css_only,
                        }),
                    );
                    return self.state();
                }
                Ok(SyncOutcome::UpToDate | SyncOutcome::SkippedOlder) => {
                    let active = live_valid(&live, self.bundled_dir.as_deref()).is_some();
                    self.with_state(|s| {
                        s["active"] = json!(active);
                        s["status"] = json!(if active { "synced" } else { "current" });
                        s["source"] = json!(&source_label);
                        s["error"] = json!("");
                    });
                    return self.state();
                }
                Err(e) => {
                    errs.push(e);
                    continue;
                }
            }
        }

        if !errs.is_empty() {
            let summary = errs.first().cloned().unwrap_or_default();
            let active = live_valid(&live, self.bundled_dir.as_deref()).is_some();
            self.with_state(|s| {
                s["active"] = json!(active);
                s["status"] = json!("offline");
                s["error"] = json!(summary.chars().take(180).collect::<String>());
            });
        }
        self.state()
    }

    /// Spawn background UI sync watcher:
    /// - Host mode (`motifd` with `is_sync_host`): watches `bundled_dir` every 1.5s and broadcasts
    ///   `ui_updated` whenever Vite rebuilds `apps/desktop/dist`.
    /// - Desktop client mode: polls sync servers every 3s and pulls any newer UI bundle atomically.
    pub fn spawn_watcher(self: &Arc<Self>) {
        let mgr = Arc::clone(self);
        std::thread::spawn(move || {
            if mgr.is_sync_host {
                let Some(dir) = mgr.bundled_dir.clone() else {
                    return;
                };
                let mut prev_sig = dir_quick_sig(&dir);
                let mut prev = build_manifest(&dir);
                loop {
                    std::thread::sleep(Duration::from_millis(1500));
                    let sig = dir_quick_sig(&dir);
                    if sig == prev_sig {
                        continue;
                    }
                    prev_sig = sig;
                    let next = build_manifest(&dir);
                    let prev_h = prev["hash"].as_str().unwrap_or("");
                    let next_h = next["hash"].as_str().unwrap_or("");
                    if !next_h.is_empty() && next_h != prev_h {
                        let css_only = diff_is_css_only(&prev, &next);
                        if let Ok(mut c) = mgr.manifest_cache.lock() {
                            *c = None;
                        }
                        mgr.with_state(|s| {
                            s["hash"] = json!(next_h);
                            s["built_at"] = json!(next["built_at"].as_u64().unwrap_or(0));
                        });
                        mgr.events.emit(
                            "ui_updated",
                            json!({
                                "hash": next_h,
                                "source": "local",
                                "css_only": css_only,
                            }),
                        );
                        prev = next;
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(1500));
                loop {
                    if mgr.config.get().ui_sync_enabled {
                        let _ = mgr.sync_now();
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ui(dir: &Path, app_js: &[u8], app_css: &[u8], chunk: &[u8], built_at: u64) -> Value {
        fs::create_dir_all(dir.join("assets").join("chunks")).unwrap();
        fs::write(dir.join("index.html"), b"<!doctype html><html></html>").unwrap();
        fs::write(dir.join("assets").join("app.js"), app_js).unwrap();
        fs::write(dir.join("assets").join("app.css"), app_css).unwrap();
        fs::write(
            dir.join("assets").join("chunks").join("chunk-AAA.js"),
            chunk,
        )
        .unwrap();
        let mut m = build_manifest(dir);
        m["built_at"] = json!(built_at);
        fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
        m
    }

    #[test]
    fn safe_ui_rel_enforces_strict_allowlist() {
        assert!(safe_ui_rel("index.html"));
        assert!(safe_ui_rel("assets/app.js"));
        assert!(safe_ui_rel("assets/app.css"));
        assert!(safe_ui_rel("assets/chunks/chunk-ABC123.js"));
        assert!(safe_ui_rel("fonts/Inter-Regular.woff2"));
        assert!(!safe_ui_rel("../secrets.json"));
        assert!(!safe_ui_rel("assets/../app.js"));
        assert!(!safe_ui_rel("assets/chunks/evil.html"));
        assert!(!safe_ui_rel("/etc/passwd"));
        assert!(!safe_ui_rel("motif-config.json"));
    }

    #[test]
    fn sync_reuses_unchanged_files_verifies_sha256_and_invalidates_on_kit_upgrade() {
        let root = std::env::temp_dir().join(format!(
            "motif-ui-sync-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let bundled = root.join("bundled");
        let remote_dir = root.join("remote");
        let live = root.join("data").join("ui-live");

        make_ui(&bundled, b"console.log('v1');", b"body{color:#fff}", b"export const x=1;", 1000);
        let remote = make_ui(
            &remote_dir,
            b"console.log('v2-newer');",
            b"body{color:#fff}",
            b"export const x=1;",
            2000,
        );

        let mut fetched = Vec::new();
        let out = apply_manifest(&live, Some(&bundled), "sync-host", &remote, |rel| {
            fetched.push(rel.to_string());
            fs::read(remote_dir.join(rel)).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(
            out,
            SyncOutcome::Synced {
                hash: remote["hash"].as_str().unwrap().into(),
                downloaded: 1,
                reused: 3,
                css_only: false
            }
        );
        assert_eq!(fetched, vec!["assets/app.js"]);

        // CSS-only change reports css_only == true
        let css_remote = make_ui(
            &remote_dir,
            b"console.log('v2-newer');",
            b"body{color:#0f0}",
            b"export const x=1;",
            2500,
        );
        let out_css = apply_manifest(&live, Some(&bundled), "sync-host", &css_remote, |rel| {
            fs::read(remote_dir.join(rel)).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(
            out_css,
            SyncOutcome::Synced {
                hash: css_remote["hash"].as_str().unwrap().into(),
                downloaded: 1,
                reused: 3,
                css_only: true
            }
        );
        assert!(diff_is_css_only(&remote, &css_remote));

        // Up-to-date and older skip
        assert_eq!(
            apply_manifest(&live, Some(&bundled), "sync-host", &css_remote, |_| {
                panic!("should not fetch")
            })
            .unwrap(),
            SyncOutcome::UpToDate
        );
        assert_eq!(
            apply_manifest(&live, Some(&bundled), "sync-host", &remote, |_| {
                panic!("should not fetch")
            })
            .unwrap(),
            SyncOutcome::SkippedOlder
        );

        // Tampered file fails SHA-256 and leaves previous ui-live intact
        let bad_remote = make_ui(
            &remote_dir,
            b"console.log('v3');",
            b"body{color:#0f0}",
            b"export const x=1;",
            3000,
        );
        let err = apply_manifest(&live, Some(&bundled), "sync-host", &bad_remote, |_| {
            Ok(b"CORRUPTED".to_vec())
        })
        .unwrap_err();
        assert!(
            err.contains("Size mismatch") || err.contains("Checksum mismatch"),
            "{err}"
        );
        assert_eq!(
            fs::read(live.join("assets").join("app.js")).unwrap(),
            b"console.log('v2-newer');"
        );

        // Native binary upgrade invalidates ui-live
        make_ui(
            &bundled,
            b"console.log('native-v4');",
            b"body{color:#fff}",
            b"export const x=1;",
            4000,
        );
        assert!(live_valid(&live, Some(&bundled)).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
