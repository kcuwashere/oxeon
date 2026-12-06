#!/usr/bin/env bash
# Uploads website/ to the VPS. The server must already be set up with
# deploy/oxeon-web/install.sh.
#
#   OXEON_VPS=user@host deploy/deploy-website.sh
#   OXEON_VPS=user@host OXEON_SSH_KEY=~/.ssh/key deploy/deploy-website.sh
set -euo pipefail
cd "$(dirname "$0")/.."

host=${OXEON_VPS:?set OXEON_VPS to the server, e.g. OXEON_VPS=user@host}
ssh_cmd="ssh -o BatchMode=yes"
if [ -n "${OXEON_SSH_KEY:-}" ]; then
  ssh_cmd="$ssh_cmd -i $OXEON_SSH_KEY"
fi

# The generated pages aren't in git: build them, and check the committed ones.
python3 scripts/build-website.py
python3 scripts/build-website.py --check

# The playground isn't in git: it's built by scripts/build-playground.sh.
# Without it, the upload (with --delete) would remove /play/ from the site.
if [ ! -f website/play/index.html ]; then
  echo "website/play/ isn't built: run scripts/build-playground.sh first" >&2
  exit 1
fi

# Upload a minified copy; the files in website/ stay readable.
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
python3 scripts/minify-website.py "$stage/site"

rsync -rlptz --delete --chmod=D755,F644 -e "$ssh_cmd" "$stage/site/" "$host:/srv/oxeon/site/"
echo "Deployed website/ to $host:/srv/oxeon/site/"

# Tell IndexNow search engines (Bing, Yandex, Seznam, Naver, Yep; Bing's index
# also feeds DuckDuckGo, Yahoo and Ecosia) that the pages changed. The key is
# the name of website/<key>.txt. Google doesn't use IndexNow; it finds the site
# through the sitemap and links to it.
key_file=$(find website -maxdepth 1 -regextype posix-extended -regex '.*/[0-9a-f]{32}\.txt' | head -n1)
if [ -n "$key_file" ]; then
  key=$(basename "$key_file" .txt)
  urls=$(grep -o '<loc>[^<]*</loc>' website/sitemap.xml | sed -E 's|</?loc>||g; s|.*|"&"|' | paste -sd, -)
  status=$(curl -sS -o /dev/null -w '%{http_code}' -X POST https://api.indexnow.org/indexnow \
    -H 'Content-Type: application/json; charset=utf-8' \
    -d "{\"host\":\"oxeon.dev\",\"key\":\"$key\",\"keyLocation\":\"https://oxeon.dev/$key.txt\",\"urlList\":[$urls]}" || true)
  echo "IndexNow ping: HTTP $status (200 or 202 means accepted)"
fi
