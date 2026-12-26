"""Import one immutable SQLite backup into a fresh PostgreSQL 17 database.

Never touches the live SQLite database. This step leaves migration_guard false.
A separate restore verification authorizes opening the database for production.
"""
import argparse
from contextlib import closing
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import sqlite3

import psycopg

APP = "judge"
ROOT = Path(__file__).resolve().parents[1]
SQL = (ROOT if APP == "os" else ROOT / "backend") / "postgres/001_schema.sql"
LEGACY = {"legacy_sqlx_migrations": "_sqlx_migrations", "legacy_sqlite_sequence": "sqlite_sequence"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def quoted(name):
    require(re.fullmatch(r"[a-z_][a-z0-9_]*", name), "unexpected identifier")
    return f'"{name}"'


def digest(rows):
    # Frame each value with type and byte length. Order-independent, retains duplicates.
    hashes = []
    for row in rows:
        h = sha256()
        for value in row:
            if value is None:
                marker, raw = b"N", b""
            elif type(value) is bytes:
                marker, raw = b"B", value
            elif type(value) is str:
                marker, raw = b"T", value.encode("utf-8")
            elif type(value) in (bool, int):
                marker, raw = b"I", str(int(value)).encode("ascii")
            else:
                raise ValueError("unexpected storage class")
            h.update(marker + len(raw).to_bytes(8, "big"))
            h.update(raw)
        hashes.append(h.digest())
    return {"rows": len(hashes), "sha256": sha256(b"".join(sorted(hashes))).hexdigest()}


def objects(db, base):
    require(base.is_dir() and not base.is_symlink(), "object directory missing")
    manifest = {}
    for path in sorted(base.rglob("*")):
        require(not path.is_symlink(), "object symlink")
        if path.is_file():
            with path.open("rb") as f:
                h = sha256()
                for chunk in iter(lambda: f.read(1024 * 1024), b""):
                    h.update(chunk)
            manifest[path.relative_to(base).as_posix()] = (path.stat().st_size, h.hexdigest())

    def check(key, size, checksum=None):
        require(re.fullmatch("[a-f0-9]{32}", key), "object key mismatch")
        saved = manifest.get(f"{key[:2]}/{key}")
        require(saved and saved[0] == size, "object missing or wrong size")
        require(checksum is None or saved[1] == checksum, "file checksum mismatch")

    for files, total in db.execute("SELECT files, bytes FROM responses"):
        entries = json.loads(files)
        for obj in entries:
            check(obj["key"], obj["size"], obj["sha256"])
        require(total == sum(obj["size"] for obj in entries), "incomplete response")
    for key, size in db.execute("SELECT object_key, bytes FROM exports WHERE object_key IS NOT NULL"):
        check(key, size)
    return digest((k, *v) for k, v in manifest.items())


def source_rows(db, table, columns):
    src = quoted(LEGACY.get(table, table))
    fields = {r[1] for r in db.execute(f"PRAGMA table_xinfo({src})")}
    rowid = table in ("reading_notes", "exports")
    require(fields == set(columns) - ({"sort_id"} if rowid else set()), f"{table}: columns differ")
    select = ",".join("rowid" if c == "sort_id" else quoted(c) for c in columns)
    for row in db.execute(f"SELECT {select} FROM {src}"):
        data = []
        for v, kind in zip(row, columns.values()):
            if v is not None:
                if kind == "boolean":
                    require(type(v) is int and v in (0, 1), f"{table}: invalid boolean")
                    v = bool(v)
                else:
                    require(type(v) is {"bigint": int, "text": str, "bytea": bytes, "json": str}[kind],
                            f"{table}: invalid {kind}")
            data.append(v)
        yield tuple(data)


def transfer(db, pg, importing):
    ddl = SQL.read_text(encoding="utf-8")
    tables = re.findall(r'CREATE TABLE "?(\w+)"?', ddl)
    tables.remove("migration_guard")
    expected = {LEGACY.get(t, t) for t in tables}
    actual = {t for t, in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    require(actual == expected, "source table set differs")
    if APP != "os":
        versions = db.execute("SELECT version, success FROM _sqlx_migrations ORDER BY version").fetchall()
        require(versions == [(v, 1) for v in range(1, (11 if APP == "judge" else 7))],
                "unexpected SQLite migration history")
    if importing:
        require(not pg.execute("SELECT 1 FROM information_schema.tables WHERE table_schema=current_schema()").fetchone(),
                "target schema must be empty")
        pg.execute(ddl)
    require(pg.execute("SELECT app, version FROM migration_guard").fetchall() == [(APP, 1)], "wrong guard")
    cols, identities = {}, []
    for t, c, kind, identity in pg.execute("""
        SELECT table_name, column_name, data_type, is_identity FROM information_schema.columns
        WHERE table_schema=current_schema() ORDER BY table_name, ordinal_position
    """):
        cols.setdefault(t, {})[c] = kind
        if identity == "YES":
            identities.append((t, c))
    require(set(cols) == set(tables) | {"migration_guard"}, "target table set differs")
    report = {}
    for table in tables:
        name, fields = quoted(table), cols[table]
        if importing:
            with pg.cursor() as cur, cur.copy(f"COPY {name} ({','.join(map(quoted, fields))}) FROM STDIN") as cp:
                for row in source_rows(db, table, fields):
                    cp.write_row(row)
        before = digest(source_rows(db, table, fields))
        select = ",".join(quoted(c) + ("::text" if k == "json" else "") for c, k in fields.items())
        with pg.cursor(name="verify_rows") as cur:
            cur.itersize = 1 if "bytea" in fields.values() else 128
            cur.execute(f"SELECT {select} FROM {name}")
            require(before == digest(cur), f"{table}: row checksum mismatch")
        report[table] = before
    floors = dict(db.execute("SELECT name, seq FROM sqlite_sequence")) if APP == "judge" else {}
    for table, field in identities:
        seq = pg.execute("SELECT pg_get_serial_sequence(%s, %s)::regclass::oid", (table, field)).fetchone()[0]
        seqname = pg.execute("SELECT relname FROM pg_class WHERE oid=%s", (seq,)).fetchone()[0]
        maximum = pg.execute(f"SELECT max({quoted(field)}) FROM {quoted(table)}").fetchone()[0]
        high = max(0, maximum or 0, floors.get(table, 0))
        if importing and high:
            pg.execute("SELECT setval(%s::oid::regclass, %s, true)", (seq, high))
        value, called = pg.execute(f"SELECT last_value, is_called FROM {quoted(seqname)}").fetchone()
        require((value, called) == (high or 1, high > 0), f"{table}: sequence mismatch")
    return report


def run(pg, backup, importing=False, files=None):
    uri = Path(backup).resolve().as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db, pg.transaction():
        db.execute("BEGIN")
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "SQLite integrity failure")
        require(not db.execute("PRAGMA foreign_key_check").fetchone(), "SQLite foreign key failure")
        result = {"app": APP, "tables": transfer(db, pg, importing)}
        if APP == "collect":
            result["objects"] = objects(db, Path(files) if files else Path(backup).parent / "objects")
        result["sha256"] = sha256(json.dumps(result, sort_keys=True).encode()).hexdigest()
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["import", "verify"])
    parser.add_argument("backup", type=Path)
    parser.add_argument("--objects", type=Path)
    args = parser.parse_args()
    try:
        with psycopg.connect(os.environ["MIGRATION_DATABASE_URL"]) as conn:
            result = run(conn, args.backup, args.action == "import", args.objects)
        print(json.dumps(result, sort_keys=True))
    except Exception as error:
        # PostgreSQL detail and COPY errors can include the original values.
        raise SystemExit(f"Migration stopped ({type(error).__name__})") from None
