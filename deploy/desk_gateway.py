#!/usr/bin/env python3
"""IrisDesk device directory and WSS gateway. Run one process per directory.

Use --master with a private file created by openssl rand -hex 32. The database
stores the public identity, number and revocation status only. --ban, --unban
and --rotate operate on a live database without requiring the master key.
"""
import argparse
import asyncio
from collections import Counter, deque
from contextlib import asynccontextmanager, closing
from dataclasses import dataclass
import hmac
import ipaddress
import json
import logging
import os
from pathlib import Path
import re
import secrets
import signal
import sqlite3
import ssl
import sys
import time

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
from websockets.asyncio.client import unix_connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed
from websockets.protocol import State

if __package__:
    from . import desk_tls, ice6_bridge as bridge
else:
    # Production runs python -BI in a root-owned installation directory.
    if sys.flags.isolated:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
    import desk_tls
    import ice6_bridge as bridge

SIGNAL = "/run/iris-ice6/signal.sock"
PRESENCE = "/run/irisdesk/presence.sock"
ROUTE = re.compile(r"/d/([0-9a-f]{64})(/iris/presence)?")
NUMBER = re.compile("[1-9][0-9]{8}")
DESK_LIMIT, PRESENCE_LIMIT, SIGNAL_LIMIT = 52, 32, 12
PER_SOURCE, SIGNAL_PER_SOURCE, PER_DEVICE = 16, 6, 2
PUBLISH_TTL, RESOLVE_TTL, OFFER_TTL = 300, 10, 45
# A dial may spend 45s on the offer, 50s connecting, 120s on approval,
# 100s on OS permission and 2 x 20s on capture/presentation. Only the
# already-open sockets and pending confirmation need this full budget.
SIGNAL_TTL, PAIR_TTL = 90, 360
RECHECK = 2


def is_hex(value, size=64):
    return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{size}}}", value) is not None


def decode(raw, limit=8192):
    if not isinstance(raw, str) or len(raw.encode()) > limit:
        raise ValueError
    message = json.loads(raw, object_pairs_hook=bridge.unique_object)
    if not isinstance(message, dict):
        raise ValueError
    return message


def authenticate(nonce, message):
    if (message.keys() != {"type", "key", "signature"} or message["type"] != "login"
            or not is_hex(message["key"]) or not is_hex(message["signature"], 128)):
        raise ValueError
    public = Ed25519PublicKey.from_public_bytes(bytes.fromhex(message["key"]))
    public.verify(bytes.fromhex(message["signature"]), f"IrisDesk/desk/v1/{nonce}".encode("ascii"))
    return message["key"]


class Limit:
    """Sliding window. The global bound also limits storage for distinct sources."""

    def __init__(self, seconds, per_source, total):
        self.seconds, self.per_source, self.total = seconds, per_source, total
        self.events, self.counts = deque(), Counter()

    def allow(self, source):
        now = time.monotonic()
        while self.events and self.events[0][0] <= now:
            _, old = self.events.popleft()
            self.counts[old] -= 1
            if not self.counts[old]:
                del self.counts[old]
        if self.counts[source] >= self.per_source or len(self.events) >= self.total:
            return False
        self.events.append((now + self.seconds, source))
        self.counts[source] += 1
        return True


@dataclass(frozen=True, repr=False)
class Device:
    key: str
    number: str
    epoch: int


class Registry:
    def __init__(self, db, master, max_devices=32, register=True):
        if len(master) != 32:
            raise ValueError
        self.db, self.master = db, master
        self.max_devices, self.register = max_devices, register
        self.registrations = Limit(3600, 4, 16)
        db.execute("""CREATE TABLE IF NOT EXISTS devices (
            public_key TEXT PRIMARY KEY NOT NULL,
            number TEXT UNIQUE NOT NULL,
            epoch INTEGER NOT NULL DEFAULT 0,
            banned INTEGER NOT NULL DEFAULT 0,
            paired INTEGER NOT NULL DEFAULT 0
        )""")
        # Existing devices retain their identity, but no implicit relay grant.
        if "paired" not in {row[1] for row in db.execute("PRAGMA table_info(devices)")}:
            db.execute("ALTER TABLE devices ADD COLUMN paired INTEGER NOT NULL DEFAULT 0")

    def login(self, key, source):
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            row = self.db.execute("SELECT number, epoch, banned FROM devices WHERE public_key=?",
                                  (key,)).fetchone()
            if row:
                return None if row[2] else Device(key, row[0], row[1])
            if (not self.register or at_capacity(self.db, self.max_devices)
                    or not self.registrations.allow(source)):
                return None
            for _ in range(16):
                number = str(100_000_000 + secrets.randbelow(900_000_000))
                if self.db.execute("INSERT INTO devices(public_key,number) VALUES(?,?) "
                                   "ON CONFLICT(number) DO NOTHING", (key, number)).rowcount:
                    return Device(key, number, 0)
            raise RuntimeError("number allocation failed")

    def token(self, device):
        context = f"IrisDesk/device/v1/{device.key}/{device.number}/{device.epoch}".encode("ascii")
        return hmac.digest(self.master, context, "sha256").hex()

    def lookup(self, token):
        # The registry is small. No bearer tokens or token hashes are persisted.
        for row in self.db.execute("SELECT public_key, number, epoch FROM devices WHERE banned=0"):
            device = Device(*row)
            if hmac.compare_digest(self.token(device), token):
                return device
        return None

    def valid(self, device):
        return self.access(device) is not None

    def access(self, device):
        row = self.db.execute("SELECT paired FROM devices WHERE public_key=? AND epoch=? AND banned=0",
                              (device.key, device.epoch)).fetchone()
        return row[0] if row else None

    def pair(self, first, second):
        if first.key == second.key:
            raise ValueError
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            for device in (first, second):
                if not self.db.execute("UPDATE devices SET paired=1 WHERE public_key=? "
                                       "AND epoch=? AND banned=0", (device.key, device.epoch)).rowcount:
                    raise ValueError  # revoked concurrently: roll back both updates


def at_capacity(db, maximum):
    return db.execute("SELECT COUNT(*) FROM devices WHERE banned=0").fetchone()[0] >= maximum


def administer(db, number, action, max_devices=32):
    if not NUMBER.fullmatch(number) or not 1 <= max_devices <= 4096:
        raise ValueError
    with db:
        db.execute("BEGIN IMMEDIATE")
        if (action == "unban" and at_capacity(db, max_devices)
                and db.execute("SELECT 1 FROM devices WHERE number=? AND banned=1",
                               (number,)).fetchone()):
            raise ValueError("device limit reached")
        # Never revive a previously exposed token when unbanning a device.
        banned = {"ban": 1, "unban": 0, "rotate": None}[action]
        if not db.execute("UPDATE devices SET epoch=epoch+1, banned=COALESCE(?,banned) "
                          "WHERE number=?", (banned, number)).rowcount:
            raise ValueError("unknown device")


@dataclass(eq=False, repr=False)
class Publication:
    digest: str
    expiry: float


@dataclass(eq=False, repr=False)
class Session:
    socket: object
    device: Device
    source: str
    publication: Publication | None = None


@dataclass(repr=False)
class Attempt:
    viewer: Session
    host: Session
    publication: Publication | None  # None only after the one-time dial was consumed
    expiry: float


@dataclass(eq=False, repr=False)
class Pairing:
    request: str
    viewer: Session
    host: Session
    started: float
    offered: bool = False
    confirmed: Session | None = None
    receipt: bool = False


async def send(socket, **message):
    async with asyncio.timeout(3):
        await socket.send(json.dumps(message, separators=(",", ":")))


def valid_body(body):
    if not isinstance(body, str):
        return False
    try:
        return len(body.encode()) <= 3072
    except UnicodeError:
        return False


class Broker:
    """Each state transition is synchronous through validation and consumption."""

    def __init__(self, registry):
        self.registry = registry
        self.online = {}
        self.attempts = {}
        self.recent = {}
        self.pairings = {}
        self.resolves = Limit(60, 20, 240)

    def current(self, session):
        return (session is not None and self.online.get(session.device.number) is session
                and session.socket.state is State.OPEN and self.registry.valid(session.device))

    def forget(self, session):
        self.cancel_pairing(session)
        if self.online.get(session.device.number) is session:
            del self.online[session.device.number]
        session.publication = None
        for request, attempt in list(self.attempts.items()):
            if session in (attempt.viewer, attempt.host):
                del self.attempts[request]

    def expire(self, now):
        for request, attempt in list(self.attempts.items()):
            if now >= attempt.expiry:
                del self.attempts[request]
        for request, expiry in list(self.recent.items()):
            if now >= expiry:
                del self.recent[request]
        for session in self.online.values():
            if session.publication and now >= session.publication.expiry:
                session.publication = None
            pairing = self.pairings.get(session)
            if pairing and now >= pairing.started + PAIR_TTL:
                self.cancel_pairing(session)

    def cancel_pairing(self, session):
        pending = self.pairings.get(session)
        if pending:
            del self.pairings[pending.viewer], self.pairings[pending.host]
            self.attempts.pop(pending.request, None)

    def temporary(self, device, existing=False):
        session = self.online.get(device.number)
        pending = self.pairings.get(session)
        # Only sockets opened in the first 90s may wait for user approval.
        ttl = PAIR_TTL if existing else SIGNAL_TTL
        if (pending and session.device == device and time.monotonic() < pending.started + ttl
                and self.current(pending.viewer) and self.current(pending.host)):
            return pending
        return None

    def confirm(self, session, peer, now, request=None):
        pending = self.pairings.get(session)
        if not pending or not pending.offered or now >= pending.started + PAIR_TTL:
            return
        other = pending.viewer if session is pending.host else pending.host
        if other.device.key != peer or not self.current(other):
            return
        if request is not None:
            if pending.viewer is not session or request != pending.request:
                return
            pending.receipt = True
        if pending.confirmed is other:
            self.registry.pair(session.device, other.device)
            self.cancel_pairing(session)
            if pending.receipt:
                return pending
        else:
            pending.confirmed = session

    def resolve(self, viewer, request, message, now):
        if (not self.resolves.allow(viewer.source)
                or message.keys() != {"type", "number", "digest", "request"}
                or not is_hex(message["digest"]) or not isinstance(message["number"], str)
                or not NUMBER.fullmatch(message["number"]) or request in self.recent):
            return None
        host = self.online.get(message["number"])
        publication = host.publication if host else None
        matches = hmac.compare_digest(publication.digest if publication else "0" * 64,
                                      message["digest"])
        if (not matches or not publication or now >= publication.expiry or host is viewer
                or not self.current(host)):
            return None
        # Reserve the ID across both phases and after early completion. The
        # resolve window bounds the number of these short-lived tombstones.
        self.recent[request] = now + RESOLVE_TTL + PAIR_TTL
        self.attempts[request] = Attempt(viewer, host, publication, now + RESOLVE_TTL)
        return host.device.key

    def route(self, session, request, kind, message, now):
        attempt = self.attempts.get(request)
        if (not attempt or now >= attempt.expiry or message.keys() != {"type", "request", "body"}
                or not valid_body(message["body"])):
            return None
        if kind == "dial":
            pub = attempt.publication
            if (session is not attempt.viewer or not pub or now >= pub.expiry
                    or attempt.host.publication is not pub or not self.current(attempt.host)
                    or not message["body"]):
                return None
            # No await before both changes: even two viewers resolving the
            # same publication can only cause one dial to be delivered.
            attempt.host.publication = None
            attempt.publication = None
            attempt.expiry = now + OFFER_TTL
            # A confirmation only names the peer. Bind it to the latest dial
            # on these exact two live sessions, never to a previous generation.
            self.cancel_pairing(attempt.viewer)
            self.cancel_pairing(attempt.host)
            pairing = Pairing(request, attempt.viewer, attempt.host, now)
            self.pairings[attempt.viewer] = self.pairings[attempt.host] = pairing
            return attempt.host
        if (session is not attempt.host or attempt.publication is not None
                or not self.current(attempt.viewer)):
            return None
        del self.attempts[request]
        pairing = self.pairings[session]
        if message["body"]:
            pairing.offered = True
        else:
            self.cancel_pairing(session)
        return attempt.viewer

    async def dispatch(self, session, message):
        if not self.current(session):
            raise ValueError
        now, kind = time.monotonic(), message.get("type")
        if kind == "paired":
            if (message.keys() not in ({"type", "peer"}, {"type", "peer", "request"})
                    or not is_hex(message["peer"])
                    or ("request" in message and not is_hex(message["request"], 32))):
                raise ValueError
            complete = self.confirm(session, message["peer"], now, message.get("request"))
            if complete:
                # Notify only the viewer that requested a receipt, after both
                # authenticated endpoints confirmed and the commit succeeded.
                try:
                    await send(complete.viewer.socket, type="pair_confirmed", request=complete.request)
                except (TimeoutError, ConnectionClosed):
                    pass
            return
        if kind == "publish":
            digest = message.get("digest")
            if message.keys() != {"type", "digest"} or not (digest == "" or is_hex(digest)):
                raise ValueError
            session.publication = Publication(digest, now + PUBLISH_TTL) if digest else None
            await send(session.socket, type="published", digest=digest)
            return
        if kind not in ("resolve", "dial", "offer"):
            raise ValueError
        request = message.get("request")
        if is_hex(request, 32):
            if kind == "resolve":
                peer = self.resolve(session, request, message, now)
                if peer:
                    await send(session.socket, type="resolved", request=request, peer=peer)
                    return
            else:
                target = self.route(session, request, kind, message, now)
                if target:
                    try:
                        await send(target.socket, type=kind, request=request, peer=session.device.key,
                                   body=message["body"])
                        return
                    except (ConnectionClosed, TimeoutError):
                        self.forget(target)
                        await target.socket.close(1011)
        await send(session.socket, type="failed", request=request if isinstance(request, str) else "")

    async def run(self, socket, source):
        nonce = secrets.token_hex(32)
        await send(socket, type="challenge", nonce=nonce)
        async with asyncio.timeout(5):
            key = authenticate(nonce, decode(await socket.recv()))
        device = self.registry.login(key, source)
        if not device:
            raise ValueError
        session = Session(socket, device, source)
        previous = self.online.get(device.number)
        if previous:
            self.forget(previous)
        self.online[device.number] = session
        try:
            if previous:
                await previous.socket.close(1008)
            if not self.current(session):
                return
            await send(socket, type="ready", number=device.number, token=self.registry.token(device),
                       pair_receipt=True)
            messages = Limit(10, 40, 40)
            async for raw in socket:
                if not messages.allow(source):
                    raise ValueError
                await self.dispatch(session, decode(raw))
        finally:
            self.forget(session)


class LimitedReader:
    """Bound bytes and messages per 10 seconds without buffering a second queue."""

    def __init__(self, socket, frame_limit, byte_limit, transform=None):
        self.transform = transform
        self.socket, self.frame_limit, self.byte_limit = socket, frame_limit, byte_limit
        self.reset = 0

    async def recv(self):
        data = await self.socket.recv()
        now = time.monotonic()
        if now >= self.reset:
            self.reset, self.messages, self.bytes = now + 10, 0, 0
        size = len(data.encode() if isinstance(data, str) else data)
        self.messages += 1
        self.bytes += size
        if size > self.frame_limit or self.messages > 200 or self.bytes > self.byte_limit:
            raise ValueError
        return self.transform(data) if self.transform else data


async def bind_presence(client, peer):
    """Only forward a login signed by the owner of this device path."""
    async with asyncio.timeout(5):
        challenge = await peer.recv()
        hello = decode(challenge)
        if hello.get("type") != "challenge" or not is_hex(hello.get("nonce")):
            raise ValueError
        await client.send(challenge)
        raw = await client.recv()
        login = decode(raw, 16 * 1024)
        if (login.get("type") != "login" or login.get("id") != client.device.key
                or not is_hex(login.get("signature"), 128)):
            raise ValueError
        public = Ed25519PublicKey.from_public_bytes(bytes.fromhex(client.device.key))
        signed = f"IrisDesk/presence/v1/{hello['nonce']}".encode("ascii")
        public.verify(bytes.fromhex(login["signature"]), signed)
        await peer.send(raw)


class Gateway:
    def __init__(self, registry, signal=SIGNAL, presence=PRESENCE, *, relays=None):
        self.relay = desk_tls.Relay(relays, Limit(60, 48, 240)) if relays else None
        self.registry, self.broker = registry, Broker(registry)
        self.signal, self.presence = signal, presence
        self.handshakes = Limit(60, 60, 400)
        self.proxy_limits = {"signal": Limit(60, 16, 90), "presence": Limit(60, 30, 180)}
        self.active = {}

    def full(self, client, source):
        limits = {"desk": DESK_LIMIT, "presence": PRESENCE_LIMIT, "signal": SIGNAL_LIMIT}
        per_ip = SIGNAL_PER_SOURCE if client.mode == "signal" else PER_SOURCE
        group = [ws for ws in self.active if ws.mode == client.mode]
        return (len(group) >= limits[client.mode]
                or sum(self.active[ws] == source for ws in group) >= per_ip
                or (client.device is not None
                    and sum(ws.device == client.device for ws in group) >= PER_DEVICE))

    def authorized(self, client, initial=False, existing=False):
        access = self.registry.access(client.device)
        if access is None:
            return False
        if client.mode == "presence" or access == 1:
            return True
        grant = self.broker.temporary(client.device, existing)
        if initial:
            client.grant = grant
        return grant is not None and client.grant is grant

    def check(self, client, request):
        source = desk_tls.rate_key(client.remote_address[0])
        client.device, client.mode = None, "desk"
        route = ROUTE.fullmatch(request.path)
        try:
            if route:
                client.device = self.registry.lookup(route[1])
                client.mode = "presence" if route[2] else "signal"
                if client.device and not self.authorized(client, initial=True):
                    client.device = None
        except sqlite3.Error:
            return client.respond(503, "Busy")
        # Anonymous requests never consume the authorized signaling budget.
        limit = self.proxy_limits[client.mode] if client.device else self.handshakes
        if not limit.allow(source):
            return client.respond(429, "Busy")
        if request.path != "/desk-v1" and not client.device:
            return client.respond(404, "Not found")
        if self.full(client, source):
            return client.respond(503, "Busy")

    async def proxy(self, client, source):
        presence = client.mode == "presence"
        path = "/iris/presence" if presence else "/"
        upstream = self.presence if presence else self.signal
        # Construct a fresh handshake. The public path, token, Origin, cookies
        # and every inbound proxy header stop here.
        headers = {"X-Iris-Client-IP": source} if presence else None
        limit = 16 * 1024 if presence else 64 * 1024
        reply = 16 * 1024 if presence else bridge.MAX_REPLY
        async with unix_connect(upstream, uri="ws://localhost" + path, proxy=None,
                                additional_headers=headers, max_size=reply, **bridge.OPTIONS) as peer:
            outbound = inbound = None
            if presence:
                await bind_presence(client, peer)
            elif self.relay:
                public = self.relay.bindings.get(ipaddress.ip_address(client.local_address[0]))
                if public:
                    policy = desk_tls.SignalPolicy(public)
                    outbound, inbound = policy.request, policy.reply
            async with asyncio.TaskGroup() as tasks:
                to_peer = LimitedReader(client, limit, 1024 * 1024, outbound)
                to_client = LimitedReader(peer, reply, 8 * 1024 * 1024, inbound)
                tasks.create_task(bridge.forward(to_peer, peer))
                tasks.create_task(bridge.forward(to_client, client))

    async def handle(self, client):
        source, device = desk_tls.rate_key(client.remote_address[0]), client.device
        # Multiple upgrades may have passed check before any handler started.
        if self.full(client, source):
            await client.close(1013)
            return
        self.active[client] = source
        try:
            if device is None:
                await self.broker.run(client, source)
            elif self.authorized(client):
                await self.proxy(client, client.remote_address[0])
            else:
                await client.close(1008)
        except ConnectionClosed:
            pass
        except (ValueError, RecursionError, InvalidSignature, TimeoutError):
            await client.close(1008)
        except Exception:
            # Never log transport exceptions, request paths or message bodies.
            await client.close(1011)
        finally:
            del self.active[client]

    async def monitor(self):
        blocked = False
        while True:
            await asyncio.sleep(RECHECK)
            self.broker.expire(time.monotonic())
            try:
                targets = [ws for ws in self.active if ws.device
                           and not self.authorized(ws, existing=True)]
                for session in list(self.broker.online.values()):
                    if not self.registry.valid(session.device):
                        self.broker.forget(session)
                        targets.append(session.socket)
                blocked = False
            except sqlite3.Error as exc:
                # A short admin lock must not kill the listener. Deny new
                # upgrades immediately, close existing sockets on sustained loss.
                code = getattr(exc, "sqlite_errorcode", 0) & 0xff
                if not blocked and code in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                    blocked = True
                    continue
                targets = list(self.active)
            if targets:
                await asyncio.gather(*(ws.close(1008) for ws in targets))

    @asynccontextmanager
    async def listen(self, host, port, tls):
        if self.relay:
            tls.set_alpn_protocols(["http/1.1", "stun.turn"])
        async with serve(self.handle, host, port, ssl=tls, ssl_handshake_timeout=5,
                         create_connection=self.relay.connection if self.relay else None,
                         process_request=self.check, server_header=None, backlog=32,
                         max_size=64 * 1024, **bridge.OPTIONS) as server:
            async with asyncio.TaskGroup() as tasks:
                monitor = tasks.create_task(self.monitor())
                try:
                    yield server
                finally:
                    monitor.cancel()
                    if self.relay:
                        await self.relay.close()


async def run(args):
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_cert_chain(args.cert, args.key, password=b"")
    master = Path(args.master).read_text("ascii").strip()
    if not is_hex(master) or not 1 <= args.max_devices <= 4096:
        raise ValueError
    with closing(sqlite3.connect(args.db, timeout=0.25)) as db:
        registry = Registry(db, bytes.fromhex(master), args.max_devices, not args.no_register)
        listeners = [ipaddress.ip_address(args.bind)]
        if args.bind6:
            if listeners[0].version != 4:
                raise ValueError("expected an IPv4 first listener")
            listeners.append(ipaddress.IPv6Address(args.bind6))
        relays = desk_tls.public_relays(args.turn_tls_public, listeners, args.port)
        gateway = Gateway(registry, args.signal, args.presence, relays=relays)
        # PrivatePIDs runs the gateway as PID 1 in its namespace. Install an
        # explicit SIGTERM handler so service upgrades and renewal drain cleanly.
        stopped = asyncio.Event()
        loop = asyncio.get_running_loop()
        loop.add_signal_handler(signal.SIGTERM, stopped.set)
        try:
            async with gateway.listen([str(ip) for ip in listeners], args.port, tls):
                await stopped.wait()
        finally:
            loop.remove_signal_handler(signal.SIGTERM)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", default=os.getenv("IRIS_DESK_DB", "/var/lib/iris-desk/devices.db"))
    parser.add_argument("--bind", default=os.getenv("IRIS_DESK_BIND", "0.0.0.0"))
    parser.add_argument("--bind6", default=os.getenv("IRIS_DESK_BIND6"),
                        help="second explicit IPv6 address sharing the same device registry")
    parser.add_argument("--turn-tls-public", default=os.getenv("IRIS_DESK_TURN_TLS_PUBLIC"),
                        help="enable ALPN on port 443 for these public relay IPs, comma separated")
    parser.add_argument("--port", type=int, default=os.getenv("IRIS_DESK_PORT", "8443"))
    parser.add_argument("--cert", default=os.getenv("IRIS_DESK_CERT"))
    parser.add_argument("--key", default=os.getenv("IRIS_DESK_KEY"))
    parser.add_argument("--master", default=os.getenv("IRIS_DESK_MASTER"), help="private master file")
    parser.add_argument("--signal", default=os.getenv("IRIS_DESK_SIGNAL", SIGNAL))
    parser.add_argument("--presence", default=os.getenv("IRIS_DESK_PRESENCE", PRESENCE))
    parser.add_argument("--max-devices", type=int, default=os.getenv("IRIS_DESK_MAX_DEVICES", "32"))
    parser.add_argument("--no-register", action="store_true",
                        default=os.getenv("IRIS_DESK_NO_REGISTER", "0") != "0")
    admin = parser.add_mutually_exclusive_group()
    for name in ("ban", "unban", "rotate"):
        admin.add_argument("--" + name, metavar="NUMBER")
    args = parser.parse_args()
    for action in ("ban", "unban", "rotate"):
        number = getattr(args, action)
        if number is not None:
            uri = Path(args.db).resolve().as_uri() + "?mode=rw"
            with closing(sqlite3.connect(uri, uri=True)) as db:
                administer(db, number, action, args.max_devices)
            return
    if not (args.cert and args.key and args.master):
        parser.error("serving requires --cert, --key and --master")
    asyncio.run(run(args))


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    os.umask(0o077)
    try:
        main()
    except Exception as exc:
        sys.exit("Desk gateway failed: " + type(exc).__name__)
