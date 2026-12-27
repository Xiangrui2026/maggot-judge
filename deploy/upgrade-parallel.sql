\set ON_ERROR_STOP on
-- Run with psql as the Judge schema owner after stopping all v1 writers.
-- Relative includes resolve from this file, regardless of the working directory.
BEGIN;
SET LOCAL lock_timeout = '10s';
SET LOCAL search_path = public, pg_temp;
DO $preflight$
BEGIN
 IF current_database() <> 'maggot_judge'
    OR NOT EXISTS (SELECT 1 FROM public.migration_guard WHERE app='judge' AND verified AND version=1)
    OR NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='maggot_judge_app') THEN
   RAISE EXCEPTION 'expected verified Judge v1 database and existing application role';
 END IF;
 IF EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname=current_database()
            AND usename='maggot_judge_app' AND pid<>pg_backend_pid()) THEN
   RAISE EXCEPTION 'stop the v1 application before upgrading the Judge schema';
 END IF;
END
$preflight$;
\ir ../backend/postgres/002_parallel.sql
GRANT SELECT, INSERT, UPDATE, DELETE ON
  public.parse_jobs, public.question_jobs, public.grading_pages, public.reduce_jobs
  TO maggot_judge_app;
GRANT USAGE ON SEQUENCE public.parse_jobs_seq_seq, public.question_jobs_seq_seq,
  public.reduce_jobs_seq_seq TO maggot_judge_app;
DO $verify$
BEGIN
 IF NOT EXISTS (SELECT 1 FROM public.migration_guard WHERE app='judge' AND verified AND version=2)
    OR has_table_privilege('maggot_judge_app', 'public.migration_guard', 'UPDATE')
    OR has_schema_privilege('maggot_judge_app','public','CREATE')
    OR EXISTS (SELECT 1 FROM public.jobs j WHERE j.exam=j.target AND NOT EXISTS
       (SELECT 1 FROM public.parse_jobs p WHERE p.job=j.seq AND p.stage='paper')) THEN
   RAISE EXCEPTION 'Judge upgrade postcondition failed';
 END IF;
END
$verify$;
COMMIT;
