"""Offline checks: python3 -B -m unittest scripts.test_desktop_bundle"""
import hashlib
import os
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from scripts import desktop_bundle


class DesktopBundleTest(unittest.TestCase):
    def test_rejects_private_routes_before_export(self):
        base = "wss://desk.example.org"
        self.assertTrue(desktop_bundle.valid_origin(base))
        for suffix in ("/", "/d/example", "?", "?key=example", "#", ":0", ":443",
                       ":65536", "\n", "\\example", "."):
            self.assertFalse(desktop_bundle.valid_origin(base + suffix), suffix)
        for bad in ("", "https://desk.example.org", "wss://user@desk.example.org",
                    "wss://localhost", "wss://127.0.0.1:8443", "wss://[::1]"):
            self.assertFalse(desktop_bundle.valid_origin(bad), bad)

    def test_profile_is_fail_closed_for_personal_builds(self):
        self.assertEqual(desktop_bundle.profile(""), "self-hosted")
        with self.assertRaises(SystemExit):
            desktop_bundle.profile("", required=True)
        with self.assertRaises(SystemExit):
            desktop_bundle.profile("wss://desk.example.org/d/credential")
        profile = desktop_bundle.profile("wss://desk.example.org")
        self.assertRegex(profile, r"^personal-[0-9a-f]{12}$")
        self.assertNotEqual(profile, desktop_bundle.profile("wss://desk.example.org:8443"))

    def test_no_stale_package_or_incorrect_binary_is_published(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "app").mkdir()
            (root / "app/Cargo.toml").write_text('[package]\nversion = "1.0.0"')
            raw = root / "target/release/bundle/deb"
            raw.mkdir(parents=True)
            (raw / "old.deb").touch()
            with (patch.object(desktop_bundle, "ROOT", root), patch("sys.platform", "linux"),
                  patch("shutil.which", side_effect=str), patch("subprocess.run") as run):
                for side_effect in (None, [None, TimeoutError]):
                    run.side_effect = side_effect
                    with self.assertRaises((SystemExit, TimeoutError)):
                        desktop_bundle.build_installer("", "a" * 40, root / "dist")
                    self.assertEqual(list((root / "dist").iterdir()), [])

    def test_export_head_and_simulate_installers(self):
        origin = "wss://desk.example.org:8443"
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp)
            with patch.dict(os.environ, {desktop_bundle.ORIGIN_ENV: origin}):
                desktop_bundle.export(output)
                with self.assertRaises(SystemExit):
                    desktop_bundle.export(output)
            archive, = output.glob("*.zip")
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            self.assertEqual(archive.with_suffix(".zip.sha256").read_text(),
                             f"{digest}  {archive.name}\n")
            with zipfile.ZipFile(archive) as kit:
                self.assertIsNone(kit.testzip())
                prefix = archive.name.split("-personal-")[0]
                for name in ("Cargo.lock", "scripts/native.py", "app/build.rs", "web/package-lock.json"):
                    self.assertIn(f"{prefix}/{name}", kit.namelist())
                root = output / prefix
                for name in ("build-desktop.py", "app/Cargo.toml"):
                    kit.extract(f"{prefix}/{name}", output)

            def simulate(command, **kwargs):
                if "--bundles" in command:
                    self.assertEqual(command[-1], bundle)
                    self.assertEqual(kwargs["env"][desktop_bundle.ORIGIN_ENV], origin)
                    if bundle != "app":
                        raw = root / "target/release/bundle" / bundle
                        raw.mkdir(parents=True)
                        (raw / f"IrisDesk.{ext}").write_bytes(b"installer")
                if "--verify-desktop-build" in command:
                    self.assertEqual(kwargs["env"][desktop_bundle.ORIGIN_ENV], origin)
                    self.assertEqual(command[-1], prefix.removeprefix("IrisDesk-"))
                if command[0] == "bash":
                    command[-1].write_bytes(b"installer")

            for system, (_, bundle, ext) in desktop_bundle.PLATFORMS.items():
                with (self.subTest(system=system), patch("sys.platform", system),
                      patch.dict(os.environ, {desktop_bundle.ORIGIN_ENV: "wss://other.example.org"}),
                      patch.object(desktop_bundle, "ROOT", root),
                      patch("os.chdir"), patch("shutil.which", side_effect=str),
                      patch("subprocess.run", side_effect=simulate) as run):
                    runpy.run_path(str(root / "build-desktop.py"), run_name="__main__")
                    self.assertTrue(any("--verify-desktop-build" in c.args[0] for c in run.call_args_list))
                    artifact, = (root / "target/desktop-dist").glob(f"*.{ext}")
                    self.assertIn(desktop_bundle.profile(origin), artifact.name)
                    self.assertEqual(artifact.read_bytes(), b"installer")
                    self.assertTrue(Path(str(artifact) + ".sha256").exists())
