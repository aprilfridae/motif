//! Motif's local catalog. Locations carry path identity, revisions carry
//! evidence, and only immutable byte content is shared across copies.
//!
//! Read APIs accepting an allowed-root slice use an explicit allowlist.
//! An empty slice authorizes nothing. Raw connection access is for trusted code.

pub mod db;
pub mod edges;
pub mod receipts;
pub mod revisions;
pub mod search;

pub use db::Catalog;
pub use edges::*;
pub use receipts::*;
pub use revisions::*;
pub use search::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("volume token does not match the enrolled root")]
    VolumeMismatch,
    #[error("{0}")]
    Invalid(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub(crate) fn require_row(rows: usize) -> Result<()> {
    if rows == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows.into());
    }
    Ok(())
}
