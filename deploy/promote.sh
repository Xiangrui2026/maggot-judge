#!/bin/bash
set -euo pipefail
cd /opt/maggot-judge
umask 077
exec 9>deploy.lock
flock -n 9 || exit 0
# Fetch artifacts for a planned database cutover without starting services.
stage=
if [[ ${1:-} == --stage ]]; then
 stage=${2:?expected revision required}
 [[ $stage =~ ^[0-9a-f]{40}$ ]]
else
 [[ ! -e pg-hold && -e pg-enabled ]] || exit 0
 grep -q '^JUDGE_DATABASE_URL=postgres' service.env
fi
export GIT_TERMINAL_PROMPT=0
previous=$(cat current 2>/dev/null || true)
url=https://github.com/Xiangrui2026/maggot-judge.git
check_web() {
 # Read all of stdout before checking the page. Closing the pipe early with
 # grep -q can make docker compose exec return 255 even on a healthy site.
 local index
 index=$(docker compose exec -T web wget -qO- http://127.0.0.1:8080/ </dev/null) || return 1
 [[ $index == *"<mj-root"* && $index == *'rel="stylesheet"'* ]]
}
if [[ -z $stage && $previous =~ ^[0-9a-f]{40}$ ]]; then
 bash ingress.sh
fi
test -d channel.git || git init -q --bare channel.git
repo=(git --git-dir=channel.git)
head=$(timeout 35 git ls-remote --exit-code "$url" refs/heads/production | cut -f1)
[[ $head =~ ^[0-9a-f]{40}$ ]]
if [[ -z $stage && $head = "$(cat channel-head 2>/dev/null || true)" && $previous =~ ^[0-9a-f]{40}$ && -f releases/$previous/postgres-v2 ]]; then
 if [[ -z $(REVISION="$previous" docker compose ps -q web) || -z $(REVISION="$previous" docker compose ps -q api) ]]; then
  REVISION="$previous" docker compose up --wait -d --pull never
 fi
 exit 0
fi
timeout 180 "${repo[@]}" fetch -q --depth=1 "$url" refs/heads/production
commit=$("${repo[@]}" rev-parse FETCH_HEAD)
export REVISION
REVISION=$("${repo[@]}" show "$commit:revision")
[[ $REVISION =~ ^[0-9a-f]{40}$ ]]
[[ -z $stage || $REVISION == "$stage" ]]
[[ $("${repo[@]}" show "$commit:storage") == postgres-v2 ]]
dir=releases/$REVISION
install -d -m 0700 releases
if [[ ! -d $dir ]]; then
 work=$(mktemp -d -p releases)
 "${repo[@]}" show "$commit:judge" > "$work/judge"
 "${repo[@]}" show "$commit:web.tar.gz" > "$work/web.tar.gz"
 "${repo[@]}" show "$commit:checksums" > "$work/checksums"
 (cd "$work"; sha256sum -c checksums; chmod 555 judge; mkdir web; tar -xzf web.tar.gz --no-same-owner -C web; chmod -R a+rX web; test -s web/index.html)
 mv "$work" "$dir"
fi
if [[ -n $stage ]]; then
 echo "$commit" > "staged-$REVISION"
 echo "Prepared PostgreSQL release $REVISION"
 exit 0
fi
if ! docker compose up --wait --wait-timeout 75 -d --pull never ||
 ! (check_web || { sleep 2; check_web; } || { sleep 4; check_web; }); then
 if [[ $previous =~ ^[0-9a-f]{40}$ && -f releases/$previous/postgres-v2 ]]; then
  REVISION="$previous" docker compose up --wait --wait-timeout 75 -d --pull never
 else
  echo "Cannot safely roll back this database. Leaving latest containers in place for retry." >&2
 fi
 exit 1
fi
touch "$dir/postgres-v2"
if [[ $previous != "$REVISION" ]]; then echo "$previous" > previous; fi
echo "$REVISION" > current.new
mv current.new current
bash ingress.sh
curl -fsS --retry 8 --retry-delay 3 --retry-all-errors --max-time 12 https://judge.shitpool.click/api/health | jq -e '.ok==true'
echo "$commit" > channel-head
echo "Maggot Judge running $REVISION"
git --git-dir=channel.git gc --auto
