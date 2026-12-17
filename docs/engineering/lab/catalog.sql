PRAGMA foreign_keys=ON;
CREATE TABLE root(id TEXT PRIMARY KEY,volume_token TEXT NOT NULL,online INTEGER NOT NULL CHECK(online IN (0,1)),epoch INTEGER NOT NULL);
CREATE TABLE location(id TEXT PRIMARY KEY,root_id TEXT NOT NULL REFERENCES root,relpath BLOB NOT NULL,fs_key BLOB,live INTEGER NOT NULL CHECK(live IN(0,1)));
CREATE UNIQUE INDEX occupied ON location(root_id,relpath) WHERE live=1;
CREATE TABLE content(digest TEXT PRIMARY KEY,bytes INTEGER NOT NULL CHECK(bytes>=0));
CREATE TABLE revision(id TEXT PRIMARY KEY,loc TEXT NOT NULL REFERENCES location,seq INTEGER NOT NULL,
 digest TEXT REFERENCES content,observed_ns INTEGER NOT NULL, UNIQUE(loc,seq));
CREATE VIEW head AS SELECT r.* FROM revision r WHERE NOT EXISTS
 (SELECT 1 FROM revision b WHERE b.loc=r.loc AND b.seq>r.seq);
CREATE TABLE segment(id INTEGER PRIMARY KEY,rev TEXT NOT NULL REFERENCES revision ON DELETE CASCADE,
 recipe TEXT NOT NULL,kind TEXT NOT NULL,locator TEXT NOT NULL,summary TEXT NOT NULL,UNIQUE(rev,recipe,kind,locator));
CREATE VIRTUAL TABLE words USING fts5(summary,tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER addword AFTER INSERT ON segment BEGIN INSERT INTO words(rowid,summary) VALUES(new.id,new.summary); END;
CREATE TRIGGER delword AFTER DELETE ON segment BEGIN DELETE FROM words WHERE rowid=old.id; END;
CREATE TRIGGER immutable BEFORE UPDATE ON segment BEGIN SELECT RAISE(ABORT,'replace segments'); END;
CREATE TABLE edge(id TEXT PRIMARY KEY,src TEXT NOT NULL REFERENCES revision ON DELETE CASCADE,verb TEXT NOT NULL,
 target_loc TEXT REFERENCES location, target_rev TEXT REFERENCES revision,
 raw_ref TEXT, origin TEXT NOT NULL, evidence TEXT NOT NULL, anchor TEXT NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('recorded','inferred','manual','rejected')),
 CHECK(target_loc IS NOT NULL OR target_rev IS NOT NULL OR raw_ref IS NOT NULL),
 CHECK(target_loc IS NULL OR target_rev IS NULL));
CREATE INDEX incoming_loc ON edge(target_loc,status);
CREATE INDEX incoming_rev ON edge(target_rev,status);
CREATE INDEX outgoing ON edge(src,status);
CREATE TABLE job(rev TEXT REFERENCES revision ON DELETE CASCADE,recipe TEXT,stage TEXT,state TEXT NOT NULL,
 lease_until INTEGER,tries INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(rev,recipe,stage)) WITHOUT ROWID;
CREATE VIEW live_head AS SELECT h.* FROM head h JOIN location l ON h.loc=l.id WHERE l.live=1;
