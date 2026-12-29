#!/usr/bin/env python3
"""Use disposable TURN credentials only against two fresh local allocations."""
import asyncio
import base64
import hmac
import ipaddress
import logging
from pathlib import Path
import secrets
import sys
import time

from aioice import stun, turn


class Inbox(asyncio.DatagramProtocol):
    def __init__(self):
        self.queue = asyncio.Queue()

    def datagram_received(self, data, addr):
        self.queue.put_nowait(data)


def credentials(secret):
    user = f"{int(time.time()) + 60}:{secrets.token_hex(8)}"
    digest = hmac.digest(secret.encode(), user.encode(), "sha1")
    return user, base64.b64encode(digest).decode()


async def test(config=Path("/etc/irisdesk")):
    lines = (config / "turnserver.conf").read_text().splitlines()
    values = dict(line.split("=", 1) for line in lines if "=" in line)
    secret = next(line.split("=", 1)[1] for line in (config / "crossdesk.env").read_text().splitlines()
                  if line.startswith("COTURN_AUTH_SECRET="))
    addresses = [line.split("=", 1)[1] for line in lines if line.startswith("listening-ip=")]
    if not addresses:
        raise RuntimeError("missing TURN listener")
    for address in addresses:
        server = (address, int(values["listening-port"]))
        public = address if ":" in address else values["external-ip"].split("/")[0]
        await check_relay(server, public, secret, values)
        print(f"IPv{ipaddress.ip_address(public).version} UDP/TCP relay passed; unrelated local port denied")


async def check_relay(server, public, secret, values, *, grants=None):
    loop = asyncio.get_running_loop()
    clients = []
    try:
        for index, mode in enumerate(("udp", "tcp")):
            # An end-to-end ICE check must use the actual host/viewer grants.
            user, password = credentials(secret) if grants is None else grants[index]
            if mode == "udp":
                _, client = await loop.create_datagram_endpoint(
                    lambda: turn.TurnClientUdpProtocol(server, user, password, 60, 30),
                    remote_addr=server)
            else:
                _, client = await loop.create_connection(
                    lambda: turn.TurnClientTcpProtocol(server, user, password, 60, 30),
                    *server)
            clients.append(client)
            client.receiver = Inbox()
            host, port = await client.connect()
            if (ipaddress.ip_address(host) != ipaddress.ip_address(public)
                    or not int(values["min-port"]) <= port <= int(values["max-port"])):
                raise RuntimeError("unexpected allocation")
        a, b = clients
        # Ask permission only. Never send test payloads to non-allocated ports.
        try:
            await a.channel_bind(0x4900, (public, server[1]))
        except stun.TransactionFailed as error:
            if error.response.attributes["ERROR-CODE"][0] != 403:
                raise
        else:
            raise RuntimeError("unallocated port accepted")
        payload = secrets.token_bytes(24)
        # Initial send establishes a permission. Once both directions are
        # bound, send again so a lost initial datagram cannot skew the test.
        await a.send_data(payload, b.relayed_address)
        await b.send_data(payload, a.relayed_address)
        await a.send_data(payload, b.relayed_address)
        for client in clients:
            if await asyncio.wait_for(client.receiver.queue.get(), 3) != payload:
                raise RuntimeError("unexpected packet")
    finally:
        await asyncio.gather(*(c.delete() for c in clients if c.relayed_address),
                             return_exceptions=True)


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    try:
        asyncio.run(asyncio.wait_for(test(), timeout=30))
    except Exception as error:
        print("TURN check failed:", type(error).__name__, file=sys.stderr)
        sys.exit(1)
