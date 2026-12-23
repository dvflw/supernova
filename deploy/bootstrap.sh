#!/bin/bash
# Sets up a fresh Ubuntu 24.04 droplet to run Supernova. Run it once, as root,
# from the droplet's console:
#
#   curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/bootstrap.sh | sudo APP_URL=https://supernova.dvflw.co bash
#
# Without Cloudflare, also set PUBLIC_IP to the server's address. Caddy then
# answers the internet itself, and nothing asks for a tunnel token.
#
# It installs Docker (deploy.sh then adds gVisor), adds swap and a firewall
# that lets only SSH in, writes /opt/supernova/.env with fresh secrets, asks
# for the Cloudflare Tunnel token (without echoing it), and starts the stack. A cron job then pulls main every
# 5 minutes. Running it again keeps the existing .env.
set -euo pipefail

# Everything runs inside main, so bash reads the whole script before any
# command can consume stdin when it is piped in from curl.
main() {

APP_URL=${APP_URL:?Set APP_URL, for example APP_URL=https://supernova.dvflw.co}
PUBLIC_IP=${PUBLIC_IP:-}
IMAGE=ghcr.io/dvflw/supernova:main
DIR=/opt/supernova

[[ $EUID -eq 0 ]] || { echo "Run as root (sudo)."; exit 1; }

echo "==> Packages and automatic security updates"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -yq ca-certificates curl ufw unattended-upgrades openssl

echo "==> Swap (2 GB)"
if ! swapon --show | grep -q /swapfile; then
    fallocate -l 2G /swapfile && chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
    grep -q '^/swapfile' /etc/fstab || echo '/swapfile none swap sw 0 0' >> /etc/fstab
fi

echo "==> Firewall: SSH in${PUBLIC_IP:+, and web visitors on 80 and 443}"
ufw default deny incoming
ufw default allow outgoing
ufw allow OpenSSH
[[ -n $PUBLIC_IP ]] && { ufw allow 80/tcp; ufw allow 443; }
ufw --force enable

echo "==> Docker"
command -v docker >/dev/null || curl -fsSL https://get.docker.com | sh

mkdir -p "$DIR"
cd "$DIR"

# update.sh fetches the latest deploy files from main, then runs deploy.sh,
# which only does work when main has a new image (or with --restart).
cat > update.sh <<'UPDATE'
#!/bin/sh
set -eu
cd /opt/supernova
raw=https://raw.githubusercontent.com/dvflw/supernova/main/deploy
mkdir -p caddy
for file in stack.yml direct.yml deploy.sh bootstrap.sh caddy/Caddyfile; do
    curl -fsSL "$raw/$file" -o "$file.new" && mv "$file.new" "$file"
done
chmod 750 deploy.sh bootstrap.sh
exec ./deploy.sh "$@"
UPDATE
chmod 750 update.sh
mkdir -p caddy
[[ -f caddy/upstream.caddy ]] || printf 'handle {\n\treverse_proxy app_blue:8000\n}\n' > caddy/upstream.caddy

echo "==> Waiting for the image $IMAGE"
for _ in $(seq 60); do
    docker pull -q "$IMAGE" >/dev/null 2>&1 && break
    echo "    not published yet, retrying in 30s"
    sleep 30
done
docker image inspect "$IMAGE" >/dev/null || { echo "Couldn't pull $IMAGE. Is the package public?"; exit 1; }

if [[ ! -f .env ]]; then
    echo "==> Writing .env with new secrets"
    DB_PASSWORD=$(openssl rand -hex 24)
    APP_KEY=$(docker run --rm "$IMAGE" supernova key:generate --show)
    umask 077
    cat > .env <<ENV
APP_NAME=Supernova
APP_ENV=production
APP_DEBUG=false
APP_URL=$APP_URL
APP_KEY=$APP_KEY
LOG_LEVEL=info
OTEL_SDK_DISABLED=true
DB_CONNECTION=postgres
DB_PASSWORD=$DB_PASSWORD
DATABASE_URL=postgres://supernova:$DB_PASSWORD@postgres/supernova
QUEUE_CONNECTION=database
CACHE_STORE=database
SESSION_DRIVER=database
MAIL_MAILER=log
PUBLIC_IP=$PUBLIC_IP
TUNNEL_TOKEN=
ENV
fi

if ! grep -q '^TUNNEL_TOKEN=.' .env && ! grep -q '^PUBLIC_IP=.' .env; then
    echo "==> Cloudflare Tunnel token"
    echo "    Paste only the token (the long eyJ... string). It won't be shown."
    read -rsp "    Token: " token < /dev/tty; echo
    [[ "$token" =~ ^[A-Za-z0-9._=-]+$ ]] || { echo "That doesn't look like a tunnel token. Run this script again."; exit 1; }
    sed -i "s|^TUNNEL_TOKEN=.*|TUNNEL_TOKEN=$token|" .env
fi

# A droplet set up before blue/green deploys has a single "app" container.
# Stop it here; the new stack takes over the same database and volumes.
if [[ -f compose.yml ]]; then
    echo "==> Moving to blue/green deploys"
    docker compose -f compose.yml rm -sf app || true
    rm -f compose.yml
fi

echo "==> Starting Supernova"
./update.sh

echo "*/5 * * * * root $DIR/update.sh >> /var/log/supernova-update.log 2>&1" > /etc/cron.d/supernova-update

echo
docker compose -f stack.yml --env-file .env --env-file state.env ps
echo
if grep -q '^PUBLIC_IP=.' .env; then
    echo "Done. Once $APP_URL's DNS points at this server, open it and create the first account."
else
    echo "Done. Once the tunnel route points $APP_URL at http://app:8000, open $APP_URL and create the first account."
fi
}

main "$@"
