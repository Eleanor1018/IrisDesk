"""Offline checks for provisioned files. No network or root permissions required."""
import contextlib
import io
import ipaddress
import json
import os
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import configure
else:
    import configure


class NetworkTests(unittest.TestCase):
    base = ["11.11.11.21", "10.0.0.5"]
    ipv6 = "2600:ffff::1"

    def render(self, *options):
        args = configure.parse_network(self.base + list(options))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mask = os.umask(0o077)
            self.addCleanup(os.umask, mask)
            with (patch.multiple(configure, ROOT=root, CERTS=root),
                  patch.object(configure, "internal_tls"), patch.object(os, "geteuid", return_value=0)):
                configure.provision(args)
                with self.assertRaises(SystemExit):
                    configure.provision(args)
            for path in root.iterdir():
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            return {path.name: path.read_text() for path in root.iterdir()}

    def servers(self, files):
        values = dict(line.split("=", 1) for line in shlex.split(files["crossdesk.env"]))
        servers = json.loads(values["CROSSDESK_ICE_SERVERS"])
        self.assertTrue(all(entry.keys() == {"urls"} for entry in servers))
        self.assertNotIn(values["COTURN_AUTH_SECRET"], json.dumps(servers))
        return [entry["urls"] for entry in servers]

    def test_default_is_ipv4_only(self):
        files = self.render()
        self.assertNotIn("endpoint-v6", files)
        self.assertNotIn("CROSSDESK_ICE_SERVERS", files["crossdesk.env"])
        self.assertEqual(files["turnserver.conf"].count("listening-ip="), 1)
        self.assertIn("bind 10.0.0.5\n", files["Caddyfile"])
        self.assertIn("max-bps=3000000\n", files["turnserver.conf"])

    def test_dual_stack_capacity_covers_two_concurrent_calls(self):
        files = self.render("--ipv6", self.ipv6)
        limits = dict(line.split("=", 1) for line in files["turnserver.conf"].splitlines()
                      if "=" in line)
        self.assertEqual(limits["bps-capacity"], "36000000")
        self.assertEqual(limits["user-quota"], "8")
        self.assertEqual(limits["total-quota"], "32")
        self.assertEqual(int(limits["max-bps"]) * 2 * 2 * 2 * 2, int(limits["bps-capacity"]))

    def test_ipv6_requires_single_static_global_address_across_all_interfaces(self):
        static = dict(local=self.ipv6, scope="global", valid_life_time=0xffffffff,
                      preferred_life_time=0xffffffff)

        def verify(*entries):
            links = [{"addr_info": [dict(local="fe80::1"), dict(local="fd00::1")]}]
            links.extend({"addr_info": [entry]} for entry in entries)
            with (patch.object(configure.subprocess, "check_output", return_value=json.dumps(links)),
                  patch.object(configure.socket, "socket")):
                configure.check_ipv6(ipaddress.IPv6Address(self.ipv6))

        verify(static)
        extra = dict(static, local="2600:ffff::2")
        for entries in ([], [extra], [static, extra], [static, dict(extra, scope="host")],
                        [dict(static, dynamic=True)], [dict(static, temporary=True)],
                        [dict(static, valid_life_time=3600)], [dict(static, preferred_life_time=0)]):
            with self.subTest(entries=entries), self.assertRaises(SystemExit):
                verify(*entries)

        with patch.object(configure.subprocess, "check_output") as inspect:
            configure.check_ipv6(None)
            inspect.assert_not_called()

    def test_verify_rejects_ipv4_only_certificate_for_dual_stack(self):
        with (patch.object(configure, "check_ipv6"),
              patch.object(configure.subprocess, "check_output",
                           side_effect=[b"does match", b"does NOT match"]),
              self.assertRaisesRegex(SystemExit, "Missing IPv6 SAN")):
            configure.main(["verify", *self.base, "--ipv6", self.ipv6])

    def test_optional_stun_never_receives_relay_credentials(self):
        files = self.render("--stun2", "11.11.11.22:6348")
        self.assertEqual(self.servers(files), [
            ["stun:11.11.11.21:3478", "stun:11.11.11.22:6348"],
            ["turn:11.11.11.21:3478?transport=udp", "turn:11.11.11.21:3478?transport=tcp"],
        ])
        self.assertNotIn("11.11.11.22", files["turnserver.conf"])

    def test_dual_stack_preserves_primary_and_shared_access_path(self):
        files = self.render("--ipv6", self.ipv6, "--stun2", "11.11.11.22")
        stun, relay4, relay6 = self.servers(files)
        self.assertEqual(stun, ["stun:11.11.11.21:3478", "stun:11.11.11.22:3478",
                                "stun:[2600:ffff::1]:3478"])
        self.assertEqual(relay6, [url.replace(self.base[0], f"[{self.ipv6}]") for url in relay4])
        self.assertEqual(files["endpoint-v6"], files["endpoint"].replace(self.base[0], f"[{self.ipv6}]"))
        self.assertIn(f"bind 10.0.0.5 [{self.ipv6}]\n", files["Caddyfile"])
        for value in ("listening-ip=" + self.ipv6, "relay-ip=" + self.ipv6,
                      "allocation-default-address-family=keep", "use-auth-secret", "no-multicast-peers"):
            self.assertIn(value, files["turnserver.conf"].splitlines())

    def test_turn_disallows_nonpublic_ipv6_destinations(self):
        files = self.render("--ipv6", self.ipv6)
        ranges = [tuple(map(ipaddress.IPv6Address, line.split("=", 1)[1].split("-")))
                  for line in files["turnserver.conf"].splitlines()
                  if line.startswith("denied-peer-ip=") and ":" in line]

        def denied(address):
            return any(low <= ipaddress.IPv6Address(address) <= high for low, high in ranges)

        self.assertFalse(denied(self.ipv6))
        for address in ("::1", "::ffff:10.0.0.1", "64:ff9b::1", "fc00::1", "fe80::1",
                        "ff00::1", "2001:db8::1", "2002::1", "3fff::1", "2001::1"):
            self.assertTrue(denied(address), address)

    def test_invalid_endpoints_are_rejected_before_writing(self):
        for flag, addresses in [
                ("--ipv6", ["::", "::1", "::ffff:11.11.11.21", "fe80::1", "fc00::1",
                            "ff02::1", "2001:db8::1", "2002::1", f"{self.ipv6}%eth0"]),
                ("--stun2", ["11.11.11.21:3479", "192.168.1.1", "100.64.0.1", "224.0.0.1",
                             "11.11.11.22:0", "11.11.11.22:65536", "11.11.11.22\nX=1"])]:
            for address in addresses:
                with (self.subTest(address=address), contextlib.redirect_stderr(io.StringIO()),
                      self.assertRaises(SystemExit)):
                    configure.parse_network(self.base + [flag, address])


if __name__ == "__main__":
    unittest.main()
