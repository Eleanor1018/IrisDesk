"""Offline tests for desk-v1 and both TLS-to-Unix routes. Requires OpenSSL."""
import asyncio
import json
import logging
from pathlib import Path
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import AsyncMock, patch

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from websockets.asyncio.client import connect
from websockets.asyncio.server import unix_serve
from websockets.exceptions import ConnectionClosed, InvalidStatus

if __package__:
    from . import desk_gateway as desk
else:
    import desk_gateway as desk

DIGEST = "a" * 64
REQUEST = "1" * 32
MASTER = b"x" * 32


def public(key):
    return key.public_key().public_bytes_raw().hex()


def login(key, nonce):
    signature = key.sign(f"IrisDesk/desk/v1/{nonce}".encode("ascii"))
    return {"type": "login", "key": public(key), "signature": signature.hex()}


async def read(ws):
    async with asyncio.timeout(3):
        return json.loads(await ws.recv())


async def write(ws, **message):
    await ws.send(json.dumps(message))


class Storage(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "devices.db"
        self.db = sqlite3.connect(self.path)
        self.addCleanup(self.db.close)
        self.registry = desk.Registry(self.db, MASTER)
        self.key = public(Ed25519PrivateKey.generate())

    def test_collision_restart_and_separate_device_tokens(self):
        with patch.object(desk.secrets, "randbelow", side_effect=[1, 1, 2]):
            first = self.registry.login(self.key, "source")
            second = self.registry.login(public(Ed25519PrivateKey.generate()), "source")
        self.assertEqual((first.number, second.number), ("100000001", "100000002"))
        token = self.registry.token(first)
        self.assertNotEqual(token, self.registry.token(second))
        self.assertNotIn(token.encode(), self.path.read_bytes())
        self.assertNotIn(MASTER, self.path.read_bytes())
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        reopened = desk.Registry(db, MASTER, register=False)
        self.assertEqual(reopened.login(self.key, "new-source"), first)
        self.assertEqual(reopened.lookup(token), first)
        self.assertIsNone(reopened.login("f" * 64, "new-source"))

    def test_live_admin_and_rotation_without_restoring_banned_devices(self):
        first = self.registry.login(self.key, "source")
        second = self.registry.login(public(Ed25519PrivateKey.generate()), "source")
        token = self.registry.token(first)
        for action, banned in (("ban", True), ("rotate", True), ("unban", False), ("rotate", False)):
            result = subprocess.run([sys.executable, "-BI", desk.__file__, "--db", self.path,
                                     "--" + action, first.number], capture_output=True, check=True)
            self.assertEqual(result.stdout + result.stderr, b"")
            self.assertIsNone(self.registry.lookup(token))
            self.assertTrue(self.registry.valid(second))
            current = self.registry.login(first.key, "other")
            self.assertEqual(current is None, banned)
            if not banned:
                self.assertEqual(current.number, first.number)
                self.assertNotEqual(self.registry.token(current), token)
                token = self.registry.token(current)
        self.assertIsNotNone(current)
        self.assertFalse(self.registry.valid(first))

    def test_global_and_per_source_bounds_expire(self):
        limit = desk.Limit(60, 2, 3)
        with patch.object(desk, "time") as clock:
            clock.monotonic.return_value = 50
            self.assertTrue(limit.allow("a"))
            self.assertTrue(limit.allow("a"))
            self.assertFalse(limit.allow("a"))
            self.assertTrue(limit.allow("b"))
            self.assertFalse(limit.allow("c"))
            clock.monotonic.return_value = 110
            self.assertTrue(limit.allow("c"))
            self.assertEqual(limit.counts, {"c": 1})
        self.registry.max_devices = 5
        for i in range(4):
            self.assertIsNotNone(self.registry.login(str(i) * 64, "a"))
        self.assertIsNone(self.registry.login(self.key, "a"))
        self.assertIsNotNone(self.registry.login(self.key, "b"))
        self.assertIsNone(self.registry.login("f" * 64, "c"))
        self.assertIsNotNone(self.registry.login(self.key, "a"))

    def test_strict_wire_format(self):
        for raw in (b"{}", "[]", '{"type":"login","type":"resolve"}', " " * 8193):
            with self.assertRaises(ValueError):
                desk.decode(raw)
        for body in (None, [], 5, "x" * 3073, "é" * 1537, "\ud800"):
            self.assertFalse(desk.valid_body(body))
        self.assertTrue(desk.valid_body("x" * 3072))

    def test_upgrade_retains_old_numbers_without_granting_access(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute("CREATE TABLE devices (public_key TEXT PRIMARY KEY, number TEXT UNIQUE, "
                   "epoch INTEGER DEFAULT 0, banned INTEGER DEFAULT 0)")
        db.execute("INSERT INTO devices VALUES(?, '100000001', 3, 0)", (self.key,))
        db.commit()
        registry = desk.Registry(db, MASTER, register=False)
        device = registry.login(self.key, "a")
        self.assertEqual(device, desk.Device(self.key, "100000001", 3))
        self.assertEqual(registry.access(device), 0)

    def test_ban_releases_capacity_and_pair_is_atomic_across_revocation(self):
        self.registry.max_devices = 2
        host = self.registry.login(self.key, "a")
        viewer = self.registry.login("a" * 64, "a")
        self.assertIsNone(self.registry.login("b" * 64, "a"))
        desk.administer(self.db, viewer.number, "ban")
        with self.assertRaises(ValueError):
            self.registry.pair(host, viewer)
        self.assertEqual(self.registry.access(host), 0)
        self.assertIsNone(self.registry.login(viewer.key, "b"))
        replacement = self.registry.login("b" * 64, "a")
        with self.assertRaises(ValueError):
            desk.administer(self.db, viewer.number, "unban", 2)
        self.assertIsNone(self.registry.login(viewer.key, "b"))
        desk.administer(self.db, replacement.number, "ban")
        desk.administer(self.db, viewer.number, "unban", 2)
        self.assertEqual(self.registry.login(viewer.key, "b").number, viewer.number)


class LocalGateway(unittest.IsolatedAsyncioTestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(dir="/tmp")
        cls.addClassCleanup(tmp.cleanup)
        key, cert = Path(tmp.name) / "key.pem", Path(tmp.name) / "cert.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj",
                        "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", key, "-out", cert], check=True, capture_output=True)
        cls.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        cls.tls.load_cert_chain(cert, key)
        cls.trust = ssl.create_default_context(cafile=cert)

    async def asyncSetUp(self):
        self.addCleanup(logging.disable, logging.root.manager.disable)
        logging.disable(logging.CRITICAL)
        tmp = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.path = root / "devices.db"
        self.db = sqlite3.connect(self.path, timeout=0)
        self.addCleanup(self.db.close)
        self.registry = desk.Registry(self.db, MASTER)
        self.gateway = desk.Gateway(self.registry, root / "signaling", root / "presence")
        self.upgrades, self.received = asyncio.Queue(), asyncio.Queue()

        async def echo(ws):
            self.upgrades.put_nowait((ws.local_address, ws.request.path, ws.request.headers))
            try:
                if ws.request.path == "/iris/presence":
                    await write(ws, type="challenge", nonce="9" * 64)
                async for data in ws:
                    self.received.put_nowait(data)
                    await ws.send(data)
            except ConnectionClosed:
                pass

        for path in (self.gateway.signal, self.gateway.presence):
            await self.enterAsyncContext(unix_serve(echo, path, compression=None))
        self.enterContext(patch.object(desk, "RECHECK", 0.025))
        server = await self.enterAsyncContext(self.gateway.listen("127.0.0.1", 0, self.tls))
        self.base = f"wss://127.0.0.1:{server.sockets[0].getsockname()[1]}"

    async def open(self, path="/desk-v1", headers=None):
        return await self.enterAsyncContext(
            connect(self.base + path, ssl=self.trust, proxy=None, open_timeout=3,
                    close_timeout=1, additional_headers=headers))

    async def rejected(self, path, status=404):
        with self.assertRaises(InvalidStatus) as err:
            await self.open(path)
        self.assertEqual(err.exception.response.status_code, status)

    async def device(self, key=None):
        key = key or Ed25519PrivateKey.generate()
        ws = await self.open()
        challenge = await read(ws)
        self.assertEqual(challenge["type"], "challenge")
        self.assertRegex(challenge["nonce"], "^[0-9a-f]{64}$")
        await write(ws, **login(key, challenge["nonce"]))
        ready = await read(ws)
        self.assertEqual(ready["type"], "ready")
        self.assertIs(ready["pair_receipt"], True)
        self.assertRegex(ready["number"], "^[1-9][0-9]{8}$")
        self.assertRegex(ready["token"], "^[0-9a-f]{64}$")
        ws.number, ws.token, ws.key = ready["number"], ready["token"], public(key)
        ws.private = key
        return ws

    async def presence(self, ws, device):
        nonce = (await read(ws))["nonce"]
        signature = device.private.sign(f"IrisDesk/presence/v1/{nonce}".encode("ascii"))
        raw = json.dumps(dict(type="login", id=device.key, signature=signature.hex(), peers=[]))
        await ws.send(raw)
        self.assertEqual(await asyncio.wait_for(ws.recv(), 3), raw)
        self.assertEqual(await self.received.get(), raw)

    async def publish(self, host, digest=DIGEST):
        await write(host, type="publish", digest=digest)
        self.assertEqual(await read(host), {"type": "published", "digest": digest})

    async def resolve(self, viewer, host, request=REQUEST):
        await write(viewer, type="resolve", number=host.number, digest=DIGEST, request=request)
        self.assertEqual(await read(viewer),
                         {"type": "resolved", "request": request, "peer": host.key})

    async def fails(self, ws, kind, request=REQUEST, **fields):
        await write(ws, type=kind, request=request, **fields)
        self.assertEqual(await read(ws), {"type": "failed", "request": request})

    async def dial(self, host, viewer, request=REQUEST):
        await self.publish(host)
        await self.resolve(viewer, host, request)
        await write(viewer, type="dial", request=request, body="opaque")
        self.assertEqual((await read(host))["type"], "dial")

    async def offer(self, host, viewer, request=REQUEST, body="opaque"):
        await write(host, type="offer", request=request, body=body)
        self.assertEqual((await read(viewer))["type"], "offer")

    async def confirm(self, device, peer):
        await write(device, type="paired", peer=peer.key)
        await self.publish(device, "")  # Barrier after the one-way notification.

    def paired_count(self):
        return self.db.execute("SELECT COUNT(*) FROM devices WHERE paired=1").fetchone()[0]

    async def test_nonce_replay_closed_registration_and_strict_login(self):
        key = Ed25519PrivateKey.generate()
        first = await self.open()
        packet = login(key, (await read(first))["nonce"])
        await write(first, **packet)
        ready = await read(first)
        self.registry.register = False
        for fault in ("replay", "new", "extra", "bad_key"):
            socket = await self.open()
            nonce = (await read(socket))["nonce"]
            if fault == "replay":
                payload = packet
            elif fault == "new":
                payload = login(Ed25519PrivateKey.generate(), nonce)
            elif fault == "extra":
                payload = dict(login(key, nonce), id="other")
            else:
                payload = dict(login(key, nonce), key="unknown")
            await write(socket, **payload)
            with self.assertRaises(ConnectionClosed):
                await read(socket)
            self.assertEqual(socket.close_code, 1008)
        second = await self.device(key)
        self.assertEqual((second.number, second.token), (ready["number"], ready["token"]))
        self.assertEqual(self.db.execute("SELECT count(*) FROM devices").fetchone()[0], 1)

    async def test_forward_offer_and_refusal_only_once(self):
        host, viewer, other = await self.device(), await self.device(), await self.device()
        for idx, body in enumerate(("opaque", "")):
            request = str(idx) * 32
            await self.publish(host)
            await self.resolve(viewer, host, request)
            await self.fails(other, "resolve", request, number=host.number, digest=DIGEST)
            await self.fails(other, "dial", request, body="opaque")
            await self.fails(host, "offer", request, body="too early")
            await write(viewer, type="dial", request=request, body="opaque")
            self.assertEqual(await read(host), {"type": "dial", "request": request,
                                                "peer": viewer.key, "body": "opaque"})
            await self.fails(viewer, "dial", request, body="replay")
            await self.fails(other, "offer", request, body="forged")
            await write(host, type="offer", request=request, body=body)
            self.assertEqual(await read(viewer), {"type": "offer", "request": request,
                                                  "peer": host.key, "body": body})
            await self.fails(host, "offer", request, body="replay")
            await self.publish(host)
            await self.fails(other, "resolve", request, number=host.number, digest=DIGEST)

    async def test_concurrent_dials_consume_one_generation(self):
        host, a, b = await self.device(), await self.device(), await self.device()
        await self.publish(host)
        requests = {a: "2" * 32, b: "3" * 32}
        await asyncio.gather(*(self.resolve(ws, host, req) for ws, req in requests.items()))
        await asyncio.gather(*(write(ws, type="dial", request=req, body="opaque")
                               for ws, req in requests.items()))
        dial = await read(host)
        winner, loser = (a, b) if dial["peer"] == a.key else (b, a)
        self.assertEqual(dial["request"], requests[winner])
        self.assertEqual(await read(loser), {"type": "failed", "request": requests[loser]})
        await self.publish(host)
        await self.fails(loser, "dial", requests[loser], body="retry")

    async def test_unknown_self_revoked_invalid_input_and_replaced_publication(self):
        host, viewer = await self.device(), await self.device()
        await self.publish(host)
        await self.fails(host, "resolve", number=host.number, digest=DIGEST)
        await self.fails(viewer, "resolve", number=host.number, digest="0" * 64)
        await self.fails(viewer, "resolve", number="000000000", digest=DIGEST)
        await self.fails(viewer, "resolve", number=host.number, digest=DIGEST, peer=host.key)
        await self.resolve(viewer, host)
        for body in ("", None, "x" * 3073):
            await self.fails(viewer, "dial", body=body)
        await self.publish(host)
        await self.fails(viewer, "dial", body="old generation")
        await self.resolve(viewer, host, "2" * 32)
        await self.publish(host, "")
        await self.fails(viewer, "dial", "2" * 32, body="withdrawn")
        await self.fails(viewer, "resolve", "3" * 32, number=host.number, digest=DIGEST)

    async def test_expiration_on_every_transition(self):
        host, viewer = await self.device(), await self.device()
        with patch.object(desk, "time") as clock:
            clock.monotonic.return_value = 10
            await self.publish(host)
            await self.resolve(viewer, host)
            clock.monotonic.return_value = 20
            await self.fails(viewer, "dial", body="late")
            clock.monotonic.return_value = 309
            await self.resolve(viewer, host, "2" * 32)
            clock.monotonic.return_value = 310
            await self.fails(viewer, "dial", "2" * 32, body="expired")
            await self.fails(viewer, "resolve", "3" * 32, number=host.number, digest=DIGEST)
            await self.publish(host)
            await self.resolve(viewer, host, "4" * 32)
            await write(viewer, type="dial", request="4" * 32, body="opaque")
            self.assertEqual((await read(host))["type"], "dial")
            clock.monotonic.return_value = 355
            await self.fails(host, "offer", "4" * 32, body="late")

    async def test_reconnect_and_disconnect_invalidate_calls(self):
        key = Ed25519PrivateKey.generate()
        host, viewer = await self.device(key), await self.device()
        await self.publish(host)
        await self.resolve(viewer, host)
        replacement = await self.device(key)
        await self.publish(replacement)
        await self.fails(viewer, "dial", body="old session")
        await self.resolve(viewer, replacement, "2" * 32)
        await write(viewer, type="dial", request="2" * 32, body="opaque")
        self.assertEqual((await read(replacement))["type"], "dial")
        await viewer.close()
        await self.fails(replacement, "offer", "2" * 32, body="offline")

    async def test_verified_tls_exact_paths_and_fresh_unix_handshakes(self):
        device = await self.device()
        await self.dial(device, await self.device())
        private = "/d/" + device.token
        for path in ("/", "/iris/presence", "/desk-v1/", "/d/" + "0" * 64, private + "/",
                     private + "?query", private + "/iris/presence/"):
            await self.rejected(path)
        self.assertTrue(self.upgrades.empty())
        for suffix, backend in (("", self.gateway.signal), ("/iris/presence", self.gateway.presence)):
            ws = await self.open(private + suffix, {"X-Iris-Client-IP": "1.2.3.4", "Cookie": "x",
                                                  "X-Forwarded-For": "5.6.7.8", "Referer": "sample"})
            self.assertNotIn("Sec-WebSocket-Extensions", ws.response.headers)
            async with asyncio.timeout(3):
                local, path, headers = await self.upgrades.get()
                self.assertEqual((local, path), (str(backend), suffix or "/"))
                self.assertEqual(headers.get("X-Iris-Client-IP"), "127.0.0.1" if suffix else None)
                for name in ("X-Forwarded-For", "Cookie", "Referer"):
                    self.assertNotIn(name, headers)
                if suffix:
                    await self.presence(ws, device)
                for data in (b"\xff", '{"type":"login"}'):
                    await ws.send(data)
                    self.assertEqual(await self.received.get(), data)
                    self.assertEqual(await ws.recv(), data)
                await (await ws.ping(b"ok"))

    async def test_live_ban_closes_directory_and_existing_proxies(self):
        device = await self.device()
        await self.dial(device, await self.device())
        path = "/d/" + device.token
        proxies = [await self.open(path + suffix) for suffix in ("", "/iris/presence")]
        desk.administer(self.db, device.number, "ban")
        await self.rejected(path)
        async with asyncio.timeout(3):
            for ws in [device, *proxies]:
                await ws.wait_closed()
                self.assertEqual(ws.close_code, 1008)
        self.assertNotIn(device.number, self.gateway.broker.online)

    async def test_registration_does_not_grant_relay_or_another_identity(self):
        host, viewer = await self.device(), await self.device()
        path = "/d/" + host.token
        await self.rejected(path)
        await self.confirm(viewer, host)
        await self.confirm(host, viewer)
        await self.publish(host)
        await self.resolve(viewer, host)
        await self.rejected(path)
        await self.rejected("/d/" + viewer.token)
        self.assertTrue(self.upgrades.empty())
        for identity in (host.key, viewer.key):
            ws = await self.open(path + "/iris/presence")
            nonce = (await read(ws))["nonce"]
            sig = viewer.private.sign(f"IrisDesk/presence/v1/{nonce}".encode("ascii"))
            await write(ws, type="login", id=identity, signature=sig.hex(), peers=[])
            await asyncio.wait_for(ws.wait_closed(), 3)
            self.assertEqual(ws.close_code, 1008)
        self.assertTrue(self.received.empty())
        await self.presence(await self.open(path + "/iris/presence"), host)
        self.assertEqual(self.paired_count(), 0)

    async def test_delayed_pair_receipt_is_bound_to_both_confirmations(self):
        host, viewer = await self.device(), await self.device()
        await self.dial(host, viewer)
        await self.offer(host, viewer)
        pending = self.gateway.broker.pairings[self.gateway.broker.online[viewer.number]]
        pending.started -= 200
        # A slow OS dialog can exceed the old 180 second window. Fresh
        # temporary signal connections must still close at the 90s boundary.
        await self.rejected("/d/" + viewer.token)
        await write(viewer, type="paired", peer=host.key, request="2" * 32)
        await self.publish(viewer, "")
        self.assertIsNone(pending.confirmed)
        await write(viewer, type="paired", peer=host.key, request=REQUEST)
        await self.publish(viewer, "")
        self.assertEqual(self.paired_count(), 0)
        await self.confirm(host, viewer)
        self.assertEqual(await read(viewer), {"type": "pair_confirmed", "request": REQUEST})
        self.assertEqual(self.paired_count(), 2)

    async def test_expired_pairing_never_receives_a_receipt(self):
        host, viewer = await self.device(), await self.device()
        await self.dial(host, viewer)
        await self.offer(host, viewer)
        await self.confirm(host, viewer)
        pending = self.gateway.broker.pairings[self.gateway.broker.online[viewer.number]]
        pending.started -= desk.PAIR_TTL + 1
        await write(viewer, type="paired", peer=host.key, request=REQUEST)
        await self.publish(viewer, "")
        self.assertEqual(self.paired_count(), 0)

    async def test_both_sessions_confirm_before_persistent_grant(self):
        host, viewer, other = await self.device(), await self.device(), await self.device()
        await self.dial(host, viewer)
        for device in (host, viewer):
            await self.open("/d/" + device.token)
        await self.rejected("/d/" + other.token)
        await self.confirm(host, viewer)
        await self.confirm(viewer, host)
        self.assertEqual(self.paired_count(), 0)
        await self.offer(host, viewer)
        await self.confirm(host, viewer)
        await self.confirm(host, viewer)
        await self.confirm(viewer, other)
        await self.confirm(other, host)
        self.assertEqual(self.paired_count(), 0)
        await self.confirm(viewer, host)
        self.assertEqual(self.paired_count(), 2)
        await host.close()
        await viewer.close()
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        registry = desk.Registry(db, MASTER, register=False)
        for device in (host, viewer):
            self.assertEqual(registry.access(registry.lookup(device.token)), 1)
            await self.open("/d/" + device.token)
        await self.rejected("/d/" + other.token)

    async def test_refusal_replacement_and_reconnect_cancel_temporary_grants(self):
        host, viewer, other = await self.device(), await self.device(), await self.device()
        path = "/d/" + viewer.token
        await self.dial(host, viewer)
        proxy = await self.open(path)
        await self.offer(host, viewer, body="")
        await self.rejected(path)
        await asyncio.wait_for(proxy.wait_closed(), 3)
        await self.dial(host, viewer, "2" * 32)
        await self.offer(host, viewer, "2" * 32)
        await self.confirm(viewer, host)
        await self.dial(host, other, "3" * 32)
        await self.confirm(host, viewer)
        await self.rejected(path)
        await self.offer(host, other, "3" * 32)
        await self.confirm(host, other)
        new_session = await self.device(other.private)
        await self.confirm(new_session, host)
        self.assertEqual(self.paired_count(), 0)
        await self.rejected("/d/" + new_session.token)

    async def test_temporary_signal_and_pairing_deadlines_are_separate(self):
        host, viewer = await self.device(), await self.device()
        path = "/d/" + host.token
        with patch.object(desk, "time") as clock:
            clock.monotonic.return_value = 10
            await self.dial(host, viewer)
            await self.offer(host, viewer)
            clock.monotonic.return_value = 99
            proxy = await self.open(path)
            clock.monotonic.return_value = 100
            await self.rejected(path)
            clock.monotonic.return_value = 10 + desk.PAIR_TTL - 1
            await asyncio.sleep(0.06)
            await proxy.send("still pending")
            self.assertEqual(await asyncio.wait_for(proxy.recv(), 3), "still pending")
            await self.confirm(host, viewer)
            clock.monotonic.return_value = 10 + desk.PAIR_TTL
            await self.confirm(viewer, host)
            await asyncio.wait_for(proxy.wait_closed(), 3)
            self.assertEqual(self.paired_count(), 0)
            await self.dial(host, viewer, "2" * 32)
            await self.offer(host, viewer, "2" * 32)
            clock.monotonic.return_value = 10 + 2 * desk.PAIR_TTL - 1
            await self.confirm(host, viewer)
            await self.confirm(viewer, host)
            self.assertEqual(self.paired_count(), 2)
            await self.open(path)

    async def test_isolated_signal_capacity_and_rate_budgets(self):
        host, viewer = await self.device(), await self.device()
        await self.dial(host, viewer)
        path = "/d/" + host.token
        other = "/d/" + viewer.token
        self.gateway.handshakes = desk.Limit(60, 1, 10)
        await self.rejected("/")
        await self.rejected("/", 429)
        await self.open(path)
        await self.open(path)
        await self.rejected(path, 503)
        with patch.object(desk, "SIGNAL_LIMIT", 2):
            await self.rejected(other, 503)
        with patch.object(desk, "SIGNAL_PER_SOURCE", 2):
            await self.rejected(other, 503)
        self.gateway.proxy_limits["signal"] = desk.Limit(60, 1, 10)
        await self.open(other)
        await self.rejected(other, 429)
        await self.presence(await self.open(path + "/iris/presence"), host)

    async def test_exclusive_db_lock_fails_closed_without_losing_monitor(self):
        host, viewer = await self.device(), await self.device()
        await self.dial(host, viewer)
        path = "/d/" + host.token
        proxy = await self.open(path)
        writer = sqlite3.connect(self.path)
        self.addCleanup(writer.close)
        writer.execute("BEGIN EXCLUSIVE")
        try:
            await self.rejected(path, 503)
            await asyncio.wait_for(proxy.wait_closed(), 3)
        finally:
            writer.rollback()
        replacement = await self.device(host.private)
        desk.administer(self.db, replacement.number, "ban")
        await asyncio.wait_for(replacement.wait_closed(), 3)
        self.assertEqual(replacement.close_code, 1008)

    async def test_socket_and_handshake_limits(self):
        device = await self.device()
        await self.dial(device, await self.device())
        path = "/d/" + device.token
        with patch.object(desk, "PER_DEVICE", 1):
            ws = await self.open(path)
            await ws.send("hello")
            self.assertEqual(await asyncio.wait_for(ws.recv(), 3), "hello")
            await self.rejected(path, 503)
        with patch.object(desk, "PER_SOURCE", 2):
            await self.rejected("/desk-v1", 503)
        self.gateway.handshakes = desk.Limit(60, 1, 10)
        await self.rejected("/")
        await self.rejected("/desk-v1", 429)

    async def test_wrong_digest_budget_survives_reconnection(self):
        key = Ed25519PrivateKey.generate()
        host, viewer = await self.device(), await self.device(key)
        await self.publish(host)
        self.gateway.broker.resolves = desk.Limit(60, 1, 10)
        await self.fails(viewer, "resolve", number=host.number, digest="0" * 64)
        viewer = await self.device(key)
        await self.fails(viewer, "resolve", number=host.number, digest=DIGEST)

    async def test_proxy_byte_and_message_budgets_reset(self):
        source = AsyncMock()
        source.recv.side_effect = ["é" * 50, b"x"] + [""] * 201
        reader = desk.LimitedReader(source, 100, 100)
        with patch.object(desk, "time") as clock:
            clock.monotonic.return_value = 100
            self.assertEqual(await reader.recv(), "é" * 50)
            with self.assertRaises(ValueError):
                await reader.recv()
            clock.monotonic.return_value = 110
            for _ in range(200):
                self.assertEqual(await reader.recv(), "")
            with self.assertRaises(ValueError):
                await reader.recv()

    async def test_proxy_frame_size(self):
        device = await self.device()
        await self.dial(device, await self.device())
        for suffix, size in (("", 65536), ("/iris/presence", 16384)):
            async with asyncio.timeout(3):
                ws = await self.open("/d/" + device.token + suffix)
                if suffix:
                    await self.presence(ws, device)
                data = b"x" * size
                await ws.send(data)
                self.assertEqual(await ws.recv(), data)
                self.assertEqual(await self.received.get(), data)
                await ws.send(data + b"x")
                await ws.wait_closed()
                self.assertTrue(self.received.empty())


if __name__ == "__main__":
    unittest.main()
