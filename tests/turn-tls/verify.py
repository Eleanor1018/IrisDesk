"""Exercise the same loopback TLS port for real CrossDesk WSS and Pion TURN."""
import asyncio
import importlib.util
import json
import logging
import os
from pathlib import Path
import re
import secrets
import select
import socket
import ssl
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from functools import partial
from types import SimpleNamespace

from aioice.turn import TurnClientTcpProtocol
from websockets.sync.client import connect

HERE = Path(__file__).resolve().parent
IP = "127.0.0.1"
TURN = "stun.turn"


class CheckFailed(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise CheckFailed(message)


def tls(ca, *protocols):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_verify_locations(cafile=ca)
    if protocols:
        ctx.set_alpn_protocols(list(protocols))
    return ctx


def check_isolation(port, ca, unrelated):
    for protocol in ("http/1.1", TURN):
        for root, identity in ((ca, "127.0.0.2"), (unrelated, IP)):
            with socket.create_connection((IP, port), timeout=3) as raw:
                try:
                    with tls(root, protocol).wrap_socket(raw, server_hostname=identity):
                        raise CheckFailed("accepted mismatched certificate")
                except ssl.SSLCertVerificationError:
                    pass
    print("PASS both protocols reject wrong IP and untrusted CA")

    for offered in [(TURN, "http/1.1"), ("unsupported",)]:
        with socket.create_connection((IP, port), timeout=3) as raw:
            try:
                with tls(ca, *offered).wrap_socket(raw, server_hostname=IP):
                    raise CheckFailed("accepted ambiguous or unsupported ALPN")
            except ssl.SSLCertVerificationError:
                raise
            except ssl.SSLError:
                pass
    for protocol, request in ((TURN, b"GET / HTTP/1.1\r\n\r\n"),
                              ("http/1.1", b"\x00\x03\x00\x00")):
        with socket.create_connection((IP, port), timeout=3) as raw:
            with tls(ca, protocol).wrap_socket(raw, server_hostname=IP) as conn:
                require(conn.selected_alpn_protocol() == protocol, "wrong ALPN")
                conn.sendall(request)
                require(not conn.recv(1), "cross-protocol request accepted")
    print("PASS ambiguous ALPN, unknown ALPN and cross-protocol requests rejected")


def login(port, ca, *protocols):
    with connect(f"wss://{IP}:{port}/", ssl=tls(ca, *protocols), proxy=None,
                 open_timeout=4, close_timeout=1, compression=None) as ws:
        require(ws.socket.selected_alpn_protocol() == next(iter(protocols), None), "WSS ALPN")
        # The legacy login response includes TURN credentials immediately.
        ws.send(json.dumps({"type": "login", "user_id": "cli"}))
        response = json.loads(ws.recv(timeout=4))
        require(response.get("type") == "login" and response.get("status") == "success",
                "CrossDesk login failed")
        return response["turn"]


class Inbox(asyncio.DatagramProtocol):
    def __init__(self):
        self.queue = asyncio.Queue()

    def datagram_received(self, payload, sender):
        self.queue.put_nowait((payload, sender))


async def exchange(port, ca, logins):
    loop = asyncio.get_running_loop()
    server = (IP, port)
    peers = []
    try:
        for credentials in logins:
            protocol = partial(TurnClientTcpProtocol, server, credentials["username"],
                               credentials["password"], 60, 30)
            transport, peer = await loop.create_connection(
                protocol, *server, ssl=tls(ca, TURN), server_hostname=IP)
            peers.append(peer)
            require(transport.get_extra_info("ssl_object").selected_alpn_protocol() == TURN,
                    "TURN ALPN not negotiated")
            peer.receiver = Inbox()
            address, _ = await peer.connect()
            require(address == IP, "unexpected relay address")
        a, b = peers
        require(a.relayed_address != b.relayed_address, "same allocation")
        # The first datagram creates A's channel. B grants permission on reply.
        outbound, inbound = secrets.token_bytes(24), secrets.token_bytes(24)
        await a.send_data(outbound, b.relayed_address)
        await b.send_data(inbound, a.relayed_address)
        await a.send_data(outbound, b.relayed_address)
        for peer, value, sender in ((a, inbound, b), (b, outbound, a)):
            received = await asyncio.wait_for(peer.receiver.queue.get(), timeout=3)
            require(received == (value, sender.relayed_address), "unexpected datagram")
    finally:
        await asyncio.gather(*(p.delete() for p in peers if p.relayed_address),
                             return_exceptions=True)
        for peer in peers:
            peer.transport.close()


def main():
    os.umask(0o077)
    os.environ.pop("SSLKEYLOGFILE", None)
    logging.disable(logging.CRITICAL)
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("wss", HERE.parents[1] / "scripts/wss/run.py")
    wss = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wss)
    require(all(os.access(wss.ROOT / name, os.X_OK) for name in ("loopback-server", "loopback-turn")),
            "run python3 scripts/wss/build.py --turn first")
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="iris-mux-")))
        subprocess.run(["go", "build", "-buildvcs=false", "-o", tmp / "mux", HERE / "mux.go"],
                       cwd=tmp, env=dict(os.environ, GOWORK="off", CGO_ENABLED="0",
                                         GOTOOLCHAIN="local", GOPROXY="off"), check=True)
        unrelated = wss.certificates(tmp, False, True)
        ca = tmp / "fixture.crt"
        ice = stack.enter_context(wss.relay(SimpleNamespace(turn=True, check=False)))
        endpoint = json.loads(ice["CROSSDESK_ICE_SERVERS"])[0]["urls"][0]
        relay_port = re.fullmatch(r"turn:127\.0\.0\.1:(\d+)\?transport=tcp", endpoint)[1]
        log = stack.enter_context((tmp / "startup.log").open("w"))
        signal = subprocess.Popen([wss.ROOT / "loopback-server", "0", tmp],
                                  env=dict(ice, HOME=str(tmp), TMPDIR=str(tmp), PATH="/usr/bin:/bin"),
                                  cwd=tmp, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(wss.terminate, signal)
        signal_port = wss.wait_for_tls(signal, tmp, False)
        proxy = subprocess.Popen([tmp / "mux", str(signal_port), relay_port],
                                 env={}, cwd=tmp, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
        stack.callback(wss.terminate, proxy)
        require(select.select([proxy.stdout], [], [], 5)[0], "mux failed to start")
        port = int(proxy.stdout.readline())
        require(1024 <= port <= 65535, "invalid mux port")
        check_isolation(port, ca, unrelated)
        credentials = [login(port, ca), login(port, ca, "http/1.1")]
        print("PASS CrossDesk WSS login with and without HTTP/1.1 ALPN")
        asyncio.run(asyncio.wait_for(exchange(port, ca, credentials), timeout=12))
        print("PASS same-port TLS relay with two authenticated allocations in both directions")
        wss.terminate(proxy)
        require(proxy.stdout.read().splitlines() == [b"WSS", b"WSS", b"TURN", b"TURN"],
                "unexpected upstream connections")
        print("PASS only the four valid requests reached the upstream services")


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as exc:
        sys.exit(str(exc))
    except Exception as exc:
        # Never print credentials or signaling responses.
        sys.exit(f"TLS multiplexing test failed ({type(exc).__name__})")
