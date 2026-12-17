//! Persistent runtime settings for auto-update and live LAN/Tailscale UI sync.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Default sync server endpoints pointing at the developer's Motif host (`dockert1` LAN + Tailscale).
pub const DEFAULT_SYNC_SERVERS: &[&str] = &[
    "http://10.0.1.8:47291",
    "http://100.92.6.31:47291",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default = "default_channel")]
    pub update_channel: String,
    #[serde(default = "default_true")]
    pub ui_sync_enabled: bool,
    #[serde(default = "default_sync_servers")]
    pub sync_servers: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_channel() -> String {
    "stable".to_string()
}

pub fn default_sync_servers() -> Vec<String> {
    if let Ok(env_url) = std::env::var("MOTIF_SYNC_SERVER") {
        let trimmed = normalize_server_url(&env_url);
        if !trimmed.is_empty() {
            let mut list = vec![trimmed];
            for s in DEFAULT_SYNC_SERVERS {
                let norm = (*s).to_string();
                if !list.contains(&norm) {
                    list.push(norm);
                }
            }
            return list;
        }
    }
    DEFAULT_SYNC_SERVERS.iter().map(|s| (*s).to_string()).collect()
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            auto_update: true,
            update_channel: default_channel(),
            ui_sync_enabled: true,
            sync_servers: default_sync_servers(),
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
