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

rsync -rlptz --delete --chmod=D755,F644 --exclude README.md -e "$ssh_cmd" website/ "$host:/srv/oxeon/site/"
echo "Deployed website/ to $host:/srv/oxeon/site/"
