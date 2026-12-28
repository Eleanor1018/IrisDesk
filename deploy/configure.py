#!/usr/bin/env python3
"""Provision one private deployment, keeping all credentials on this host."""
import argparse
import ipaddress
import json
import os
import re
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile

ROOT = Path("/etc/irisdesk")
CERTS = Path("/var/lib/crossdesk/certs")
HERE = Path(__file__).resolve().parent
GLOBAL_UNICAST = ipaddress.IPv6Network("2000::/3")


def store(path, value):
    with path.open("x", encoding="utf-8") as output:
        output.write(value)


def internal_tls():
    # A private, ephemeral CA signs the loopback-only signaling certificate.
    # Caddy pins this CA. No operating-system trust store is changed.
    with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
        def openssl(*args):
            subprocess.run(["openssl", *args], cwd=tmp, check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

        openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                "-nodes", "-keyout", "root.key", "-out", "root.crt", "-days", "3650",
                "-subj", "/CN=IrisDesk private signaling CA",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
                "-out", "server.csr", "-subj", "/CN=iris-signal.internal")
        store(Path(tmp) / "leaf.cnf", """basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:iris-signal.internal
""")
        openssl("x509", "-req", "-in", "server.csr", "-CA", "root.crt", "-CAkey",
                "root.key", "-CAcreateserial", "-days", "3649", "-extfile", "leaf.cnf",
                "-out", "server.crt")
        openssl("verify", "-CAfile", "root.crt", "-verify_hostname",
                "iris-signal.internal", "server.crt")
        store(ROOT / "signal-ca.pem", (Path(tmp) / "root.crt").read_text())
        for name, suffix in [("server.key", ".key"), ("server.crt", "_bundle.crt")]:
            dest = CERTS / ("api.crossdesk.cn" + suffix)
            store(dest, (Path(tmp) / name).read_text())
            shutil.chown(dest, "root", "iris-signal")
            dest.chmod(0o640)


def render(template, **values):
    text = (HERE / template).read_text()
    for key, value in values.items():
        text = text.replace(f"@{key}@", value)
    if re.search(r"@[A-Z][A-Z0-9_]*@", text):
        raise ValueError("unresolved template field")
    return text


def gateway_config(public, bind, token, *, bridge=False):
    # Only the compatibility bridge terminates the upstream private TLS hop
    # itself. Direct installations must keep the pinned transport intact.
    if bridge:
        transport = "\n\t\t\theader_up -Referer"
        upstream = "run/iris-ice6/signal.sock"
    else:
        transport = "\n" + render("signal-transport.caddy.in").rstrip()
        upstream = "run/irisdesk/signal.sock"
    return render("Caddyfile.in", PUBLIC_IP=public, BIND_IP=bind, TOKEN=token,
                  TLS_DIR="/run/iris-tls6" if bridge else "{$CREDENTIALS_DIRECTORY}",
                  SIGNAL_SOCKET=upstream, SIGNAL_TRANSPORT=transport,
                  STREAM_POLICY="\n\t\t\tstream_close_delay 24h" if bridge else "")


def public_ipv4(value):
    address = ipaddress.IPv4Address(value)
    if (not address.is_global or address.is_multicast or
            address in ipaddress.IPv4Network("192.0.0.0/24") or
            address in ipaddress.IPv4Network("192.88.99.0/24")):
        raise ValueError("expected public unicast IPv4")
    return address


def stun_endpoint(value):
    host, separator, raw_port = value.partition(":")
    address = public_ipv4(host)
    if separator and not (raw_port.isascii() and raw_port.isdecimal()
                          and 0 < int(raw_port) <= 65535):
        raise ValueError("invalid STUN port")
    return address, int(raw_port) if separator else 3478


def parse_network(argv):
    parser = argparse.ArgumentParser(allow_abbrev=False, add_help=False)
    parser.add_argument("public", type=public_ipv4)
    parser.add_argument("local", type=ipaddress.IPv4Address)
    parser.add_argument("--ipv6", type=ipaddress.IPv6Address, help="directly assigned global IPv6")
    parser.add_argument("--stun2", type=stun_endpoint, metavar="IPV4[:PORT]")
    args = parser.parse_args(argv)
    if args.local.is_unspecified or args.local.is_multicast or args.local.is_loopback:
        parser.error("expected a public IPv4 and a local interface IPv4")
    if args.stun2 and args.stun2[0] in (args.public, args.local):
        parser.error("the second STUN server requires a distinct public IPv4")
    if args.ipv6 is not None and (
            args.ipv6.scope_id or not args.ipv6.is_global or
            args.ipv6 not in GLOBAL_UNICAST or
            args.ipv6 in ipaddress.IPv6Network("2001::/23") or
            args.ipv6 in ipaddress.IPv6Network("2002::/16")):
        parser.error("expected native global unicast IPv6 without a zone ID")
    return args


def ice_environment(args):
    # CROSSDESK_ICE_SERVERS replaces the default list. Keep the legacy v4
    # relay first. A secondary STUN server must never receive TURN credentials.
    primary = f"{args.public}:3478"
    stun, relays = [f"stun:{primary}"], [primary]
    if args.stun2:
        stun.append(f"stun:{args.stun2[0]}:{args.stun2[1]}")
    if args.ipv6:
        stun.append(f"stun:[{args.ipv6}]:3478")
        relays.append(f"[{args.ipv6}]:3478")
    servers = [{"urls": stun}]
    for host in relays:
        servers.append({"urls": [f"turn:{host}?transport={kind}" for kind in ("udp", "tcp")]})
    # systemd EnvironmentFile removes the outer quotes and preserves JSON.
    return "CROSSDESK_ICE_SERVERS='" + json.dumps(servers, separators=(",", ":")) + "'\n"


def check_ipv6(address):
    if address is None:
        return
    # The local-port guard covers only relay-ip. Inspect every interface,
    # including aliases on loopback, before advertising an IPv6 relay.
    links = json.loads(subprocess.check_output(["ip", "-j", "-6", "addr", "show"]))
    global_addresses = [entry for link in links for entry in link["addr_info"]
                        if ipaddress.IPv6Address(entry["local"]) in GLOBAL_UNICAST]
    if len(global_addresses) != 1:
        raise SystemExit("IPv6 relay requires exactly one global unicast address on the host")
    entry = global_addresses[0]
    unstable = ("temporary", "dynamic", "mngtmpaddr", "deprecated", "tentative", "dadfailed")
    forever = 0xffffffff  # iproute2 JSON uses UINT32_MAX for infinite lifetimes.
    if (ipaddress.IPv6Address(entry["local"]) != address or entry["scope"] != "global"
            or any(entry.get(flag) for flag in unstable)
            or entry.get("valid_life_time") != forever or entry.get("preferred_life_time") != forever):
        raise SystemExit("IPv6 relay requires the specified static global unicast address")
    with socket.socket(socket.AF_INET6, socket.SOCK_DGRAM) as sock:
        sock.bind((str(address), 0))


def provision(args):
    if os.geteuid() != 0:
        raise SystemExit("run as root")
    os.umask(0o077)
    for name in ("endpoint", "endpoint-v6", "Caddyfile", "turnserver.conf", "crossdesk.env", "signal-ca.pem"):
        if os.path.lexists(ROOT / name):
            raise SystemExit("Configuration already present. No credentials were replaced.")
    if any(CERTS.iterdir()):
        raise SystemExit("Signaling certificates already present.")
    token, secret = secrets.token_hex(32), secrets.token_hex(32)
    public, local = str(args.public), str(args.local)
    gateway = f"{local} [{args.ipv6}]" if args.ipv6 else local
    # coturn reserves max-bps per allocation. Leave the total budget intact
    # while admitting two calls × two peers × two families × two transports.
    turn = render("turnserver.conf.in", BIND_IP=local, PUBLIC_IP=public,
                  MAX_BPS="2250000" if args.ipv6 else "3000000",
                  SHARED=secret, NONCE=secrets.token_hex(32))
    if args.ipv6:
        turn += render("turnserver-ipv6.conf.in", IPV6=str(args.ipv6))
    internal_tls()
    store(ROOT / "Caddyfile", gateway_config(public, gateway, token))
    store(ROOT / "turnserver.conf", turn)
    store(ROOT / "crossdesk.env", f"""EXTERNAL_IP={public}
COTURN_PUBLIC_HOST={public}
COTURN_PORT=3478
COTURN_AUTH_SECRET={secret}
COTURN_CREDENTIAL_TTL_SECONDS=3600
CROSSDESK_MAX_CONNECTIONS=256
CROSSDESK_MAX_HANDSHAKES=32
CROSSDESK_LOG_RETENTION_DAYS=3
CROSSDESK_OFFLINE_RETENTION_DAYS=1
CROSSDESK_ADMIN_BIND=127.0.0.1
""" + (ice_environment(args) if args.ipv6 or args.stun2 else ""))
    store(ROOT / "endpoint", f"wss://{public}/iris-{token}\n")
    if args.ipv6:
        store(ROOT / "endpoint-v6", f"wss://[{args.ipv6}]/iris-{token}\n")


def main(argv):
    mode = argv[0] if argv and argv[0] in ("print-ice", "preflight", "verify") else None
    args = parse_network(argv[1:] if mode else argv)
    if mode == "print-ice":
        print(ice_environment(args), end="")
        return
    check_ipv6(args.ipv6)
    if mode == "verify":
        cert = ROOT / "acme/live/irisdesk/cert.pem"
        for address in filter(None, (args.public, args.ipv6)):
            check = subprocess.check_output(["openssl", "x509", "-in", cert, "-checkip",
                                             str(address), "-noout"])
            if b"does match" not in check:
                raise SystemExit(f"Missing IPv{address.version} SAN in the WSS certificate")
    elif mode is None:
        provision(args)


if __name__ == "__main__":
    main(sys.argv[1:])
