use crate::WatchError;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootRecord {
    pub id: String,
    pub mount_path: PathBuf,
    pub volume_token: String,
    pub online: bool,
    pub epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownLocation {
    pub id: String,
    pub root_id: String,
    pub relpath: Vec<u8>,
    pub fs_key: Option<Vec<u8>>,
    pub live: bool,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedFile {
    pub relpath: Vec<u8>,
    pub fs_key: Option<Vec<u8>>,
    pub bytes: u64,
    pub mtime_ns: i64,
    pub digest: Option<String>,
    pub observed_ns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObserveOutcome {
    Created,
    Unchanged,
    Moved,
    Overwritten,
}

/// Calls are serialized on the reconciliation thread. A sink should match
/// ordinary observations by root and path, never by digest alone.
pub trait CatalogSink {
    fn get_root(&self, root_id: &str) -> Result<RootRecord, WatchError>;
    fn set_root_online(&self, root_id: &str, online: bool) -> Result<(), WatchError>;
    fn list_live_locations(&self, root_id: &str) -> Result<Vec<KnownLocation>, WatchError>;
    fn observe_file(
        &self,
        root_id: &str,
        file: &ObservedFile,
    ) -> Result<ObserveOutcome, WatchError>;
    fn mark_location_deleted(&self, loc_id: &str) -> Result<(), WatchError>;
    fn mark_location_permission_denied(&self, loc_id: &str) -> Result<(), WatchError>;

    /// Optional explicit pairing for sinks without their own rename detection.
    /// Return Moved only if the source ID was retained.
    fn observe_move(
        &self,
        root_id: &str,
        _source_id: &str,
        file: &ObservedFile,
    ) -> Result<ObserveOutcome, WatchError> {
        self.observe_file(root_id, file)
    }

    /// Optional batch observation so transactional sinks can commit in one transaction.
    fn observe_batch(
        &self,
        root_id: &str,
        files: &[ObservedFile],
    ) -> Result<Vec<ObserveOutcome>, WatchError> {
        files
            .iter()
            .map(|f| self.observe_file(root_id, f))
            .collect()
    }
}

#[derive(Default)]
struct State {
    roots: HashMap<String, RootRecord>,
    locations: HashMap<String, KnownLocation>,
    paths: HashMap<(String, Vec<u8>), String>,
    denied: HashSet<String>,
}

#[derive(Default)]
pub struct MemoryCatalogSink(RefCell<State>);

impl MemoryCatalogSink {
    pub fn new(root: RootRecord) -> Self {
        let sink = Self::default();
        sink.insert_root(root);
        sink
    }
    pub fn insert_root(&self, root: RootRecord) {
        self.0.borrow_mut().roots.insert(root.id.clone(), root);
    }
    pub fn permission_denied(&self, id: &str) -> bool {
        self.0.borrow().denied.contains(id)
    }

    fn record(
        &self,
        root: &str,
        file: &ObservedFile,
        source: Option<&str>,
    ) -> Result<ObserveOutcome, WatchError> {
        let mut db = self.0.borrow_mut();
        if !db.roots.contains_key(root) {
            return Err(missing(root));
        }
        let key = (root.to_owned(), file.relpath.clone());
        let (id, outcome) = if let Some(id) = db.paths.get(&key) {
            let old = &db.locations[id];
            let same = old.fs_key == file.fs_key
                && old.size_bytes == file.bytes
                && old.mtime_ns == file.mtime_ns
                && old.digest == file.digest;
            (
                id.clone(),
                if same {
                    ObserveOutcome::Unchanged
                } else {
                    ObserveOutcome::Overwritten
                },
            )
        } else if let Some(id) = source {
            let old = db
                .locations
                .get(id)
                .filter(|l| {
                    let key_ok = if l.fs_key.is_some() {
                        l.fs_key == file.fs_key
                    } else {
                        file.fs_key.is_none()
                            && l.size_bytes == file.bytes
                            && l.mtime_ns == file.mtime_ns
                    };
                    l.live
                        && l.root_id == root
                        && key_ok
                        && l.digest.is_some()
                        && l.digest == file.digest
                })
                .ok_or_else(|| missing(id))?;
            let previous = (root.to_owned(), old.relpath.clone());
            db.paths.remove(&previous);
            (id.to_owned(), ObserveOutcome::Moved)
        } else {
            (
                format!("loc-{}", db.locations.len() + 1),
                ObserveOutcome::Created,
            )
        };
        db.denied.remove(&id);
        db.paths.insert(key, id.clone());
        db.locations.insert(
            id.clone(),
            KnownLocation {
                id,
                root_id: root.into(),
                relpath: file.relpath.clone(),
                fs_key: file.fs_key.clone(),
                live: true,
                size_bytes: file.bytes,
                mtime_ns: file.mtime_ns,
                digest: file.digest.clone(),
            },
        );
        Ok(outcome)
    }
}

fn missing(id: &str) -> WatchError {
    WatchError::Catalog(format!("missing or stale record {id}"))
}

impl CatalogSink for MemoryCatalogSink {
    fn get_root(&self, id: &str) -> Result<RootRecord, WatchError> {
        self.0
            .borrow()
            .roots
            .get(id)
            .cloned()
            .ok_or_else(|| missing(id))
    }
    fn set_root_online(&self, id: &str, online: bool) -> Result<(), WatchError> {
        self.0
            .borrow_mut()
            .roots
            .get_mut(id)
            .ok_or_else(|| missing(id))?
            .online = online;
        Ok(())
    }
    fn list_live_locations(&self, root: &str) -> Result<Vec<KnownLocation>, WatchError> {
        self.get_root(root)?;
        Ok(self
            .0
            .borrow()
            .locations
            .values()
            .filter(|l| l.root_id == root && l.live)
            .cloned()
            .collect())
    }
    fn observe_file(&self, root: &str, file: &ObservedFile) -> Result<ObserveOutcome, WatchError> {
        self.record(root, file, None)
    }
    fn observe_move(
        &self,
        root: &str,
        id: &str,
        file: &ObservedFile,
    ) -> Result<ObserveOutcome, WatchError> {
        self.record(root, file, Some(id))
    }
    fn mark_location_deleted(&self, id: &str) -> Result<(), WatchError> {
        let mut db = self.0.borrow_mut();
        let old = db
            .locations
            .get_mut(id)
            .filter(|l| l.live)
            .ok_or_else(|| missing(id))?;
        old.live = false;
        let key = (old.root_id.clone(), old.relpath.clone());
        db.paths.remove(&key);
        db.denied.remove(id);
        Ok(())
    }
    fn mark_location_permission_denied(&self, id: &str) -> Result<(), WatchError> {
        let mut db = self.0.borrow_mut();
        if !db.locations.contains_key(id) {
            return Err(missing(id));
        }
        db.denied.insert(id.into());
        Ok(())
    }
}
