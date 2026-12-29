"""Isolated regression checks for the additive gateway and its reload hook."""
import contextlib
import io
import os
from pathlib import Path
import secrets
import socket
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from . import parallel_edge6 as edge
else:
    import parallel_edge6 as edge


class EdgeTests(unittest.TestCase):
    addresses = ["11.11.11.21", "10.0.0.4", "2600:ffff::1"]

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(edge.configure, "ROOT", self.root))
        self.enterContext(patch.object(edge, "LIVE", self.root / "live"))
        self.enterContext(patch.object(edge, "RUNTIME", self.root / "runtime"))
        self.enterContext(patch.object(os, "geteuid", return_value=0))
        self.addCleanup(os.umask, os.umask(0o077))
        fstat = os.fstat
        def owned_info(fd):
            result = fstat(fd)
            if edge.stat.S_ISDIR(result.st_mode):
                return result
            return SimpleNamespace(st_uid=0, st_mode=result.st_mode)
        self.enterContext(patch.object(os, "fstat", side_effect=owned_info))
        self.enterContext(patch.object(edge.configure, "check_ipv6"))
        self.sock = self.enterContext(patch.object(socket, "socket"))
        self.token = secrets.token_hex(32)
        self.endpoint = self.root / "endpoint"
        self.original = f"wss://{self.addresses[0]}/iris-{self.token}\n"
        self.endpoint.write_text(self.original)

    def test_read_only_then_additive(self):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream), contextlib.redirect_stderr(stream):
            edge.main(["preflight", *self.addresses])
            self.assertEqual(list(self.root.iterdir()), [self.endpoint])
            edge.main(["prepare", *self.addresses])
            with self.assertRaises(SystemExit):
                edge.main(["prepare", *self.addresses])
        self.assertEqual(stream.getvalue(), "")
        self.assertTrue(all(item.args[0] == socket.AF_INET6 for item in self.sock.call_args_list))
        self.assertEqual(self.endpoint.read_text(), self.original)
        self.assertEqual((self.root / "endpoint-v6").read_text(), f"wss://[2600:ffff::1]/iris-{self.token}\n")
        for file in self.root.iterdir():
            self.assertEqual(file.stat().st_mode & 0o777, 0o600)
        caddy = (self.root / "Caddyfile6").read_text()
        self.assertIn("bind [2600:ffff::1]", caddy)
        self.assertNotIn(self.addresses[1], caddy)
        self.assertEqual(caddy.count(self.token), 2)
        self.assertEqual(caddy.count("stream_close_delay 24h"), 2)
        self.assertIn("unix//run/irisdesk/presence.sock", caddy)
        self.assertIn("unix//run/iris-ice6/signal.sock", caddy)
        self.assertNotIn("{$CREDENTIALS_DIRECTORY}", caddy)
        self.assertIn("tls /run/iris-tls6/fullchain.pem /run/iris-tls6/privkey.pem", caddy)
        self.assertIn("respond 404", caddy)
        self.assertNotIn(self.token, (self.root / "ice6.env").read_text())

    def test_missing_numeric_template_argument_is_an_error(self):
        with self.assertRaises(ValueError):
            edge.configure.render("turnserver-ipv6.conf.in")

    def test_direct_gateway_still_pins_internal_tls(self):
        direct = edge.configure.gateway_config(*self.addresses[:2], self.token)
        self.assertIn("tls_server_name iris-signal.internal", direct)
        self.assertIn("tls_trust_pool file {$CREDENTIALS_DIRECTORY}/signal-ca.pem", direct)
        self.assertIn("unix//run/irisdesk/signal.sock", direct)
        self.assertNotIn("iris-ice6", direct)

    def test_foreign_or_malformed_endpoint_fails_closed(self):
        for val in (self.original.replace(self.addresses[0], "11.11.11.42"),
                    self.original + "more", self.original.replace("iris-", "invalid-")):
            self.endpoint.write_text(val)
            with self.assertRaises(SystemExit):
                edge.main(["prepare", *self.addresses])
        self.assertEqual(list(self.root.iterdir()), [self.endpoint])

    def test_port_conflict_writes_nothing(self):
        self.sock.return_value.__enter__.return_value.bind.side_effect = OSError("busy")
        with self.assertRaises(OSError):
            edge.main(["prepare", *self.addresses])
        self.assertEqual(list(self.root.iterdir()), [self.endpoint])

    def test_reconciliation_compares_served_certificate_before_and_after_reload(self):
        edge.main(["prepare", *self.addresses])
        edge.LIVE.mkdir()
        (edge.LIVE / "cert.pem").write_text(edge.ssl.DER_cert_to_PEM_cert(b"leaf"))
        with patch.object(edge, "serving", side_effect=[True, False, True]) as seen, \
             patch.object(edge.subprocess, "run") as run:
            edge.reconcile()
            run.assert_not_called()
            edge.reconcile()
            run.assert_called_once_with(["systemctl", "reload", "iris-edge6.service"], check=True)
            seen.assert_called_with(self.addresses[2], b"leaf")

    def test_bad_renewal_preserves_runtime_keypair(self):
        edge.main(["prepare", *self.addresses])
        edge.RUNTIME.mkdir()
        edge.LIVE.mkdir()
        for name in (edge.KEY, edge.CHAIN):
            (edge.LIVE / name).write_bytes(b"invalid")
        (edge.RUNTIME / edge.KEY).write_bytes(b"key")
        (edge.RUNTIME / edge.CHAIN).write_bytes(b"chain")
        self.enterContext(patch.object(edge.grp, "getgrnam", return_value=SimpleNamespace(gr_gid=0)))
        self.enterContext(patch.object(edge.os, "chown"))
        lstat = edge.RUNTIME.lstat()
        self.enterContext(patch.object(Path, "lstat", return_value=SimpleNamespace(
            st_uid=0, st_mode=lstat.st_mode)))
        with patch.object(edge, "check_pair", side_effect=ValueError("wrong SAN")):
            with self.assertRaises(ValueError):
                edge.main(["stage-tls"])
        self.assertEqual((edge.RUNTIME / edge.KEY).read_bytes(), b"key")
        self.assertEqual((edge.RUNTIME / edge.CHAIN).read_bytes(), b"chain")


if __name__ == "__main__":
    unittest.main()
