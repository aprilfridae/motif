//! Live background folder watching: keeps `watch::FolderWatcher` instances
//! alive for every enrolled root, re-runs `Broker::scan_root` when a root has
//! settled on-disk changes (unless indexing is paused), and broadcasts a
//! `catalog_changed` SSE event so connected UIs refresh without a manual scan.

use broker::Broker;
use crate::events::EventBus;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use watch::FolderWatcher;

/// Background live-watch coordinator. Cheap to clone semantics are provided by
/// the internal `Arc`s; the manager itself is shared as `Arc<Self>`.
pub struct LiveWatchManager {
    roots: Arc<Mutex<Vec<(String, PathBuf)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LiveWatchManager {
    /// Spawn the `motif-live-watch` background thread. The returned manager is
    /// detached: the thread only holds the shared `roots`/`stop`/`broker`/`events`
    /// handles, never the manager itself, so it exits when `stop` is set or the
    /// last manager reference drops.
    pub fn start(broker: Arc<Mutex<Broker>>, events: Arc<EventBus>) -> Arc<Self> {
        let roots = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_roots = Arc::clone(&roots);
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("motif-live-watch".into())
            .spawn(move || watch_loop(thread_roots, thread_stop, broker, events))
            .expect("spawn motif-live-watch thread");
        Arc::new(Self {
            roots,
            stop,
            handle: Some(handle),
        })
    }

    /// Replace the set of watched roots with `roots` (`(root_id, mount_path)`).
    /// The background thread attaches watchers for new roots and drops watchers
    /// for removed roots on its next cycle.
    pub fn sync_roots(&self, roots: Vec<(String, PathBuf)>) {
        *self.roots.lock().unwrap() = roots;
    }

    /// Request a clean shutdown. The background thread notices within one poll
    /// cycle (~350ms) and exits.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for LiveWatchManager {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Reconcile a single root if indexing is not paused. Returns `false` when the
/// broker is paused (or becomes paused before the scan runs) so the caller can
/// keep the root in `pending_dirty` for a later tick.
fn try_reconcile_root(
    broker: &Arc<Mutex<Broker>>,
    events: &Arc<EventBus>,
    root_id: &str,
) -> bool {
    let summary = {
        let broker = broker.lock().unwrap();
        if broker.is_paused() {
            return false;
        }
        broker.scan_root(root_id).ok()
    };
    if let Some(summary) = summary {
        events.emit(
            "catalog_changed",
            json!({
                "root_id": root_id,
                "added": summary.scan.created,
                "moved": summary.scan.moved,
                "audio_analyzed": summary.audio_analyzed,
            }),
        );
    }
    true
}

fn watch_loop(
    roots: Arc<Mutex<Vec<(String, PathBuf)>>>,
    stop: Arc<AtomicBool>,
    broker: Arc<Mutex<Broker>>,
    events: Arc<EventBus>,
) {
    // root_id -> live watcher. Offline/missing roots are simply absent here and
    // are (re)attached once their mount path exists.
    let mut watchers: HashMap<String, FolderWatcher> = HashMap::new();
    // Roots that emitted settled dirty events while indexing was paused. They
    // are reconciled automatically as soon as the user resumes indexing.
    let mut pending_dirty: HashSet<String> = HashSet::new();

    while !stop.load(Ordering::SeqCst) {
        let configured: Vec<(String, PathBuf)> = roots.lock().unwrap().clone();

        // Drop watchers whose root was removed from the configuration.
        watchers.retain(|id, _| configured.iter().any(|(cid, _)| cid == id));

        // Attach watchers for newly configured roots whose path currently exists.
        // `FolderWatcher::new` subscribes recursively; if the mount path is
        // missing or unreadable it returns an error and we retry next cycle.
        for (id, path) in &configured {
            if watchers.contains_key(id) {
                continue;
            }
            if let Ok(watcher) = FolderWatcher::new(path) {
                watchers.insert(id.clone(), watcher);
            }
        }

        // Poll each watcher for a settled batch. The watcher's built-in 750ms
        // debounce already coalesces bursts; a short timeout here just keeps the
        // loop responsive without busy-spinning.
        let mut dirty: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for (id, watcher) in watchers.iter_mut() {
            match watcher.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(batch)) if !batch.dirty_paths.is_empty() || batch.overflowed => {
                    dirty.push(id.clone());
                }
                Ok(_) => {}
                Err(_) => failed.push(id.clone()),
            }
        }
        for id in failed {
            // Backend watcher broke (e.g. root unmounted): drop and re-attach.
            watchers.remove(&id);
        }

        if !dirty.is_empty() {
            dirty.sort();
            dirty.dedup();
            for root_id in dirty {
                // While paused, remember the root instead of discarding the
                // change; it is drained below as soon as indexing resumes.
                if !try_reconcile_root(&broker, &events, &root_id) {
                    pending_dirty.insert(root_id);
                }
            }
        }

        // On every tick, drain roots that changed while paused once unpaused.
        if !pending_dirty.is_empty() {
            let pending: Vec<String> = pending_dirty.iter().cloned().collect();
            for root_id in pending {
                if try_reconcile_root(&broker, &events, &root_id) {
                    pending_dirty.remove(&root_id);
                }
            }
        }

        std::thread::sleep(Duration::from_millis(350));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use broker::{Broker, SearchParams};
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::time::Instant;
    use watch::{OsVolumeProbe, VolumeProbe, VolumeState};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "motif-live-watch-{}-{}",
                std::process::id(),
                n
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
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

    fn enroll_root(broker: &Broker, id: &str, path: &Path) {
        let probe = OsVolumeProbe;
        let token = match probe.probe_volume(path) {
            VolumeState::Online { volume_token } => volume_token,
            _ => panic!("tempdir should be online"),
        };
        let case_sensitive = !cfg!(any(target_os = "windows", target_os = "macos"));
        let mount = path.to_string_lossy().into_owned().into_bytes();
        broker
            .catalog()
            .enroll_root(id, id, &mount, &token, case_sensitive)
            .unwrap();
    }

    #[test]
    fn dropping_a_file_triggers_catalog_changed_and_becomes_searchable() {
        let dir = TempDir::new();
        let broker = Arc::new(Mutex::new(Broker::open_in_memory().unwrap()));
        {
            let b = broker.lock().unwrap();
            enroll_root(&b, "root1", dir.path());
        }

        let events = Arc::new(EventBus::new());
        let mut rx = events.subscribe();

        let manager = LiveWatchManager::start(Arc::clone(&broker), Arc::clone(&events));
        manager.sync_roots(vec![("root1".to_string(), dir.path().to_path_buf())]);

        // Give the background thread a moment to attach its watcher before the
        // file lands, so the create event is not missed.
        std::thread::sleep(Duration::from_millis(500));

        fs::write(dir.path().join("wtrprobe.txt"), b"live watch probe content").unwrap();

        // Wait (up to 3s) for the catalog_changed event for root1.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut event: Option<Value> = None;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(payload) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&payload) {
                        if v.get("kind").and_then(|k| k.as_str()) == Some("catalog_changed")
                            && v.get("root_id").and_then(|r| r.as_str()) == Some("root1")
                        {
                            event = Some(v);
                            break;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
            }
        }
        let event = event.expect("catalog_changed SSE event should fire within 3s");
        assert_eq!(event["root_id"], "root1");
        assert!(event["added"].as_u64().unwrap() >= 1);

        // The new file must be searchable without any manual scan_root call.
        let b = broker.lock().unwrap();
        let grant = b.desktop_grant().unwrap();
        let resp = b
            .search(
                &grant,
                &SearchParams {
                    q: "wtrprobe".to_string(),
                    ..SearchParams::default()
                },
            )
            .unwrap();
        assert!(
            resp.items
                .iter()
                .any(|i| i.relpath.contains("wtrprobe.txt")),
            "new file should be searchable after live watch, got {} items",
            resp.items.len()
        );

        manager.stop();
    }

    #[test]
    fn changes_dropped_while_paused_are_indexed_when_resumed() {
        let dir = TempDir::new();
        let broker = Arc::new(Mutex::new(Broker::open_in_memory().unwrap()));
        {
            let b = broker.lock().unwrap();
            enroll_root(&b, "root1", dir.path());
            b.set_paused(true);
        }

        let events = Arc::new(EventBus::new());
        let mut rx = events.subscribe();

        let manager = LiveWatchManager::start(Arc::clone(&broker), Arc::clone(&events));
        manager.sync_roots(vec![("root1".to_string(), dir.path().to_path_buf())]);

        // Give the background thread a moment to attach its watcher before the
        // file lands, so the create event is not missed.
        std::thread::sleep(Duration::from_millis(500));

        fs::write(
            dir.path().join("pausedprobe.txt"),
            b"created while indexing was paused",
        )
        .unwrap();

        // Let the watcher debounce and observe the settled batch while paused.
        std::thread::sleep(Duration::from_millis(1500));
        {
            let b = broker.lock().unwrap();
            let grant = b.desktop_grant().unwrap();
            let resp = b
                .search(
                    &grant,
                    &SearchParams {
                        q: "pausedprobe".to_string(),
                        ..SearchParams::default()
                    },
                )
                .unwrap();
            assert!(
                resp.items.is_empty(),
                "file must not be indexed while indexing is paused"
            );
        }

        // Resume indexing: the pending dirty root must be reconciled without
        // any manual scan.
        broker.lock().unwrap().set_paused(false);

        let deadline = Instant::now() + Duration::from_secs(4);
        let mut event: Option<Value> = None;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(payload) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&payload) {
                        if v.get("kind").and_then(|k| k.as_str()) == Some("catalog_changed")
                            && v.get("root_id").and_then(|r| r.as_str()) == Some("root1")
                        {
                            event = Some(v);
                            break;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
            }
        }
        let event = event.expect("catalog_changed SSE event should fire after unpausing");
        assert_eq!(event["root_id"], "root1");
        assert!(event["added"].as_u64().unwrap() >= 1);

        let b = broker.lock().unwrap();
        let grant = b.desktop_grant().unwrap();
        let resp = b
            .search(
                &grant,
                &SearchParams {
                    q: "pausedprobe".to_string(),
                    ..SearchParams::default()
                },
            )
            .unwrap();
        assert!(
            resp.items
                .iter()
                .any(|i| i.relpath.contains("pausedprobe.txt")),
            "file dropped while paused should become searchable after resume, got {} items",
            resp.items.len()
        );
        drop(b);

        manager.stop();
    }
}
