"""Build the Android-only MiniRTC dependency graph and JNI library."""
import argparse
import fcntl
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ANDROID = Path(__file__).resolve().parents[1]
ROOT = ANDROID.parents[1]
RTC = ROOT / ".native/android/minirtc"
CACHE = Path(os.environ.get("IRIS_ANDROID_CACHE", ANDROID / ".native")).resolve()
SDK = Path(os.environ.get("ANDROID_HOME", Path.home() / "Library/Android/sdk"))
NDK = Path(os.environ.get("ANDROID_NDK_HOME", SDK / "ndk/28.2.13676358")).resolve()
TARGET = "aarch64-linux-android"
JOBS = os.environ.get("IRIS_JOBS", "5")


def notices():
    dest = ANDROID / "app/build/notices"
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "thirdparty/webrtc/LICENSE",
                 "thirdparty/webrtc/PATENTS", "src/inih/LICENSE"):
        out = dest / "MiniRTC" / name
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(RTC / name, out)
    shutil.copyfile(ROOT / "docs/dependencies.md", dest / "dependencies.md")
    for patch in [*(ROOT / "native").glob("*.patch"), ANDROID / "native/libyuv.patch"]:
        shutil.copyfile(patch, dest / patch.name)


def build(rtc_only):
    host = {"Darwin": "darwin-x86_64", "Linux": "linux-x86_64"}.get(platform.system())
    if not host:
        sys.exit("Build Android native code on macOS or Linux.")
    tools = NDK / "toolchains/llvm/prebuilt" / host / "bin"
    linker = tools / "aarch64-linux-android26-clang"
    if not linker.is_file():
        sys.exit("Set ANDROID_NDK_HOME to Android NDK r28c (28.2.13676358).")
    env = dict(os.environ, ANDROID_NDK_HOME=str(NDK), ANDROID_NDK_ROOT=str(NDK),
               XMAKE_PKG_INSTALLDIR=str(CACHE / "packages"),
               CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=str(linker),
               CC_aarch64_linux_android=str(linker), AR_aarch64_linux_android=str(tools / "llvm-ar"),
               CARGO_TARGET_DIR=str(ROOT / "target"), NO_COLOR="1")

    def run(*args, cwd=ANDROID / "native"):
        subprocess.run(args, cwd=cwd, env=env, check=True)

    run(sys.executable, ROOT / "scripts/native.py", "--prepare-mobile", "android")
    patch = ANDROID / "native/libyuv.patch"
    applied = subprocess.run(["git", "apply", "--reverse", "--check", patch],
                             cwd=RTC, stderr=subprocess.DEVNULL).returncode == 0
    if not applied:
        run("git", "apply", patch, cwd=RTC)
    run("xmake", "f", "-y", "-p", "android", "-a", "arm64-v8a", "-m", "release",
        f"--ndk={NDK}", "--ndk_sdkver=26", "--runtimes=c++_static",
        "--policies=package.precompiled:n,package.librarydeps.strict_compatibility",
        "-o", str(CACHE / "build"))
    run("xmake", "b", "-j", JOBS, "-y", "minirtc")
    if rtc_only:
        return
    # Use the same target OpenSSL as MiniRTC for native-tls (presence).
    # Never pick a host install or silently link a second TLS implementation.
    candidates = [
        path.parent for path in (CACHE / "packages/o/openssl3/3.3.2").glob("*/manifest.txt")
        if 'arch = "arm64-v8a"' in path.read_text()
        and 'plat = "android"' in path.read_text()
        and (path.parent / "lib/libssl.a").is_file()
    ]
    if len(candidates) != 1:
        sys.exit("Expected a single Android arm64 OpenSSL package in IRIS_ANDROID_CACHE")
    env["AARCH64_LINUX_ANDROID_OPENSSL_DIR"] = str(candidates[0])
    run("cargo", "build", "--release", "--locked", "-j", JOBS, "--target", TARGET,
        "-p", "iris-mobile", cwd=ROOT)
    # Cargo writes an external archive. Xmake does not own its dependency graph.
    archive = ROOT / "target" / TARGET / "release/libiris_mobile.a"
    library = ANDROID / "app/build/native/arm64-v8a/libiris_android.so"
    if library.exists() and archive.stat().st_mtime_ns > library.stat().st_mtime_ns:
        library.unlink()
    run("xmake", "b", "-j", JOBS, "-y", "iris_android")
    notices()


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--rtc-only", action="store_true")
    CACHE.mkdir(parents=True, exist_ok=True)
    with (CACHE / "build.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        build(args.parse_args().rtc_only)
