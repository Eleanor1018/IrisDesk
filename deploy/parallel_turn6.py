#!/usr/bin/env python3
"""Prepare a separate IPv6 TURN instance without touching the live IPv4 instance."""
import os
from pathlib import Path
import re
import secrets
import socket
import stat
import subprocess
import sys
import tempfile

if __package__:
    from . import configure
else:
    # Python -I excludes the directory of the administrator-installed script.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import configure

BINARY = "/opt/irisdesk/bin/turnserver"
PORT = 3478
FIRST, LAST = 50000, 50199
OUTPUT = "turnserver6.conf"


def private_lines(path):
    # Never let a decoding error or malformed directive put a credential in stderr.
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as file:
        info = os.fstat(file.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o077):
            raise SystemExit("expected a private root-owned " + path.name)
        return file.read().splitlines()


def setting(lines, key):
    prefix = key.encode("ascii") + b"="
    values = [line[len(prefix):] for line in lines if line.startswith(prefix)]
    if len(values) != 1:
        raise SystemExit("missing or duplicate setting: " + key)
    return values[0]


def existing_secret(root, args):
    turn = private_lines(root / "turnserver.conf")
    env = private_lines(root / "crossdesk.env")
    # The v6 bridge recognizes the stock one-STUN/one-TURN issuer only.
    # Refuse custom discovery settings before requesting a certificate.
    if any(re.match(rb"\s*CROSSDESK_ICE_SERVERS\s*=", line) for line in env):
        raise SystemExit("custom ICE list requires explicit dual-stack configuration")
    local = str(args.local).encode("ascii")
    if (b"use-auth-secret" not in turn or setting(turn, "realm") != b"irisdesk"
            or setting(turn, "listening-ip") != local or setting(turn, "relay-ip") != local
            or setting(turn, "listening-port") != str(PORT).encode("ascii")
            or setting(turn, "external-ip") != f"{args.public}/{args.local}".encode("ascii")):
        raise SystemExit("expected the original IPv4-only IrisDesk deployment")
    key = setting(turn, "static-auth-secret")
    if (not re.fullmatch(rb"[a-f0-9]{64}", key)
            or not secrets.compare_digest(key, setting(env, "COTURN_AUTH_SECRET"))):
        raise SystemExit("TURN and signaling credentials do not match the deployment")
    return key.decode("ascii")


def check_host(address):
    configure.check_ipv6(address)
    if not subprocess.check_output(["ip", "-6", "route", "show", "default"]).strip():
        raise SystemExit("missing IPv6 default route")
    symbols = subprocess.check_output(["nm", BINARY])
    if not re.search(rb" T ioa_local_relay_allowed$", symbols, re.MULTILINE):
        raise SystemExit("coturn lacks the IrisDesk local UDP port guard")
    # No wildcard binds, no SO_REUSEPORT, and no IPv4 probes. In particular
    # never share the relay pool with another local service.
    def available(kind, port):
        with socket.socket(socket.AF_INET6, kind) as sock:
            sock.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
            sock.bind((str(address), port))

    available(socket.SOCK_STREAM, PORT)
    available(socket.SOCK_DGRAM, PORT)
    for port in range(FIRST, LAST + 1):
        available(socket.SOCK_DGRAM, port)


def render(address, key):
    # Reuse the native-global-only peer ACL and libnice address-family policy.
    # No external-ip mapping: it would add an implicit peer exception.
    ipv6 = configure.render("turnserver-ipv6.conf.in", IPV6=str(address))
    return ipv6 + f"""listening-port={PORT}
min-port={FIRST}
max-port={LAST}
realm=irisdesk
fingerprint
use-auth-secret
static-auth-secret={key}
stateless-nonce-secret={secrets.token_hex(32)}
user-quota=4
total-quota=8
max-bps=1500000
bps-capacity=12000000
no-tls
no-dtls
no-tcp-relay
cli=false
no-multicast-peers
pidfile=/run/iris-turn6/turnserver.pid
log-min-level=warning
log-file=stdout
"""


def prepare(args, *, write):
    if os.geteuid() != 0:
        raise SystemExit("run as root")
    root = configure.ROOT
    target = root / OUTPUT
    if os.path.lexists(target):
        raise SystemExit("existing IPv6 TURN configuration will not be replaced")
    key = existing_secret(root, args)
    check_host(args.ipv6)
    config = render(args.ipv6, key)
    if write:
        # Publish only a complete 0600 credential. link() also refuses to
        # replace a file created between preflight and publication.
        with tempfile.NamedTemporaryFile(dir=root, mode="w", encoding="ascii") as file:
            file.write(config)
            file.flush()
            os.link(file.name, target)


def main(argv):
    if len(argv) != 4 or argv[0] not in ("preflight", "prepare"):
        raise SystemExit("usage: parallel_turn6.py {preflight|prepare} PUBLIC_IPV4 LOCAL_IPV4 GLOBAL_IPV6")
    args = configure.parse_network([argv[1], argv[2], "--ipv6", argv[3]])
    prepare(args, write=argv[0] == "prepare")


if __name__ == "__main__":
    main(sys.argv[1:])
