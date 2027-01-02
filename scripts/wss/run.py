"""Run one command against verified WSS on a clean, loopback-only CrossDesk.

Usage:
  python3 run.py -- cargo test ...
  python3 run.py --wrong-host -- cargo test ...
  python3 run.py --untrusted -- cargo test ...
  python3 run.py --turn -- cargo test ...
  python3 run.py --single-pair --check-release -- cargo test ...
  python3 run.py --delay-allocate-ms 3000 -- cargo test ...
  python3 run.py --check  # certificates only, no network activity
"""
import argparse
import contextlib
import json
import os
import re
import secrets
import select
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / ".native" / "fixtures"
IP = "127.0.0.1"


def certificates(directory, wrong_host, untrusted):
    def openssl(*args):
        proc = subprocess.run(["openssl", *args], cwd=directory,
                              env={"PATH": os.environ["PATH"], "HOME": str(directory)},
                              capture_output=True, text=True)
        if proc.returncode:
            raise RuntimeError(proc.stderr.strip())

    def generate_ca(name):
        openssl("req", "-new", "-x509", "-newkey", "rsa:2048", "-noenc", "-sha256",
                "-days", "1", "-subj", f"/CN=IrisDesk Temporary {name} CA",
                "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                "-addext", "subjectKeyIdentifier=hash",
                "-keyout", f"{name}.key", "-out", f"{name}.crt")

    generate_ca("fixture")
    openssl("req", "-new", "-newkey", "rsa:2048", "-noenc", "-subj", "/CN=localhost",
            "-keyout", "api.crossdesk.cn.key", "-out", "localhost.csr")
    san = "DNS:localhost" if wrong_host else "DNS:localhost,IP:127.0.0.1,IP:::1"
    (directory / "extensions").write_text(
        "basicConstraints=critical,CA:FALSE\n"
        "keyUsage=critical,digitalSignature,keyEncipherment\n"
        "extendedKeyUsage=serverAuth\n"
        "subjectKeyIdentifier=hash\n"
        "authorityKeyIdentifier=keyid:always\n"
        f"subjectAltName={san}\n"
    )
    openssl("x509", "-req", "-sha256", "-days", "1", "-set_serial", "2",
            "-in", "localhost.csr", "-CA", "fixture.crt", "-CAkey", "fixture.key",
            "-extfile", "extensions", "-out", "api.crossdesk.cn_bundle.crt")
    openssl("verify", "-x509_strict", "-purpose", "sslserver", "-CAfile", "fixture.crt",
            "-verify_hostname" if wrong_host else "-verify_ip",
            "localhost" if wrong_host else IP, "api.crossdesk.cn_bundle.crt")
    (directory / "fixture.key").unlink()
    if untrusted:
        generate_ca("unrelated")
        (directory / "unrelated.key").unlink()
        return directory / "unrelated.crt"
    return directory / "fixture.crt"


def wait_for_tls(server, directory, wrong_host):
    log = directory / "startup.log"
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        startup = log.read_text(errors="replace")
        if server.poll() is not None:
            raise RuntimeError("CrossDesk stopped before listening. " + startup[-1000:])
        found = re.search(r"Signal server listening on port \[(\d+)\]", startup)
        if found:
            port = int(found.group(1))
            if not 0 < port <= 65535:
                raise RuntimeError("Invalid port assigned")
            # Independently check the chain and hostname of the fixture itself.
            ctx = ssl.create_default_context(cafile=str(directory / "fixture.crt"))
            with socket.create_connection((IP, port), timeout=4) as sock:
                with ctx.wrap_socket(sock, server_hostname="localhost" if wrong_host else IP):
                    return port
        time.sleep(.05)
    raise RuntimeError("Timed out waiting for the local WSS listener")


def terminate(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=12)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


@contextlib.contextmanager
def relay(args):
    check_release = getattr(args, "check_release", False)
    if not (args.turn or check_release) or args.check:
        yield {"CROSSDESK_ICE_SERVERS": "[]"}
        return
    secret = secrets.token_hex(32)
    single_pair = getattr(args, "single_pair", False)
    delay = getattr(args, "delay_allocate_ms", None)
    udp = single_pair or not args.turn
    env = {"COTURN_AUTH_SECRET": secret}
    slow = getattr(args, "slow_approval", False)
    if slow:
        env["IRIS_SLOW_APPROVAL"] = "1"
    if check_release:
        env["IRIS_CHECK_RELEASE"] = "1"
    if delay:
        env["IRIS_ALLOCATE_DELAY_MS"] = str(delay)
    if udp:
        env["IRIS_TURN_UDP"] = "1"
    if single_pair:
        env["IRIS_SINGLE_PAIR"] = "1"
    proc = subprocess.Popen([ROOT / "loopback-turn"], env=env,
                            cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            text=True, start_new_session=True)
    try:
        if not select.select([proc.stdout], [], [], 10)[0]:
            raise RuntimeError("Local TURN server startup timed out")
        match = re.fullmatch(r"PORT (\d+)", proc.stdout.readline().strip())
        if not match or not 0 < int(match[1]) <= 65535:
            raise RuntimeError("Local TURN server failed to bind loopback")
        endpoint = f"turn:{IP}:{match[1]}?transport=tcp"
        endpoints = [endpoint]
        if udp:
            endpoints.insert(0, f"turn:{IP}:{match[1]}?transport=udp")
            print(f"Isolated TURN/UDP + TURN/TCP ready on {IP}", flush=True)
        else:
            print(f"Isolated TURN/TCP ready at {endpoint}", flush=True)
        yield {"CROSSDESK_ICE_SERVERS": json.dumps([{"urls": endpoints}]),
               "COTURN_AUTH_SECRET": secret, "COTURN_CREDENTIAL_TTL_SECONDS": "300" if slow else "120"}
    finally:
        terminate(proc)
        summary = proc.stdout.read().strip()
        print(summary, flush=True)
    if check_release:
        counts = re.search(r"^Before close active=(\d+) udp_active=(\d+) tcp_active=(\d+) udp_allocations=(\d+)$",
                           summary, re.MULTILINE)
        if not counts or proc.returncode != 0:
            raise RuntimeError("Missing pre-close counters. Rebuild the local TURN fixture.")
        active, udp_active, tcp_active, udp_total = map(int, counts.groups())
        if active or udp_active or tcp_active:
            raise RuntimeError("Unreleased TURN allocation before server shutdown")
        if udp and not udp_total:
            raise RuntimeError("No TURN/UDP allocation exercised")
        if delay:
            stats = re.search(r"^UDP allocate_delayed=(\d+) released_before_reply=(\d+)$",
                              summary, re.MULTILINE)
            if not stats or not 0 < int(stats[1]) <= 128:
                raise RuntimeError("Unexpected delayed UDP Allocate response count")
            if int(stats[2]) == 0:
                raise RuntimeError("No lease released before the first response. Increase --delay-allocate-ms.")
    if args.turn and not re.search(r"forwarded=[1-9][0-9]*", summary):
        raise RuntimeError("No TURN packets were forwarded")
    if single_pair and not re.search(r"dropped=[1-9][0-9]*", summary):
        raise RuntimeError("No connectivity checks reached the impaired path")
    if check_release:
        print("PASS no outstanding TURN allocations before server shutdown", flush=True)


def run(args, ice):
    with tempfile.TemporaryDirectory(prefix="session-", dir=ROOT) as temp:
        directory = Path(temp)
        ca = certificates(directory, args.wrong_host, args.untrusted)
        if args.check:
            print("Ephemeral certificate chain verified. No server started.")
            return 0
        server_env = {**ice, "HOME": temp, "TMPDIR": temp, "PATH": "/usr/bin:/bin",
                      "CROSSDESK_MAX_CONNECTIONS": "128",
                      "CROSSDESK_AUTH_WORKERS": "2", "CROSSDESK_AUTH_TIMEOUT_SECONDS": "60"}
        with (directory / "startup.log").open("w") as output:
            server = subprocess.Popen([ROOT / "loopback-server", "0", temp], cwd=temp,
                                      env=server_env, stdin=subprocess.DEVNULL, stdout=output,
                                      stderr=subprocess.STDOUT, start_new_session=True)
            try:
                port = wait_for_tls(server, directory, args.wrong_host)
                url = f"wss://{IP}:{port}"
                print(f"CrossDesk local fixture ready at {url}", flush=True)
                client = dict(os.environ, IRIS_WSS_URL=url, SSL_CERT_FILE=str(ca))
                client.pop("IRIS_FORCE_TURN", None)
                if args.turn:
                    client["IRIS_FORCE_TURN"] = "1"
                return subprocess.run(args.command, env=client).returncode
            finally:
                terminate(server)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument("--wrong-host", action="store_true")
    variants.add_argument("--untrusted", action="store_true")
    variants.add_argument("--turn", action="store_true")
    variants.add_argument("--single-pair", action="store_true",
                          help="advertise UDP and TCP but allow only TCP-to-TCP relay traffic")
    variants.add_argument("--delay-allocate-ms", type=int, metavar="MS",
                          help="delay UDP Allocate success by 1–5000 ms in automatic mode; implies --check-release")
    parser.add_argument("--check-release", action="store_true",
                        help="check outstanding leases before shutting down TURN "
                             "(alone: automatic UDP+TCP; --single-pair: forced UDP+TCP; --turn: forced TCP)")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.delay_allocate_ms is not None:
        if not 1 <= args.delay_allocate_ms <= 5000:
            parser.error("--delay-allocate-ms must be between 1 and 5000")
        args.check_release = True
    if args.check_release and (args.check or args.wrong_host or args.untrusted):
        parser.error("--check-release requires a verified WSS session")
    args.turn = args.turn or args.single_pair
    if args.command[:1] == ["--"]:
        args.command.pop(0)
    if not args.command and not args.check:
        parser.error("pass the test command after --")
    if os.name != "posix":
        parser.error("this test fixture currently requires macOS or Linux")
    ROOT.mkdir(parents=True, exist_ok=True)
    if not args.check:
        needs_turn = args.turn or args.check_release
        binaries = ["loopback-server"] + (["loopback-turn"] if needs_turn else [])
        if not all(os.access(ROOT / binary, os.X_OK) for binary in binaries):
            parser.error("run python3 scripts/wss/build.py" + (" --turn" if needs_turn else ""))

    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    try:
        with relay(args) as ice:
            return run(args, ice)
    except KeyboardInterrupt:
        return 130
    except RuntimeError as error:
        print(error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
