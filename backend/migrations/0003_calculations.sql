ALTER TABLE attempts ADD COLUMN calculation TEXT;
ALTER TABLE reviews ADD COLUMN calculation TEXT;
CREATE TABLE calculations(
 attempt TEXT PRIMARY KEY REFERENCES attempts ON DELETE CASCADE,
 revision INTEGER NOT NULL,
 input_hash TEXT NOT NULL,
 token TEXT NOT NULL,
 result TEXT NOT NULL
);
ALTER TABLE tasks RENAME TO old_tasks;
CREATE TABLE tasks (task TEXT PRIMARY KEY CHECK(task IN ('analyze','read','grade','calculate')), profile TEXT REFERENCES profiles(id) ON DELETE SET NULL);
INSERT INTO tasks SELECT * FROM old_tasks;
INSERT INTO tasks SELECT 'calculate',profile FROM old_tasks WHERE task='grade';
DROP TABLE old_tasks;
