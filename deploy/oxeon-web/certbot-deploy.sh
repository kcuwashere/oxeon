#!/bin/sh
# certbot's deploy hook (install.sh installs it in /etc/oxeon-web/): puts a new
# or renewed certificate where oxeon-web reads it, and reloads the server.
set -eu
install -m 644 "$RENEWED_LINEAGE/fullchain.pem" /etc/oxeon-web/tls/cert.pem
install -m 600 "$RENEWED_LINEAGE/privkey.pem" /etc/oxeon-web/tls/key.pem
systemctl reload oxeon-web.service
