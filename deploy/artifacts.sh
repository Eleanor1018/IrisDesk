#!/usr/bin/env bash
# Ubuntu 26.04 amd64. Build in a throwaway directory as a regular user.
set -euo pipefail
if [[ $EUID == 0 || $# != 2 || $(uname -m) != x86_64 ]]; then
  echo 'Usage: ./artifacts.sh IRIS_PRESENCE_BINARY NEW_ARTIFACT_DIRECTORY' >&2
  exit 2
fi
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd)
broker=$(realpath "$1")
test -x "$broker"
out=$(realpath -m "$2")
mkdir "$out"
tmp=$(mktemp -d /var/tmp/iris-build.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"

fetch() {
  if [[ -n ${IRIS_RELEASE_CACHE:-} ]]; then
    cp -- "$IRIS_RELEASE_CACHE/${1##*/}" "$1"
  else
    curl --disable --proto '=https' --proto-redir '=https' --fail --silent --show-error \
      --location --retry 2 --max-time 300 --output "$1" "$2"
  fi
  echo "$3  $1" | sha256sum --check --quiet
}

fetch crossdesk_server \
  https://github.com/kunkundi/crossdesk-server/releases/download/v1.1.54/crossdesk_server-linux-amd64 \
  c3eabf59d82ebe9737c562cfa67b8c58163812a0aa0e1e8f17c4fc58c1f9bd0f
fetch caddy.tar.gz \
  https://github.com/caddyserver/caddy/releases/download/v2.11.9/caddy_2.11.9_linux_amd64.tar.gz \
  5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb
fetch coturn.tar.gz \
  https://codeload.github.com/coturn/coturn/tar.gz/refs/tags/4.19.2 \
  2c80e4dffd0eb410951ba469f5cf8bd9b4a0658afc72d816f5c519c0c988d75c
tar xzf caddy.tar.gz caddy
tar xzf coturn.tar.gz
install -m 755 caddy crossdesk_server "$out/"
install -m 755 "$broker" "$out/iris-presence-linux-amd64"

# Extract development files only. No daemon package, package upgrade or service restart.
mkdir deps
(
  cd deps
  apt-get -qq download libpkgconf7 pkgconf-bin libevent-dev libevent-extra-2.1-7t64 \
    libevent-openssl-2.1-7t64 libevent-pthreads-2.1-7t64 libevent-core-2.1-7t64
  for deb in ./*.deb; do dpkg-deb -x "$deb" local; done
)
base="$tmp/deps/local/usr"
lib="$base/lib/x86_64-linux-gnu"
(
  cd coturn-4.19.2
  patch --batch -p1 < "$here/coturn-local-ports.patch"
  export PKGCONFIG="$base/bin/pkgconf" LD_LIBRARY_PATH="$lib"
  export SSL_CFLAGS="-I/usr/include" SSL_LIBS="-lssl -lcrypto"
  export EVENT_CFLAGS="-I$base/include"
  export EVENT_LIBS="$lib/libevent_openssl.a $lib/libevent_pthreads.a $lib/libevent_extra.a $lib/libevent_core.a -lssl -lcrypto -pthread"
  export TURN_NO_SQLITE=1 TURN_NO_PQ=1 TURN_NO_MYSQL=1 TURN_NO_MONGO=1 TURN_NO_HIREDIS=1 TURN_NO_SYSTEMD=1
  ./configure --prefix=/opt/irisdesk
  nice -n 15 make -j1 bin/turnserver
  install -m 755 bin/turnserver "$out/"
)

# A private Python environment works even when the distribution's Certbot
# predates IP identifiers. Keep the complete wheel set available for offline installation.
mkdir "$out/wheels"
pip=pip-26.3.1-py3-none-any.whl
fetch "$out/wheels/$pip" \
  "https://files.pythonhosted.org/packages/81/58/267b69da183283de67d6f1567dca30b7725f556a5a96451a096e426097e4/$pip" \
  5a08f47025d7d2502ca1434017098ba9ad26ab253cbfde8065aa4accc0d22afb
index=()
if [[ -n ${IRIS_RELEASE_CACHE:-} ]]; then
  index=(--no-index --find-links="$IRIS_RELEASE_CACHE")
fi
PYTHONPATH="$out/wheels/$pip" python3 -P -B -m pip --isolated --disable-pip-version-check \
  download "${index[@]}" --require-hashes --no-cache-dir --only-binary=:all: \
  --dest "$out/wheels" -r "$here/acme-requirements.txt"
