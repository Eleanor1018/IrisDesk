#!/usr/bin/env python3
"""Build and merge iPhoneOS archives in a tree independent of desktop Xmake."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
VENDOR = ROOT / ".native/ios"
RTC = VENDOR / "minirtc"


def dependencies(info):
    # Ask Xmake for the resolved packages, including transitive dependencies.
    # Hashes of the directories vary by toolchain and package configuration.
    sections = {}
    entries = []
    for raw in re.sub(r"\x1b\[[0-9;]*[a-zA-Z]", "", info).splitlines():
        line = raw.strip()
        if line.endswith(":"):
            entries = sections.setdefault(line[:-1], [])
        elif line.startswith("-> ") and " -> package(" in line:
            entries.append(line[3:].split(" -> package(")[0])
    dirs = [Path(value) for value in sections["linkdirs"]]
    links = sections["links"]
    if not {"ssl", "crypto", "nice", "datachannel", "srtp2", "kcp"} <= set(links):
        sys.exit("Missing MiniRTC libraries in xmake show -t minirtc")
    for name in sorted(set(links)):
        matches = [path / f"lib{name}.a" for path in dirs]
        found = {path.resolve() for path in matches if path.is_file()}
        if len(found) != 1:
            sys.exit(f"Expected one iOS archive for {name}, found {len(found)}")
        yield found.pop()


def prepare(simulator):
    platform = "iphonesimulator" if simulator else "iphoneos"
    target = "simulator" if simulator else "iphone"
    destination = VENDOR / platform
    destination.mkdir(parents=True, exist_ok=True)
    build = destination / "build"
    dev = Path(os.getenv("DEVELOPER_DIR", "/Applications/Xcode.app/Contents/Developer"))
    tools = dev / "Toolchains/XcodeDefault.xctoolchain/usr/bin"
    env = {
        **os.environ,
        "DEVELOPER_DIR": str(dev),
        "PATH": f"{tools}:{os.environ['PATH']}",
        "XMAKE_CONFIGDIR": str(destination),
        "XMAKE_PKG_INSTALLDIR": os.getenv("XMAKE_PKG_INSTALLDIR", str(destination / "packages")),
        "XMAKE_PKG_CACHEDIR": os.getenv("XMAKE_PKG_CACHEDIR", str(destination / "cache")),
        "NO_COLOR": "1",
    }
    subprocess.run([sys.executable, "scripts/native.py", "--prepare-mobile", "ios"],
                   cwd=ROOT, check=True)
    subprocess.run(
        ["xmake", "f", "-o", build, "-p", "iphoneos", "-a", "arm64", f"--appledev={target}",
         "-m", "release", "--target_minver=16.0", f"--as={tools / 'clang'}",
         "--USE_CUDA=false", "--policies=package.precompiled:n,package.librarydeps.strict_compatibility",
         "-y"], cwd=RTC, env=env, check=True)
    subprocess.run(["xmake", "b", "-y", "-j", os.getenv("IRIS_JOBS", "5"), "minirtc"],
                   cwd=RTC, env=env, check=True)
    info = subprocess.check_output(["xmake", "show", "-t", "minirtc"],
                                   cwd=RTC, env=env, text=True)
    output = destination / "libIrisRTC.a"
    subprocess.run(
        ["xcrun", "libtool", "-static", "-no_warning_for_no_symbols", "-o", output,
         build / "iphoneos/arm64/release/libminirtc.a", *dependencies(info)],
        cwd=RTC, env=env, check=True)
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--simulator", action="store_true", help="Build for arm64 Simulator")
    prepare(parser.parse_args().simulator)
