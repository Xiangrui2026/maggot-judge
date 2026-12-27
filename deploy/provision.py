"""Run from the root-only maggot-app-db compose directory on the database host."""
from hashlib import sha256
import json
from pathlib import Path
import secrets
import subprocess as sp
import sys

import psycopg
from psycopg import sql

import migrate

KEY = migrate.APP
DB = {"judge": "maggot_judge", "collect": "maggot_collect", "os": "personal_os"}[KEY]
ROLE = DB + "_app"
ENV = KEY.upper() + "_DATABASE_URL"
SERVICE = DB.replace("_", "-")
DOCKER = ["docker", "compose", "exec", "-T", "db"]
ADMIN = "appdb_admin"
HOST = json.loads(sp.check_output(["docker", "inspect", "maggot-app-db-db-1"]))[0][
    "NetworkSettings"]["Networks"]["maggot-app-db_" + KEY]["IPAddress"]


def connect(db, role=ADMIN, password=None):
    return psycopg.connect(host=HOST, user=role, dbname=db, connect_timeout=5,
                           password=password or Path("pg_password").read_text().strip(),
                           autocommit=True)


def empty(admin, name):
    ident = sql.Identifier(name)
    admin.execute(sql.SQL("CREATE DATABASE {} TEMPLATE template0").format(ident))
    admin.execute(sql.SQL("REVOKE ALL ON DATABASE {} FROM PUBLIC").format(ident))


def remove_trial(admin, name):
    migrate.require(name.startswith("trial_") and name.endswith(DB), "not a disposable database")
    admin.execute(sql.SQL("DROP DATABASE {}").format(sql.Identifier(name)))


def backup(admin, src, dest):
    with dest.open("xb") as f:
        sp.run(DOCKER + ["pg_dump", "-U", ADMIN, "-Fc", "-Z1", "-d", src],
               stdout=f, check=True)
    with dest.open("rb") as f:
        checksum = sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            checksum.update(block)
    print(KEY, "archive", dest.stat().st_size, checksum.hexdigest(), flush=True)
    test = "trial_restore_" + secrets.token_hex(4) + "_" + DB
    empty(admin, test)
    with dest.open("rb") as f:
        sp.run(DOCKER + ["pg_restore", "-U", ADMIN, "-d", test, "--exit-on-error", "--single-transaction"],
               stdin=f, check=True, stderr=sp.PIPE)
    return test


def activate(pg):
    """Run only after matching the v1 source and the restored archive."""
    pg.execute("UPDATE migration_guard SET verified=true WHERE app=%s AND version=1", (KEY,))
    if KEY == "judge":
        pg.execute(migrate.SQL.with_name("002_parallel.sql").read_text(encoding="utf-8"))
    migrate.require(pg.execute("SELECT version, verified FROM migration_guard WHERE app=%s",
                               (KEY,)).fetchone() == (2 if KEY == "judge" else 1, True),
                    "unexpected schema after verification")


def grant(admin, pg, folder):
    password = secrets.token_hex(32)
    user = sql.Identifier(ROLE)
    admin.execute(sql.SQL("CREATE ROLE {} LOGIN PASSWORD {} CONNECTION LIMIT 10").format(
        user, sql.Literal(password)))
    admin.execute(sql.SQL("GRANT CONNECT ON DATABASE {} TO {}").format(sql.Identifier(DB), user))
    if KEY == "judge":
        admin.execute(sql.SQL("GRANT TEMPORARY ON DATABASE {} TO {}").format(sql.Identifier(DB), user))
    pg.execute(sql.SQL("GRANT USAGE ON SCHEMA public TO {}").format(user))
    pg.execute(sql.SQL("GRANT SELECT ON migration_guard TO {}").format(user))
    for name, in pg.execute("SELECT tablename FROM pg_tables WHERE schemaname='public'"):
        if name != "migration_guard" and not name.startswith("legacy_"):
            pg.execute(sql.SQL("GRANT SELECT, INSERT, UPDATE, DELETE ON {} TO {}").format(
                sql.Identifier(name), user))
    pg.execute(sql.SQL("GRANT USAGE ON ALL SEQUENCES IN SCHEMA public TO {}").format(user))
    with (folder / "database.env").open("x") as f:
        f.write(f"{ENV}=postgres://{ROLE}:{password}@app-db:5432/{DB}\n")
    with connect(DB, ROLE, password) as client:
        migrate.require(client.execute("SELECT version, verified FROM migration_guard WHERE app=%s",
                                       (KEY,)).fetchone() == (2 if KEY == "judge" else 1, True),
                        "role cannot read guard")
        migrate.require(client.execute("""SELECT NOT has_table_privilege('migration_guard','UPDATE')
            AND NOT has_schema_privilege('public','CREATE')
            AND NOT EXISTS (SELECT 1 FROM pg_database WHERE datname IN ('maggot_collect','maggot_judge','personal_os')
              AND datname<>current_database() AND has_database_privilege(datname,'CONNECT'))""").fetchone()[0],
                        "excess role privileges")


def stage(folder, production):
    source = folder / "snapshot.sqlite"
    dest = folder / ("final.pgdump" if production else "rehearsal.pgdump")
    migrate.require(source.is_file() and not dest.exists(), "missing source or archive already exists")
    db = DB if production else "trial_import_" + secrets.token_hex(4) + "_" + DB
    with connect("postgres") as admin:
        empty(admin, db)
        with connect(db) as pg:
            report = migrate.run(pg, source, importing=True)
            print(KEY, "imported", sum(t["rows"] for t in report["tables"].values()), "rows",
                  len(report["tables"]), "tables", report.get("objects", {}).get("rows", 0), "files",
                  report["sha256"], flush=True)
            restored = backup(admin, db, dest)
            with connect(restored) as test:
                migrate.require(report == migrate.run(test, source), "restore differs")
                if KEY == "judge":
                    with test.transaction():
                        activate(test)
            remove_trial(admin, restored)
            with dest.with_suffix(".json").open("x") as f:
                json.dump(report, f, indent=2, sort_keys=True)
            if production:
                with pg.transaction():
                    migrate.require(report == migrate.run(pg, source), "changed since verification")
                    activate(pg)
                grant(admin, pg, folder)
            print(KEY, "restore verified", flush=True)
        if not production:
            remove_trial(admin, db)


if __name__ == "__main__":
    import os
    os.umask(0o077)
    migrate.require(len(sys.argv) == 3 and sys.argv[1] in ("rehearse", "import-stopped"),
                    "usage: provision.py rehearse|import-stopped BACKUP_DIRECTORY")
    try:
        stage(Path(sys.argv[2]), sys.argv[1] == "import-stopped")
    except Exception as exc:
        # Keep PostgreSQL errors containing user rows out of deployment logs.
        import traceback
        for line in traceback.extract_tb(exc.__traceback__):
            print(Path(line.filename).name, line.lineno, line.name)
        print(type(exc).__name__, getattr(exc, "sqlstate", None),
              str(exc) if type(exc) is ValueError else "")
        sys.exit(1)
