use crate::{ScanPolicy, WatchError};
use notify::{
    event::{AccessKind, AccessMode},
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use walkdir::WalkDir;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchBatch {
    pub dirty_paths: Vec<PathBuf>,
    pub overflowed: bool,
}

#[derive(Default)]
struct Pending {
    paths: BTreeMap<PathBuf, Instant>,
    overflowed: bool,
}

impl Pending {
    fn push(&mut self, event: notify::Result<Event>, now: Instant) {
        let event = match event {
            Ok(e) if !e.need_rescan() && !e.paths.is_empty() => e,
            _ => {
                self.overflowed = true;
                return;
            }
        };
        // Do not trigger another reconciliation just because hashing opened files.
        match event.kind {
            EventKind::Access(AccessKind::Close(AccessMode::Write)) => {}
            EventKind::Access(_) => return,
            _ => {}
        }
        for path in event.paths {
            self.paths.insert(path, now);
            if self.paths.len() > 16384 {
                self.paths.clear();
                self.overflowed = true;
                break;
            }
        }
    }

    fn take(&mut self, now: Instant, settle: Duration) -> Option<WatchBatch> {
        if self.overflowed {
            self.overflowed = false;
            self.paths.clear();
            return Some(WatchBatch {
                dirty_paths: vec![],
                overflowed: true,
            });
        }
        let mut dirty_paths = vec![];
        self.paths.retain(|p, t| {
            if now.duration_since(*t) < settle {
                return true;
            }
            dirty_paths.push(p.clone());
            false
        });
        (!dirty_paths.is_empty()).then_some(WatchBatch {
            dirty_paths,
            overflowed: false,
        })
    }
}

/// Construct before the first crawl. Events accumulate while the caller scans.
/// A backend error, dropped events or queue exhaustion requests a full replay.
pub struct FolderWatcher {
    watcher: RecommendedWatcher,
    root: PathBuf,
    queue: Arc<(Mutex<Pending>, Condvar)>,
    settle: Duration,
}

impl FolderWatcher {
    pub fn new(root: impl AsRef<Path>) -> Result<Self, WatchError> {
        Self::with_debounce(root, Duration::from_millis(750))
    }
    pub fn with_debounce(root: impl AsRef<Path>, settle: Duration) -> Result<Self, WatchError> {
        let root = root.as_ref().to_path_buf();
        let queue = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let events = Arc::clone(&queue);
        let watcher = notify::recommended_watcher(move |event| {
            let (lock, wake) = &*events;
            lock.lock().unwrap().push(event, Instant::now());
            wake.notify_one();
        })?;
        let mut this = Self {
            watcher,
            root: root.clone(),
            queue,
            settle,
        };
        this.subscribe(&root)?;
        Ok(this)
    }

    // notify 7's recursive inotify backend follows symbolic links. Subscribe
    // parent-first instead, including any newly created tree before replay.
    fn subscribe(&mut self, path: &Path) -> Result<(), WatchError> {
        let policy = ScanPolicy::default();
        if path == self.root {
            if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                return Err(WatchError::Invalid("watch root must be a directory".into()));
            }
            self.watcher.watch(path, RecursiveMode::NonRecursive)?;
        }
        // The parent watch will report permission changes. Let reconciliation
        // record inaccessible descendants without losing the other watches.
        let transient = |err: &std::io::Error| {
            matches!(
                err.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
            )
        };
        let entries = WalkDir::new(path)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| e.path() == self.root || !policy.ignored(e.path()));
        for entry in entries {
            let e = match entry {
                Err(e)
                    if e.path() != Some(self.root.as_path())
                        && e.io_error().is_some_and(transient) =>
                {
                    continue
                }
                other => other.map_err(|e| WatchError::Notify(notify::Error::io(e.into())))?,
            };
            if e.file_type().is_dir() && e.path() != self.root {
                if let Err(e) = self.watcher.watch(e.path(), RecursiveMode::NonRecursive) {
                    match &e.kind {
                        notify::ErrorKind::Io(err) if transient(err) => continue,
                        notify::ErrorKind::PathNotFound => continue,
                        _ => return Err(e.into()),
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns None on timeout. Unsettled events stay buffered between calls.
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<Option<WatchBatch>, WatchError> {
        let start = Instant::now();
        let (lock, wake) = &*self.queue;
        let mut pending = lock.lock().unwrap();
        loop {
            let now = Instant::now();
            if let Some(batch) = pending.take(now, self.settle) {
                drop(pending);
                if batch.overflowed {
                    self.subscribe(&self.root.clone())?;
                } else {
                    for path in &batch.dirty_paths {
                        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                            self.subscribe(path)?;
                        }
                    }
                }
                return Ok(Some(batch));
            }
            let remaining = timeout.saturating_sub(now.duration_since(start));
            if remaining.is_zero() {
                return Ok(None);
            }
            let wait = pending
                .paths
                .values()
                .min()
                .map(|t| {
                    self.settle
                        .saturating_sub(now.duration_since(*t))
                        .min(remaining)
                })
                .unwrap_or(remaining);
            pending = wake.wait_timeout(pending, wait).unwrap().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debounce_per_path_and_rescan() {
        let mut pending = Pending::default();
        let t = Instant::now();
        let delay = Duration::from_millis(750);
        let event = |name: &str| Ok(Event::new(EventKind::Any).add_path(name.into()));
        pending.push(event("a"), t);
        pending.push(event("b"), t);
        pending.push(event("b"), t + delay / 2);
        assert!(pending.take(t + delay / 2, delay).is_none());
        assert_eq!(
            pending.take(t + delay, delay).unwrap().dirty_paths,
            vec![PathBuf::from("a")]
        );
        pending.push(
            Ok(Event::new(EventKind::Any).set_flag(notify::event::Flag::Rescan)),
            t + delay,
        );
        assert!(pending.take(t + delay, delay).unwrap().overflowed);
        assert!(pending.take(t + delay * 2, delay).is_none());
    }
}
