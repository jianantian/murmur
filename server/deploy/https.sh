#!/usr/bin/env bash
# Optional argument: the signed application-identifier for the iOS app.
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
domain="${MURMUR_DOMAIN:?Set MURMUR_DOMAIN (e.g. murmur.example.com)}"
site=/etc/nginx/sites-available/murmur.conf
enabled=/etc/nginx/sites-enabled/murmur.conf
webroot=/var/www/murmur-acme
cert=/etc/letsencrypt/live/$domain
marker='# Managed Murmur ingress'
links=/var/www/murmur-links
app_id=${1:-}
if (( $# > 1 )) || [[ -n "$app_id" && ! "$app_id" =~ ^[A-Z0-9]{10}\.com\.murmur\.app\.dev$ ]] ||
    [[ "$app_id" == FAKETEAMID.* ]]; then
  echo "Expected the signed iPhone application-identifier for com.murmur.app.dev" >&2
  exit 1
fi
[[ $EUID == 0 ]] || { echo "Run with sudo" >&2; exit 1; }
[[ ! -L $site && ( ! -e $site || $(head -1 "$site") == "$marker" ) ]]
[[ ! -e $enabled && ! -L $enabled || $(readlink "$enabled") == "$site" ]]
if [[ -n "${MURMUR_EXPECTED_IP:-}" ]]; then
  getent ahostsv4 "$domain" | awk '{print $1}' | grep -Fx "$MURMUR_EXPECTED_IP" >/dev/null || {
    echo "DNS for $domain is not pointing to $MURMUR_EXPECTED_IP" >&2; exit 1;
  }
fi
curl -fsS --max-time 5 http://127.0.0.1:19000/health >/dev/null
install -d -m 755 "$webroot"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [[ -f $site ]]; then cp "$site" "$tmp/original"; fi
install_site() {
  install -m 644 "$tmp/site" "$site"
  if [[ ! -L $enabled ]]; then ln -s "$site" "$enabled"; fi
  if ! nginx -t || ! systemctl reload nginx; then
    if [[ -f $tmp/original ]]; then
      install -m 644 "$tmp/original" "$site"
    else
      rm -f "$enabled" "$site"
    fi
    exit 1
  fi
}
cat >"$tmp/site" <<CONF
$marker
server {
    listen 80;
    listen [::]:80;
    server_name $domain;
    location ^~ /.well-known/acme-challenge/ {
        root $webroot;
        try_files \$uri =404;
    }
    location / { return 308 https://$domain\$request_uri; }
}
CONF
if [[ ! -s $cert/fullchain.pem || ! -s $cert/privkey.pem ]]; then
  install_site
  certbot certonly --non-interactive --webroot -w "$webroot" -d "$domain" --cert-name "$domain" \
    --deploy-hook "systemctl reload nginx"
fi
cat >>"$tmp/site" <<CONF
server {
    listen 443 ssl http2;
    listen [::]:443 ssl http2;
    server_name $domain;
    ssl_certificate $cert/fullchain.pem;
    ssl_certificate_key $cert/privkey.pem;
    ssl_protocols TLSv1.2 TLSv1.3;
    client_max_body_size 8m;
    access_log off;
    location = /.well-known/apple-app-site-association {
        alias $links/apple-app-site-association;
        default_type application/json;
        add_header Cache-Control "public, max-age=900";
    }
    location = /oauth/callback {
        default_type text/plain;
        charset utf-8;
        add_header X-Content-Type-Options nosniff always;
        add_header Cache-Control no-store always;
        add_header Referrer-Policy no-referrer always;
        return 200 "请返回 Murmur 完成登录。\n\n若使用调试版，请复制当前页面的完整网址，切回 Murmur 并长按登录回调输入框，选择「粘贴」。\n\n网址包含一次性授权信息，请勿分享。";
    }
    location = /api/v1/fragments/voice/stream {
        proxy_pass http://127.0.0.1:19000;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$remote_addr;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header Upgrade \$http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 250s;
    }
    location ~ ^/(health$|api/v1/) {
        proxy_pass http://127.0.0.1:19000;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Forwarded-For \$remote_addr;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header Connection "";
        proxy_read_timeout 180s;
    }
    location / { return 404; }
}
CONF
if [[ -n "$app_id" ]]; then
  install -d -m 755 "$links"
  printf '{"applinks":{"details":[{"appIDs":["%s"],"components":[{"/":"/oauth/callback"}]}]}}\n' \
    "$app_id" >"$tmp/aasa"
  install -m 644 "$tmp/aasa" "$links/.aasa-next"
  mv -f "$links/.aasa-next" "$links/apple-app-site-association"
fi
install_site
curl -fsS --resolve "$domain:443:127.0.0.1" -o /dev/null -w '%{content_type}\n' \
  "https://$domain/oauth/callback" | grep -Eiq '^text/plain; charset=utf-8$'
curl -fsS --resolve "$domain:443:127.0.0.1" "https://$domain/health"
if [[ -n "$app_id" ]]; then
  curl -fsS --resolve "$domain:443:127.0.0.1" "https://$domain/.well-known/apple-app-site-association" |
    cmp "$tmp/aasa" -
  echo " AASA verified for $app_id"
fi
