-- Only the question paper is rasterised here. Never copy the answer key or a student's scans.
CREATE TABLE paper_pages(
 exam TEXT NOT NULL REFERENCES exams ON DELETE CASCADE,
 page INTEGER NOT NULL CHECK(page BETWEEN 1 AND 50),
 jpeg BLOB NOT NULL,
 PRIMARY KEY(exam,page)
);
CREATE TABLE figures(
 exam TEXT NOT NULL REFERENCES exams ON DELETE CASCADE,
 id TEXT NOT NULL,
 page INTEGER NOT NULL, rect TEXT NOT NULL,
 jpeg BLOB NOT NULL,
 linked INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(exam,id)
);
CREATE INDEX figures_by_id ON figures(id);
-- A NULL body restores the built-in policy. Revisions are immutable.
CREATE TABLE analysis_prompts(
 revision INTEGER PRIMARY KEY AUTOINCREMENT,
 value TEXT, updated INTEGER NOT NULL, actor TEXT NOT NULL
);
ALTER TABLE exams ADD COLUMN prompt_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE jobs ADD COLUMN analysis_system TEXT;
-- Reanalysis of an edited draft is atomic. Preserve the current settings until the worker commits.
ALTER TABLE jobs ADD COLUMN previous_draft TEXT;
