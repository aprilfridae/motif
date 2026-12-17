//! Durable jobs for a single SQLite catalog. Open one store per worker.
//! Revision IDs are globally unique. All timestamps are Unix milliseconds.
pub mod lease;
pub use lease::*;
