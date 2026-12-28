#!/usr/bin/env bash
# Fresh deployment only. Existing certificates are managed by iris-renew.timer.
set -euo pipefail
if [[ $EUID != 0 || ${4:-} != --accept-lets-encrypt-tos ||
      ( $# != 4 && ( $# != 6 || ${5:-} != --ipv6 ) ) ]]; then
  echo "Usage: sudo ./issue.sh PUBLIC_IPV4 LOCAL_IPV4 ARTIFACT_DIR --accept-lets-encrypt-tos [--ipv6 GLOBAL_IPV6]" >&2
  exit 2
fi
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd)
python3 -I "$here/configure.py" preflight "$1" "$2" "${@:5}"
challenge=(--http-01-address "$2")
if [[ $# == 6 ]]; then
  # Certbot's standalone dual-stack responder binds both families when
  # http-01-address is omitted. Only opt in when requesting both SANs.
  challenge=(--ip-address "$6")
fi
wheels=$(realpath "$3/wheels")
pip="$wheels/pip-26.3.1-py3-none-any.whl"
echo "5a08f47025d7d2502ca1434017098ba9ad26ab253cbfde8065aa4accc0d22afb  $pip" | sha256sum --check --quiet
test ! -e /etc/irisdesk/acme/live/irisdesk
install -d -m 755 /opt/irisdesk /var/lib/irisdesk /var/log/irisdesk
install -d -m 700 /etc/irisdesk /etc/irisdesk/acme /var/lib/irisdesk/acme /var/log/irisdesk/acme
python3 -m venv --without-pip /opt/irisdesk/acme
PYTHONPATH="$pip" /opt/irisdesk/acme/bin/python -P -B -m pip --isolated --disable-pip-version-check \
  install --require-hashes --only-binary=:all: --no-cache-dir --no-index \
  --find-links="$wheels" -r "$here/acme-requirements.txt"
issue=(/opt/irisdesk/acme/bin/certbot certonly --quiet --non-interactive
       --config-dir /etc/irisdesk/acme --work-dir /var/lib/irisdesk/acme
       --logs-dir /var/log/irisdesk/acme --standalone "${challenge[@]}"
       --preferred-profile shortlived --ip-address "$1" --cert-name irisdesk
       --agree-tos --register-unsafely-without-email)
"${issue[@]}" --dry-run
"${issue[@]}"
