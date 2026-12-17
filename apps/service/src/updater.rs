//! Cross-platform auto-updater for Motif Desktop (macOS, Windows, Linux).
//!
//! Adapted from Fridae's `update.rs` + `splash.rs`:
//! - Checks both direct GitHub Releases (`aprilfridae/motif`) and the configured Sync Server
//!   release proxy (`/api/v1/releases/latest` & `/api/v1/releases/dev`), so auto-update works
//!   out-of-the-box even while `aprilfridae/motif` is a private repository.
//! - Verifies exact byte size and SHA-256 checksum on every downloaded artifact before staging.
//! - Self-installs on:
//!   - macOS `.app` bundle via `Motif_universal.app.tar.gz` (`--apply-update` atomic `ditto` swap)
//!   - Linux AppImage via atomic rename beside `$APPIMAGE` + relaunch after PID exit
//!   - Windows NSIS via `Motif_*_x64-setup.exe /S` + relaunch after PID exit
//!   - Linux `.deb`/`.rpm` / macOS `.dmg` fallback: opens the release page.

use crate::config::ConfigStore;
use crate::events::EventBus;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const UPDATE_REPO: &str = "aprilfridae/motif";
const MOST_DOWNLOAD: u64 = 2 << 30; // 2 GiB safety cap
const TAR_PATHS: &[&str] = &["/usr/bin/tar", "/bin/tar"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    Windows,
    Mac,
    LinuxAppImage,
    LinuxOther,
}

#[derive(Clone, Debug)]
struct Release {
    version: String,
    url: String,
    name: String,
    size: u64,
    sha256: String,
    notes: String,
    page: String,
    is_dev: bool,
    source: String,
}

enum Found {
    Nothing,
    Release(Release),
    NotForThisSystem { version: String, page: String },
}

pub fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

pub fn mac_app_bundle() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?;
    if macos.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let app = contents.parent()?;
    app.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        .then(|| app.to_path_buf())
}

pub fn this_build() -> Build {
    if cfg!(windows) {
        Build::Windows
    } else if cfg!(target_os = "macos") {
        Build::Mac
    } else if appimage_path().is_some() {
        Build::LinuxAppImage
    } else {
        Build::LinuxOther
    }
}

pub fn is_packaged_desktop() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    if cfg!(target_os = "macos") {
        return mac_app_bundle().is_some();
    }
    if cfg!(target_os = "linux") {
        return appimage_path().is_some();
    }
    cfg!(windows)
}

pub fn parse_semver(v: &str) -> Vec<u64> {
    let mut out: Vec<u64> = v
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|p| {
            p.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or(0)
        })
        .collect();
    while out.len() < 3 {
        out.push(0);
    }
    out
}

pub fn newer(a: &str, b: &str) -> bool {
    parse_semver(a) > parse_semver(b)
}

pub fn has_checksum(sha: &str, size: u64) -> bool {
    sha.len() == 64
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
        && size > 0
        && size <= MOST_DOWNLOAD
}

pub fn download_ok(want_sha: &str, want_size: u64, got_sha: &str, got_size: u64) -> Result<(), &'static str> {
    if !has_checksum(want_sha, want_size) {
        return Err("This release has no checksum to verify against, so it was not installed.");
    }
    if got_size != want_size || !got_sha.eq_ignore_ascii_case(want_sha) {
        return Err("The download did not match its SHA-256 checksum, so it was discarded.");
    }
    Ok(())
}

pub fn safe_release_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 160
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && [
            ".tar.gz",
            ".tgz",
            ".dmg",
            ".appimage",
            ".deb",
            ".rpm",
            ".exe",
            ".msi",
            ".zip",
        ]
        .iter()
        .any(|ext| low.ends_with(ext))
}

fn arch_names(arch: &str) -> &'static [&'static str] {
    match arch {
        "x86_64" => &["x86_64", "amd64", "x64"],
        "aarch64" => &["aarch64", "arm64"],
        _ => &[],
    }
}

/// Choose the exact Motif release asset for `(build, arch)`.
pub fn pick_asset<'a>(assets: &'a [Value], build: Build, arch: &str) -> Option<&'a Value> {
    let name = |a: &Value| a["name"].as_str().unwrap_or("").to_ascii_lowercase();
    let all_arches = ["x86_64", "amd64", "x64", "aarch64", "arm64"];
    let fits_arch = |n: &str| {
        n.contains("universal")
            || arch_names(arch).iter().any(|a| n.contains(a))
            || !all_arches.iter().any(|a| n.contains(a))
    };
    match build {
        Build::Mac => assets
            .iter()
            .find(|a| {
                let n = name(a);
                (n.ends_with(".app.tar.gz") || (n.ends_with(".tar.gz") && (n.contains("mac") || n.contains("universal"))))
                    && fits_arch(&n)
            })
            .or_else(|| assets.iter().find(|a| name(a).ends_with(".dmg") && fits_arch(&name(a)))),
        Build::Windows => assets
            .iter()
            .find(|a| {
                let n = name(a);
                n.ends_with("-setup.exe") && fits_arch(&n)
            })
            .or_else(|| assets.iter().find(|a| name(a).ends_with(".exe") && fits_arch(&name(a))))
            .or_else(|| assets.iter().find(|a| name(a).ends_with(".msi") && fits_arch(&name(a)))),
        Build::LinuxAppImage => assets
            .iter()
            .find(|a| name(a).ends_with(".appimage") && fits_arch(&name(a))),
        Build::LinuxOther => assets
            .iter()
            .find(|a| name(a).ends_with(".deb") && fits_arch(&name(a)))
            .or_else(|| assets.iter().find(|a| name(a).ends_with(".appimage") && fits_arch(&name(a)))),
    }
}

fn can_self_install_asset(build: Build, asset_name: &str) -> bool {
    let low = asset_name.to_ascii_lowercase();
    match build {
        Build::Mac => low.ends_with(".tar.gz") || low.ends_with(".tgz"),
        Build::Windows => low.ends_with(".exe"),
        Build::LinuxAppImage => low.ends_with(".appimage"),
        Build::LinuxOther => false,
    }
}

fn appimage_beside(running: &Path) -> PathBuf {
    let name = running
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Motif.AppImage".into());
    running.with_file_name(format!(".{name}.new"))
}

fn find_mac_app_exe(folder: &Path) -> Option<PathBuf> {
    let candidates = [
        folder.join("Motif.app").join("Contents").join("MacOS"),
        folder.join("Contents").join("MacOS"),
    ];
    for dir in candidates {
        if let Ok(entries) = fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn file_stamp(meta: &fs::Metadata) -> String {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}:{mtime}", meta.len())
}

fn sha256_file_uncached(p: &Path) -> Option<String> {
    let mut f = fs::File::open(p).ok()?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex::encode(h.finalize()))
}

pub type ShutdownFn = Arc<dyn Fn() + Send + Sync>;

pub struct UpdateManager {
    data_dir: Option<PathBuf>,
    is_sync_host: bool,
    config: Arc<ConfigStore>,
    events: EventBus,
    shutdown: Mutex<Option<ShutdownFn>>,
    busy: AtomicBool,
    state: Mutex<Value>,
    host_cache: Mutex<Option<(Instant, String, Value)>>,
    host_digests: Mutex<HashMap<PathBuf, (String, String)>>,
}

impl UpdateManager {
    pub fn new(
        data_dir: Option<PathBuf>,
        is_sync_host: bool,
        config: Arc<ConfigStore>,
        events: EventBus,
    ) -> Arc<Self> {
        let cfg = config.get();
        let initial = json!({
            "current": APP_VERSION,
            "latest": Value::Null,
            "status": "idle",
            "progress": 0.0,
            "notes": "",
            "error": "",
            "auto": cfg.auto_update,
            "channel": cfg.update_channel,
            "can_install": is_packaged_desktop() && this_build() != Build::LinuxOther,
            "page": format!("https://github.com/{UPDATE_REPO}/releases"),
            "source": "",
        });
        Arc::new(Self {
            data_dir,
            is_sync_host,
            config,
            events,
            shutdown: Mutex::new(None),
            busy: AtomicBool::new(false),
            state: Mutex::new(initial),
            host_cache: Mutex::new(None),
            host_digests: Mutex::new(HashMap::new()),
        })
    }

    pub fn set_shutdown_hook(&self, hook: ShutdownFn) {
        if let Ok(mut g) = self.shutdown.lock() {
            *g = Some(hook);
        }
    }

    fn stage_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("motif"))
            .join("update")
    }

    fn release_cache_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("motif"))
            .join("release-cache")
    }

    fn dev_releases_dir(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("motif"))
            .join("dev-releases")
    }

    fn installed_marker(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("motif"))
            .join("update-installed.json")
    }

    fn installed_dev_sha(&self) -> String {
        fs::read_to_string(self.installed_marker())
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["sha256"].as_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn state(&self) -> Value {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_field(&self, key: &str, val: Value) {
        let snapshot = {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g[key] = val;
            g.clone()
        };
        self.events.emit("update_status", json!({ "update": snapshot }));
    }

    pub fn set_auto(&self, on: bool) {
        self.config.update(|c| c.auto_update = on);
        self.set_field("auto", json!(on));
    }

    pub fn set_channel(&self, ch: &str) {
        let norm = if ch.eq_ignore_ascii_case("dev") {
            "dev"
        } else {
            "stable"
        };
        let prev = self.config.get().update_channel;
        self.config.update(|c| c.update_channel = norm.to_string());
        self.set_field("channel", json!(norm));
        if prev != norm {
            self.clear_stage();
            self.set_field("status", json!("idle"));
            self.set_field("latest", Value::Null);
            self.set_field("error", json!(""));
        }
    }

    pub fn clear_stage(&self) {
        let stage = self.stage_dir();
        if let Some(new_ai) = fs::read_to_string(stage.join("ready.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["appimage"].as_str().map(PathBuf::from))
        {
            if appimage_path().is_some_and(|a| new_ai == appimage_beside(&a)) {
                let _ = fs::remove_file(new_ai);
            }
        }
        let _ = fs::remove_dir_all(&stage);
    }

    fn ready_info(&self) -> Option<Value> {
        let stage = self.stage_dir();
        let info: Value =
            serde_json::from_str(&fs::read_to_string(stage.join("ready.json")).ok()?).ok()?;
        if let Some(app_exe) = info["mac_exe"].as_str() {
            let p = Path::new(app_exe);
            let files = stage.join("files").canonicalize().ok()?;
            let real = p.canonicalize().ok()?;
            if real.starts_with(&files) && real.is_file() {
                return Some(info);
            }
            return None;
        }
        if let Some(setup) = info["win_setup"].as_str() {
            let p = Path::new(setup);
            let stage_real = stage.canonicalize().ok()?;
            let real = p.canonicalize().ok()?;
            if real.starts_with(&stage_real) && real.is_file() {
                return Some(info);
            }
            return None;
        }
        if let Some(ai) = info["appimage"].as_str() {
            let running = appimage_path()?;
            if Path::new(ai) == appimage_beside(&running) && Path::new(ai).is_file() {
                return Some(info);
            }
            return None;
        }
        None
    }

    fn cached_digest(&self, p: &Path, meta: &fs::Metadata) -> Option<String> {
        let stamp = file_stamp(meta);
        if let Some((s, hex)) = self
            .host_digests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(p)
        {
            if *s == stamp {
                return Some(hex.clone());
            }
        }
        let hex = sha256_file_uncached(p)?;
        self.host_digests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(p.to_path_buf(), (stamp, hex.clone()));
        Some(hex)
    }

    // ------------------------------------------------------------------ Host release proxy (dockert1)

    /// `GET /api/v1/releases/latest` or `dev` on the sync host:
    /// proxies authenticated GitHub releases (so private repos auto-update over LAN/Tailscale!)
    /// and optionally serves files dropped in `<data_dir>/dev-releases/`.
    pub fn host_release_manifest(&self, channel: &str) -> Value {
        if channel == "dev" {
            let dir = self.dev_releases_dir();
            if let Ok(entries) = fs::read_dir(&dir) {
                let mut assets = Vec::new();
                for e in entries.flatten() {
                    let p = e.path();
                    let Some(name) = e.file_name().to_str().map(str::to_string) else {
                        continue;
                    };
                    if !safe_release_name(&name) {
                        continue;
                    }
                    let Ok(meta) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > MOST_DOWNLOAD {
                        continue;
                    }
                    if let Some(hex) = self.cached_digest(&p, &meta) {
                        assets.push(json!({
                            "id": 0,
                            "name": name,
                            "size": meta.len(),
                            "digest": format!("sha256:{hex}"),
                            "proxy_path": format!("/api/v1/releases/asset?dev=1&name={name}"),
                        }));
                    }
                }
                if !assets.is_empty() {
                    assets.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                    return json!({
                        "ok": true,
                        "tag_name": "dev",
                        "body": "Local dev build served over LAN.",
                        "html_url": format!("https://github.com/{UPDATE_REPO}/releases"),
                        "assets": assets,
                    });
                }
            }
        }

        // Check 60s cache
        if let Ok(g) = self.host_cache.lock() {
            if let Some((at, ref ch, ref val)) = *g {
                if ch == channel && at.elapsed() < Duration::from_secs(60) {
                    return val.clone();
                }
            }
        }

        let raw_rel = if channel == "dev" {
            self.fetch_github_json_via_gh_or_http(&format!("repos/{UPDATE_REPO}/releases/tags/dev"))
                .or_else(|| {
                    self.fetch_github_json_via_gh_or_http(&format!(
                        "repos/{UPDATE_REPO}/releases/latest"
                    ))
                })
        } else {
            self.fetch_github_json_via_gh_or_http(&format!("repos/{UPDATE_REPO}/releases/latest"))
        };
        let Some(rel) = raw_rel else {
            return json!({ "ok": false, "error": "Could not load release metadata from GitHub." });
        };

        let mut proxied_assets = Vec::new();
        for a in rel["assets"].as_array().into_iter().flatten() {
            let name = a["name"].as_str().unwrap_or("");
            let id = a["id"].as_u64().unwrap_or(0);
            if !safe_release_name(name) || id == 0 {
                continue;
            }
            let size = a["size"].as_u64().unwrap_or(0);
            let digest = a["digest"].as_str().unwrap_or("").to_string();
            proxied_assets.push(json!({
                "id": id,
                "name": name,
                "size": size,
                "digest": digest,
                "browser_download_url": a["browser_download_url"],
                "proxy_path": format!("/api/v1/releases/asset?id={id}&name={name}"),
            }));
        }

        let out = json!({
            "ok": true,
            "tag_name": rel["tag_name"],
            "body": rel["body"],
            "html_url": rel["html_url"],
            "assets": proxied_assets,
        });

        if let Ok(mut g) = self.host_cache.lock() {
            *g = Some((Instant::now(), channel.to_string(), out.clone()));
        }
        out
    }

    fn fetch_github_json_via_gh_or_http(&self, gh_api_path: &str) -> Option<Value> {
        // Prefer local authenticated `gh` CLI on the sync host (works for private repos!)
        if let Ok(output) = Command::new("gh")
            .args(["api", gh_api_path])
            .stdin(Stdio::null())
            .output()
        {
            if output.status.success() {
                if let Ok(v) = serde_json::from_slice::<Value>(&output.stdout) {
                    if v.get("tag_name").is_some() {
                        return Some(v);
                    }
                }
            }
        }
        // Fallback to direct HTTPS (works if repo is public or MOTIF_GITHUB_TOKEN is set)
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .ok()?;
        let mut req = client
            .get(format!("https://api.github.com/{gh_api_path}"))
            .header("User-Agent", "motif-updater")
            .header("Accept", "application/vnd.github+json");
        if let Ok(tok) = std::env::var("MOTIF_GITHUB_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN")) {
            if !tok.trim().is_empty() {
                req = req.bearer_auth(tok.trim());
            }
        }
        let resp = req.send().ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.json().ok()
    }

    /// Resolve/cache a release asset file on the sync host so desktop apps on LAN/Tailscale
    /// can download private-repo release installers at full LAN speed.
    pub fn host_release_asset(&self, dev: bool, id: Option<u64>, name: &str) -> Result<PathBuf, String> {
        if !safe_release_name(name) {
            return Err("Invalid release asset name.".into());
        }
        if dev {
            let p = self.dev_releases_dir().join(name);
            if p.is_file() {
                return Ok(p);
            }
            return Err("Dev release asset not found.".into());
        }
        let asset_id = id.ok_or("Missing asset id.")?;
        let cache_dir = self.release_cache_dir();
        fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
        let cached = cache_dir.join(format!("{asset_id}-{name}"));
        if cached.is_file() && fs::metadata(&cached).map(|m| m.len() > 0).unwrap_or(false) {
            return Ok(cached);
        }

        // Download once via authenticated `gh api` (Octet-Stream accept header fetches private assets!)
        let tmp = cache_dir.join(format!("{asset_id}-{name}.part"));
        let api_path = format!("repos/{UPDATE_REPO}/releases/assets/{asset_id}");
        let mut child = Command::new("gh")
            .args([
                "api",
                "-H",
                "Accept: application/octet-stream",
                &api_path,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not invoke gh to cache release asset: {e}"))?;

        let mut stdout = child.stdout.take().ok_or("No stdout from gh")?;
        let mut out_file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        std::io::copy(&mut stdout, &mut out_file).map_err(|e| e.to_string())?;
        drop(out_file);
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            let _ = fs::remove_file(&tmp);
            return Err("gh failed to download release asset.".into());
        }
        fs::rename(&tmp, &cached).map_err(|e| e.to_string())?;
        Ok(cached)
    }

    // ------------------------------------------------------------------ Client update check & download

    fn parse_release_value(
        rel: &Value,
        build: Build,
        arch: &str,
        proxy_base: Option<&str>,
        is_dev: bool,
        source_label: &str,
    ) -> Found {
        let Some(tag) = rel["tag_name"].as_str() else {
            return Found::Nothing;
        };
        let mut version = tag.trim_start_matches(['v', 'V']).to_string();
        let page = rel["html_url"]
            .as_str()
            .filter(|u| u.starts_with(&format!("https://github.com/{UPDATE_REPO}/")))
            .unwrap_or("")
            .to_string();
        let assets = rel["assets"].as_array().cloned().unwrap_or_default();
        let Some(asset) = pick_asset(&assets, build, arch) else {
            return Found::NotForThisSystem { version, page };
        };
        let name = asset["name"].as_str().unwrap_or("").to_string();
        if !safe_release_name(&name) {
            return Found::Nothing;
        }
        let url = if let Some(base) = proxy_base {
            let p = asset["proxy_path"].as_str().unwrap_or("");
            if p.starts_with("/api/v1/releases/asset?") {
                format!("{}{}", base.trim_end_matches('/'), p)
            } else {
                return Found::Nothing;
            }
        } else {
            let u = asset["browser_download_url"].as_str().unwrap_or("");
            if !u.starts_with(&format!("https://github.com/{UPDATE_REPO}/")) {
                return Found::Nothing;
            }
            u.to_string()
        };
        let sha256 = asset["digest"]
            .as_str()
            .unwrap_or("")
            .strip_prefix("sha256:")
            .unwrap_or("")
            .to_string();
        let size = asset["size"].as_u64().unwrap_or(0);
        if is_dev && sha256.len() >= 8 {
            version = format!("dev-{}", &sha256[..8]);
        }
        Found::Release(Release {
            version,
            url,
            name,
            size,
            sha256,
            notes: rel["body"]
                .as_str()
                .unwrap_or("")
                .trim()
                .chars()
                .take(1200)
                .collect(),
            page,
            is_dev,
            source: source_label.to_string(),
        })
    }

    fn check_sources(&self) -> Result<Found, String> {
        let cfg = self.config.get();
        let is_dev = cfg.update_channel == "dev";
        let build = this_build();
        let arch = std::env::consts::ARCH;

        let client = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;

        // 1. Try Sync Server release proxy first (works immediately even while repo is private!)
        if !self.is_sync_host {
            let path = if is_dev {
                "/api/v1/releases/dev"
            } else {
                "/api/v1/releases/latest"
            };
            for server in &cfg.sync_servers {
                let base = server.trim_end_matches('/');
                if let Ok(resp) = client.get(format!("{base}{path}")).send() {
                    if resp.status().is_success() {
                        if let Ok(rel) = resp.json::<Value>() {
                            if rel["ok"].as_bool() == Some(true) {
                                let label = base
                                    .strip_prefix("http://")
                                    .or_else(|| base.strip_prefix("https://"))
                                    .unwrap_or(base);
                                let found = Self::parse_release_value(
                                    &rel,
                                    build,
                                    arch,
                                    Some(base),
                                    is_dev,
                                    label,
                                );
                                if !matches!(found, Found::Nothing) {
                                    return Ok(found);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Try direct GitHub Releases API (public repo or MOTIF_GITHUB_TOKEN)
        let gh_url = if is_dev {
            format!("https://api.github.com/repos/{UPDATE_REPO}/releases/tags/dev")
        } else {
            format!("https://api.github.com/repos/{UPDATE_REPO}/releases/latest")
        };
        let mut req = client
            .get(&gh_url)
            .header("User-Agent", "motif-updater")
            .header("Accept", "application/vnd.github+json");
        if let Ok(tok) = std::env::var("MOTIF_GITHUB_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN")) {
            if !tok.trim().is_empty() {
                req = req.bearer_auth(tok.trim());
            }
        }
        let resp = req
            .send()
            .map_err(|e| format!("Could not reach update server or GitHub: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "GitHub answered HTTP {} (and sync server was unreachable).",
                resp.status().as_u16()
            ));
        }
        let rel: Value = resp.json().map_err(|e| e.to_string())?;
        Ok(Self::parse_release_value(
            &rel,
            build,
            arch,
            None,
            is_dev,
            "GitHub",
        ))
    }

    fn download_and_stage(&self, info: &Release) -> Result<(), String> {
        let fail = |msg: &str| {
            self.clear_stage();
            Err(msg.to_string())
        };
        self.clear_stage();
        let stage = self.stage_dir();
        fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        if !has_checksum(&info.sha256, info.size) {
            return fail("This release has no SHA-256 checksum, so it was not downloaded.");
        }

        let build = this_build();
        let low = info.name.to_ascii_lowercase();
        let dest_path = match build {
            Build::LinuxAppImage => {
                let Some(running) = appimage_path() else {
                    return fail("This copy was not launched from an AppImage.");
                };
                appimage_beside(&running)
            }
            Build::Mac if low.ends_with(".tar.gz") || low.ends_with(".tgz") => {
                stage.join("update.tar.gz")
            }
            Build::Windows if low.ends_with(".exe") => stage.join("Motif-setup.exe"),
            _ => return fail("This release asset cannot be self-installed on this platform."),
        };

        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(&info.url)
            .header("User-Agent", "motif-updater")
            .send()
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return fail(&format!(
                "Update download failed with HTTP {}.",
                resp.status().as_u16()
            ));
        }

        let mut out_file = fs::File::create(&dest_path).map_err(|e| e.to_string())?;
        let mut sha = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        let mut reader = resp.take(info.size.saturating_add(1));
        let mut last_emit = Instant::now();
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out_file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            sha.update(&buf[..n]);
            done += n as u64;
            if info.size > 0 && last_emit.elapsed() >= Duration::from_millis(120) {
                let p = ((done as f64 / info.size as f64) * 1000.0).round() / 1000.0;
                self.set_field("progress", json!(p.clamp(0.0, 1.0)));
                last_emit = Instant::now();
            }
        }
        drop(out_file);

        let got_sha = hex::encode(sha.finalize());
        if let Err(e) = download_ok(&info.sha256, info.size, &got_sha, done) {
            let _ = fs::remove_file(&dest_path);
            return fail(e);
        }
        self.set_field("progress", json!(1.0));

        let ch = if info.is_dev { "dev" } else { "stable" };
        match build {
            Build::LinuxAppImage => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&dest_path, fs::Permissions::from_mode(0o755))
                        .map_err(|e| e.to_string())?;
                }
                let ready = json!({
                    "version": info.version,
                    "sha256": info.sha256,
                    "channel": ch,
                    "appimage": dest_path.display().to_string(),
                });
                fs::write(stage.join("ready.json"), ready.to_string())
                    .map_err(|e| e.to_string())?;
            }
            Build::Windows => {
                let ready = json!({
                    "version": info.version,
                    "sha256": info.sha256,
                    "channel": ch,
                    "win_setup": dest_path.display().to_string(),
                });
                fs::write(stage.join("ready.json"), ready.to_string())
                    .map_err(|e| e.to_string())?;
            }
            Build::Mac => {
                let unpacked = stage.join("files");
                fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
                let Some(tar) = TAR_PATHS.iter().find(|p| Path::new(p).is_file()) else {
                    return fail("System tar was not found to unpack the macOS update.");
                };
                let status = Command::new(tar)
                    .arg("-xzf")
                    .arg(&dest_path)
                    .arg("-C")
                    .arg(&unpacked)
                    .arg("--no-same-owner")
                    .stdin(Stdio::null())
                    .status()
                    .map_err(|e| e.to_string())?;
                let _ = fs::remove_file(&dest_path);
                if !status.success() {
                    return fail("Could not unpack macOS update archive.");
                }
                let Some(mac_exe) = find_mac_app_exe(&unpacked) else {
                    return fail("Unpacked macOS update did not contain Motif.app.");
                };
                let ready = json!({
                    "version": info.version,
                    "sha256": info.sha256,
                    "channel": ch,
                    "mac_exe": mac_exe.display().to_string(),
                });
                fs::write(stage.join("ready.json"), ready.to_string())
                    .map_err(|e| e.to_string())?;
            }
            Build::LinuxOther => {
                return fail("Self-install is not supported for non-AppImage Linux packages.");
            }
        }
        Ok(())
    }

    /// Run a check (and download if `download_too` or `auto_update` is enabled).
    pub fn check_now(&self, download_too: Option<bool>) -> Value {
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

        self.set_field("status", json!("checking"));
        self.set_field("error", json!(""));

        let outcome: Result<&'static str, String> = (|| {
            let found = self.check_sources()?;
            let info = match found {
                Found::Release(r) => r,
                Found::NotForThisSystem { version, page } if newer(&version, APP_VERSION) => {
                    self.set_field("latest", json!(version));
                    if !page.is_empty() {
                        self.set_field("page", json!(page));
                    }
                    return Ok("unavailable");
                }
                _ => {
                    self.set_field("latest", json!(APP_VERSION));
                    return Ok("current");
                }
            };

            let is_newer = if info.is_dev {
                has_checksum(&info.sha256, info.size)
                    && !info.sha256.eq_ignore_ascii_case(&self.installed_dev_sha())
            } else {
                newer(&info.version, APP_VERSION)
            };
            if !is_newer {
                self.set_field("latest", json!(APP_VERSION));
                self.set_field("source", json!(info.source));
                return Ok("current");
            }

            let installable = is_packaged_desktop() && can_self_install_asset(this_build(), &info.name);
            self.set_field("can_install", json!(installable));
            self.set_field("latest", json!(info.version));
            self.set_field("notes", json!(info.notes));
            self.set_field("source", json!(info.source));
            if !info.page.is_empty() {
                self.set_field("page", json!(info.page));
            }

            if let Some(ready) = self.ready_info() {
                let same = if info.is_dev {
                    ready["sha256"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&info.sha256))
                } else {
                    ready["version"].as_str() == Some(info.version.as_str())
                };
                if same {
                    return Ok("ready");
                }
            }

            let should_download = download_too.unwrap_or_else(|| self.config.get().auto_update);
            if !installable || !should_download {
                return Ok("available");
            }

            self.set_field("status", json!("downloading"));
            self.set_field("progress", json!(0.0));
            self.download_and_stage(&info)?;
            Ok("ready")
        })();

        match outcome {
            Ok(st) => self.set_field("status", json!(st)),
            Err(e) => {
                self.set_field("status", json!("error"));
                self.set_field("error", json!(e.chars().take(200).collect::<String>()));
            }
        }
        self.state()
    }

    /// Apply a staged update and trigger clean shutdown so the replacement takes over and relaunches.
    pub fn apply_and_restart(&self) -> Result<(), String> {
        let Some(info) = self.ready_info() else {
            return Err("No downloaded update is ready to install.".into());
        };
        let version = info["version"].as_str().unwrap_or("update").to_string();
        let sha = info["sha256"].as_str().unwrap_or("").to_string();
        let marker = self.installed_marker();

        self.events
            .emit("update_restarting", json!({ "version": version }));

        if let Some(ai_new) = info["appimage"].as_str() {
            let Some(running) = appimage_path() else {
                return Err("Not running from an AppImage.".into());
            };
            let new_path = Path::new(ai_new);
            fs::rename(new_path, &running).map_err(|e| format!("Failed replacing AppImage: {e}"))?;
            if sha.len() == 64 {
                let _ = fs::write(&marker, json!({ "sha256": sha, "version": version }).to_string());
            }
            let _ = fs::remove_dir_all(self.stage_dir());
            let pid = std::process::id();
            let script = format!("while kill -0 {pid} 2>/dev/null; do sleep 0.2; done; exec \"$0\"");
            let _ = Command::new("/bin/sh")
                .args(["-c", &script, &running.display().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        } else if let Some(mac_exe) = info["mac_exe"].as_str() {
            let Some(target_app) = mac_app_bundle() else {
                return Err("Not running inside Motif.app bundle.".into());
            };
            let mut cmd = Command::new(mac_exe);
            cmd.arg("--apply-update")
                .arg(std::process::id().to_string())
                .arg(&target_app)
                .arg(&version)
                .arg("relaunch");
            if sha.len() == 64 {
                cmd.arg("--installed-marker").arg(&marker).arg(&sha);
            }
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Could not start macOS updater helper: {e}"))?;
        } else if let Some(win_setup) = info["win_setup"].as_str() {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let marker_body = json!({ "sha256": sha, "version": version }).to_string();
            let script = concat!(
                "Wait-Process -Id ([int]$env:MOTIF_OLD_PID) -ErrorAction SilentlyContinue; ",
                "Start-Sleep -Milliseconds 300; ",
                "$p = Start-Process -FilePath $env:MOTIF_SETUP_EXE -ArgumentList '/S' -Wait -PassThru; ",
                "if ($p.ExitCode -eq 0 -and $env:MOTIF_MARKER_PATH) { Set-Content -Path $env:MOTIF_MARKER_PATH -Value $env:MOTIF_MARKER_BODY -Encoding UTF8 }; ",
                "Start-Sleep -Milliseconds 400; ",
                "if (Test-Path $env:MOTIF_APP_EXE) { Start-Process -FilePath $env:MOTIF_APP_EXE }"
            );
            Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .env("MOTIF_OLD_PID", std::process::id().to_string())
                .env("MOTIF_SETUP_EXE", win_setup)
                .env("MOTIF_APP_EXE", exe.display().to_string())
                .env("MOTIF_MARKER_PATH", marker.display().to_string())
                .env("MOTIF_MARKER_BODY", marker_body)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Could not launch Windows silent installer: {e}"))?;
        } else {
            return Err("Staged update format is unknown.".into());
        }

        // Exit gracefully after a brief moment so the SSE toast reaches the WebView
        let hook = self.shutdown.lock().ok().and_then(|g| g.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            if let Some(f) = hook {
                f();
            } else {
                std::process::exit(0);
            }
        });
        Ok(())
    }

    pub fn spawn_background_checker(self: &Arc<Self>) {
        if self.is_sync_host {
            return;
        }
        let mgr = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            loop {
                let _ = mgr.check_now(None);
                let wait = if mgr.config.get().update_channel == "dev" {
                    Duration::from_secs(60)
                } else {
                    Duration::from_secs(30 * 60)
                };
                std::thread::sleep(wait);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets(names: &[&str]) -> Vec<Value> {
        names.iter().map(|n| json!({ "name": n })).collect()
    }

    #[test]
    fn pick_asset_matches_motif_release_names() {
        let all = assets(&[
            "Motif_0.1.2_universal.dmg",
            "Motif_universal.app.tar.gz",
            "Motif_0.1.2_x64-setup.exe",
            "Motif_0.1.2_x64_en-US.msi",
            "Motif_0.1.2_amd64.AppImage",
            "Motif_0.1.2_amd64.deb",
        ]);
        assert_eq!(
            pick_asset(&all, Build::Mac, "aarch64").unwrap()["name"],
            "Motif_universal.app.tar.gz"
        );
        assert_eq!(
            pick_asset(&all, Build::Mac, "x86_64").unwrap()["name"],
            "Motif_universal.app.tar.gz"
        );
        assert_eq!(
            pick_asset(&all, Build::Windows, "x86_64").unwrap()["name"],
            "Motif_0.1.2_x64-setup.exe"
        );
        assert_eq!(
            pick_asset(&all, Build::LinuxAppImage, "x86_64").unwrap()["name"],
            "Motif_0.1.2_amd64.AppImage"
        );
        assert_eq!(
            pick_asset(&all, Build::LinuxOther, "x86_64").unwrap()["name"],
            "Motif_0.1.2_amd64.deb"
        );
    }

    #[test]
    fn semver_comparison_and_checksum_validation() {
        assert!(newer("0.1.2", "0.1.1"));
        assert!(newer("v0.2.0", "0.1.9"));
        assert!(!newer("0.1.1", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.1"));

        let sha = "ab".repeat(32);
        assert_eq!(download_ok(&sha, 100, &sha.to_uppercase(), 100), Ok(()));
        assert!(download_ok(&sha, 100, &sha, 99).is_err());
        assert!(download_ok("", 100, &sha, 100).is_err());
        assert!(safe_release_name("Motif_universal.app.tar.gz"));
        assert!(!safe_release_name("../evil.exe"));
    }
}
