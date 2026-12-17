PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS root(
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL DEFAULT '',
  mount_path BLOB NOT NULL,
  volume_token TEXT NOT NULL,
  case_sensitive INTEGER NOT NULL DEFAULT 1 CHECK(case_sensitive IN (0,1)),
  online INTEGER NOT NULL CHECK(online IN (0,1)),
  epoch INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS location(
  id TEXT PRIMARY KEY,
  root_id TEXT NOT NULL REFERENCES root(id),
  relpath BLOB NOT NULL,
  search_key TEXT NOT NULL DEFAULT '',
  stem TEXT NOT NULL DEFAULT '',
  ext TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT 'other',
  fs_key BLOB,
  live INTEGER NOT NULL CHECK(live IN (0,1)),
  missing INTEGER NOT NULL DEFAULT 0 CHECK(missing IN (0,1)),
  permission_denied INTEGER NOT NULL DEFAULT 0 CHECK(permission_denied IN (0,1)),
  head_rev TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS occupied ON location(root_id, relpath) WHERE live = 1;
CREATE INDEX IF NOT EXISTS loc_fs_key ON location(root_id, fs_key) WHERE live = 1 AND fs_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS loc_search_key ON location(search_key) WHERE live = 1;
CREATE INDEX IF NOT EXISTS loc_stem ON location(stem) WHERE live = 1;
CREATE INDEX IF NOT EXISTS loc_live_stem_root ON location(live, stem, root_id);
CREATE INDEX IF NOT EXISTS loc_live_search_key_root ON location(live, search_key, root_id);
CREATE INDEX IF NOT EXISTS loc_head_rev ON location(head_rev, live, root_id);
CREATE INDEX IF NOT EXISTS retired ON location(root_id, relpath) WHERE live = 0;
CREATE TABLE IF NOT EXISTS content(
  digest TEXT PRIMARY KEY,
  bytes INTEGER NOT NULL CHECK(bytes >= 0)
);
CREATE TABLE IF NOT EXISTS revision(
  id TEXT PRIMARY KEY,
  loc TEXT NOT NULL REFERENCES location(id),
  seq INTEGER NOT NULL,
  digest TEXT REFERENCES content(digest),
  size_bytes INTEGER NOT NULL DEFAULT 0,
  mtime_ns INTEGER NOT NULL DEFAULT 0,
  observed_ns INTEGER NOT NULL,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  UNIQUE(loc, seq)
);
CREATE INDEX IF NOT EXISTS rev_loc_seq ON revision(loc, seq DESC);
CREATE VIEW IF NOT EXISTS head AS
  SELECT r.* FROM revision r WHERE NOT EXISTS (
    SELECT 1 FROM revision b WHERE b.loc = r.loc AND b.seq > r.seq
  );
CREATE VIEW IF NOT EXISTS live_head AS
  SELECT h.* FROM head h JOIN location l ON h.loc = l.id WHERE l.live = 1;
CREATE TABLE IF NOT EXISTS segment(
  id INTEGER PRIMARY KEY,
  rev TEXT NOT NULL REFERENCES revision(id) ON DELETE CASCADE,
  recipe TEXT NOT NULL,
  kind TEXT NOT NULL,
  locator TEXT NOT NULL,
  summary TEXT NOT NULL,
  metadata_json TEXT NOT NULL DEFAULT '{}',
  UNIQUE(rev, recipe, kind, locator)
);
CREATE INDEX IF NOT EXISTS seg_rev_recipe ON segment(rev, recipe);
CREATE VIRTUAL TABLE IF NOT EXISTS words USING fts5(
  summary,
  tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS addword AFTER INSERT ON segment BEGIN
  INSERT INTO words(rowid, summary) VALUES (new.id, new.summary);
END;
CREATE TRIGGER IF NOT EXISTS delword AFTER DELETE ON segment BEGIN
  DELETE FROM words WHERE rowid = old.id;
END;
CREATE TRIGGER IF NOT EXISTS immutable BEFORE UPDATE ON segment BEGIN
  SELECT RAISE(ABORT, 'replace segments');
END;
CREATE TABLE IF NOT EXISTS edge(
  id TEXT PRIMARY KEY,
  src TEXT NOT NULL REFERENCES revision(id) ON DELETE CASCADE,
  verb TEXT NOT NULL,
  target_loc TEXT REFERENCES location(id),
  target_rev TEXT REFERENCES revision(id),
  raw_ref TEXT,
  origin TEXT NOT NULL,
  evidence TEXT NOT NULL,
  anchor TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('recorded','inferred','manual','rejected')),
  CHECK(target_loc IS NOT NULL OR target_rev IS NOT NULL OR raw_ref IS NOT NULL),
  CHECK(target_loc IS NULL OR target_rev IS NULL)
);
CREATE INDEX IF NOT EXISTS incoming_loc ON edge(target_loc, status);
CREATE INDEX IF NOT EXISTS incoming_rev ON edge(target_rev, status);
CREATE INDEX IF NOT EXISTS outgoing ON edge(src, status);
CREATE TABLE IF NOT EXISTS job(
  rev TEXT REFERENCES revision(id) ON DELETE CASCADE,
  recipe TEXT,
  stage TEXT,
  state TEXT NOT NULL,
  lease_until INTEGER,
  attempt INTEGER NOT NULL DEFAULT 0,
  tries INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  PRIMARY KEY(rev, recipe, stage)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS path_history(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  loc_id TEXT NOT NULL REFERENCES location(id),
  old_relpath BLOB NOT NULL,
  new_relpath BLOB NOT NULL,
  observed_ns INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS grant_record(
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  roots_json TEXT NOT NULL,
  fields_json TEXT NOT NULL,
  allow_excerpts INTEGER NOT NULL DEFAULT 0,
  epoch INTEGER NOT NULL DEFAULT 1,
  revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),
  expires_ns INTEGER
);
CREATE TABLE IF NOT EXISTS manual_decision(
  id TEXT PRIMARY KEY,
  src_rev TEXT NOT NULL REFERENCES revision(id),
  target_id TEXT NOT NULL,
  relation TEXT NOT NULL,
  decision TEXT NOT NULL CHECK(decision IN ('pinned','rejected')),
  author TEXT NOT NULL,
  rationale TEXT NOT NULL DEFAULT '',
  created_ns INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS audio_features(
  digest TEXT PRIMARY KEY REFERENCES content(digest),
  sample_rate INTEGER NOT NULL,
  channels INTEGER NOT NULL,
  bit_depth INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  bpm REAL,
  musical_key TEXT,
  loudness_lufs REAL,
  peaks_json TEXT NOT NULL DEFAULT '[]',
  timbre_vec BLOB,
  semantic_vec BLOB,
  descriptors_json TEXT NOT NULL DEFAULT '{}',
  recipe_version TEXT NOT NULL DEFAULT 'dsp.v1'
);

-- A host intent persists before dispatch. A saved project and an unsaved
-- session snapshot occupy separate namespaces, even if IDs happen to match.
CREATE TABLE IF NOT EXISTS export_job(
  id TEXT PRIMARY KEY,
  project_rev TEXT REFERENCES revision(id),
  snapshot_id TEXT,
  root_id TEXT NOT NULL REFERENCES root(id),
  relpath BLOB NOT NULL,
  prior_rev TEXT REFERENCES revision(id),
  output_rev TEXT REFERENCES revision(id),
  edge_id TEXT REFERENCES edge(id),
  state TEXT NOT NULL CHECK(state IN ('pending','completed','canceled','conflict')),
  CHECK((project_rev IS NULL) <> (snapshot_id IS NULL))
);
CREATE INDEX IF NOT EXISTS export_path ON export_job(root_id,relpath,state);

CREATE TABLE IF NOT EXISTS neural_embedding(
  digest TEXT NOT NULL REFERENCES content(digest) ON DELETE CASCADE,
  space_id TEXT NOT NULL,
  window_idx INTEGER NOT NULL DEFAULT 0,
  start_ms INTEGER NOT NULL DEFAULT 0,
  end_ms INTEGER NOT NULL DEFAULT 0,
  dim INTEGER NOT NULL,
  vec BLOB NOT NULL,
  PRIMARY KEY(digest, space_id, window_idx)
);
CREATE INDEX IF NOT EXISTS idx_neural_emb_space ON neural_embedding(space_id, digest);
