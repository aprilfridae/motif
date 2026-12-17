//! Persistent runtime settings for auto-update and live LAN/Tailscale UI sync.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Optional compile-time default sync server list (comma-separated URLs).
/// Left empty in public builds; private builds can set `MOTIF_DEFAULT_SYNC_SERVERS`
/// at build time or configure a sync host at runtime via Settings or `MOTIF_SYNC_SERVER`.
pub const DEFAULT_SYNC_SERVERS_ENV: Option<&str> = option_env!("MOTIF_DEFAULT_SYNC_SERVERS");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default = "default_channel")]
    pub update_channel: String,
    #[serde(default = "default_ui_sync_enabled")]
    pub ui_sync_enabled: bool,
    #[serde(default = "default_sync_servers")]
    pub sync_servers: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_ui_sync_enabled() -> bool {
    !default_sync_servers().is_empty()
}

fn default_channel() -> String {
    "stable".to_string()
}

pub fn default_sync_servers() -> Vec<String> {
    let mut list = Vec::new();
    if let Ok(env_url) = std::env::var("MOTIF_SYNC_SERVER") {
        for raw in env_url.split(',') {
            let norm = normalize_server_url(raw);
            if !norm.is_empty() && !list.contains(&norm) {
                list.push(norm);
            }
        }
    }
    if let Some(baked) = DEFAULT_SYNC_SERVERS_ENV {
        for raw in baked.split(',') {
            let norm = normalize_server_url(raw);
            if !norm.is_empty() && !list.contains(&norm) {
                list.push(norm);
            }
        }
    }
    list
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        let servers = default_sync_servers();
        Self {
            auto_update: true,
            update_channel: default_channel(),
            ui_sync_enabled: !servers.is_empty(),
            sync_servers: servers,
        }
    }
}

pub fn normalize_server_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    }
}

pub struct ConfigStore {
    path: Option<PathBuf>,
    inner: Mutex<RuntimeConfig>,
}

impl ConfigStore {
    pub fn open(data_dir: Option<&Path>) -> Self {
        let path = data_dir.map(|d| d.join("motif-config.json"));
        let mut cfg = path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<RuntimeConfig>(&raw).ok())
            .unwrap_or_default();
        if cfg.sync_servers.is_empty() {
            cfg.sync_servers = default_sync_servers();
        }
        Self {
            path,
            inner: Mutex::new(cfg),
        }
    }

    pub fn get(&self) -> RuntimeConfig {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut RuntimeConfig)) -> RuntimeConfig {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
        let snapshot = guard.clone();
        if let Some(ref p) = self.path {
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
                let tmp = p.with_extension("json.tmp");
                if fs::write(&tmp, json).is_ok() {
                    let _ = fs::rename(&tmp, p);
                }
            }
        }
        snapshot
    }
}
