#!/usr/bin/env python3
"""Add a second, separately certified gateway to an unmodified IPv4 installation."""
import grp
import ipaddress
import os
from pathlib import Path
import re
import socket
import ssl
import stat
import subprocess
import sys
import tempfile
import time

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import configure
    from parallel_turn6 import private_lines
else:
    from . import configure
    from .parallel_turn6 import private_lines

LIVE = configure.ROOT / "acme/live/irisdesk-v6"
RUNTIME = Path("/run/iris-tls6")
KEY = "privkey.pem"
CHAIN = "fullchain.pem"


def endpoint_token(public):
    lines = private_lines(configure.ROOT / "endpoint")
    prefix = f"wss://{public}/iris-".encode("ascii")
    if (len(lines) != 1 or not lines[0].startswith(prefix)
            or not re.fullmatch(rb"[0-9a-f]{64}", lines[0][len(prefix):])):
        raise SystemExit("expected an original private IPv4 endpoint")
    return lines[0][len(prefix):].decode("ascii")


def build_files(args):
    token = endpoint_token(args.public)
    ip = args.ipv6
    return {"Caddyfile6": configure.gateway_config(str(ip), f"[{ip}]", token, bridge=True),
            "endpoint-v6": f"wss://[{ip}]/iris-{token}\n",
            "ice6.env": f"IRIS_PUBLIC_V4={args.public}\nIRIS_PUBLIC_V6={ip}\n"}


def prepare(args, write):
    files = build_files(args)
    for name in files:
        if os.path.lexists(configure.ROOT / name):
            raise SystemExit("existing IPv6 configuration will not be overwritten")
    configure.check_ipv6(args.ipv6)
    for port in (80, 443):
        with socket.socket(socket.AF_INET6, socket.SOCK_STREAM) as sock:
            sock.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
            sock.bind((str(args.ipv6), port))
    if not write:
        return
    created = []
    try:
        for name, value in files.items():
            path = configure.ROOT / name
            with path.open("x", encoding="ascii") as out:
                created.append(path)
                out.write(value)
    except BaseException:
        for path in created:
            path.unlink(missing_ok=True)
        raise


def check_pair(ip, files):
    # Validate both the chain and address before changing either runtime file.
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(files / CHAIN, files / KEY, password=b"")
    subprocess.run(["openssl", "verify", "-purpose", "sslserver", "-verify_ip", str(ip),
                    "-untrusted", str(files / CHAIN), str(files / CHAIN)],
                   check=True, stdout=subprocess.DEVNULL)


def gateway_ip():
    lines = private_lines(configure.ROOT / "ice6.env")
    (addr,) = [line.split(b"=", 1)[1] for line in lines if line.startswith(b"IRIS_PUBLIC_V6=")]
    return ipaddress.IPv6Address(addr.decode("ascii"))


def stage_tls():
    # LoadCredential snapshots the key at startup. SIGUSR1 must see the renewed
    # pair on disk, so publish validated copies in an isolated root-owned dir.
    ip = gateway_ip()
    gid = grp.getgrnam("iris-edge").gr_gid
    RUNTIME.mkdir(mode=0o700, exist_ok=True)
    info = RUNTIME.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid or (info.st_mode & 0o027):
        raise SystemExit("unsafe runtime directory")
    os.chown(RUNTIME, 0, gid)
    RUNTIME.chmod(0o710)
    with tempfile.TemporaryDirectory(dir=RUNTIME) as tmp:
        for name in (CHAIN, KEY):
            path = Path(tmp) / name
            path.write_bytes((LIVE / name).read_bytes())
            os.chown(path, 0, gid)
            path.chmod(0o640)
        check_pair(ip, Path(tmp))
        for name in (CHAIN, KEY):
            os.replace(Path(tmp) / name, RUNTIME / name)


def serving(ip, leaf):
    try:
        with socket.create_connection((ip, 443), timeout=2) as sock:
            with ssl.create_default_context().wrap_socket(sock, server_hostname=ip) as tls:
                return tls.getpeercert(binary_form=True) == leaf
    except OSError:
        return False


def reconcile():
    # Run even when renewal wasn't due. Retry a missed reload, never restart.
    ip = str(gateway_ip())
    leaf = ssl.PEM_cert_to_DER_cert((LIVE / "cert.pem").read_text())
    if serving(ip, leaf):
        return
    subprocess.run(["systemctl", "reload", "iris-edge6.service"], check=True)
    for _ in range(12):
        if serving(ip, leaf):
            return
        time.sleep(0.5)
    raise SystemExit("the IPv6 listener is not serving the expected certificate")


def main(argv):
    if os.geteuid() != 0:
        raise SystemExit("run as root")
    os.umask(0o077)
    if argv == ["reconcile"]:
        reconcile()
        return
    if argv == ["stage-tls"]:
        stage_tls()
        return
    if len(argv) != 4 or argv[0] not in ("preflight", "prepare"):
        raise SystemExit("usage: parallel_edge6.py {preflight|prepare} PUBLIC_IPV4 LOCAL_IPV4 GLOBAL_IPV6")
    args = configure.parse_network([argv[1], argv[2], "--ipv6", argv[3]])
    prepare(args, write=argv[0] == "prepare")


if __name__ == "__main__":
    main(sys.argv[1:])
