//! SQLite connection policy, migration and consistent online snapshots.
use crate::Result;
use rusqlite::{Connection, DatabaseName, Transaction, TransactionBehavior};
use std::path::Path;

pub struct Catalog(Connection);

impl Catalog {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::initialize(Connection::open(path)?)
    }

    /// SQLite uses its memory journal for private in-memory databases.
    pub fn open_in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA busy_timeout=5000;
            PRAGMA journal_mode=WAL;
            PRAGMA foreign_keys=ON;
            PRAGMA synchronous=NORMAL;
            PRAGMA cache_size=-65536;
            PRAGMA temp_store=MEMORY;
            PRAGMA mmap_size=268435456;",
        )?;
        let db = Self(conn);
        let tx = db.write()?;
        let has_location: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='location')",
            [],
            |r| r.get(0),
        )?;
        if has_location {
            let has_head_rev: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('location') WHERE name='head_rev')",
                [],
                |r| r.get(0),
            )?;
            if !has_head_rev {
                tx.execute_batch(
                    "ALTER TABLE location ADD COLUMN head_rev TEXT;
                     UPDATE location SET head_rev = (
                         SELECT r.id FROM revision r WHERE r.loc = location.id ORDER BY r.seq DESC LIMIT 1
                     ) WHERE head_rev IS NULL;",
                )?;
            }
        }
        tx.execute_batch(include_str!("../migrations/001.sql"))?;
        // Idempotent migration for existing databases upgrading to audio_intel v2
        let has_semantic_vec: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('audio_features') WHERE name='semantic_vec')",
            [],
            |r| r.get(0),
        )?;
        if !has_semantic_vec {
            tx.execute_batch(
                "ALTER TABLE audio_features ADD COLUMN semantic_vec BLOB;
                 ALTER TABLE audio_features ADD COLUMN descriptors_json TEXT NOT NULL DEFAULT '{}';
                 ALTER TABLE audio_features ADD COLUMN recipe_version TEXT NOT NULL DEFAULT 'dsp.v1';",
            )?;
        }
        tx.commit()?;
        Ok(db)
    }

    pub fn conn(&self) -> &Connection {
        &self.0
    }
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.0
    }

    /// Acquire the writer lock before reading identity or receipt state.
    pub(crate) fn write(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            &self.0,
            TransactionBehavior::Immediate,
        )?)
    }

    /// Copy a consistent snapshot including committed pages still in the WAL.
    pub fn backup_to(&self, path: impl AsRef<Path>) -> Result<()> {
        self.0.backup(DatabaseName::Main, path, None)?;
        Ok(())
    }
}
