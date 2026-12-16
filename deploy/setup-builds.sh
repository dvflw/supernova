#!/bin/bash
# Turns on site builds in DigitalOcean MicroVMs. Run it from the droplet's
# console:
#
#   curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/setup-builds.sh | sudo bash
#
# It asks for a DigitalOcean API token (MicroVM scopes) and an R2 bucket with
# an R2 API token, which carry each build's source and output. Secrets aren't
# shown as you paste them. They go in /opt/supernova/.env, then Supernova
# restarts without downtime.
set -euo pipefail

main() {
    local env=/opt/supernova/.env
    [[ $EUID -eq 0 ]] || { echo "Run as root (sudo)."; exit 1; }
    [[ -f $env ]] || { echo "$env not found. Run bootstrap.sh first."; exit 1; }

    local token account bucket key_id secret
    echo "DigitalOcean API token with the microvm create, read, update and delete scopes."
    read -rsp "DigitalOcean token (it won't be shown): " token < /dev/tty; echo
    [[ $token =~ ^dop_v1_[a-f0-9]{64}$ ]] || { echo "That doesn't look like a DigitalOcean token (dop_v1_...)."; exit 1; }

    read -rp "Cloudflare account ID that owns the R2 bucket: " account < /dev/tty
    [[ $account =~ ^[a-f0-9]{32}$ ]] || { echo "Account IDs are 32 hex characters."; exit 1; }
    read -rp "R2 bucket name [supernova-builds]: " bucket < /dev/tty
    bucket=${bucket:-supernova-builds}
    [[ $bucket =~ ^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$ ]] || { echo "That isn't a valid bucket name."; exit 1; }
    read -rp "R2 Access Key ID: " key_id < /dev/tty
    [[ $key_id =~ ^[a-f0-9]{32}$ ]] || { echo "R2 access key IDs are 32 hex characters."; exit 1; }
    read -rsp "R2 Secret Access Key (it won't be shown): " secret < /dev/tty; echo
    [[ $secret =~ ^[a-f0-9]{64}$ ]] || { echo "R2 secret access keys are 64 hex characters."; exit 1; }

    set_var() {
        if grep -q "^$1=" "$env"; then
            sed -i "s|^$1=.*|$1=$2|" "$env"
        else
            echo "$1=$2" >> "$env"
        fi
    }
    set_var MICROVM_TOKEN "$token"
    set_var R2_ACCOUNT_ID "$account"
    set_var R2_BUCKET "$bucket"
    set_var R2_ACCESS_KEY_ID "$key_id"
    set_var R2_SECRET_ACCESS_KEY "$secret"
    # MicroVMs replace the local BuildKit sandbox, which frees 1.5 GB.
    set_var BUILDKIT_HOST ""

    cd /opt/supernova
    ./update.sh --restart
    echo "Done. Site builds now run in DigitalOcean MicroVMs."
}

main "$@"
