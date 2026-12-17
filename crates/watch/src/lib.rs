//! Subscribe with [FolderWatcher] before calling [reconcile]. Replay queued
//! batches with [ScanCursor::apply] until no changes remain.
pub mod reconcile;
pub mod sink;
pub mod volume;
pub mod watcher;
pub use reconcile::*;
pub use sink::*;
pub use volume::*;
pub use watcher::*;

#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    #[error("catalog: {0}")]
    Catalog(String),
    #[error("invalid scan: {0}")]
    Invalid(String),
    #[error(transparent)]
    Notify(#[from] notify::Error),
}
