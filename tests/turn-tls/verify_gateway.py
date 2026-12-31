"""Route real device WSS and two authenticated Pion allocations through desk_gateway."""
import asyncio
from contextlib import closing
from ipaddress import ip_address
import json
import os
from pathlib import Path
import re
import sqlite3
import ssl
import subprocess
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

from websockets.asyncio.client import connect

import verify
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from deploy import desk_gateway as desk
from scripts.wss import run as wss


async def exercise(tmp, ca, relay, credentials):
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(tmp / "api.crossdesk.cn_bundle.crt", tmp / "api.crossdesk.cn.key")
    with closing(sqlite3.connect(":memory:")) as db:
        gateway = desk.Gateway(desk.Registry(db, os.urandom(32)),
                               relays={ip_address(verify.IP): verify.IP})
        async with gateway.listen(verify.IP, 0, tls) as listener:
            port = listener.sockets[0].getsockname()[1]
            for protocols in [(), ("http/1.1",)]:
                async with connect(f"wss://{verify.IP}:{port}/desk-v1",
                                   ssl=verify.tls(ca, *protocols), proxy=None) as ws:
                    verify.require(json.loads(await ws.recv())["type"] == "challenge", "no challenge")
            # Keep the production backend fixed, remap only its port inside this process.
            tcp = asyncio.open_connection

            async def local(host, requested):
                verify.require((host, requested) == (verify.IP, 3478), "unexpected backend")
                return await tcp(host, relay)

            with patch.object(asyncio, "open_connection", side_effect=local) as dial:
                await asyncio.wait_for(verify.exchange(port, ca, credentials), 20)
                verify.require(dial.await_count == 2, "unexpected number of upstream connections")
        verify.require(not gateway.relay.active and not gateway.relay.running, "connection leak")


def main():
    os.umask(0o077)
    os.environ.pop("SSLKEYLOGFILE", None)
    with tempfile.TemporaryDirectory() as folder, wss.relay(SimpleNamespace(turn=True, check=False)) as ice:
        tmp = Path(folder)
        ca = wss.certificates(tmp, False, False)
        endpoint = json.loads(ice["CROSSDESK_ICE_SERVERS"])[0]["urls"][0]
        port = int(re.fullmatch(r"turn:127\.0\.0\.1:(\d+)\?transport=tcp", endpoint)[1])
        with (tmp / "startup.log").open("w") as log:
            signal = subprocess.Popen([wss.ROOT / "loopback-server", "0", tmp],
                                      env=dict(ice, HOME=folder, TMPDIR=folder, PATH="/usr/bin:/bin"),
                                      cwd=tmp, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
            try:
                signal_port = wss.wait_for_tls(signal, tmp, False)
                credentials = [verify.login(signal_port, ca) for _ in range(2)]
                asyncio.run(exercise(tmp, ca, port, credentials))
            finally:
                wss.terminate(signal)
    print("PASS device WSS and authenticated bidirectional TURN/TLS on one listener")


if __name__ == "__main__":
    main()
