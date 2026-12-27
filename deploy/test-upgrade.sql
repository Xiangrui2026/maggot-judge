-- Only for an empty, disposable CI cluster. Fail before opening an existing DB.
\set ON_ERROR_STOP on
CREATE DATABASE maggot_judge TEMPLATE template0;
\connect maggot_judge
CREATE ROLE maggot_judge_app NOLOGIN;
\ir ../backend/postgres/001_schema.sql
UPDATE migration_guard SET verified = true WHERE app = 'judge';
INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source)
  VALUES('trial','teacher','teacher','{}','analyzing',1,'p','k');
INSERT INTO jobs(exam,target,tries,due) VALUES('trial','trial',1,6789);
GRANT SELECT ON migration_guard TO maggot_judge_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON jobs TO maggot_judge_app;
\ir upgrade-parallel.sql
SET ROLE maggot_judge_app;
DO $test$
BEGIN
 ASSERT (SELECT version=2 AND verified FROM migration_guard WHERE app='judge');
 ASSERT (SELECT status='pending' AND due=6789 AND tries=1 FROM parse_jobs WHERE exam='trial');
 ASSERT NOT has_table_privilege('migration_guard','UPDATE');
 ASSERT NOT has_schema_privilege('public','CREATE');
 ASSERT has_sequence_privilege('parse_jobs_seq_seq','USAGE');
 ASSERT has_sequence_privilege('question_jobs_seq_seq','USAGE');
 ASSERT has_sequence_privilege('reduce_jobs_seq_seq','USAGE');
END
$test$;
INSERT INTO parse_jobs(job,exam,stage,part_key) SELECT seq,exam,'layout','layout-api-p1' FROM jobs;
INSERT INTO grading_pages(job,page,jpeg) SELECT seq,1,'test'::bytea FROM jobs;
UPDATE question_jobs SET status='done' WHERE FALSE;
DELETE FROM reduce_jobs WHERE FALSE;
RESET ROLE;
