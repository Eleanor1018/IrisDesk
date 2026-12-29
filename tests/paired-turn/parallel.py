"""Exercise automatic routing with silent STUN/TURN or silent direct candidates.

Run with Python 3.11+, websockets 15+, and the prerequisites of verify.py:
    python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel
    python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel --dual-stack
    python3 -B tests/paired-turn/parallel.py --target-dir ./target/parallel --fallback
"""
import argparse
import asyncio
from contextlib import nullcontext
import json
import os
from pathlib import Path
import re
import secrets
import ssl
import struct
import sys
import tempfile

from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

sys.dont_write_bytecode = True
import verify

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts.wss import run as fixture


class Probe(asyncio.DatagramProtocol):
    """A silent loopback endpoint. Keep only request types, never send a reply."""

    def __init__(self, fallback, dual_stack):
        self.fallback = fallback
        self.expected = {"Binding", "Allocate/IPv4"}
        if dual_stack:
            self.expected.add("Allocate/IPv6")
        self.seen = set()
        self.ready = asyncio.Event()
        self.early = set()
        self.offers = 0

    def datagram_received(self, data, addr):
        if len(data) < 20:
            return
        method, size = struct.unpack_from("!HH", data)
        if size + 20 != len(data) or method not in (1, 3) or data[4:8] != bytes.fromhex("2112a442"):
            return
        family = "IPv6" if ":" in addr[0] else "IPv4"
        self.seen.add("Binding" if method == 1 else f"Allocate/{family}")
        if self.seen >= self.expected:
            self.ready.set()

    async def intercept(self, raw):
        message = json.loads(raw)
        if message["type"] == "offer":
            self.offers += 1
            if not self.fallback:
                # Until delivery of the Offer, the answerer cannot gather.
                # All requests here are from the offerer, before any Answer.
                try:
                    await asyncio.wait_for(self.ready.wait(), timeout=1.0)
                except TimeoutError:
                    pass
                self.early = self.seen.copy()
        elif self.fallback and message["type"] == "new_candidate":
            # Keep real checks pending. Do not remove direct candidates or
            # change SDP identities, credentials, relay addresses or policy.
            fields = message["sdp"].split()
            if len(fields) >= 8 and fields[6:8] == ["typ", "host"]:
                fields[4:6] = [verify.IP, str(self.port)]
                message["sdp"] = " ".join(fields) + "\r\n"
                return json.dumps(message)
        return raw


async def forward(source, target, probe=None):
    try:
        async for data in source:
            await target.send(await probe.intercept(data) if probe else data)
    except ConnectionClosed:
        pass
    finally:
        await target.close()


async def test(repo, temp, target, fallback, dual_stack):
    loop = asyncio.get_running_loop()
    udp, probe = await loop.create_datagram_endpoint(lambda: Probe(fallback, dual_stack), local_addr=(verify.IP, 0))
    probe.port = udp.get_extra_info("sockname")[1]
    endpoint = f"{verify.IP}:{probe.port}"
    relays = [f"turn:{endpoint}?transport=udp"]

    async def client(binary, repo, temp, ca, wss, network):
        base = f"wss://{verify.IP}:{verify.local_port(wss)}"
        trust = ssl.create_default_context(cafile=str(ca))
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(temp / "api.crossdesk.cn_bundle.crt", temp / "api.crossdesk.cn.key")

        async def route(peer):
            path = peer.request.path
            if path not in ("/", "/iris/presence"):
                return
            async with connect(base + path, ssl=trust, compression=None, proxy=None) as server:
                async with asyncio.TaskGroup() as group:
                    group.create_task(forward(peer, server))
                    group.create_task(forward(server, peer, probe if path == "/" else None))

        async with serve(route, verify.IP, 0, ssl=tls, compression=None) as proxy:
            url = f"wss://{verify.IP}:{verify.local_port(proxy)}\n"
            variable = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"
            env = {variable: str(repo / "native/out"), "HOME": str(temp), "TMPDIR": str(temp),
                   "SSL_CERT_FILE": str(ca), "PATH": os.defpath}
            child = await asyncio.create_subprocess_exec(
                binary, "auto", cwd=temp, env=env, stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            try:
                result, _ = await asyncio.wait_for(child.communicate(url.encode()), timeout=30)
            finally:
                if child.returncode is None:
                    child.kill()
                    await child.wait()
            if fallback:
                sample = re.search(rb"^MEASURE TURN/TCP TURN/TCP (\d+)$", result, re.M)
                if child.returncode or not sample or probe.offers != 1 or "Binding" not in probe.seen:
                    raise RuntimeError("Expected TURN in the first session despite silent direct checks")
                print(f"PASS automatic TURN/TCP first frame in {sample[1].decode()}ms")
                return
            print("Before Answer:", sorted(probe.early), "Total:", sorted(probe.seen))
            sample = re.search(rb"^MEASURE P2P/(IPv[46]) P2P/\1 (\d+)$", result, re.M)
            if child.returncode or not sample:
                raise RuntimeError("Expected a verified P2P frame with no STUN or TURN replies")
            print(f"PASS P2P/{sample[1].decode()} first frame in {sample[2].decode()}ms")
            if probe.offers != 1 or probe.early != probe.expected:
                raise RuntimeError("Expected both UDP probes while the first Offer was held")
            print("PASS early STUN Binding and TURN/UDP Allocate")

    udp6 = None
    try:
        if dual_stack:
            udp6, _ = await loop.create_datagram_endpoint(lambda: probe, local_addr=("::1", 0))
            relays.append(f"turn:[::1]:{udp6.get_extra_info('sockname')[1]}?transport=udp")
        ice = {"CROSSDESK_ICE_SERVERS": json.dumps([
            {"urls": [f"stun:{endpoint}"]}, {"urls": relays}]),
            "COTURN_AUTH_SECRET": secrets.token_hex(32), "COTURN_CREDENTIAL_TTL_SECONDS": "120"}
        network = verify.Network(None, None, False, None, False)
        relay = fixture.relay(argparse.Namespace(turn=True, check=False)) if fallback else nullcontext(ice)
        with relay as config:
            await verify.run(repo, temp, target, fixture, config, network, client=client, relay_proxy=False)
    finally:
        udp.close()
        if udp6 is not None:
            udp6.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target-dir", type=Path)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument("--dual-stack", action="store_true", help="require both primary TURN/UDP families")
    variants.add_argument("--fallback", action="store_true", help="silence direct checks and test automatic TURN")
    args = parser.parse_args()
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="iris-parallel-") as work:
        temp = Path(work).resolve()
        target = (args.target_dir or temp / "target").resolve()
        verify.build(ROOT, temp, target, None, False)
        asyncio.run(test(ROOT, temp, target, args.fallback, args.dual_stack))
