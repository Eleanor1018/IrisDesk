"""Offline IPv6 overlay checks. No live configuration, privileges, or network."""
import contextlib
import io
import ipaddress
import os
from pathlib import Path
import secrets
import socket
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from . import parallel_turn6 as overlay
else:
    import parallel_turn6 as overlay


class ParallelTurnTests(unittest.TestCase):
    addresses = ["11.11.11.21", "10.0.0.4", "2600:ffff::1"]

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.target = self.root / overlay.OUTPUT
        self.key = secrets.token_hex(32)
        self.turn = self.root / "turnserver.conf"
        self.env = self.root / "crossdesk.env"
        self.turn.write_text(overlay.configure.render(
            "turnserver.conf.in", BIND_IP=self.addresses[1], PUBLIC_IP=self.addresses[0],
            SHARED=self.key, NONCE=secrets.token_hex(32), MAX_BPS="3000000"))
        self.env.write_text("COTURN_AUTH_SECRET=" + self.key + "\n")
        for file in (self.turn, self.env):
            file.chmod(0o600)
        self.enterContext(patch.object(overlay.configure, "ROOT", self.root))
        self.enterContext(patch.object(os, "geteuid", return_value=0))
        fstat = os.fstat
        self.enterContext(patch.object(os, "fstat", side_effect=lambda fd: SimpleNamespace(
            st_uid=0, st_mode=fstat(fd).st_mode)))
        self.ip_check = self.enterContext(patch.object(overlay.configure, "check_ipv6"))
        self.cmd = self.enterContext(patch.object(overlay.subprocess, "check_output"))
        self.cmd.side_effect = lambda cmd: (b"0 T ioa_local_relay_allowed\n" if cmd[0] == "nm"
                                            else b"default via fe80::1 dev eth0\n")
        self.socket = self.enterContext(patch.object(socket, "socket"))

    def prepare(self):
        overlay.main(["prepare", *self.addresses])

    def test_read_only_preflight_then_exclusive_publication(self):
        original = {f: f.read_bytes() for f in self.root.iterdir()}
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            overlay.main(["preflight", *self.addresses])
            self.assertFalse(self.target.exists())
            self.ip_check.assert_called_once_with(ipaddress.IPv6Address(self.addresses[2]))
            self.assertTrue(all(call.args[0] == socket.AF_INET6
                                for call in self.socket.call_args_list))
            self.prepare()
            first = self.target.read_bytes()
            with self.assertRaises(SystemExit):
                self.prepare()
        self.assertEqual(output.getvalue(), "")
        self.assertEqual(self.target.stat().st_mode & 0o777, 0o600)
        self.assertEqual(first, self.target.read_bytes())
        self.assertEqual({**original, self.target: first},
                         {f: f.read_bytes() for f in self.root.iterdir()})

    def test_native_only_with_shared_rest_key_and_independent_nonce(self):
        self.prepare()
        lines = self.target.read_text().splitlines()
        for option in ["listening-ip", "relay-ip"]:
            self.assertEqual([s for s in lines if s.startswith(option + "=")],
                             [option + "=" + self.addresses[2]])
        self.assertFalse(any(s.startswith(("external-ip=", "allowed-peer-ip=",
                                           "allow-loopback-peers", "no-auth")) for s in lines))
        for option in ["use-auth-secret", "static-auth-secret=" + self.key,
                       "allocation-default-address-family=keep", "no-tcp-relay",
                       "no-multicast-peers", "cli=false", "pidfile=/run/iris-turn6/turnserver.pid"]:
            self.assertIn(option, lines)
        for rule in overlay.configure.render("turnserver-ipv6.conf.in", IPV6=self.addresses[2]).splitlines():
            if rule.startswith("denied-peer-ip="):
                self.assertIn(rule, lines)
        fields = dict(s.split("=", 1) for s in lines if "=" in s)
        self.assertNotIn(fields["stateless-nonce-secret"], self.turn.read_text())
        self.assertEqual(int(fields["total-quota"]), 8)
        self.assertEqual(int(fields["max-bps"]) * 8, int(fields["bps-capacity"]))
        unit = (Path(__file__).parent / "systemd/iris-turn6.service").read_text().splitlines()
        for option in ["RestrictAddressFamilies=AF_INET6 AF_UNIX AF_NETLINK",
                       "IPAddressDeny=any", "IPAddressAllow=2000::/3", "SocketBindDeny=any",
                       "SocketBindAllow=ipv6:" + fields["listening-port"],
                       f'SocketBindAllow=ipv6:udp:{fields["min-port"]}-{fields["max-port"]}',
                       "LoadCredential=turnserver6.conf:/etc/irisdesk/turnserver6.conf"]:
            self.assertIn(option, unit)

    def test_custom_ice_list_is_rejected_before_host_changes(self):
        original = self.env.read_text()
        for prefix in ("CROSSDESK_ICE_SERVERS=", "   CROSSDESK_ICE_SERVERS ="):
            self.env.write_text(original + prefix + "'[]'\n")
            with self.assertRaisesRegex(SystemExit, "custom ICE list"):
                overlay.main(["preflight", *self.addresses])
            self.assertFalse(self.target.exists())
            self.ip_check.assert_not_called()
        self.env.write_text(original + "# CROSSDESK_ICE_SERVERS=example\n")
        overlay.main(["preflight", *self.addresses])
        self.assertFalse(self.target.exists())

    def test_fail_closed_for_mismatch_duplicate_or_public_credential(self):
        original = self.env.read_text()
        for content in ("", original * 2, "COTURN_AUTH_SECRET=" + secrets.token_hex(32)):
            self.env.write_text(content)
            with self.assertRaises(SystemExit) as error:
                self.prepare()
            self.assertNotIn(self.key, str(error.exception))
        self.env.write_text(original)
        self.env.chmod(0o644)
        with self.assertRaises(SystemExit):
            self.prepare()
        self.assertFalse(self.target.exists())
        self.ip_check.assert_not_called()

    def test_reject_unpatched_binary_no_route_or_occupied_port(self):
        for outputs in ([b""], [b"default via fe80::1", b"0 T unrelated\n"]):
            self.cmd.side_effect = outputs
            with self.assertRaises(SystemExit):
                self.prepare()
            self.assertFalse(self.target.exists())
        self.cmd.side_effect = [b"default", b"0 T ioa_local_relay_allowed\n"]
        self.socket.return_value.__enter__.return_value.bind.side_effect = [
            None, None, OSError("IPv6 relay port occupied")]
        with self.assertRaises(OSError):
            self.prepare()
        self.assertFalse(self.target.exists())

    def test_existing_or_racing_output_cannot_replace_original(self):
        self.target.symlink_to(self.turn)
        with self.assertRaises(SystemExit):
            self.prepare()
        self.target.unlink()
        link = os.link

        def race(source, destination):
            self.target.write_text("concurrent provision")
            link(source, destination)

        with patch.object(os, "link", side_effect=race), self.assertRaises(FileExistsError):
            self.prepare()
        self.assertEqual(self.target.read_text(), "concurrent provision")
        self.assertEqual(set(self.root.iterdir()), {self.turn, self.env, self.target})


if __name__ == "__main__":
    unittest.main()
