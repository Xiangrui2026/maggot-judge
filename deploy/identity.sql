BEGIN;
CREATE SCHEMA IF NOT EXISTS judge;
REVOKE ALL ON SCHEMA judge FROM PUBLIC;
CREATE OR REPLACE FUNCTION judge.session(who text,session_id text)
RETURNS TABLE(username text, email text, strong bool)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT u.username,CASE WHEN u.verified THEN u.email END,s.acr='2'
 FROM public.native_sessions s JOIN public.native_users u USING(sub)
 WHERE s.sub=who AND s.sid::text=session_id AND u.enabled
 AND s.deadline>extract(epoch FROM now());
$$;
CREATE OR REPLACE FUNCTION judge.resolve(handle text)
RETURNS TABLE(sub text,username text,email text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT u.sub,u.username,CASE WHEN u.verified THEN u.email END
 FROM public.native_users u WHERE u.enabled AND
 CASE WHEN strpos(handle,'@')>0 THEN u.verified AND lower(u.email)=lower(handle)
      ELSE lower(u.username)=lower(handle) END;
$$;
REVOKE ALL ON FUNCTION judge.session(text,text),judge.resolve(text) FROM PUBLIC;
GRANT USAGE ON SCHEMA judge TO judge_read;
GRANT EXECUTE ON FUNCTION judge.session(text,text),judge.resolve(text) TO judge_read;
COMMIT;
