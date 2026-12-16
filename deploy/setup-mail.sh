#!/bin/bash
# Switches the droplet's email to SendGrid. Run it from the droplet's console:
#
#   curl -fsSL https://raw.githubusercontent.com/dvflw/supernova/main/deploy/setup-mail.sh | sudo bash
#
# It asks for the sender address and the SendGrid API key (the key isn't
# shown), writes them to /opt/supernova/.env and restarts Supernova.
set -euo pipefail

main() {
    local env=/opt/supernova/.env
    [[ $EUID -eq 0 ]] || { echo "Run as root (sudo)."; exit 1; }
    [[ -f $env ]] || { echo "$env not found. Run bootstrap.sh first."; exit 1; }

    local from key
    read -rp "Send email from [supernova@dvflw.co]: " from < /dev/tty
    from=${from:-supernova@dvflw.co}
    [[ $from =~ ^[^@[:space:]]+@[^@[:space:]]+$ ]] || { echo "That isn't an email address."; exit 1; }

    echo "Paste the SendGrid API key (starts with SG.). It won't be shown."
    read -rsp "API key: " key < /dev/tty; echo
    [[ $key =~ ^SG\.[A-Za-z0-9._-]+$ ]] || { echo "That doesn't look like a SendGrid API key."; exit 1; }

    set_var() {
        if grep -q "^$1=" "$env"; then
            sed -i "s|^$1=.*|$1=$2|" "$env"
        else
            echo "$1=$2" >> "$env"
        fi
    }
    set_var MAIL_MAILER sendgrid
    set_var MAIL_FROM_ADDRESS "$from"
    set_var MAIL_FROM_NAME Supernova
    set_var SENDGRID_API_KEY "$key"

    cd /opt/supernova
    # Starts the new settings in the idle slot and switches over without downtime.
    ./update.sh --restart
    echo "Done. Supernova now sends email from $from through SendGrid."
}

main "$@"
