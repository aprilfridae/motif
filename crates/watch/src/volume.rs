use std::{
    cell::RefCell,
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VolumeState {
    Online { volume_token: String },
    Offline,
    PermissionDenied(String),
}

pub trait VolumeProbe {
    fn probe_volume(&self, path: &Path) -> VolumeState;
    /// Optional access policy for sandboxed roots and deterministic tests.
    fn check_access(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
pub struct OsVolumeProbe;
impl VolumeProbe for OsVolumeProbe {
    fn probe_volume(&self, path: &Path) -> VolumeState {
        match fs::metadata(path) {
            Ok(meta) if meta.is_dir() => {
                #[cfg(unix)]
                let volume_token = std::os::unix::fs::MetadataExt::dev(&meta).to_string();
                // Path fallback cannot distinguish a reused drive letter.
                #[cfg(not(unix))]
                let volume_token = path
                    .canonicalize()
                    .unwrap_or_else(|_| path.to_owned())
                    .to_string_lossy()
                    .into_owned();
                VolumeState::Online { volume_token }
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                VolumeState::PermissionDenied(e.to_string())
            }
            _ => VolumeState::Offline,
        }
    }
}

pub struct MockVolumeProbe {
    state: RefCell<VolumeState>,
    denied: RefCell<HashSet<PathBuf>>,
}
impl MockVolumeProbe {
    pub fn new(state: VolumeState) -> Self {
        Self {
            state: RefCell::new(state),
            denied: RefCell::default(),
        }
    }
    pub fn set_state(&self, state: VolumeState) {
        self.state.replace(state);
    }
    pub fn deny(&self, path: impl Into<PathBuf>) {
        self.denied.borrow_mut().insert(path.into());
    }
    pub fn allow(&self, path: &Path) {
        self.denied.borrow_mut().remove(path);
    }
}
impl VolumeProbe for MockVolumeProbe {
    fn probe_volume(&self, _path: &Path) -> VolumeState {
        self.state.borrow().clone()
    }
    fn check_access(&self, path: &Path) -> io::Result<()> {
        if self.denied.borrow().contains(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}
