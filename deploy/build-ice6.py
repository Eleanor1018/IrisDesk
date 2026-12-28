#!/usr/bin/env python3
"""Build the IPv6 signaling bridge offline, isolated from the root-only ACME venv."""
import hashlib
from io import BytesIO
from pathlib import Path
import re
import sys
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

HERE = Path(__file__).resolve().parent
MAIN = """import runpy
import sys
from pathlib import Path

import websockets

if (websockets.__version__ != "{version}" or
        not Path(websockets.__file__).is_relative_to(Path(__file__).parent)):
    raise SystemExit("unexpected websockets installation")
if sys.argv[1:] == ["--check"]:
    import ice6_bridge
    print("IPv6 bridge imports passed; bundled websockets", websockets.__version__)
elif len(sys.argv) == 1:
    runpy.run_module("ice6_bridge", run_name="__main__")
else:
    raise SystemExit("usage: ice6.pyz [--check]")
"""


def build(wheel, output):
    pins = (HERE / "acme-requirements.txt").read_text("ascii")
    (version, expected), = re.findall(
        r"^websockets==([0-9.]+) --hash=sha256:([a-f0-9]{64})$", pins, re.MULTILINE)
    data = wheel.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise SystemExit("websockets wheel does not match acme-requirements.txt")

    contents = {"__main__.py": MAIN.format(version=version).encode("ascii"),
                "ice6_bridge.py": (HERE / "ice6_bridge.py").read_bytes()}
    with ZipFile(BytesIO(data)) as source:
        license_path = f"websockets-{version}.dist-info/licenses/LICENSE"
        contents[license_path] = source.read(license_path)
        for name in source.namelist():
            if re.fullmatch(r"websockets/(?:(?:asyncio|extensions)/)?\w+\.py", name):
                contents[name] = source.read(name)

    with ZipFile(output, mode="x") as app:
        for name, content in sorted(contents.items()):
            # Fixed timestamps keep locally built archives reproducible.
            app.writestr(ZipInfo(name), content, compress_type=ZIP_DEFLATED)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: build-ice6.py WEBSOCKETS_WHEEL NEW_OUTPUT.pyz")
    build(Path(sys.argv[1]), Path(sys.argv[2]))
