//! Read-only range access and portable extraction records for Motif readers.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub const DEFAULT_MAX_READ_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProbeResult {
    Unsupported,
    Possible,
    Recognized,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BoundedReadError {
    OutOfBounds,
    ReadLimitExceeded,
    Io(String),
}
impl From<io::Error> for BoundedReadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Successful reads return exactly the requested number of bytes.
/// Overlapping ranges count again against the aggregate budget.
pub trait BoundedReader {
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn read_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, BoundedReadError>;
}

fn charge(size: u64, left: &mut u64, offset: u64, len: usize) -> Result<(), BoundedReadError> {
    if offset > size || len as u64 > size - offset {
        return Err(BoundedReadError::OutOfBounds);
    }
    *left = left
        .checked_sub(len as u64)
        .ok_or(BoundedReadError::ReadLimitExceeded)?;
    Ok(())
}

pub struct MemoryBoundedReader<'a> {
    data: &'a [u8],
    left: u64,
}
impl<'a> MemoryBoundedReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self::with_limit(data, DEFAULT_MAX_READ_BYTES)
    }
    pub fn with_limit(data: &'a [u8], limit: u64) -> Self {
        Self { data, left: limit }
    }
}
impl BoundedReader for MemoryBoundedReader<'_> {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }
    fn read_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, BoundedReadError> {
        charge(self.len(), &mut self.left, offset, len)?;
        Ok(self.data[offset as usize..][..len].to_vec())
    }
}

pub struct FileBoundedReader {
    file: File,
    size: u64,
    left: u64,
}
impl FileBoundedReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, BoundedReadError> {
        Self::open_with_limit(path, DEFAULT_MAX_READ_BYTES)
    }
    pub fn open_with_limit(path: impl AsRef<Path>, limit: u64) -> Result<Self, BoundedReadError> {
        let file = File::open(path)?;
        Ok(Self {
            size: file.metadata()?.len(),
            file,
            left: limit,
        })
    }
}
impl BoundedReader for FileBoundedReader {
    fn len(&self) -> u64 {
        self.size
    }
    fn read_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, BoundedReadError> {
        charge(self.size, &mut self.left, offset, len)?;
        self.file.seek(SeekFrom::Start(offset))?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| BoundedReadError::ReadLimitExceeded)?;
        data.resize(len, 0);
        self.file.read_exact(&mut data)?;
        Ok(data)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub key: String,
    pub value: Value,
    pub anchor: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub raw: String,
    pub role: String,
    pub anchor: String,
    pub encoding: Option<String>,
    pub byte_offset: Option<u64>,
    pub uncertain: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentDraft {
    pub kind: String,
    pub locator: String,
    pub summary: String,
    pub metadata: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewRequest {
    pub kind: String,
    pub locator: String,
    pub params: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CompletionStatus {
    Complete,
    Partial { reason: String },
    Quarantined { reason: String },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractionBatch {
    pub reader_id: String,
    pub reader_version: String,
    pub status: CompletionStatus,
    pub facts: Vec<Fact>,
    pub references: Vec<Reference>,
    pub segments: Vec<SegmentDraft>,
    pub previews: Vec<PreviewRequest>,
    pub warnings: Vec<String>,
}
impl ExtractionBatch {
    pub fn new(reader: &dyn Reader) -> Self {
        Self {
            reader_id: reader.id().into(),
            reader_version: reader.version().into(),
            status: CompletionStatus::Complete,
            facts: vec![],
            references: vec![],
            segments: vec![],
            previews: vec![],
            warnings: vec![],
        }
    }
    pub fn fact(
        &mut self,
        key: impl Into<String>,
        value: impl Into<Value>,
        anchor: impl Into<String>,
    ) {
        self.facts.push(Fact {
            key: key.into(),
            value: value.into(),
            anchor: anchor.into(),
        });
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReaderSettings {
    pub max_events: usize,
    pub max_read_bytes: u64,
}
impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            max_events: 250_000,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
        }
    }
}
pub trait Reader {
    fn id(&self) -> &'static str;
    fn version(&self) -> &'static str;
    fn extensions(&self) -> &'static [&'static str];
    fn probe(&self, prefix: &[u8], total_len: u64) -> ProbeResult;
    fn extract(&self, input: &mut dyn BoundedReader, settings: &ReaderSettings) -> ExtractionBatch;
}
