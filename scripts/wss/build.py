"""Build isolated CrossDesk signaling and optional Pion TURN test fixtures."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
WORK = HERE.parents[1] / ".native" / "fixtures"
URL = "https://github.com/kunkundi/crossdesk-server.git"
REVISION = "e758ebb5062f26a29d323b9aaa89da534b893d0a"  # v1.1.54


def build_server(tree):
    def run(*args):
        subprocess.run(args, cwd=tree, check=True)

    # Never reuse a modified checkout or listen on a production interface.
    run("git", "init", "--quiet")
    run("git", "fetch", "--depth=1", URL, REVISION)
    run("git", "-c", "core.autocrlf=false", "checkout", "--detach", REVISION)
    run("git", "apply", "--whitespace=error", HERE / "loopback.patch")
    run("xmake", "f", "-m", "release", "-y")
    run("xmake", "build", "-j", os.getenv("IRIS_JOBS", "3"), "-y", "credential_server_fixture")
    (tree / "out" / "credential_server_fixture").replace(WORK / "loopback-server")


def build_relay(tree):
    env = dict(os.environ, CGO_ENABLED="0", GOTOOLCHAIN="local", GOWORK="off",
               GOFLAGS="-mod=readonly -buildvcs=false")
    for args in (["test", "."], ["build", "-o", tree / "loopback-turn", "."]):
        subprocess.run(["go", *args], cwd=HERE / "relay", env=env, check=True)
    (tree / "loopback-turn").replace(WORK / "loopback-turn")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--turn", action="store_true", help="also build and test the isolated relay")
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("this test fixture currently requires macOS or Linux")
    for command in ["git", "xmake", "openssl"] + (["go"] if args.turn else []):
        if shutil.which(command) is None:
            parser.error(f"{command} is required")
    WORK.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=WORK, prefix="build-") as temp:
        build_server(Path(temp))
        if args.turn:
            build_relay(Path(temp))


if __name__ == "__main__":
    main()
