"""Offline build checks. Set IRIS_RELEASE_CACHE to the pinned wheel directory."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from zipfile import ZipFile

build = runpy.run_path(str(Path(__file__).with_name("build-ice6.py")))["build"]


class BridgeBundle(unittest.TestCase):
    def test_reject_unverified_input_before_publishing(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "bridge.pyz"
            with self.assertRaisesRegex(SystemExit, "does not match"):
                build(Path(__file__), target)
            self.assertFalse(target.exists())

    @unittest.skipUnless(os.environ.get("IRIS_RELEASE_CACHE"), "requires the pinned wheel")
    def test_isolated_python_can_load_the_bundle_without_site_packages(self):
        wheel = Path(os.environ["IRIS_RELEASE_CACHE"]) / "websockets-17.4-py3-none-any.whl"
        with tempfile.TemporaryDirectory() as tmp:
            first, second = Path(tmp) / "one.pyz", Path(tmp) / "two.pyz"
            for app in (first, second):
                build(wheel, app)
            self.assertEqual(first.read_bytes(), second.read_bytes())
            with self.assertRaises(FileExistsError):
                build(wheel, first)
            with ZipFile(first) as bundle:
                self.assertIn("websockets-17.4.dist-info/licenses/LICENSE", bundle.namelist())
                self.assertTrue(all(x.endswith((".py", "/LICENSE")) for x in bundle.namelist()))
            result = subprocess.check_output([sys.executable, "-BIS", first, "--check"], text=True)
            self.assertIn("bundled websockets 17.4", result)


if __name__ == "__main__":
    unittest.main()
