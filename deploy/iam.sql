BEGIN;
CREATE SCHEMA IF NOT EXISTS judge;
REVOKE ALL ON SCHEMA judge FROM PUBLIC;
CREATE OR REPLACE FUNCTION judge.teacher(who text) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (
  SELECT 1 FROM public.identity_links l
  JOIN public.principals p ON p.id=l.principal_id
  JOIN public.subject_attributes a ON p.id=a.principal_id
  JOIN public.attribute_definitions d USING(app_id,source,key)
  WHERE l.issuer='https://iam.shitpool.click/identity/realms/maggot-iam'
    AND l.subject=who AND p.enabled AND p.kind='user'
    AND a.app_id='judge' AND a.source='subject' AND a.key='iam-teacher'
    AND d.value_type='boolean' AND a.value='true'::jsonb
 );
$$;
CREATE OR REPLACE FUNCTION judge.admin(who text) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT EXISTS (
  SELECT 1 FROM public.identity_links l JOIN public.platform_admins a USING(issuer,subject)
  JOIN public.principals p ON p.id=l.principal_id
  WHERE l.issuer='https://iam.shitpool.click/identity/realms/maggot-iam'
    AND l.subject=who AND p.enabled AND p.kind='user'
 );
$$;
REVOKE ALL ON FUNCTION judge.teacher(text),judge.admin(text) FROM PUBLIC;
GRANT USAGE ON SCHEMA judge TO judge_read;
GRANT EXECUTE ON FUNCTION judge.teacher(text),judge.admin(text) TO judge_read;
COMMIT;
