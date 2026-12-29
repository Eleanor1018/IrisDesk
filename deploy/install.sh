#!/usr/bin/env bash
# Run as root on a fresh Linux host, after issuing the public certificate.
set -euo pipefail
if [[ $EUID != 0 || $# -lt 3 ]]; then
  echo "Usage: sudo ./install.sh PUBLIC_IPV4 LOCAL_IPV4 ARTIFACT_DIR [--ipv6 GLOBAL_IPV6] [--stun2 IPV4[:PORT]]" >&2
  exit 2
fi
here=$(cd -- "$(dirname -- "$0")" && pwd)
artifacts=$(realpath "$3")
test -x /usr/lib/systemd/systemd-socket-proxyd
test -x /opt/irisdesk/acme/bin/certbot
test -s /etc/irisdesk/acme/live/irisdesk/fullchain.pem
test -s /etc/irisdesk/acme/live/irisdesk/privkey.pem
python3 -I "$here/configure.py" verify "$1" "$2" "${@:4}"
for path in /var/lib/crossdesk /var/log/crossdesk /etc/irisdesk/endpoint{,-v6} \
  /etc/systemd/system/iris-{edge,turn}.service.d /opt/irisdesk/bin/{turnserver,caddy,crossdesk_server,iris-presence}; do
  if [[ -e $path || -L $path ]]; then echo "Existing installation, stopping" >&2; exit 1; fi
done
for unit in "$here"/systemd/*; do
  test ! -e "/etc/systemd/system/${unit##*/}"
done
for user in iris-edge iris-signal; do
  if getent passwd "$user" >/dev/null || getent group "$user" >/dev/null; then
    echo "Service account already exists" >&2; exit 1
  fi
done
(
  cd "$artifacts"
  echo 'c3eabf59d82ebe9737c562cfa67b8c58163812a0aa0e1e8f17c4fc58c1f9bd0f  crossdesk_server' | sha256sum --check --quiet
  echo 'a563843e11cbce39c557bd429ebb787d56f49d51d9bbb3292cd9b36b37a60cdf  caddy' | sha256sum --check --quiet
  test -s iris-presence-linux-amd64
  # An unpatched server would implicitly permit all ports on the NAT's local IP.
  nm turnserver | grep ' T ioa_local_relay_allowed$' >/dev/null
)
for user in iris-edge iris-signal; do
  useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin --user-group "$user"
done
install -d -m 755 /opt/irisdesk/bin
install -m 755 "$artifacts"/{crossdesk_server,caddy,turnserver} /opt/irisdesk/bin/
install -m 755 "$artifacts"/iris-presence-linux-amd64 /opt/irisdesk/bin/iris-presence
install -d -m 700 /etc/irisdesk
install -d -o root -g iris-signal -m 750 /var/lib/crossdesk /var/lib/crossdesk/certs
install -d -o iris-signal -g iris-signal -m 700 /var/lib/crossdesk/db /var/log/crossdesk
install -m 700 "$here"/{check.py,check-turn.py} /opt/irisdesk/bin/
python3 -I "$here/configure.py" "$1" "$2" "${@:4}"
install -m 644 "$here"/systemd/* /etc/systemd/system/
if [[ -f /etc/irisdesk/endpoint-v6 ]]; then
  for service in iris-edge iris-turn; do
    install -D -m 644 "$here/ipv6.conf" "/etc/systemd/system/$service.service.d/ipv6.conf"
  done
fi
systemctl daemon-reload
systemd-analyze verify iris-edge.service iris-signal.service iris-turn.service \
  iris-presence.service iris-socket@signal.socket iris-socket@presence.socket \
  iris-renew.service iris-renew.timer
systemctl enable --now iris-signal.service iris-presence.service \
  iris-socket@signal.socket iris-socket@presence.socket iris-renew.timer
systemctl enable --now iris-turn.service iris-edge.service
sleep 2
systemctl is-active iris-signal.service iris-presence.service iris-turn.service \
  iris-edge.service iris-socket@signal.socket iris-socket@presence.socket iris-renew.timer
