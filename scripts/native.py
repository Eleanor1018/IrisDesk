"""Prepare a private, pinned MiniRTC tree and build the replaceable native library."""
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TREE = ROOT / ".native" / "minirtc"
NATIVE = ROOT / "native"
REVISION = "6bda65efdcaf49f95e30c7b12147d963dcdfd1c6"
URL = "https://github.com/kunkundi/minirtc.git"


def run(*args):
    subprocess.run(args, cwd=TREE, check=True)


def apply_patches(*names):
    # macOS extends a hunk from relay-idr. Verify the stack in reverse as
    # one diff so an existing, fully patched checkout stays reusable.
    patches = [NATIVE / name for name in names]
    reverse = ["git", "apply", "--reverse", "--check"]
    series = b"".join(p.read_bytes() for p in patches)
    # A reusable tree may also contain an older release's prefix. Check
    # whole prefixes: a later hunk may have replaced an earlier one.
    for count in range(len(patches), 0, -1):
        prefix = b"".join(p.read_bytes() for p in patches[:count])
        if subprocess.run([*reverse, "-"], cwd=TREE, input=prefix,
                          stderr=subprocess.DEVNULL).returncode == 0:
            if count == len(patches):
                return
            patches = patches[count:]
            break
    for patch in patches:
        if subprocess.run([*reverse, patch], cwd=TREE, stderr=subprocess.DEVNULL).returncode:
            run("git", "apply", patch)
    subprocess.run([*reverse, "-"], cwd=TREE, input=series, check=True)


def prepare(desktop=True):
    TREE.mkdir(parents=True, exist_ok=True)
    if not (TREE / ".git").exists():
        run("git", "init", "--quiet")
    head = subprocess.run(["git", "rev-parse", "--verify", "HEAD"],
                          capture_output=True, cwd=TREE, text=True).stdout.strip()
    if not head:
        cache = ROOT / ".native" / "minirtc"
        source = cache.as_uri() if not desktop and (cache / ".git").exists() else URL
        run("git", "fetch", "--depth=1", source, REVISION)
        run("git", "-c", "core.autocrlf=false", "checkout", "--detach", REVISION)
    elif head != REVISION:
        sys.exit("Unexpected checkout in .native/minirtc. Move it aside before building.")
    for name in ("require-srtp.patch", "verify-channel.patch", "relay-startup.patch",
                 "relay-nomination.patch", "secure-ready-stats.patch", "turn-drain.patch",
                 "pending-turn.patch", "ice-dual-stack.patch"):
        apply_patches(name)
    if desktop and sys.platform == "darwin":
        apply_patches("relay-idr.patch", "macos-relay-text.patch",
                      "macos-relay-probe.patch", "macos-h264-references.patch",
                      "macos-relay-recovery.patch")
    else:
        apply_patches("relay-idr.patch")
    if not desktop:
        return
    apply_patches("ice-parallel-checks.patch")
    apply_patches("ice-early-turn.patch")
    apply_patches("smooth-latency.patch")
    apply_patches("direct-probe.patch")
    apply_patches("turn-tls.patch", "turn-tls-anchors.patch")
    apply_patches("video-timing.patch")
    original = subprocess.check_output(["git", "show", "HEAD:xmake.lua"], cwd=TREE)
    recipe = original + (NATIVE / "bridge.lua").read_bytes()
    config = TREE / "xmake.lua"
    if config.read_bytes() != recipe:
        config.write_bytes(recipe)


def notices():
    output = NATIVE / "out" / "notices"
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "thirdparty/webrtc/LICENSE",
                 "thirdparty/webrtc/PATENTS", "src/inih/LICENSE"):
        target = output / "MiniRTC" / name
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(TREE / name, target)
    shutil.copyfile(ROOT / "docs" / "dependencies.md", output / "dependencies.md")
    shutil.copyfile(NATIVE / "bridge.lua", output / "bridge.lua")
    if sys.platform == "linux":
        shutil.copyfile(NATIVE / "iris_native.map", output / "iris_native.map")
    for patch in NATIVE.glob("*.patch"):
        shutil.copyfile(patch, output / patch.name)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--prepare-mobile"]:
        if len(sys.argv) != 3 or sys.argv[2] not in ("ios", "android"):
            sys.exit("Expected --prepare-mobile ios or --prepare-mobile android")
        TREE = ROOT / ".native" / sys.argv[2] / "minirtc"
        prepare(desktop=False)
        sys.exit(0)
    prepare()
    platform = []
    if sys.platform == "darwin":
        os.environ["MACOSX_DEPLOYMENT_TARGET"] = "14.0"
        platform.append("--target_minver=14.0")
    run("xmake", "f", "-m", "release", "-y", "--USE_CUDA=false", *platform)
    run("xmake", "b", "-y", "-j", os.environ.get("IRIS_JOBS", "6"), "iris_native")
    notices()
