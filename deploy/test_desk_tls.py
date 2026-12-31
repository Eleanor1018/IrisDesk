"""Offline checks for the optional device gateway listeners and relay."""
import asyncio
from contextlib import closing
import ipaddress
import json
from pathlib import Path
import sqlite3
import ssl
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from websockets.asyncio.client import connect

if __package__:
    from . import desk_gateway as desk, desk_tls as tls
    from .test_ice6_bridge import offer, URLS, V4, V6
else:
    import desk_gateway as desk
    import desk_tls as tls
    from test_ice6_bridge import offer, URLS, V4, V6


LOGIN = dict(type="login", ice_config_version=1, turn_tls=True, turn_tls_alpn=True)
SUCCESS = '{"type":"login","status":"success"}'
LOOP = ipaddress.IPv4Address("127.0.0.1")
ALLOCATE = bytes.fromhex("0003 0008 2112a442") + bytes(12) + bytes.fromhex("0019 0004 11000000")


class Policy(unittest.TestCase):
    def test_explicit_configuration(self):
        six = ipaddress.IPv6Address("::1")
        self.assertFalse(tls.public_relays("", [LOOP], 8443))
        self.assertEqual(tls.public_relays(f"{V4},{V6}", [LOOP, six], 443),
                         {LOOP: V4, six: f"[{V6}]"})
        for address, port in [(V4, 8443), (V6, 443), ("127.0.0.1", 443),
                              (V4 + "," + V4, 443), ("224.2.3.4", 443)]:
            with self.assertRaises(ValueError):
                tls.public_relays(address, [LOOP], port)
        self.assertEqual(tls.rate_key("::ffff:127.0.0.1"), tls.rate_key("127.0.0.1"))
        self.assertEqual(tls.rate_key("2600::1"), tls.rate_key("2600::2"))
        self.assertNotEqual(tls.rate_key("2600::1"), tls.rate_key("2600:0:0:1::1"))

    def test_per_socket_login_and_canonical_credentials(self):
        policy = tls.SignalPolicy(V4)
        raw = json.dumps(offer())
        self.assertEqual(policy.reply(raw), raw)
        for invalid in ({"turn_tls": False}, {"turn_tls_alpn": 1}, {"ice_config_version": True}):
            policy.request(json.dumps(LOGIN | invalid))
            policy.reply(SUCCESS)
            self.assertEqual(policy.reply(raw), raw)
        policy.request(json.dumps(LOGIN))
        self.assertEqual(policy.reply(raw), raw)
        policy.reply(SUCCESS)
        updated = policy.reply(raw)
        expected = json.loads(raw)
        expected["ice"]["servers"][1]["urls"].append(f"turns:{V4}:443?transport=tcp")
        self.assertEqual(json.loads(updated), expected)
        self.assertEqual(policy.reply(updated), updated)
        old = json.loads(raw)
        for field, wrong in (("credential", ""), ("expires_at", 0), ("username", "fixture"),
                             ("urls", ["turn:other:3478?transport=tcp"])):
            wrong_offer = json.loads(raw)
            wrong_offer["ice"]["servers"][1][field] = wrong
            bad = json.dumps(wrong_offer)
            self.assertEqual(policy.reply(bad), bad)
        policy.request('{"type":"login"}')
        self.assertEqual(policy.reply(raw), raw)
        ipv6 = tls.SignalPolicy(f"[{V6}]")
        ipv6.request(json.dumps(LOGIN))
        ipv6.reply(SUCCESS)
        self.assertEqual(ipv6.reply(raw), raw)
        old.update(type="user_join_transmission", status="success")
        dual = desk.bridge.extend_ice(json.dumps(old), URLS)
        self.assertIn(f"turns:[{V6}]:443?transport=tcp", ipv6.reply(dual))


class Listeners(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        tmp = self.enterContext(tempfile.TemporaryDirectory())
        key, cert = Path(tmp) / "key", Path(tmp) / "cert"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj",
                        "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1,IP:::1",
                        "-keyout", key, "-out", cert], check=True, capture_output=True)
        server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.load_cert_chain(cert, key)
        self.trust = ssl.create_default_context(cafile=cert)
        db = self.enterContext(closing(sqlite3.connect(":memory:")))
        self.gateway = desk.Gateway(desk.Registry(db, bytes(32)), relays={LOOP: V4})
        service = await self.enterAsyncContext(self.gateway.listen(["127.0.0.1", "::1"], 0, server))
        self.ports = {sock.getsockname()[0]: sock.getsockname()[1] for sock in service.sockets}

    async def test_verified_dual_stack_challenges(self):
        for addr, port in self.ports.items():
            host = f"[{addr}]" if ":" in addr else addr
            async with connect(f"wss://{host}:{port}/desk-v1", ssl=self.trust, proxy=None) as ws:
                self.assertEqual(json.loads(await ws.recv())["type"], "challenge")
        self.assertEqual(len(self.ports), 2)

    async def test_stun_alpn_and_preface_required_before_dial(self):
        reply = b"\x01" + ALLOCATE[1:]

        async def echo(reader, writer):
            try:
                self.assertEqual(await reader.readexactly(len(ALLOCATE)), ALLOCATE)
                writer.write(reply)
                await writer.drain()
            finally:
                writer.close()

        server = await self.enterAsyncContext(await asyncio.start_server(echo, "127.0.0.1", 0))
        tcp = asyncio.open_connection
        async def backend(ip, port):
            self.assertEqual((ip, port), ("127.0.0.1", 3478))
            return await tcp(ip, server.sockets[0].getsockname()[1])

        self.trust.set_alpn_protocols(["stun.turn"])
        with patch.object(asyncio, "open_connection", side_effect=backend) as dial:
            for payload in (b"GET /" + bytes(20), ALLOCATE[:4] + bytes(24), ALLOCATE):
                async with asyncio.timeout(5):
                    reader, writer = await tcp("127.0.0.1", self.ports["127.0.0.1"], ssl=self.trust)
                    writer.write(payload)
                    await writer.drain()
                    self.assertEqual(await reader.read(), reply if payload == ALLOCATE else b"")
                    writer.close()
                    await writer.wait_closed()
            self.assertEqual(dial.await_count, 1)

    async def test_close_blocks_new_handshakes_even_before_listener_drains(self):
        await self.gateway.relay.close()
        await self.check_rejection()

    async def test_relay_limit_rejection_never_starts_websocket_cleanup(self):
        with patch.object(self.gateway.relay.limit, "allow", return_value=False):
            await self.check_rejection()

    async def check_rejection(self):
        loop = asyncio.get_running_loop()
        errors = []
        self.addCleanup(loop.set_exception_handler, loop.get_exception_handler())
        loop.set_exception_handler(lambda _, context: errors.append(context))
        self.trust.set_alpn_protocols(["stun.turn"])
        reader, writer = await asyncio.open_connection("127.0.0.1", self.ports["127.0.0.1"], ssl=self.trust)
        try:
            async with asyncio.timeout(2):
                self.assertFalse(await reader.read(1))
        finally:
            writer.close()
        await asyncio.sleep(0)
        self.assertFalse(self.gateway.relay.running)
        self.assertEqual(errors, [])
