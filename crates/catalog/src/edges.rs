//! Revision-owned relationships. Path resolution never changes the reader's raw evidence.
use crate::{new_id, require_row, Catalog, Error, Result, RootId};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct EdgeInput<'a> {
    pub src: &'a str,
    pub verb: &'a str,
    pub target_loc: Option<&'a str>,
    pub target_rev: Option<&'a str>,
    pub raw_ref: Option<&'a str>,
    pub origin: &'a str,
    pub evidence: &'a str,
    pub anchor: &'a str,
    pub status: &'a str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub id: String,
    pub src: String,
    pub verb: String,
    pub target_loc: Option<String>,
    pub target_rev: Option<String>,
    pub raw_ref: Option<String>,
    pub origin: String,
    pub evidence: String,
    pub anchor: String,
    pub status: String,
    /// Both endpoint volumes are online. Unresolved references have no target volume.
    pub online: bool,
    pub source_online: bool,
    pub target_online: Option<bool>,
}

pub struct ManualDecision<'a> {
    pub src_rev: &'a str,
    pub target_id: &'a str,
    pub relation: &'a str,
    pub decision: &'a str,
    pub author: &'a str,
    pub rationale: &'a str,
    pub created_ns: i64,
}

pub(crate) fn insert_edge(db: &Connection, e: &EdgeInput<'_>) -> Result<String> {
    let id = new_id();
    db.prepare_cached(
        "INSERT INTO edge(id,src,verb,target_loc,target_rev,raw_ref,origin,evidence,anchor,status)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
    )?
    .execute(params![
        id,
        e.src,
        e.verb,
        e.target_loc,
        e.target_rev,
        e.raw_ref,
        e.origin,
        e.evidence,
        e.anchor,
        e.status
    ])?;
    Ok(id)
}

impl Catalog {
    pub fn record_edge(&self, e: &EdgeInput<'_>) -> Result<String> {
        if e.verb == "exported_from" && e.status == "recorded" {
            return Err(Error::Invalid(
                "recorded exports require a completed receipt",
            ));
        }
        insert_edge(self.conn(), e)
    }

    /// Restrict live backlinks to current source heads. A historical revision
    /// can still be the explicit target of a live export.
    pub fn incoming_edges(
        &self,
        target_loc_or_rev: &str,
        live_only: bool,
        allowed_roots: &[RootId],
    ) -> Result<Vec<Edge>> {
        self.edges(target_loc_or_rev, true, live_only, allowed_roots)
    }

    pub fn outgoing_edges(&self, src_rev: &str, allowed_roots: &[RootId]) -> Result<Vec<Edge>> {
        self.edges(src_rev, false, false, allowed_roots)
    }

    fn edges(&self, id: &str, incoming: bool, live: bool, roots: &[RootId]) -> Result<Vec<Edge>> {
        if roots.is_empty() {
            return Ok(vec![]);
        }
        let sql = match (incoming, live) {
            (true, true) => {
                "WITH scope AS (SELECT value FROM json_each(?2))
                SELECT e.id,e.src,e.verb,e.target_loc,e.target_rev,e.raw_ref,e.origin,
                       e.evidence,e.anchor,e.status,sr.online,tr.online
                FROM edge e
                JOIN location sl ON sl.head_rev=e.src AND sl.live=1
                JOIN root sr ON sr.id=sl.root_id
                LEFT JOIN revision t ON t.id=e.target_rev
                LEFT JOIN location tl ON tl.id=coalesce(e.target_loc,t.loc)
                LEFT JOIN root tr ON tr.id=tl.root_id
                WHERE (e.target_loc=?1 OR e.target_rev=?1) AND sl.root_id IN scope
                AND ((e.target_loc IS NULL AND e.target_rev IS NULL) OR tl.root_id IN scope)
                ORDER BY e.id"
            }
            (true, false) => {
                "WITH scope AS (SELECT value FROM json_each(?2))
                SELECT e.id,e.src,e.verb,e.target_loc,e.target_rev,e.raw_ref,e.origin,
                       e.evidence,e.anchor,e.status,sr.online,tr.online
                FROM edge e
                JOIN revision s ON s.id=e.src
                JOIN location sl ON sl.id=s.loc
                JOIN root sr ON sr.id=sl.root_id
                LEFT JOIN revision t ON t.id=e.target_rev
                LEFT JOIN location tl ON tl.id=coalesce(e.target_loc,t.loc)
                LEFT JOIN root tr ON tr.id=tl.root_id
                WHERE (e.target_loc=?1 OR e.target_rev=?1) AND sl.root_id IN scope
                AND ((e.target_loc IS NULL AND e.target_rev IS NULL) OR tl.root_id IN scope)
                ORDER BY e.id"
            }
            (false, true) => {
                "WITH scope AS (SELECT value FROM json_each(?2))
                SELECT e.id,e.src,e.verb,e.target_loc,e.target_rev,e.raw_ref,e.origin,
                       e.evidence,e.anchor,e.status,sr.online,tr.online
                FROM edge e
                JOIN location sl ON sl.head_rev=e.src AND sl.live=1
                JOIN root sr ON sr.id=sl.root_id
                LEFT JOIN revision t ON t.id=e.target_rev
                LEFT JOIN location tl ON tl.id=coalesce(e.target_loc,t.loc)
                LEFT JOIN root tr ON tr.id=tl.root_id
                WHERE e.src=?1 AND sl.root_id IN scope
                AND ((e.target_loc IS NULL AND e.target_rev IS NULL) OR tl.root_id IN scope)
                ORDER BY e.id"
            }
            (false, false) => {
                "WITH scope AS (SELECT value FROM json_each(?2))
                SELECT e.id,e.src,e.verb,e.target_loc,e.target_rev,e.raw_ref,e.origin,
                       e.evidence,e.anchor,e.status,sr.online,tr.online
                FROM edge e
                JOIN revision s ON s.id=e.src
                JOIN location sl ON sl.id=s.loc
                JOIN root sr ON sr.id=sl.root_id
                LEFT JOIN revision t ON t.id=e.target_rev
                LEFT JOIN location tl ON tl.id=coalesce(e.target_loc,t.loc)
                LEFT JOIN root tr ON tr.id=tl.root_id
                WHERE e.src=?1 AND sl.root_id IN scope
                AND ((e.target_loc IS NULL AND e.target_rev IS NULL) OR tl.root_id IN scope)
                ORDER BY e.id"
            }
        };
        let mut q = self.conn().prepare_cached(sql)?;
        let rows = q.query_map(params![id, serde_json::to_string(roots)?], |r| {
            let source_online: bool = r.get(10)?;
            let target_online: Option<bool> = r.get(11)?;
            Ok(Edge {
                id: r.get(0)?,
                src: r.get(1)?,
                verb: r.get(2)?,
                target_loc: r.get(3)?,
                target_rev: r.get(4)?,
                raw_ref: r.get(5)?,
                origin: r.get(6)?,
                evidence: r.get(7)?,
                anchor: r.get(8)?,
                status: r.get(9)?,
                online: source_online && target_online.unwrap_or(true),
                source_online,
                target_online,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_manual_decision(&self, d: &ManualDecision<'_>) -> Result<String> {
        let id = new_id();
        self.conn().execute(
            "INSERT INTO manual_decision(id,src_rev,target_id,relation,decision,
            author,rationale,created_ns)
            VALUES(?,?,?,?,?,?,?,?)",
            params![
                id,
                d.src_rev,
                d.target_id,
                d.relation,
                d.decision,
                d.author,
                d.rationale,
                d.created_ns
            ],
        )?;
        Ok(id)
    }

    /// Attach a caller-verified location to a previously unresolved reader edge.
    pub fn resolve_raw_ref(&self, edge_id: &str, location_id: &str) -> Result<()> {
        require_row(self.conn().execute(
            "UPDATE edge SET target_loc=? WHERE id=? AND raw_ref IS NOT NULL
            AND target_loc IS NULL AND target_rev IS NULL AND verb<>'exported_from'",
            params![location_id, edge_id],
        )?)
    }
}
