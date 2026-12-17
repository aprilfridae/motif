"""Run with Python 3.11+ with SQLite FTS5. This is a catalog contract example."""
from pathlib import Path
import sqlite3
c=sqlite3.connect(':memory:')
c.executescript(Path(__file__).with_name('catalog.sql').read_text())
one=lambda q,*v:c.execute(q,v).fetchall()
c.executescript("""
INSERT INTO root VALUES ('ssd','volume1',1,1),('usb','volume2',1,1);
INSERT INTO location VALUES ('p','ssd','north.flp',1,1),('s','usb','hat.wav',2,1),('c','ssd','hat-copy.wav',3,1),('o','ssd','out.wav',4,1);
INSERT INTO content VALUES ('same',5),('song',10),('mix',20);
INSERT INTO revision VALUES ('p1','p',1,'song',1),('s1','s',1,'same',1),('c1','c',1,'same',1),('o1','o',1,'mix',1);
INSERT INTO edge VALUES ('e1','p1','references','s',NULL,'hat.wav','reader','channel 6','ch6','recorded'),
 ('e2','o1','exported_from',NULL,'p1',NULL,'adapter','job id 42','all','recorded'),
 ('e3','o1','similar_to',NULL,'c1',NULL,'model','cosine','all','inferred');
INSERT INTO segment VALUES(1,'s1','asr','words','12s','leave before the morning');
INSERT OR IGNORE INTO job(rev,recipe,stage,state) VALUES ('s1','asr','words','queued'),('s1','asr','words','queued');
""")
q="""SELECT src,online,relpath FROM edge JOIN location ON location.id=target_loc
 JOIN root ON root.id=root_id JOIN live_head h ON src=h.id WHERE target_loc=? AND status='recorded'"""
assert one(q,'s')==[('p1',1,'hat.wav')] and not one(q,'c')
assert one('SELECT count(*) FROM job')==[(1,)]
assert one("SELECT rowid FROM words WHERE words MATCH ?",'"before the morning"')==[(1,)]
one("UPDATE location SET relpath='moved/hat.wav' WHERE id='s'")
one("UPDATE root SET online=0 WHERE id='usb'")
assert one(q,'s')==[('p1',0,'moved/hat.wav')]
assert one("SELECT raw_ref FROM edge WHERE id='e1'")==[('hat.wav',)]
one("UPDATE location SET live=0 WHERE id='p'")
assert not one(q,'s')
assert one("SELECT target_rev FROM edge WHERE src='o1' AND status='recorded'")==[('p1',)]
one("UPDATE location SET live=1 WHERE id='p'")
assert one(q,'s')==[('p1',0,'moved/hat.wav')]
one("INSERT INTO revision VALUES('p2','p',2,NULL,2)")
assert not one(q,'s')
assert one("SELECT target_rev FROM edge WHERE src='o1' AND status='recorded'")==[('p1',)]
one("DELETE FROM segment WHERE id=1")
assert not one("SELECT rowid FROM words WHERE words MATCH 'morning'")
assert not one('PRAGMA foreign_key_check')
print('PASS: separate copies, retries, phrase, move, offline, deleted source, original reference, supersession, export, FTS delete, foreign keys',sqlite3.sqlite_version)
