#!/usr/bin/env python3
"""Check the parallel IPv6 services on the server, without restarting services.

Install beside the current check.py and check-turn.py in a root-owned directory.
Run with the IrisDesk Python environment and -BI. No endpoint or secret arguments.
--ice registers a disposable host and CLI viewer per session. Host records expire
under the existing offline-device policy. Never use a real device or invite.
"""
import argparse
import asyncio
import base64
from contextlib import contextmanager
import hmac
import ipaddress
import json
import logging
from pathlib import Path
import re
import runpy
import secrets
import socket
import ssl
import sys
import time
from urllib.parse import urlsplit


# -I excludes the script directory from sys.path. Only load our adjacent probes.
HERE = Path(__file__).resolve().parent
probe = runpy.run_path(str(HERE / "check.py"))
require = probe["require"]


def setting(path, key):
    values = [line.split("=", 1)[1] for line in path.read_text().splitlines()
              if line.startswith(key + "=")]
    require(len(values) == 1 and values[0])
    return values[0]


def local_address(value, version):
    """Fail before sending credentials to an address not assigned to this host."""
    address = ipaddress.ip_address(value)
    require(address.version == version and not address.is_unspecified
            and not address.is_multicast and not address.is_loopback)
    if version == 6:
        require(address.is_global and not address.scope_id
                and address in ipaddress.IPv6Network("2000::/3"))
    family = socket.AF_INET6 if version == 6 else socket.AF_INET
    with socket.socket(family, socket.SOCK_DGRAM) as sock:
        sock.bind((str(address), 0))
    return str(address)


def endpoint(path, version):
    uri = urlsplit(path.read_text().strip())
    require(uri.scheme == "wss" and uri.port in (None, 443) and not uri.query
            and not uri.fragment and uri.username is None
            and re.fullmatch("/iris-[0-9a-f]{64}", uri.path))
    require(ipaddress.ip_address(uri.hostname).version == version)
    return uri


@contextmanager
def open_wss(uri, local, suffix=""):
    from websockets.sync.client import connect

    # Reach the private IPv4 NIC without requiring a public NAT hairpin.
    # Each TLS certificate is still verified against its own public IP.
    with socket.create_connection((local, uri.port or 443), timeout=5) as sock:
        with connect(uri.geturl() + suffix, sock=sock, proxy=None,
                     ssl=ssl.create_default_context(), server_hostname=uri.hostname,
                     open_timeout=5, close_timeout=1, compression=None) as ws:
            yield ws


def cross_family(first, second, alice, bob):
    a = alice.public_key().public_bytes_raw().hex()
    b = bob.public_key().public_bytes_raw().hex()
    read, login = probe["read"], probe["login"]
    with open_wss(*first, "/iris/presence") as ipv4:
        login(ipv4, alice, b, [])
        with open_wss(*second, "/iris/presence") as ipv6:
            login(ipv6, bob, a, [a])
            require(read(ipv4) == {"type": "online", "online": [b]})
            for sender, receiver, source, target in [(ipv4, ipv6, a, b), (ipv6, ipv4, b, a)]:
                value = secrets.token_urlsafe(32)
                sender.send(json.dumps({"type": "send", "to": target, "body": value}))
                require(read(receiver) == {"type": "message", "from": source, "body": value})
        require(read(ipv4) == {"type": "online", "online": []})


def gateways(root):
    ipv4 = endpoint(root / "endpoint", 4)
    ipv6 = endpoint(root / "endpoint-v6", 6)
    require(ipv4.path == ipv6.path)
    local4 = local_address(setting(root / "turnserver.conf", "listening-ip"), 4)
    local6 = local_address(ipv6.hostname, 6)
    return (ipv4, local4), (ipv6, local6)


def check_wss(root):
    (ipv4, local4), (ipv6, local6) = gateways(root)
    for uri, local in [(ipv4, local4), (ipv6, local6)]:
        probe["check_wss"](uri.geturl(), local)
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    cross_family((ipv4, local4), (ipv6, local6),
                 Ed25519PrivateKey.generate(), Ed25519PrivateKey.generate())
    print("IPv4 and IPv6 share one directory; bidirectional messages and disconnect passed")
    return local6


async def check_turn(root, expected_address=None, *, grants=None):
    config = root / "turnserver6.conf"
    address = local_address(setting(config, "listening-ip"), 6)
    require(expected_address is None or address == expected_address)
    require(ipaddress.ip_address(setting(config, "relay-ip")) == ipaddress.ip_address(address))
    port = int(setting(config, "listening-port"))
    limits = {key: setting(config, key) for key in ("min-port", "max-port")}
    require(port == 3478 and 0 < int(limits["min-port"]) <= int(limits["max-port"]) <= 65535)
    # Use the signaller's key to detect divergence from coturn's configuration.
    secret = setting(root / "crossdesk.env", "COTURN_AUTH_SECRET") if grants is None else None
    relay = runpy.run_path(str(HERE / "check-turn.py"))["check_relay"]
    probe["check_turn"](address, port)
    options = {} if grants is None else {"grants": grants}
    await asyncio.wait_for(relay((address, port), address, secret, limits, **options), timeout=30)
    print("IPv6 UDP/TCP relay passed; unrelated local port denied")


def receive(ws, kind, **fields):
    reply = probe["read"](ws)
    require(reply["type"] == kind and all(reply.get(k) == v for k, v in fields.items()))
    return reply


def register_host(ws):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

    # Mirror crates/wan/src/login.rs. A blank ID requests a new registration.
    key = Ed25519PrivateKey.generate()
    public = key.public_key().public_bytes_raw().hex()
    proof = {"version": 1, "public_key": public}
    request = {"type": "login", "ice_config_version": 1, "user_id": "", "device_key": proof}
    ws.send(json.dumps(request))
    nonce = receive(ws, "login_challenge", user_id="", device_key_version=1,
                    password_required=False)["nonce"]
    require(re.fullmatch("[0-9a-f]{64}", nonce))
    data = json.dumps(["crossdesk.device-login.v1", "", public, nonce], separators=(",", ":"))
    proof.update(nonce=nonce, signature=key.sign(data.encode("ascii")).hex())
    ws.send(json.dumps(request))
    reply = receive(ws, "login", status="success", device_key_version=1, ice_config_version=1)
    host = reply["user_id"].partition("@")[0]
    require(re.fullmatch("[0-9]{9}", host))
    return host


def negotiate(host, viewer):
    """CrossDesk 1.1.54 issues full ICE on join and offer, never on v1 login."""
    a = register_host(host)
    viewer.send(json.dumps({"type": "login", "user_id": "cli", "ice_config_version": 1}))
    login = receive(viewer, "login", status="success", ice_config_version=1)
    b = login["user_id"].partition("@")[0]
    require(b.startswith("cli-"))
    token = secrets.token_hex(16)
    host.send(json.dumps({"type": "device_invite", "action": "issue", "mode": "once",
                          "request_id": token}))
    invite = receive(host, "device_invite", action="issue", request_id=token, user_id=a,
                     status="success", mode="once", remaining_uses=1)
    require(re.fullmatch("[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}", invite["code"]))
    viewer.send(json.dumps({"type": "join_transmission", "user_id": b,
                            "transmission_id": a + "@invite:" + invite["code"]}))
    receive(host, "device_invite", action="used", invite_id=invite["invite_id"], user_id=a)
    joined = receive(host, "user_join_transmission", status="success", transmission_id=a, user_id=b)
    # Only relay a session description between the two disposable sockets.
    # There are no candidates, real devices, or media streams in this session.
    sdp = "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n"
    host.send(json.dumps({"type": "offer", "transmission_id": a, "user_id": a,
                          "remote_user_id": b, "sdp": sdp}))
    offered = receive(viewer, "offer", transmission_id=a, remote_user_id=a, sdp=sdp)
    return (a, joined["ice"]), (b, offered["ice"])


def verify_ice(recipient, ice, secret, addresses):
    require(type(ice["version"]) is int and ice["version"] == 1)
    require(re.fullmatch("[0-9a-f]{32}", ice["id"]))
    expires = ice["expires_at"]
    # MiniRTC rejects grants with fewer than five seconds of useful life.
    require(type(expires) is int and 5 < expires - time.time() <= 3600)
    username = f'{expires}:{recipient}:{ice["id"]}'
    credential = base64.b64encode(hmac.digest(secret.encode(), username.encode(), "sha1")).decode()
    urls = set()
    issued = None
    for server in ice["servers"]:
        require(isinstance(server["urls"], list) and server["urls"])
        if any(url.startswith("turn:") for url in server["urls"]):
            require(server["username"] == username and type(server["expires_at"]) is int
                    and server["expires_at"] == expires
                    and secrets.compare_digest(server["credential"], credential))
            issued = server["username"], server["credential"]
        urls.update(server["urls"])
    for address in addresses:
        host = f"[{address}]" if ":" in address else address
        require(f"stun:{host}:3478" in urls)
        for mode in ("udp", "tcp"):
            require(f"turn:{host}:3478?transport={mode}" in urls)
    require(issued is not None)
    return issued


def check_ice(root, source):
    entries = dict(zip(("v4", "v6"), gateways(root)))
    addresses = [uri.hostname for uri, _ in entries.values()]
    secret = setting(root / "crossdesk.env", "COTURN_AUTH_SECRET")
    pairs = [("v4", "v6"), ("v6", "v4")] if source == "mixed" else [(source, source)]
    for host, viewer in pairs:
        with open_wss(*entries[host]) as first, open_wss(*entries[viewer]) as second:
            replies = negotiate(first, second)
        grants = []
        for family, (recipient, ice) in zip((host, viewer), replies, strict=True):
            # A staged rollout can leave the original IPv4 process unchanged.
            required = addresses[:1] if source == "mixed" and family == "v4" else addresses
            grants.append(verify_ice(recipient, ice, secret, required))
        if source == "v6":
            asyncio.run(check_turn(root, addresses[1], grants=grants))
            print("IPv6 relay packets delivered using the host and viewer session grants")
        print(f"ICE host={host} viewer={viewer}: join and offer TURN credentials verified")


def main(argv=None, root=Path("/etc/irisdesk")):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--wss", action="store_true", help="only signaling and directory")
    mode.add_argument("--turn", action="store_true", help="only IPv6 STUN and TURN")
    mode.add_argument("--ice", action="store_true", help="check session ICE delivery separately")
    parser.add_argument("--ice-source", choices=("v4", "v6", "mixed"),
                        help="signaling ingress (default v6). Mixed allows v4-only ICE on v4")
    args = parser.parse_args(argv)
    if args.ice_source and not args.ice:
        parser.error("--ice-source requires --ice")
    stage = "ICE" if args.ice else "WSS"
    try:
        if args.ice:
            check_ice(root, args.ice_source or "v6")
            return 0
        address = None if args.turn else check_wss(root)
        if not args.wss:
            stage = "IPv6 TURN"
            asyncio.run(check_turn(root, address))
    except Exception as error:
        # The URL, signatures and relay credentials may be present in exceptions.
        print(stage, "check failed:", type(error).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    logging.disable(logging.CRITICAL)
    sys.exit(main())
