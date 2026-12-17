use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WorkerBudget {
    /// Includes all unexpired leases already held by this worker.
    pub max_jobs: usize,
    /// An empty allowlist permits no work.
    pub allowed_stages: Vec<String>,
    pub lease_ttl_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub lease_id: String,
    pub worker_id: String,
    pub rev: String,
    pub loc_id: String,
    pub recipe: String,
    pub stage: String,
    pub attempt: u64,
    pub cancel_gen: u64,
    pub grant_epoch: u64,
    pub lease_until_ms: i64,
}

#[derive(Debug, Clone)]
pub struct PublishBatch {
    pub payload_json: String,
    /// A private, expendable staging file owned by this attempt.
    pub temp_artifact_path: Option<PathBuf>,
    /// A distinct, immutable destination on the same filesystem.
    pub final_artifact_path: Option<PathBuf>,
}

impl Default for PublishBatch {
    fn default() -> Self {
        Self {
            payload_json: "{}".into(),
            temp_artifact_path: None,
            final_artifact_path: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishOutcome {
    Published,
    RejectedStaleRevision,
    RejectedExpiredLease,
    RejectedSupersededAttempt,
    RejectedCancelledOrRevoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedOutput {
    pub rev: String,
    pub recipe: String,
    pub stage: String,
    pub payload_json: String,
    pub artifact_path: Option<PathBuf>,
    pub published_ms: i64,
}

#[derive(Debug, Error)]
pub enum JobError {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("lease renewal rejected: {0:?}")]
    Rejected(PublishOutcome),
}

pub struct JobStore {
    conn: Connection,
}

fn priority(stage: &str) -> i64 {
    match stage {
        "preview" | "query" => 3,
        "name" | "names" | "refs" | "references" => 2,
        "low_cost_preview" | "low-cost-preview" | "preview_low" => 1,
        _ => 0,
    }
}

fn deadline(base: i64, delta: i64) -> Result<i64, JobError> {
    base.checked_add(delta)
        .filter(|_| delta > 0)
        .ok_or(JobError::Invalid("invalid lease duration"))
}

impl JobStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, JobError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, JobError> {
        Self::init(Connection::open_in_memory()?)
    }

    pub fn init(conn: Connection) -> Result<Self, JobError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        let store = Self { conn };
        let tx = store.writer()?;
        tx.execute_batch(include_str!("../migrations/001_jobs.sql"))?;
        tx.commit()?;
        Ok(store)
    }

    // Acquire the writer lock before reading any predicate used for a mutation.
    fn writer(&self) -> Result<Transaction<'_>, JobError> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    pub fn advance_revision(&self, loc_id: &str, new_head_rev: &str) -> Result<(), JobError> {
        let tx = self.writer()?;
        tx.execute(
            "INSERT OR IGNORE INTO rev_owner(rev,loc_id) VALUES (?1,?2)",
            params![new_head_rev, loc_id],
        )?;
        if !tx.query_row(
            "SELECT loc_id=?2 FROM rev_owner WHERE rev=?1",
            params![new_head_rev, loc_id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(JobError::Invalid("revision belongs to another location"));
        }
        Self::invalidate(&tx, loc_id, Some(new_head_rev))?;
        tx.execute(
            "INSERT INTO rev_state(loc_id,head_rev) VALUES (?1,?2)
                    ON CONFLICT(loc_id) DO UPDATE SET head_rev=excluded.head_rev",
            params![loc_id, new_head_rev],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn revoke_root_or_loc(&self, loc_id: &str) -> Result<(), JobError> {
        let tx = self.writer()?;
        Self::invalidate(&tx, loc_id, None)?;
        tx.execute(
            "UPDATE rev_state SET revoked=1,grant_epoch=grant_epoch+1 WHERE loc_id=?1",
            [loc_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn invalidate(tx: &Transaction<'_>, loc: &str, next: Option<&str>) -> Result<(), JobError> {
        // Old heads stay ineligible through the head join. Changing back to an
        // old head can resume pending work, but never resurrects its leases.
        tx.execute(
            "UPDATE job_queue SET cancel_gen=cancel_gen+1,worker_id=NULL,lease_id=NULL,
                    lease_until_ms=NULL,state='queued'
                    WHERE rev=(SELECT head_rev FROM rev_state WHERE loc_id=?1)
                      AND rev IS NOT ?2 AND state IN ('queued','leased')",
            params![loc, next],
        )?;
        Ok(())
    }

    /// Register a job once. Only current, authorized heads can be claimed.
    pub fn enqueue(
        &self,
        rev: &str,
        recipe: &str,
        stage: &str,
        max_tries: u32,
        now_ms: i64,
    ) -> Result<bool, JobError> {
        if max_tries == 0 {
            return Err(JobError::Invalid("max_tries must be positive"));
        }
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO job_queue
            (rev,recipe,stage,priority,state,max_tries,created_ms,updated_ms)
            VALUES (?1,?2,?3,?4,'queued',?5,?6,?6)",
            params![rev, recipe, stage, priority(stage), max_tries, now_ms],
        )? == 1)
    }

    pub fn claim(
        &self,
        worker: &str,
        budget: &WorkerBudget,
        now_ms: i64,
    ) -> Result<Vec<Lease>, JobError> {
        let until = deadline(now_ms, budget.lease_ttl_ms)?;
        let tx = self.writer()?;
        tx.execute("UPDATE job_queue SET state='quarantined',error='retry limit reached',
                    updated_ms=?1,worker_id=NULL,lease_id=NULL,lease_until_ms=NULL
                    WHERE tries>=max_tries AND (state='queued' OR (state='leased' AND lease_until_ms<?1))",[now_ms])?;
        let active: usize = tx.query_row(
            "SELECT count(*) FROM job_queue
                WHERE state='leased' AND worker_id=?1 AND lease_until_ms>=?2",
            params![worker, now_ms],
            |r| r.get(0),
        )?;
        let slots = budget
            .max_jobs
            .saturating_sub(active)
            .min(i64::MAX as usize);
        // Each minute of waiting offsets one priority tier.
        let leases = {
            let mut stmt = tx.prepare(
                "SELECT q.rev,s.loc_id,q.recipe,q.stage,q.attempt+1,q.cancel_gen,s.grant_epoch
                FROM job_queue q JOIN rev_state s ON q.rev=s.head_rev
                WHERE s.revoked=0 AND q.tries<q.max_tries
                AND (q.state='queued' OR (q.state='leased' AND q.lease_until_ms<?1))
                AND q.stage IN (SELECT value FROM json_each(?2))
                ORDER BY q.priority + MAX(0,?1-q.created_ms)/60000 DESC,
                    q.created_ms,q.rev,q.recipe,q.stage LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![
                    now_ms,
                    serde_json::to_string(&budget.allowed_stages)?,
                    slots
                ],
                |r| {
                    Ok(Lease {
                        lease_id: Uuid::new_v4().to_string(),
                        worker_id: worker.into(),
                        rev: r.get(0)?,
                        loc_id: r.get(1)?,
                        recipe: r.get(2)?,
                        stage: r.get(3)?,
                        attempt: r.get(4)?,
                        cancel_gen: r.get(5)?,
                        grant_epoch: r.get(6)?,
                        lease_until_ms: until,
                    })
                },
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for l in &leases {
            tx.execute(
                "UPDATE job_queue SET state='leased',worker_id=?1,lease_id=?2,lease_until_ms=?3,
                        attempt=attempt+1,tries=tries+1,updated_ms=?4,error=NULL
                        WHERE rev=?5 AND recipe=?6 AND stage=?7",
                params![worker, l.lease_id, until, now_ms, l.rev, l.recipe, l.stage],
            )?;
        }
        tx.commit()?;
        Ok(leases)
    }

    /// Returns the authoritative expiry, including any prior renewal.
    fn validate(tx: &Transaction<'_>, l: &Lease, now: i64) -> Result<i64, JobError> {
        use PublishOutcome::*;
        let status = tx
            .query_row(
                "SELECT s.revoked=0 AND s.grant_epoch=?5, s.head_rev=q.rev,
                    q.cancel_gen=?6,
                    q.state='leased' AND q.lease_id IS ?7 AND q.attempt=?8 AND q.worker_id IS ?9,
                    q.lease_until_ms
             FROM job_queue q JOIN rev_state s ON s.loc_id=?4
             WHERE q.rev=?1 AND q.recipe=?2 AND q.stage=?3",
                params![
                    l.rev,
                    l.recipe,
                    l.stage,
                    l.loc_id,
                    l.grant_epoch,
                    l.cancel_gen,
                    l.lease_id,
                    l.attempt,
                    l.worker_id
                ],
                |r| {
                    let authorized: bool = r.get(0)?;
                    let current: bool = r.get(1)?;
                    let uncancelled: bool = r.get(2)?;
                    let active: bool = r.get(3)?;
                    let until: Option<i64> = r.get(4)?;
                    // Prefer the cause of invalidation over its effects on the lease.
                    Ok(if !authorized {
                        Err(RejectedCancelledOrRevoked)
                    } else if !current {
                        Err(RejectedStaleRevision)
                    } else if !uncancelled {
                        Err(RejectedCancelledOrRevoked)
                    } else if !active {
                        Err(RejectedSupersededAttempt)
                    } else {
                        until.filter(|&end| now <= end).ok_or(RejectedExpiredLease)
                    })
                },
            )
            .optional()?;
        status
            .unwrap_or(Err(RejectedSupersededAttempt))
            .map_err(JobError::Rejected)
    }

    pub fn renew(&self, lease: &Lease, extend_ms: i64, now_ms: i64) -> Result<Lease, JobError> {
        let tx = self.writer()?;
        let until = deadline(Self::validate(&tx, lease, now_ms)?, extend_ms)?;
        tx.execute("UPDATE job_queue SET lease_until_ms=?1,updated_ms=?2 WHERE rev=?3 AND recipe=?4 AND stage=?5",
            params![until,now_ms,lease.rev,lease.recipe,lease.stage])?;
        tx.commit()?;
        Ok(Lease {
            lease_until_ms: until,
            ..lease.clone()
        })
    }

    // A malformed retry must never unlink or move an already committed file.
    // Compare canonical paths so directory aliases cannot bypass the check.
    fn protected(tx: &Transaction<'_>, path: &Path) -> Result<bool, JobError> {
        let Some(name) = path.to_str() else {
            return Ok(true);
        };
        if let Some(db) = tx.path().filter(|db| !db.is_empty()) {
            if name == db
                || name
                    .strip_prefix(db)
                    .is_some_and(|suffix| matches!(suffix, "-wal" | "-shm" | "-journal"))
            {
                return Ok(true);
            }
        }
        Ok(tx
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM published_output WHERE artifact_path=?1)")?
            .query_row([name], |r| r.get(0))?)
    }

    fn discard(tx: &Transaction<'_>, temp: &Path) -> Result<(), JobError> {
        match temp.canonicalize() {
            Ok(path) if Self::protected(tx, &path)? => return Ok(()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        match fs::remove_file(temp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Commit the pointer only after the artifact is durable. A process stop
    /// between rename and commit can leave an unreferenced file, never a row
    /// pointing to a partially written file.
    pub fn publish(
        &self,
        lease: &Lease,
        batch: &PublishBatch,
        now_ms: i64,
    ) -> Result<PublishOutcome, JobError> {
        self.publish_inner(lease, batch, now_ms, |_| {})
    }

    fn publish_inner(
        &self,
        l: &Lease,
        batch: &PublishBatch,
        now: i64,
        mut boundary: impl FnMut(&str),
    ) -> Result<PublishOutcome, JobError> {
        let tx = self.writer()?;
        boundary("begin");
        match Self::validate(&tx, l, now) {
            Ok(_) => {}
            Err(JobError::Rejected(reason)) => {
                if let Some(temp) = &batch.temp_artifact_path {
                    Self::discard(&tx, temp)?;
                }
                return Ok(reason);
            }
            Err(e) => return Err(e),
        }
        boundary("validated");
        serde_json::from_str::<serde_json::Value>(&batch.payload_json)?;
        boundary("payload");
        let path = match (&batch.temp_artifact_path, &batch.final_artifact_path) {
            (None, None) => None,
            (Some(temp), Some(dest)) => {
                let dest = std::path::absolute(dest)?;
                let parent = dest
                    .parent()
                    .ok_or(JobError::Invalid("missing parent"))?
                    .canonicalize()?;
                let dest = parent.join(
                    dest.file_name()
                        .ok_or(JobError::Invalid("missing filename"))?,
                );
                if dest.try_exists()? || Self::protected(&tx, &dest)? {
                    return Err(JobError::Invalid("artifact destination already exists"));
                }
                let path = dest
                    .to_str()
                    .ok_or(JobError::Invalid("artifact path must be UTF-8"))?
                    .to_owned();
                if !temp.symlink_metadata()?.is_file()
                    || Self::protected(&tx, &temp.canonicalize()?)?
                {
                    return Err(JobError::Invalid("expected a regular staging file"));
                }
                let staged = File::options().write(true).open(temp)?;
                boundary("opened");
                staged.sync_all()?;
                drop(staged);
                boundary("synced");
                fs::rename(temp, &dest)?;
                boundary("renamed");
                #[cfg(unix)]
                File::open(parent)?.sync_all()?;
                boundary("directory");
                Some(path)
            }
            _ => {
                return Err(JobError::Invalid(
                    "both staging and destination paths required",
                ))
            }
        };
        tx.execute(
            "UPDATE job_queue SET state='done',updated_ms=?1,lease_id=NULL,
            worker_id=NULL,lease_until_ms=NULL WHERE rev=?2 AND recipe=?3 AND stage=?4",
            params![now, l.rev, l.recipe, l.stage],
        )?;
        boundary("done");
        tx.execute(
            "INSERT INTO published_output(rev,recipe,stage,payload_json,artifact_path,published_ms)
                    VALUES (?1,?2,?3,?4,?5,?6)",
            params![l.rev, l.recipe, l.stage, batch.payload_json, path, now],
        )?;
        boundary("output");
        tx.commit()?;
        boundary("committed");
        Ok(PublishOutcome::Published)
    }

    pub fn list_visible_outputs(&self) -> Result<Vec<PublishedOutput>, JobError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.rev,p.recipe,p.stage,p.payload_json,p.artifact_path,p.published_ms
            FROM published_output p JOIN rev_state s ON p.rev=s.head_rev
            WHERE s.revoked=0 ORDER BY p.rev,p.recipe,p.stage",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PublishedOutput {
                rev: r.get(0)?,
                recipe: r.get(1)?,
                stage: r.get(2)?,
                payload_json: r.get(3)?,
                artifact_path: r.get::<_, Option<String>>(4)?.map(PathBuf::from),
                published_ms: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Sweep a dedicated staging or derivative directory, non-recursively.
    /// Supply a Unix-ms mtime cutoff older than any live staging write.
    /// Preserve all committed artifacts, even those on historical revisions.
    pub fn sweep_orphans(
        &self,
        staging_dir: &Path,
        active_older_than_ms: i64,
    ) -> Result<usize, JobError> {
        let tx = self.writer()?;
        let mut removed = 0;
        let dir = staging_dir.canonicalize()?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let modified = entry
                .metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            if modified >= active_older_than_ms.max(0) as u128 {
                continue;
            }
            let path = entry.path();
            if !Self::protected(&tx, &path)? {
                fs::remove_file(path)?;
                removed += 1;
            }
        }
        tx.commit()?;
        Ok(removed)
    }
}

#[cfg(test)]
mod recovery;
