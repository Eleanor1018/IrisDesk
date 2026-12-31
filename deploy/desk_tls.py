"""Optional TURN/TLS on a dedicated device gateway. No implicit public listener."""
import asyncio
from collections import Counter
from contextlib import suppress
import ipaddress
import json
import re
import time

from websockets.asyncio.server import ServerConnection

if __package__:
    from .ice6_bridge import MAX_REPLY, unique_object
else:
    from ice6_bridge import MAX_REPLY, unique_object


def public_relays(value, listeners, port):
    """Map explicit public literals to the *local* same-family coturn listener."""
    if not value:
        return {}
    bindings = {}
    for host in value.split(","):
        public = ipaddress.ip_address(host)
        local = next((ip for ip in listeners if ip.version == public.version), None)
        if (port != 443 or local is None or local.is_unspecified or local.is_multicast
                or local in bindings or not public.is_global or public.is_multicast
                or "%" in host or str(public) != host or "%" in str(local)):
            raise ValueError("expected one public relay per explicit listener on port 443")
        bindings[local] = f"[{public}]" if public.version == 6 else str(public)
    return bindings


def rate_key(source):
    address = ipaddress.ip_address(source)
    if address.version == 4:
        return str(address)
    if address.ipv4_mapped:
        return str(address.ipv4_mapped)
    return str(ipaddress.IPv6Network((address, 64), strict=False))


class SignalPolicy:
    """A capability belongs to a single authenticated signaling connection."""

    def __init__(self, public):
        self.public = public
        self.requested = self.ready = False

    def request(self, raw):
        try:
            if not isinstance(raw, str):
                return raw
            event = json.loads(raw, object_pairs_hook=unique_object)
            if isinstance(event, dict) and event.get("type") == "login":
                self.ready = False
                self.requested = (type(event.get("ice_config_version")) is int
                                  and event["ice_config_version"] == 1
                                  and event.get("turn_tls") is True
                                  and event.get("turn_tls_alpn") is True)
        except (ValueError, RecursionError):
            self.ready = self.requested = False
        return raw

    def reply(self, raw):
        if not self.requested or not isinstance(raw, str):
            return raw
        try:
            event = json.loads(raw, object_pairs_hook=unique_object)
            if not isinstance(event, dict):
                return raw
            kind = event.get("type")
            if kind == "login":
                self.ready = event.get("status") == "success"
                return raw
            if not self.ready:
                return raw
            if kind == "user_join_transmission":
                if event.get("status") != "success":
                    return raw
            elif kind != "offer" or not isinstance(event.get("sdp"), str) or not event["sdp"]:
                return raw
            # Only extend a credential group already valid for the same
            # listener. Never synthesize credentials or change the old URLs.
            ice = event["ice"]
            grant, expiry = ice["id"], ice["expires_at"]
            stun, turn = ice["servers"]
            urls, password = turn["urls"], turn["credential"]
            now = time.time()
            if (type(ice["version"]) is not int or ice["version"] != 1
                    or not re.fullmatch("[a-f0-9]{32}", grant)
                    or type(expiry) is not int or not now + 5 < expiry <= now + 86400
                    or type(turn["expires_at"]) is not int or turn["expires_at"] != expiry
                    or not re.fullmatch(fr"{expiry}:[^\x00\s]{{1,440}}:{grant}", turn["username"])
                    or not isinstance(password, str) or not 0 < len(password) <= 512 or "\0" in password
                    or not isinstance(stun["urls"], list) or f"stun:{self.public}:3478" not in stun["urls"]
                    or not isinstance(urls, list) or len(urls) not in (2, 4)
                    or f"turn:{self.public}:3478?transport=tcp" not in urls
                    or any(not url.startswith("turn:") for url in urls)):
                return raw
            urls.append(f"turns:{self.public}:443?transport=tcp")
            updated = json.dumps(event, allow_nan=False, separators=(",", ":"))
            return updated if len(updated) <= MAX_REPLY else raw
        except (ValueError, TypeError, KeyError, AttributeError, RecursionError):
            return raw


async def allocated(reader, writer):
    # No unrestricted tunnel until the local coturn confirms allocation.
    # Bound both the unauthenticated challenge and an eventual stale nonce.
    async with asyncio.timeout(10):
        for _ in range(4):
            header = await reader.readexactly(20)
            length = int.from_bytes(header[2:4], "big")
            if (header[:2] not in (b"\x01\x03", b"\x01\x13")
                    or header[4:8] != b"\x21\x12\xa4\x42" or length % 4 or length > 4096):
                return
            writer.write(header + await reader.readexactly(length))
            await writer.drain()
            if header[:2] == b"\x01\x03":
                break
        else:
            return
    await copy(reader, writer)


async def copy(reader, writer):
    while data := await reader.read(64 * 1024):
        writer.write(data)
        await writer.drain()


class Relay:
    """Select a fixed local TURN/TCP backend after ALPN, without parsing HTTP."""

    def __init__(self, bindings, limit):
        self.bindings, self.limit = bindings, limit
        self.running, self.active = set(), Counter()
        self.closing = False

    def connection(self, *args, **kwargs):
        return Connection(*args, relay=self, **kwargs)

    async def pipe(self, reader, writer, local):
        upstream = None
        transfers = []
        try:
            async with asyncio.timeout(5):
                header = await reader.readexactly(20)
                length = int.from_bytes(header[2:4], "big")
                if (header[:2] != b"\0\x03" or header[4:8] != b"\x21\x12\xa4\x42"
                        or length % 4 or not 4 <= length <= 4096):
                    return
                request = header + await reader.readexactly(length)
                remote, upstream = await asyncio.open_connection(str(local), 3478)
                upstream.write(request)
                await upstream.drain()
            # coturn owns allocation authentication, refresh and idle expiry.
            transfers = [asyncio.create_task(copy(reader, upstream)),
                         asyncio.create_task(allocated(remote, writer))]
            await asyncio.wait(transfers, return_when=asyncio.FIRST_COMPLETED)
        except (OSError, EOFError):
            pass
        finally:
            for task in transfers:
                task.cancel()
            for stream in (writer, upstream):
                if stream:
                    stream.close()
            await asyncio.gather(*transfers, return_exceptions=True)
            with suppress(OSError, TimeoutError):
                async with asyncio.timeout(2):
                    await writer.wait_closed()

    async def close(self):
        self.closing = True
        tasks = list(self.running)
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)


class Connection(ServerConnection):
    def __init__(self, *args, relay, **kwargs):
        super().__init__(*args, **kwargs)
        self.relay = relay

    @staticmethod
    def reject(transport):
        # No WebSocket was initialized. Detach before aborting so asyncio
        # cannot dispatch connection_lost into an uninitialized receiver.
        transport.set_protocol(asyncio.Protocol())
        transport.abort()

    def connection_made(self, transport):
        relay = self.relay
        if relay.closing:
            return self.reject(transport)
        ssl = transport.get_extra_info("ssl_object")
        if ssl is None or ssl.selected_alpn_protocol() != "stun.turn":
            return super().connection_made(transport)
        local = ipaddress.ip_address(transport.get_extra_info("sockname")[0])
        key = rate_key(transport.get_extra_info("peername")[0])
        if (local not in relay.bindings or len(relay.running) >= 48
                or relay.active[key] >= 12 or not relay.limit.allow(key)):
            return self.reject(transport)
        # Hand off before asyncio delivers application bytes. Keep
        # WebSocket and TURN backpressure and lifetimes independent.
        reader = asyncio.StreamReader()
        protocol = asyncio.StreamReaderProtocol(reader)
        transport.set_protocol(protocol)
        protocol.connection_made(transport)
        writer = asyncio.StreamWriter(transport, protocol, reader, asyncio.get_running_loop())
        task = asyncio.create_task(relay.pipe(reader, writer, local))
        relay.running.add(task)
        relay.active[key] += 1

        def done(finished):
            writer.close()
            relay.running.discard(finished)
            relay.active[key] -= 1
            if not relay.active[key]:
                del relay.active[key]

        task.add_done_callback(done)
