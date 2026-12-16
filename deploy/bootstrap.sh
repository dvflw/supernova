#!/bin/bash
# Sets up a fresh Ubuntu 24.04 droplet to run Supernova. Run it once, as root,
# from the droplet's console:
#
#   curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/bootstrap.sh | sudo APP_URL=https://supernova.dvflw.co bash
#
# It installs Docker, adds swap and a firewall that lets only SSH in, writes
# /opt/supernova/.env with fresh secrets, asks for the Cloudflare Tunnel token
# (without echoing it), and starts the stack. A cron job then pulls main every
# 5 minutes. Running it again keeps the existing .env.
set -euo pipefail

# Everything runs inside main, so bash reads the whole script before any
# command can consume stdin when it is piped in from curl.
main() {

APP_URL=${APP_URL:?Set APP_URL, for example APP_URL=https://supernova.dvflw.co}
IMAGE=ghcr.io/dvflw/supernova:main
RAW=https://raw.githubusercontent.com/dvflw/supernova/main/deploy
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

echo "==> Firewall: SSH in, nothing else (traffic arrives through the Tunnel)"
ufw default deny incoming
ufw default allow outgoing
ufw allow OpenSSH
ufw --force enable

echo "==> Docker"
command -v docker >/dev/null || curl -fsSL https://get.docker.com | sh

mkdir -p "$DIR"
cd "$DIR"

cat > update.sh <<'UPDATE'
#!/bin/sh
# Pulls the latest compose file and image from main, then restarts what changed.
set -eu
cd /opt/supernova
curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/compose.yml -o compose.yml.new \
    && mv compose.yml.new compose.yml
docker compose pull -q
docker compose up -d --remove-orphans
docker image prune -f >/dev/null
UPDATE
chmod 750 update.sh
curl -fsSL "$RAW/bootstrap.sh" -o bootstrap.sh && chmod 750 bootstrap.sh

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
TUNNEL_TOKEN=
ENV
fi

if ! grep -q '^TUNNEL_TOKEN=.' .env; then
    echo "==> Cloudflare Tunnel token"
    echo "    Paste only the token (the long eyJ... string). It won't be shown."
    read -rsp "    Token: " token < /dev/tty; echo
    [[ "$token" =~ ^[A-Za-z0-9._=-]+$ ]] || { echo "That doesn't look like a tunnel token. Run this script again."; exit 1; }
    sed -i "s|^TUNNEL_TOKEN=.*|TUNNEL_TOKEN=$token|" .env
fi

echo "==> Starting Supernova"
./update.sh

echo "*/5 * * * * root $DIR/update.sh >> /var/log/supernova-update.log 2>&1" > /etc/cron.d/supernova-update

echo
docker compose ps
echo
echo "Done. Once the tunnel route points $APP_URL at http://app:8000, open $APP_URL and create the first account."
}

main "$@"
