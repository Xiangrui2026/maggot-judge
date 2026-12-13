#!/bin/bash
# One-time setup on a host with Maggot IAM native identity and SHIT-Pool.
set -euo pipefail
umask 077
cd /opt/maggot-judge
exec 9>bootstrap.lock
flock -n 9
db() { docker exec -i maggot-iam-postgres-1 psql -XqAt -v ON_ERROR_STOP=1 -U maggot_postgres -d "$1"; }
pool() { docker exec -i shit-pool-db-1 psql -XqAt -v ON_ERROR_STOP=1 -U shit_pool -d shit_pool; }
admin=$(db native_identity <<<"select sub from native_users where enabled and username='iam-admin'")
[[ $admin =~ ^[a-zA-Z0-9_-]{1,128}$ ]]
issuer=https://iam.shitpool.click/identity/realms/maggot-iam
test "$(db maggot_iam <<<"select count(*) from platform_admins where issuer='$issuer' and subject='$admin'")" = 1
test -f /opt/maggot-iam/native/config/clients.json
docker volume inspect shit-pool_render >/dev/null
if [[ ! -s service.env ]]; then
 for path in iam.sql identity.sql shiku.sql; do test -s "$path"; done
 test "$(db maggot_iam <<<"select count(*) from pg_roles where rolname='judge_read'")" = 0
 test "$(pool <<<"select count(*) from pg_roles where rolname='judge_read'")" = 0
 test "$(db maggot_iam <<<"select count(*) from applications where id='judge'")" = 0
 pass=$(openssl rand -hex 32)
 other=$(openssl rand -hex 32)
 cat > service.env.new <<EOF
IAM_DB=postgres://judge_read:$pass@maggot-iam-postgres-1/maggot_iam?sslmode=disable
IDENTITY_DB=postgres://judge_read:$pass@maggot-iam-postgres-1/native_identity?sslmode=disable
SHIKU_DB=postgres://judge_read:$other@shit-pool-db-1/shit_pool?sslmode=disable
OIDC_SECRET=$(openssl rand -hex 32)
JUDGE_MASTER=$(openssl rand -base64 32)
JUDGE_ORIGIN=https://judge.shitpool.click
JUDGE_DB=/data/judge.sqlite
EOF
 mv service.env.new service.env
fi
if [[ ! -f initialized ]]; then
 pass=$(sed -n 's|^IAM_DB=postgres://judge_read:\([0-9a-f]*\)@.*|\1|p' service.env)
 other=$(sed -n 's|^SHIKU_DB=postgres://judge_read:\([0-9a-f]*\)@.*|\1|p' service.env)
 [[ $pass =~ ^[0-9a-f]{64}$ && $other =~ ^[0-9a-f]{64}$ ]]
 if [[ $(db maggot_iam <<<"select count(*) from pg_roles where rolname='judge_read'") = 0 ]]; then
  db maggot_iam <<SQL
BEGIN;
CREATE ROLE judge_read LOGIN PASSWORD '$pass' CONNECTION LIMIT 8;
ALTER ROLE judge_read SET statement_timeout = '3s';
GRANT CONNECT ON DATABASE maggot_iam,native_identity TO judge_read;
INSERT INTO applications(id,name) VALUES ('judge','Maggot Judge');
INSERT INTO scope_types VALUES ('judge','application'),('judge','organization');
INSERT INTO attribute_definitions VALUES ('judge','subject','iam-teacher','boolean');
INSERT INTO subject_attributes(app_id,key,principal_id,value)
 VALUES ('judge','iam-teacher',(SELECT principal_id FROM identity_links JOIN principals ON id=principal_id
 WHERE issuer='$issuer' AND subject='$admin' AND kind='user' AND enabled),'true'::jsonb);
INSERT INTO audit_events(actor_issuer,actor_subject,action,details)
 SELECT 'local:deployment','maggot-judge',event,info FROM (VALUES
 ('register_application','{"appId":"judge","name":"Maggot Judge"}'::jsonb),
 ('put_attribute','{"appId":"judge","source":"subject","key":"iam-teacher","valueType":"boolean"}'::jsonb),
 ('put_subject_attribute',jsonb_build_object('appId','judge','principalId',(SELECT principal_id FROM subject_attributes WHERE app_id='judge' AND key='iam-teacher'),'key','iam-teacher','value',true))
 ) AS changes(event,info);
COMMIT;
SQL
 fi
 if [[ $(pool <<<"select count(*) from pg_roles where rolname='judge_read'") = 0 ]]; then
 pool <<SQL
BEGIN;
CREATE ROLE judge_read LOGIN PASSWORD '$other' CONNECTION LIMIT 4;
ALTER ROLE judge_read SET statement_timeout = '3s';
GRANT CONNECT ON DATABASE shit_pool TO judge_read;
COMMIT;
SQL
 fi
 db maggot_iam < iam.sql
 db native_identity < identity.sql
 pool < shiku.sql
 test "$(db maggot_iam <<<"SELECT judge.teacher('$admin') and judge.admin('$admin')")" = t
 test "$(db native_identity <<<"SELECT count(*) FROM judge.resolve('iam-admin')")" = 1
 touch initialized
 echo 'IAM teacher attribute and service permissions ready.'
fi
install -d -m 0700 -o 10001 -g 10001 data
bash oidc.sh
