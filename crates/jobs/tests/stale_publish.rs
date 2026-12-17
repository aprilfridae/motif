use jobs::{JobStore, Lease, PublishBatch, PublishOutcome::*, WorkerBudget};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::Barrier,
    thread,
};

fn budget() -> WorkerBudget {
    WorkerBudget {
        max_jobs: 1,
        allowed_stages: vec!["preview".into()],
        lease_ttl_ms: 10,
    }
}

fn start(store: &JobStore, rev: &str, worker: &str, now: i64) -> Lease {
    store.advance_revision("loc", rev).unwrap();
    assert!(store.enqueue(rev, "v1", "preview", 2, now).unwrap());
    assert!(!store.enqueue(rev, "v1", "preview", 3, now).unwrap());
    store.claim(worker, &budget(), now).unwrap().pop().unwrap()
}

fn artifact(dir: &Path, rev: &str) -> PublishBatch {
    let path = dir.join(format!("{rev}.tmp"));
    fs::write(&path, rev).unwrap();
    PublishBatch {
        payload_json: format!(r#"{{"rev":"{rev}"}}"#),
        temp_artifact_path: Some(path),
        final_artifact_path: Some(dir.join(rev)),
    }
}

#[test]
fn stale_publish() {
    if let Some(root) = env::var_os("JOBS_INTERRUPTED_WRITER") {
        let dir = PathBuf::from(root);
        let db = JobStore::open(dir.join("jobs.db")).unwrap();
        let lease = start(&db, "r1", "A", 0);
        fs::write(dir.join("lease"), serde_json::to_vec(&lease).unwrap()).unwrap();
        let mut file = fs::File::create(dir.join("r1.tmp")).unwrap();
        file.write_all(b"partial").unwrap();
        process::exit(72);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.db");
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", "stale_publish", "--nocapture"])
        .env("JOBS_INTERRUPTED_WRITER", dir.path())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(72), "{result:?}");
    let lease: Lease =
        serde_json::from_slice(&fs::read(dir.path().join("lease")).unwrap()).unwrap();
    let batch = PublishBatch {
        temp_artifact_path: Some(dir.path().join("r1.tmp")),
        final_artifact_path: Some(dir.path().join("r1")),
        ..Default::default()
    };
    assert_eq!(fs::read(dir.path().join("r1.tmp")).unwrap(), b"partial");
    let a = JobStore::open(&path).unwrap();
    let b = JobStore::open(&path).unwrap();
    let next = start(&b, "r2", "B", 3);
    assert_eq!(
        b.publish(&next, &artifact(dir.path(), "r2"), 4).unwrap(),
        Published
    );
    assert_eq!(a.publish(&lease, &batch, 5).unwrap(), RejectedStaleRevision);
    assert!(!dir.path().join("r1.tmp").exists());
    assert!(!dir.path().join("r1").exists());
    let rows = a.list_visible_outputs().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rev, "r2");
    assert_eq!(
        fs::read_to_string(rows[0].artifact_path.as_ref().unwrap()).unwrap(),
        "r2"
    );
    b.advance_revision("loc", "r3").unwrap();
    assert!(a.list_visible_outputs().unwrap().is_empty());
}

#[test]
fn revocation_hides_previous_outputs_and_cancels_live_work() {
    let dir = tempfile::tempdir().unwrap();
    let db = JobStore::open_in_memory().unwrap();
    let first = start(&db, "r", "A", 0);
    db.publish(&first, &PublishBatch::default(), 1).unwrap();
    db.enqueue("r", "v2", "preview", 3, 2).unwrap();
    let second = db.claim("B", &budget(), 2).unwrap().pop().unwrap();
    db.revoke_root_or_loc("loc").unwrap();
    db.advance_revision("loc", "r").unwrap();
    assert!(db.renew(&second, 2, 3).is_err());
    assert_eq!(
        db.publish(&second, &artifact(dir.path(), "r"), 3).unwrap(),
        RejectedCancelledOrRevoked
    );
    assert!(!dir.path().join("r.tmp").exists());
    assert!(db.list_visible_outputs().unwrap().is_empty());
    assert!(db.claim("C", &budget(), 50).unwrap().is_empty());
}

#[test]
fn renew_reclaim_and_quarantine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = JobStore::open(&path).unwrap();
    let first = start(&db, "r", "A", 0);
    let renewed = db.renew(&first, 5, 9).unwrap();
    assert_eq!(renewed.lease_until_ms, 15);
    assert!(db.claim("B", &budget(), 15).unwrap().is_empty());
    let batch = artifact(dir.path(), "expired");
    assert_eq!(
        db.publish(&first, &batch, 16).unwrap(),
        RejectedExpiredLease
    );
    assert!(!dir.path().join("expired.tmp").exists());
    let second = db.claim("B", &budget(), 16).unwrap().pop().unwrap();
    assert_eq!(second.attempt, 2);
    assert_ne!(first.lease_id, second.lease_id);
    assert_eq!(
        db.publish(&first, &PublishBatch::default(), 17).unwrap(),
        RejectedSupersededAttempt
    );
    assert!(db.renew(&first, 10, 17).is_err());
    assert!(db.claim("C", &budget(), 27).unwrap().is_empty());
    let state: String = rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT state FROM job_queue WHERE tries=2", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(state, "quarantined");
}

#[test]
fn budgets_include_outstanding_leases_and_aging_prevents_starvation() {
    let db = JobStore::open_in_memory().unwrap();
    db.advance_revision("loc", "r").unwrap();
    for stage in ["ocr", "preview", "names", "low_cost_preview", "query"] {
        db.enqueue(
            "r",
            "v",
            stage,
            3,
            if stage == "ocr" { 0 } else { 1_000_000 },
        )
        .unwrap();
    }
    let mut b = budget();
    b.allowed_stages = vec![];
    assert!(db.claim("A", &b, 1_000_000).unwrap().is_empty());
    b.allowed_stages = ["ocr", "names", "low_cost_preview", "preview"]
        .map(String::from)
        .to_vec();
    assert_eq!(db.claim("A", &b, 1_000_000).unwrap()[0].stage, "ocr");
    assert!(db.claim("A", &b, 1_000_000).unwrap().is_empty());
    b.max_jobs = 4;
    let leases = db.claim("A", &b, 1_000_000).unwrap();
    assert_eq!(
        leases.iter().map(|l| l.stage.as_str()).collect::<Vec<_>>(),
        ["preview", "names", "low_cost_preview"]
    );
}

#[test]
fn cancellation_survives_revision_round_trip() {
    let db = JobStore::open_in_memory().unwrap();
    let old = start(&db, "r", "A", 0);
    db.advance_revision("loc", "other").unwrap();
    db.advance_revision("loc", "r").unwrap();
    assert_eq!(
        db.publish(&old, &PublishBatch::default(), 2).unwrap(),
        RejectedCancelledOrRevoked
    );
}

#[test]
fn competing_claims_have_one_winner() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobs.db");
    let a = JobStore::open(&path).unwrap();
    let b = JobStore::open(&path).unwrap();
    a.advance_revision("loc", "r").unwrap();
    a.enqueue("r", "v", "preview", 2, 0).unwrap();
    let ready = Barrier::new(2);
    let counts = thread::scope(|s| {
        let gate = &ready;
        let left = s.spawn(move || {
            gate.wait();
            a.claim("A", &budget(), 0).unwrap().len()
        });
        let right = s.spawn(move || {
            gate.wait();
            b.claim("B", &budget(), 0).unwrap().len()
        });
        left.join().unwrap() + right.join().unwrap()
    });
    assert_eq!(counts, 1);
}

#[test]
fn cannot_overwrite_committed_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let db = JobStore::open_in_memory().unwrap();
    let l = start(&db, "r", "A", 0);
    let batch = artifact(dir.path(), "first");
    assert_eq!(db.publish(&l, &batch, 10).unwrap(), Published);
    db.enqueue("r", "v2", "preview", 2, 10).unwrap();
    let second = db.claim("B", &budget(), 10).unwrap().pop().unwrap();
    let mut other = artifact(dir.path(), "second");
    other.final_artifact_path = batch.final_artifact_path.clone();
    assert!(db.publish(&second, &other, 11).is_err());
    assert_eq!(db.list_visible_outputs().unwrap().len(), 1);
    assert_eq!(fs::read(dir.path().join("first")).unwrap(), b"first");
    let stale = PublishBatch {
        temp_artifact_path: batch.final_artifact_path.clone(),
        ..Default::default()
    };
    assert_eq!(
        db.publish(&l, &stale, 11).unwrap(),
        RejectedSupersededAttempt
    );
    assert!(dir.path().join("first").exists());
}
