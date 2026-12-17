//! Motif local broker: scoped authorization grants, watch-to-catalog indexing,
//! format reader execution (FLP, glTF, WAV/DSP), provenance graph traversal,
//! and unified search routing for Desktop, Launcher, Hosts, and MCP.

pub mod demo;
pub mod indexer;
pub mod media_readers;
pub mod service;

pub use demo::seed_north_fixture;
pub use indexer::{index_root_full, CatalogWatchSink, IndexSummary};
pub use service::{
    AudioMetaDto, AttentionItemDto, Broker, EdgeInfoDto, ExtensionInfoDto, Grant, GraphEdgeDto,
    GraphNodeDto, GraphResponse, IndexingStatusDto, ItemDetailResponse, LinkDecisionRequest,
    PathHistoryDto, PreviewAudio, RootStatusDto, SearchChipDto, SearchItemDto, SearchParams,
    SearchResponse, SegmentDto, SimilarResponse, StageStatusDto, StatusResponse,
};

#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    #[error("catalog: {0}")]
    Catalog(#[from] catalog::Error),
    #[error("watch: {0}")]
    Watch(#[from] watch::WatchError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unavailable")]
    Unavailable,
    #[error("offline")]
    Offline,
    #[error("invalid cursor")]
    InvalidCursor,
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, BrokerError>;
