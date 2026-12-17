use super::*;
use std::{
    env,
    process::{self, Command},
};

fn budget() -> WorkerBudget {
    WorkerBudget {
        max_jobs: 1,
        allowed_stages: vec!["preview".into()],
        lease_ttl_ms: 5,
    }
}

fn batch(dir: &Path) -> PublishBatch {
    let temp = dir.join("artifact.tmp");
    fs::write(&temp, b"complete").unwrap();
    PublishBatch {
        temp_artifact_path: Some(temp),
        final_artifact_path: Some(dir.join("artifact")),
        ..Default::default()
    }
}

#[test]
fn stale_publish_forced_stops() {
    if let (Some(marker), Some(path)) =
        (env::var_os("JOBS_CRASH_AT"), env::var_os("JOBS_CRASH_DIR"))
    {
        let dir = PathBuf::from(path);
        let db = JobStore::open(dir.join("queue.db")).unwrap();
        db.advance_revision("loc", "r").unwrap();
        db.enqueue("r", "v", "preview", 2, 0).unwrap();
        let lease = db.claim("A", &budget(), 0).unwrap().pop().unwrap();
        let batch = batch(&dir.join("files"));
        db.publish_inner(&lease, &batch, 1, |point| {
            // Terminate without dropping the transaction or closing SQLite.
            if point == marker {
                process::exit(71);
            }
        })
        .unwrap();
        panic!("missing boundary {marker:?}");
    }
    for point in [
        "begin",
        "validated",
        "payload",
        "opened",
        "synced",
        "renamed",
        "directory",
        "done",
        "output",
        "committed",
    ] {
        for _ in 0..10 {
            let dir = tempfile::tempdir().unwrap();
            let files = dir.path().join("files");
            fs::create_dir(&files).unwrap();
            let result = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "lease::recovery::stale_publish_forced_stops",
                    "--nocapture",
                ])
                .env("JOBS_CRASH_AT", point)
                .env("JOBS_CRASH_DIR", dir.path())
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(71), "{point}: {result:?}");
            let db = JobStore::open(dir.path().join("queue.db")).unwrap();
            let committed = point == "committed";
            assert_eq!(
                db.list_visible_outputs().unwrap().len(),
                usize::from(committed),
                "{point}"
            );
            assert_eq!(
                db.sweep_orphans(&files, i64::MAX).unwrap(),
                usize::from(!committed)
            );
            let retry = db.claim("B", &budget(), 6).unwrap();
            if committed {
                assert!(retry.is_empty());
            } else {
                assert_eq!(retry[0].attempt, 2);
                assert_eq!(
                    db.publish(&retry[0], &batch(&files), 7).unwrap(),
                    PublishOutcome::Published
                );
            }
            let rows = db.list_visible_outputs().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(
                fs::read(rows[0].artifact_path.as_ref().unwrap()).unwrap(),
                b"complete"
            );
            assert_eq!(files.read_dir().unwrap().count(), 1);
        }
    }
}
