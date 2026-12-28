#!/usr/bin/env python3
"""Add this deployment's IPv6 relay only on the parallel IPv6 signaling path.

Remove this hop once CrossDesk advertises both families itself. Point the IPv6
edge at the original pinned WSS upstream, as on IPv4. Never proxy presence here.
"""
import asyncio
import ipaddress
import json
import logging
import os
from pathlib import Path
import re
import ssl
import time

from websockets.asyncio.client import unix_connect
from websockets.asyncio.server import unix_serve
from websockets.exceptions import ConnectionClosed

LISTEN = "/run/iris-ice6/signal.sock"
UPSTREAM = "/run/irisdesk/signal.sock"
HOST = "iris-signal.internal"
MAX_CONNECTIONS = 64
MAX_REPLY = 1024 * 1024
# A WebSocket boundary answers control frames locally. Probe both legs to
# avoid retaining dead clients or masking a failed upstream indefinitely.
OPTIONS = dict(compression=None, open_timeout=5, close_timeout=2, max_queue=2,
               ping_interval=15, ping_timeout=15)


def relay_urls(v4, v6):
    first = ipaddress.IPv4Address(v4)
    second = ipaddress.IPv6Address(v6)
    if (not first.is_global or first.is_multicast
            or first in ipaddress.IPv4Network("192.0.0.0/24")
            or first in ipaddress.IPv4Network("192.88.99.0/24")
            or not second.is_global or second.scope_id
            or second not in ipaddress.IPv6Network("2000::/3")
            or second in ipaddress.IPv6Network("2001::/23")
            or second in ipaddress.IPv6Network("2002::/16")):
        raise ValueError("expected public IPv4 and native global IPv6")
    return {f"{kind}:{first}:3478{suffix}": f"{kind}:[{second}]:3478{suffix}"
            for kind, suffix in (("stun", ""), ("turn", "?transport=udp"),
                                 ("turn", "?transport=tcp"))}


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("ambiguous JSON object")
    return obj


def extend_ice(raw, urls):
    """Recognize only the canonical, local CrossDesk v1.1.54 grant.

    The approved IPv6 listener shares this relay's REST secret. Retain the
    original URL order, credential group, identity, expiry, and IPv4 fallback.
    Custom, mixed, already dual-stack or STUN-only grants pass through intact.
    """
    if not isinstance(raw, str) or '"ice"' not in raw:
        return raw
    try:
        message = json.loads(raw, object_pairs_hook=unique_object)
        if not isinstance(message, dict):
            return raw
        if message.get("type") == "user_join_transmission":
            if message.get("status") != "success":
                return raw
        elif (message.get("type") != "offer" or not isinstance(message.get("sdp"), str)
              or not message["sdp"]):
            return raw

        ice = message["ice"]
        expiry, grant = ice["expires_at"], ice["id"]
        now = time.time()
        if (type(ice["version"]) is not int or ice["version"] != 1
                or type(expiry) is not int or not now + 5 < expiry <= now + 86400
                or not re.fullmatch("[0-9a-f]{32}", grant)):
            return raw
        stun, turn = ice["servers"]
        user, credential = turn["username"], turn["credential"]
        stun4, udp4, tcp4 = urls
        if (stun != {"urls": [stun4]} or turn["urls"] != [udp4, tcp4]
                or type(turn["expires_at"]) is not int or turn["expires_at"] != expiry
                or not isinstance(user, str) or not user.startswith(f"{expiry}:")
                or not user.endswith(":" + grant) or len(user) > 512 or "\0" in user
                or not isinstance(credential, str) or not 0 < len(credential) <= 512
                or "\0" in credential):
            return raw
        for group in (stun, turn):
            group["urls"] += [urls[item] for item in group["urls"]]
        updated = json.dumps(message, separators=(",", ":"), allow_nan=False)
        return updated if len(updated) <= MAX_REPLY else raw
    except (ValueError, TypeError, KeyError, RecursionError):
        return raw


async def forward(source, target, urls=None):
    try:
        while True:
            data = await source.recv()
            await target.send(extend_ice(data, urls) if urls else data)
    except ConnectionClosed as closed:
        # Reserved codes cannot appear on the wire. Do not echo free-form
        # reasons (which can include private data) across the trust boundary.
        code = closed.rcvd.code if closed.rcvd else 1011
        if target.close_code is None:
            await target.close(1000 if code == 1005 else code)


async def serve(urls, ca, listen=LISTEN, upstream=UPSTREAM):
    tls = ssl.create_default_context(cafile=ca)
    slots = asyncio.BoundedSemaphore(MAX_CONNECTIONS)

    def check(client, request):
        if request.path != "/":
            return client.respond(404, "Not found")
        if slots.locked():
            return client.respond(503, "Busy")

    async def bridge(client):
        if slots.locked():
            await client.close(1013)
            return
        async with slots:
            try:
                async with unix_connect(upstream, uri=f"wss://{HOST}/", server_hostname=HOST,
                                        ssl=tls, proxy=None, max_size=MAX_REPLY, **OPTIONS) as signal:
                    async with asyncio.TaskGroup() as tasks:
                        tasks.create_task(forward(client, signal))
                        tasks.create_task(forward(signal, client, urls))
            except Exception:
                # Neither handshake failures nor frame contents belong in logs.
                if client.close_code is None:
                    await client.close(1011)

    server = await unix_serve(bridge, listen, process_request=check, server_header=None,
                              max_size=64 * 1024, backlog=32, start_serving=False, **OPTIONS)
    os.chmod(listen, 0o600)
    return server


async def main():
    urls = relay_urls(os.environ["IRIS_PUBLIC_V4"], os.environ["IRIS_PUBLIC_V6"])
    ca = Path(os.environ["CREDENTIALS_DIRECTORY"]) / "signal-ca.pem"
    async with await serve(urls, ca) as server:
        await server.serve_forever()


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    os.umask(0o077)
    asyncio.run(main())
