"""Explicit, opt-in paired dial timing against a dedicated IrisDesk deployment."""
import argparse
import getpass
import os
from pathlib import Path
import re
import resource
import statistics
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from verify import build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", required=True, choices=("auto", "relay"))
    parser.add_argument("--runs", type=int, default=3, choices=range(1, 6))
    parser.add_argument("--target-dir", type=Path)
    args = parser.parse_args()
    if any(key in os.environ for key in ("SSL_CERT_FILE", "SSL_CERT_DIR", "SSLKEYLOGFILE")):
        parser.error("Use the normal system certificate store without logging TLS keys")
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, resource.getrlimit(resource.RLIMIT_CORE)[1]))
    repo = Path(__file__).resolve().parents[2]
    times = []
    with tempfile.TemporaryDirectory(prefix="iris-benchmark-") as work:
        temp = Path(work)
        target = (args.target_dir or temp / "target").resolve()
        build(repo, temp, target, None, args.mode == "relay", live=True)
        endpoint = (getpass.getpass("Dedicated WSS URL (hidden) ") if sys.stdin.isatty()
                    else sys.stdin.readline(256)).strip()
        if not endpoint.startswith("wss://") or len(endpoint) > 250:
            parser.error("Expected a WSS endpoint on stdin")
        variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
        env = {**os.environ, variable: str(repo / "native/out"), "RUST_BACKTRACE": "0"}
        for i in range(1, args.runs + 1):
            if i > 1:
                time.sleep(1)
            try:
                child = subprocess.run(
                    [target / "debug/iris-turn-check", args.mode], cwd=temp, env=env,
                    input=(endpoint + "\n").encode(), stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT, timeout=90)
            except subprocess.TimeoutExpired:
                print(f"{i} timeout", flush=True)
                continue
            # Never forward signaling logs, raw exceptions, credentials or device IDs.
            path = rb"(TURN/(?:UDP|TCP|TLS)?|P2P/IPv[46])"
            result = re.search(rb"^MEASURE " + path + b" " + path + rb" (\d+)$", child.stdout, re.M)
            if child.returncode or not result:
                print(f"{i} failed", flush=True)
                continue
            host, viewer, ms = result.groups()
            times.append(int(ms))
            print(f"{i} host={host.decode()} viewer={viewer.decode()} first_frame={int(ms)}ms",
                  flush=True)
    print(f"Success {len(times)}/{args.runs}")
    if times:
        print(f"Median {statistics.median(times):g}ms")
    if len(times) != args.runs:
        sys.exit(1)


if __name__ == "__main__":
    main()
