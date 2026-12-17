//! Inferred delivery lineage for historical project revisions.
//!
//! The caller supplies trusted scope decisions and source IDs bound to those
//! revisions. Timeline placements are relative to the start of the export.
//! This crate compares already matched media windows. It never issues receipts.

pub mod align;
pub mod candidates;

pub use align::*;
pub use candidates::*;
