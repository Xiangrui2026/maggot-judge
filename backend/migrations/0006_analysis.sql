-- Temporary, owner-scoped progress for a single paper. A material/prompt/model
-- fingerprint prevents resuming stale extractions after a teacher edits a draft.
CREATE TABLE analysis_runs (
 exam TEXT PRIMARY KEY REFERENCES exams(id) ON DELETE CASCADE,
 fingerprint TEXT NOT NULL, job INTEGER NOT NULL, started INTEGER NOT NULL,
 updated INTEGER NOT NULL, progress TEXT NOT NULL
);
CREATE TABLE analysis_parts (
 exam TEXT NOT NULL REFERENCES analysis_runs(exam) ON DELETE CASCADE,
 part TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(exam,part)
);
