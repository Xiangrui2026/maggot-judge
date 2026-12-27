"""Regression test the real SQLite migration history and an isolated PostgreSQL schema."""
import json
import os
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory

import psycopg
import migrate as m


def fixture(db, folder):
    db.execute("PRAGMA foreign_keys=ON")
    if m.APP == "os":
        db.executescript(Path(__file__).with_name("legacy-schema.sql").read_text(encoding="utf-8"))
        db.executescript("""
          INSERT INTO sessions VALUES('s',99999999999,X'0001ff');
          INSERT INTO mobile_grants VALUES('g','测试用户','s',123);
          INSERT INTO tokens VALUES('id','u','🔐',1,X'0011ff',1,2,1,0);
          INSERT INTO library(id,owner,kind,title,authors,year,doi,url,source_key,updated)
            VALUES('i','u','test','Δ','[]','','','','',1);
          INSERT INTO reading_notes(rowid,id,item,kind,body,created,day)
            VALUES(73,'n','i','text','多行
笔记',4,'2026-01-01');
        """)
        return "DELETE FROM mobile_grants"
    db.execute("""CREATE TABLE _sqlx_migrations(version INTEGER PRIMARY KEY, description TEXT,
        installed_on TEXT, success INTEGER, checksum BLOB, execution_time INTEGER)""")
    for path in sorted((m.ROOT / "backend/migrations").glob("*.sql")):
        db.executescript(path.read_text(encoding="utf-8"))
        db.execute("INSERT INTO _sqlx_migrations VALUES(?,?,'2026-01-01',1,X'0001ff',19)",
                   (int(path.name.split("_")[0]), path.stem))
    if m.APP == "judge":
        db.executescript("""
          INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source)
            VALUES ('e','u','老师🔐','{ "x": 1, "x": 2 }','published',2147483648,'p','k');
          INSERT INTO attempts(id,exam,student,name,imported,state,started,deadline)
            VALUES('a','e','s','考生',1,'graded',1000,2000);
          INSERT INTO documents VALUES('e','paper',X'00ff000d0a');
          INSERT INTO jobs(seq,exam,target) VALUES (72,'e','a');
          DELETE FROM jobs;
          INSERT INTO analysis_prompts(revision,value,updated,actor) VALUES (99,NULL,1,'t');
        """)
        return "UPDATE documents SET pdf=decode('0000','hex')"
    key = "a" * 32
    content = b"\xff\x01\x00"
    path = folder / "objects" / key[:2] / key
    path.parent.mkdir(parents=True)
    path.write_bytes(content)
    db.executescript("""
      INSERT INTO forms(id,owner,title,content,output,plan,password_hash,created,active)
        VALUES ('f','u','表单🔐','','','{}','x',1,0);
      INSERT INTO ai_audit VALUES(1,'same','event'),(1,'same','event');
      INSERT INTO exports(rowid,id,form,upto,prompt,created,stale) VALUES (37,'e','f',0,'',23,1);
    """)
    db.execute("""INSERT INTO responses(id,form,seq,submitted,answers,files,bytes)
                  VALUES('r','f',1,8,'{}',?,?)""",
               (json.dumps([dict(key=key, size=len(content), sha256=m.sha256(content).hexdigest())]),
                len(content)))
    return "DELETE FROM ai_audit WHERE ctid IN (SELECT ctid FROM ai_audit LIMIT 1)"


def refused(pg, db, importing=False):
    try:
        m.run(pg, db, importing)
    except ValueError:
        return
    raise AssertionError("an invalid migration passed")


def upgrade(pg):
    """Check that the v1->v2 migration preserves live identifiers and checkpoints."""
    ddl = m.SQL.with_name("002_parallel.sql").read_text(encoding="utf-8")
    pg.execute("UPDATE migration_guard SET verified=true")
    pg.execute("INSERT INTO jobs(exam,target,tries,due) VALUES('e','e',1,67890),('e','a',2,12345)")
    pg.execute("""INSERT INTO analysis_runs(exam,fingerprint,job,started,updated,progress)
                  SELECT 'e','history',seq,1,1,'{}' FROM jobs WHERE target='e'""")
    pg.execute("INSERT INTO analysis_parts VALUES ('e','outline-1-2','[]')")
    pg.execute(ddl)
    assert pg.execute("SELECT app, version, verified FROM migration_guard").fetchone() == ("judge", 2, True)
    assert pg.execute("""SELECT p.status,p.tries,p.due,j.target FROM parse_jobs p JOIN jobs j ON j.seq=p.job
                         WHERE p.stage='paper'""").fetchall() == [("pending", 1, 67890, "e")]
    assert pg.execute("SELECT priority,status,tries,due FROM jobs WHERE target='a'").fetchone() == (20, "pending", 2, 12345)
    assert pg.execute("SELECT priority FROM jobs WHERE target='new'").fetchone() == (50,)
    assert pg.execute("SELECT part FROM analysis_parts").fetchone() == ("outline-1-2",)
    assert pg.execute("SELECT count(*) FROM tasks WHERE task IN ('layout','grade_fast','grade_strong') AND profile IS NULL").fetchone() == (3,)
    assert pg.execute("SELECT count(*) FROM pg_class WHERE relnamespace=current_schema()::regnamespace AND relname IN ('parse_jobs_seq_seq','question_jobs_seq_seq','reduce_jobs_seq_seq') AND relkind='S'").fetchone() == (3,)
    # Repeat imports must fail before touching existing queues.
    try:
        with pg.transaction():
            pg.execute(ddl)
    except psycopg.errors.RaiseException:
        pass
    else:
        raise AssertionError("parallel queue schema accepted a second migration")


def test():
    schema = "test_import_" + secrets.token_hex(10)
    with TemporaryDirectory() as temp, psycopg.connect(os.environ["TEST_DATABASE_URL"]) as pg:
        folder = Path(temp)
        source = folder / "test.sqlite"
        with m.closing(sqlite3.connect(source)) as db:
            tamper = fixture(db, folder)
            db.execute("CREATE TABLE unexpected(id INTEGER)")
            db.commit()
            pg.execute(f"CREATE SCHEMA {schema}")
            pg.execute(f"SET LOCAL search_path TO {schema}")
            refused(pg, source, True)
            db.execute("DROP TABLE unexpected")
            db.commit()
        first = m.run(pg, source, True)
        assert not pg.execute("SELECT verified FROM migration_guard").fetchone()[0]
        assert first == m.run(pg, source)
        refused(pg, source, True)
        if m.APP == "os":
            assert pg.execute("SELECT sort_id FROM reading_notes").fetchone() == (73,)
            pg.execute("DELETE FROM sessions")
            assert not pg.execute("SELECT 1 FROM mobile_grants").fetchone()
        else:
            if m.APP == "collect":
                assert pg.execute("SELECT sort_id FROM exports").fetchone() == (37,)
                file = next((folder / "objects").glob("*/*"))
                original = file.read_bytes()
                file.write_bytes(b"bad")
                refused(pg, source)
                file.write_bytes(original)
            pg.execute(tamper)
        refused(pg, source)
        if m.APP == "judge":
            assert pg.execute("INSERT INTO jobs(exam,target) VALUES ('e','new') RETURNING seq").fetchone() == (73,)
            upgrade(pg)
        pg.rollback()
    print(m.APP, "migration, verification and rejection checks passed")


if __name__ == "__main__":
    test()
