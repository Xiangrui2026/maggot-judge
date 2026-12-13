#!/bin/bash
set -euo pipefail
umask 077
cd /opt/maggot-judge
file=/opt/maggot-iam/native/config/clients.json
hash=$(sed -n 's/^OIDC_SECRET=//p' service.env | tr -d '\n' | openssl dgst -sha256 -binary | openssl base64 -A | tr '+/' '-_' | tr -d '=')
callback=https://judge.shitpool.click/api/callback
if jq -e '.judge' "$file" >/dev/null; then
 jq -e --arg h "$hash" --arg r "$callback" '.judge.secret_hash==$h and .judge.redirects==[$r]' "$file" >/dev/null
 exit 0
fi
cp -p "$file" clients.before-judge
jq --arg h "$hash" --arg r "$callback" '.judge={"secret_hash":$h,"redirects":[$r]}' "$file" > "$file.judge"
chown --reference="$file" "$file.judge"
chmod --reference="$file" "$file.judge"
cmp -s "$file" clients.before-judge
mv "$file.judge" "$file"
container=maggot-native-identity-1
if docker restart --timeout 5 "$container" && curl -fsS --retry 8 --retry-all-errors --retry-delay 2 --max-time 6 'https://iam.shitpool.click/identity/realms/maggot-iam/.well-known/openid-configuration' | jq -e '.issuer=="https://iam.shitpool.click/identity/realms/maggot-iam"' >/dev/null; then
 echo "Judge OIDC ready"
else
 cp -p clients.before-judge "$file"
 docker restart "$container"
 exit 1
fi
