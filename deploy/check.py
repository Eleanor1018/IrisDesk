#!/usr/bin/env python3
"""Exercise the local deployment through verified WSS without logging any URL."""
import json
import logging
from pathlib import Path
import secrets
import socket
import ssl
import struct
import sys
from urllib.parse import urlsplit


def require(condition):
    if not condition:
        raise RuntimeError("unexpected protocol response")


def read(ws):
    return json.loads(ws.recv(timeout=4))


def login(ws, private, peer, expected):
    hello = read(ws)
    require(hello["type"] == "challenge")
    signature = private.sign(("IrisDesk/presence/v1/" + hello["nonce"]).encode("ascii"))
    ws.send(json.dumps({"type": "login", "id": private.public_key().public_bytes_raw().hex(),
                        "signature": signature.hex(), "peers": [peer]}))
    require(read(ws) == {"type": "ready", "online": expected})


def check_wss(public, local):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from websockets.exceptions import InvalidStatus
    from websockets.sync.client import connect

    uri = urlsplit(public)
    require(uri.scheme == "wss" and uri.path.startswith("/iris-"))

    def open_path(path):
        # NAT hairpin is not required. Certificate verification uses the public IP.
        sock = socket.create_connection((local, uri.port or 443), timeout=5)
        try:
            return connect(f"wss://{uri.netloc}{path}", sock=sock, proxy=None,
                           ssl=ssl.create_default_context(), server_hostname=uri.hostname,
                           open_timeout=5, close_timeout=1, compression=None)
        except BaseException:
            sock.close()
            raise

    for path in ["/", "/admin/overview", "/iris/presence", "/iris-" + secrets.token_hex(32)]:
        try:
            with open_path(path):
                raise RuntimeError("unexpected public endpoint")
        except InvalidStatus as exc:
            require(exc.response.status_code == 404)
    print("Public routes denied; TLS verified")

    with open_path(uri.path) as signal:
        signal.send(json.dumps({"type": "login", "user_id": "cli", "ice_config_version": 1,
                                "join_delivery_version": 1, "heartbeat_version": 1,
                                "heartbeat_profile": "desktop", "session_resume_version": 1}))
        reply = read(signal)
        require(reply["type"] == "login" and reply["status"] == "success")
    print("Temporary CrossDesk login passed")

    path = uri.path + "/iris/presence"
    alice, bob = Ed25519PrivateKey.generate(), Ed25519PrivateKey.generate()
    a = alice.public_key().public_bytes_raw().hex()
    b = bob.public_key().public_bytes_raw().hex()
    with open_path(path) as first:
        login(first, alice, b, [])
        with open_path(path) as second:
            login(second, bob, a, [a])
            require(read(first) == {"type": "online", "online": [b]})
            value = secrets.token_urlsafe(32)
            first.send(json.dumps({"type": "send", "to": b, "body": value}))
            require(read(second) == {"type": "message", "from": a, "body": value})
        require(read(first) == {"type": "online", "online": []})
    print("Presence, mutual routing and disconnect passed")


def check_turn(local, port=3478):
    family = socket.AF_INET6 if ":" in local else socket.AF_INET
    for kind in (socket.SOCK_DGRAM, socket.SOCK_STREAM):
        with socket.socket(family, kind) as sock:
            sock.settimeout(4)
            sock.connect((local, port))
            # RFC 8489 Binding and RFC 8656 Allocate requesting a UDP relay.
            for method, payload in [(1, b""), (3, struct.pack("!HHI", 25, 4, 17 << 24))]:
                nonce = secrets.token_bytes(12)
                sock.sendall(struct.pack("!HHI12s", method, len(payload), 0x2112A442, nonce) + payload)
                data = sock.recv(2048)
                if kind == socket.SOCK_STREAM:
                    while len(data) < 20 or len(data) < 20 + int.from_bytes(data[2:4]):
                        more = sock.recv(2048)
                        require(more)
                        data += more
                require(data[8:20] == nonce)
                if method == 1:
                    require(data[:2] == b"\x01\x01")
                else:
                    require(data[:2] == b"\x01\x13")
                    offset = 20
                    while offset + 4 <= len(data):
                        tag, length = struct.unpack_from("!HH", data, offset)
                        offset += 4
                        if tag == 9:
                            require(data[offset + 2:offset + 4] == b"\x04\x01")
                            break
                        offset += (length + 3) & ~3
                    else:
                        raise RuntimeError("missing challenge")
        print(family.name, kind.name, "STUN passed; unauthenticated TURN denied")


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    try:
        config = Path("/etc/irisdesk")
        addresses = [line.split("=", 1)[1] for line in
                     (config / "turnserver.conf").read_text().splitlines()
                     if line.startswith("listening-ip=")]
        require(bool(addresses))
        for address in addresses:
            endpoint = "endpoint-v6" if ":" in address else "endpoint"
            check_wss((config / endpoint).read_text().strip(), address)
            check_turn(address)
    except Exception as error:
        # Never expose the WebSocket URL or login payload, even on failure.
        print("IrisDesk service check failed:", type(error).__name__, file=sys.stderr)
        sys.exit(1)
