#!/bin/bash
# Installs Supernova on this machine the way a new server does it, answering
# the installer's pages with curl. It needs root, Docker, ports 80, 443 and
# 5000, and a built app (`npm run build` and `cargo build`). CI gives it a
# server of its own: `tests/server.sh tests/install.sh`.
set -euo pipefail

cd "$(dirname "$0")/.."
REPO=$PWD
HOST=supernova.localhost
export SUPERNOVA_DIR SUPERNOVA_IMAGE=localhost:5000/supernova:main SETUP_NO_CRON=1
SUPERNOVA_DIR=$(mktemp -d)
JAR=$(mktemp)

step() { echo "==> $*"; }
fail() {
    echo "FAILED: $*"
    docker ps -a
    tail -n 60 "$SUPERNOVA_DIR/setup.log" || true
    for name in $(docker ps -a --format '{{.Names}}' | grep '^supernova'); do
        echo "--- $name"
        docker logs --tail 15 "$name" 2>&1 || true
    done
    exit 1
}

# Asks for a page, or posts to it as a browser on the same site would.
get() { curl -ks -b "$JAR" -c "$JAR" "$@"; }
post() {
    local url=$1 field fields=()
    shift
    for field in "$@"; do fields+=(--data-urlencode "$field"); done
    curl -ks -o /dev/null -w '%{http_code}' -b "$JAR" -c "$JAR" -H 'Sec-Fetch-Site: same-origin' "${fields[@]}" -X POST "$url"
}
# The page at $1 is the component $2.
shows() { get "$1" | grep -Eq "${2/\//\\\\?/}"; }
eventually() {
    local until=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS < until)) || fail "timed out: $*"
        sleep 1
    done
}

step "An image of this checkout, in a registry of its own"
context=$(mktemp -d)
cp target/debug/supernova "$context/"
cp -r public "$context/public"
cp -r resources/views "$context/views"
cat > "$context/Dockerfile" <<'DOCKERFILE'
FROM mirror.gcr.io/library/ubuntu:24.04
RUN apt-get update -q && apt-get install -yq --no-install-recommends ca-certificates curl tzdata && useradd --system --uid 10001 --home /app supernova
WORKDIR /app
COPY supernova /usr/local/bin/supernova
COPY public ./public
COPY views ./resources/views
RUN mkdir -p storage/app storage/logs && chown -R supernova storage
USER supernova
ENV APP_ENV=production APP_DEBUG=false SERVER_HOST=0.0.0.0 SERVER_PORT=8000 APP_BASE_PATH=/app
HEALTHCHECK --interval=5s --timeout=3s --start-period=20s CMD curl -fsS http://127.0.0.1:8000/up || exit 1
CMD ["supernova"]
DOCKERFILE
docker run -d --name sn-test-registry -p 127.0.0.1:5000:5000 mirror.gcr.io/library/registry:2 > /dev/null
docker build -q -t "$SUPERNOVA_IMAGE" "$context"
eventually 30 curl -fs -o /dev/null http://localhost:5000/v2/
docker push -q "$SUPERNOVA_IMAGE"

step "The installer starts and gives out a code"
cp -r "$REPO"/deploy/{stack.yml,direct.yml,setup.yml,deploy.sh,setup.sh,caddy} "$SUPERNOVA_DIR/"
printf 'handle {\n\treverse_proxy app_blue:8000\n}\n' > "$SUPERNOVA_DIR/caddy/upstream.caddy"
code=$("$SUPERNOVA_DIR/setup.sh" --code | tail -n 1)
[[ $code =~ ^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$ ]] || fail "odd code: $code"
"$SUPERNOVA_DIR/setup.sh" > "$SUPERNOVA_DIR/setup.log" 2>&1 &
eventually 90 shows http://localhost/install install/Unlock

step "Only the right code opens it"
post http://localhost/install/unlock code=aaaa-bbbb-cccc > /dev/null
shows http://localhost/install install/Unlock || fail "a wrong code opened it"
[[ $(post http://localhost/install/address host=$HOST) == 403 ]] || fail "took an address without the code"
post http://localhost/install/unlock "code=$code" > /dev/null
shows http://localhost/install install/Index || fail "the code didn't open it"
[[ $(post http://localhost/install/launch database=local queue=redis) == 409 ]] || fail "launched without HTTPS"

step "It answers over HTTPS at the address"
post http://localhost/install/address host=$HOST > /dev/null
eventually 60 shows "https://$HOST/install" install/Unlock
eventually 30 grep -q ready "$SUPERNOVA_DIR/setup/status/address"

step "It launches with Postgres and Redis here, also after a try that failed"
digest=$(docker image inspect --format '{{index .RepoDigests 0}}' "$SUPERNOVA_IMAGE")
echo "FAILED_IMAGE=$digest" > "$SUPERNOVA_DIR/state.env"
post "https://$HOST/install/unlock" "code=$code" > /dev/null
post "https://$HOST/install/launch" database=local queue=redis > /dev/null
eventually 240 shows "https://$HOST/register" auth/Register
eventually 60 test ! -e "$SUPERNOVA_DIR/setup"
docker ps --format '{{.Names}}' | grep -q '^supernova-redis-1$' || fail "Redis isn't running"
if docker ps -a --format '{{.Names}}' | grep -q '^supernova-setup'; then fail "the installer is still here"; fi

step "Only the code's owner gets the first account"
account=(name=Sam email=sam@example.com password=a-long-password-1 password_confirmation=a-long-password-1)
post "https://$HOST/register" "${account[@]}" code=nope > /dev/null
shows "https://$HOST/register" auth/Register || fail "registered without the code"
post "https://$HOST/register" "${account[@]}" "code=$code" > /dev/null
shows "https://$HOST/setup" setup/Index || fail "no setup after registering"

step "A worker picks a job up from Redis"
post "https://$HOST/setup" preset=custom > /dev/null
post "https://$HOST/setup/launch" > /dev/null
worker_ran() { get "https://$HOST/setup" | sed 's/&quot;/"/g' | grep -Eq 'background worker","status":"done"'; }
eventually 60 worker_ran

step "Another update changes nothing"
"$SUPERNOVA_DIR/deploy.sh"
shows "https://$HOST/setup" setup/Index || fail "gone after an update"
echo "Installed."
