#!/bin/bash
# Zero-downtime update of Supernova on the droplet. Cron runs this every 5
# minutes from /opt/supernova (see bootstrap.sh); it does nothing unless main
# has a new image, or it's run with --restart.
#
#   1. Pull ghcr.io/dvflw/supernova:main and pin it by digest.
#   2. Run migrations with the new image. (Write migrations expand-then-contract,
#      so the version still serving keeps working against the new schema.)
#   3. Start the idle slot with the new image and wait for its health check.
#   4. Point Caddy at it (a graceful reload), restart the worker, the
#      scheduler, the builder, the runtime worker and the monitor, then stop
#      the old slot, which finishes its in-flight requests first. A build cut off by the restart runs again.
#
# If the new slot never gets healthy, the old slot keeps serving, the digest is
# remembered as failed, and it isn't retried until main has another image.
set -euo pipefail

main() {
    # --restart redeploys the live image into the other slot, for example to
    # pick up a changed .env, without downtime.
    local restart=${1:-}
    local dir=${SUPERNOVA_DIR:-/opt/supernova}
    local image=${SUPERNOVA_IMAGE:-ghcr.io/dvflw/supernova:main}
    cd "$dir"

    exec 9> "$dir/.deploy.lock"
    flock -n 9 || { log "another deploy is running"; exit 0; }

    # state.env remembers the live slot and each slot's image between runs.
    ACTIVE='' CURRENT_IMAGE='' FAILED_IMAGE='' BLUE_IMAGE=$image GREEN_IMAGE=$image DOCKER_GID=0
    # shellcheck source=/dev/null
    [[ -f state.env ]] && source state.env

    sandbox

    # With PUBLIC_IP in .env, Caddy answers the internet itself (direct.yml).
    # The tunnel is only started when there's a token for it.
    local files=(-f stack.yml) edge=(caddy)
    if grep -q '^PUBLIC_IP=.' .env; then
        [[ -f direct.yml ]] || { log "PUBLIC_IP is set, but direct.yml is missing; run bootstrap.sh again"; return 1; }
        files+=(-f direct.yml)
    fi
    grep -q '^TUNNEL_TOKEN=.' .env && edge+=(cloudflared)
    # What .env has Supernova keep here, rather than on another server.
    local data=() profiles=()
    grep -Eq '^DATABASE_URL=.*@postgres[:/]' .env && data+=(postgres)
    grep -Eq '^REDIS_URL=.*redis://([^@/]*@)?redis(:|/|$)' .env && data+=(redis)
    local service
    for service in "${data[@]}"; do profiles+=(--profile "$service"); done
    compose() { docker compose "${files[@]}" "${profiles[@]}" --env-file .env --env-file state.env "$@"; }
    # The builder and the runtime worker reach Docker through its socket, as its
    # group.
    DOCKER_GID=$(stat -c %g /var/run/docker.sock)
    mkdir -p caddy/sites
    save

    local new
    if [[ $restart == --restart && -n $CURRENT_IMAGE ]]; then
        new=$CURRENT_IMAGE
    else
        docker pull -q "$image" > /dev/null
        new=$(docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$image" \
            | grep -m1 "^${image%:*}@")
    fi

    # Keep the shared services up (and current) whether or not the app changes.
    [[ ${#data[@]} -eq 0 ]] || compose up -d --wait "${data[@]}"
    compose up -d "${edge[@]}"
    # A recreated Caddy loses the site networks Supernova joined it to, so
    # join them again; otherwise Next.js sites can't be reached.
    local caddy
    caddy=$(compose ps -q caddy)
    for net in $(docker network ls -q --filter label=dev.supernova.site); do
        docker network connect "$net" "$caddy" 2>/dev/null || true
    done
    # Older installs sent every hostname to the dashboard; only its own does now.
    if [[ -n $ACTIVE ]] && upstream "$ACTIVE"; then
        compose exec -T caddy caddy reload --config /etc/caddy/Caddyfile
    fi
    # Builds run in DigitalOcean MicroVMs. The local BuildKit sandbox is a
    # fallback that only runs when .env sets BUILDKIT_HOST (it needs 1.5 GB).
    if grep -q '^BUILDKIT_HOST=.' .env; then
        compose --profile buildkit up -d buildkitd
    else
        compose --profile buildkit rm -sf buildkitd > /dev/null 2>&1 || true
    fi
    # The log collector became the `monitor` service; remove the old one.
    docker rm -f supernova-logs-1 > /dev/null 2>&1 || true

    if [[ $new == "$CURRENT_IMAGE" && -n $ACTIVE && $restart != --restart ]]; then
        compose up -d "app_$ACTIVE" worker scheduler builder runtime monitor
        return 0
    fi
    if [[ $new == "$FAILED_IMAGE" && $restart != --restart ]]; then
        log "skipping $new: it failed its health check before"
        return 0
    fi

    local old=$ACTIVE next=blue
    [[ $old == blue ]] && next=green
    log "deploying $new to app_$next (live: ${old:-none})"

    if [[ $next == blue ]]; then BLUE_IMAGE=$new; else GREEN_IMAGE=$new; fi
    save

    log "running migrations"
    compose run --rm --no-deps --entrypoint supernova "app_$next" migrate --force

    if ! compose up -d --wait --wait-timeout 120 "app_$next"; then
        log "app_$next never got healthy; app_${old:-none} keeps serving"
        compose logs --tail 50 "app_$next" || true
        compose stop "app_$next" || true
        FAILED_IMAGE=$new
        save
        return 1
    fi

    upstream "$next" || true
    compose exec -T caddy caddy reload --config /etc/caddy/Caddyfile
    ACTIVE=$next CURRENT_IMAGE=$new FAILED_IMAGE=''
    save

    compose up -d worker scheduler builder runtime monitor
    [[ -n $old ]] && compose stop "app_$old"

    docker image prune -f > /dev/null
    log "app_$next is live with $new"
}

# Writes caddy/upstream.caddy, which sends the dashboard's own hostname (from
# APP_URL) to app_$1 and answers any other hostname without a site route with
# a 404, so a hostname routed through the tunnel by mistake never gets the
# dashboard without Cloudflare Access. On a server that answers the internet
# itself, it also has Caddy get the dashboard's certificate. Returns 1 when
# nothing changed.
upstream() {
    local slot=$1 host file=caddy/upstream.caddy https=caddy/sites/dashboard.https changed=1
    host=$(sed -nE 's#^APP_URL=["'\'']?https?://([^/:"'\'']+).*#\1#p' .env | head -n1)
    if [[ -n $host ]]; then
        printf '@dashboard host %s\nhandle @dashboard {\n\treverse_proxy app_%s:8000\n}\nhandle {\n\trespond "Not found" 404\n}\n' "$host" "$slot" > "$file.new"
    else
        log "APP_URL has no hostname; every hostname gets the dashboard"
        printf 'handle {\n\treverse_proxy app_%s:8000\n}\n' "$slot" > "$file.new"
    fi
    if cmp -s "$file.new" "$file"; then
        rm -f "$file.new"
    else
        mv "$file.new" "$file"
        changed=0
    fi

    # The dashboard gets its own certificate too, unless the tunnel serves it.
    if [[ -n $host ]] && grep -q '^PUBLIC_IP=.' .env && ! grep -q '^TUNNEL_TOKEN=.' .env; then
        printf '%s {\n\timport supernova_edge\n}\n' "$host" > "$https.new"
    else
        : > "$https.new"
    fi
    if [[ ! -s $https.new && ! -e $https ]] || cmp -s "$https.new" "$https"; then
        rm -f "$https.new"
    else
        mv "$https.new" "$https"
        changed=0
    fi
    return "$changed"
}

save() {
    cat > state.env.new <<STATE
ACTIVE=$ACTIVE
CURRENT_IMAGE=$CURRENT_IMAGE
FAILED_IMAGE=$FAILED_IMAGE
BLUE_IMAGE=$BLUE_IMAGE
GREEN_IMAGE=$GREEN_IMAGE
DOCKER_GID=$DOCKER_GID
STATE
    mv state.env.new state.env
}

log() { echo "$(date -u +%FT%TZ) $*"; }

# Makes sure Docker has gVisor's `runsc` runtime, which DockerDriver uses
# for every Next.js site container when Docker lists it (a user-space kernel
# between the site and the droplet). Installed from gVisor's APT repository,
# and unattended-upgrades is allowed to keep it current. Docker picks up the new runtime on
# a reload (SIGHUP), which leaves running containers alone; sites move into
# the sandbox on their next deploy. A failure here is logged, never fatal.
sandbox() {
    # unattended-upgrades only takes Ubuntu's own repositories unless told
    # otherwise; this lets it update runsc from gVisor's (matched by host,
    # since that's what the source line names).
    if [[ -f /etc/apt/sources.list.d/gvisor.list && ! -f /etc/apt/apt.conf.d/51supernova-gvisor ]]; then
        printf 'Unattended-Upgrade::Origins-Pattern {\n\t"site=storage.googleapis.com";\n};\n' \
            > /etc/apt/apt.conf.d/51supernova-gvisor
    fi
    docker info --format '{{json .Runtimes}}' 2>/dev/null | grep -q '"runsc"' && return 0
    log "installing gVisor (runsc)"
    (
        set -e
        export DEBIAN_FRONTEND=noninteractive
        if ! command -v runsc > /dev/null; then
            curl -fsSL https://gvisor.dev/archive.key \
                | gpg --batch --yes --dearmor -o /usr/share/keyrings/gvisor-archive-keyring.gpg
            echo "deb [arch=$(dpkg --print-architecture) signed-by=/usr/share/keyrings/gvisor-archive-keyring.gpg] https://storage.googleapis.com/gvisor/releases release main" \
                > /etc/apt/sources.list.d/gvisor.list
            apt-get update -q
            apt-get install -yq runsc
            printf 'Unattended-Upgrade::Origins-Pattern {\n\t"site=storage.googleapis.com";\n};\n' \
                > /etc/apt/apt.conf.d/51supernova-gvisor
        fi
        runsc install
        systemctl reload docker
    ) || { log "couldn't install gVisor; sites keep the default runtime"; return 0; }
    docker info --format '{{json .Runtimes}}' | grep -q '"runsc"' \
        && log "gVisor ready; Next.js sites use it from their next deploy" \
        || log "gVisor installed, but Docker needs a restart to list it"
}

main "$@"
