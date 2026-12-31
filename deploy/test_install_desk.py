"""Run without a live systemd, an existing deployment, or remote connections."""
import asyncio
import hashlib
import importlib.util
import json
import logging
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

spec = importlib.util.spec_from_file_location("install_desk", Path(__file__).with_name("install-desk.py"))
desk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(desk)


class DeskInstallTests(unittest.TestCase):
    public, local = "11.11.11.21", "10.0.0.4"

    def setUp(self):
        self.addCleanup(os.umask, os.umask(0o077))
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for name in ("OLD", "CONFIG", "SYSTEMD", "STATE", "LIVE", "APP"):
            self.enterContext(patch.object(desk, name, self.root / name))
        desk.SYSTEMD.mkdir()
        desk.OLD.mkdir()
        (desk.OLD / "ice6.env").write_text(f"IRIS_PUBLIC_V4={self.public}\n")
        self.run_cmd = self.enterContext(patch.object(desk, "run"))
        self.show = self.enterContext(patch.object(desk, "value", side_effect=self.inactive))

    @staticmethod
    def inactive(prop, unit):
        return {"FragmentPath": str(desk.SYSTEMD / unit), "LoadState": "not-found",
                "ActiveState": "inactive", "UnitFileState": "disabled"}[prop]

    def test_requires_systemd_with_private_pids(self):
        with patch.object(subprocess, "check_output",
                          side_effect=["256.9", "", "257", "259.5-1ubuntu1"]) as show:
            for _ in range(2):
                with self.assertRaisesRegex(SystemExit, "PrivatePIDs"):
                    desk.check_systemd()
            desk.check_systemd()
            desk.check_systemd()
            show.assert_called_with(["systemctl", "show", "--value", "-p", "Version"], text=True)

    def test_tls_retries_transient_socket_failures_without_ignoring_certificate_errors(self):
        with patch.object(desk.time, "sleep") as sleep, \
             patch.object(desk, "serving", side_effect=[OSError(), TimeoutError(), True,
                                                       ssl.SSLCertVerificationError()]):
            desk.wait_for_tls(self.public, self.local, b"leaf")
            self.assertEqual(sleep.call_count, 2)
            with self.assertRaises(ssl.SSLCertVerificationError):
                desk.wait_for_tls(self.public, self.local, b"leaf")

    def installed(self, active=True):
        for directory in (desk.CONFIG, desk.APP, desk.STATE):
            directory.mkdir()
        self.enterContext(patch.object(desk, "HERE", self.root))
        for name in ("desk_gateway.py", "install-desk.py", "desk_tls.py"):
            (desk.APP / name).write_bytes(b"# original")
            (desk.HERE / name).write_bytes(b"# replacement")
        (desk.APP / "ice6_bridge.py").write_bytes(b"# bridge")
        (desk.CONFIG / "master.hex").write_bytes(b"master")
        (desk.CONFIG / "bind.env").write_text(
            f"IRIS_DESK_PUBLIC={self.public}\nIRIS_DESK_BIND={self.local}\nIRIS_DESK_NO_REGISTER=1\n")
        (desk.STATE / "devices.db").write_bytes(b"devices")
        self.check_leaf = self.enterContext(patch.object(desk, "checked_leaf"))
        self.connections = self.enterContext(patch.object(subprocess, "check_output", return_value=b""))
        self.verified = self.enterContext(patch.object(desk, "verify"))
        self.enterContext(patch.object(desk, "snapshot", return_value="baseline"))
        if active:
            self.show.side_effect = lambda p, u: "active" if p == "ActiveState" else self.inactive(p, u)
        else:
            self.enterContext(patch.object(socket, "socket"))

    def assert_sources(self, expected):
        for name in ("desk_gateway.py", "install-desk.py", "desk_tls.py"):
            self.assertEqual((desk.APP / name).read_bytes(), expected)
        self.assertEqual((desk.APP / "ice6_bridge.py").read_bytes(), b"# bridge")
        self.assertEqual((desk.CONFIG / "master.hex").read_bytes(), b"master")
        self.assertIn("IRIS_DESK_NO_REGISTER=1", (desk.CONFIG / "bind.env").read_text())
        self.assertEqual((desk.STATE / "devices.db").read_bytes(), b"devices")
        self.assertFalse(list(desk.APP.glob(".upgrade-*")))
        for command in self.run_cmd.call_args_list:
            self.assertTrue(set(command.args).isdisjoint(desk.EXISTING))

    def test_gateway_upgrade_installs_new_relay_module_and_rolls_back_on_failure(self):
        self.installed()
        module = desk.APP / "desk_tls.py"
        module.unlink()
        self.verified.side_effect = [ValueError("fixture"), None, None]
        with self.assertRaises(ValueError):
            desk.upgrade("baseline")
        self.assertFalse(module.exists())
        desk.upgrade("baseline")
        self.assert_sources(b"# replacement")

    def test_active_upgrade_only_restarts_for_changed_gateway(self):
        self.installed()
        desk.upgrade("baseline")
        self.assert_sources(b"# replacement")
        desk.upgrade("baseline")
        self.assertEqual(self.verified.call_count, 2)
        commands = [cmd for cmd in self.run_cmd.call_args_list if cmd.args[0] == "systemctl"]
        self.assertEqual(commands, [call("systemctl", "try-restart", desk.SERVICE)])
        self.assertIn(call(["ss", "-Hnt4", "state", "established", "sport = :8443"]),
                      self.connections.call_args_list)

    def test_unsafe_or_invalid_source_cannot_replace_installed_gateway(self):
        self.installed()
        candidate = desk.HERE / "desk_gateway.py"
        candidate.chmod(0o666)
        with self.assertRaises(SystemExit):
            desk.upgrade("baseline")
        candidate.chmod(0o600)
        candidate.write_bytes(b"def broken(")
        with self.assertRaises(SyntaxError):
            desk.upgrade("baseline")
        candidate.unlink()
        candidate.symlink_to(desk.APP / "desk_gateway.py")
        with self.assertRaises(OSError):
            desk.upgrade("baseline")
        self.run_cmd.assert_not_called()
        self.assert_sources(b"# original")

    def test_active_or_newly_arrived_connections_block_restart(self):
        self.installed()
        for results in ([b"connected"], [b"", b"", b"", b"handshake"]):
            self.connections.side_effect = results
            with self.assertRaisesRegex(SystemExit, "active connections"):
                desk.upgrade("baseline")
            self.assert_sources(b"# original")
        self.assertFalse(any(cmd.args[0] == "systemctl" for cmd in self.run_cmd.call_args_list))

    def test_failed_upgrade_restores_both_sources_and_rechecks_old_service(self):
        self.installed()
        self.verified.side_effect = [RuntimeError("bad release"), None]
        with self.assertRaisesRegex(RuntimeError, "bad release"):
            desk.upgrade("baseline")
        self.assert_sources(b"# original")
        self.assertEqual(self.verified.call_count, 2)
        self.assertEqual(self.run_cmd.call_args_list[-2:], [
            call("systemctl", "try-restart", desk.SERVICE),
            call("systemctl", "restart", desk.SERVICE)])

    def test_upgrade_never_implicitly_resumes_or_recreates_missing_state(self):
        self.installed(active=False)
        with self.assertRaisesRegex(SystemExit, "--resume"):
            desk.upgrade("baseline")
        (desk.STATE / "devices.db").unlink()
        with self.assertRaisesRegex(SystemExit, "gateway state"):
            desk.resume("baseline")
        self.run_cmd.assert_not_called()

    def test_upgrade_resume_failure_preserves_disabled_state_and_old_sources(self):
        self.installed(active=False)
        self.verified.side_effect = RuntimeError("bad release")
        with self.assertRaisesRegex(RuntimeError, "bad release"):
            desk.upgrade("baseline", restore_service=True)
        self.assert_sources(b"# original")
        self.assertEqual(self.run_cmd.call_args_list[-1],
                         call("systemctl", "disable", "--now", desk.SERVICE))

    def test_resume_only_enables_after_verification(self):
        self.installed(active=False)
        def activated():
            self.run_cmd.assert_called_once_with("systemctl", "start", desk.SERVICE)
            self.show.side_effect = lambda p, u: "active" if p == "ActiveState" else self.inactive(p, u)

        self.verified.side_effect = activated
        desk.resume("baseline")
        self.assert_sources(b"# original")
        self.assertEqual(self.run_cmd.call_args_list[-1],
                         call("systemctl", "enable", "--now", desk.SERVICE, desk.TIMER))

    def test_only_the_new_port_and_two_unix_upstreams(self):
        service = (desk.HERE / "desk/systemd" / desk.SERVICE).read_text()
        self.assertIn("RestrictAddressFamilies=AF_INET AF_UNIX\n", service)
        self.assertIn("SocketBindDeny=any\nSocketBindAllow=ipv4:tcp:8443\n", service)
        self.assertEqual(service.count("SocketBindAllow="), 1)
        self.assertIn("StateDirectoryMode=0700\nUMask=0077", service)
        self.assertNotIn("Wants=iris-", service)
        command = next(line for line in service.splitlines() if line.startswith("ExecStart="))
        self.assertIn("--bind ${IRIS_DESK_BIND} --port 8443", command)
        self.assertIn("--signal /run/iris-ice6/signal.sock", command)
        self.assertIn("--presence /run/irisdesk/presence.sock", command)
        self.assertNotIn("irisdesk/signal.sock", command)
        self.assertEqual(service.count("LoadCredential="), 3)
        for name in ("privkey.pem", "fullchain.pem"):
            self.assertIn(f"LoadCredential={name}:/etc/irisdesk/acme/live/irisdesk/{name}", service)
            self.assertIn(f"%d/{name}", command)
        self.assertIn("--master %d/master.hex", command)
        for name in ("crossdesk.env", "turnserver.conf", "endpoint", "Caddyfile"):
            self.assertNotIn(name, service)

    def test_requires_every_existing_service_and_socket(self):
        with patch.object(desk.subprocess, "check_output", return_value="ActiveState=active\n"):
            with self.assertRaises(SystemExit):
                desk.snapshot()
        self.run_cmd.assert_not_called()

    def test_specific_ipv4_only(self):
        for bad in ("127.0.0.1", "0.0.0.0", "::1", "224.0.0.1", "10.0.0.4\nEXTRA=true"):
            with self.subTest(bad=bad), self.assertRaises((ValueError, SystemExit)):
                desk.addresses(self.public, bad)
        self.assertEqual(desk.addresses(self.public, self.local), (self.public, self.local))

    def test_preflight_never_installs_or_claims_an_existing_path(self):
        with patch.object(desk, "checked_leaf") as leaf, patch.object(socket, "socket") as sock:
            desk.preflight(self.public, self.local)
            leaf.assert_called_once_with(self.public)
            sock.assert_called_once_with(socket.AF_INET, socket.SOCK_STREAM)
            bound = sock.return_value.__enter__.return_value.bind
            bound.assert_called_once_with((self.local, 8443))
            bound.side_effect = OSError("busy")
            with self.assertRaises(OSError):
                desk.preflight(self.public, self.local)
            self.assertFalse(desk.CONFIG.exists())
            for path in (desk.CONFIG, desk.APP, desk.STATE, desk.SYSTEMD / desk.SERVICE,
                         desk.SYSTEMD / (desk.TIMER + ".d")):
                path.symlink_to("missing")
                with self.assertRaises(SystemExit):
                    desk.preflight(self.public, self.local)
                path.unlink()
        self.run_cmd.assert_not_called()

    def test_wheels_pinned_before_any_install(self):
        wheels = self.root / "wheels"
        wheels.mkdir()
        lines = []
        for name in ("websockets", "cryptography", "cffi", "pycparser"):
            (wheels / f"{name}-1.0-test.whl").write_bytes(name.encode())
            lines.append(f"{name}==1.0 --hash=sha256:{hashlib.sha256(name.encode()).hexdigest()}\n")
        (self.root / "acme-requirements.txt").write_text("".join(lines))
        (wheels / desk.PIP).write_bytes(b"pip")
        (wheels / "unapproved-1.0-test.whl").write_bytes(b"ignored")
        with patch.object(desk, "HERE", self.root), \
             patch.object(desk, "PIP_SHA256", hashlib.sha256(b"pip").hexdigest()):
            stage = self.root / "stage"
            stage.mkdir()
            desk.pinned_wheels(wheels, stage)
            self.assertEqual((stage / "requirements.txt").read_text(), "".join(lines))
            self.assertEqual(len(list(stage.glob("*.whl"))), 5)
            for file in (desk.PIP, "cryptography-1.0-test.whl"):
                old = (wheels / file).read_bytes()
                (wheels / file).write_bytes(b"changed")
                with self.assertRaises(SystemExit):
                    desk.pinned_wheels(wheels, stage)
                (wheels / file).write_bytes(old)
        self.run_cmd.assert_not_called()

    def test_failure_before_activation_removes_only_new_files(self):
        existing = desk.SYSTEMD / desk.TIMER
        existing.write_bytes(b"preexisting")
        with patch.object(desk, "prepare"), self.assertRaises(FileExistsError):
            desk.install(self.public, self.local, self.root, "active")
        self.assertEqual(existing.read_bytes(), b"preexisting")
        self.assertFalse(desk.CONFIG.exists())
        self.assertFalse(desk.APP.exists())
        self.assertFalse((desk.SYSTEMD / desk.SERVICE).exists())
        self.run_cmd.assert_called_once_with("systemctl", "daemon-reload")

    def test_failed_activation_disables_only_new_units_preserving_registered_devices(self):
        def failed_check():
            desk.STATE.mkdir()
            (desk.STATE / "devices.db").write_bytes(b"existing registration")
            raise RuntimeError("gateway challenge failed")

        with patch.object(desk, "prepare"), patch.object(desk, "verify", side_effect=failed_check), \
             self.assertRaises(RuntimeError):
            desk.install(self.public, self.local, self.root, "active")
        master = desk.CONFIG / "master.hex"
        self.assertRegex(master.read_text(), r"^[0-9a-f]{64}\n$")
        self.assertEqual(master.stat().st_mode & 0o777, 0o600)
        self.assertEqual(desk.CONFIG.stat().st_mode & 0o777, 0o700)
        self.assertEqual((desk.STATE / "devices.db").read_bytes(), b"existing registration")
        self.assertEqual(desk.read_bind(), (self.public, self.local))
        self.assertEqual(self.run_cmd.call_args_list[-3:], [
            call("systemctl", "disable", "--now", desk.TIMER),
            call("systemctl", "stop", desk.RENEW),
            call("systemctl", "disable", "--now", desk.SERVICE)])
        for command in self.run_cmd.call_args_list:
            self.assertTrue(set(command.args).isdisjoint(desk.EXISTING))

    def test_success_checks_before_enabling_and_confirms_baseline(self):
        with patch.object(desk, "prepare"), patch.object(desk, "verify") as verify, \
             patch.object(desk, "snapshot", return_value="active") as snapshot, \
             patch.object(desk, "value", return_value="active"):
            desk.install(self.public, self.local, self.root, "active")
        verify.assert_called_once()
        snapshot.assert_called_once()
        self.assertEqual(self.run_cmd.call_args_list[-2:], [
            call("systemctl", "start", desk.SERVICE),
            call("systemctl", "enable", "--now", desk.SERVICE, desk.TIMER)])

    def test_foreign_unit_prevents_rollback(self):
        self.show.side_effect = None
        self.show.return_value = "/usr/lib/systemd/system/unexpected.service"
        with self.assertRaises(SystemExit):
            desk.rollback()
        self.run_cmd.assert_not_called()

    def test_reconcile_skips_inactive_or_equal_cert_and_checks_after_change(self):
        with patch.object(desk, "read_bind", return_value=(self.public, self.local)) as bind, \
             patch.object(desk, "checked_leaf", return_value=b"leaf"), \
             patch.object(desk, "serving", side_effect=[True, False, True]) as serving:
            desk.reconcile()
            bind.assert_not_called()
            self.show.side_effect = None
            self.show.return_value = "active"
            desk.reconcile()
            self.run_cmd.assert_not_called()
            desk.reconcile()
            self.run_cmd.assert_called_once_with("systemctl", "try-restart", desk.SERVICE)
            self.assertEqual(serving.call_args_list, [call(self.public, self.local, b"leaf")] * 3)

    def test_bad_key_or_transient_error_cannot_interrupt_an_active_gateway(self):
        self.show.side_effect = None
        self.show.return_value = "active"
        with patch.object(desk, "read_bind", return_value=(self.public, self.local)), \
             patch.object(desk, "checked_leaf", side_effect=[ssl.SSLError(), b"leaf"]), \
             patch.object(desk, "serving", side_effect=ConnectionRefusedError):
            with self.assertRaises(ssl.SSLError):
                desk.reconcile()
            with self.assertRaises(ConnectionRefusedError):
                desk.reconcile()
        self.run_cmd.assert_not_called()


class LocalTLSProbe(unittest.IsolatedAsyncioTestCase):
    @unittest.skipUnless(importlib.util.find_spec("websockets"), "requires the websockets wheel")
    async def test_compare_leaf_and_probe_routes_without_registering(self):
        from websockets.asyncio.server import serve

        self.addCleanup(logging.disable, logging.root.manager.disable)
        logging.disable(logging.CRITICAL)
        live = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(desk, "LIVE", live))
        public, local = "11.11.11.21", "127.0.0.1"
        key, cert = live / "privkey.pem", live / "fullchain.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt",
                        "ec_paramgen_curve:P-256", "-nodes", "-keyout", key, "-out", cert,
                        "-days", "1", "-subj", "/CN=Test", "-addext", f"subjectAltName=IP:{public}",
                        "-addext", "basicConstraints=critical,CA:FALSE", "-addext",
                        "keyUsage=critical,digitalSignature", "-addext", "extendedKeyUsage=serverAuth",
                        "-addext", "authorityKeyIdentifier=keyid:always"], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.enterContext(patch.dict(os.environ, {"SSL_CERT_FILE": str(cert)}))
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        leaf = desk.checked_leaf(public)
        paths = []

        def check(ws, request):
            paths.append(request.path)
            if request.path != "/desk-v1":
                return ws.respond(404, "Not found")

        async def handler(ws):
            await ws.send(json.dumps({"type": "challenge", "nonce": "a" * 64}))
            await ws.wait_closed()

        async with serve(handler, local, 0, ssl=tls, process_request=check) as server:
            self.enterContext(patch.object(desk, "PORT", server.sockets[0].getsockname()[1]))
            self.assertTrue(await asyncio.to_thread(desk.serving, public, local, leaf))
            self.assertFalse(await asyncio.to_thread(desk.serving, public, local, b"another leaf"))
            await asyncio.to_thread(desk.probe, public, local)
        self.assertEqual(paths, ["/", paths[1], paths[1] + "/iris/presence", "/desk-v1"])
        self.assertRegex(paths[1], r"^/d/[0-9a-f]{64}$")


if __name__ == "__main__":
    unittest.main()
