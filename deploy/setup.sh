#!/bin/bash
# Sets a new server up from the browser. bootstrap.sh starts it, as a systemd
# unit, on a server that has no .env yet.
#
# It runs Supernova's own image as an installer (setup.yml), with no database
# and no access to Docker. The installer's pages leave each answer as a file
# in setup/requests. This script checks the answer again, acts on it, and
# reports in setup/status, which the installer can only read:
#
#   address  Gets a certificate for the dashboard's hostname.
#   launch   Writes .env, starts the database, creates the tables, and hands
#            over to deploy.sh. Then setup is over, and this folder goes.
#
# Files in setup/status:
#   code      SHA-256 of the one-time code
#   server    this server's public address
#   address   "<hostname> working|ready|failed"
#   progress  "<step> running|done|failed", a line for each change
#   error     why the launch stopped
#   databases "<host>/<name>" of each database it began to fill
set -euo pipefail

main() {
    DIR=${SUPERNOVA_DIR:-/opt/supernova}
    export SUPERNOVA_IMAGE=${SUPERNOVA_IMAGE:-ghcr.io/dvflw/supernova:main}
    PATIENCE=${SETUP_PATIENCE:-90}
    cd "$DIR"
    umask 022

    prepare
    if [[ ${1:-} == --code ]]; then
        # shellcheck source=/dev/null
        source setup/secrets
        echo "$SETUP_CODE"
        return 0
    fi

    installer up -d --wait
    log "waiting for answers"
    while true; do
        if [[ -e setup/requests/address ]]; then
            address
            rm -f setup/requests/address
        fi
        if [[ -e setup/requests/launch ]]; then
            if launch; then
                finish
                return 0
            fi
            rm -f setup/requests/launch
        fi
        sleep 1
    done
}

# Makes the folder and the secrets, once: a restart keeps the same code.
prepare() {
    mkdir -p setup/status setup/requests setup/caddy
    # The only folder the installer's user can write to.
    chown 10001 setup/requests
    chmod 700 setup/requests

    if [[ ! -f setup/secrets ]]; then
        local code key
        ports_free || return 1
        # 12 characters that are hard to mix up: about 59 bits.
        code=$(openssl rand 4096 | LC_ALL=C tr -dc 'a-hjkmnp-z2-9')
        code=${code:0:12}
        key=$(docker run --rm "$SUPERNOVA_IMAGE" supernova key:generate --show)
        (
            umask 077
            cat > setup/secrets.new <<SECRETS
SETUP_CODE=${code:0:4}-${code:4:4}-${code:8:4}
APP_KEY=$key
DB_PASSWORD=$(openssl rand -hex 24)
SECRETS
        )
        mv setup/secrets.new setup/secrets
        printf '%s' "$code" | sha256sum | cut -d ' ' -f 1 > setup/status/code
        server > setup/status/server
    fi
    [[ -f setup/caddy/Caddyfile ]] || caddyfile
    # Certificates outlive the installer. The labels are the ones stack.yml's
    # own volume would have, so it takes this one over.
    docker volume inspect supernova_caddy_data > /dev/null 2>&1 \
        || docker volume create --label com.docker.compose.project=supernova \
            --label com.docker.compose.volume=caddy_data supernova_caddy_data > /dev/null
}

# Says which programs are in the way of Caddy. Only asked before the installer
# first starts, so it isn't one of them.
ports_free() {
    local taken
    taken=$(ss -Htlnp '( sport = :80 or sport = :443 )' | sed -nE 's/.*[^0-9](80|443) .*users:\(\("([^"]+)".*/    port \1: \2/p' | sort -u)
    [[ -n $taken ]] || return 0
    {
        echo "Supernova needs ports 80 and 443, and something else is using them:"
        echo "$taken"
        echo "Stop it, then run this again."
    } >&2
    return 1
}

# This server's public address: what bootstrap.sh was given, or the one it
# sends from. Behind a provider's NAT that one is private, so ask outside.
server() {
    local ip=${PUBLIC_IP:-}
    [[ -n $ip ]] || ip=$(ip -4 route get 1.1.1.1 2>/dev/null | sed -nE 's/.* src ([0-9.]+).*/\1/p')
    if [[ -z $ip || $ip =~ ^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.) ]]; then
        ip=$(curl -fsS --max-time 10 https://checkip.amazonaws.com || echo "$ip")
    fi
    echo "$ip"
}

# Runs docker compose on the installer.
installer() {
    CADDY_IMAGE=$(sed -nE 's/^ +image: (caddy:.*)$/\1/p' stack.yml) \
        APP_KEY=$(sed -n 's/^APP_KEY=//p' setup/secrets) \
        docker compose -f setup.yml "$@"
}

# Has Caddy send visitors to the installer: by any name over HTTP, and by the
# dashboard's hostname, once there is one, over HTTPS.
caddyfile() {
    local host=${1:-}
    {
        printf '{\n\tadmin localhost:2019\n}\n\n'
        printf ':80 {\n\treverse_proxy installer:8000\n}\n'
        [[ -z $host ]] || printf '\n%s {\n\treverse_proxy installer:8000\n}\n' "$host"
    } > setup/caddy/Caddyfile.new
    mv setup/caddy/Caddyfile.new setup/caddy/Caddyfile
}

# Prints a request, unless it's something other than a small plain file.
request() {
    local file=setup/requests/$1
    [[ -f $file && ! -L $file ]] || return 1
    head -c 4096 "$file"
}

hostname_ok() {
    [[ ${#1} -le 253 && $1 =~ ^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]([a-z0-9-]*[a-z0-9])?$ ]]
}

address() {
    local host
    host=$(request address) || return 0
    hostname_ok "$host" || { log "refused a hostname"; return 0; }

    log "getting a certificate for $host"
    echo "$host working" > setup/status/address
    caddyfile "$host"
    installer exec -T caddy caddy reload --config /etc/caddy/Caddyfile || true

    # Caddy gets the certificate in the background. A name ending in
    # .localhost gets one from Caddy itself, which is how CI tests this.
    local check=(curl -fsS -o /dev/null --max-time 5 --resolve "$host:443:127.0.0.1") until=$((SECONDS + PATIENCE))
    [[ $host == *.localhost ]] && check+=(-k)
    until "${check[@]}" "https://$host/up" 2> /dev/null; do
        if ((SECONDS > until)); then
            log "no certificate for $host"
            installer logs --tail 20 caddy || true
            echo "$host failed" > setup/status/address
            return 0
        fi
        sleep 2
    done
    echo "$host ready" > setup/status/address
    log "$host answers over HTTPS"
}

# Runs a launch step: launch_step <name> <command...>. Its output goes to the
# log, and the last lines to the page if it fails.
launch_step() {
    local name=$1 output
    shift
    log "launch: $name"
    echo "$name running" >> setup/status/progress
    if output=$("$@" 2>&1); then
        echo "$output"
        echo "$name done" >> setup/status/progress
    else
        echo "$output"
        # Without the secrets, in case a program printed its settings.
        echo "$output" | tail -n 5 | cut -c 1-300 \
            | sed -E 's#(postgres(ql)?://[^:/@ ]*):[^@ ]*@#\1:…@#g' > setup/status/error
        echo "$name failed" >> setup/status/progress
        return 1
    fi
}

# Returns 1 when something failed. Doing it again repeats what worked, which
# changes nothing and takes no time.
launch() {
    local answers host state database queue
    answers=$(request launch) || return 1
    : > setup/status/progress
    rm -f setup/status/error

    read -r host state < setup/status/address || true
    database=$(sed -n 's/^database=//p' <<< "$answers" | head -n 1)
    queue=$(sed -n 's/^queue=//p' <<< "$answers" | head -n 1)
    if [[ ${state:-} != ready ]] || ! hostname_ok "$host" \
        || ! [[ $queue == database || $queue == redis ]] \
        || ! [[ $database == local || $database =~ ^postgres(ql)?://[][A-Za-z0-9._~%:/?@\&=+,!*\(\)-]+$ ]]; then
        echo "The answers didn't arrive whole. Send them again." > setup/status/error
        return 1
    fi

    write_env "$host" "$database" "$queue" || return 1
    local services=(caddy)
    [[ $database == local ]] && services+=(postgres)
    [[ $queue == redis ]] && services+=(redis)

    launch_step images stack pull -q "${services[@]}" || return 1
    if [[ $database == local ]]; then
        launch_step database stack up -d --wait postgres || return 1
    fi
    if [[ $queue == redis ]]; then
        launch_step queue stack up -d --wait redis || return 1
    fi
    # From here on that database isn't empty, and it's fine to use it again.
    place "$database" >> setup/status/databases
    launch_step tables stack run --rm --no-deps --entrypoint supernova app_blue migrate --force || return 1
    launch_step start hand_over || return 1
}

# A database URL's host and name, without the login and options.
place() {
    local url=${1##*@}
    echo "${url%%\?*}"
}

# Runs docker compose on Supernova itself, before deploy.sh takes over.
stack() {
    BLUE_IMAGE=$SUPERNOVA_IMAGE docker compose -f stack.yml --env-file .env \
        --profile postgres --profile redis "$@"
}

# The installer's Caddy gives ports 80 and 443 to the real one. If that
# doesn't work out, the installer comes back to say so.
hand_over() {
    # Long enough for the page to show that this step began.
    sleep 3
    installer down
    # deploy.sh skips an image that failed before, but this is a new try.
    [[ ! -f state.env ]] || sed -i 's/^FAILED_IMAGE=.*/FAILED_IMAGE=/' state.env
    if ! ./deploy.sh || ! grep -q '^ACTIVE=.' state.env; then
        stack stop caddy || true
        installer up -d --wait
        echo "Supernova didn't start. The log is in: journalctl -u supernova-setup"
        return 1
    fi
}

# Writes Supernova's settings. The page's answers were checked above.
write_env() {
    local host=$1 database=$2 queue=$3
    # shellcheck source=/dev/null
    source setup/secrets
    [[ $database == local ]] && database=postgres://supernova:$DB_PASSWORD@postgres/supernova
    (
        umask 077
        cat > .env.new <<ENV
APP_NAME=Supernova
APP_ENV=production
APP_DEBUG=false
APP_URL=https://$host
APP_KEY=$APP_KEY
SETUP_CODE=$SETUP_CODE
LOG_LEVEL=info
OTEL_SDK_DISABLED=true
DB_CONNECTION=postgres
DB_PASSWORD=$DB_PASSWORD
DATABASE_URL=$database
QUEUE_CONNECTION=$queue
$([[ $queue == redis ]] && echo REDIS_URL=redis://redis:6379)
CACHE_STORE=database
SESSION_DRIVER=database
MAIL_MAILER=log
PUBLIC_IP=$(cat setup/status/server)
TUNNEL_TOKEN=
ENV
    )
    mv .env.new .env
}

finish() {
    [[ -n ${SETUP_NO_CRON:-} ]] \
        || echo "*/5 * * * * root $DIR/update.sh >> /var/log/supernova-update.log 2>&1" > /etc/cron.d/supernova-update
    rm -rf setup
    log "Supernova is set up"
}

log() { echo "$(date -u +%FT%TZ) $*"; }

main "$@"
