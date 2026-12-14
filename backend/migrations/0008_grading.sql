-- These rows belong to immutable submissions. Only aggregate progress is exposed
-- to the owner. Worker retries reconnect to the same fingerprint.
CREATE TABLE grading_runs(
 attempt TEXT PRIMARY KEY REFERENCES attempts(id) ON DELETE CASCADE,
 fingerprint TEXT NOT NULL, job INTEGER NOT NULL,
 progress TEXT NOT NULL DEFAULT '{}', updated INTEGER NOT NULL
);
CREATE TABLE grading_parts(
 attempt TEXT NOT NULL REFERENCES grading_runs(attempt) ON DELETE CASCADE,
 part TEXT NOT NULL, value TEXT NOT NULL,
 PRIMARY KEY(attempt,part)
);
ALTER TABLE jobs ADD COLUMN pulse TEXT;
ALTER TABLE attempts ADD COLUMN scan_warning TEXT;
ALTER TABLE attempts ADD COLUMN grading_warning TEXT;
