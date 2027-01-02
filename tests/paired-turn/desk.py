"""Build or run the automatic short-code flow against a dedicated WSS deployment."""
import argparse
import asyncio
import os
from pathlib import Path
import re
import resource
import stat
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from verify import build


def identities():
    """Keep only two synthetic keys across runs, never profiles or addresses."""
    folder = os.environ.get("IRIS_DESK_TEST_DIR")
    if not folder:
        return os.urandom(64)
    directory = Path(folder)
    directory.mkdir(mode=0o700, exist_ok=True)
    info = directory.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError
    path = directory / "iris-desk-test-seeds.bin"
    try:
        with path.open("xb") as new:
            new.write(os.urandom(64))
    except FileExistsError:
        pass
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as source:
        info = os.fstat(source.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_uid != os.getuid()
                or info.st_mode & 0o077 or info.st_size != 64):
            raise ValueError
        return source.read(64)


def report(log, mode):
    # Don't forward native logging, errors, identifiers, credentials or invitations.
    stages = (b"registered", b"wrong-code")
    if mode == "mobile":
        stages += (b"mobile-view", b"replay-denied", b"mobile-online", b"mobile-restarted",
                   b"mobile-control", b"mobile-revoked")
    else:
        stages += (b"approved-control", b"replay-denied", b"reverse-view")
        if mode == "handover":
            stages += (b"restored", b"paired-redial", b"paired-recovered", b"revoked")
        else:
            stages += (b"paired-redial",)
    stages += (b"complete",)
    passed = 0
    for line in log.splitlines():
        if passed < len(stages) and line == b"DESK " + stages[passed]:
            print("PASS", stages[passed].decode(), flush=True)
            passed += 1
        elif re.fullmatch(rb"DESK media (P2P|TURN) (P2P|TURN)", line):
            print(line.decode(), flush=True)
    return passed == len(stages)


def exercise(binary, repo, temp, origin, seeds, mode, ca=None, slow_approval=False):
    variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
    env = {variable: str(repo / "native/out"), "IRISDESK_DESK_ORIGIN": origin,
           "HOME": str(temp), "TMPDIR": str(temp), "RUST_BACKTRACE": "0", "PATH": os.defpath}
    if ca is not None:
        env["SSL_CERT_FILE"] = str(ca)
        if slow_approval:
            env["IRIS_SLOW_APPROVAL"] = "1"
    try:
        child = subprocess.run(
            [binary, "desk-" + mode], cwd=temp, input=seeds, env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=240)
    except subprocess.TimeoutExpired as exc:
        report(exc.stdout or b"", mode)
        return False
    return report(child.stdout, mode) and not child.returncode


async def loopback(repo, temp, target, handover, mobile=False, slow_approval=False):
    import io
    import sqlite3
    import ssl
    from contextlib import AsyncExitStack, closing, ExitStack, redirect_stdout
    import verify
    if sys.version_info < (3, 11):
        sys.exit("Use Python 3.11+ for the desk gateway")
    sys.path.insert(0, str(repo))
    try:
        from deploy import desk_gateway as gateway
        from scripts.wss import run as fixture
    except ImportError:
        sys.exit("Use Python 3.11+ with the desk gateway dependencies")

    ca = fixture.certificates(temp, False, False)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(temp / "api.crossdesk.cn_bundle.crt", temp / "api.crossdesk.cn.key")
    upstream = ssl.create_default_context(cafile=str(ca))
    network = verify.Network(handover, None, False, None, False)
    signal, presence = str(temp / "s.sock"), str(temp / "p.sock")

    async def client(binary, repo, temp, ca, wss, network):
        # Preserve the gateway's real path, login checks and Unix socket proxy.
        # Only the local hop to the existing CrossDesk/presence fixture needs TLS.
        def route(kind):
            async def forward(reader, writer):
                await verify.bridge(reader, writer, verify.local_port(wss), network, kind, tls=upstream)
            return forward

        async with await asyncio.start_unix_server(route("signal"), signal), \
                   await asyncio.start_unix_server(route("presence"), presence):
            mode = "mobile" if mobile else ("handover" if handover else "relay")
            task = asyncio.create_task(asyncio.to_thread(
                exercise, binary, repo, temp, origin, os.urandom(64), mode, ca, slow_approval))
            if handover:
                marker = temp / "cut-turn"
                while not task.done() and not marker.exists():
                    await asyncio.sleep(.01)
                if not task.done():
                    await network.interrupt()
            if not await task:
                raise RuntimeError("Loopback desktop check failed")
            if handover == "stall" and not network.discarded:
                raise RuntimeError("No traffic discarded on the old route")

    with closing(sqlite3.connect(":memory:")) as db:
        gate = gateway.Gateway(gateway.Registry(db, os.urandom(32)), signal, presence)
        async with gate.listen(verify.IP, 0, tls) as listener, AsyncExitStack() as stack:
            if handover:
                # Include /desk-v1 in the outage without terminating TLS
                # or changing the gateway's authentication logic.
                port = verify.local_port(listener)
                network.connections["gateway"] = set()

                async def front(reader, writer):
                    await verify.bridge(reader, writer, port, network, "gateway")

                listener = await stack.enter_async_context(await asyncio.start_server(front, verify.IP, 0))
            origin = f"wss://{verify.IP}:{verify.local_port(listener)}"
            await asyncio.to_thread(build, repo, temp, target, None, True,
                                    local_desk_origin=origin, mobile=mobile)
            # The fixture normally prints the listener address at startup.
            with redirect_stdout(io.StringIO()):
                options = argparse.Namespace(turn=True, check=False, slow_approval=slow_approval)
                ice = stack.enter_context(fixture.relay(options))
            await verify.run(repo, temp, target, fixture, ice, network, ca=ca, client=client)
            counts = db.execute("SELECT COUNT(*), SUM(paired=1 AND banned=0) FROM devices").fetchone()
            if counts != (2, 2):
                raise RuntimeError("Expected exactly two mutually paired registrations")
            print("PASS mutual pairing persisted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--loopback", action="store_true", help="local TLS gateway, TURN and fresh keys")
    action.add_argument("--build-only", action="store_true", help="offline build, no registration")
    action.add_argument("--live", action="store_true", help="register two test clients and run three sessions")
    parser.add_argument("--slow-approval", action="store_true",
                        help="wait 105s for approval and 78s for screen permission on macOS loopback")
    parser.add_argument("--mobile", action="store_true",
                        help="call the simulated desktop via the mobile C ABI (loopback only)")
    parser.add_argument("--mode", choices=("auto", "relay"), help="live route policy (default auto)")
    parser.add_argument("--handover", choices=("drop", "stall"),
                        help="interrupt all loopback routes during paired redial")
    parser.add_argument("--target-dir", type=Path)
    parser.add_argument("--no-build", action="store_true", help="use a matching prebuilt live fixture")
    args = parser.parse_args()
    if args.slow_approval and (not args.mobile or sys.platform != "darwin"):
        parser.error("--slow-approval requires --loopback --mobile on macOS")
    if args.mobile and (not args.loopback or args.handover):
        parser.error("--mobile requires --loopback without --handover")
    if args.loopback and args.mode:
        parser.error("--loopback always uses the isolated TURN relay")
    if args.handover and not args.loopback:
        parser.error("--handover requires --loopback")
    args.mode = args.mode or "auto"
    if args.no_build and not args.live:
        parser.error("--no-build requires --live")
    if (args.build_only or args.no_build) and not args.target_dir:
        parser.error("specify --target-dir to retain or use a binary")
    origin = os.environ.get("IRISDESK_DESK_ORIGIN", "")
    if not args.loopback and not re.fullmatch(r"wss://(?:[a-zA-Z0-9.-]+|\[[0-9a-fA-F:]+\])(?::[0-9]{1,5})?", origin):
        parser.error("Set IRISDESK_DESK_ORIGIN to the public wss:// origin without a path")
    if any(k in os.environ for k in ("SSL_CERT_FILE", "SSL_CERT_DIR", "SSLKEYLOGFILE")):
        parser.error("Use the normal system certificate store without logging TLS keys")
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, resource.getrlimit(resource.RLIMIT_CORE)[1]))
    repo = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="iris-desk-check-") as work:
        temp = Path(work)
        target = (args.target_dir or temp / "target").resolve()
        if args.loopback:
            asyncio.run(loopback(repo, temp, target, args.handover, args.mobile, args.slow_approval))
            return
        if not args.no_build:
            build(repo, temp, target, None, args.mode == "relay", live=True)
        if args.build_only:
            print("PASS offline build")
            return
        try:
            seeds = identities()
        except (OSError, ValueError):
            sys.exit("Use an owned private test directory with mode 0700")
        try:
            if not exercise(target / "debug/iris-turn-check", repo, temp, origin, seeds, args.mode):
                sys.exit("Desk check failed")
        except OSError:
            sys.exit("Cannot launch live fixture. Check the build directory.")


if __name__ == "__main__":
    main()
