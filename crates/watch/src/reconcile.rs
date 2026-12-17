use crate::{
    CatalogSink, KnownLocation, ObserveOutcome, ObservedFile, RootRecord, VolumeProbe, VolumeState,
    WatchBatch, WatchError,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use walkdir::WalkDir;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanCursor {
    pub root_id: String,
    pub epoch: u64,
    pub dirty_subtrees: Vec<PathBuf>,
    pub overflowed: bool,
    pub last_scan_ns: Option<i64>,
}
impl ScanCursor {
    pub fn new(root: &RootRecord) -> Self {
        Self {
            root_id: root.id.clone(),
            epoch: root.epoch,
            ..Self::default()
        }
    }
    /// JSON cannot represent all native paths. In that case persist a full
    /// replay request so no dirty entry is lost or reopened under another name.
    pub fn to_json(&self) -> serde_json::Result<String> {
        if self.dirty_subtrees.iter().any(|p| p.to_str().is_none()) {
            let mut retry = self.clone();
            retry.dirty_subtrees.clear();
            retry.overflowed = true;
            return serde_json::to_string(&retry);
        }
        serde_json::to_string(self)
    }
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }

    pub fn apply(&mut self, batch: WatchBatch) {
        self.overflowed |= batch.overflowed;
        self.dirty_subtrees.extend(batch.dirty_paths);
        self.dirty_subtrees.sort();
        self.dirty_subtrees.dedup();
    }
}

#[derive(Clone, Debug)]
pub struct ScanPolicy {
    pub ignore_rules: Vec<String>,
    pub follow_symlinks: bool,
    pub hash_chunk_size: usize,
    pub verify_stable_read: bool,
}
impl Default for ScanPolicy {
    fn default() -> Self {
        Self {
            ignore_rules: [
                ".git",
                "node_modules",
                ".motif-cache",
                ".fridae",
                ".agents",
                "target",
                ".DS_Store",
                "*.tmp",
                "*.part",
                "~*",
            ]
            .map(String::from)
            .into(),
            follow_symlinks: false,
            hash_chunk_size: 65536,
            verify_stable_read: true,
        }
    }
}
impl ScanPolicy {
    pub(crate) fn ignored(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.ignore_rules.iter().any(|rule| {
            if let Some(s) = rule.strip_prefix('*') {
                name.ends_with(s)
            } else if let Some(s) = rule.strip_suffix('*') {
                name.starts_with(s)
            } else {
                name == *rule
            }
        })
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ScanReport {
    pub scanned_files: usize,
    pub created: usize,
    pub unchanged: usize,
    pub moved: usize,
    pub overwritten: usize,
    pub deleted: usize,
    pub skipped_ignored: usize,
    pub permission_denied: usize,
    pub unstable_deferred: usize,
    pub root_offline: bool,
    pub volume_mismatch: bool,
    pub converged: bool,
    pub errors: Vec<String>,
    pub duration_ms: u64,
    pub next_cursor: ScanCursor,
}

fn nanos(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -(e.duration().as_nanos().min(i64::MAX as u128) as i64),
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    key: Option<Vec<u8>>,
    bytes: u64,
    mtime: i64,
}
fn stamp(m: &Metadata) -> io::Result<Stamp> {
    #[cfg(unix)]
    let key = {
        use std::os::unix::fs::MetadataExt;
        Some([m.dev().to_le_bytes(), m.ino().to_le_bytes()].concat())
    };
    #[cfg(not(unix))]
    let key = None;
    Ok(Stamp {
        key,
        bytes: m.len(),
        mtime: nanos(m.modified()?),
    })
}

fn metadata(path: &Path, policy: &ScanPolicy) -> io::Result<Metadata> {
    if policy.follow_symlinks {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    }
}

struct Candidate {
    path: PathBuf,
    relpath: Vec<u8>,
}
impl Candidate {
    fn read(
        &self,
        old: Option<&KnownLocation>,
        policy: &ScanPolicy,
    ) -> io::Result<Option<ObservedFile>> {
        let meta = metadata(&self.path, policy)?;
        if !meta.is_file() {
            return Ok(None);
        }
        let before = stamp(&meta)?;
        let cached = old.filter(|l| {
            l.fs_key == before.key && l.size_bytes == before.bytes && l.mtime_ns == before.mtime
        });
        // A chmod or ACL change can revoke access without changing mtime.
        let file = File::open(&self.path)?;
        let digest = if let Some(l) = cached {
            l.digest.clone()
        } else {
            let Some(digest) = stable_digest(&file, &self.path, &before, policy)? else {
                return Ok(None);
            };
            Some(digest)
        };
        Ok(Some(ObservedFile {
            relpath: self.relpath.clone(),
            fs_key: before.key,
            bytes: before.bytes,
            mtime_ns: before.mtime,
            digest,
            observed_ns: nanos(SystemTime::now()),
        }))
    }
}

thread_local! {
    static HASH_BUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn stable_digest(
    mut file: &File,
    path: &Path,
    before: &Stamp,
    policy: &ScanPolicy,
) -> io::Result<Option<String>> {
    if stamp(&file.metadata()?)? != *before {
        return Ok(None);
    }
    let mut hasher = blake3::Hasher::new();
    let total = HASH_BUF.with(|cell| -> io::Result<Option<u64>> {
        let mut buf = cell.borrow_mut();
        if buf.len() != policy.hash_chunk_size {
            buf.resize(policy.hash_chunk_size, 0);
        }
        let mut total = 0u64;
        loop {
            let n = match file.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => other?,
            };
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > before.bytes {
                return Ok(None);
            }
            hasher.update(&buf[..n]);
        }
        Ok(Some(total))
    })?;
    let Some(total) = total else {
        return Ok(None);
    };
    if policy.verify_stable_read
        && (total != before.bytes
            || stamp(&file.metadata()?)? != *before
            || stamp(&metadata(path, policy)?)? != *before)
    {
        return Ok(None);
    }
    Ok(Some(hasher.finalize().to_hex().to_string()))
}

// Use native Unix bytes on Unix, and UTF-8 forward-slash relative paths on Windows
// so catalog search, FTS5, and reader reference resolution share one canonical format.
#[cfg(windows)]
fn encode(path: &Path) -> Vec<u8> {
    path.to_string_lossy().replace('\\', "/").into_bytes()
}
#[cfg(not(windows))]
fn encode(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}
#[cfg(unix)]
fn decode(raw: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(raw).into()
}
#[cfg(not(unix))]
fn decode(raw: &[u8]) -> PathBuf {
    String::from_utf8_lossy(raw)
        .split('/')
        .collect::<PathBuf>()
}

fn online(
    root: &RootRecord,
    sink: &dyn CatalogSink,
    probe: &dyn VolumeProbe,
    report: &mut ScanReport,
) -> Result<bool, WatchError> {
    match probe.probe_volume(&root.mount_path) {
        VolumeState::Online { volume_token } if volume_token == root.volume_token => {
            return Ok(true)
        }
        VolumeState::Online { .. } => report.volume_mismatch = true,
        VolumeState::Offline => {}
        VolumeState::PermissionDenied(reason) => {
            report.permission_denied += 1;
            report
                .errors
                .push(format!("{}: {reason}", root.mount_path.display()));
            for l in sink.list_live_locations(&root.id)? {
                sink.mark_location_permission_denied(&l.id)?
            }
            return Ok(false);
        }
    }
    report.root_offline = true;
    sink.set_root_online(&root.id, false)?;
    Ok(false)
}

#[derive(Default)]
struct Inventory {
    files: Vec<Candidate>,
    // Every directory entered successfully, and every name encountered
    // (including ignored entries, links and unstable files).
    dirs: HashSet<PathBuf>,
    seen: HashSet<PathBuf>,
    failed: HashSet<PathBuf>,
    denied: HashSet<PathBuf>,
}

impl Inventory {
    fn error(
        &mut self,
        path: &Path,
        denied: bool,
        msg: impl std::fmt::Display,
        r: &mut ScanReport,
    ) {
        r.errors.push(format!("{}: {msg}", path.display()));
        self.failed.insert(path.into());
        if denied {
            self.denied.insert(path.into());
            r.permission_denied += 1;
        }
    }

    fn walk(
        &mut self,
        root: &Path,
        dirty: &[PathBuf],
        probe: &dyn VolumeProbe,
        policy: &ScanPolicy,
        r: &mut ScanReport,
    ) {
        let mut walk = WalkDir::new(root)
            .follow_links(policy.follow_symlinks)
            .follow_root_links(policy.follow_symlinks)
            .into_iter();
        while let Some(item) = walk.next() {
            let entry = match item {
                Ok(entry) => entry,
                Err(e) => {
                    let path = e.path().unwrap_or(root);
                    let denied = e
                        .io_error()
                        .is_some_and(|io| io.kind() == io::ErrorKind::PermissionDenied);
                    self.error(path, denied, &e, r);
                    // An error reading a directory entry may not identify its name.
                    if !self.dirs.contains(path) && path != root {
                        self.failed.insert(path.parent().unwrap_or(root).into());
                    }
                    continue;
                }
            };
            let path = entry.path();
            let is_dir = entry.file_type().is_dir();
            self.seen.insert(path.into());
            if entry.depth() > 0 {
                if policy.ignored(path) {
                    r.skipped_ignored += 1;
                    if is_dir {
                        walk.skip_current_dir()
                    }
                    continue;
                }
                if !dirty.is_empty()
                    && !dirty
                        .iter()
                        .any(|d| path.starts_with(d) || d.starts_with(path))
                {
                    if is_dir {
                        walk.skip_current_dir()
                    }
                    continue;
                }
            } else if !is_dir {
                self.error(root, false, "root is not a traversable directory", r);
                break;
            }
            if let Err(e) = probe.check_access(path) {
                self.error(path, e.kind() == io::ErrorKind::PermissionDenied, e, r);
                if is_dir {
                    walk.skip_current_dir()
                }
                continue;
            }
            if is_dir {
                self.dirs.insert(path.into());
            } else if entry.file_type().is_file() {
                let relpath = encode(path.strip_prefix(root).expect("walk stays under root"));
                self.files.push(Candidate {
                    path: path.into(),
                    relpath,
                });
            }
        }
    }

    // An absent ancestor is evidence only when its own parent was enumerated.
    fn missing(&self, path: &Path, root: &Path) -> bool {
        if path
            .ancestors()
            .take_while(|p| p.starts_with(root))
            .any(|p| self.failed.contains(p))
        {
            return false;
        }
        for p in path.ancestors().take_while(|p| *p != root) {
            if self.seen.contains(p) {
                return false;
            }
            if p.parent().is_some_and(|parent| self.dirs.contains(parent)) {
                return matches!(fs::symlink_metadata(p),Err(e) if e.kind()==io::ErrorKind::NotFound);
            }
        }
        false
    }
}

pub fn reconcile(
    root: &RootRecord,
    cursor: &ScanCursor,
    sink: &dyn CatalogSink,
    probe: &dyn VolumeProbe,
    policy: &ScanPolicy,
) -> Result<ScanReport, WatchError> {
    let start = Instant::now();
    let mut report = ScanReport {
        next_cursor: ScanCursor::new(root),
        ..ScanReport::default()
    };
    scan(root, cursor, sink, probe, policy, &mut report)?;
    if report.converged {
        report.next_cursor.last_scan_ns = Some(nanos(SystemTime::now()));
    } else {
        // Empty dirty list requests a full retry, even after a partial pass.
        report.next_cursor.last_scan_ns = cursor.last_scan_ns;
        report.next_cursor.overflowed = true;
    }
    report.duration_ms = start.elapsed().as_millis() as u64;
    Ok(report)
}

fn scan(
    root: &RootRecord,
    cursor: &ScanCursor,
    sink: &dyn CatalogSink,
    probe: &dyn VolumeProbe,
    policy: &ScanPolicy,
    r: &mut ScanReport,
) -> Result<(), WatchError> {
    if !online(root, sink, probe, r)? {
        return Ok(());
    }
    if policy.hash_chunk_size == 0 {
        return Err(WatchError::Invalid("empty hash buffer".into()));
    }
    let mount = &root.mount_path;
    let dirty = if cursor.overflowed
        || cursor.root_id != root.id
        || cursor.epoch != root.epoch
        || cursor.last_scan_ns.is_none()
        || !root.online
    {
        vec![]
    } else {
        cursor
            .dirty_subtrees
            .iter()
            .map(|p| {
                if p.starts_with(mount) {
                    p.clone()
                } else {
                    mount.join(p)
                }
            })
            .collect()
    };
    let known = sink.list_live_locations(&root.id)?;
    let by_path: HashMap<_, _> = known.iter().map(|l| (l.relpath.as_slice(), l)).collect();
    let mut inventory = Inventory::default();
    inventory.walk(mount, &dirty, probe, policy, r);
    r.scanned_files = inventory.files.len();
    let files = std::mem::take(&mut inventory.files);
    let results: Vec<_> = files
        .par_iter()
        .map(|f| f.read(by_path.get(f.relpath.as_slice()).copied(), policy))
        .collect();
    let mut observed = Vec::with_capacity(files.len());
    for (f, result) in files.iter().zip(results) {
        match result {
            Ok(Some(file)) => observed.push(file),
            Ok(None) => r.unstable_deferred += 1,
            Err(e) => {
                inventory.error(&f.path, e.kind() == io::ErrorKind::PermissionDenied, e, r)
            }
        }
    }
    if !online(root, sink, probe, r)? {
        return Ok(());
    }
    let current = sink.get_root(&root.id)?;
    if current.epoch != root.epoch
        || current.mount_path != *mount
        || current.volume_token != root.volume_token
    {
        return Err(WatchError::Invalid("root changed during scan".into()));
    }
    sink.set_root_online(&root.id, true)?;
    let mut missing = HashMap::new();
    let mut sources = HashMap::new();
    let mut ambiguous = HashSet::new();
    for l in &known {
        let rel = decode(&l.relpath);
        if rel
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(WatchError::Invalid("invalid catalog path".into()));
        }
        let path = mount.join(rel);
        if path.ancestors().any(|p| inventory.denied.contains(p)) {
            sink.mark_location_permission_denied(&l.id)?;
        }
        if (dirty.is_empty() || dirty.iter().any(|d| path.starts_with(d)))
            && inventory.missing(&path, mount)
        {
            missing.insert(&l.id, path);
        }
        if let Some(key) = &l.fs_key {
            if sources.insert(key, l).is_some() {
                ambiguous.insert(key);
            }
        }
    }
    let mut seen_keys = HashSet::new();
    for key in observed.iter().filter_map(|f| f.fs_key.as_ref()) {
        if !seen_keys.insert(key) {
            ambiguous.insert(key);
        }
    }
    // Conservative move fallback for platforms without stable inode keys (Windows):
    // pair only when a single missing location and a single newly-observed path share
    // the exact same (digest, size_bytes, mtime_ns).
    let mut missing_by_content: HashMap<(&str, u64, i64), Option<&KnownLocation>> = HashMap::new();
    for l in &known {
        if missing.contains_key(&l.id) && l.fs_key.is_none() {
            if let Some(dig) = l.digest.as_deref() {
                let sig = (dig, l.size_bytes, l.mtime_ns);
                missing_by_content
                    .entry(sig)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(l));
            }
        }
    }
    let mut new_by_content: HashMap<(&str, u64, i64), usize> = HashMap::new();
    for file in &observed {
        if file.fs_key.is_none() && !by_path.contains_key(file.relpath.as_slice()) {
            if let Some(dig) = file.digest.as_deref() {
                *new_by_content
                    .entry((dig, file.bytes, file.mtime_ns))
                    .or_insert(0) += 1;
            }
        }
    }
    let mut batch_start = 0usize;
    for (idx, file) in observed.iter().enumerate() {
        let source = if let Some(k) = file.fs_key.as_ref() {
            (!ambiguous.contains(k))
                .then(|| sources.get(k).copied())
                .flatten()
                .filter(|l| {
                    missing.contains_key(&l.id)
                        && !by_path.contains_key(file.relpath.as_slice())
                        && l.digest.is_some()
                        && l.digest == file.digest
                        && l.size_bytes == file.bytes
                        && l.mtime_ns == file.mtime_ns
                })
        } else if !by_path.contains_key(file.relpath.as_slice()) {
            file.digest.as_deref().and_then(|dig| {
                let sig = (dig, file.bytes, file.mtime_ns);
                if new_by_content.get(&sig).copied() == Some(1) {
                    missing_by_content
                        .get(&sig)
                        .copied()
                        .flatten()
                        .filter(|l| missing.contains_key(&l.id))
                } else {
                    None
                }
            })
        } else {
            None
        };
        if let Some(l) = source {
            if batch_start < idx {
                for outcome in sink.observe_batch(&root.id, &observed[batch_start..idx])? {
                    match outcome {
                        ObserveOutcome::Created => r.created += 1,
                        ObserveOutcome::Unchanged => r.unchanged += 1,
                        ObserveOutcome::Overwritten => r.overwritten += 1,
                        ObserveOutcome::Moved => r.moved += 1,
                    }
                }
            }
            batch_start = idx + 1;
            match sink.observe_move(&root.id, &l.id, file)? {
                ObserveOutcome::Created => r.created += 1,
                ObserveOutcome::Unchanged => r.unchanged += 1,
                ObserveOutcome::Overwritten => r.overwritten += 1,
                ObserveOutcome::Moved => {
                    missing.remove(&l.id);
                    r.moved += 1;
                }
            }
        }
    }
    if batch_start < observed.len() {
        for outcome in sink.observe_batch(&root.id, &observed[batch_start..])? {
            match outcome {
                ObserveOutcome::Created => r.created += 1,
                ObserveOutcome::Unchanged => r.unchanged += 1,
                ObserveOutcome::Overwritten => r.overwritten += 1,
                ObserveOutcome::Moved => r.moved += 1,
            }
        }
    }
    if !missing.is_empty() {
        if !online(root, sink, probe, r)? {
            return Ok(());
        }
        // An adapter may have paired a move independently of observe_move.
        for l in sink.list_live_locations(&root.id)? {
            if let Some(path) = missing.get(&l.id) {
                if mount.join(decode(&l.relpath)) == *path && inventory.missing(path, mount) {
                    sink.mark_location_deleted(&l.id)?;
                    r.deleted += 1;
                }
            }
        }
    }
    r.converged = r.errors.is_empty() && r.unstable_deferred == 0;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_during_read_is_deferred() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("recording");
        fs::write(&path, b"take one").unwrap();
        let file = File::open(&path).unwrap();
        let before = stamp(&file.metadata().unwrap()).unwrap();
        let policy = ScanPolicy {
            hash_chunk_size: 2,
            ..ScanPolicy::default()
        };
        let replacement = d.path().join("replacement");
        fs::write(&replacement, b"another take").unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(stable_digest(&file, &path, &before, &policy)
            .unwrap()
            .is_none());
    }
}
