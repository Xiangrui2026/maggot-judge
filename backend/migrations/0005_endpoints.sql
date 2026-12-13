-- Each custom endpoint has its own key. Keep the AAD and rows of the built-ins intact.
CREATE TABLE models_new(
 id TEXT PRIMARY KEY, provider TEXT NOT NULL, model TEXT NOT NULL,
 sealed BLOB NOT NULL, updated INTEGER NOT NULL, endpoint TEXT NOT NULL DEFAULT '',
 UNIQUE(provider,model,endpoint)
);
INSERT INTO models_new(id,provider,model,sealed,updated)
 SELECT id,provider,model,sealed,updated FROM profiles;
CREATE TABLE saved_tasks AS SELECT * FROM tasks;
DROP TABLE tasks;
DROP TABLE profiles;
ALTER TABLE models_new RENAME TO profiles;
CREATE TABLE tasks(
 task TEXT PRIMARY KEY CHECK(task IN ('analyze','read','grade','calculate')),
 profile TEXT REFERENCES profiles(id) ON DELETE SET NULL
);
INSERT INTO tasks SELECT * FROM saved_tasks;
DROP TABLE saved_tasks;
