CREATE TABLE profiles(
 id TEXT PRIMARY KEY, provider TEXT NOT NULL, model TEXT NOT NULL,
 sealed BLOB NOT NULL, updated INTEGER NOT NULL, UNIQUE(provider,model)
);
CREATE TABLE tasks(
 task TEXT PRIMARY KEY CHECK(task IN ('analyze','read','grade')),
 profile TEXT REFERENCES profiles(id) ON DELETE SET NULL
);
INSERT INTO tasks(task) VALUES ('analyze'),('read'),('grade');
CREATE TABLE model_audit (
 id INTEGER PRIMARY KEY, actor TEXT NOT NULL, at INTEGER NOT NULL, operation TEXT NOT NULL, target TEXT NOT NULL
);
