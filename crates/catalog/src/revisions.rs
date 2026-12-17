//! Root enrollment, directory-entry identity and immutable revision history.
use crate::{new_id, require_row, Catalog, Error, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

pub type RootId = String;
pub type LocationId = String;
pub type RevisionId = String;
pub type ContentDigest = String;

/// Hash a stable reader with bounded memory, returning lowercase BLAKE3 hex.
pub fn digest_reader(reader: impl std::io::Read) -> std::io::Result<ContentDigest> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(reader)?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Root {
    pub id: RootId,
    pub label: String,
    pub mount_path: Vec<u8>,
    pub volume_token: String,
    pub case_sensitive: bool,
    pub online: bool,
    pub epoch: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Location {
    pub id: LocationId,
    pub root_id: RootId,
    pub relpath: Vec<u8>,
    pub search_key: String,
    pub stem: String,
    pub ext: String,
    pub kind: String,
    pub fs_key: Option<Vec<u8>>,
    pub live: bool,
    pub missing: bool,
    pub permission_denied: bool,
}

impl Location {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            root_id: r.get("root_id")?,
            relpath: r.get("relpath")?,
            search_key: r.get("search_key")?,
            stem: r.get("stem")?,
            ext: r.get("ext")?,
            kind: r.get("kind")?,
            fs_key: r.get("fs_key")?,
            live: r.get("live")?,
            missing: r.get("missing")?,
            permission_denied: r.get("permission_denied")?,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub id: RevisionId,
    pub loc: LocationId,
    pub seq: i64,
    pub digest: Option<ContentDigest>,
    pub size_bytes: u64,
    pub mtime_ns: i64,
    pub observed_ns: i64,
    pub metadata_json: String,
}

impl Revision {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get("id")?,
            loc: r.get("loc")?,
            seq: r.get("seq")?,
            digest: r.get("digest")?,
            size_bytes: r.get("size_bytes")?,
            mtime_ns: r.get("mtime_ns")?,
            observed_ns: r.get("observed_ns")?,
            metadata_json: r.get("metadata_json")?,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EntryInput {
    /// Original bytes, retained even when the path isn't UTF-8.
    pub relpath: Vec<u8>,
    /// Volume-local, generation-aware key. Omit if unreliable or shared by hard links.
    pub fs_key: Option<Vec<u8>>,
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileStat {
    pub bytes: u64,
    pub mtime_ns: i64,
    pub digest: Option<String>,
    pub observed_ns: i64,
    pub metadata_json: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObserveAction {
    Created,
    Unchanged,
    Moved,
    Overwritten,
    Reappeared,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObserveResult {
    pub revision_id: RevisionId,
    pub location_id: LocationId,
    pub seq: i64,
    pub action: ObserveAction,
}

/// Search keys are locale-independent. Raw bytes are always used for identity.
pub(crate) fn normalize(value: &str, sensitive: bool) -> String {
    if value.is_ascii() {
        return if sensitive {
            value.to_owned()
        } else {
            value.to_ascii_lowercase()
        };
    }
    let nfc: String = value.nfc().collect();
    if sensitive {
        nfc
    } else {
        nfc.to_lowercase().nfc().collect()
    }
}

pub(crate) fn split_name(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

impl Catalog {
    /// Enroll a root with a caller-owned stable ID. Reattaching a volume uses rebase_root.
    pub fn enroll_root(
        &self,
        id: &str,
        label: &str,
        mount_path: &[u8],
        volume_token: &str,
        case_sensitive: bool,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT INTO root(id,label,mount_path,volume_token,case_sensitive,online)
            VALUES(?,?,?,?,?,1)",
            params![id, label, mount_path, volume_token, case_sensitive],
        )?;
        Ok(())
    }

    pub fn set_root_online(&self, id: &str, online: bool) -> Result<()> {
        require_row(self.conn().execute(
            "UPDATE root SET online=?1,epoch=epoch+(online<>?1) WHERE id=?2",
            params![online, id],
        )?)
    }

    /// Remove an enrolled root and its catalog metadata without touching files on disk.
    pub fn remove_root(&self, id: &str) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM export_job
             WHERE root_id = ?1
                OR project_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)
                OR prior_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)
                OR output_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM manual_decision
             WHERE src_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)",
            params![id],
        )?;
        // Preserve unresolved raw_ref edges from other roots pointing into this removed root; drop others.
        tx.execute(
            "UPDATE edge SET target_loc = NULL, target_rev = NULL
             WHERE raw_ref IS NOT NULL
               AND (target_loc IN (SELECT id FROM location WHERE root_id = ?1)
                    OR target_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1))",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM edge
             WHERE src IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)
                OR target_loc IN (SELECT id FROM location WHERE root_id = ?1)
                OR target_rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM segment
             WHERE rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM job
             WHERE rev IN (SELECT r.id FROM revision r JOIN location l ON l.id = r.loc WHERE l.root_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM path_history
             WHERE loc_id IN (SELECT id FROM location WHERE root_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM revision
             WHERE loc IN (SELECT id FROM location WHERE root_id = ?1)",
            params![id],
        )?;
        tx.execute("DELETE FROM location WHERE root_id = ?1", params![id])?;
        require_row(tx.execute("DELETE FROM root WHERE id = ?1", params![id])?)?;
        tx.commit()?;
        Ok(())
    }

    /// Remount only the enrolled volume. Invalidate cursors from the old mount.
    pub fn rebase_root(&self, id: &str, path: &[u8], token: &str) -> Result<()> {
        if self.conn().execute(
            "UPDATE root SET mount_path=?,online=1,epoch=epoch+1 WHERE id=? AND volume_token=?",
            params![path, id, token],
        )? == 0
        {
            return Err(Error::VolumeMismatch);
        }
        Ok(())
    }

    pub fn list_roots(&self) -> Result<Vec<Root>> {
        let mut q = self.conn().prepare(
            "SELECT id,label,mount_path,volume_token,case_sensitive,online,epoch
            FROM root ORDER BY id",
        )?;
        let rows = q.query_map([], |r| {
            Ok(Root {
                id: r.get(0)?,
                label: r.get(1)?,
                mount_path: r.get(2)?,
                volume_token: r.get(3)?,
                case_sensitive: r.get(4)?,
                online: r.get(5)?,
                epoch: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_live_locations(&self, root_id: &str) -> Result<Vec<Location>> {
        let mut q = self
            .conn()
            .prepare("SELECT * FROM location WHERE root_id=? AND live=1 ORDER BY relpath")?;
        let rows = q.query_map([root_id], Location::read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_revision(&self, id: &str) -> Result<Revision> {
        let mut stmt = self
            .conn()
            .prepare_cached("SELECT * FROM revision WHERE id=?1")?;
        Ok(stmt.query_row([id], Revision::read)?)
    }

    pub fn get_location(&self, id: &str) -> Result<Location> {
        let mut stmt = self
            .conn()
            .prepare_cached("SELECT * FROM location WHERE id=?1")?;
        Ok(stmt.query_row([id], Location::read)?)
    }

    fn availability(
        &self,
        id: &str,
        live: Option<bool>,
        missing: bool,
        denied: bool,
    ) -> Result<()> {
        let mut stmt = self.conn().prepare_cached(
            "UPDATE location SET live=coalesce(?1,live),missing=?2,permission_denied=?3 WHERE id=?4",
        )?;
        require_row(stmt.execute(params![live, missing, denied, id])?)
    }
    pub fn mark_location_deleted(&self, id: &str) -> Result<()> {
        self.availability(id, Some(false), false, false)
    }
    pub fn mark_location_missing(&self, id: &str) -> Result<()> {
        self.availability(id, None, true, false)
    }
    pub fn mark_location_permission_denied(&self, id: &str) -> Result<()> {
        self.availability(id, None, false, true)
    }
    pub fn revive_location(&self, id: &str) -> Result<()> {
        self.availability(id, Some(true), false, false)
    }

    /// A live occupant wins over file-key inference at an atomic save.
    pub fn observe(
        &self,
        root_id: &str,
        entry: &EntryInput,
        stat: &FileStat,
    ) -> Result<ObserveResult> {
        self.observe_inner(root_id, None, entry, stat)
    }

    /// A paired rename must match the source key. It may replace a live destination.
    pub fn observe_move(
        &self,
        root_id: &str,
        old_relpath: &[u8],
        entry: &EntryInput,
        stat: &FileStat,
    ) -> Result<ObserveResult> {
        self.observe_inner(root_id, Some(old_relpath), entry, stat)
    }

    /// Observe a batch of entries for one root inside a single SQLite transaction
    /// using cached prepared statements.
    pub fn observe_batch(
        &self,
        root_id: &str,
        items: &[(EntryInput, FileStat)],
    ) -> Result<Vec<ObserveResult>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.write()?;
        let sensitive: bool = tx
            .prepare_cached("SELECT case_sensitive FROM root WHERE id=?1")?
            .query_row([root_id], |r| r.get(0))?;
        let mut results = Vec::with_capacity(items.len());
        for (entry, stat) in items {
            results.push(observe_in_tx(&tx, root_id, sensitive, None, entry, stat)?);
        }
        tx.commit()?;
        Ok(results)
    }

    fn observe_inner(
        &self,
        root: &str,
        old: Option<&[u8]>,
        entry: &EntryInput,
        stat: &FileStat,
    ) -> Result<ObserveResult> {
        let tx = self.write()?;
        let sensitive: bool = tx
            .prepare_cached("SELECT case_sensitive FROM root WHERE id=?1")?
            .query_row([root], |r| r.get(0))?;
        let result = observe_in_tx(&tx, root, sensitive, old, entry, stat)?;
        tx.commit()?;
        Ok(result)
    }
}

struct ExistingLocation {
    id: LocationId,
    relpath: Vec<u8>,
    kind: String,
    fs_key: Option<Vec<u8>>,
    live: bool,
    missing: bool,
    permission_denied: bool,
    head_rev: Option<RevisionId>,
}

impl ExistingLocation {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            relpath: r.get(1)?,
            kind: r.get(2)?,
            fs_key: r.get(3)?,
            live: r.get(4)?,
            missing: r.get(5)?,
            permission_denied: r.get(6)?,
            head_rev: r.get(7)?,
        })
    }
}

struct HeadSummary {
    id: RevisionId,
    seq: i64,
    digest: Option<ContentDigest>,
    size_bytes: u64,
    mtime_ns: i64,
}

impl HeadSummary {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            seq: r.get(1)?,
            digest: r.get(2)?,
            size_bytes: r.get(3)?,
            mtime_ns: r.get(4)?,
        })
    }
}

fn observe_in_tx(
    tx: &Connection,
    root: &str,
    sensitive: bool,
    old: Option<&[u8]>,
    entry: &EntryInput,
    stat: &FileStat,
) -> Result<ObserveResult> {
    let existing = select_location(tx, root, old, entry)?;
    let key = match std::str::from_utf8(&entry.relpath) {
        Ok(s) => normalize(s, sensitive),
        Err(_) => normalize(&String::from_utf8_lossy(&entry.relpath), sensitive),
    };
    let name = key.rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, ext) = split_name(name);

    let Some(loc) = existing else {
        let location_id = new_id();
        let revision_id = new_id();
        tx.prepare_cached(
            "INSERT INTO location(id,root_id,relpath,search_key,stem,ext,kind,fs_key,live,head_rev)
             VALUES(?1,?2,?3,?4,?5,?6,coalesce(?7,'other'),?8,1,?9)",
        )?
        .execute(params![
            location_id,
            root,
            entry.relpath,
            key,
            stem,
            ext,
            entry.kind,
            entry.fs_key,
            revision_id
        ])?;
        insert_revision_with_id(tx, &revision_id, &location_id, 1, stat)?;
        return Ok(ObserveResult {
            revision_id,
            location_id,
            seq: 1,
            action: ObserveAction::Created,
        });
    };

    let key_changed = loc.fs_key != entry.fs_key;
    let init_action = if loc.relpath != entry.relpath {
        tx.prepare_cached(
            "INSERT INTO path_history(loc_id,old_relpath,new_relpath,observed_ns) VALUES(?1,?2,?3,?4)",
        )?
        .execute(params![loc.id, loc.relpath, entry.relpath, stat.observed_ns])?;
        ObserveAction::Moved
    } else if !loc.live || loc.missing || loc.permission_denied {
        ObserveAction::Reappeared
    } else {
        ObserveAction::Unchanged
    };
    let loc_meta_changed = init_action != ObserveAction::Unchanged
        || key_changed
        || entry.kind.as_ref().is_some_and(|k| k != &loc.kind);

    let head = if let Some(head_id) = &loc.head_rev {
        tx.prepare_cached("SELECT id,seq,digest,size_bytes,mtime_ns FROM revision WHERE id=?1")?
            .query_row([head_id], HeadSummary::read)
            .optional()?
    } else {
        tx.prepare_cached(
            "SELECT id,seq,digest,size_bytes,mtime_ns FROM revision WHERE loc=?1 ORDER BY seq DESC LIMIT 1",
        )?
        .query_row([&loc.id], HeadSummary::read)
        .optional()?
    };

    // Without a digest, only repeat identical stat observations.
    let unchanged = head.as_ref().is_some_and(|h| {
        h.size_bytes == stat.bytes
            && match &stat.digest {
                Some(d) => Some(d) == h.digest.as_ref(),
                None => !key_changed && h.mtime_ns == stat.mtime_ns,
            }
    });

    let mut action = init_action;
    let (revision_id, seq, rev_changed) = if let Some(h) = head.as_ref().filter(|_| unchanged) {
        (h.id.clone(), h.seq, loc.head_rev.as_deref() != Some(h.id.as_str()))
    } else {
        let seq = head.map_or(1, |h| h.seq + 1);
        if action == ObserveAction::Unchanged {
            action = ObserveAction::Overwritten;
        }
        let rev_id = new_id();
        insert_revision_with_id(tx, &rev_id, &loc.id, seq, stat)?;
        (rev_id, seq, true)
    };

    if loc_meta_changed {
        tx.prepare_cached(
            "UPDATE location SET relpath=?1,search_key=?2,stem=?3,ext=?4,kind=coalesce(?5,kind),
             fs_key=?6,live=1,missing=0,permission_denied=0,head_rev=?7 WHERE id=?8",
        )?
        .execute(params![
            entry.relpath,
            key,
            stem,
            ext,
            entry.kind,
            entry.fs_key,
            revision_id,
            loc.id
        ])?;
    } else if rev_changed {
        tx.prepare_cached("UPDATE location SET head_rev=?1 WHERE id=?2")?
            .execute(params![revision_id, loc.id])?;
    }

    Ok(ObserveResult {
        revision_id,
        location_id: loc.id,
        seq,
        action,
    })
}

fn select_location(
    db: &Connection,
    root: &str,
    old: Option<&[u8]>,
    entry: &EntryInput,
) -> Result<Option<ExistingLocation>> {
    const AT_PATH_SQL: &str =
        "SELECT id,relpath,kind,fs_key,live,missing,permission_denied,head_rev
         FROM location WHERE root_id=?1 AND relpath=?2 AND live=1";
    let at = |path: &[u8]| -> rusqlite::Result<Option<ExistingLocation>> {
        let mut q = db.prepare_cached(AT_PATH_SQL)?;
        q.query_row(params![root, path], ExistingLocation::read)
            .optional()
    };
    if let Some(path) = old {
        let source = at(path)?.ok_or(Error::Invalid("rename source absent"))?;
        if entry.fs_key != source.fs_key {
            return Err(Error::Invalid("rename key mismatch"));
        }
        if path != entry.relpath {
            db.prepare_cached("UPDATE location SET live=0 WHERE root_id=?1 AND relpath=?2 AND live=1")?
                .execute(params![root, entry.relpath])?;
        }
        return Ok(Some(source));
    }
    if let Some(loc) = at(&entry.relpath)? {
        return Ok(Some(loc));
    }
    if let Some(key) = &entry.fs_key {
        let mut q = db.prepare_cached(
            "SELECT id,relpath,kind,fs_key,live,missing,permission_denied,head_rev
             FROM location WHERE root_id=?1 AND fs_key=?2 AND live=1 LIMIT 2",
        )?;
        let mut rows = q.query_map(params![root, key], ExistingLocation::read)?;
        if let Some(loc) = rows.next().transpose()? {
            if rows.next().transpose()?.is_none() {
                return Ok(Some(loc));
            }
        }
    }
    // Only resurrect a tombstone automatically with matching identity evidence.
    let mut q = db.prepare_cached(
        "SELECT id,relpath,kind,fs_key,live,missing,permission_denied,head_rev
         FROM location WHERE root_id=?1 AND relpath=?2 AND live=0 AND fs_key IS ?3
         ORDER BY rowid DESC LIMIT 1",
    )?;
    Ok(q.query_row(
        params![root, entry.relpath, entry.fs_key],
        ExistingLocation::read,
    )
    .optional()?)
}

fn insert_revision_with_id(
    db: &Connection,
    id: &str,
    loc: &str,
    seq: i64,
    stat: &FileStat,
) -> Result<()> {
    if let Some(digest) = &stat.digest {
        let inserted = db
            .prepare_cached(
                "INSERT INTO content(digest,bytes) VALUES(?1,?2) ON CONFLICT(digest) DO NOTHING",
            )?
            .execute(params![digest, stat.bytes])?;
        if inserted == 0 {
            let bytes: u64 = db
                .prepare_cached("SELECT bytes FROM content WHERE digest=?1")?
                .query_row([digest], |r| r.get(0))?;
            if bytes != stat.bytes {
                return Err(Error::Invalid("inconsistent length for existing digest"));
            }
        }
    }
    db.prepare_cached(
        "INSERT INTO revision(id,loc,seq,digest,size_bytes,mtime_ns,observed_ns,metadata_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,coalesce(?8,'{}'))",
    )?
    .execute(params![
        id,
        loc,
        seq,
        stat.digest,
        stat.bytes,
        stat.mtime_ns,
        stat.observed_ns,
        stat.metadata_json
    ])?;
    Ok(())
}
