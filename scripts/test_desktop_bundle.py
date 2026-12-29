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

    def test_export_head_and_simulate_both_installers(self):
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
                prefix = archive.name.removesuffix("-Windows-Linux-source.zip")
                for name in ("Cargo.lock", "scripts/native.py", "app/build.rs", "web/package-lock.json"):
                    self.assertIn(f"{prefix}/{name}", kit.namelist())
                script = kit.extract(f"{prefix}/build-desktop.py", output)
            for platform, bundle in (("win32", "nsis"), ("linux", "deb")):
                with (self.subTest(platform=platform), patch("sys.platform", platform),
                      patch.dict(os.environ), patch("os.chdir"), patch("shutil.which", side_effect=str),
                      patch("subprocess.run") as run):
                    runpy.run_path(script, run_name="__main__")
                    last = run.call_args
                    self.assertEqual(last.args[0][-2:], ["--bundles", bundle])
                    self.assertEqual(last.kwargs["env"][desktop_bundle.ORIGIN_ENV], origin)
