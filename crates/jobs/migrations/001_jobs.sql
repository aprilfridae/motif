CREATE TABLE IF NOT EXISTS job_queue (
    rev TEXT NOT NULL,
    recipe TEXT NOT NULL,
    stage TEXT NOT NULL,
    priority INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','leased','done','quarantined')),
    worker_id TEXT,
    lease_id TEXT,
    lease_until_ms INTEGER,
    attempt INTEGER NOT NULL DEFAULT 0,
    cancel_gen INTEGER NOT NULL DEFAULT 0,
    max_tries INTEGER NOT NULL CHECK(max_tries > 0),
    tries INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    error TEXT,
    PRIMARY KEY(rev, recipe, stage)
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS job_expiry ON job_queue(lease_until_ms)
    WHERE state='leased';
CREATE INDEX IF NOT EXISTS worker_leases ON job_queue(worker_id)
    WHERE state='leased';
CREATE INDEX IF NOT EXISTS pending_stages ON job_queue(stage)
    WHERE state='queued';

-- A revision belongs to one location even after it stops being the head.
CREATE TABLE IF NOT EXISTS rev_owner (
    rev TEXT PRIMARY KEY,
    loc_id TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS rev_state (
    loc_id TEXT PRIMARY KEY,
    head_rev TEXT NOT NULL UNIQUE,
    grant_epoch INTEGER NOT NULL DEFAULT 1,
    revoked INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS published_output (
    rev TEXT NOT NULL,
    recipe TEXT NOT NULL,
    stage TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    artifact_path TEXT,
    published_ms INTEGER NOT NULL,
    PRIMARY KEY(rev, recipe, stage)
);

CREATE INDEX IF NOT EXISTS published_artifacts ON published_output(artifact_path)
    WHERE artifact_path IS NOT NULL;
