"""Offline checks, plus an optional CrossDesk loopback test with disposable identities."""
from argparse import Namespace
import base64
import contextlib
import hmac
import importlib.util
import io
import json
import logging
import os
from pathlib import Path
import runpy
import sys
import tempfile
import time
import unittest
from unittest.mock import AsyncMock, MagicMock, call, patch
from urllib.parse import urlsplit


HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_parallel6", HERE / "check-parallel6.py")
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

V4, LOCAL, V6 = "11.11.11.21", "10.0.0.5", "2600:ffff::1"
SECRET = "a" * 64
PATH = "/iris-" + "1" * 64


def grant(recipient, addresses, ttl=300):
    expires = int(time.time()) + ttl
    grant_id = "2" * 32
    username = f"{expires}:{recipient}:{grant_id}"
    password = base64.b64encode(hmac.digest(SECRET.encode(), username.encode(), "sha1")).decode()
    hosts = [f"[{ip}]" if ":" in ip else ip for ip in addresses]
    return {"id": grant_id, "version": 1, "expires_at": expires, "servers": [
        {"urls": [f"stun:{host}:3478" for host in hosts]},
        {"username": username, "credential": password, "expires_at": expires,
         "urls": [f"turn:{host}:3478?transport={kind}" for host in hosts for kind in ("udp", "tcp")]},
    ]}


class ProbeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        (self.root / "crossdesk.env").write_text(f"COTURN_AUTH_SECRET={SECRET}\n")
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.errors = self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def put_gateways(self):
        (self.root / "endpoint").write_text(f"wss://{V4}{PATH}\n")
        (self.root / "endpoint-v6").write_text(f"wss://[{V6}]{PATH}\n")
        (self.root / "turnserver.conf").write_text(f"listening-ip={LOCAL}\n")

    def test_wss_rejects_different_private_routes_before_connecting(self):
        self.put_gateways()
        (self.root / "endpoint-v6").write_text(f"wss://[{V6}]/iris-" + "2" * 64)
        with patch.object(check.socket, "socket") as sock:
            self.assertEqual(check.main(["--wss"], self.root), 1)
            sock.assert_not_called()
        self.assertNotIn(PATH, self.errors.getvalue())

    def test_no_unassigned_or_ambiguous_turn_target(self):
        with patch.object(check.socket, "socket") as sock:
            sock.return_value.__enter__.return_value.bind.side_effect = OSError(SECRET)
            with self.assertRaises(OSError):
                check.local_address(V6, 6)
            for address in ("::", "::1", "fd76::1", V4, "fe80::a"):
                with self.subTest(address=address), self.assertRaises(RuntimeError):
                    check.local_address(address, 6)
        (self.root / "turnserver6.conf").write_text(f"listening-ip={V6}\n" * 2)
        self.assertEqual(check.main(["--turn"], self.root), 1)

    def test_staged_turn_needs_no_ipv6_wss(self):
        (self.root / "turnserver6.conf").write_text(
            f"listening-ip={V6}\nrelay-ip={V6}\nlistening-port=3478\nmin-port=50000\nmax-port=50199\n")
        stun, relay = MagicMock(), AsyncMock()
        with (patch.object(check, "local_address", return_value=V6),
              patch.dict(check.probe, check_turn=stun),
              patch.object(check.runpy, "run_path", return_value={"check_relay": relay})):
            self.assertEqual(check.main(["--turn"], self.root), 0)
        stun.assert_called_once_with(V6, 3478)
        relay.assert_awaited_once_with((V6, 3478), V6, SECRET, {"min-port": "50000", "max-port": "50199"})

    def test_presence_requires_both_directions_and_disconnect(self):
        a, b = MagicMock(), MagicMock()
        a.public_key.return_value.public_bytes_raw.return_value = b"a" * 32
        b.public_key.return_value.public_bytes_raw.return_value = b"b" * 32
        a_id, b_id = "61" * 32, "62" * 32
        first, second = MagicMock(), MagicMock()
        first.recv.side_effect = map(json.dumps, [
            {"type": "online", "online": [b_id]},
            {"type": "message", "from": b_id, "body": "from_b"},
            {"type": "online", "online": []},
        ])
        second.recv.return_value = json.dumps({"type": "message", "from": a_id, "body": "from_a"})
        with (patch.object(check, "open_wss", side_effect=[
                contextlib.nullcontext(first), contextlib.nullcontext(second)]) as dial,
              patch.object(check.secrets, "token_urlsafe", side_effect=["from_a", "from_b"]),
              patch.dict(check.probe, login=MagicMock())):
            check.cross_family((V4, LOCAL), (V6, V6), a, b)
        self.assertEqual(dial.call_args_list, [call(V4, LOCAL, "/iris/presence"),
                                               call(V6, V6, "/iris/presence")])
        self.assertEqual(first.recv.call_count, 3)
        for sender, target in [(first, b_id), (second, a_id)]:
            self.assertEqual(json.loads(sender.send.call_args.args[0])["to"], target)

    def test_default_ice_mode_checks_the_new_ingress(self):
        with patch.object(check, "check_ice") as probe:
            self.assertEqual(check.main(["--ice"], self.root), 0)
            probe.assert_called_once_with(self.root, "v6")

    def test_v6_uses_session_grants_for_actual_relay(self):
        self.put_gateways()
        replies = [(role, grant(role, [V4, V6])) for role in ("alice", "bob")]
        with (patch.object(check, "local_address", side_effect=lambda addr, version: addr),
              patch.object(check, "open_wss", side_effect=lambda *args: contextlib.nullcontext(None)),
              patch.object(check, "negotiate", return_value=replies),
              patch.object(check, "check_turn", new_callable=AsyncMock) as relay):
            self.assertEqual(check.main(["--ice", "--ice-source", "v6"], self.root), 0)
        expected = [(s["username"], s["credential"]) for _, ice in replies
                    for s in ice["servers"] if "username" in s]
        self.assertEqual(len(expected), 2)
        relay.assert_awaited_once_with(self.root, V6, grants=expected)

    def test_ice_requires_fresh_recipient_credentials_and_both_transports(self):
        both = (V4, V6)
        check.verify_ice("alice", grant("alice", both), SECRET, both)
        missing_tcp = grant("alice", both)
        missing_tcp["servers"][1]["urls"].pop()
        unsigned = grant("alice", both)
        unsigned["servers"][1]["credential"] = "invalid"
        for ice in (missing_tcp, unsigned, grant("alice", [V4]), grant("alice", [V6]),
                    grant("bob", both), grant("alice", both, ttl=4)):
            with self.assertRaises(RuntimeError):
                check.verify_ice("alice", ice, SECRET, both)

    def test_mixed_calls_require_the_new_grant_on_each_ipv6_role(self):
        self.put_gateways()
        old = ("a", grant("a", [V4]))
        new = ("b", grant("b", [V4, V6]))
        with (patch.object(check.socket, "socket"), patch.object(check, "open_wss") as dial,
              patch.object(check, "negotiate", side_effect=[(old, new), (new, old), (old, new),
                                                            (new, old), (old, old)])):
            self.assertEqual(check.main(["--ice", "--ice-source", "mixed"], self.root), 0)
            self.assertEqual([args.args[1] for args in dial.call_args_list], [LOCAL, V6, V6, LOCAL])
            self.assertEqual(check.main(["--ice", "--ice-source", "v6"], self.root), 1)
            self.assertEqual(check.main(["--ice", "--ice-source", "v4"], self.root), 1)
            self.assertEqual(check.main(["--ice", "--ice-source", "mixed"], self.root), 1)

    def test_wss_failures_never_print_credentials_or_endpoints(self):
        with patch.object(check, "check_wss", side_effect=ValueError(f"wss://{V4}{PATH} {SECRET}")):
            self.assertEqual(check.main(["--wss"], self.root), 1)
        self.assertEqual(self.errors.getvalue(), "WSS check failed: ValueError\n")


def fixture_client():
    # Only reached by the loopback test runner with its own temporary CA.
    uri = urlsplit(os.environ["IRIS_WSS_URL"])
    if uri.scheme != "wss" or uri.hostname != "127.0.0.1" or not uri.port:
        raise RuntimeError("expected the local CrossDesk fixture")
    with check.open_wss(uri, uri.hostname) as host, check.open_wss(uri, uri.hostname) as viewer:
        for recipient, ice in check.negotiate(host, viewer):
            check.verify_ice(recipient, ice, SECRET, (V4, V6))


class CrossDeskContract(unittest.TestCase):
    @unittest.skipUnless(
        (HERE.parent / ".native/fixtures/loopback-server").is_file()
        and all(importlib.util.find_spec(name) for name in ("cryptography", "websockets")),
        "build scripts/wss fixtures and install deploy dependencies for the local WSS test")
    def test_join_and_offer(self):
        # Only URL metadata is advertised. No external relay will be contacted.
        urls = [{"urls": group["urls"]} for group in grant("fixture", [V4, V6])["servers"]]
        args = Namespace(check=False, turn=False, untrusted=False, wrong_host=False,
                         command=[sys.executable, "-BI", str(Path(__file__).resolve()), "--fixture"])
        run = runpy.run_path(str(HERE.parent / "scripts/wss/run.py"))["run"]
        self.assertEqual(run(args, {"COTURN_AUTH_SECRET": SECRET,
                                    "CROSSDESK_ICE_SERVERS": json.dumps(urls)}), 0)


if __name__ == "__main__":
    if sys.argv[1:] == ["--fixture"]:
        logging.disable(logging.CRITICAL)
        fixture_client()
    else:
        unittest.main()
