-- Disposable PostgreSQL only. No production users or grants.
CREATE ROLE judge_read;
CREATE TABLE principals(id int,kind text,enabled boolean);
CREATE TABLE identity_links(principal_id int,issuer text,subject text);
CREATE TABLE platform_admins(issuer text,subject text);
CREATE TABLE attribute_definitions(app_id text,source text,key text,value_type text);
CREATE TABLE subject_attributes(principal_id int,app_id text,source text,key text,value jsonb);
CREATE TABLE native_users(sub text,username text,email text,verified bool,enabled bool);
CREATE TABLE native_sessions(sub text,sid uuid,acr text,deadline bigint);
CREATE TABLE render_job_history(id text,owner_issuer text,owner_subject text,title text,has_answers bool,status text,download_until_ms bigint,created_at timestamptz);
INSERT INTO principals VALUES (1,'user',true);
INSERT INTO identity_links VALUES(1,'https://iam.shitpool.click/identity/realms/maggot-iam','example');
INSERT INTO platform_admins SELECT issuer,subject FROM identity_links;
INSERT INTO attribute_definitions VALUES('judge','subject','iam-teacher','boolean');
INSERT INTO native_users VALUES('example','iam-admin','a@example.org',false,true);
INSERT INTO native_sessions VALUES('example','00000000-0000-0000-0000-000000000000','2',extract(epoch from now())+900);
INSERT INTO render_job_history SELECT 'test',issuer,subject,'sheet',true,'completed',(extract(epoch FROM now())+100)*1000,now() FROM identity_links;
\ir iam.sql
\ir identity.sql
\ir shiku.sql
DO $$
BEGIN
 ASSERT judge.admin('example') AND NOT judge.teacher('example');
 INSERT INTO subject_attributes VALUES(1,'judge','subject','iam-teacher','"true"');
 ASSERT NOT judge.teacher('example');
 UPDATE subject_attributes SET value='true';
 ASSERT judge.teacher('example');
 UPDATE principals SET enabled=false;
 ASSERT NOT judge.teacher('example') AND NOT judge.admin('example');
 ASSERT NOT EXISTS(SELECT 1 FROM judge.resolve('a@example.org'));
 ASSERT EXISTS(SELECT 1 FROM judge.resolve('IAM-ADMIN') WHERE email IS NULL);
 UPDATE native_users SET verified=true;
 ASSERT EXISTS(SELECT 1 FROM judge.resolve('a@example.org'));
 ASSERT EXISTS(SELECT 1 FROM judge.session('example','00000000-0000-0000-0000-000000000000') WHERE strong);
 UPDATE native_sessions SET deadline=0;
 ASSERT NOT EXISTS(SELECT 1 FROM judge.session('example','00000000-0000-0000-0000-000000000000'));
 ASSERT NOT has_table_privilege('judge_read','native_users','SELECT');
 ASSERT NOT has_table_privilege('judge_read','render_job_history','SELECT');
 ASSERT NOT EXISTS(SELECT 1 FROM judge.papers('another'));
 ASSERT EXISTS(SELECT 1 FROM judge.papers('example'));
 UPDATE render_job_history SET status='expired';
 ASSERT NOT EXISTS(SELECT 1 FROM judge.papers('example'));
END;
$$;
