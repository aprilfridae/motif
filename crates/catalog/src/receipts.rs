//! Two-phase host export receipts. Dispatch intent alone is never provenance.
use crate::{edges::insert_edge, new_id, require_row, Catalog, EdgeInput, Error, Result};
use rusqlite::params;

#[derive(Debug, Clone, Copy)]
pub enum ExportSource<'a> {
    /// The exact clean project revision selected before dispatch.
    Project(&'a str),
    /// An immutable unsaved snapshot ID supplied by the host.
    Snapshot(&'a str),
}

impl Catalog {
    /// Capture the destination's old head before launching the host job.
    /// Concurrent jobs for one output are ambiguous and cannot publish.
    pub fn begin_export_job(
        &self,
        source: ExportSource<'_>,
        root: &str,
        relpath: &[u8],
    ) -> Result<String> {
        let (project, snapshot) = match source {
            ExportSource::Project(id) => (Some(id), None),
            ExportSource::Snapshot("") => return Err(Error::Invalid("empty snapshot id")),
            ExportSource::Snapshot(id) => (None, Some(id)),
        };
        let id = new_id();
        let tx = self.write()?;
        let conflicts = tx.execute(
            "UPDATE export_job SET state='conflict' WHERE root_id=? AND relpath=?
            AND state IN ('pending','conflict')",
            params![root, relpath],
        )?;
        let state = if conflicts > 0 { "conflict" } else { "pending" };
        tx.execute(
            "INSERT INTO export_job(id,project_rev,snapshot_id,root_id,relpath,prior_rev,state)
            VALUES(?1,?2,?3,?4,?5,(SELECT h.id FROM location l JOIN head h ON h.loc=l.id
            WHERE l.root_id=?4 AND l.relpath=?5 AND l.live=1),?6)",
            params![id, project, snapshot, root, relpath, state],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// The host must attest job-specific success and stable reads. Additionally
    /// require a different, hashed live head at the intended destination.
    /// Replaying a successful completion returns its original edge ID.
    pub fn complete_export_job(
        &self,
        job: &str,
        output_rev: &str,
        verified: bool,
    ) -> Result<String> {
        if !verified {
            return Err(Error::Invalid("unverified export"));
        }
        let tx = self.write()?;
        let (project, snapshot, state, output, edge) = tx.query_row(
            "SELECT project_rev,snapshot_id,state,output_rev,edge_id FROM export_job WHERE id=?",
            [job],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )?;
        if state == "completed" && output.as_deref() == Some(output_rev) {
            return edge.ok_or(Error::Invalid("receipt missing edge"));
        }
        if state != "pending" {
            return Err(Error::Invalid("export job is not pending"));
        }
        let sql = "SELECT EXISTS(
            SELECT 1 FROM export_job j JOIN location l ON l.root_id=j.root_id AND l.relpath=j.relpath
            JOIN live_head h ON h.loc=l.id JOIN root r ON r.id=l.root_id
            WHERE j.id=? AND h.id=? AND h.id IS NOT j.prior_rev AND h.id IS NOT j.project_rev
            AND h.digest IS NOT NULL AND h.digest<>'' AND l.missing=0 AND l.permission_denied=0 AND r.online=1
        )";
        let matches: bool = tx.query_row(sql, params![job, output_rev], |r| r.get(0))?;
        if !matches {
            return Err(Error::Invalid(
                "expected a new verified output at the export path",
            ));
        }
        let raw = snapshot.map(|s| format!("snapshot:{s}"));
        let id = insert_edge(
            &tx,
            &EdgeInput {
                src: output_rev,
                verb: "exported_from",
                target_loc: None,
                target_rev: project.as_deref(),
                raw_ref: raw.as_deref(),
                origin: "adapter",
                evidence: job,
                anchor: "all",
                status: "recorded",
            },
        )?;
        tx.execute(
            "UPDATE export_job SET output_rev=?,edge_id=?,state='completed' WHERE id=?",
            params![output_rev, id, job],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn cancel_export_job(&self, job: &str) -> Result<()> {
        require_row(self.conn().execute(
            "UPDATE export_job SET state='canceled' WHERE id=? AND state<>'completed'",
            [job],
        )?)
    }
}
