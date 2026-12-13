#!/bin/bash
set -euo pipefail
cd /opt/maggot-judge
umask 077
exec 9>deploy.lock
flock -n 9 || exit 0
export GIT_TERMINAL_PROMPT=0
previous=$(cat current 2>/dev/null || true)
url=https://github.com/Xiangrui2026/maggot-judge.git
if [[ $previous =~ ^[0-9a-f]{40}$ ]]; then
 bash ingress.sh
fi
test -d channel.git || git init -q --bare channel.git
repo=(git --git-dir=channel.git)
head=$(timeout 35 git ls-remote --exit-code "$url" refs/heads/production | cut -f1)
[[ $head =~ ^[0-9a-f]{40}$ ]]
if [[ $head = "$(cat channel-head 2>/dev/null || true)" && $previous =~ ^[0-9a-f]{40}$ ]]; then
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
if [[ -s ai.env && ! -f imported ]]; then
 # Only this transient, non-network-facing bootstrap process reads the old key.
 docker compose run --rm -T --no-deps --env-from-file ai.env api --import-config
 touch imported
fi
if ! docker compose up --wait --wait-timeout 75 -d --pull never ||
 ! docker compose exec -T web wget -qO- http://127.0.0.1:8080/ | grep -q 'mj-root'; then
 if [[ $previous =~ ^[0-9a-f]{40}$ ]]; then
  REVISION="$previous" docker compose up --wait --wait-timeout 75 -d --pull never
 fi
 exit 1
fi
echo "$previous" > previous
echo "$REVISION" > current.new
mv current.new current
bash ingress.sh
curl -fsS --retry 8 --retry-delay 3 --retry-all-errors --max-time 12 https://judge.shitpool.click/api/health | jq -e '.ok==true'
echo "$commit" > channel-head
echo "Maggot Judge running $REVISION"
git --git-dir=channel.git gc --auto
