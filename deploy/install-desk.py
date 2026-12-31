#!/usr/bin/python3 -BI
"""Add an IPv4-only device gateway to an existing parallel6 deployment."""
import argparse
import contextlib
import fcntl
import hashlib
import ipaddress
import json
import logging
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import ssl
import stat
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
APP = Path("/opt/irisdesk/desk")
CONFIG = Path("/etc/iris-desk")
STATE = Path("/var/lib/iris-desk")
OLD = Path("/etc/irisdesk")
LIVE = OLD / "acme/live/irisdesk"
SYSTEMD = Path("/etc/systemd/system")
SERVICE, TIMER, RENEW = "iris-desk.service", "iris-desk-cert.timer", "iris-desk-cert.service"
UNITS = (SERVICE, TIMER, RENEW)
UPSTREAMS = (Path("/run/iris-ice6/signal.sock"), Path("/run/irisdesk/presence.sock"))
EXISTING = ("iris-edge.service", "iris-edge6.service", "iris-signal.service",
            "iris-presence.service", "iris-ice6.service", "iris-turn.service", "iris-turn6.service",
            "iris-socket@presence.socket", "iris-socket@signal.socket", "iris-renew.timer",
            "iris-renew6.timer")
PORT = 8443
PIP = "pip-26.3.1-py3-none-any.whl"
PIP_SHA256 = "5a08f47025d7d2502ca1434017098ba9ad26ab253cbfde8065aa4accc0d22afb"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def value(prop, unit):
    return subprocess.check_output(["systemctl", "show", "--value", "-p", prop, unit],
                                   text=True).strip()


def check_systemd():
    version = subprocess.check_output(["systemctl", "show", "--value", "-p", "Version"], text=True)
    major = re.match(r"(\d+)", version.strip())
    require(major and int(major[1]) >= 257, "PrivatePIDs requires a running systemd 257 or newer")


def snapshot():
    result = subprocess.check_output(["systemctl", "show", "-p", "Id", "-p", "ActiveState",
                                     "-p", "ActiveEnterTimestampMonotonic", "-p", "MainPID",
                                     *EXISTING], text=True)
    require(result.splitlines().count("ActiveState=active") == len(EXISTING),
            "Expected the complete parallel6 deployment to be running")
    for path in UPSTREAMS:
        require(path.is_socket(), "Missing local upstream socket")
        run("runuser", "-u", "iris-edge", "--", "/usr/bin/test", "-w", path, cwd="/")
    return result


def addresses(public, local):
    public, local = ipaddress.IPv4Address(public), ipaddress.IPv4Address(local)
    require(public.is_global and not public.is_multicast and
            not (local.is_unspecified or local.is_multicast or local.is_loopback or local.is_reserved),
            "Expected public IPv4 and a specific local IPv4 interface address")
    return str(public), str(local)


def read_bind():
    public, local, option = (CONFIG / "bind.env").read_text("ascii").splitlines()
    require(public.startswith("IRIS_DESK_PUBLIC=") and local.startswith("IRIS_DESK_BIND=")
            and option in ("IRIS_DESK_NO_REGISTER=0", "IRIS_DESK_NO_REGISTER=1"),
            "Invalid bind.env")
    return addresses(public.split("=", 1)[1], local.split("=", 1)[1])


def checked_leaf(public):
    chain = LIVE / "fullchain.pem"
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(chain, LIVE / "privkey.pem", password=b"")
    run("openssl", "verify", "-purpose", "sslserver", "-verify_ip", public, "-untrusted",
        chain, chain, stdout=subprocess.DEVNULL)
    run("openssl", "x509", "-in", chain, "-checkend", "3600", "-noout",
        stdout=subprocess.DEVNULL)
    end = "-----END CERTIFICATE-----"
    return ssl.PEM_cert_to_DER_cert(chain.read_text("ascii").split(end, 1)[0] + end)


def connect_local(local):
    # Bind first to make sure the destination is still a local interface.
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        sock.settimeout(4)
        sock.bind((local, 0))
        sock.connect((local, PORT))
        return sock
    except BaseException:
        sock.close()
        raise


def serving(public, local, leaf):
    with connect_local(local) as sock:
        try:
            with ssl.create_default_context().wrap_socket(sock, server_hostname=public) as tls:
                return tls.getpeercert(binary_form=True) == leaf
        except ssl.SSLCertVerificationError as exc:
            # A missed renewal may leave an expired leaf in the running process.
            if exc.verify_code == 10:
                return False
            raise


def wait_for_tls(public, local, leaf):
    deadline = time.monotonic() + 10
    for _ in range(40):
        try:
            if serving(public, local, leaf):
                return
        except ssl.SSLCertVerificationError:
            raise
        except OSError:
            pass
        if time.monotonic() >= deadline:
            break
        time.sleep(0.25)
    raise SystemExit("Gateway is not serving the current IPv4 certificate")


def reconcile():
    if value("ActiveState", SERVICE) != "active":
        return
    public, local = read_bind()
    leaf = checked_leaf(public)
    if not serving(public, local, leaf):
        # LoadCredential snapshots the pair at process start. Never start a stopped gateway.
        run("systemctl", "try-restart", SERVICE)
        wait_for_tls(public, local, leaf)


def probe(public, local):
    from websockets.exceptions import InvalidStatus
    from websockets.sync.client import connect

    @contextlib.contextmanager
    def open_path(path):
        with connect_local(local) as sock:
            with connect(f"wss://{public}:{PORT}{path}", sock=sock, proxy=None,
                         ssl=ssl.create_default_context(), server_hostname=public,
                         open_timeout=5, close_timeout=1, compression=None) as ws:
                yield ws

    unknown = "/d/" + secrets.token_hex(32)
    for path in ("/", unknown, unknown + "/iris/presence"):
        try:
            with open_path(path):
                raise SystemExit("Unexpected public route")
        except InvalidStatus as exc:
            require(exc.response.status_code == 404, "Unexpected route status")
    with open_path("/desk-v1") as ws:
        hello = json.loads(ws.recv(timeout=5))
        require(hello["type"] == "challenge" and re.fullmatch("[0-9a-f]{64}", hello["nonce"]),
                "Invalid gateway challenge")


def verify():
    public, local = read_bind()
    wait_for_tls(public, local, checked_leaf(public))
    run("runuser", "-u", "iris-edge", "--", APP / "venv/bin/python", "-BI",
        APP / "install-desk.py", "probe", public, local, cwd="/")
    require(value("ActiveState", SERVICE) == "active", "Gateway is not running")


def pinned_wheels(src, stage):
    requirements = (HERE / "acme-requirements.txt").read_text("ascii")
    pins = re.findall(r"^(websockets|cryptography|cffi|pycparser)==([0-9.]+) --hash=sha256:([a-f0-9]{64})$",
                      requirements, re.MULTILINE)
    require(len(pins) == 4 and len({name for name, _, _ in pins}) == 4, "Invalid wheel pins")
    # Only unpack approved local files. Never add the entire wheel directory to sys.path.
    for pattern, digest in [(PIP, PIP_SHA256)] + [(f"{name}-{ver}-*.whl", sha) for name, ver, sha in pins]:
        matches = list(src.glob(pattern))
        require(len(matches) == 1, f"Expected exactly one wheel for {pattern}")
        wheel = matches[0]
        require(wheel.is_file() and not wheel.is_symlink(), "Expected a regular wheel")
        data = wheel.read_bytes()
        require(hashlib.sha256(data).hexdigest() == digest, f"Wheel digest mismatch for {pattern}")
        (stage / wheel.name).write_bytes(data)
    (stage / "requirements.txt").write_text(
        "".join(f"{name}=={ver} --hash=sha256:{sha}\n" for name, ver, sha in pins), "ascii")


def prepare(target, wheels):
    with tempfile.TemporaryDirectory(dir="/run") as tmp:
        stage = Path(tmp)
        pinned_wheels(wheels, stage)
        # Only code is readable by the service account. The key and database stay private.
        previous = os.umask(0o022)
        try:
            for filename in ("install-desk.py", "desk_gateway.py", "desk_tls.py", "ice6_bridge.py"):
                shutil.copyfile(HERE / filename, target / filename)
            python = target / "venv/bin/python"
            run("/usr/bin/python3", "-BI", "-m", "venv", "--without-pip", target / "venv")
            run(python, "-PB", "-m", "pip", "--isolated", "--disable-pip-version-check", "install",
                "--require-hashes", "--only-binary=:all:", "--no-index", "--no-cache-dir",
                "--no-compile", "--find-links", stage, "-r", stage / "requirements.txt",
                env={"PATH": os.environ["PATH"], "PYTHONPATH": str(stage / PIP),
                     "PIP_CONFIG_FILE": "/dev/null"}, stdout=subprocess.DEVNULL)
        finally:
            os.umask(previous)
    target.chmod(0o755)
    run("runuser", "-u", "iris-edge", "--", python, "-BI", target / "desk_gateway.py",
        "--help", stdout=subprocess.DEVNULL, cwd="/")


def preflight(public, local):
    for path in (APP, CONFIG, STATE):
        require(not os.path.lexists(path), f"Refusing to overwrite {path}")
    for unit in UNITS:
        require(value("LoadState", unit) == "not-found" and not os.path.lexists(SYSTEMD / unit)
                and not os.path.lexists(SYSTEMD / (unit + ".d")), f"Existing unit {unit}")
    require(f"IRIS_PUBLIC_V4={public}" in (OLD / "ice6.env").read_text("ascii").splitlines(),
            "The IPv4 address differs from the ICE bridge configuration")
    checked_leaf(public)
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind((local, PORT))


def check_units():
    for unit in UNITS:
        require(value("FragmentPath", unit) == str(SYSTEMD / unit), "Unexpected unit location")


def rollback():
    check_units()
    run("systemctl", "disable", "--now", TIMER)
    run("systemctl", "stop", RENEW)
    run("systemctl", "disable", "--now", SERVICE)
    for unit in UNITS:
        require(value("ActiveState", unit) in ("inactive", "failed"), f"Failed to stop {unit}")
    print("Gateway disabled. Unit files, code, master key and database retained.")


def start_and_verify(baseline):
    run("systemctl", "start", SERVICE)
    verify()
    run("systemctl", "enable", "--now", SERVICE, TIMER)
    require(value("ActiveState", TIMER) == "active", "Certificate timer inactive")
    require(snapshot() == baseline, "An existing service changed during activation")


def require_idle():
    # Ignore TIME-WAIT from completed checks. Never log client addresses.
    for state in ("established", "syn-recv"):
        rows = subprocess.check_output(["ss", "-Hnt4", "state", state, f"sport = :{PORT}"])
        require(not rows.strip(), "TCP 8443 has active connections. Refusing to restart the gateway.")


def check_installed(resume):
    check_units()
    require(APP.is_dir() and not APP.is_symlink() and APP.stat().st_uid == os.geteuid()
            and not APP.stat().st_mode & 0o022, "Unsafe application directory")
    for path in (CONFIG / "master.hex", CONFIG / "bind.env", STATE / "devices.db"):
        require(path.is_file() and not path.is_symlink(), "Missing or unsafe gateway state")
    public, local = read_bind()
    checked_leaf(public)
    for unit in (SERVICE, TIMER):
        state = value("ActiveState", unit)
        if resume:
            require(state in ("inactive", "failed") and value("UnitFileState", unit) == "disabled",
                    "Resume expects a disabled gateway and timer")
        else:
            require(state == "active", "Use upgrade --resume for a disabled gateway and timer")
    if resume:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind((local, PORT))
    else:
        require_idle()


def resume(baseline):
    check_installed(True)
    try:
        start_and_verify(baseline)
    except BaseException:
        rollback()
        raise
    print("Gateway and certificate timer resumed.")


def trusted_source(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and not info.st_mode & 0o022,
                f"Expected root-owned source with no group or other write access: {path.name}")
        return source.read()


def upgrade(baseline, restore_service=False):
    check_installed(restore_service)
    with tempfile.TemporaryDirectory(dir=APP, prefix=".upgrade-") as tmp:
        stage = Path(tmp)
        changed = []
        for name in ("desk_tls.py", "desk_gateway.py", "install-desk.py"):
            data = trusted_source(HERE / name)
            compile(data, name, "exec")
            (stage / name).write_bytes(data)
            (stage / name).chmod(0o644)
            if name == "desk_tls.py" and not os.path.lexists(APP / name):
                changed.append(name)
            elif data != trusted_source(APP / name):
                changed.append(name)
                # Backups stay on the same filesystem for atomic restoration.
                os.link(APP / name, stage / (name + ".previous"))
        # Test against the installed bridge and venv without touching the live database.
        (stage / "ice6_bridge.py").write_bytes(trusted_source(APP / "ice6_bridge.py"))
        (stage / "ice6_bridge.py").chmod(0o644)
        stage.chmod(0o755)
        run("runuser", "-u", "iris-edge", "--", APP / "venv/bin/python", "-BI",
            stage / "desk_gateway.py", "--help", stdout=subprocess.DEVNULL, cwd="/")
        replaced = []
        started = False
        try:
            for name in changed:
                os.replace(stage / name, APP / name)
                replaced.append(name)
            if restore_service:
                started = True
                start_and_verify(baseline)
            else:
                if "desk_gateway.py" in changed or "desk_tls.py" in changed:
                    # Recheck immediately before stopping a live listener.
                    require_idle()
                    started = True
                    run("systemctl", "try-restart", SERVICE)
                verify()
                require(value("ActiveState", TIMER) == "active", "Certificate timer inactive")
                require(snapshot() == baseline, "An existing service changed during upgrade")
        except BaseException:
            for name in reversed(replaced):
                previous = stage / (name + ".previous")
                if name == "desk_tls.py" and not previous.exists():
                    (APP / name).unlink()
                else:
                    os.replace(previous, APP / name)
            if started:
                if restore_service:
                    rollback()
                else:
                    require_idle()
                    run("systemctl", "restart", SERVICE)
                    verify()
            raise
    print("Gateway upgrade verified. Existing configuration, master key and device records retained.")


def install(public, local, wheels, baseline):
    # Before activation, remove only files this invocation created. Once the listener
    # may have accepted devices, keep their database and corresponding master key.
    published = []
    activation = False
    APP.mkdir()
    try:
        prepare(APP, wheels)
        CONFIG.mkdir(mode=0o700)
        published.append(CONFIG)
        (CONFIG / "master.hex").write_text(secrets.token_hex(32) + "\n", "ascii")
        (CONFIG / "bind.env").write_text(
            f"IRIS_DESK_PUBLIC={public}\nIRIS_DESK_BIND={local}\nIRIS_DESK_NO_REGISTER=0\n", "ascii")
        for unit in UNITS:
            path = SYSTEMD / unit
            with path.open("xb") as out:
                published.append(path)
                out.write((HERE / "desk/systemd" / unit).read_bytes())
            path.chmod(0o644)
        run("systemctl", "daemon-reload")
        run("systemd-analyze", "verify", "--recursive-errors=no", *UNITS)
        activation = True
        start_and_verify(baseline)
    except BaseException:
        if activation:
            rollback()
        else:
            for path in reversed(published):
                if path == CONFIG:
                    shutil.rmtree(path)
                else:
                    path.unlink()
            shutil.rmtree(APP)
            if len(published) > 1:
                run("systemctl", "daemon-reload")
        raise
    print("Gateway and certificate timer active. Original processes unchanged.")


def main():
    logging.disable(logging.CRITICAL)
    os.umask(0o077)
    os.environ["PATH"] = "/usr/sbin:/usr/bin:/sbin:/bin"
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for name in ("check", "install", "probe"):
        command = actions.add_parser(name)
        command.add_argument("public")
        command.add_argument("local")
        if name != "probe":
            command.add_argument("wheels", type=Path)
    actions.add_parser("upgrade").add_argument("--resume", action="store_true",
                                             help="also start and enable a disabled installation")
    for name in ("verify", "reconcile", "rollback", "resume"):
        actions.add_parser(name)
    args = parser.parse_args()
    if args.action == "probe":
        return probe(*addresses(args.public, args.local))
    require(os.geteuid() == 0, "Run as root")
    lock = os.open(OLD, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action == "reconcile":
            return reconcile()
        if args.action == "rollback":
            return rollback()
        check_systemd()
        baseline = snapshot()
        if args.action == "resume":
            return resume(baseline)
        if args.action == "upgrade":
            return upgrade(baseline, args.resume)
        if args.action == "verify":
            verify()
            require(value("ActiveState", TIMER) == "active", "Certificate timer inactive")
            require(snapshot() == baseline, "An existing process changed during verification")
            print("Local TLS, challenge, denied routes and existing services verified.")
            return
        public, local = addresses(args.public, args.local)
        preflight(public, local)
        if args.action == "check":
            with tempfile.TemporaryDirectory(dir=APP.parent) as tmp:
                prepare(Path(tmp), args.wheels)
            require(snapshot() == baseline, "An existing process changed during preflight")
            print("Gateway preflight passed.")
        else:
            install(public, local, args.wheels, baseline)
    finally:
        os.close(lock)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        # Do not include TLS, WebSocket payloads or credential contents in logs.
        sys.exit(f"Gateway operation failed ({type(exc).__name__})")
