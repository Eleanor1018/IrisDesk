"""macOS only. Exercise both native peers through a single loopback TLS port."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import select
import shutil
import socket
import subprocess as sp
import sys
import tempfile
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
PATCHES = HERE / "patches"
IP = "127.0.0.1"
JOBS = os.getenv("IRIS_JOBS", "2")
sys.dont_write_bytecode = True
sys.path.insert(0, str(REPO / "scripts" / "wss"))
import build as fixtures
import run as wss


class CheckFailed(RuntimeError):
    pass


def require(ok, reason):
    if not ok:
        raise CheckFailed(reason)


def replace(path, old, new, count=1):
    text = path.read_text()
    require(text.count(old) == count, f"Unexpected test anchor in {path.name}")
    path.write_text(text.replace(old, new))


def enable_ipv6_loopback(mini):
    # libnice pairs relays with host addresses of the same family and
    # normally excludes ::1. Keep this fixture usable on IPv4-only Macs.
    before = "network_epoch_ = PreferUnscopedLocalAddresses(agent, cache_paths);"
    replace(mini / "src/ice/ice_agent.cpp", before, before + """
      NiceAddress loopback{};
      nice_address_set_from_string(&loopback, "::1");
      nice_agent_add_local_address(agent, &loopback);""")


def build(tmp, mirror, ipv6):
    # Only ephemeral copies see the test ports, loopback or process-local CA.
    server = tmp / "server"
    server.mkdir()
    sp.run(["git", "init", "-q"], cwd=server, check=True)
    sp.run(["git", "fetch", "--depth=1", mirror.resolve().as_uri() if mirror else fixtures.URL,
            fixtures.REVISION], cwd=server, check=True)
    sp.run(["git", "checkout", "-q", "--detach", fixtures.REVISION], cwd=server, check=True)
    sp.run(["git", "apply", fixtures.HERE / "loopback.patch"], cwd=server, check=True)
    sp.run(["git", "apply", PATCHES / "crossdesk-turn-tls-all.patch"], cwd=server, check=True)
    replace(server / "src/ice_server_config_issuer.cpp", '":443?transport=tcp"', '":24443?transport=tcp"')
    sp.run(["xmake", "f", "-m", "release", "-y"], cwd=server, check=True)
    sp.run(["xmake", "build", "-j", JOBS, "-y", "credential_server_fixture"], cwd=server, check=True)

    mini = tmp / ".native/minirtc"
    sp.run(["git", "clone", "-q", "--no-local", REPO / ".native/minirtc", mini], check=True)
    (tmp / "scripts").mkdir()
    shutil.copyfile(REPO / "scripts/native.py", tmp / "scripts/native.py")
    shutil.copytree(REPO / "native", tmp / "native", ignore=shutil.ignore_patterns("out"))
    sp.run([sys.executable, "-B", "-c", "from scripts.native import prepare; prepare(); prepare()"],
           cwd=tmp, check=True)
    replace(mini / "src/ice/cohosted_turn.h", "port != 443", "port != 24443", 2)
    replace(mini / "src/ice/cohosted_turn.h", "port != 8443", "port != 28443")
    if ipv6:
        enable_ipv6_loopback(mini)
    replace(mini / "src/ws/ws_client_tls.cpp",
            "if (LoadMacSystemAnchorCertificates(ctx)) return ctx;",
            'const char *ca = std::getenv("IRIS_LAB_CA");\n'
            '    if (ca && *ca && SSL_CTX_load_verify_locations(ctx, ca, nullptr) == 1) return ctx;')
    sp.run(["xmake", "f", "-m", "release", "-y", "--USE_CUDA=false", "--target_minver=14.0"],
           cwd=mini, check=True)
    sp.run(["xmake", "b", "-y", "-j", JOBS, "iris_native"], cwd=mini, check=True)
    shutil.copyfile(HERE / "mux.go", tmp / "mux.go")
    sp.run(["go", "build", "-buildvcs=false", "-o", "mux", "mux.go"], cwd=tmp,
           env=dict(os.environ, GOWORK="off", CGO_ENABLED="0", GOPROXY="off"), check=True)
    return server / "out/credential_server_fixture"


def exercise(tmp, binary, signal_port, relay_port, case, turn_ca, host):
    library = tmp / "native/out/libiris_native.dylib"
    require(library.is_file(), "Missing test library")
    wss_port = 28443 if case == "dense" else 24443
    env = dict(HOME=str(tmp), TMPDIR=str(tmp), PATH="/usr/bin:/bin",
               IRIS_WSS_URL=f"wss://{host}:{wss_port}", IRIS_FORCE_TURN="1",
               DYLD_LIBRARY_PATH=str(library.parent), DYLD_PRINT_LIBRARIES="1",
               SSL_CERT_FILE=str(tmp / "fixture.crt"), IRIS_LAB_CA=str(turn_ca))
    target = "dense_desktop_roundtrip" if case == "dense" else "wss_roundtrip"
    mux = sp.Popen([tmp / "mux", str(signal_port), relay_port], cwd=tmp,
                   env={"IRIS_LAB_RELAY_CASE": case, "IRIS_LAB_IPV6": "1" if host == "[::1]" else "0"},
                   stdin=sp.DEVNULL, stdout=sp.PIPE)
    try:
        require(select.select([mux.stdout], [], [], 5)[0] and mux.stdout.readline() == b"24443\n",
                "Loopback port 24443 not available")
        child = sp.run([binary, "transport::tests::" + target, "--exact", "--ignored", "--nocapture"],
                       env=env, cwd=tmp, stdout=sp.PIPE, stderr=sp.STDOUT, timeout=45)
    finally:
        wss.terminate(mux)
    paths = mux.stdout.read().splitlines()
    require(os.fsencode(library) in child.stdout, "Unexpected native library")
    require(paths.count(b"WSS") >= 2, "Both clients must connect to WSS")
    if case == "missing-ca":
        require(b"TURN-HELLO" not in paths, "Advertised TLS without a usable trust store")
    else:
        require(b"TURN-HELLO" in paths, "The client did not attempt TURN/TLS")
    shown = b"Encrypted invite to first frame:" in child.stdout
    require(b"UNEXPECTED-DATA" not in paths, "Client sent TURN data without ALPN")
    if case in ("wrong-ca", "wrong-ip", "no-alpn", "missing-ca"):
        require(b"TURN" not in paths and b"LEGACY" not in paths and not shown and child.returncode != 0
                and b"test result: FAILED." in child.stdout, "Unexpected untrusted relay result")
    else:
        if case == "fallback":
            require(paths.count(b"LEGACY") >= 2 and b"TURN" not in paths,
                    "Expected only the original TCP transport after TLS rejection")
            require(child.stdout.count(b"path: TCP") >= 2, "Both peers must report TURN/TCP")
        else:
            require(paths.count(b"TURN") >= 2 and b"LEGACY" not in paths,
                    "Both clients must use TURN/TLS")
            require(child.stdout.count(b"path: TLS") >= 2, "Both peers must report TURN/TLS")
        require(shown and not child.returncode
                and b"1 passed" in child.stdout, "Missing TURN media or decoder acknowledgement")
    print(f"PASS {case} {host}, WSS={paths.count(b'WSS')} TURN/TLS={paths.count(b'TURN')} "
          f"TURN/TCP={paths.count(b'LEGACY')}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server-mirror", type=Path, help="local Git mirror with the pinned commit")
    parser.add_argument("--ipv6", action="store_true", help="test WSS and TURN/TLS on [::1]")
    args = parser.parse_args()
    address, host = ("::1", "[::1]") if args.ipv6 else (IP, IP)
    require(sys.platform == "darwin", "This native test requires macOS")
    require((wss.ROOT / "loopback-turn").is_file(), "Build scripts/wss fixtures first")
    os.umask(0o077)
    os.environ["MACOSX_DEPLOYMENT_TARGET"] = "14.0"
    data = sp.check_output(["cargo", "test", "-p", "iris-link", "--locked", "--no-run",
                            "--message-format=json"], cwd=REPO)
    binary, = [r["executable"] for r in map(json.loads, data.splitlines())
               if r.get("executable") and r["target"]["name"] == "iris_link"]
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="iris-tls-"))).resolve()
        server = build(tmp, args.server_mirror, args.ipv6)
        # Keep the compatibility address unavailable until the recovery test.
        guard = stack.enter_context(socket.socket(socket.AF_INET6 if args.ipv6 else socket.AF_INET))
        guard.bind((address, 3478))
        unrelated = wss.certificates(tmp, False, True)
        (tmp / "wrong").mkdir()
        wrong_ip = wss.certificates(tmp / "wrong", True, False)
        ice = stack.enter_context(wss.relay(SimpleNamespace(turn=True, check=False, check_release=True)))
        url = json.loads(ice["CROSSDESK_ICE_SERVERS"])[0]["urls"][0]
        relay = re.fullmatch(r"turn:127\.0\.0\.1:(\d+)\?transport=tcp", url)[1]
        ice.update(EXTERNAL_IP=address, CROSSDESK_TURN_TLS_URL=f"turns:{host}:24443?transport=tcp",
                   CROSSDESK_ICE_SERVERS=json.dumps([{"urls": [f"turn:{host}:3478?transport=tcp"]}]))
        log = stack.enter_context((tmp / "startup.log").open("w"))
        signal = sp.Popen([server, "0", tmp], cwd=tmp, stdin=sp.DEVNULL, stdout=log,
                          stderr=sp.STDOUT, env=dict(ice, HOME=str(tmp), TMPDIR=str(tmp), PATH="/usr/bin:/bin"))
        stack.callback(wss.terminate, signal)
        port = wss.wait_for_tls(signal, tmp, False)
        trusted = tmp / "fixture.crt"
        for case, ca in (("solid", trusted), ("dense", trusted), ("wrong-ca", unrelated),
                         ("wrong-ip", wrong_ip), ("no-alpn", trusted),
                         ("missing-ca", tmp / "absent.crt"), ("fallback", unrelated)):
            if case == "fallback":
                guard.close()
            exercise(tmp, binary, port, relay, case, ca, host)


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as exc:
        sys.exit(str(exc))
    except Exception as exc:
        # Do not relay server logs, paths containing secrets or signaling responses.
        sys.exit(f"Native TLS verification failed ({type(exc).__name__})")
