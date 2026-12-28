"""Offline protocol and verified Unix WSS checks. Requires deploy's websockets and OpenSSL."""
import asyncio
import json
import logging
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

from websockets.asyncio.client import unix_connect
from websockets.asyncio.server import unix_serve
from websockets.exceptions import ConnectionClosed, InvalidStatus

if __package__:
    from . import ice6_bridge as bridge
else:
    import ice6_bridge as bridge

V4, V6 = "11.11.11.21", "2600:ffff::1"
URLS = bridge.relay_urls(V4, V6)


def offer():
    expiry, grant = int(time.time()) + 3600, "4" * 32
    stun = {"urls": [f"stun:{V4}:3478"]}
    turn = {"urls": [f"turn:{V4}:3478?transport={t}" for t in ("udp", "tcp")],
            "username": f"{expiry}:test:{grant}", "credential": "fixture", "expires_at": expiry}
    return {"type": "offer", "sdp": "v=0\r\n", "ice": {
        "version": 1, "id": grant, "expires_at": expiry, "servers": [stun, turn]}}


class Grants(unittest.TestCase):
    def test_public_literals_only(self):
        for first, second in [("localhost", V6), ("127.0.0.1", V6), ("224.0.0.1", V6),
                              ("10.1.1.1", V6), (V4, ""), (V4, "fd00::1"), (V4, "::1"),
                              (V4, "::ffff:11.11.11.21"), (V4, V6 + "%eth0"), (V4, V4)]:
            with self.assertRaises(ValueError):
                bridge.relay_urls(first, second)

    def test_both_recipients_keep_credentials_and_ipv4_first(self):
        for kind in ("user_join_transmission", "offer"):
            message = offer()
            if kind != "offer":
                del message["sdp"]
                message.update(type=kind, status="success")
            modified = bridge.extend_ice(json.dumps(message), URLS)
            decoded = json.loads(modified)
            stun, turn = decoded["ice"]["servers"]
            self.assertEqual(stun["urls"].pop(), f"stun:[{V6}]:3478")
            self.assertEqual(turn["urls"][2:], [f"turn:[{V6}]:3478?transport={p}"
                                                for p in ("udp", "tcp")])
            del turn["urls"][2:]
            self.assertEqual(decoded, message)
            self.assertEqual(bridge.extend_ice(modified, URLS), modified)

    def test_never_extend_other_grants(self):
        for edit in (
            lambda m: m.update(type="login"),
            lambda m: m.update(type="user_join_transmission", status="failed"),
            lambda m: m["ice"].update(version=True),
            lambda m: m["ice"].update(id="b" * 32),
            lambda m: m["ice"].update(expires_at=0),
            lambda m: m["ice"]["servers"].pop(),
            lambda m: m["ice"]["servers"].append({"urls": [f"stun:[{V6}]:3478"]}),
            lambda m: m["ice"]["servers"][1].update(expires_at=1),
            lambda m: m["ice"]["servers"][1].pop("credential"),
            lambda m: m["ice"]["servers"][1].update(username="ordinary-account"),
            lambda m: m["ice"]["servers"][1]["urls"].append("turn:other.example:3478"),
            lambda m: m["ice"]["servers"][1].update(urls=["turn:other.example:3478"]),
        ):
            message = offer()
            edit(message)
            raw = json.dumps(message)
            self.assertEqual(bridge.extend_ice(raw, URLS), raw)

    def test_unrecognized_payloads_are_byte_exact(self):
        raw = json.dumps(offer())
        for data in (b"bin", raw.encode(), ' {"type":"answer"}', '{"ice":', '{"ice": []}',
                     raw.replace('{"type":', '{"type":"other","type":'),
                     raw.replace("v=0", "v" * bridge.MAX_REPLY)):
            self.assertIs(bridge.extend_ice(data, URLS), data)


class LocalBridge(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        # Short paths also fit macOS sockaddr_un.
        tmp = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.addCleanup(logging.disable, logging.root.manager.disable)
        logging.disable(logging.CRITICAL)
        root = Path(tmp.name)
        self.front, back = root / "front", root / "back"
        key, cert = root / "test.key", root / "test.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj",
                        "/CN=iris-signal.internal", "-addext", "subjectAltName=DNS:iris-signal.internal",
                        "-keyout", key, "-out", cert], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        self.received = asyncio.Queue()

        async def echo(ws):
            try:
                async for data in ws:
                    self.received.put_nowait(data)
                    await ws.send(data)
            except ConnectionClosed:
                pass

        await self.enterAsyncContext(unix_serve(echo, back, ssl=tls, compression=None))
        with patch.object(bridge, "MAX_CONNECTIONS", 1):
            proxy = await self.enterAsyncContext(await bridge.serve(URLS, cert, self.front, back))
        await proxy.start_serving()

    async def test_only_upstream_messages_change(self):
        self.assertEqual(os.stat(self.front).st_mode & 0o777, 0o600)
        async with asyncio.timeout(5), unix_connect(self.front) as ws:
            self.assertNotIn("Sec-WebSocket-Extensions", ws.response.headers)
            for data in (b"\xff", '{"type":"heartbeat"}', json.dumps(offer())):
                await ws.send(data)
                self.assertEqual(await self.received.get(), data)
                self.assertEqual(await ws.recv(), bridge.extend_ice(data, URLS))
            await (await ws.ping(b"ok"))

    async def test_reject_wrong_target_and_over_capacity(self):
        with self.assertRaises(InvalidStatus) as err:
            await unix_connect(self.front, uri="ws://localhost/iris/presence")
        self.assertEqual(err.exception.response.status_code, 404)
        async with asyncio.timeout(5), unix_connect(self.front) as first:
            await first.send("ready")
            self.assertEqual(await first.recv(), "ready")
            with self.assertRaises(InvalidStatus) as busy:
                await unix_connect(self.front)
            self.assertEqual(busy.exception.response.status_code, 503)

    async def test_crossdesk_message_limit(self):
        async with asyncio.timeout(5):
            # The oversized frame causes the server to close the connection.
            ws = await unix_connect(self.front)
            payload = b"x" * 65536
            await ws.send(payload)
            self.assertEqual(await ws.recv(), payload)
            self.assertEqual(await self.received.get(), payload)
            await ws.send(payload + b"x")
            await ws.wait_closed()
            self.assertEqual(ws.close_code, 1009)
            self.assertTrue(self.received.empty())

    async def test_wrong_tls_name_sends_no_login(self):
        with patch.object(bridge, "HOST", "wrong.internal"):
            async with asyncio.timeout(5), unix_connect(self.front) as ws:
                await ws.send("login")
                await ws.wait_closed()
                self.assertEqual(ws.close_code, 1011)
                self.assertTrue(self.received.empty())


if __name__ == "__main__":
    unittest.main()
