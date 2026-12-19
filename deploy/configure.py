#!/usr/bin/env python3
"""Provision one private deployment, keeping all credentials on this host."""
import argparse
import ipaddress
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

ROOT = Path("/etc/irisdesk")
CERTS = Path("/var/lib/crossdesk/certs")
HERE = Path(__file__).resolve().parent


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
    if any(name in text for name in ["@BIND_IP@", "@PUBLIC_IP@", "@SHARED@", "@NONCE@", "@TOKEN@"]):
        raise ValueError("unresolved template field")
    return text


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("public", type=ipaddress.IPv4Address)
    parser.add_argument("local", type=ipaddress.IPv4Address)
    args = parser.parse_args()
    if os.geteuid() != 0 or not args.public.is_global or args.local.is_unspecified:
        parser.error("run as root with the public IPv4 and the interface IPv4")
    os.umask(0o077)
    for name in ("endpoint", "Caddyfile", "turnserver.conf", "crossdesk.env", "signal-ca.pem"):
        if os.path.lexists(ROOT / name):
            raise SystemExit("Configuration already present. No credentials were replaced.")
    if any(CERTS.iterdir()):
        raise SystemExit("Signaling certificates already present.")
    token, secret = secrets.token_hex(32), secrets.token_hex(32)
    public, local = str(args.public), str(args.local)
    internal_tls()
    store(ROOT / "Caddyfile", render("Caddyfile.in", TOKEN=token, BIND_IP=local, PUBLIC_IP=public))
    store(ROOT / "turnserver.conf", render("turnserver.conf.in", BIND_IP=local,
                                          PUBLIC_IP=public, SHARED=secret,
                                          NONCE=secrets.token_hex(32)))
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
""")
    store(ROOT / "endpoint", f"wss://{public}/iris-{token}\n")


if __name__ == "__main__":
    main()
