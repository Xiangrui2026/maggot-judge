BEGIN;
CREATE SCHEMA IF NOT EXISTS judge;
REVOKE ALL ON SCHEMA judge FROM PUBLIC;
CREATE OR REPLACE FUNCTION judge.papers(who text)
RETURNS TABLE(id text,title text,has_answers boolean,download_until_ms bigint)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT r.id,r.title,r.has_answers,r.download_until_ms FROM public.render_job_history r
 WHERE r.owner_issuer='https://iam.shitpool.click/identity/realms/maggot-iam'
 AND r.owner_subject=who AND r.status='completed'
 AND r.download_until_ms>extract(epoch FROM now())*1000 ORDER BY r.created_at DESC;
$$;
REVOKE ALL ON FUNCTION judge.papers(text) FROM PUBLIC;
GRANT USAGE ON SCHEMA judge TO judge_read;
GRANT EXECUTE ON FUNCTION judge.papers(text) TO judge_read;
COMMIT;
