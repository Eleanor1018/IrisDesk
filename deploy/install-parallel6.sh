#!/usr/bin/env bash
# Add only the IPv6 units to an existing private IPv4 deployment. No firewall changes.
set -euo pipefail
if [[ $EUID != 0 || $# != 5 || ! $1 =~ ^(check|issue|install)$ ]]; then
    echo "Usage: sudo ./install-parallel6.sh {check|issue|install} PUBLIC_IPV4 LOCAL_IPV4 GLOBAL_IPV6 WEBSOCKETS_WHEEL" >&2
    exit 2
fi
umask 077
action=$1
addresses=("$2" "$3" "$4")
wheel=$(realpath "$5")
cd -- "$(dirname -- "$0")"
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
target=/opt/irisdesk/parallel6
acme=/opt/irisdesk/acme
config=/etc/irisdesk
units=(iris-ice6.service iris-edge6.service iris-turn6.service iris-renew6.service iris-renew6.timer)
existing=(iris-edge iris-presence iris-signal iris-turn)
exec 9</etc/irisdesk
flock -n 9
tmp=$(mktemp -d /run/iris6-install.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT

# A second run must never take over an existing deployment or stop its services.
for file in "$target" /run/iris-tls6 /run/iris-ice6 /run/iris-edge6 /run/iris-turn6; do
    [[ ! -e "$file" && ! -L "$file" ]] || { echo "Already present: $file" >&2; exit 1; }
done
for unit in "${units[@]}"; do
    [[ $(systemctl show --value -p LoadState "$unit") == not-found ]]
    [[ ! -L /etc/systemd/system/$unit && ! -e /etc/systemd/system/$unit ]]
done
for u in "${existing[@]}" iris-renew.timer; do systemctl is-active --quiet "$u"; done
snapshot() {
    systemctl show -p Id -p MainPID -p ActiveEnterTimestampMonotonic "${existing[@]}"
    ip -4 route show default
}
snapshot > "$tmp/baseline"
python3 -BI parallel_turn6.py preflight "${addresses[@]}"
python3 -BI parallel_edge6.py preflight "${addresses[@]}"
python3 -BI build-ice6.py "$wheel" "$tmp/ice6.pyz"
python3 -BI "$tmp/ice6.pyz" --check
"$acme/bin/python" -BI -c 'import aioice, cryptography, websockets'
test -f "$config/acme/live/irisdesk/cert.pem"
test -S /run/irisdesk/signal.sock
test -S /run/irisdesk/presence.sock
if [[ $action == check ]]; then
    echo "IPv4 services active. IPv6 preflight passed."
    exit 0
fi
if [[ $action == issue ]]; then
    # Use existing ACME accounts and keep the IPv4 lineage and renewal hook separate.
    test ! -e "$config/acme/live/irisdesk-v6"
    test ! -e "$config/acme/renewal/irisdesk-v6.conf"
    for ca in acme-v02.api.letsencrypt.org acme-staging-v02.api.letsencrypt.org; do
        test -d "$config/acme/accounts/$ca/directory"
    done
    issue=("$acme/bin/certbot" certonly --quiet --non-interactive --no-directory-hooks
           --config-dir "$config/acme" --work-dir /var/lib/irisdesk/acme
           --logs-dir /var/log/irisdesk/acme --standalone --http-01-address "$4"
           --preferred-profile shortlived --ip-address "$4" --cert-name irisdesk-v6)
    "${issue[@]}" --dry-run
    "${issue[@]}"
    snapshot | diff -u "$tmp/baseline" -
    exit 0
fi

# Validate both the certificate and the candidate service configuration before publishing.
cert="$config/acme/live/irisdesk-v6"
openssl verify -purpose sslserver -verify_ip "$4" -untrusted "$cert/fullchain.pem" "$cert/fullchain.pem"
openssl x509 -in "$cert/cert.pem" -checkend 3600 -noout
grep -Fxq "http01_address = $4" "$config/acme/renewal/irisdesk-v6.conf"
# Restrict automatic cleanup to files created during this exclusive installation.
published=()
staged=()
target_created=false
edge_started=false
rollback() {
    trap - ERR INT TERM
    set +e
    if (( ${#published[@]} )); then
        systemctl stop iris-renew6.timer iris-renew6.service iris-edge6.service iris-ice6.service iris-turn6.service
        # The TLS helper stages files outside systemd's RuntimeDirectory.
        # This path was absent at preflight. Never follow a link or remove
        # files if stopping the new listener didn't actually succeed.
        if $edge_started && [[ $(systemctl show -p ActiveState --value iris-edge6.service) =~ ^(inactive|failed)$ ]] &&
                [[ -d /run/iris-tls6 && ! -L /run/iris-tls6 && -O /run/iris-tls6 ]]; then
            rm -f -- /run/iris-tls6/{privkey.pem,fullchain.pem}
            rmdir /run/iris-tls6
        fi
        systemctl disable iris-renew6.timer iris-edge6.service iris-turn6.service
        for file in "${published[@]}"; do rm -f -- "$file"; done
        systemctl daemon-reload
    fi
    if (( ${#staged[@]} )); then
        for file in "${staged[@]}"; do rm -f -- "$config/$file"; done
    fi
    if $target_created; then
        rm -f -- "$target"/{configure.py,parallel_edge6.py,parallel_turn6.py,ice6.pyz,check.py,check-turn.py,check-parallel6.py}
        rmdir "$target"
    fi
    echo 'IPv6 activation failed. Inspect the IPv6-only units before retrying.' >&2
    exit 1
}
trap rollback ERR INT TERM
mkdir -m755 "$target"
target_created=true
install -m644 configure.py parallel_edge6.py parallel_turn6.py "$tmp/ice6.pyz" "$target/"
install -m600 check.py check-turn.py check-parallel6.py "$target/"
runuser -u iris-edge -- python3 -BI "$target/ice6.pyz" --check
python3 -BI parallel_turn6.py prepare "${addresses[@]}"
staged+=(turnserver6.conf)
python3 -BI parallel_edge6.py prepare "${addresses[@]}"
staged+=(endpoint-v6 Caddyfile6 ice6.env)
for unit in "${units[@]}"; do
    install -m644 "systemd/$unit" "/etc/systemd/system/$unit"
    published+=("/etc/systemd/system/$unit")
done
systemctl daemon-reload
systemd-analyze verify --recursive-errors=no "${published[@]}"
systemctl start iris-turn6.service
check=("$acme/bin/python" -BI "$target/check-parallel6.py")
for _ in {1..50};do
    if ss -Hlnut6 'sport = :3478' | grep -q '^tcp'; then break; fi
    sleep 0.1
done
"${check[@]}" --turn
systemctl start iris-ice6.service
for _ in {1..50};do test ! -S /run/iris-ice6/signal.sock || break; sleep 0.1;done
test -S /run/iris-ice6/signal.sock
edge_started=true
systemctl start iris-edge6.service
for _ in {1..50}; do
    if ss -Hlnt6 'sport = :443' | grep -q .; then break;fi
    sleep 0.1
done
python3 -BI "$target/parallel_edge6.py" reconcile
"${check[@]}" --wss
"${check[@]}" --ice --ice-source v6
"${check[@]}" --ice --ice-source mixed
snapshot | diff -u "$tmp/baseline" -
systemctl enable iris-edge6.service iris-turn6.service
systemctl enable --now iris-renew6.timer
trap - ERR INT TERM
echo 'IPv6 signaling and TURN verified. Original processes and IPv4 default route unchanged.'
