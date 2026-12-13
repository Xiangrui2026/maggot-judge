-- One SQLite database per Judge service. PDF snapshots and state commit together.
CREATE TABLE exams (
 id TEXT PRIMARY KEY, owner TEXT NOT NULL, author TEXT NOT NULL,
 settings TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('analyzing','failed','draft','published')),
 created INTEGER NOT NULL, version INTEGER NOT NULL DEFAULT 1,
 paper_source TEXT NOT NULL, key_source TEXT NOT NULL, error TEXT
);
CREATE INDEX owned ON exams(owner,created);
CREATE TABLE questions (
 exam TEXT NOT NULL REFERENCES exams ON DELETE CASCADE, number INTEGER NOT NULL,
 item TEXT NOT NULL, PRIMARY KEY(exam,number)
);
CREATE TABLE attempts (
 id TEXT PRIMARY KEY, exam TEXT NOT NULL REFERENCES exams ON DELETE RESTRICT,
 student TEXT NOT NULL, name TEXT NOT NULL, imported INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('running','paused','queued','review','failed','graded')),
 started INTEGER NOT NULL, deadline INTEGER NOT NULL, paused_at INTEGER,
 submitted INTEGER, answers TEXT NOT NULL DEFAULT '{}', has_sheet BOOLEAN NOT NULL DEFAULT 0,
 objective INTEGER, proposed TEXT, reviewed TEXT, score INTEGER, error TEXT,
 version INTEGER NOT NULL DEFAULT 1, UNIQUE(exam,student)
);
CREATE INDEX history ON attempts(student,started);
CREATE INDEX ranking ON attempts(exam,state,score DESC);
CREATE INDEX expiry ON attempts(state,deadline);
CREATE TABLE documents (
 exam TEXT NOT NULL REFERENCES exams ON DELETE CASCADE, slot TEXT NOT NULL, pdf BLOB NOT NULL,
 PRIMARY KEY(exam,slot)
);
-- Single durable consumer. A job is removed only in the same transaction as its result.
CREATE TABLE jobs (
 seq INTEGER PRIMARY KEY AUTOINCREMENT, exam TEXT NOT NULL REFERENCES exams ON DELETE CASCADE,
 target TEXT UNIQUE NOT NULL, tries INTEGER NOT NULL DEFAULT 0, due INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE reviews (
 id INTEGER PRIMARY KEY, attempt TEXT NOT NULL REFERENCES attempts,
 teacher TEXT NOT NULL, saved INTEGER NOT NULL, answers TEXT NOT NULL, marks TEXT NOT NULL, score INTEGER NOT NULL
);
CREATE TABLE sessions (digest TEXT PRIMARY KEY, subject TEXT NOT NULL, sid TEXT NOT NULL, expires INTEGER NOT NULL);
CREATE INDEX session_expiry ON sessions(expires);
