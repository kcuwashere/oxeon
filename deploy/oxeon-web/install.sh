#!/usr/bin/env bash
# One-time (and re-runnable) server setup for oxeon-web. Run as root on the VPS
# from a directory containing nginx.conf, oxeon-web.service and
# certbot-deploy.sh. Needs nginx (with its own nginx.service masked: ports 80
# and 443 aren't ours) and certbot.
set -euo pipefail
cd "$(dirname "$0")"

install -d -m 755 /etc/oxeon-web /srv/oxeon/site /srv/oxeon/acme
install -d -m 700 /etc/oxeon-web/tls
install -m 644 nginx.conf /etc/oxeon-web/nginx.conf
install -m 644 oxeon-web.service /etc/systemd/system/oxeon-web.service
install -m 755 certbot-deploy.sh /etc/oxeon-web/certbot-deploy.sh

# Cloudflare's address ranges: used to allow only Cloudflare to connect, and
# to log visitors' real addresses.
v4=$(curl -fsS https://www.cloudflare.com/ips-v4)
v6=$(curl -fsS https://www.cloudflare.com/ips-v6)
{ for r in $v4 $v6; do echo "$r 1;"; done; } > /etc/oxeon-web/cloudflare-ips.conf.new
{ for r in $v4 $v6; do echo "set_real_ip_from $r;"; done; } > /etc/oxeon-web/cloudflare-realip.conf.new
[ "$(wc -l < /etc/oxeon-web/cloudflare-ips.conf.new)" -gt 10 ] || { echo "Cloudflare IP list looks wrong" >&2; exit 1; }
mv /etc/oxeon-web/cloudflare-ips.conf.new /etc/oxeon-web/cloudflare-ips.conf
mv /etc/oxeon-web/cloudflare-realip.conf.new /etc/oxeon-web/cloudflare-realip.conf

# Until the Let's Encrypt certificate below is there, a self-signed one lets
# nginx start (Cloudflare's SSL mode "Full (strict)" refuses it with a 526).
if [ ! -f /etc/oxeon-web/tls/cert.pem ]; then
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 \
    -subj "/CN=oxeon.dev" -addext "subjectAltName=DNS:oxeon.dev,DNS:www.oxeon.dev" \
    -keyout /etc/oxeon-web/tls/key.pem -out /etc/oxeon-web/tls/cert.pem 2>/dev/null
  chmod 600 /etc/oxeon-web/tls/key.pem
fi

systemctl daemon-reload
systemctl enable oxeon-web.service
if systemctl is-active --quiet oxeon-web.service; then
  systemctl reload oxeon-web.service
else
  systemctl start oxeon-web.service
fi

# The origin certificate: Let's Encrypt's, which "Full (strict)" accepts. Its
# HTTP-01 challenge comes through Cloudflare as plain HTTP to this port, and
# nginx.conf's @plain_http serves certbot's files from /srv/oxeon/acme (so
# Cloudflare's "Always Use HTTPS" must stay off). certbot.timer renews it, and
# the deploy hook copies it to /etc/oxeon-web/tls/ and reloads oxeon-web.
if [ ! -d /etc/letsencrypt/live/oxeon.dev ]; then
  if ! certbot certonly --webroot -w /srv/oxeon/acme -d oxeon.dev -d www.oxeon.dev \
      --cert-name oxeon.dev --non-interactive --agree-tos --register-unsafely-without-email \
      --deploy-hook /etc/oxeon-web/certbot-deploy.sh; then
    echo "No Let's Encrypt certificate: oxeon.dev must point here through Cloudflare." >&2
    echo "Serving the self-signed one; re-run install.sh once it does." >&2
  fi
fi
systemctl --no-pager --lines=0 status oxeon-web.service
